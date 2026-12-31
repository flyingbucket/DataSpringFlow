use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};
mod checkpoint;
pub(crate) use checkpoint::Checkpoint;

pub type HashRes = [u8; 32];
pub const VERSION: u32 = 2;
/// Hash rule of registrations made from a caller's file list: every leaf is the
/// SHA-256 of the file bytes, either supplied by the caller or measured here.
pub const SHA256_LEAVES: u32 = 3;
pub fn supported(version: u32) -> bool {
    version == VERSION || version == SHA256_LEAVES
}
pub type Extra = serde_json::Map<String, serde_json::Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "lowercase")]
pub enum EntryType {
    File = 0,
    Dir = 1,
    Symlink = 2,
}

/// Who computed the SHA-256 of a file registered from a file list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Provided,
    Measured,
}
impl Origin {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Provided => "provided",
            Self::Measured => "measured",
        }
    }
}

/// One regular file of a dataset as the caller describes it. With `sha256` the
/// content is not read; without it the file is read and hashed.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListedFile {
    pub path: PathBuf,
    pub size: u64,
    #[serde(default, deserialize_with = "hex_digest")]
    pub sha256: Option<HashRes>,
    /// Free text about where the digest comes from. Stored, never interpreted.
    #[serde(default)]
    pub source: Option<String>,
}
fn hex_digest<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<HashRes>, D::Error> {
    let Some(text) = Option::<String>::deserialize(d)? else {
        return Ok(None);
    };
    let mut out = [0u8; 32];
    let ok = text.len() == 64
        && text.is_ascii()
        && (0..32).all(|i| {
            u8::from_str_radix(&text[2 * i..2 * i + 2], 16)
                .map(|b| out[i] = b)
                .is_ok()
        });
    if !ok || text.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(serde::de::Error::custom(
            "sha256 must be 64 lowercase hexadecimal characters",
        ));
    }
    Ok(Some(out))
}

/// How the leaves of one calculation are obtained.
#[derive(Clone, Copy, Default)]
pub(crate) struct Plan<'a> {
    /// 0 selects the default rule.
    pub version: u32,
    pub listed: Option<&'a [ListedFile]>,
    /// Read every file and compare it with the listed digest.
    pub measure: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub rel_path: PathBuf,
    pub entry_type: EntryType,
    pub size: u64,
    pub mtime_ns: i64,
    pub content_hash: HashRes,
    /// Optional SHA-256 of regular file bytes, independent of the Merkle digest.
    pub sha256: Option<HashRes>,
    pub link_dir: bool,
    pub extra: Extra,
    /// Set only under the SHA-256 leaf rule.
    pub origin: Option<Origin>,
    pub source: Option<String>,
}

impl FileRow {
    pub fn is_payload(&self) -> bool {
        self.entry_type != EntryType::Dir && !self.link_dir
    }
}

#[derive(Debug)]
pub struct ScanEntry {
    pub rel_path: PathBuf,
    pub entry_type: EntryType,
    pub size: u64,
    pub mtime_ns: i64,
    pub is_dir: bool,
    pub ctime_ns: i64,
}
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifyMode {
    #[default]
    Full,
    Quick,
}
impl VerifyMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Quick => "quick",
        }
    }
}

#[derive(Default, Debug, Clone, Copy, Serialize)]
pub struct ProgressEvent {
    pub completed_files: u64,
    pub completed_bytes: u64,
    pub total_files: u64,
    pub total_bytes: u64,
    pub bytes_read: u64,
}
pub type Progress<'a> = dyn Fn(ProgressEvent) -> io::Result<()> + Sync + 'a;
#[derive(Clone, Copy, Default)]
pub struct HashOptions<'a> {
    pub mode: VerifyMode,
    pub jobs: Option<usize>,
    pub retries: Option<u8>,
    pub progress: Option<&'a Progress<'a>>,
}
pub fn default_jobs() -> usize {
    std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
}
fn at(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}
fn stamp(meta: &fs::Metadata) -> i64 {
    meta.mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec())
}
fn change_stamp(meta: &fs::Metadata) -> i64 {
    meta.ctime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.ctime_nsec())
}
// On a busy network filesystem one attribute query can take seconds, and the server
// answers many at once. Query the entries of a large directory concurrently.
const SCAN_THREADS: usize = 16;
const SCAN_PARALLEL_FROM: usize = 32;

/// One lstat per ordinary entry. A link additionally needs its target stat.
fn stat_entry(path: &Path) -> io::Result<(fs::Metadata, bool)> {
    let meta = fs::symlink_metadata(path).map_err(|e| at(path, e))?;
    if meta.is_symlink() {
        Ok((fs::metadata(path).map_err(|e| at(path, e))?, true))
    } else {
        Ok((meta, false))
    }
}

pub fn scan(root: &Path) -> io::Result<Vec<ScanEntry>> {
    let mut entries = Vec::new();
    // Track only ancestors so distinct aliases of the same subtree remain valid.
    enum Step {
        Visit(PathBuf, (fs::Metadata, bool)),
        Leave((u64, u64)),
    }
    let mut todo = vec![Step::Visit(root.to_owned(), stat_entry(root)?)];
    let mut ancestors = std::collections::HashSet::new();
    // Built on the first large directory. Small trees never start a thread.
    let mut pool: Option<rayon::ThreadPool> = None;
    while let Some(step) = todo.pop() {
        let (path, (meta, link)) = match step {
            Step::Visit(path, stat) => (path, stat),
            Step::Leave(key) => {
                ancestors.remove(&key);
                continue;
            }
        };
        if meta.is_dir() {
            let key = (meta.dev(), meta.ino());
            if !ancestors.insert(key) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Filesystem loop: {}", path.display()),
                ));
            }
            todo.push(Step::Leave(key));
            let children = fs::read_dir(&path)
                .map_err(|e| at(&path, e))?
                .map(|child| child.map(|c| c.path()).map_err(|e| at(&path, e)))
                .collect::<io::Result<Vec<_>>>()?;
            let stats = if children.len() < SCAN_PARALLEL_FROM {
                children
                    .iter()
                    .map(|p| stat_entry(p))
                    .collect::<io::Result<Vec<_>>>()?
            } else {
                if pool.is_none() {
                    pool = Some(
                        rayon::ThreadPoolBuilder::new()
                            .num_threads(SCAN_THREADS)
                            .build()
                            .map_err(io::Error::other)?,
                    );
                }
                pool.as_ref().unwrap().install(|| {
                    children
                        .par_iter()
                        .map(|p| stat_entry(p))
                        .collect::<io::Result<Vec<_>>>()
                })?
            };
            for (child, stat) in children.into_iter().zip(stats) {
                todo.push(Step::Visit(child, stat));
            }
        }
        if !meta.is_file() && !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Unsupported file type: {}", path.display()),
            ));
        }
        let entry_type = if link {
            EntryType::Symlink
        } else if meta.is_dir() {
            EntryType::Dir
        } else {
            EntryType::File
        };
        entries.push(ScanEntry {
            rel_path: path.strip_prefix(root).map_err(io::Error::other)?.into(),
            entry_type,
            is_dir: meta.is_dir(),
            ctime_ns: change_stamp(&meta),
            size: if meta.is_file() { meta.len() } else { 0 },
            mtime_ns: stamp(&meta),
        });
    }
    entries.sort_unstable_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(entries)
}
const BUFFER: usize = 16 * 1024 * 1024;
fn hash_file<R: Read>(
    path: &Path,
    entry: &ScanEntry,
    sha256: bool,
    retries: u8,
    mut open: impl FnMut() -> io::Result<R>,
    mut notify: impl FnMut(u64, u64) -> io::Result<()>,
) -> io::Result<(HashRes, Option<HashRes>)> {
    let mut buf = vec![0; entry.size.clamp(1, BUFFER as u64) as usize];
    let mut high_water = 0;
    for attempt in 0..=retries {
        let mut read = 0;
        let mut hasher = blake3::Hasher::new();
        let mut sha = sha256.then(Sha256::new);
        let failure = match open() {
            Err(e) => e,
            Ok(mut f) => loop {
                let n = match f.read(&mut buf) {
                    Err(e) => break e,
                    Ok(0) => {
                        let after = fs::metadata(path).map_err(|e| at(path, e))?;
                        if read != entry.size
                            || after.len() != entry.size
                            || stamp(&after) != entry.mtime_ns
                            || change_stamp(&after) != entry.ctime_ns
                        {
                            return Err(io::Error::other(format!(
                                "File changed during hashing: {}",
                                path.display()
                            )));
                        }
                        return Ok((hasher.finalize().into(), sha.map(|h| h.finalize().into())));
                    }
                    Ok(n) => n,
                };
                if n >= 1024 * 1024 {
                    hasher.update_rayon(&buf[..n]);
                } else {
                    hasher.update(&buf[..n]);
                }
                if let Some(sha) = &mut sha {
                    sha.update(&buf[..n]);
                }
                read += n as u64;
                notify(read.saturating_sub(high_water), n as u64)?;
                high_water = high_water.max(read);
            },
        };
        if attempt == retries
            || matches!(
                failure.kind(),
                io::ErrorKind::NotFound
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::InvalidInput
            )
        {
            return Err(io::Error::new(
                failure.kind(),
                format!("{}: {failure} ({attempt} retries)", path.display()),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(100u64 << attempt.min(5)));
    }
    unreachable!()
}

pub fn hash_entries(
    root: &Path,
    entries: &[ScanEntry],
    old: &[FileRow],
    opts: HashOptions<'_>,
) -> io::Result<Vec<FileRow>> {
    hash_entries_with(root, entries, old, opts, false, None, Plan::default())
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}
fn listed_key(e: &ScanEntry) -> &Path {
    // A single-file root is archived under "." rather than an empty path.
    if !e.is_dir && e.rel_path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        e.rel_path.as_path()
    }
}
/// The list must name exactly the regular files on disk, with their sizes.
/// Nothing is inferred from names: a file that is not listed is an error.
fn index_listing<'a>(
    entries: &[ScanEntry],
    listed: &'a [ListedFile],
) -> io::Result<HashMap<&'a Path, &'a ListedFile>> {
    let mut index = HashMap::with_capacity(listed.len());
    for f in listed {
        use std::path::Component;
        let plain = f.path == Path::new(".")
            || (!f.path.as_os_str().is_empty()
                && f.path
                    .components()
                    .all(|c| matches!(c, Component::Normal(_))));
        if !plain {
            return Err(invalid(format!(
                "File list path must be relative and normalized: {}",
                f.path.display()
            )));
        }
        if index.insert(f.path.as_path(), f).is_some() {
            return Err(invalid(format!(
                "File list names a path twice: {}",
                f.path.display()
            )));
        }
    }
    let mut seen = 0;
    for e in entries.iter().filter(|e| e.entry_type == EntryType::File) {
        let key = listed_key(e);
        let Some(f) = index.get(key) else {
            return Err(invalid(format!(
                "File is not in the file list: {}",
                key.display()
            )));
        };
        if f.size != e.size {
            return Err(invalid(format!(
                "File size differs from the file list: {} is {} bytes, listed as {}",
                key.display(),
                e.size,
                f.size
            )));
        }
        seen += 1;
    }
    if seen != index.len() {
        let on_disk: std::collections::HashSet<_> = entries
            .iter()
            .filter(|e| e.entry_type == EntryType::File)
            .map(listed_key)
            .collect();
        let missing = listed
            .iter()
            .find(|f| !on_disk.contains(f.path.as_path()))
            .map(|f| f.path.display().to_string())
            .unwrap_or_default();
        return Err(invalid(format!(
            "File list names a path that is not a regular file of the dataset: {missing}"
        )));
    }
    Ok(index)
}

fn hash_entries_with(
    root: &Path,
    entries: &[ScanEntry],
    old: &[FileRow],
    opts: HashOptions<'_>,
    sha256: bool,
    checkpoint: Option<&Checkpoint>,
    plan: Plan<'_>,
) -> io::Result<Vec<FileRow>> {
    let sha_leaves = plan.version == SHA256_LEAVES;
    let sha256 = sha256 || sha_leaves;
    let listing = plan
        .listed
        .map(|listed| index_listing(entries, listed))
        .transpose()?;
    let jobs = opts.jobs.unwrap_or_else(default_jobs);
    if jobs == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "jobs must be positive",
        ));
    }
    let cache: HashMap<_, _> = old.iter().map(|r| (r.rel_path.as_path(), r)).collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos() as i128;
    let mut initial = ProgressEvent::default();
    for e in entries.iter().filter(|e| !e.is_dir) {
        initial.total_files += 1;
        initial.total_bytes += e.size;
    }
    if let Some(cb) = opts.progress {
        cb(initial)?
    }
    let state = Mutex::new(initial);
    let report = |bytes: u64, read: u64, files: u64| -> io::Result<()> {
        if let Some(cb) = opts.progress {
            let mut p = state
                .lock()
                .map_err(|_| io::Error::other("progress lock poisoned"))?;
            p.completed_bytes += bytes;
            p.bytes_read += read;
            p.completed_files += files;
            cb(*p)?;
        }
        Ok(())
    };
    let hash = |e: &ScanEntry| -> io::Result<FileRow> {
        let key = listed_key(e);
        let prev = cache
            .get(key)
            .copied()
            .filter(|r| r.entry_type == e.entry_type);
        let listed = listing
            .as_ref()
            .filter(|_| e.entry_type == EntryType::File)
            .and_then(|index| index.get(key).copied());
        let mut origin = None;
        let mut source = listed.and_then(|f| f.source.clone());
        let (content_hash, sha256) = if e.is_dir {
            ([0; 32], None)
        } else if let Some(digest) = listed.and_then(|f| f.sha256).filter(|_| !plan.measure) {
            // The caller vouches for this digest: do not open the file.
            origin = Some(Origin::Provided);
            report(e.size, 0, 1)?;
            (digest, Some(digest))
        } else {
            let reuse = prev.filter(|r| {
                opts.mode == VerifyMode::Quick
                    && e.entry_type == EntryType::File
                    && (!sha256 || r.sha256.is_some())
                    && r.size == e.size
                    && r.mtime_ns == e.mtime_ns
                    && now - i128::from(e.mtime_ns) >= 2_000_000_000
            });
            let cached = if let Some(r) = reuse {
                Some((r.content_hash, r.sha256))
            } else if let Some(cp) = checkpoint
                && e.entry_type == EntryType::File
            {
                cp.lookup(e, sha256)?
            } else {
                None
            };
            if sha_leaves {
                origin = Some(Origin::Measured);
                if let Some(r) = reuse {
                    // A quick pass keeps what the registry already records.
                    origin = r.origin.or(origin);
                    source = r.source.clone();
                }
            }
            let cached = cached.map(|(blake3, sha)| match sha {
                Some(sha) if sha_leaves => (sha, Some(sha)),
                sha => (blake3, sha),
            });
            if let Some(hashes) = cached {
                report(e.size, 0, 1)?;
                hashes
            } else {
                let path = if e.rel_path.as_os_str().is_empty() {
                    root.to_owned()
                } else {
                    root.join(&e.rel_path)
                };
                let hash = hash_file(
                    &path,
                    e,
                    sha_leaves || (sha256 && e.entry_type == EntryType::File),
                    opts.retries.unwrap_or(3),
                    || File::open(&path),
                    |completed, read| report(completed, read, 0),
                )?;
                if let Some(cp) = checkpoint
                    && e.entry_type == EntryType::File
                {
                    cp.save(e, &hash.0, hash.1.as_ref())?;
                }
                report(0, 0, 1)?;
                if sha_leaves {
                    let measured = hash.1.expect("SHA-256 is computed under the leaf rule");
                    if let Some(expected) = listed.and_then(|f| f.sha256)
                        && expected != measured
                    {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            format!(
                                "Measured SHA-256 differs from the file list: {}",
                                key.display()
                            ),
                        ));
                    }
                    (measured, Some(measured))
                } else {
                    hash
                }
            }
        };
        Ok(FileRow {
            rel_path: e.rel_path.clone(),
            entry_type: e.entry_type,
            link_dir: e.entry_type == EntryType::Symlink && e.is_dir,
            size: e.size,
            mtime_ns: e.mtime_ns,
            content_hash,
            sha256,
            extra: prev.map(|r| r.extra.clone()).unwrap_or_default(),
            origin,
            source: if sha_leaves { source } else { None },
        })
    };
    let workers = jobs.min(initial.total_files.max(1) as usize);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(io::Error::other)?;
    // One sequential lane per worker keeps open files bounded even when BLAKE3
    // uses nested Rayon work. Restore scan order before reducing the Merkle tree.
    use std::{cmp::Reverse, collections::BinaryHeap};
    let mut order: Vec<_> = (0..entries.len()).collect();
    order.sort_unstable_by_key(|&i| Reverse((entries[i].size, Reverse(i))));
    let mut loads: BinaryHeap<_> = (0..workers).map(|i| Reverse((0u128, 0usize, i))).collect();
    let mut lanes = vec![Vec::new(); workers];
    for i in order {
        let Reverse((bytes, count, lane)) = loads.pop().unwrap();
        lanes[lane].push(i);
        loads.push(Reverse((
            bytes + u128::from(entries[i].size),
            count + 1,
            lane,
        )));
    }
    let chunks = pool.install(|| {
        lanes
            .into_par_iter()
            .map(|lane| {
                lane.into_iter()
                    .map(|i| hash(&entries[i]).map(|row| (i, row)))
                    .collect::<io::Result<Vec<_>>>()
            })
            .collect::<io::Result<Vec<_>>>()
    })?;
    let mut indexed: Vec<_> = chunks.into_iter().flatten().collect();
    indexed.sort_unstable_by_key(|(i, _)| *i);
    Ok(indexed.into_iter().map(|(_, row)| row).collect())
}
// Sorted descendants follow their parent. Reduce in reverse order, then sort
// siblings by raw name bytes, independent of locale and UTF-8 validity.
pub fn reduce(entries: &[ScanEntry], rows: &mut [FileRow]) -> io::Result<HashRes> {
    reduce_as(VERSION, entries, rows)
}
fn reduce_as(version: u32, entries: &[ScanEntry], rows: &mut [FileRow]) -> io::Result<HashRes> {
    if entries.is_empty() || entries.len() != rows.len() {
        return Err(io::Error::other("invalid scan for Merkle reduction"));
    }
    let mut children: HashMap<&Path, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate().rev() {
        if e.is_dir {
            let mut h = blake3::Hasher::new();
            // The rule is part of every directory digest, so roots of different
            // rules never collide even for the same leaf bytes.
            h.update(if version == SHA256_LEAVES {
                b"dsf-merkle-v3\0"
            } else {
                b"dsf-merkle-v2\0"
            });
            let mut group = children.remove(e.rel_path.as_path()).unwrap_or_default();
            let name = |i: usize| {
                entries[i]
                    .rel_path
                    .file_name()
                    .unwrap_or_default()
                    .as_bytes()
            };
            group.sort_unstable_by_key(|&j| name(j));
            for j in group {
                let n = name(j);
                h.update(&[rows[j].entry_type as u8]);
                h.update(&(n.len() as u64).to_le_bytes());
                h.update(n);
                h.update(&rows[j].content_hash);
            }
            rows[i].content_hash = h.finalize().into();
        }
        if let Some(parent) = e.rel_path.parent() {
            children.entry(parent).or_default().push(i)
        }
    }
    Ok(rows[0].content_hash)
}
pub struct FileMerkleTree {
    pub root_path: PathBuf,
    pub entries: Vec<ScanEntry>,
}
impl FileMerkleTree {
    pub fn new(root_path: PathBuf) -> io::Result<Self> {
        let entries = scan(&root_path)?;
        Ok(Self { root_path, entries })
    }
    pub fn calculate(
        &self,
        old: &[FileRow],
        opts: HashOptions<'_>,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        self.calculate_with(old, opts, false, None)
    }
    /// Recalculate under the rule a registration already uses.
    pub fn calculate_as(
        &self,
        version: u32,
        old: &[FileRow],
        opts: HashOptions<'_>,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        let plan = Plan {
            version,
            ..Default::default()
        };
        self.calculate_plan(old, opts, false, None, plan)
    }

    pub(crate) fn calculate_with(
        &self,
        old: &[FileRow],
        opts: HashOptions<'_>,
        sha256: bool,
        checkpoint: Option<&Checkpoint>,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        self.calculate_plan(old, opts, sha256, checkpoint, Plan::default())
    }

    pub(crate) fn calculate_plan(
        &self,
        old: &[FileRow],
        opts: HashOptions<'_>,
        sha256: bool,
        checkpoint: Option<&Checkpoint>,
        plan: Plan<'_>,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        let mut rows = hash_entries_with(
            &self.root_path,
            &self.entries,
            old,
            opts,
            sha256,
            checkpoint,
            plan,
        )?;
        let digest = reduce_as(plan.version, &self.entries, &mut rows)?;
        if self.entries[0].is_dir {
            rows.remove(0);
        } else {
            rows[0].rel_path = PathBuf::from(".");
        }
        Ok((digest, rows))
    }
    pub fn get_hash(&mut self) -> io::Result<HashRes> {
        Ok(self.calculate(&[], HashOptions::default())?.0)
    }
}

#[test]
fn scan_of_a_large_tree_matches_the_filesystem() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    // Wide enough to take the concurrent path, with nesting and both kinds of link.
    let mut expected = vec![(PathBuf::new(), EntryType::Dir, 0)];
    for (sub, count) in [("wide", 500usize), ("wide/inner", 40), ("narrow", 3)] {
        fs::create_dir_all(root.join(sub)).unwrap();
        expected.push((sub.into(), EntryType::Dir, 0));
        for i in 0..count {
            let rel = PathBuf::from(sub).join(format!("f{i:04}"));
            fs::write(root.join(&rel), vec![b'x'; i % 7]).unwrap();
            expected.push((rel, EntryType::File, (i % 7) as u64));
        }
    }
    symlink("f0003", root.join("wide/link-to-file")).unwrap();
    expected.push(("wide/link-to-file".into(), EntryType::Symlink, 3));
    symlink(root.join("narrow"), root.join("wide/link-to-dir")).unwrap();
    expected.push(("wide/link-to-dir".into(), EntryType::Symlink, 0));
    for i in 0..3 {
        let rel = PathBuf::from("wide/link-to-dir").join(format!("f{i:04}"));
        expected.push((rel, EntryType::File, i as u64));
    }
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    let found: Vec<_> = scan(root)
        .unwrap()
        .into_iter()
        .map(|e| (e.rel_path, e.entry_type, e.size))
        .collect();
    assert_eq!(found, expected);

    // Errors from concurrent queries still name the entry.
    symlink("missing", root.join("wide/dangling")).unwrap();
    let message = scan(root).unwrap_err().to_string();
    assert!(message.contains("wide/dangling"), "{message}");
    fs::remove_file(root.join("wide/dangling")).unwrap();
    symlink(root, root.join("wide/loop")).unwrap();
    let message = scan(root).unwrap_err().to_string();
    assert!(message.contains("Filesystem loop"), "{message}");
}

#[test]
fn sample_vector() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a"), b"abc").unwrap();
    let (hash, rows) = FileMerkleTree::new(dir.path().into())
        .unwrap()
        .calculate(&[], Default::default())
        .unwrap();
    assert_eq!(rows[0].content_hash, *blake3::hash(b"abc").as_bytes());
    assert_eq!(
        blake3::Hash::from(hash).to_hex().as_str(),
        "e969128b11bd23b7408f7694eda0f006fdabcfa4f665b022f18c581e7f157960"
    );
}

#[test]
fn transient_read_restarts_file_and_rebuilds_both_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a");
    fs::write(&file, b"abc").unwrap();
    let mut attempts = 0;
    let mut completed = 0;
    let hashes = hash_file(
        &file,
        &scan(&file).unwrap()[0],
        true,
        1,
        || {
            attempts += 1;
            if attempts == 1 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Ok(io::Cursor::new(b"abc"))
        },
        |n, _| {
            completed += n;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!((attempts, completed), (2, 3));
    assert_eq!(hashes.0, *blake3::hash(b"abc").as_bytes());
    assert_eq!(hashes.1, Some(Sha256::digest(b"abc").into()));
}
