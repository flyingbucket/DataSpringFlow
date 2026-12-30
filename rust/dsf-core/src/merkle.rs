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
pub type Extra = serde_json::Map<String, serde_json::Value>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "lowercase")]
pub enum EntryType {
    File = 0,
    Dir = 1,
    Symlink = 2,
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
pub fn scan(root: &Path) -> io::Result<Vec<ScanEntry>> {
    let mut entries = Vec::new();
    // One lstat per ordinary entry. A link additionally needs its target stat.
    // Track only ancestors so distinct aliases of the same subtree remain valid.
    enum Step {
        Visit(PathBuf),
        Leave((u64, u64)),
    }
    let mut todo = vec![Step::Visit(root.to_owned())];
    let mut ancestors = std::collections::HashSet::new();
    while let Some(step) = todo.pop() {
        let path = match step {
            Step::Visit(path) => path,
            Step::Leave(key) => {
                ancestors.remove(&key);
                continue;
            }
        };
        let meta = fs::symlink_metadata(&path).map_err(|e| at(&path, e))?;
        let link = meta.is_symlink();
        let meta = if link {
            fs::metadata(&path).map_err(|e| at(&path, e))?
        } else {
            meta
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
            for child in fs::read_dir(&path).map_err(|e| at(&path, e))? {
                todo.push(Step::Visit(child.map_err(|e| at(&path, e))?.path()));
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
    hash_entries_with(root, entries, old, opts, false, None)
}

fn hash_entries_with(
    root: &Path,
    entries: &[ScanEntry],
    old: &[FileRow],
    opts: HashOptions<'_>,
    sha256: bool,
    checkpoint: Option<&Checkpoint>,
) -> io::Result<Vec<FileRow>> {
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
        // A single-file root is archived under "." rather than an empty path.
        let key = if !e.is_dir && e.rel_path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            e.rel_path.as_path()
        };
        let prev = cache
            .get(key)
            .copied()
            .filter(|r| r.entry_type == e.entry_type);
        let (content_hash, sha256) = if e.is_dir {
            ([0; 32], None)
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
                    sha256 && e.entry_type == EntryType::File,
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
                hash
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
    if entries.is_empty() || entries.len() != rows.len() {
        return Err(io::Error::other("invalid scan for Merkle reduction"));
    }
    let mut children: HashMap<&Path, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate().rev() {
        if e.is_dir {
            let mut h = blake3::Hasher::new();
            h.update(b"dsf-merkle-v2\0");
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

    pub(crate) fn calculate_with(
        &self,
        old: &[FileRow],
        opts: HashOptions<'_>,
        sha256: bool,
        checkpoint: Option<&Checkpoint>,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        let mut rows = hash_entries_with(
            &self.root_path,
            &self.entries,
            old,
            opts,
            sha256,
            checkpoint,
        )?;
        let digest = reduce(&self.entries, &mut rows)?;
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
