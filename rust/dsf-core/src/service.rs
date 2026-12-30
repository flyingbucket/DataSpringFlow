use crate::{
    DsfError,
    backend::{
        BackendAddr, BackendRef, BackendResult as Result, ReferenceReport, ScopedMetaData,
        StackedBackend, WriteMode,
    },
    core::{DSFDataSet, DataSetBusyStatus, DataSetStatus, DataSetVerifyRes, MetaData},
    dag::DatasetGraph,
    merkle::{EntryType, Extra, FileRow, HashOptions, VerifyMode},
    utils::*,
};
use std::{collections::BTreeMap, io::Write, path::PathBuf};

mod promote;
pub use promote::{KEEP_WARNING, PromoteCheck, PromoteOptions, PromoteOutcome, PromoteResult};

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, Default)]
pub struct RegisterOptions {
    pub name: String,
    pub tag: String,
    pub path: PathBuf,
    pub description_path: Option<PathBuf>,
    pub script_path: PathBuf,
    pub owner_nickname: Option<String>,
    pub dependencies: Vec<String>,
    pub force_heal: bool,
    pub overwrite: bool,
    /// Compute SHA-256 alongside BLAKE3 during registration and subsequent updates.
    pub sha256: bool,
    pub deps_check: DepsCheck,
    pub script_commit: Option<String>,
    pub extra: Extra,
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
impl DSFService {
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
        opts: RegisterOptions,
        target: Option<&BackendAddr>,
        options: HashOptions<'_>,
    ) -> Result<()> {
        let be = self.backend.get_backend_by_addr(target)?;
        validate_name_tag(&opts.name, &opts.tag)?;
        let id = format!("{}@{}", opts.name, opts.tag);
        match be.get_metadata(&id) {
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
        ensure_exists(&opts.path, "dataset path")?;
        ensure_exists(&opts.script_path, "script path")?;
        if let Some(path) = &opts.description_path {
            ensure_exists(path, "description path")?;
        }
        let mut options = self.options(options);
        self.check_dependencies(&opts, options)?;
        let description = if let Some(path) = &opts.description_path {
            path.clone()
        } else {
            let dir = be.db_path()?.with_file_name("descriptions");
            std::fs::create_dir_all(&dir)?;
            let path = dir.join(description_name(&id));
            match std::fs::File::create_new(&path) {
                Ok(mut file) => writeln!(file, "# {id}\n\n<!-- TODO: add dataset description -->")?,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
            path
        };
        let mode = if opts.overwrite {
            WriteMode::Overwrite
        } else {
            WriteMode::Create
        };
        options.mode = VerifyMode::Full;
        let (meta, files) = MetaData::new(opts, description, options)?;
        be.write_dataset(&meta, &files, mode)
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
        DSFDataSet::load_from_id(id, be)?.refresh_and_commit(be, self.options(opts))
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
        be.delete_metadata(id)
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
    pub fn check_is_referenced(&self, id: &str) -> Result<ReferenceReport> {
        validate_dataset_id(id)?;
        self.backend.check_is_referenced(id)
    }
    pub fn query_dependency_graph(
        &self,
        id: &str,
        verify: Option<VerifyMode>,
    ) -> Result<DatasetGraph> {
        validate_dataset_id(id)?;
        let mut g = DatasetGraph::from_root(id, &self.backend)?;
        g.check_cycle()?;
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
    pub fn compare(&self, a: &str, b: &str) -> Result<Comparison> {
        let mut groups = BTreeMap::new();
        for (id, left) in [(a, true), (b, false)] {
            for row in self
                .list_files(id, None)?
                .into_iter()
                .filter(|r| r.entry_type == EntryType::File)
            {
                let g = groups
                    .entry(row.content_hash)
                    .or_insert_with(|| ContentGroup {
                        hash: hashres_to_hex(row.content_hash),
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
