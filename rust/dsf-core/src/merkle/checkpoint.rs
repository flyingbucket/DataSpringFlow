use super::{HashRes, ScanEntry};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::{io, os::unix::ffi::OsStrExt, path::Path, sync::Mutex, time::Duration};

/// A completed file is durable before the next file starts. These rows never
/// enter the accepted baseline until write_dataset commits the entire manifest.
pub(crate) struct Checkpoint {
    conn: Mutex<Connection>,
    id: String,
    root: Vec<u8>,
}

impl Checkpoint {
    pub fn open(db: &Path, id: String, root: &Path) -> crate::backend::BackendResult<Self> {
        let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        if conn.is_readonly("main")? {
            return Err(crate::DsfError::PermissionDenied {
                message: format!("Read-only database {}", db.display()),
            });
        }
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Ok(Self {
            conn: Mutex::new(conn),
            id,
            root: root.as_os_str().as_bytes().to_vec(),
        })
    }
    pub fn lookup(
        &self,
        entry: &ScanEntry,
        sha256: bool,
    ) -> io::Result<Option<(HashRes, Option<HashRes>)>> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| io::Error::other("checkpoint lock poisoned"))?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT content_hash,sha256 FROM hash_checkpoints
          WHERE dataset_id=? AND root=? AND rel_path=? AND size=? AND mtime_ns=? AND ctime_ns=?
          AND (NOT ? OR sha256 IS NOT NULL)",
            )
            .map_err(io::Error::other)?;
        stmt.query_row(
            params![
                self.id,
                self.root,
                entry.rel_path.as_os_str().as_bytes(),
                entry.size,
                entry.mtime_ns,
                entry.ctime_ns,
                sha256
            ],
            |r| Ok((r.get(0)?, if sha256 { r.get(1)? } else { None })),
        )
        .optional()
        .map_err(io::Error::other)
    }
    pub fn save(
        &self,
        entry: &ScanEntry,
        hash: &HashRes,
        sha256: Option<&HashRes>,
    ) -> io::Result<()> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| io::Error::other("checkpoint lock poisoned"))?;
        let mut stmt = conn
            .prepare_cached(
                "INSERT OR REPLACE INTO hash_checkpoints
          (dataset_id,root,rel_path,size,mtime_ns,ctime_ns,content_hash,sha256)
          VALUES (?,?,?,?,?,?,?,?)",
            )
            .map_err(io::Error::other)?;
        stmt.execute(params![
            self.id,
            self.root,
            entry.rel_path.as_os_str().as_bytes(),
            entry.size,
            entry.mtime_ns,
            entry.ctime_ns,
            hash.as_slice(),
            sha256.map(|h| h.as_slice())
        ])
        .map_err(io::Error::other)?;
        Ok(())
    }
}
