use super::{DSFService, description_name};
use crate::{
    DsfError,
    backend::{
        BackendResult as Result, DatasetBackend, GlobalBackendAddr, SqliteBackend, StackedBackend,
        WriteMode, effective_config,
    },
    config::{AppConfig, Groups},
    core::{DataSetBusyStatus, MetaData},
    dag::DatasetGraph,
    merkle::{self, FileRow},
    utils::validate_dataset_id,
};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    ffi::CString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};

pub const KEEP_WARNING: &str = "保留的私有登记会遮蔽全局登记。后续默认 update 和 verify 只作用于私有副本，两份记录可能逐渐不一致。";

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromoteCheck {
    None,
    #[default]
    Quick,
}
impl std::str::FromStr for PromoteCheck {
    type Err = DsfError;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "none" => Ok(Self::None),
            "quick" => Ok(Self::Quick),
            _ => Err(DsfError::InvalidInput("check must be none or quick".into())),
        }
    }
}

#[derive(Default, Debug, Clone, Copy)]
pub struct PromoteOptions {
    pub keep: bool,
    pub check: PromoteCheck,
    pub dry_run: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PromoteOutcome {
    Moved,
    AlreadyGlobal,
    Rejected,
}

#[derive(Debug, Serialize)]
pub struct PromoteResult {
    pub id: String,
    pub outcome: PromoteOutcome,
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn denied(msg: impl Into<String>) -> DsfError {
    DsfError::PermissionDenied {
        message: msg.into(),
    }
}

pub(super) fn require_admin(groups: &Groups) -> Result<()> {
    let output = Command::new("id").arg("-Gn").output()?;
    if !output.status.success()
        || !String::from_utf8_lossy(&output.stdout)
            .split_whitespace()
            .any(|g| g == groups.admin)
    {
        return Err(denied(format!(
            "operation requires membership in global admin group {}",
            groups.admin
        )));
    }
    Ok(())
}

fn writable_dir(dir: &Path) -> Result<()> {
    let path = CString::new(dir.as_os_str().as_bytes())
        .map_err(|_| DsfError::InvalidInput("Invalid directory".into()))?;
    // SAFETY: path is a NUL-terminated string valid throughout access().
    if !dir.is_dir() || unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
        return Err(denied(format!("cannot write directory {}", dir.display())));
    }
    Ok(())
}

fn writable(db: &SqliteBackend, dry_run: bool) -> Result<()> {
    let path = db.db_path()?;
    if !dry_run && db.is_readonly() {
        return Err(denied(format!("read-only database {}", path.display())));
    }
    OpenOptions::new().write(true).open(path)?;
    writable_dir(
        path.canonicalize()?
            .parent()
            .ok_or_else(|| denied("missing database directory"))?,
    )
}

struct Readers {
    name: String,
    gid: Option<u32>,
}
impl Readers {
    fn new(groups: Groups) -> Self {
        let gid = groups.reader.as_ref().and_then(|name| {
            let out = Command::new("getent").args(["group", name]).output().ok()?;
            String::from_utf8_lossy(&out.stdout)
                .split(':')
                .nth(2)?
                .parse()
                .ok()
        });
        Self {
            name: groups.reader.unwrap_or_else(|| "all local users".into()),
            gid,
        }
    }
    // Best-effort mode-bit check. Only inspect metadata, never impersonate a reader.
    fn check(&self, path: &Path, kind: &str, warnings: &mut Vec<String>) {
        let accessible = path.canonicalize().is_ok_and(|absolute| {
            absolute.ancestors().enumerate().all(|(depth, p)| {
                fs::metadata(p).is_ok_and(|m| {
                    let required = if depth > 0 {
                        1
                    } else if m.is_dir() {
                        5
                    } else {
                        4
                    };
                    let bits = if self.gid == Some(m.gid()) {
                        m.mode() >> 3
                    } else {
                        m.mode()
                    };
                    bits & required == required
                })
            })
        });
        if !accessible {
            warnings.push(format!(
                "{kind} path may be unreadable by {}: {}",
                self.name,
                path.display()
            ));
        }
    }
}

// The normal Quick verifier may read changed or very recent files. Promotion
// must only compare the scan with the saved manifest, never update verification.
pub(super) fn match_manifest(
    entries: &[merkle::ScanEntry],
    rows: &[FileRow],
    check_time: bool,
) -> Result<()> {
    let mut saved: HashMap<_, _> = rows.iter().map(|r| (r.rel_path.as_path(), r)).collect();
    let mut differences = Vec::new();
    for entry in entries {
        let path = if entry.rel_path.as_os_str().is_empty() {
            if entry.is_dir {
                continue;
            }
            Path::new(".")
        } else {
            &entry.rel_path
        };
        let problem = match saved.remove(path) {
            None => "added",
            Some(r)
                if r.entry_type != entry.entry_type
                    || r.link_dir
                        != (entry.entry_type == merkle::EntryType::Symlink && entry.is_dir) =>
            {
                "type changed"
            }
            Some(r) if r.size != entry.size => "size changed",
            Some(r) if check_time && r.mtime_ns != entry.mtime_ns => "mtime changed",
            _ => continue,
        };
        differences.push(format!("{problem}: {}", crate::utils::display_path(path)));
    }
    differences.extend(
        saved
            .keys()
            .map(|p| format!("missing: {}", crate::utils::display_path(p))),
    );
    if differences.is_empty() {
        return Ok(());
    }
    differences.sort_unstable();
    let check = if check_time { "quick" } else { "manifest" };
    Err(DsfError::InvalidInput(format!(
        "{check} check: {}",
        differences.join(", ")
    )))
}

fn description(meta: &MetaData, global: &Path, dry_run: bool) -> Result<PathBuf> {
    let dir = global.with_file_name("descriptions");
    if dir.is_symlink() {
        return Err(denied(format!(
            "refusing symlinked description directory {}",
            dir.display()
        )));
    }
    let dest = dir.join(description_name(&meta.id()));
    if !meta.description_path.is_file() {
        return Err(DsfError::InvalidInput(format!(
            "missing description file {}",
            meta.description_path.display()
        )));
    }
    let bytes = fs::read(&meta.description_path)?;
    let compare = || -> Result<()> {
        let mut file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&dest)?;
        let mut existing = Vec::new();
        if !file.metadata()?.is_file()
            || file.read_to_end(&mut existing)? != bytes.len()
            || existing != bytes
        {
            return Err(DsfError::InvalidInput(format!(
                "description conflict at {}",
                dest.display()
            )));
        }
        Ok(())
    };
    if dest.try_exists()? || dest.is_symlink() {
        compare()?;
    } else {
        if dir.try_exists()? {
            writable_dir(&dir)?;
        }
        if !dry_run {
            fs::create_dir_all(&dir)?;
            // Publish complete bytes without replacing another writer's file.
            let mut tmp = tempfile::Builder::new()
                .permissions(fs::Permissions::from_mode(0o666))
                .tempfile_in(&dir)?;
            tmp.write_all(&bytes)?;
            tmp.as_file().sync_all()?;
            match tmp.persist_noclobber(&dest) {
                Ok(_) => {}
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => compare()?,
                Err(e) => return Err(e.error.into()),
            }
        }
    }
    Ok(dest)
}

fn lookup(db: &SqliteBackend, id: &str) -> Result<Option<MetaData>> {
    match db.get_metadata(id) {
        Ok(m) => Ok(Some(m)),
        Err(DsfError::DatasetNotFound { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

impl DSFService {
    /// The CLI must not create or migrate either database during a dry run.
    pub fn for_promotion(dry_run: bool) -> Result<Self> {
        let cfg = effective_config()?.backend;
        let addr = cfg
            .global_repos
            .into_iter()
            .find(|a| matches!(a, GlobalBackendAddr::Sqlite { .. }))
            .ok_or(DsfError::BackendNotFound)?;
        let GlobalBackendAddr::Sqlite { config_path } = &addr else {
            unreachable!()
        };
        let global = AppConfig::read(config_path)?;
        require_admin(&global.global_groups())?;
        let open = |cfg: crate::backend::SqliteConfig| {
            if dry_run {
                SqliteBackend::open_readonly(cfg)
            } else {
                SqliteBackend::new(cfg)
            }
        };
        let private_be = open(cfg.private_sqlite_cfg)?;
        let global_be = open(global.backend.private_sqlite_cfg)?;
        Ok(Self::new(StackedBackend {
            private_be,
            local_global_be: Some((addr, global_be)),
            reachable_remote_be: Vec::new(),
            global_denied: false,
            jobs: 1,
        }))
    }

    /// None selects all private IDs. An empty explicit list never means "all".
    pub fn promote(
        &self,
        ids: Option<&[String]>,
        opts: PromoteOptions,
    ) -> Result<Vec<PromoteResult>> {
        let private = &self.backend.private_be;
        let Some((GlobalBackendAddr::Sqlite { config_path }, global)) =
            &self.backend.local_global_be
        else {
            return Err(if self.backend.global_denied {
                denied("cannot access global registry")
            } else {
                DsfError::BackendNotFound
            });
        };
        let config = AppConfig::read(config_path)?;
        let groups = config.global_groups();
        require_admin(&groups)?;
        let source = fs::metadata(private.db_path()?)?;
        let dest = fs::metadata(global.db_path()?)?;
        if config.backend.private_sqlite_cfg.db_path != global.db_path()?
            || (source.dev(), source.ino()) == (dest.dev(), dest.ino())
        {
            return Err(DsfError::InvalidInput(
                "global registry changed or aliases the private database".into(),
            ));
        }
        // SAFETY: geteuid takes no arguments and has no preconditions.
        if source.uid() != unsafe { libc::geteuid() } {
            return Err(denied("private database must belong to the current user"));
        }
        writable(global, opts.dry_run)?;
        if !opts.keep {
            writable(private, opts.dry_run)?;
        }
        let readers = Readers::new(groups);
        let batch = Promotion {
            private,
            global,
            opts,
            readers,
        };
        batch.run(ids)
    }
}

struct Promotion<'a> {
    private: &'a SqliteBackend,
    global: &'a SqliteBackend,
    opts: PromoteOptions,
    readers: Readers,
}

impl Promotion<'_> {
    fn run(&self, ids: Option<&[String]>) -> Result<Vec<PromoteResult>> {
        let private = self.private;
        let mut graph = DatasetGraph::new();
        let mut missing = HashSet::new();
        let ids: Vec<String> = match ids {
            Some(selection) => {
                let mut order = Vec::new();
                for id in selection {
                    if graph.adj_list.contains_key(id) {
                        continue;
                    }
                    let deps = match lookup(private, id)? {
                        Some(m) => m.dependencies,
                        None => {
                            missing.insert(id.clone());
                            Vec::new()
                        }
                    };
                    graph.adj_list.insert(id.clone(), deps);
                    order.push(id.clone());
                }
                order
            }
            None => {
                for m in private.list_all_metadata()? {
                    graph.adj_list.insert(m.id(), m.dependencies);
                }
                let mut order: Vec<_> = graph.adj_list.keys().cloned().collect();
                order.sort_unstable();
                order
            }
        };

        // Schedule only requested nodes. A cycle must not block unrelated components.
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut pending = HashMap::new();
        let mut ready = VecDeque::new();
        for id in &ids {
            let mut count = 0;
            for dep in &graph.adj_list[id] {
                if graph.adj_list.contains_key(dep) {
                    children.entry(dep).or_default().push(id);
                    count += 1;
                }
            }
            pending.insert(id.as_str(), count);
            if count == 0 {
                ready.push_back(id.as_str());
            }
        }
        let mut done = HashMap::new();
        let mut results = Vec::with_capacity(ids.len());
        while let Some(id) = ready.pop_front() {
            let deps = &graph.adj_list[id];
            let mut warnings = Vec::new();
            let attempt = self.one(id, deps, missing.contains(id), &done, &mut warnings);
            let (outcome, reason) = match attempt {
                Ok(outcome) => (outcome, None),
                Err(e) => (PromoteOutcome::Rejected, Some(e.to_string())),
            };
            done.insert(id, outcome);
            results.push(PromoteResult {
                id: id.into(),
                outcome,
                reason,
                warnings,
            });
            for &child in children.get(id).into_iter().flatten() {
                let count = pending.get_mut(child).unwrap();
                *count -= 1;
                if *count == 0 {
                    ready.push_back(child);
                }
            }
        }
        for id in &ids {
            if !done.contains_key(id.as_str()) {
                results.push(PromoteResult {
                    id: id.clone(),
                    outcome: PromoteOutcome::Rejected,
                    reason: Some("dependency cycle or blocked by cycle".into()),
                    warnings: Vec::new(),
                });
            }
        }
        Ok(results)
    }

    fn one(
        &self,
        id: &str,
        deps: &[String],
        missing: bool,
        done: &HashMap<&str, PromoteOutcome>,
        warnings: &mut Vec<String>,
    ) -> Result<PromoteOutcome> {
        let opts = self.opts;
        let global = self.global;
        validate_dataset_id(id)?;
        if let Some(parent) = deps
            .iter()
            .find(|dep| done.get(dep.as_str()) == Some(&PromoteOutcome::Rejected))
        {
            return Err(DsfError::InvalidInput(format!(
                "dependency rejected: {parent}"
            )));
        }
        if missing {
            return if lookup(global, id)?.is_some() {
                Ok(PromoteOutcome::AlreadyGlobal)
            } else {
                Err(DsfError::DatasetNotFound { id: id.to_string() })
            };
        }
        self.private
            .promote_snapshot(id, !opts.dry_run && !opts.keep, |mut meta, read_rows| {
                if meta.dependencies != deps || meta.id() != id {
                    return Err(DsfError::Changed { id: id.into() });
                }
                if meta.busy_status != DataSetBusyStatus::Free {
                    return Err(DsfError::Busy {
                        id: id.into(),
                        status: meta.busy_status,
                    });
                }
                meta.require_current()?;
                if let Some(existing) = lookup(global, id)? {
                    if existing.hash != meta.hash || existing.merkle_version != meta.merkle_version
                    {
                        return Err(DsfError::InvalidInput(format!(
                            "global hash conflict for {id}"
                        )));
                    }
                    return Ok(PromoteOutcome::AlreadyGlobal);
                }
                for dep in deps {
                    if !(opts.dry_run && done.contains_key(dep.as_str()))
                        && lookup(global, dep)?.is_none()
                    {
                        return Err(DsfError::InvalidInput(format!(
                            "missing global dependency: {dep}"
                        )));
                    }
                }
                let rows = read_rows()?;
                global.preflight_profile(id, &meta.name, &meta.extra, &rows)?;
                if opts.check == PromoteCheck::Quick {
                    match_manifest(&merkle::scan(&meta.path)?, &rows, true)?;
                }
                self.readers.check(&meta.path, "data", warnings);
                self.readers.check(&meta.script_path, "script", warnings);
                meta.description_path = description(&meta, global.db_path()?, opts.dry_run)?;
                meta.busy_owner = None;
                meta.busy_since = None;
                if !opts.dry_run {
                    global.write_dataset(&meta, &rows, WriteMode::Create)?;
                }
                Ok(PromoteOutcome::Moved)
            })
    }
}
