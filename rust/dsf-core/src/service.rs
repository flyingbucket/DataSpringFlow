use crate::{
    DsfError,
    backend::{
        BackendAddr, BackendRef, BackendResult as Result, ReferenceReport, ScopedMetaData,
        StackedBackend, WriteMode,
    },
    core::{DSFDataSet, DataSetBusyStatus, DataSetStatus, DataSetVerifyRes, MetaData},
    dag::DatasetGraph,
    merkle::{Extra, FileRow, HashOptions, VerifyMode},
    utils::*,
};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

mod description;
mod profiles;
mod promote;
mod views;
pub use promote::{KEEP_WARNING, PromoteCheck, PromoteOptions, PromoteOutcome, PromoteResult};

fn initial_description(id: &str) -> String {
    format!("# {id}\n\n<!-- TODO: add dataset description -->\n")
}
fn remove_template(path: &Path, id: &str) {
    if path.symlink_metadata().is_ok_and(|m| m.is_file())
        && fs::read(path).is_ok_and(|bytes| {
            bytes == initial_description(id).as_bytes() || description::intact(&bytes)
        })
    {
        if let Err(e) = fs::remove_file(path) {
            log::warn!("Could not remove {}: {e}", path.display());
        }
    } else if path.exists() {
        log::warn!("Keeping edited description {}", path.display());
    }
}
fn description_name(id: &str) -> String {
    if id.len() > 250 {
        format!("{}.md", blake3::hash(id.as_bytes()).to_hex())
    } else {
        format!("{id}.md")
    }
}

pub struct DSFService {
    backend: StackedBackend,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DepsCheck {
    None,
    Recorded,
    Quick,
    #[default]
    Full,
}
impl std::str::FromStr for DepsCheck {
    type Err = DsfError;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "none" => Ok(Self::None),
            "recorded" => Ok(Self::Recorded),
            "quick" => Ok(Self::Quick),
            "full" => Ok(Self::Full),
            _ => Err(DsfError::InvalidInput(
                "deps-check must be none, recorded, quick or full".into(),
            )),
        }
    }
}
#[derive(Debug, Clone, Default, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterOptions {
    pub name: String,
    pub tag: String,
    pub path: PathBuf,
    pub description_path: Option<PathBuf>,
    pub script_path: PathBuf,
    pub owner_nickname: Option<String>,
    #[serde(default)]
    pub dependencies: Vec<String>,
    #[serde(default)]
    pub force_heal: bool,
    #[serde(skip)]
    pub overwrite: bool,
    /// Compute SHA-256 alongside BLAKE3 during registration and subsequent updates.
    #[serde(default)]
    pub sha256: bool,
    #[serde(default = "recorded")]
    pub deps_check: DepsCheck,
    pub script_commit: Option<String>,
    #[serde(default)]
    pub extra: Extra,
    /// The complete list of regular files, each with or without a SHA-256.
    /// Listed digests are taken as given. See `merkle::ListedFile`.
    #[serde(default)]
    pub files: Option<FileList>,
    /// With `files`: read every file and compare it with its listed digest.
    #[serde(default)]
    pub measure: bool,
}
/// A file list given inline, or as the path of a JSONL file with one entry per line.
#[derive(Debug, Clone)]
pub enum FileList {
    Path(PathBuf),
    Rows(Vec<crate::merkle::ListedFile>),
}
// Not an untagged derive: that would hide which entry or field is wrong.
impl<'de> serde::Deserialize<'de> for FileList {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(path) => Ok(Self::Path(path.into())),
            rows @ serde_json::Value::Array(_) => serde_json::from_value(rows)
                .map(Self::Rows)
                .map_err(|e| D::Error::custom(format!("file list: {e}"))),
            _ => Err(D::Error::custom(
                "files must be a list of entries or the path of a JSONL file",
            )),
        }
    }
}
impl FileList {
    pub fn load(self) -> Result<Vec<crate::merkle::ListedFile>> {
        let path = match self {
            Self::Rows(rows) => return Ok(rows),
            Self::Path(path) => path,
        };
        let mut rows = Vec::new();
        for (i, line) in fs::read_to_string(&path)?.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            rows.push(serde_json::from_str(line).map_err(|e| {
                DsfError::InvalidInput(format!("{} line {}: {e}", path.display(), i + 1))
            })?);
        }
        Ok(rows)
    }
}
#[derive(serde::Serialize, Default, Debug)]
pub struct ContentGroup {
    pub hash: String,
    pub a: Vec<String>,
    pub b: Vec<String>,
}
#[derive(serde::Serialize, Default, Debug)]
pub struct Comparison {
    pub shared: Vec<ContentGroup>,
    pub only_a: Vec<ContentGroup>,
    pub only_b: Vec<ContentGroup>,
    pub duplicates_a: Vec<Vec<String>>,
    pub duplicates_b: Vec<Vec<String>>,
}
fn recorded() -> DepsCheck {
    DepsCheck::Recorded
}
#[derive(serde::Serialize)]
pub struct RegistryEntry {
    pub extra: Extra,
    pub id: String,
    pub path: PathBuf,
    pub file_count: Option<u64>,
    pub total_bytes: Option<u64>,
    pub last_verified_at: Option<i64>,
    pub last_verify_status: Option<String>,
}
impl From<MetaData> for RegistryEntry {
    fn from(m: MetaData) -> Self {
        Self {
            id: m.id(),
            path: m.path,
            file_count: m.file_count,
            total_bytes: m.total_bytes,
            last_verified_at: m.last_verified_at,
            last_verify_status: m.last_verify_status,
            extra: m.extra,
        }
    }
}
impl DSFService {
    pub fn jobs(&self) -> usize {
        self.backend.jobs
    }
    pub fn list_registry(
        &self,
        target: Option<&BackendAddr>,
        prefix: Option<&str>,
    ) -> Result<Vec<RegistryEntry>> {
        let scope = if matches!(target, Some(BackendAddr::Global { .. })) {
            crate::view::Scope::Global
        } else {
            crate::view::Scope::Private
        };
        self.backend.get_backend_by_addr(target)?;
        let mut rows: Vec<_> = self
            .backend
            .list_scoped(scope)?
            .into_iter()
            .map(|m| RegistryEntry::from(m.1))
            .filter(|m| prefix.is_none_or(|p| m.id.starts_with(p)))
            .collect();
        rows.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(rows)
    }
    pub fn relocate(
        &self,
        id: &str,
        path: &Path,
        target: Option<&BackendAddr>,
        opts: HashOptions<'_>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        let meta = be.get_metadata(id)?;
        meta.require_current()?;
        if meta.busy_status != DataSetBusyStatus::Free {
            return Err(DsfError::Busy {
                id: id.to_owned(),
                status: meta.busy_status,
            });
        }
        let path = std::path::absolute(path)?;
        let rows = be.list_files(id)?;
        let tree = crate::merkle::FileMerkleTree::new(path.clone())?;
        promote::match_manifest(&tree.entries, &rows, opts.mode == VerifyMode::Quick)?;
        if opts.mode == VerifyMode::Full {
            let (hash, new) = tree.calculate_as(meta.merkle_version, &[], self.options(opts))?;
            if hashres_to_hex(hash) != meta.hash {
                let diff = crate::core::DiffReport::between(&rows, &new);
                return Err(DsfError::InvalidInput(format!(
                    "content mismatch: {}",
                    serde_json::to_string(&diff)?
                )));
            }
            be.relocate(&meta, &path, Some(&new))
        } else {
            be.relocate(&meta, &path, None)
        }
    }

    pub fn new(backend: StackedBackend) -> Self {
        Self { backend }
    }
    fn options<'a>(&self, mut opts: HashOptions<'a>) -> HashOptions<'a> {
        opts.jobs.get_or_insert(self.backend.jobs);
        opts
    }
    fn source(&self, id: &str, target: Option<&BackendAddr>) -> Result<BackendRef<'_>> {
        validate_dataset_id(id)?;
        if target.is_some() {
            self.backend.get_backend_by_addr(target)
        } else {
            self.backend.resolve_local_backend(id)
        }
    }
    pub fn query_meta(
        &self,
        id: &str,
        target: Option<&BackendAddr>,
    ) -> Result<Vec<ScopedMetaData>> {
        validate_dataset_id(id)?;
        self.backend.get_metadata(id, target)
    }
    pub fn mark_status(
        &self,
        id: &str,
        status: DataSetBusyStatus,
        target: Option<&BackendAddr>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        self.backend.mark_status(id, status, target)
    }
    pub fn register(&self, opts: RegisterOptions, target: Option<&BackendAddr>) -> Result<()> {
        self.register_with(opts, target, HashOptions::default())
    }
    pub fn register_with(
        &self,
        mut opts: RegisterOptions,
        target: Option<&BackendAddr>,
        options: HashOptions<'_>,
    ) -> Result<()> {
        use crate::backend::DatasetBackend;
        let be = self.backend.sqlite_by_addr(target)?;
        validate_name_tag(&opts.name, &opts.tag)?;
        let id = format!("{}@{}", opts.name, opts.tag);
        match be.get_metadata(&id) {
            // A first registration under way, or one that stopped: `hold` tells.
            Ok(m) if m.hash.is_empty() => {}
            Ok(m) if m.busy_status != DataSetBusyStatus::Free => {
                return Err(DsfError::Busy {
                    id,
                    status: m.busy_status,
                });
            }
            Ok(_) if !opts.overwrite => return Err(DsfError::AlreadyExists { id }),
            Ok(_) | Err(DsfError::DatasetNotFound { .. }) => {}
            Err(e) => return Err(e),
        }
        be.preflight_profile(&id, &opts.name, &opts.extra, &[])?;
        ensure_exists(&opts.path, "dataset path")?;
        ensure_exists(&opts.script_path, "script path")?;
        if let Some(path) = &opts.description_path {
            ensure_exists(path, "description path")?;
        }
        if opts.measure && opts.files.is_none() {
            return Err(DsfError::InvalidInput(
                "measure applies to a registration made from a file list".into(),
            ));
        }
        let mut options = self.options(options);
        self.check_dependencies(&opts, options)?;
        opts.path = std::path::absolute(&opts.path)?;
        opts.script_path = std::path::absolute(&opts.script_path)?;
        let auto = opts.description_path.is_none();
        let description = match &opts.description_path {
            Some(path) => std::path::absolute(path)?,
            None => std::path::absolute(
                be.db_path()?
                    .with_file_name("descriptions")
                    .join(description_name(&id)),
            )?,
        };
        let mode = if opts.overwrite {
            WriteMode::Overwrite
        } else {
            WriteMode::Create
        };
        options.mode = VerifyMode::Full;
        // Shown as activity from here on. A first registration has no row yet,
        // so `hold` puts a placeholder there; both are gone before the write.
        let held = be
            .hold(
                &MetaData {
                    name: opts.name.clone(),
                    tag: opts.tag.clone(),
                    path: opts.path.clone(),
                    script_path: opts.script_path.clone(),
                    description_path: description.clone(),
                    owner: crate::utils::get_username()?,
                    merkle_version: crate::merkle::VERSION,
                    ..Default::default()
                },
                DataSetBusyStatus::Registering,
            )?
            .ok_or_else(|| match be.get_metadata(&id) {
                Ok(m) if m.busy_status != DataSetBusyStatus::Free => DsfError::Busy {
                    id: id.clone(),
                    status: m.busy_status,
                },
                _ => DsfError::Changed { id: id.clone() },
            })?;
        let measured = MetaData::new_with_registry(opts, description, options, Some(be.db_path()?));
        crate::core::release(Some(be), Some(&held));
        let (meta, files) = measured?;
        let mut created = false;
        if auto {
            let content = self
                .generated_description(&meta, target)?
                .unwrap_or_else(|| initial_description(&id));
            let path = &meta.description_path;
            fs::create_dir_all(path.parent().unwrap())?;
            match fs::File::create_new(path) {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(content.as_bytes()) {
                        let _ = fs::remove_file(path);
                        return Err(e.into());
                    }
                    created = true;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && path.is_file() => {}
                Err(e) => return Err(e.into()),
            }
        }
        let result = be.write_dataset(&meta, &files, mode);
        if created
            && result.is_err()
            && matches!(be.get_metadata(&id), Err(DsfError::DatasetNotFound { .. }))
        {
            remove_template(&meta.description_path, &id);
        }
        result
    }
    fn check_dependencies(
        &self,
        opts: &RegisterOptions,
        mut options: HashOptions<'_>,
    ) -> Result<()> {
        for dep in &opts.dependencies {
            validate_dataset_id(dep)?;
        }
        let graph = DatasetGraph::from_root_with_deps(
            &opts.name,
            &opts.tag,
            &opts.dependencies,
            &self.backend,
        )
        .map_err(|e| match e {
            DsfError::DatasetNotFound { id } => {
                DsfError::InvalidInput(format!("Dependency dataset does not exist: {id}"))
            }
            _ => e,
        })?;
        graph.check_cycle()?;
        if opts.deps_check == DepsCheck::None {
            return Ok(());
        }
        options.mode = if opts.deps_check == DepsCheck::Quick {
            VerifyMode::Quick
        } else {
            VerifyMode::Full
        };
        for id in &opts.dependencies {
            let status = if opts.deps_check == DepsCheck::Recorded {
                let meta = &graph.datasets[id].metadata;
                meta.require_current()?;
                meta.recorded()
            } else {
                self.verify_deep_with(id, false, None, options)?.status
            };
            if status != DataSetStatus::Healthy {
                if !opts.force_heal
                    || status != DataSetStatus::Broken
                    || opts.deps_check == DepsCheck::Recorded
                {
                    return Err(DsfError::InvalidInput(format!(
                        "Unhealthy dependencies found: {id} is {status}. Verify or update the dependency first."
                    )));
                }
                let source = self.source(id, None)?;
                DSFDataSet::load_from_id(id, source)?.refresh_and_commit(source, options)?;
                if self.verify_deep_with(id, false, None, options)?.status != DataSetStatus::Healthy
                {
                    return Err(DsfError::InvalidInput(format!(
                        "Dependency tree of {id} is still unhealthy"
                    )));
                }
            }
        }
        Ok(())
    }
    pub fn update_merkle(&self, id: &str, target: Option<&BackendAddr>) -> Result<()> {
        self.update_with(id, target, Default::default())
    }
    pub fn update_with(
        &self,
        id: &str,
        target: Option<&BackendAddr>,
        opts: HashOptions<'_>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        let mut dataset = match DSFDataSet::load_from_id(id, be) {
            Err(DsfError::DatasetNotFound { .. })
                if target.is_none()
                    && self
                        .backend
                        .local_global_be
                        .as_ref()
                        .is_some_and(|(_, db)| {
                            crate::backend::DatasetBackend::get_metadata(db, id).is_ok()
                        }) =>
            {
                return Err(DsfError::InvalidInput(format!(
                    "{id} is registered globally. Use --global to update it."
                )));
            }
            result => result?,
        };
        dataset.refresh_and_commit(be, self.options(opts))
    }
    pub fn delete_metadata(
        &self,
        id: &str,
        force: bool,
        target: Option<&BackendAddr>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        if !force {
            let refs = if matches!(target, Some(BackendAddr::Global { .. })) {
                let report = self.check_is_referenced(id)?;
                if let Some(w) = report.warning {
                    log::warn!("{w}");
                }
                report.into_iter().map(|r| r.to_string()).collect()
            } else {
                be.check_is_referenced(id)?
            };
            if !refs.is_empty() {
                return Err(DsfError::InvalidInput(format!(
                    "Deletion blocked, dataset is referenced by: {refs:?}. Use force=true."
                )));
            }
        }
        let meta = be.get_metadata(id)?;
        be.delete_metadata(id)?;
        let expected = std::path::absolute(
            be.db_path()?
                .with_file_name("descriptions")
                .join(description_name(id)),
        )?;
        if meta.description_path == expected {
            remove_template(&expected, id);
        } else {
            log::warn!("Keeping description {}", meta.description_path.display());
        }
        Ok(())
    }
    pub fn verify_deep(
        &self,
        id: &str,
        show_diff: bool,
        target: Option<&BackendAddr>,
    ) -> Result<DataSetVerifyRes> {
        self.verify_deep_with(id, show_diff, target, Default::default())
    }
    pub fn verify_deep_with(
        &self,
        id: &str,
        show_diff: bool,
        target: Option<&BackendAddr>,
        opts: HashOptions<'_>,
    ) -> Result<DataSetVerifyRes> {
        let root = self.source(id, target)?;
        root.get_metadata(id)?.require_current()?;
        let mut graph = DatasetGraph::build(id, &self.backend, Some(root), None)?;
        graph.verify_subgraph(id, show_diff, &self.backend, Some(root), self.options(opts))
    }
    pub fn verify_self(
        &self,
        id: &str,
        show_diff: bool,
        target: Option<&BackendAddr>,
    ) -> Result<DataSetVerifyRes> {
        self.verify_self_with(id, show_diff, target, Default::default())
    }
    pub fn verify_self_with(
        &self,
        id: &str,
        show_diff: bool,
        target: Option<&BackendAddr>,
        opts: HashOptions<'_>,
    ) -> Result<DataSetVerifyRes> {
        let be = self.source(id, target)?;
        DSFDataSet::load_from_id(id, be)?.verify_single(
            show_diff,
            &[],
            Some(be),
            self.options(opts),
        )
    }
    pub fn list_all_metadata(&self) -> Result<Vec<ScopedMetaData>> {
        self.backend.list_all_metadata()
    }
    /// Equal stamps mean `list_all_metadata` would answer the same: a caller
    /// that keeps the list can ask this, which reads no rows, before every use.
    pub fn change_stamp(&self) -> Result<Vec<i64>> {
        Ok(self.backend.change_stamp()?)
    }
    pub fn check_is_referenced(&self, id: &str) -> Result<ReferenceReport> {
        validate_dataset_id(id)?;
        self.backend.check_is_referenced(id)
    }
    pub fn global_addr(&self) -> Result<BackendAddr> {
        let (addr, _) = self
            .backend
            .local_global_be
            .as_ref()
            .ok_or(DsfError::BackendNotFound)?;
        Ok(BackendAddr::Global { addr: addr.clone() })
    }
    pub fn saved_graph(&self, id: &str, target: Option<&BackendAddr>) -> Result<DatasetGraph> {
        validate_dataset_id(id)?;
        let root = target
            .map(|t| self.backend.get_backend_by_addr(Some(t)))
            .transpose()?;
        let g = DatasetGraph::build(id, &self.backend, root, None)?;
        g.check_cycle()?;
        Ok(g)
    }
    pub fn query_dependency_graph(
        &self,
        id: &str,
        verify: Option<VerifyMode>,
    ) -> Result<DatasetGraph> {
        let mut g = self.saved_graph(id, None)?;
        if let Some(mode) = verify {
            g.verify_subgraph(
                id,
                false,
                &self.backend,
                None,
                self.options(HashOptions {
                    mode,
                    ..Default::default()
                }),
            )?;
        }
        Ok(g)
    }
    pub fn list_files(&self, id: &str, target: Option<&BackendAddr>) -> Result<Vec<FileRow>> {
        let be = self.source(id, target)?;
        be.get_metadata(id)?.require_current()?;
        be.list_files(id)
    }
    pub fn set_extra(&self, id: &str, extra: Extra, target: Option<&BackendAddr>) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        be.set_extra(id, extra)
    }
    pub fn activity(&self, id: &str, target: Option<&BackendAddr>) -> Result<MetaData> {
        validate_dataset_id(id)?;
        self.backend.get_backend_by_addr(target)?.get_metadata(id)
    }
    pub fn unlock(&self, expected: &MetaData, target: Option<&BackendAddr>) -> Result<()> {
        validate_dataset_id(&expected.id())?;
        self.backend.get_backend_by_addr(target)?.unlock(expected)
    }
    pub fn set_file_extra(
        &self,
        id: &str,
        changes: &[(PathBuf, Extra)],
        target: Option<&BackendAddr>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        be.get_metadata(id)?.require_current()?;
        be.set_file_extra(id, changes)
    }
    pub fn merge_file_extra(
        &self,
        id: &str,
        changes: &[(PathBuf, Extra)],
        target: Option<&BackendAddr>,
    ) -> Result<()> {
        validate_dataset_id(id)?;
        let be = self.backend.get_backend_by_addr(target)?;
        be.get_metadata(id)?.require_current()?;
        be.write_file_extra(id, changes, true)
    }
    pub fn compare(&self, a: &str, b: &str) -> Result<Comparison> {
        let mut groups = BTreeMap::new();
        let mut sides = Vec::new();
        for (id, left) in [(a, true), (b, false)] {
            let (id, source) = match id.strip_prefix("global:") {
                Some(id) => (
                    id,
                    Some(BackendAddr::Global {
                        addr: crate::backend::GlobalBackendAddr::Sqlite {
                            config_path: crate::config::GLOBAL_CONFIG.into(),
                        },
                    }),
                ),
                None => (id, None),
            };
            let version = self
                .source(id, source.as_ref())?
                .get_metadata(id)?
                .merkle_version;
            let rows: Vec<_> = self
                .list_files(id, source.as_ref())?
                .into_iter()
                .filter(|r| r.is_payload())
                .collect();
            sides.push((id.to_owned(), left, version, rows));
        }
        // Leaf digests of different hash rules are not comparable. Across rules,
        // content is matched by SHA-256, which both sides must then record.
        let by_sha256 = sides[0].2 != sides[1].2;
        for (id, left, _, rows) in sides {
            for row in rows {
                let key = if by_sha256 {
                    row.sha256.ok_or_else(|| {
                        DsfError::InvalidInput(format!(
                            "{id} uses another hash rule and has no SHA-256 for {}. Update it with SHA-256 enabled to compare.",
                            display_path(&row.rel_path)
                        ))
                    })?
                } else {
                    row.content_hash
                };
                let g = groups.entry(key).or_insert_with(|| ContentGroup {
                    hash: hashres_to_hex(key),
                    ..Default::default()
                });
                let paths = if left { &mut g.a } else { &mut g.b };
                paths.push(display_path(&row.rel_path));
            }
        }
        let mut report = Comparison::default();
        for g in groups.into_values() {
            if g.a.len() > 1 {
                report.duplicates_a.push(g.a.clone());
            }
            if g.b.len() > 1 {
                report.duplicates_b.push(g.b.clone());
            }
            if g.a.is_empty() {
                report.only_b.push(g)
            } else if g.b.is_empty() {
                report.only_a.push(g)
            } else {
                report.shared.push(g)
            }
        }
        Ok(report)
    }
}
