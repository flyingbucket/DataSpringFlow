use crate::{
    backend::{BackendRef, BackendResult, DsfError, WriteMode},
    merkle::{self, EntryType, Extra, FileMerkleTree, FileRow, HashOptions, VerifyMode},
    utils::{display_path, get_username, hashres_to_hex, now},
};
use serde::Serialize;
use std::{collections::BTreeMap, fmt, io, path::PathBuf};
#[derive(Debug)]
pub enum MetaDataError {
    InvalidName(String),
    InvalidTag(String),
    OwnerResolveFailed(String),
    InvalidNickname(String),
    Io(io::Error),
}

impl From<std::io::Error> for MetaDataError {
    fn from(err: std::io::Error) -> Self {
        MetaDataError::Io(err)
    }
}

impl fmt::Display for MetaDataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MetaDataError::InvalidName(msg) => write!(f, "invalid metadata name: {msg}"),
            MetaDataError::InvalidTag(msg) => write!(f, "invalid metadata tag: {msg}"),
            MetaDataError::OwnerResolveFailed(msg) => write!(f, "failed to resolve owner: {msg}"),
            MetaDataError::InvalidNickname(msg) => write!(f, "invalid owner nickname: {msg}"),
            MetaDataError::Io(err) => write!(f, "io error: {err}"),
        }
    }
}

impl std::error::Error for MetaDataError {}

#[derive(Clone, Debug, Default, Serialize)]
pub struct MetaData {
    pub name: String,
    pub tag: String,
    pub hash: String,
    pub path: PathBuf,
    pub description_path: PathBuf,
    pub script_path: PathBuf,
    pub owner: String,
    pub dependencies: Vec<String>,
    pub merkle_version: u32,
    pub sha256_enabled: bool,
    pub file_count: Option<u64>,
    pub total_bytes: Option<u64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub content_updated_at: Option<i64>,
    pub script_hash: Option<String>,
    pub script_commit: Option<String>,
    pub extra: Extra,
    pub last_verified_at: Option<i64>,
    pub last_verify_status: Option<String>,
    pub last_verify_mode: Option<String>,
    pub busy_owner: Option<String>,
    pub busy_since: Option<i64>,
    pub busy_status: DataSetBusyStatus,
}

impl MetaData {
    pub fn id(&self) -> String {
        format!("{}@{}", self.name, self.tag)
    }
    pub fn new(
        opts: crate::service::RegisterOptions,
        description_path: PathBuf,
        hash_opts: HashOptions<'_>,
    ) -> BackendResult<(Self, Vec<FileRow>)> {
        Self::new_with_registry(opts, description_path, hash_opts, None)
    }
    pub(crate) fn new_with_registry(
        opts: crate::service::RegisterOptions,
        description_path: PathBuf,
        hash_opts: HashOptions<'_>,
        db: Option<&std::path::Path>,
    ) -> BackendResult<(Self, Vec<FileRow>)> {
        crate::utils::validate_name_tag(&opts.name, &opts.tag)?;
        let owner = Self::merge_owner_name(opts.owner_nickname)?;
        let script_hash = if std::fs::metadata(&opts.script_path)?.is_file() {
            let mut hasher = blake3::Hasher::new();
            hasher.update_reader(std::fs::File::open(&opts.script_path)?)?;
            Some(hasher.finalize().to_hex().to_string())
        } else {
            None
        };
        let listed = opts.files.map(|files| files.load()).transpose()?;
        let mut meta = Self {
            name: opts.name,
            tag: opts.tag,
            path: opts.path,
            description_path,
            script_path: opts.script_path,
            owner,
            dependencies: opts.dependencies,
            script_hash,
            script_commit: opts.script_commit,
            sha256_enabled: opts.sha256,
            extra: opts.extra,
            ..Default::default()
        };
        let rows = meta.refresh(&[], hash_opts, db, listed.as_deref(), opts.measure)?;
        meta.created_at = meta.updated_at;
        Ok((meta, rows))
    }
    pub fn require_current(&self) -> BackendResult<()> {
        if !merkle::supported(self.merkle_version) {
            return Err(DsfError::NeedsRehash { id: self.id() });
        }
        Ok(())
    }
    fn refresh(
        &mut self,
        old: &[FileRow],
        opts: HashOptions<'_>,
        db: Option<&std::path::Path>,
        listed: Option<&[merkle::ListedFile]>,
        measure: bool,
    ) -> BackendResult<Vec<FileRow>> {
        if !self.busy_status.is_shared() {
            return Err(DsfError::Busy {
                id: self.id(),
                status: self.busy_status,
            });
        }
        let checkpoint = db
            .map(|path| merkle::Checkpoint::open(path, self.id(), &self.path))
            .transpose()?;
        // A registration made from a file list keeps the SHA-256 leaf rule on
        // every later update. Everything else uses the default rule.
        let version = if listed.is_some() || self.merkle_version == merkle::SHA256_LEAVES {
            self.sha256_enabled = true;
            merkle::SHA256_LEAVES
        } else {
            merkle::VERSION
        };
        let plan = merkle::Plan {
            version,
            listed,
            measure,
        };
        let (hash, rows) = FileMerkleTree::new(self.path.clone())?.calculate_plan(
            old,
            opts,
            self.sha256_enabled,
            checkpoint.as_ref(),
            plan,
        )?;
        self.hash = hashres_to_hex(hash);
        self.merkle_version = version;
        self.file_count = Some(rows.iter().filter(|r| r.is_payload()).count() as u64);
        self.total_bytes = Some(rows.iter().filter(|r| r.is_payload()).map(|r| r.size).sum());
        self.updated_at = Some(now());
        self.content_updated_at = Some(crate::utils::content_stamp());
        Ok(rows)
    }
    pub fn recorded(&self) -> DataSetStatus {
        if !merkle::supported(self.merkle_version) {
            return DataSetStatus::Unverified;
        }
        match self.last_verify_status.as_deref() {
            Some("healthy") => DataSetStatus::Healthy,
            Some("broken") => DataSetStatus::Broken,
            Some("broken_deps") => DataSetStatus::BrokenDeps,
            _ => DataSetStatus::Unverified,
        }
    }

    fn merge_owner_name(nickname: Option<String>) -> Result<String, MetaDataError> {
        let linux_user = get_username()?;

        let linux_user = linux_user.trim();
        if linux_user.is_empty() {
            return Err(MetaDataError::OwnerResolveFailed(
                "OS username is empty".to_string(),
            ));
        }

        let nick = nickname.unwrap_or_default().trim().to_string();
        if nick.is_empty() {
            return Ok(linux_user.to_string());
        }

        if nick.contains('$') {
            return Err(MetaDataError::InvalidNickname(
                "nickname must not contain '$'".to_string(),
            ));
        }

        let is_valid = nick
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-');

        if !is_valid {
            return Err(MetaDataError::InvalidNickname(
                "nickname can only contain [a-zA-Z0-9._-]".to_string(),
            ));
        }

        if nick.len() > 32 {
            return Err(MetaDataError::InvalidNickname(
                "nickname length must be <= 32".to_string(),
            ));
        }

        Ok(format!("{linux_user}${nick}"))
    }
}

/// Runtime dataset struct
#[derive(Debug)]
pub struct DSFDataSet {
    pub metadata: MetaData,
    pub detailed_status: DataSetVerifyRes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataSetStatus {
    Healthy,
    Broken,
    BrokenDeps,
    Unverified,
    Busy(DataSetBusyStatus),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DataSetBusyStatus {
    #[default]
    Free,
    Reading,
    Modifying,
    Deleting,
    Creating,
    /// dsf is building or replacing the baseline: register, update.
    Registering,
    /// dsf is reading every file to compare it with the baseline.
    Verifying,
}
impl DataSetBusyStatus {
    /// Shared holds only read the data: the baseline may still be verified or
    /// refreshed. Every other hold is exclusive and fences content operations.
    pub fn is_shared(&self) -> bool {
        matches!(self, Self::Free | Self::Reading | Self::Verifying)
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            DataSetBusyStatus::Free => "free",
            DataSetBusyStatus::Reading => "reading",
            DataSetBusyStatus::Modifying => "modifying",
            DataSetBusyStatus::Deleting => "deleting",
            DataSetBusyStatus::Creating => "creating",
            DataSetBusyStatus::Registering => "registering",
            DataSetBusyStatus::Verifying => "verifying",
        }
    }
}
impl fmt::Display for DataSetBusyStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl std::str::FromStr for DataSetBusyStatus {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "free" => Ok(DataSetBusyStatus::Free),
            "reading" => Ok(DataSetBusyStatus::Reading),
            "modifying" => Ok(DataSetBusyStatus::Modifying),
            "deleting" => Ok(DataSetBusyStatus::Deleting),
            "creating" => Ok(DataSetBusyStatus::Creating),
            "registering" => Ok(DataSetBusyStatus::Registering),
            "verifying" => Ok(DataSetBusyStatus::Verifying),
            _ => Err(()),
        }
    }
}

impl DataSetStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DataSetStatus::Healthy => "healthy",
            DataSetStatus::Broken => "broken",
            DataSetStatus::BrokenDeps => "broken_deps",
            DataSetStatus::Unverified => "unverified",
            // 穷举嵌套的 Busy 状态，保持高效的 &'static str 返回
            DataSetStatus::Busy(DataSetBusyStatus::Free) => "free",
            DataSetStatus::Busy(DataSetBusyStatus::Reading) => "busy_reading",
            DataSetStatus::Busy(DataSetBusyStatus::Modifying) => "busy_modifying",
            DataSetStatus::Busy(DataSetBusyStatus::Deleting) => "busy_deleting",
            DataSetStatus::Busy(DataSetBusyStatus::Creating) => "busy_creating",
            DataSetStatus::Busy(DataSetBusyStatus::Registering) => "busy_registering",
            DataSetStatus::Busy(DataSetBusyStatus::Verifying) => "busy_verifying",
        }
    }
}

/// 实现 Display trait。这样你就可以直接对 DataSetStatus 使用 .to_string() 或者在 println!("{}", status) 中使用了。
impl fmt::Display for DataSetStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

impl Serialize for DataSetStatus {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Modified {
    pub path: String,
    pub old_size: u64,
    pub new_size: u64,
}
#[derive(Debug, Clone, Default, Serialize)]
pub struct DiffReport {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<Modified>,
    pub type_changed: Vec<String>,
}
impl DiffReport {
    pub fn between(before: &[FileRow], after: &[FileRow]) -> Self {
        let mut old: BTreeMap<_, _> = before.iter().map(|r| (&r.rel_path, r)).collect();
        let mut report = Self::default();
        for row in after {
            let path = display_path(&row.rel_path);
            match old.remove(&row.rel_path) {
                None => report.added.push(path),
                Some(r) if r.entry_type != row.entry_type => report.type_changed.push(path),
                Some(r) if r.entry_type != EntryType::Dir && r.content_hash != row.content_hash => {
                    report.modified.push(Modified {
                        path,
                        old_size: r.size,
                        new_size: row.size,
                    })
                }
                _ => {}
            }
        }
        report.removed = old.keys().map(|p| display_path(p)).collect();
        report
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct DataSetVerifyRes {
    pub status: DataSetStatus,
    pub dep_status: Vec<DataSetStatus>,
    pub mode: VerifyMode,
    pub diff: Option<DiffReport>,
}
impl Default for DataSetVerifyRes {
    fn default() -> Self {
        Self {
            status: DataSetStatus::Unverified,
            dep_status: vec![],
            mode: VerifyMode::Full,
            diff: None,
        }
    }
}
/// Ends a mark made by `hold`. One that cannot be removed stays visible as
/// activity, where `dsf unlock` clears it.
pub(crate) fn release(backend: Option<BackendRef>, held: Option<&MetaData>) {
    if let (Some(be), Some(held)) = (backend, held)
        && let Err(e) = be.unlock(held)
    {
        log::warn!("Could not release {}: {e}", held.id());
    }
}
impl DSFDataSet {
    pub(crate) fn load_from_id(id: &str, backend: BackendRef) -> BackendResult<Self> {
        let metadata = backend.get_metadata(id)?;
        let detailed_status = DataSetVerifyRes {
            status: metadata.recorded(),
            mode: if metadata.last_verify_mode.as_deref() == Some("quick") {
                VerifyMode::Quick
            } else {
                VerifyMode::Full
            },
            ..Default::default()
        };
        Ok(Self {
            metadata,
            detailed_status,
        })
    }
    pub(crate) fn verify_single(
        &mut self,
        show_diff: bool,
        deps: &[DataSetStatus],
        backend: Option<BackendRef>,
        opts: HashOptions<'_>,
    ) -> BackendResult<DataSetVerifyRes> {
        let m = &mut self.metadata;
        m.require_current()?;
        let mut result = DataSetVerifyRes {
            mode: opts.mode,
            dep_status: deps.to_vec(),
            ..Default::default()
        };
        if !m.busy_status.is_shared() {
            result.status = DataSetStatus::Busy(m.busy_status);
        } else {
            let old = if let Some(be) = backend
                && (show_diff || opts.mode == VerifyMode::Quick)
            {
                be.list_files(&m.id())?
            } else {
                Vec::new()
            };
            // Shown as activity while every file is read. A reader that cannot
            // write the registry verifies unmarked.
            let held = match backend {
                Some(be) if opts.mode == VerifyMode::Full => {
                    be.hold(m, DataSetBusyStatus::Verifying).unwrap_or_default()
                }
                _ => None,
            };
            let measured = FileMerkleTree::new(m.path.clone())
                .and_then(|tree| tree.calculate_as(m.merkle_version, &old, opts));
            release(backend, held.as_ref());
            let (hash, rows) = measured?;
            result.status = if hashres_to_hex(hash) != m.hash {
                if show_diff {
                    result.diff = Some(DiffReport::between(&old, &rows));
                }
                DataSetStatus::Broken
            } else if deps.iter().any(|s| *s != DataSetStatus::Healthy) {
                DataSetStatus::BrokenDeps
            } else {
                DataSetStatus::Healthy
            };
            let at = now();
            if let Some(be) = backend {
                // A read-only global reader can verify data but cannot publish the result.
                match be.record_verify(m, result.status.as_str(), opts.mode.as_str(), at) {
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        log::warn!("Could not save verification for {}: {e}", m.id())
                    }
                    Err(e) => return Err(e),
                    Ok(()) => {
                        m.last_verified_at = Some(at);
                        m.last_verify_status = Some(result.status.to_string());
                        m.last_verify_mode = Some(opts.mode.as_str().into());
                        // Every file was just read and matched: digests the caller
                        // supplied are now measured. The root hash is unchanged.
                        if opts.mode == VerifyMode::Full
                            && m.merkle_version == merkle::SHA256_LEAVES
                            && hashres_to_hex(hash) == m.hash
                        {
                            be.mark_measured(m)?;
                        }
                    }
                }
            }
        }
        self.detailed_status = result.clone();
        Ok(result)
    }
    pub(crate) fn refresh_and_commit(
        &mut self,
        be: BackendRef,
        mut opts: HashOptions<'_>,
    ) -> BackendResult<()> {
        let m = &mut self.metadata;
        if !merkle::supported(m.merkle_version) {
            opts.mode = VerifyMode::Full;
        }
        let before = m.clone();
        let old = be.list_files(&m.id())?;
        let db = be.db_path()?;
        // Nobody else replaces the baseline meanwhile. A dataset that is being
        // read keeps the mark of its reader.
        let held = if m.busy_status == DataSetBusyStatus::Free {
            be.hold(m, DataSetBusyStatus::Registering)?
        } else {
            None
        };
        let rows = m.refresh(&old, opts, Some(db), None, false);
        release(Some(be), held.as_ref());
        let rows = rows?;
        m.last_verified_at = m.updated_at;
        m.last_verify_status = Some("healthy".into());
        m.last_verify_mode = Some(opts.mode.as_str().into());
        be.write_dataset(m, &rows, WriteMode::Update(&before))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use tempfile::tempdir;

    /// 辅助函数：快速在临时目录搭建一个模拟的 MetaData
    fn create_mock_metadata(busy: DataSetBusyStatus) -> (MetaData, tempfile::TempDir) {
        let dir = tempdir().expect("Failed to create temp dir");
        let ds_path = dir.path().join("data");
        let script_path = dir.path().join("script.py");

        std::fs::create_dir(&ds_path).unwrap();
        let mut file = File::create(ds_path.join("file1.txt")).unwrap();
        writeln!(file, "hello dataspringflow").unwrap();

        File::create(&script_path).unwrap();

        let (mut meta, _) = MetaData::new(
            crate::service::RegisterOptions {
                name: "test_ds".into(),
                tag: "v1".into(),
                path: ds_path,
                script_path,
                ..Default::default()
            },
            dir.path().join("desc.md"),
            Default::default(),
        )
        .unwrap();
        meta.busy_status = busy;
        (meta, dir)
    }

    #[test]
    fn test_verify_single_bridges_free_and_reading_to_healthy() {
        // 1. 测试 Free 状态
        let (meta_free, _dir1) = create_mock_metadata(DataSetBusyStatus::Free);
        let mut ds_free = DSFDataSet {
            metadata: meta_free,
            detailed_status: DataSetVerifyRes::default(),
        };
        let res_free = ds_free
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res_free.status,
            DataSetStatus::Healthy,
            "BusyStatus::Free must bridge to DataSetStatus::Healthy when hash is intact"
        );

        // 2. 测试 Reading 状态
        let (meta_reading, _dir2) = create_mock_metadata(DataSetBusyStatus::Reading);
        let mut ds_reading = DSFDataSet {
            metadata: meta_reading,
            detailed_status: DataSetVerifyRes::default(),
        };
        let res_reading = ds_reading
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res_reading.status,
            DataSetStatus::Healthy,
            "BusyStatus::Reading must also bridge to DataSetStatus::Healthy"
        );
    }

    #[test]
    fn test_verify_single_fences_modifying_status() {
        let (meta_mod, _dir) = create_mock_metadata(DataSetBusyStatus::Modifying);
        let mut ds_mod = DSFDataSet {
            metadata: meta_mod,
            detailed_status: DataSetVerifyRes::default(),
        };

        // 即使底层文件完全合法，只要标记为 Modifying，就必须立刻短路返回 Busy
        let res = ds_mod
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res.status,
            DataSetStatus::Busy(DataSetBusyStatus::Modifying),
            "Modifying status must short-circuit and NOT return Healthy"
        );
    }

    /// 【TDD 目标测试】
    /// 这个测试目前会在你的代码上失败！你必须去修改 refresh_hash_and_merkle 使该测试通过！
    #[test]
    fn test_tdd_refresh_and_commit_must_reject_when_dataset_is_busy() {
        let (meta_mod, _dir) = create_mock_metadata(DataSetBusyStatus::Modifying);
        let mut ds_mod = DSFDataSet {
            metadata: meta_mod,
            detailed_status: DataSetVerifyRes::default(),
        };

        // 尝试在一个正在被“修改中”的数据集上刷新 Hash，系统应当直接拒绝！
        let result = ds_mod
            .metadata
            .refresh(&[], Default::default(), None, None, false);

        assert!(
            result.is_err(),
            "SECURITY VULNERABILITY: refresh_hash_and_merkle must return an Err when busy_status is Modifying/Creating/Deleting!"
        );

        if let Err(err) = result {
            assert_eq!(
                err.kind(),
                io::ErrorKind::ResourceBusy,
                "Error kind should be ResourceBusy"
            );
        }
    }

    #[test]
    fn test_verify_single_fences_creating_and_deleting_statuses() {
        // 覆盖 Creating 状态的栅栏拦截
        let (meta_creating, _dir1) = create_mock_metadata(DataSetBusyStatus::Creating);
        let mut ds_creating = DSFDataSet {
            metadata: meta_creating,
            detailed_status: DataSetVerifyRes::default(),
        };
        let res_creating = ds_creating
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res_creating.status,
            DataSetStatus::Busy(DataSetBusyStatus::Creating),
            "BusyStatus::Creating 应该被拦下并返回对应 Busy 状态"
        );

        // 覆盖 Deleting 状态的栅栏拦截
        let (meta_deleting, _dir2) = create_mock_metadata(DataSetBusyStatus::Deleting);
        let mut ds_deleting = DSFDataSet {
            metadata: meta_deleting,
            detailed_status: DataSetVerifyRes::default(),
        };
        let res_deleting = ds_deleting
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res_deleting.status,
            DataSetStatus::Busy(DataSetBusyStatus::Deleting),
            "BusyStatus::Deleting 应该被拦下并返回对应 Busy 状态"
        );
    }

    #[test]
    fn test_verify_single_fenced_status_preserves_dependency_status_list() {
        // 验证由于 Busy 被 fence 拦截时，是否能正确传递和保留传入的依赖项校验结果
        let (meta_mod, _dir) = create_mock_metadata(DataSetBusyStatus::Modifying);
        let mut ds = DSFDataSet {
            metadata: meta_mod,
            detailed_status: DataSetVerifyRes::default(),
        };

        let mock_deps = vec![DataSetStatus::Healthy, DataSetStatus::BrokenDeps];
        let res = ds
            .verify_single(false, &mock_deps, None, Default::default())
            .unwrap();

        assert_eq!(
            res.status,
            DataSetStatus::Busy(DataSetBusyStatus::Modifying)
        );
        assert_eq!(
            res.dep_status, mock_deps,
            "被栅栏拦截时，返回的 dep_status 列表中必须完整保留传入的依赖状态"
        );
    }

    #[test]
    fn test_verify_single_returns_broken_when_file_tampered() {
        // Corner Case: 在 Free 状态下，文件内容被物理篡改后，必须返回 Broken
        let (meta, dir) = create_mock_metadata(DataSetBusyStatus::Free);

        // 往原本的 file1.txt 中追加脏数据，破化原本的 Merkle 树 Hash
        let file_path = dir.path().join("data").join("file1.txt");
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&file_path)
            .unwrap();
        writeln!(file, "tampered content!").unwrap();

        let mut ds = DSFDataSet {
            metadata: meta,
            detailed_status: DataSetVerifyRes::default(),
        };

        let res = ds
            .verify_single(false, &[], None, Default::default())
            .unwrap();
        assert_eq!(
            res.status,
            DataSetStatus::Broken,
            "当数据集状态为 Free 但文件 Hash 不匹配时，应当返回 Broken"
        );
    }

    #[test]
    fn test_verify_single_returns_broken_deps_when_dependency_unhealthy() {
        // Corner Case: 自身 Hash 完好且空闲，但上一级依赖破损（不等于 Healthy），必须返回 BrokenDeps
        let (meta, _dir) = create_mock_metadata(DataSetBusyStatus::Free);
        let mut ds = DSFDataSet {
            metadata: meta,
            detailed_status: DataSetVerifyRes::default(),
        };

        let bad_deps = vec![DataSetStatus::Healthy, DataSetStatus::Broken];
        let res = ds
            .verify_single(false, &bad_deps, None, Default::default())
            .unwrap();

        assert_eq!(
            res.status,
            DataSetStatus::BrokenDeps,
            "自身完好但依赖项包含非 Healthy 状态时，必须返回 BrokenDeps"
        );
    }
}
