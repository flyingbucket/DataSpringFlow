use crate::config::AppConfig;
use crate::core::{DataSetBusyStatus, MetaData};
use crate::dag::DatasetGraphError;

use std::io;
use thiserror::Error;

pub mod migrations;
mod sqlite_backend;
pub use sqlite_backend::profiles::{Profile, Violation};
pub use sqlite_backend::{SqliteBackend, SqliteConfig};

mod remote_backend;
pub use remote_backend::{RemoteBackend, RemoteConfig};

mod router;
pub use router::{
    BackendAddr, GlobalBackend, GlobalBackendAddr, ReferenceReport, ScopedId, ScopedMetaData,
    StackedBackend, StackedBackendConfig,
};

use crate::merkle::{Extra, FileRow};
use std::path::Path;
#[derive(Clone, Copy)]
pub enum WriteMode<'a> {
    Create,
    Overwrite,
    Update(&'a MetaData),
}
use crate::view::{Definition, SavedView};
pub trait DatasetBackend {
    fn save_view(&self, _: &Definition, _: bool) -> BackendResult<()> {
        Err(unsupported())
    }
    fn get_view(&self, _: &str) -> BackendResult<Option<SavedView>> {
        Err(unsupported())
    }
    fn list_views(&self) -> BackendResult<Vec<SavedView>> {
        Err(unsupported())
    }
    fn delete_view(&self, _: &str) -> BackendResult<()> {
        Err(unsupported())
    }
    fn db_path(&self) -> BackendResult<&Path> {
        Err(unsupported())
    }
    fn save_dataset(&self, meta: &MetaData, rows: &[FileRow]) -> BackendResult<()> {
        self.write_dataset(meta, rows, WriteMode::Overwrite)
    }
    fn write_dataset(&self, _: &MetaData, _: &[FileRow], _: WriteMode) -> BackendResult<()> {
        Err(unsupported())
    }
    fn list_files(&self, _: &str) -> BackendResult<Vec<FileRow>> {
        Err(unsupported())
    }
    fn set_file_extra(
        &self,
        id: &str,
        changes: &[(std::path::PathBuf, Extra)],
    ) -> BackendResult<()> {
        self.write_file_extra(id, changes, false)
    }
    fn write_file_extra(
        &self,
        _: &str,
        _: &[(std::path::PathBuf, Extra)],
        _: bool,
    ) -> BackendResult<()> {
        Err(unsupported())
    }
    fn set_extra(&self, _: &str, _: Extra) -> BackendResult<()> {
        Err(unsupported())
    }
    fn unlock(&self, _: &MetaData) -> BackendResult<()> {
        Err(unsupported())
    }
    /// Marks an operation of dsf itself on a dataset nobody holds, and returns
    /// the mark for `unlock`. `None`: the dataset is held already, and the mark
    /// of its holder stays. Given a registration without a hash, a dataset that
    /// is not registered yet gets a placeholder: a row with an empty hash, which
    /// `unlock` removes again. A placeholder whose process on this host is gone
    /// is taken over.
    fn hold(&self, _: &MetaData, _: DataSetBusyStatus) -> BackendResult<Option<MetaData>> {
        Ok(None)
    }
    fn relocate(&self, _: &MetaData, _: &Path, _: Option<&[FileRow]>) -> BackendResult<()> {
        Err(unsupported())
    }
    /// After a full verification that matched: digests supplied by the caller
    /// count as measured. Does nothing when the registration changed meanwhile.
    fn mark_measured(&self, _: &MetaData) -> BackendResult<()> {
        Ok(())
    }
    fn record_verify(&self, _: &MetaData, _: &str, _: &str, _: i64) -> BackendResult<()> {
        Err(unsupported())
    }
    /// Retrieves the corresponding metadata by the dataset ID.
    fn get_metadata(&self, id: &str) -> BackendResult<MetaData>;

    /// Mark MetaData status to ensure disk data and backend metadata consistency
    fn mark_status(&self, id: &str, status: DataSetBusyStatus) -> BackendResult<()>;
    /// Saves or updates the dataset metadata.
    fn save_metadata(&self, metadata: &MetaData) -> BackendResult<()>;
    /// Checks if any datasets depend on the specified `target_id`.
    ///
    /// Returns a list of dataset IDs that reference the target.
    fn check_is_referenced(&self, target_id: &str) -> BackendResult<Vec<String>>;
    /// Lists all available dataset metadata from the backend.
    fn list_all_metadata(&self) -> BackendResult<Vec<MetaData>>;
    /// Deletes the metadata associated with the specified dataset ID.
    /// The registered files on disk are left untouched.
    fn delete_metadata(&self, id: &str) -> BackendResult<()>;
}
pub type DynBackend = Box<dyn DatasetBackend + Send + Sync>;
pub type BackendRef<'a> = &'a (dyn DatasetBackend + Send + Sync);

#[derive(Error, Debug)]
pub enum DsfError {
    #[error("Registration or activity changed during operation on {id}. Retry with fresh metadata")]
    Changed { id: String },
    #[error("NeedsRehash: run dsf update {id} (add --global for the global registry)")]
    NeedsRehash { id: String },
    #[error("Dataset {id} is currently in busy status: {status}")]
    Busy {
        id: String,
        status: DataSetBusyStatus,
    },
    #[error("{0}")]
    InvalidInput(String),
    /// A `check` step found that SQL and the in-memory evaluation disagree.
    #[error("{message}")]
    CheckFailed { message: String },
    /// A query with a time limit ran longer than its reader allowed.
    #[error(
        "The query was stopped after {seconds} s. Narrow it with a filter, or run it in Python"
    )]
    QueryStopped { seconds: u64 },
    #[error(transparent)]
    Graph(#[from] DatasetGraphError),
    #[error("Invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error(
        "Read-only schema v{version} is outdated. Ask the administrator to run dsf migrate --global"
    )]
    SchemaOutdated { version: usize },
    #[error("Unsupported database schema v{version}. Upgrade dsf first")]
    SchemaTooNew { version: usize },
    // 核心业务与状态错误
    #[error("Dataset not found: {id}")]
    DatasetNotFound { id: String },

    #[error("Target global backend is either unreachable or not found in config")]
    BackendNotFound,

    #[error("Dataset already exists: {id}")]
    AlreadyExists { id: String },

    #[error("Permission denied: {message}")]
    PermissionDenied { message: String },

    #[error("Unsupported operation: {message}")]
    Unsupported { message: String },

    #[error("Invalid config: {message}")]
    InvalidConfig { message: String },

    // 存储与底层错误
    #[error("Database pool error: {message}")]
    PoolError { message: String },

    #[error("Failed setting pragma: {message}")]
    SetPragma { message: String },

    #[error("Database execution failed: {source}")]
    StorageError {
        #[from]
        source: rusqlite::Error,
    },

    #[error("Data serialization or parsing failed: {message}")]
    SerializationError { message: String },

    #[error("Internal I/O error: {source}")]
    Io {
        #[from]
        source: std::io::Error,
    },

    #[error("Metadata core error: {source}")]
    MetaData {
        #[from]
        source: crate::core::MetaDataError,
    },
}

pub use DsfError as BackendError;
pub fn unsupported() -> DsfError {
    DsfError::Unsupported {
        message: "Remote backend is not supported".into(),
    }
}
impl DsfError {
    pub fn kind(&self) -> io::ErrorKind {
        use io::ErrorKind::*;
        match self {
            Self::Io { source } => source.kind(),
            Self::DatasetNotFound { .. } | Self::BackendNotFound => NotFound,
            Self::AlreadyExists { .. } => AlreadyExists,
            Self::Busy { .. } => ResourceBusy,
            Self::PermissionDenied { .. } => PermissionDenied,
            Self::InvalidInput(_)
            | Self::InvalidConfig { .. }
            | Self::Json(_)
            | Self::MetaData { .. } => InvalidInput,
            Self::Unsupported { .. } => Unsupported,
            _ => Other,
        }
    }
}
pub type BackendResult<T> = Result<T, BackendError>;

pub fn capture_backtrace() {
    struct StackFrame {
        name: String,
        file: String,
        line: u32,
    }

    let mut frames = Vec::new();

    backtrace::trace(|frame| {
        backtrace::resolve_frame(frame, |symbol| {
            if let Some(name) = symbol.name() {
                let symbol_name = name.to_string();

                let file_path = symbol
                    .filename()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "unknown".to_string());

                // white list
                let is_my_code = symbol_name.starts_with("dsf_")
                    || file_path.contains("/dsf-")
                    || file_path.contains("DataSpringFlow");

                // blacklist
                let is_external_noise = file_path.contains(".cargo")
                    || file_path.contains(".rustup")
                    || symbol_name.starts_with("backtrace::")
                    || symbol_name.contains("capture_backtrace")
                    || symbol_name.contains("::Future::poll");

                if is_my_code && !is_external_noise {
                    let line = symbol.lineno().unwrap_or(0);
                    frames.push(StackFrame {
                        name: symbol_name,
                        file: file_path,
                        line,
                    });
                }
            }
        });

        true // 继续向上追踪
    });

    if !frames.is_empty() {
        frames.reverse();
        let mut filtered_backtrace = String::new();
        for (index, frame) in frames.iter().enumerate() {
            filtered_backtrace.push_str(&format!(
                "    {:>2}: {}\n            at {}:{}\n",
                index, frame.name, frame.file, frame.line
            ));
        }

        log::debug!(target: "backtrace","Filtered Backtrace (Python-style):\n{}", filtered_backtrace);
    }
}

pub fn effective_config() -> BackendResult<AppConfig> {
    let mut cfg = AppConfig::load()?;
    if cfg.mode == crate::config::InstallMode::Global {
        let user = directories::ProjectDirs::from("io", "flyingbucket", "dataspringflow")
            .ok_or_else(|| DsfError::InvalidConfig {
                message: "No user data directory".into(),
            })?;
        cfg.backend = StackedBackendConfig::new(
            SqliteConfig::new(user.data_dir().join("dsf.db")),
            vec![GlobalBackendAddr::Sqlite {
                config_path: AppConfig::get_local_global_path()?,
            }],
        );
    }
    Ok(cfg)
}
pub fn build_backend_auto() -> BackendResult<StackedBackend> {
    let cfg = effective_config()?;
    build_configured(cfg)
}

pub fn build_configured(cfg: AppConfig) -> BackendResult<StackedBackend> {
    let mut stack = StackedBackend::new(cfg.backend)?;
    stack.jobs = cfg.hash.max_parallel_files;
    Ok(stack)
}

#[derive(Debug, PartialEq)]
pub enum VersionCheck {
    Unknown,
    Match,
    Mismatch { local: &'static str, global: String },
}

pub fn global_version(cfg: &AppConfig) -> VersionCheck {
    if !cfg
        .backend
        .global_repos
        .iter()
        .any(|r| matches!(r, GlobalBackendAddr::Sqlite { .. }))
    {
        return VersionCheck::Unknown;
    }
    let path = Path::new("/var/lib/dataspringflow/VERSION");
    let Ok(text) = std::fs::read_to_string(path) else {
        return VersionCheck::Unknown;
    };
    let global = text.trim();
    if global.is_empty()
        || global.len() > 100
        || !global
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-+".contains(&c))
    {
        return VersionCheck::Unknown;
    }
    let local = env!("CARGO_PKG_VERSION");
    if global == local {
        VersionCheck::Match
    } else {
        VersionCheck::Mismatch {
            local,
            global: global.into(),
        }
    }
}
