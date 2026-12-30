use super::{Args, transport::Releases};
use anyhow::{Context, Result, bail, ensure};
use dsf_core::{
    backend::{GlobalBackendAddr, migrations::backup_path},
    config::{AppConfig, GLOBAL_CONFIG, RELEASES},
    utils::is_root,
};
use minisign_verify::{PublicKey, Signature};
use rusqlite::{Connection, OpenFlags};
use semver::Version;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::NamedTempFile;

const INSTALLER: &str = "dsf_installer_manylinux_2_28_x86_64.sh";
const SUMS: &str = "SHA256SUMS";
const SIG: &str = "SHA256SUMS.minisig";
const CONTROL_LIMIT: u64 = 64 * 1024;
const INSTALLER_LIMIT: u64 = 512 * 1024 * 1024;

pub(super) fn parse_version(s: &str) -> Result<Version> {
    Version::parse(s.strip_prefix('v').unwrap_or(s)).context("invalid release version")
}
struct Installation {
    bin: PathBuf,
    data: PathBuf,
    global: bool,
    config: PathBuf,
}
impl Installation {
    fn detect() -> Result<Self> {
        let bin = std::env::current_exe()?;
        if bin == Path::new("/usr/local/bin/dsf") {
            ensure!(
                is_root(),
                "Global installation requires root. Run sudo dsf self-update"
            );
            return Ok(Self {
                bin,
                global: true,
                data: "/var/lib/dataspringflow".into(),
                config: GLOBAL_CONFIG.into(),
            });
        }
        let home = directories::BaseDirs::new().context("missing home directory")?;
        ensure!(
            bin == home.home_dir().join(".local/bin/dsf") && !is_root(),
            "Unsupported installation at {}. Use your package manager or rebuild from source. User installs must run without sudo.",
            bin.display()
        );
        Ok(Self {
            bin,
            global: false,
            data: home.data_dir().join("dataspringflow"),
            config: home.config_dir().join("dataspringflow/config.yaml"),
        })
    }
    fn config(&self) -> Result<Option<AppConfig>> {
        if self.config.try_exists()? {
            Ok(Some(AppConfig::read(&self.config)?))
        } else {
            Ok(None)
        }
    }
    fn databases(&self, cfg: Option<&AppConfig>) -> Result<Vec<PathBuf>> {
        let mut paths = vec![
            cfg.map(|c| c.backend.private_sqlite_cfg.db_path.clone())
                .unwrap_or_else(|| self.data.join("dsf.db")),
        ];
        if !self.global {
            if let Some(c) = cfg {
                for addr in &c.backend.global_repos {
                    if let GlobalBackendAddr::Sqlite { config_path } = addr {
                        paths.push(
                            AppConfig::read(config_path)?
                                .backend
                                .private_sqlite_cfg
                                .db_path,
                        );
                    }
                }
            } else if Path::new(GLOBAL_CONFIG).try_exists()? {
                paths.push(
                    AppConfig::read(Path::new(GLOBAL_CONFIG))?
                        .backend
                        .private_sqlite_cfg
                        .db_path,
                );
            }
        }
        Ok(paths)
    }

    fn preflight(&self, dbs: &[PathBuf], force: bool, rollback: Option<usize>) -> Result<()> {
        let mut active = Vec::new();
        for db in dbs {
            if !db.try_exists()? {
                continue;
            }
            // Never open the application backend here: even a metadata lookup
            // through it could migrate the database before rollback.
            let c = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
                .with_context(|| format!("cannot inspect {}", db.display()))?;
            let schema =
                c.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? as usize;
            if let Some(limit) = rollback
                && schema > limit
            {
                let backup = (0..schema)
                    .rev()
                    .map(|v| backup_path(db, v))
                    .find(|p| p.exists())
                    .unwrap_or_else(|| backup_path(db, limit));
                bail!(
                    "Cannot roll back: {} uses schema v{schema}, previous binary supports v{limit}. Check backup {}. Restoring it discards subsequent writes.",
                    db.display(),
                    backup.display()
                );
            }
            if c.table_exists(None, "datasets")? {
                let sql = if schema >= 6 {
                    "SELECT id,busy_status,busy_owner,busy_since FROM datasets WHERE coalesce(busy_status,'free') NOT IN ('','free')"
                } else {
                    "SELECT id,busy_status,NULL,NULL FROM datasets WHERE coalesce(busy_status,'free') NOT IN ('','free')"
                };
                let mut stmt = c.prepare(sql)?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    active.push(format!(
                        "{}: {} {} owner={:?} since={:?}",
                        db.display(),
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                        r.get::<_, Option<i64>>(3)?
                    ));
                }
            }
            if c.table_exists(None, "hash_checkpoints")? {
                let mut stmt = c.prepare(
                    "SELECT dataset_id,count(*) FROM hash_checkpoints GROUP BY dataset_id",
                )?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    active.push(format!(
                        "{}: {} ({} hash checkpoints)",
                        db.display(),
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?
                    ));
                }
            }
        }
        let current = fs::metadata(&self.bin)?;
        for entry in fs::read_dir("/proc")?.flatten() {
            if let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>()
                && pid != std::process::id()
                && let Ok(proc) = fs::metadata(entry.path().join("exe"))
                && (proc.dev(), proc.ino()) == (current.dev(), current.ino())
            {
                active.push(format!("dsf PID {pid}"));
            }
        }
        if !active.is_empty() {
            eprintln!("Active operations:\n{}", active.join("\n"));
            ensure!(force, "Finish these operations or explicitly use --force");
        }
        let dir = self.bin.parent().unwrap();
        check_space(dir, current.len() * 2)?;
        if rollback.is_none() {
            let wheels = self.data.join("py");
            let dest = if wheels.is_dir() { &wheels } else { &self.data };
            check_space(dest, 8 * 1024 * 1024)?;
        }
        Ok(())
    }
    fn record(&self, version: &Version) -> Result<()> {
        if self.global {
            let mut tmp = NamedTempFile::new_in(&self.data)?;
            writeln!(tmp, "{version}")?;
            tmp.as_file()
                .set_permissions(fs::Permissions::from_mode(0o644))?;
            tmp.persist(self.data.join("VERSION"))?;
        }
        Ok(())
    }
}

fn check_space(path: &Path, required: u64) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let _probe =
        NamedTempFile::new_in(path).with_context(|| format!("not writable: {}", path.display()))?;
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut info = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: the NUL-terminated path lives through the call. Only read
    // the complete output on success.
    let info = unsafe {
        if libc::statvfs(name.as_ptr(), info.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        info.assume_init()
    };
    ensure!(
        info.f_bavail.saturating_mul(info.f_frsize) >= required,
        "Insufficient space at {}",
        path.display()
    );
    Ok(())
}

fn atomic_copy(from: &Path, to: &Path) -> Result<()> {
    let mut tmp = NamedTempFile::new_in(to.parent().context("missing parent")?)?;
    let mut src = File::open(from)?;
    std::io::copy(&mut src, &mut tmp)?;
    tmp.as_file().set_permissions(fs::Permissions::from_mode(
        src.metadata()?.permissions().mode() & 0o777,
    ))?;
    tmp.as_file().sync_all()?;
    tmp.persist(to)?;
    Ok(())
}
fn command(bin: &Path, flag: &str) -> Result<String> {
    let result = Command::new(bin).arg(flag).output()?;
    ensure!(result.status.success(), "{} {flag} failed", bin.display());
    Ok(String::from_utf8(result.stdout)?.trim().to_string())
}
fn binary_version(bin: &Path) -> Result<Version> {
    parse_version(
        command(bin, "--version")?
            .strip_prefix("dsf ")
            .context("unexpected dsf --version output")?,
    )
}
fn confirm(bin: &Path, old: &Version, new: &Version, yes: bool) -> Result<bool> {
    println!("v{old} → v{new} · {}", bin.display());
    Ok(yes
        || dialoguer::Confirm::new()
            .with_prompt("Replace this executable?")
            .default(false)
            .interact()?)
}
fn rollback(inst: &Installation, dbs: &[PathBuf], args: &Args, version: &Version) -> Result<()> {
    let prev = inst.bin.with_file_name("dsf.prev");
    let target = binary_version(&prev).context("No usable dsf.prev")?;
    let max = command(&prev, "schema-version")?.parse()?;
    inst.preflight(dbs, args.force, Some(max))?;
    if !confirm(&inst.bin, version, &target, args.yes)? {
        return Ok(());
    }
    atomic_copy(&prev, &inst.bin)?;
    inst.record(&target)?;
    fs::remove_file(prev)?;
    println!("Rolled back to v{target}. No database was restored.");
    Ok(())
}

fn signed_manifest(sums: &[u8], signature: &str, key: &str) -> Result<(Version, String)> {
    let sig = Signature::decode(signature)?;
    PublicKey::from_base64(key)?
        .verify(sums, &sig, false)
        .context("invalid release signature")?;
    // Bind the release number as well as the checksum. A mirror cannot
    // substitute an older, correctly signed installer for a newer version.
    let version = parse_version(
        sig.trusted_comment()
            .strip_prefix("dsf v")
            .context("missing signed release version")?,
    )?;
    let line = std::str::from_utf8(sums)?.trim_end();
    let digest = line
        .strip_suffix(&format!("  {INSTALLER}"))
        .context("unexpected checksum manifest")?;
    ensure!(
        digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid SHA-256 checksum"
    );
    Ok((version, digest.to_ascii_lowercase()))
}
fn local_copy(src: &Path, dest: &Path, max: u64) -> Result<()> {
    let file = File::open(src)?;
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    let n = std::io::copy(&mut file.take(max + 1), &mut File::create_new(dest)?)?;
    ensure!(n <= max, "File too large: {}", src.display());
    Ok(())
}
fn install(inst: &Installation, pkg: &Path, current: &Version, target: &Version) -> Result<()> {
    let prev = inst.bin.with_file_name("dsf.prev");
    atomic_copy(&inst.bin, &prev)?;
    let result = (|| -> Result<()> {
        let status = Command::new("/bin/bash")
            .arg(pkg)
            .arg("--no-init")
            .status()?;
        ensure!(status.success(), "Installer exited with {status}");
        ensure!(
            &binary_version(&inst.bin)? == target,
            "Installed version does not match signed release"
        );
        inst.record(target)
    })();
    if let Err(e) = result {
        atomic_copy(&prev, &inst.bin)
            .with_context(|| format!("{e}. Recovery failed, restore {}", prev.display()))?;
        inst.record(current)?;
        bail!("Installation failed; restored v{current}: {e}");
    }
    println!(
        "Installed v{target}. Registry migration is deferred until next use.\nUpdate each Python environment with:\npython -m pip install --no-index \"{}/py/\"dataspringflow-{target}-*.whl",
        inst.data.display()
    );
    Ok(())
}

pub fn run(args: Args) -> Result<()> {
    let inst = Installation::detect()?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(inst.bin.with_file_name(".dsf-update.lock"))?;
    lock.try_lock().context("another self-update is running")?;
    let current = parse_version(env!("CARGO_PKG_VERSION"))?;
    let cfg = inst.config()?;
    if args.rollback {
        return rollback(&inst, &inst.databases(cfg.as_ref())?, &args, &current);
    }
    let explicit = args.version.as_deref().map(parse_version).transpose()?;
    if let Some(v) = &explicit {
        ensure!(v >= &current, "Downgrade refused: {v} < {current}")
    }
    let releases = if args.from.is_none() {
        Some(Releases::new(
            cfg.as_ref().map_or(RELEASES, |c| &c.update.base_url),
        )?)
    } else {
        None
    };
    let requested = match (&releases, explicit) {
        (Some(remote), None) => Some(remote.latest()?),
        (_, v) => v,
    };
    if let Some(v) = &requested
        && v <= &current
    {
        println!("Already up to date (v{current})");
        return Ok(());
    }
    if args.check {
        return Err(crate::cli::CommandExit(10).into());
    }
    let key = option_env!("DSF_UPDATE_PUBLIC_KEY")
        .filter(|s| !s.is_empty())
        .context("No trusted release key compiled in. Install a signed distribution manually.")?;
    let dbs = inst.databases(cfg.as_ref())?;
    inst.preflight(&dbs, args.force, None)?;
    let staging = tempfile::tempdir()?;
    let sums = staging.path().join(SUMS);
    let sig = staging.path().join(SIG);
    let pkg = staging.path().join(INSTALLER);
    if let Some(local) = &args.sums {
        local_copy(local, &sums, CONTROL_LIMIT)?;
        local_copy(
            &args.sig.unwrap_or_else(|| local.with_file_name(SIG)),
            &sig,
            CONTROL_LIMIT,
        )?;
    } else {
        let target = requested.as_ref().unwrap();
        let remote = releases.as_ref().unwrap();
        if !confirm(&inst.bin, &current, target, args.yes)? {
            return Ok(());
        }
        remote.download(target, SUMS, &sums, CONTROL_LIMIT)?;
        remote.download(target, SIG, &sig, CONTROL_LIMIT)?;
    }
    let (version, digest) = signed_manifest(&fs::read(sums)?, &fs::read_to_string(sig)?, key)?;
    if let Some(v) = requested {
        ensure!(v == version, "Signed release is {version}, expected {v}")
    }
    ensure!(
        version >= current,
        "Downgrade refused: {version} < {current}"
    );
    if version == current {
        println!("Already up to date (v{current})");
        return Ok(());
    }
    if let Some(local) = args.from {
        if !confirm(&inst.bin, &current, &version, args.yes)? {
            return Ok(());
        }
        local_copy(&local, &pkg, INSTALLER_LIMIT)?;
    } else {
        releases
            .unwrap()
            .download(&version, INSTALLER, &pkg, INSTALLER_LIMIT)?;
    }
    let mut hasher = Sha256::new();
    let mut input = File::open(&pkg)?;
    let mut buf = [0; 65536];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    ensure!(
        dsf_core::utils::hashres_to_hex(hasher.finalize().into()) == digest,
        "SHA-256 mismatch: installer rejected"
    );
    inst.preflight(&dbs, args.force, None)?;
    install(&inst, &pkg, &current, &version)
}
