use crate::backend::{BackendError, BackendRef, BackendResult};
use crate::backend::{DatasetBackend, RemoteBackend, SqliteBackend, SqliteConfig};
use crate::config::AppConfig;
use crate::core::{DataSetBusyStatus, MetaData};
use crate::utils::get_username;

use serde::{Deserialize, Serialize};

use std::fmt;
use std::fs;
use std::io::{self};
use std::path::PathBuf;

pub enum GlobalBackend {
    Sqlite(SqliteBackend),
    Remote(RemoteBackend),
}

impl std::ops::Deref for GlobalBackend {
    type Target = dyn DatasetBackend + Send + Sync;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Sqlite(be) => be,
            Self::Remote(be) => be,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum GlobalBackendAddr {
    Sqlite {
        config_path: PathBuf,
    },
    Remote {
        server_url: String, // future impl
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum BackendAddr {
    Private { username: String },
    Global { addr: GlobalBackendAddr },
}

impl fmt::Display for GlobalBackendAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GlobalBackendAddr::Sqlite { config_path } => {
                write!(f, "Global(Sqlite: {})", config_path.display())
            }
            GlobalBackendAddr::Remote { server_url } => {
                write!(f, "Global(Remote: {})", server_url)
            }
        }
    }
}

impl fmt::Display for BackendAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BackendAddr::Private { username } => {
                write!(f, "Private(owner: {})", username)
            }
            BackendAddr::Global { addr } => {
                // 直接委托给 GlobalBackendAddr 的 Display 实现
                write!(f, "{}", addr)
            }
        }
    }
}
impl GlobalBackendAddr {
    pub fn resolve_to_backend(&self) -> BackendResult<GlobalBackend> {
        match self {
            GlobalBackendAddr::Sqlite { config_path } => {
                let content = fs::read_to_string(config_path).map_err(|e| {
                    io::Error::new(
                        e.kind(),
                        format!(
                            "Failed to read global backend config at {}: {}",
                            config_path.display(),
                            e
                        ),
                    )
                })?;

                let target_app_cfg: AppConfig = serde_yaml::from_str(&content).map_err(|e| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Failed to parse global config: {}", e),
                    )
                })?;

                let true_sqlite_cfg = target_app_cfg.backend.private_sqlite_cfg;

                log::info!(
                    "Successfully resolved global backend with DB: {}",
                    true_sqlite_cfg.db_path.display()
                );
                Ok(GlobalBackend::Sqlite(SqliteBackend::new(true_sqlite_cfg)?))
            }
            GlobalBackendAddr::Remote { server_url } => {
                let _ = server_url;
                Err(BackendError::Unsupported {
                    message: "Remote backend feature is currently unimplemented. Stay tuned!"
                        .to_string(),
                })
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StackedBackendConfig {
    pub private_sqlite_cfg: SqliteConfig,
    pub global_repos: Vec<GlobalBackendAddr>,
}
impl StackedBackendConfig {
    pub fn new(private_sqlite_cfg: SqliteConfig, global_repos: Vec<GlobalBackendAddr>) -> Self {
        Self {
            private_sqlite_cfg,
            global_repos,
        }
    }
}

pub struct ScopedMetaData(pub BackendAddr, pub MetaData);
pub struct ScopedId(pub BackendAddr, pub String);
pub struct ReferenceReport {
    pub references: Vec<ScopedId>,
    pub warning: Option<&'static str>,
}
impl IntoIterator for ReferenceReport {
    type Item = ScopedId;
    type IntoIter = std::vec::IntoIter<ScopedId>;
    fn into_iter(self) -> Self::IntoIter {
        self.references.into_iter()
    }
}

impl fmt::Display for ScopedId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.0, self.1)
    }
}

type LocalGlobalComb = (GlobalBackendAddr, SqliteBackend);
type RemoteGlobalComb = (GlobalBackendAddr, GlobalBackend);

pub struct StackedBackend {
    pub jobs: usize,
    pub global_denied: bool,
    pub private_be: SqliteBackend,
    pub local_global_be: Option<LocalGlobalComb>,
    pub reachable_remote_be: Vec<RemoteGlobalComb>,
}

impl StackedBackend {
    pub fn new(cfg: StackedBackendConfig) -> BackendResult<Self> {
        // Protect the private registry even on first use with only global config.
        use std::os::unix::fs::DirBuilderExt;
        if let Some(parent) = cfg.private_sqlite_cfg.db_path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.try_exists()?
        {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
        }
        let mut local_global_be = None;
        let mut global_denied = false;
        for addr in &cfg.global_repos {
            match addr.resolve_to_backend() {
                Ok(GlobalBackend::Sqlite(db)) if local_global_be.is_none() => {
                    local_global_be = Some((addr.clone(), db))
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                    global_denied = true;
                    log::warn!("无权读取全局注册中心，仅使用私有登记。{e}");
                }
                Err(e) => return Err(e),
            }
        }
        Ok(Self {
            private_be: SqliteBackend::new(cfg.private_sqlite_cfg)?,
            jobs: crate::merkle::default_jobs(),
            global_denied,
            local_global_be,
            reachable_remote_be: Vec::new(),
        })
    }
    pub fn get_backend_by_addr(
        &self,
        target: Option<&BackendAddr>,
    ) -> BackendResult<BackendRef<'_>> {
        Ok(self.sqlite_by_addr(target)?)
    }
    pub(crate) fn sqlite_by_addr(
        &self,
        target: Option<&BackendAddr>,
    ) -> BackendResult<&SqliteBackend> {
        match target {
            None | Some(BackendAddr::Private { .. }) => Ok(&self.private_be),
            Some(BackendAddr::Global {
                addr: GlobalBackendAddr::Remote { .. },
            }) => Err(super::unsupported()),
            Some(BackendAddr::Global { .. }) => match &self.local_global_be {
                Some((_, be)) => Ok(be),
                None if self.global_denied => Err(BackendError::PermissionDenied {
                    message: "无权读取全局注册中心".into(),
                }),
                None => Err(BackendError::BackendNotFound),
            },
        }
    }
    pub fn mark_status(
        &self,
        id: &str,
        busy_status: DataSetBusyStatus,
        target_backend: Option<&BackendAddr>,
    ) -> BackendResult<()> {
        let backend = self.get_backend_by_addr(target_backend)?;
        backend.mark_status(id, busy_status)?;
        Ok(())
    }

    /// Retrieves the corresponding metadata by the dataset ID.
    pub fn get_metadata(
        &self,
        id: &str,
        target_backend: Option<&BackendAddr>,
    ) -> BackendResult<Vec<ScopedMetaData>> {
        if let Some(backend_addr) = target_backend {
            let backend = self.get_backend_by_addr(target_backend)?;
            let mut all_meta = Vec::new();
            let meta = backend.get_metadata(id)?;
            all_meta.push(ScopedMetaData(backend_addr.clone(), meta));
            return Ok(all_meta);
        }
        let mut all_meta = Vec::new();
        match self.private_be.get_metadata(id) {
            Ok(meta) => {
                let addr = BackendAddr::Private {
                    username: meta.owner.clone(),
                };
                all_meta.push(ScopedMetaData(addr, meta));
            }
            Err(BackendError::DatasetNotFound { .. }) => {
                // 私有后端无此数据，继续进入下方的公有层查询
            }
            // 剩下的所有其他错误（如 StorageError, PermissionDenied 等）直接向上抛出
            Err(e) => return Err(e),
        }

        if let Some((global_addr, sqlite_be)) = &self.local_global_be {
            match sqlite_be.get_metadata(id) {
                Ok(meta) => {
                    all_meta.push(ScopedMetaData(
                        BackendAddr::Global {
                            addr: global_addr.clone(),
                        },
                        meta,
                    ));
                }
                Err(BackendError::DatasetNotFound { .. }) => {}
                Err(e) => return Err(e),
            }
        }

        // 遍历所有全局公有后端
        for (global_addr, backend) in &self.reachable_remote_be {
            let res = match backend {
                GlobalBackend::Sqlite(sqlite_be) => sqlite_be.get_metadata(id),
                GlobalBackend::Remote(_) => return Err(super::unsupported()),
            };

            match res {
                Ok(meta) => {
                    all_meta.push(ScopedMetaData(
                        BackendAddr::Global {
                            addr: global_addr.clone(),
                        },
                        meta,
                    ));
                }
                Err(BackendError::DatasetNotFound { .. }) => continue,
                Err(e) => return Err(e), // 返回真实的系统错误（如磁盘损坏等）
            }
        }

        if !all_meta.is_empty() {
            return Ok(all_meta);
        }
        Err(BackendError::DatasetNotFound { id: id.to_string() })
    }

    /// Saves or updates the dataset metadata.
    /// saves to private backend if target_backend set to None
    pub fn save_metadata(
        &self,
        metadata: &MetaData,
        target_backend: Option<&BackendAddr>,
    ) -> BackendResult<()> {
        let backend_handel = self.get_backend_by_addr(target_backend)?;
        backend_handel.save_metadata(metadata)
    }

    /// Checks if any datasets ON THIS SERVER depend on the specified `target_id`.
    ///
    /// Returns a list of dataset IDs that reference the target.
    /// Since this tool manages metadata only and doesn't support massive real data transfering,
    /// any dataset should not depend on datasets from remote server.
    /// So every server has it's own DAG instance and manages datasets on this server only.
    /// To build a dataset that
    /// depends on remote datasets, mirror them to local server first and build your new dataset
    /// based on local mirrors.
    pub fn check_is_referenced(&self, id: &str) -> BackendResult<ReferenceReport> {
        let mut refs = Vec::new();
        let username = get_username()?;
        for child in self.private_be.check_is_referenced(id)? {
            refs.push(ScopedId(
                BackendAddr::Private {
                    username: username.clone(),
                },
                child,
            ));
        }
        if let Some((addr, db)) = &self.local_global_be {
            for child in db.check_is_referenced(id)? {
                refs.push(ScopedId(BackendAddr::Global { addr: addr.clone() }, child));
            }
        }
        let mut warning = None;
        if let Some((GlobalBackendAddr::Sqlite { config_path }, db)) = &self.local_global_be {
            match db.get_metadata(id) {
                Ok(_) => {
                    let groups = AppConfig::read(config_path)?.global_groups();
                    warning = Some("未包含其他用户的私有登记");
                    if let Some(group) = groups.auditor {
                        let members = std::process::Command::new("id").arg("-Gn").output()?;
                        if crate::utils::is_root()
                            || (members.status.success()
                                && String::from_utf8_lossy(&members.stdout)
                                    .split_whitespace()
                                    .any(|name| name == group))
                        {
                            let passwd = std::process::Command::new("getent")
                                .arg("passwd")
                                .output()?;
                            if passwd.status.success() {
                                warning = audit_references(
                                    &String::from_utf8_lossy(&passwd.stdout),
                                    &username,
                                    id,
                                    &mut refs,
                                )?;
                            }
                        }
                    }
                }
                Err(BackendError::DatasetNotFound { .. }) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(ReferenceReport {
            references: refs,
            warning,
        })
    }
    pub fn list_all_metadata(&self) -> BackendResult<Vec<ScopedMetaData>> {
        self.list_scoped(crate::view::Scope::All)
    }
    /// Changes whenever a registry that `list_all_metadata` reads has been
    /// written, by this process or another.
    pub fn change_stamp(&self) -> BackendResult<Vec<i64>> {
        let mut stamp = vec![self.private_be.data_version()?];
        if let Some((_, db)) = &self.local_global_be {
            stamp.push(db.data_version()?);
        }
        Ok(stamp)
    }
    pub(crate) fn list_scoped(
        &self,
        scope: crate::view::Scope,
    ) -> BackendResult<Vec<ScopedMetaData>> {
        use crate::view::Scope;
        let mut rows = Vec::new();
        if scope != Scope::Global {
            for meta in self.private_be.list_all_metadata()? {
                rows.push(ScopedMetaData(
                    BackendAddr::Private {
                        username: meta.owner.clone(),
                    },
                    meta,
                ));
            }
        }
        if scope == Scope::Private {
            return Ok(rows);
        }
        if let Some((addr, db)) = &self.local_global_be {
            for meta in db.list_all_metadata()? {
                rows.push(ScopedMetaData(
                    BackendAddr::Global { addr: addr.clone() },
                    meta,
                ));
            }
        } else if scope == Scope::Global {
            return Err(if self.global_denied {
                BackendError::PermissionDenied {
                    message: "global registry".into(),
                }
            } else {
                BackendError::BackendNotFound
            });
        }
        Ok(rows)
    }
    pub fn delete_metadata(&self, id: &str) -> BackendResult<()> {
        self.resolve_local_backend(id)?.delete_metadata(id)
    }
    pub fn resolve_local_backend(&self, id: &str) -> BackendResult<BackendRef<'_>> {
        match self.private_be.get_metadata(id) {
            Ok(_) => Ok(&self.private_be),
            Err(BackendError::DatasetNotFound { .. }) if self.local_global_be.is_some() => {
                let db = &self.local_global_be.as_ref().unwrap().1;
                db.get_metadata(id)?;
                Ok(db)
            }
            Err(e) => Err(e),
        }
    }
}

// Never create or migrate another user's database.
// A user's configuration is untrusted. Resolve only their local database,
// never a configured global backend or a path relative to the auditor's cwd.
fn audit_database(home: &std::path::Path, uid: u32) -> io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let path = home.join(".config/dataspringflow/config.yaml");
    let cfg = fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)?;
    let info = cfg.metadata()?;
    if !info.is_file() || info.uid() != uid || info.len() > 1024 * 1024 {
        return Err(io::Error::other("invalid private configuration"));
    }
    let cfg: AppConfig = serde_yaml::from_reader(cfg).map_err(io::Error::other)?;
    let db = cfg.backend.private_sqlite_cfg.db_path;
    if !db.is_absolute() {
        return Err(io::Error::other("relative private database path"));
    }
    Ok(db)
}

fn audit_references(
    passwd: &str,
    current: &str,
    id: &str,
    refs: &mut Vec<ScopedId>,
) -> BackendResult<Option<&'static str>> {
    let mut warning = None;
    let mut visited = std::collections::HashSet::new();
    for line in passwd.lines() {
        let fields: Vec<_> = line.split(':').collect();
        if fields.len() < 7
            || fields[0] == current
            || !fields[5].starts_with('/')
            || !visited.insert(fields[5])
        {
            continue;
        }
        use std::os::unix::fs::MetadataExt;
        let Ok(uid) = fields[2].parse::<u32>() else {
            continue;
        };
        let home = PathBuf::from(fields[5]);
        let default = home.join(".local/share/dataspringflow/dsf.db");
        let path = match audit_database(&home, uid) {
            Ok(path) => path,
            Err(e) => {
                if e.kind() != io::ErrorKind::NotFound {
                    warning = Some("部分私有登记不可访问");
                }
                default
            }
        };
        if !path
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.uid() == uid)
        {
            // Skip service accounts without a registry, but never imply complete
            // coverage for a login account whose registry could not be located.
            if !(fields[6].ends_with("/nologin") || fields[6].ends_with("/false")) || path.exists()
            {
                warning = Some("部分私有登记不可访问");
            }
            continue;
        }
        match SqliteBackend::open_readonly(SqliteConfig::new(path).pool_size(1))
            .and_then(|db| db.check_is_referenced(id))
        {
            Ok(children) => {
                for child in children {
                    refs.push(ScopedId(
                        BackendAddr::Private {
                            username: fields[0].to_owned(),
                        },
                        child,
                    ));
                }
            }
            Err(e) => {
                log::warn!("Could not audit {}: {e}", fields[0]);
                warning = Some("部分私有登记不可访问");
            }
        }
    }
    Ok(warning)
}

#[cfg(test)]
mod audit_tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn configured_private_path_and_missing_registry_are_visible_to_audits() {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let config = home.join(".config/dataspringflow");
        fs::create_dir_all(&config).unwrap();
        let passwd = format!(
            "alice:x:{}:100::{}:/bin/sh",
            home.metadata().unwrap().uid(),
            home.display()
        );
        let db_path = root.path().join("data/custom.db");
        let db = SqliteBackend::new(SqliteConfig::new(db_path.clone())).unwrap();
        db.save_metadata(&MetaData {
            name: "derived".into(),
            tag: "v1".into(),
            dependencies: vec!["input@v1".into()],
            ..Default::default()
        })
        .unwrap();
        fs::write(
            config.join("config.yaml"),
            format!(
                "backend: {{private_sqlite_cfg: {{db_path: {}}}, global_repos: []}}",
                db_path.display()
            ),
        )
        .unwrap();
        let mut refs = Vec::new();
        assert_eq!(
            audit_references(&passwd, "bob", "input@v1", &mut refs).unwrap(),
            None
        );
        assert_eq!(refs[0].1, "derived@v1");
        fs::remove_file(config.join("config.yaml")).unwrap();
        assert!(
            audit_references(&passwd, "bob", "input@v1", &mut refs)
                .unwrap()
                .is_some()
        );
    }
}
