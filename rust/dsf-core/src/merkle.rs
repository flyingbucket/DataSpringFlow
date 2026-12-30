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
use walkdir::WalkDir;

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
    pub extra: Extra,
}

#[derive(Debug)]
pub struct ScanEntry {
    pub rel_path: PathBuf,
    pub entry_type: EntryType,
    pub size: u64,
    pub mtime_ns: i64,
    pub is_dir: bool,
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
pub fn scan(root: &Path) -> io::Result<Vec<ScanEntry>> {
    let mut entries = Vec::new();
    // WalkDir follows directory links and checks ancestor loops in the same walk.
    for entry in WalkDir::new(root).follow_links(true) {
        let item = entry.map_err(|e| {
            io::Error::new(
                e.io_error()
                    .map_or(io::ErrorKind::InvalidData, io::Error::kind),
                e.to_string(),
            )
        })?;
        let path = item.path();
        let meta = fs::metadata(path).map_err(|e| at(path, e))?;
        if !meta.is_file() && !meta.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("Unsupported file type: {}", path.display()),
            ));
        }
        let entry_type = if item.path_is_symlink() {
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
            size: if meta.is_file() { meta.len() } else { 0 },
            mtime_ns: stamp(&meta),
        });
    }
    entries.sort_unstable_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(entries)
}
const BUFFER: usize = 16 * 1024 * 1024;
fn hash_file(
    path: &Path,
    entry: &ScanEntry,
    sha256: bool,
    mut notify: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<(HashRes, Option<HashRes>)> {
    let mut f = File::open(path).map_err(|e| at(path, e))?;
    let mut hasher = blake3::Hasher::new();
    let mut sha = sha256.then(Sha256::new);
    let mut buf = vec![0; entry.size.clamp(1, BUFFER as u64) as usize];
    let mut read = 0;
    loop {
        let n = f.read(&mut buf).map_err(|e| at(path, e))?;
        if n == 0 {
            break;
        }
        if n >= 1024 * 1024 {
            hasher.update_rayon(&buf[..n]);
        } else {
            hasher.update(&buf[..n]);
        }
        if let Some(sha) = &mut sha {
            sha.update(&buf[..n]);
        }
        read += n as u64;
        notify(n as u64)?;
    }
    let after = fs::metadata(path).map_err(|e| at(path, e))?;
    if read != entry.size || after.len() != entry.size || stamp(&after) != entry.mtime_ns {
        return Err(io::Error::other(format!(
            "File changed during hashing: {}",
            path.display()
        )));
    }
    Ok((hasher.finalize().into(), sha.map(|h| h.finalize().into())))
}
pub fn hash_entries(
    root: &Path,
    entries: &[ScanEntry],
    old: &[FileRow],
    opts: HashOptions<'_>,
) -> io::Result<Vec<FileRow>> {
    hash_entries_with(root, entries, old, opts, false)
}

fn hash_entries_with(
    root: &Path,
    entries: &[ScanEntry],
    old: &[FileRow],
    opts: HashOptions<'_>,
    sha256: bool,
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
            if let Some(r) = reuse {
                report(e.size, 0, 1)?;
                (r.content_hash, r.sha256)
            } else {
                let path = if e.rel_path.as_os_str().is_empty() {
                    root.to_owned()
                } else {
                    root.join(&e.rel_path)
                };
                let hash = hash_file(&path, e, sha256 && e.entry_type == EntryType::File, |n| {
                    report(n, n, 0)
                })?;
                report(0, 0, 1)?;
                hash
            }
        };
        Ok(FileRow {
            rel_path: e.rel_path.clone(),
            entry_type: e.entry_type,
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
    // At most one chunk per worker, including when BLAKE3 uses nested Rayon tasks.
    pool.install(|| {
        entries
            .par_chunks(entries.len().div_ceil(workers).max(1))
            .map(|chunk| chunk.iter().map(hash).collect::<io::Result<Vec<_>>>())
            .collect::<io::Result<Vec<_>>>()
            .map(|chunks| chunks.into_iter().flatten().collect())
    })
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
        self.calculate_with(old, opts, false)
    }

    pub(crate) fn calculate_with(
        &self,
        old: &[FileRow],
        opts: HashOptions<'_>,
        sha256: bool,
    ) -> io::Result<(HashRes, Vec<FileRow>)> {
        let mut rows = hash_entries_with(&self.root_path, &self.entries, old, opts, sha256)?;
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
