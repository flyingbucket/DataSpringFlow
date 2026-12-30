use anyhow::{Context, Result, ensure};
use semver::Version;
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    time::Duration,
};
use ureq::{
    Agent, ResponseExt,
    tls::{PemItem, RootCerts, TlsConfig, parse_pem},
};

pub(super) struct Releases {
    base: String,
    agent: Agent,
}
impl Releases {
    pub fn new(base: &str) -> Result<Self> {
        let uri = base.parse::<ureq::http::Uri>()?;
        ensure!(
            uri.scheme_str() == Some("https") && uri.host().is_some() && uri.query().is_none(),
            "Release source must be an HTTPS base URL"
        );
        let mut config = Agent::config_builder()
            .https_only(true)
            .max_redirects(6)
            .timeout_global(Some(Duration::from_secs(180)))
            .timeout_connect(Some(Duration::from_secs(15)));
        // Prefer the protocol-specific proxy to ALL_PROXY. Keep NO_PROXY
        // exclusions for internal mirrors, including loopback tests.
        if let Some(proxy) = std::env::var("HTTPS_PROXY")
            .or_else(|_| std::env::var("https_proxy"))
            .ok()
            .filter(|s| !s.is_empty())
        {
            if ureq::Proxy::try_from_env().is_some_and(|p| p.is_no_proxy(&uri)) {
                config = config.proxy(None);
            } else {
                config = config.proxy(Some(ureq::Proxy::new(&proxy)?));
            }
        }
        // Internal release servers can use a private CA, never a TLS bypass.
        if let Some(file) = std::env::var_os("SSL_CERT_FILE") {
            let mut roots = Vec::new();
            for entry in parse_pem(&fs::read(file)?) {
                if let PemItem::Certificate(c) = entry? {
                    roots.push(c)
                }
            }
            ensure!(!roots.is_empty(), "SSL_CERT_FILE has no CA certificates");
            config = config.tls_config(
                TlsConfig::builder()
                    .root_certs(RootCerts::from(roots))
                    .build(),
            );
        }
        Ok(Self {
            base: base.trim_end_matches('/').into(),
            agent: config.build().into(),
        })
    }
    pub fn latest(&self) -> Result<Version> {
        let mut res = self
            .agent
            .get(format!("{}/latest", self.base))
            .call()
            .context("query latest release")?;
        let tag = res
            .get_uri()
            .path()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .context("no release tag")?;
        let version = super::enabled::parse_version(tag)?;
        ensure!(
            version.pre.is_empty(),
            "latest must refer to a stable release"
        );
        let header = ["x-release-date", "last-modified"]
            .iter()
            .find_map(|k| res.headers().get(*k)?.to_str().ok().map(str::to_owned));
        let mut page = String::new();
        res.body_mut()
            .as_reader()
            .take(1024 * 1024)
            .read_to_string(&mut page)?;
        let published = page
            .split_once("<relative-time")
            .and_then(|(_, s)| s.split_once("datetime=\""))
            .and_then(|(_, s)| s.split_once('"'))
            .map(|(d, _)| d)
            .or(header.as_deref())
            .unwrap_or("unknown");
        println!(
            "Current v{} · Latest v{version} · Published {published}",
            env!("CARGO_PKG_VERSION")
        );
        Ok(version)
    }
    pub fn download(&self, version: &Version, name: &str, dest: &Path, limit: u64) -> Result<()> {
        let url = format!("{}/download/v{version}/{name}", self.base);
        eprintln!("Downloading {name}…");
        let mut res = self
            .agent
            .get(url)
            .call()
            .with_context(|| format!("download {name}"))?;
        ensure!(
            res.status() == 200,
            "Unexpected HTTP status {}",
            res.status()
        );
        let mut file = fs::File::create_new(dest)?;
        let mut stream = res.body_mut().as_reader();
        let mut buf = [0; 65536];
        let mut bytes = 0u64;
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let before = bytes;
            bytes += n as u64;
            ensure!(bytes <= limit, "{name} exceeds download size limit");
            file.write_all(&buf[..n])?;
            if before >> 20 != bytes >> 20 {
                eprintln!("{name}: {} MiB", bytes >> 20);
            }
        }
        eprintln!("{name}: {bytes} bytes");
        Ok(())
    }
}
