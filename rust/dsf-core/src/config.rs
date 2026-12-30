use crate::backend::StackedBackendConfig;
use colored::Colorize;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallMode {
    #[default]
    User,
    Global,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub groups: Option<Groups>,
    #[serde(default)]
    pub hash: HashConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    #[serde(skip)]
    pub mode: InstallMode,
    #[serde(skip)]
    pub config_path: Option<PathBuf>,
    pub backend: StackedBackendConfig,
}

impl AppConfig {
    pub(crate) fn resolve_path() -> io::Result<(InstallMode, PathBuf)> {
        // P1: XDG 标准用户目录探测
        let proj_dirs =
            ProjectDirs::from("io", "flyingbucket", "dataspringflow").ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "Failed to resolve user home directory".red().to_string(),
                )
            })?;

        let user_cfg_path = proj_dirs.config_dir().join("config.yaml");
        let global_cfg_path = PathBuf::from("/etc/dataspringflow/config.yaml");

        if user_cfg_path.exists() {
            Ok((InstallMode::User, user_cfg_path))
        } else if global_cfg_path.exists() {
            Ok((InstallMode::Global, global_cfg_path))
        } else {
            let err_msg = format!(
                "{}\n{} Run `{}` first.",
                "Neither user installation nor global installation detected on this server.".red(),
                "Suggestion:".bright_blue().bold(),
                "dsf init".green().underline()
            );

            Err(io::Error::new(io::ErrorKind::NotFound, err_msg))
        }
    }
    pub fn load() -> io::Result<Self> {
        let (mode, config_path) = Self::resolve_path()?;

        let content = fs::read_to_string(&config_path).map_err(|e| {
            Error::other(format!(
                "Read config failed ({}): {e}",
                config_path.display()
            ))
        })?;

        let mut app_cfg = serde_yaml::from_str::<Self>(&content).map_err(|e| {
            let err_msg = format!(
                "{}\n({}):{e}",
                "Parse config yaml failed".red(),
                config_path.display()
            );
            Error::new(ErrorKind::InvalidData, err_msg)
        })?;

        app_cfg.mode = mode;
        app_cfg.config_path = Some(config_path);

        Ok(app_cfg)
    }

    pub fn get_local_global_path() -> io::Result<PathBuf> {
        let local_global = PathBuf::from("/etc/dataspringflow/config.yaml");
        if !local_global.exists() {
            let err_msg = format!(
                "{}: {}",
                "Local global sqlite config file not found".red().bold(),
                local_global.to_string_lossy()
            );
            return Err(io::Error::new(io::ErrorKind::NotFound, err_msg));
        }
        Ok(local_global)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HashConfig {
    pub max_parallel_files: usize,
}
impl Default for HashConfig {
    fn default() -> Self {
        Self {
            max_parallel_files: crate::merkle::default_jobs(),
        }
    }
}

pub const RELEASES: &str = "https://github.com/flyingbucket/DataSpringFlow/releases";
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdateConfig {
    pub base_url: String,
}
impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            base_url: RELEASES.into(),
        }
    }
}

pub const DEFAULT_ADMIN: &str = "DSFadmin";
pub const GLOBAL_CONFIG: &str = "/etc/dataspringflow/config.yaml";

#[derive(Debug, Clone, Serialize)]
pub struct Groups {
    pub admin: String,
    pub reader: Option<String>,
    pub auditor: Option<String>,
    /// Only DSF-created reader/auditor groups may be changed by grant.
    #[serde(default)]
    pub managed: Vec<String>,
}
impl Default for Groups {
    fn default() -> Self {
        Self {
            admin: DEFAULT_ADMIN.into(),
            reader: None,
            auditor: None,
            managed: Vec::new(),
        }
    }
}
impl<'de> Deserialize<'de> for Groups {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // The absence of the auditor key is the legacy policy. Explicit null disables audit.
        fn present<'de, D: serde::Deserializer<'de>>(
            d: D,
        ) -> Result<Option<Option<String>>, D::Error> {
            Option::<String>::deserialize(d).map(Some)
        }
        #[derive(Deserialize)]
        struct Raw {
            admin: Option<String>,
            reader: Option<String>,
            #[serde(default, deserialize_with = "present")]
            auditor: Option<Option<String>>,
            #[serde(default)]
            managed: Vec<String>,
        }
        let r = Raw::deserialize(deserializer)?;
        let admin = r.admin.unwrap_or_else(|| DEFAULT_ADMIN.into());
        let auditor = r
            .auditor
            .unwrap_or_else(|| Some(admin.clone()))
            .filter(|s| !s.is_empty());
        Ok(Self {
            admin,
            reader: r.reader.filter(|s| !s.is_empty()),
            auditor,
            managed: r.managed,
        })
    }
}
impl AppConfig {
    pub fn read(path: &std::path::Path) -> io::Result<Self> {
        serde_yaml::from_str(&fs::read_to_string(path)?)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }
    pub fn global_groups(&self) -> Groups {
        self.groups.clone().unwrap_or_else(|| Groups {
            auditor: Some(DEFAULT_ADMIN.into()),
            ..Default::default()
        })
    }
}
#[test]
fn audit_defaults_distinguish_legacy_from_explicit_opt_out() {
    let parse = |s: &str| serde_yaml::from_str::<Groups>(s).unwrap().auditor;
    assert_eq!(parse("admin: custom").as_deref(), Some("custom"));
    assert_eq!(parse("auditor: null"), None);
    assert_eq!(parse("auditor: ''"), None);
    assert_eq!(parse("auditor: audit").as_deref(), Some("audit"));
    assert_eq!(Groups::default().auditor, None);
}
