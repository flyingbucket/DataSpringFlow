pub(super) mod profiles;
use crate::backend::{BackendError, BackendResult, DatasetBackend, capture_backtrace};
use crate::core::{DataSetBusyStatus, MetaData};
use r2d2::Pool;
use r2d2::PooledConnection;
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::io::Error;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SqliteConfig {
    pub db_path: PathBuf,
    #[serde(default = "default_pool_size")]
    pub pool_size: u32,
    #[serde(default = "default_busy_timeout_ms")]
    pub busy_timeout_ms: u64,
    #[serde(default = "default_wal")]
    pub wal: bool,
    #[serde(default = "default_synchronous")]
    pub synchronous: String, // "NORMAL" | "FULL"
}

fn default_pool_size() -> u32 {
    8
}
fn default_busy_timeout_ms() -> u64 {
    5000
}
fn default_wal() -> bool {
    false
}
fn default_synchronous() -> String {
    "NORMAL".to_string()
}

impl SqliteConfig {
    // 初始化时强制要求传入必填字段
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            pool_size: default_pool_size(),
            busy_timeout_ms: default_busy_timeout_ms(),
            wal: default_wal(),
            synchronous: default_synchronous(),
        }
    }

    // 可选字段的流式链式设置方法
    pub fn pool_size(mut self, size: u32) -> Self {
        self.pool_size = size;
        self
    }

    pub fn busy_timeout(mut self, ms: u64) -> Self {
        self.busy_timeout_ms = ms;
        self
    }

    // 最终装装配出不可变的真正配置
    pub fn build(self) -> SqliteConfig {
        SqliteConfig {
            db_path: self.db_path,
            pool_size: self.pool_size,
            busy_timeout_ms: self.busy_timeout_ms,
            wal: self.wal,
            synchronous: self.synchronous,
        }
    }
}
pub struct SqliteBackend {
    cfg: SqliteConfig,
    pool: Pool<SqliteConnectionManager>,
    pub previous_version: usize,
    readonly: bool,
    /// Opened by the first `data_version` and kept: SQLite counts commits per
    /// connection, so only answers from the same connection can be compared.
    watch: std::sync::Mutex<Option<Connection>>,
}

// Leaving WAL needs exclusive access, and SQLite does not call the busy handler
// for it: one lingering connection fails the switch at once. A pool closes its
// connections in the background, so reopening right after a drop would race.
fn set_journal_mode(c: &Connection, wal: bool, patience: Duration) -> rusqlite::Result<()> {
    let wanted = if wal { "wal" } else { "delete" };
    let deadline = std::time::Instant::now() + patience;
    loop {
        let current: String = c.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if current.eq_ignore_ascii_case(wanted) {
            return Ok(());
        }
        match c.pragma_update(None, "journal_mode", wanted) {
            Err(rusqlite::Error::SqliteFailure(e, _))
                if e.code == rusqlite::ErrorCode::DatabaseBusy
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(10))
            }
            result => return result,
        }
    }
}

impl SqliteBackend {
    pub fn new(cfg: SqliteConfig) -> BackendResult<Self> {
        if let Some(parent) = cfg.db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }

        let readonly = match fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&cfg.db_path)
        {
            Ok(_) => false,
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                fs::File::open(&cfg.db_path)?;
                true
            }
            Err(e) => return Err(e.into()),
        };
        Self::open(cfg, readonly)
    }
    pub fn open_readonly(cfg: SqliteConfig) -> BackendResult<Self> {
        Self::open(cfg, true)
    }
    fn open(cfg: SqliteConfig, readonly: bool) -> BackendResult<Self> {
        if cfg.pool_size == 0 {
            return Err(BackendError::InvalidConfig {
                message: "pool_size must be positive".into(),
            });
        }
        let flags = if readonly {
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            rusqlite::OpenFlags::default()
        };
        let mut c = Connection::open_with_flags(&cfg.db_path, flags)?;
        c.busy_timeout(Duration::from_millis(cfg.busy_timeout_ms))?;
        let readonly = readonly || c.is_readonly("main")?;
        let previous_version = super::migrations::migrate(&mut c, readonly)?;
        // Switch journals on the migration connection, before any pool reader
        // can hold a lock. Read-only clients must never negotiate journal mode.
        if !readonly {
            set_journal_mode(&c, cfg.wal, Duration::from_millis(cfg.busy_timeout_ms))?;
        }
        drop(c);
        let manager = SqliteConnectionManager::file(&cfg.db_path).with_flags(flags);
        let pool = Pool::builder()
            .max_size(cfg.pool_size)
            .build(manager)
            .map_err(|e| Error::other(format!("build sqlite pool failed: {e}")))?;

        let backend = Self {
            cfg: cfg.clone(),
            pool,
            readonly,
            previous_version,
            watch: Default::default(),
        };
        drop(backend.conn()?);
        Ok(backend)
    }

    /// A number that differs after any connection, in this process or another,
    /// has committed to the database. Equal answers mean nothing was written
    /// in between, so what was read then is still what the database holds.
    pub fn data_version(&self) -> BackendResult<i64> {
        let mut watch = self
            .watch
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if watch.is_none() {
            let c = Connection::open_with_flags(
                &self.cfg.db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            c.busy_timeout(self.busy_timeout())?;
            *watch = Some(c);
        }
        let version =
            watch
                .as_ref()
                .expect("opened above")
                .pragma_query_value(None, "data_version", |row| row.get(0));
        if version.is_err() {
            // Not kept after a failure: the next call opens the database again.
            *watch = None;
        }
        Ok(version?)
    }

    pub(crate) fn busy_timeout(&self) -> Duration {
        Duration::from_millis(self.cfg.busy_timeout_ms)
    }

    fn conn(&self) -> BackendResult<PooledConnection<SqliteConnectionManager>> {
        let conn = self
            .pool
            .get()
            .map_err(|e| Error::other(format!("get sqlite connection from pool failed: {e}")))?;

        self.apply_pragmas(&conn)?;
        Ok(conn)
    }

    fn apply_pragmas(&self, conn: &Connection) -> BackendResult<()> {
        conn.busy_timeout(Duration::from_millis(self.cfg.busy_timeout_ms))
            .map_err(|e| Error::other(format!("set busy_timeout failed: {e}")))?;

        conn.pragma_update(None, "foreign_keys", true)?;
        if self.readonly {
            return Ok(());
        }
        let sync = self.cfg.synchronous.to_uppercase();
        if sync != "NORMAL" && sync != "FULL" {
            return Err(BackendError::InvalidConfig {
                message: format!(
                    "synchronous value {}, expected NORMAL or FULL",
                    self.cfg.synchronous
                ),
            });
        }
        conn.pragma_update(None, "synchronous", &sync)
            .map_err(|e| {
                capture_backtrace();
                BackendError::SetPragma {
                    message: format!("synchronous: {e}"),
                }
            })?;

        Ok(())
    }
}
use super::WriteMode;
use crate::merkle::{EntryType, Extra, FileRow};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

const SELECT: &str = "SELECT d.*, (SELECT json_group_array(parent_id) FROM dataset_deps WHERE child_id=d.id) AS deps FROM datasets d";
fn read_meta(r: &rusqlite::Row<'_>) -> BackendResult<MetaData> {
    let status = r
        .get::<_, Option<String>>("busy_status")?
        .unwrap_or_else(|| "free".into());
    Ok(MetaData {
        name: r.get("name")?,
        tag: r.get("tag")?,
        hash: r.get("hash")?,
        path: r.get::<_, String>("path")?.into(),
        description_path: r.get::<_, String>("description_path")?.into(),
        script_path: r.get::<_, String>("script_path")?.into(),
        owner: r.get("owner")?,
        dependencies: serde_json::from_str(&r.get::<_, String>("deps")?)?,
        busy_status: status
            .parse()
            .map_err(|_| BackendError::SerializationError {
                message: format!("Invalid busy status {status}"),
            })?,
        merkle_version: r.get("merkle_version")?,
        sha256_enabled: r.get("sha256_enabled")?,
        file_count: r.get("file_count")?,
        total_bytes: r.get("total_bytes")?,
        created_at: r.get("created_at")?,
        updated_at: r.get("updated_at")?,
        content_updated_at: r.get("content_updated_at")?,
        script_hash: r.get("script_hash")?,
        script_commit: r.get("script_commit")?,
        extra: serde_json::from_str(&r.get::<_, String>("extra_json")?)?,
        last_verified_at: r.get("last_verified_at")?,
        last_verify_status: r.get("last_verify_status")?,
        last_verify_mode: r.get("last_verify_mode")?,
        busy_owner: r.get("busy_owner")?,
        busy_since: r.get("busy_since")?,
    })
}
fn read_registration(c: &Connection, id: &str) -> BackendResult<MetaData> {
    let mut stmt = c.prepare(&format!("{SELECT} WHERE d.id=?"))?;
    let mut rows = stmt.query([id])?;
    read_meta(rows.next()?.ok_or_else(|| missing(id))?)
}
fn read_files(c: &Connection, id: &str) -> BackendResult<Vec<FileRow>> {
    let mut stmt=c.prepare("SELECT rel_path,entry_type,size,mtime_ns,content_hash,extra_json,sha256,link_dir,digest_origin,digest_source FROM files WHERE dataset_id=? ORDER BY rel_path")?;
    let mut rows = stmt.query([id])?;
    let mut files = Vec::new();
    while let Some(r) = rows.next()? {
        let entry_type = match r.get::<_, u8>(1)? {
            0 => EntryType::File,
            1 => EntryType::Dir,
            2 => EntryType::Symlink,
            _ => {
                return Err(BackendError::SerializationError {
                    message: "Invalid entry type".into(),
                });
            }
        };
        files.push(FileRow {
            rel_path: std::ffi::OsString::from_vec(r.get(0)?).into(),
            entry_type,
            size: r.get(2)?,
            mtime_ns: r.get(3)?,
            content_hash: r.get(4)?,
            sha256: r.get(6)?,
            link_dir: r.get(7)?,
            extra: r
                .get::<_, Option<String>>(5)?
                .map(|s| serde_json::from_str(&s))
                .transpose()?
                .unwrap_or_default(),
            origin: match r.get::<_, Option<String>>(8)?.as_deref() {
                Some("provided") => Some(crate::merkle::Origin::Provided),
                Some("measured") => Some(crate::merkle::Origin::Measured),
                _ => None,
            },
            source: r.get(9)?,
        });
    }
    Ok(files)
}
fn missing(id: &str) -> BackendError {
    BackendError::DatasetNotFound { id: id.into() }
}
/// Who holds a dataset: the account, the host and the process.
fn holder() -> BackendResult<String> {
    Ok(format!(
        "{}@{}:{}",
        crate::utils::get_username()?,
        whoami::hostname().map_err(io::Error::other)?,
        std::process::id()
    ))
}
/// Whether the process behind a holder is gone. Only a process of this host
/// can be looked up; one that cannot is taken to be running.
fn abandoned(holder: &str) -> bool {
    let Some((who, pid)) = holder.rsplit_once(':') else {
        return false;
    };
    let here = whoami::hostname().ok();
    who.rsplit_once('@').map(|(_, host)| host) == here.as_deref()
        && pid.parse::<u32>().is_ok()
        && !Path::new("/proc").join(pid).exists()
}
fn updated(n: usize, id: &str) -> BackendResult<()> {
    if n == 0 { Err(missing(id)) } else { Ok(()) }
}
fn unchanged(n: usize, id: String) -> BackendResult<()> {
    if n == 1 {
        Ok(())
    } else {
        Err(BackendError::Changed { id })
    }
}
fn path_text(path: &Path) -> BackendResult<&str> {
    path.to_str()
        .ok_or_else(|| BackendError::InvalidInput(format!("Non-UTF-8 registry path: {path:?}")))
}

impl SqliteBackend {
    pub(crate) fn is_readonly(&self) -> bool {
        self.readonly
    }

    // Hold the private writer reservation until the global commit succeeds.
    // A failed copy or delete leaves the source registration intact.
    pub(crate) fn promote_snapshot<T>(
        &self,
        id: &str,
        remove: bool,
        copy: impl FnOnce(MetaData, &dyn Fn() -> BackendResult<Vec<FileRow>>) -> BackendResult<T>,
    ) -> BackendResult<T> {
        use rusqlite::TransactionBehavior;
        let mut conn = if remove {
            self.writable()?
        } else {
            self.conn()?
        };
        let tx = conn.transaction_with_behavior(if remove {
            TransactionBehavior::Immediate
        } else {
            TransactionBehavior::Deferred
        })?;
        let meta = read_registration(&tx, id)?;
        let result = copy(meta, &|| read_files(&tx, id))?;
        if remove {
            updated(tx.execute("DELETE FROM datasets WHERE id=?", [id])?, id)?;
        }
        tx.commit()?;
        Ok(result)
    }

    fn writable(&self) -> BackendResult<PooledConnection<SqliteConnectionManager>> {
        if self.readonly {
            return Err(BackendError::PermissionDenied {
                message: format!("Read-only database {}", self.cfg.db_path.display()),
            });
        }
        self.conn()
    }
    fn save(&self, m: &MetaData, files: Option<(&[FileRow], WriteMode)>) -> BackendResult<()> {
        let id = m.id();
        let mut conn = self.writable()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut extra = &m.extra;
        let mut updated_at = m.updated_at;
        let current;
        // Recheck after hashing while holding the writer lock. Never clear a concurrent fence.
        if let Some((_, mode)) = files {
            let old = tx
                .query_row(
                    "SELECT coalesce(busy_status,'free') FROM datasets WHERE id=?",
                    [&id],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(s) = old {
                let status: DataSetBusyStatus = s
                    .parse()
                    .map_err(|_| BackendError::InvalidInput(format!("Unknown busy status {s}")))?;
                if status != DataSetBusyStatus::Free
                    && !(matches!(mode, WriteMode::Update(_)) && status.is_shared())
                {
                    return Err(BackendError::Busy { id, status });
                }
                if let WriteMode::Update(expected) = mode {
                    let mut stmt = tx.prepare(&format!("{SELECT} WHERE d.id=?"))?;
                    let mut rows = stmt.query([&id])?;
                    current = read_meta(rows.next()?.ok_or_else(|| missing(&id))?)?;
                    if current.hash != expected.hash
                        || current.sha256_enabled != expected.sha256_enabled
                        || current.path != expected.path
                        || current.content_updated_at != expected.content_updated_at
                        || current.merkle_version != expected.merkle_version
                        || current.dependencies != expected.dependencies
                        || current.script_path != expected.script_path
                        || current.description_path != expected.description_path
                        || current.owner != expected.owner
                        || current.script_hash != expected.script_hash
                        || current.script_commit != expected.script_commit
                    {
                        return Err(BackendError::Changed { id });
                    }
                    extra = &current.extra;
                    updated_at = updated_at.max(current.updated_at);
                }
                if matches!(mode, WriteMode::Create) {
                    return Err(BackendError::AlreadyExists { id });
                }
            } else if matches!(mode, WriteMode::Update(_)) {
                return Err(missing(&id));
            }
        }
        tx.execute("INSERT INTO datasets(id,name,tag,hash,path,description_path,script_path,owner,merkle_version,file_count,total_bytes,created_at,updated_at,script_hash,script_commit,extra_json,last_verified_at,last_verify_status,last_verify_mode,busy_status,busy_owner,busy_since,sha256_enabled,content_updated_at)
        VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
        ON CONFLICT(id) DO UPDATE SET hash=excluded.hash,path=excluded.path,description_path=excluded.description_path,
        script_path=excluded.script_path,owner=excluded.owner,merkle_version=excluded.merkle_version,file_count=excluded.file_count,
        total_bytes=excluded.total_bytes,updated_at=excluded.updated_at,script_hash=excluded.script_hash,script_commit=excluded.script_commit,
        content_updated_at=excluded.content_updated_at,sha256_enabled=excluded.sha256_enabled,extra_json=excluded.extra_json,last_verified_at=excluded.last_verified_at,last_verify_status=excluded.last_verify_status,last_verify_mode=excluded.last_verify_mode",
        params![id,m.name,m.tag,m.hash,path_text(&m.path)?,path_text(&m.description_path)?,path_text(&m.script_path)?,m.owner,m.merkle_version,m.file_count,m.total_bytes,m.created_at,updated_at,m.script_hash,m.script_commit,serde_json::to_string(extra)?,m.last_verified_at,m.last_verify_status,m.last_verify_mode,
        (m.busy_status!=DataSetBusyStatus::Free).then(||m.busy_status.as_str()),m.busy_owner,m.busy_since,m.sha256_enabled,m.content_updated_at])?;
        tx.execute("DELETE FROM dataset_deps WHERE child_id=?", [&id])?;
        for dep in &m.dependencies {
            tx.execute(
                "INSERT OR IGNORE INTO dataset_deps(child_id,parent_id) VALUES (?,?)",
                [&id, dep],
            )?;
        }
        if let Some((rows, mode)) = files {
            tx.execute("DELETE FROM hash_checkpoints WHERE dataset_id=?", [&id])?;
            // Preserve annotations written while an update was hashing, even
            // if both commits fall within the same Unix timestamp second.
            let mut annotations = std::collections::HashMap::new();
            if matches!(mode, WriteMode::Update(_)) {
                let mut stmt = tx.prepare("SELECT rel_path,entry_type,extra_json FROM files WHERE dataset_id=? AND extra_json IS NOT NULL")?;
                let mut entries = stmt.query([&id])?;
                while let Some(r) = entries.next()? {
                    annotations.insert(
                        r.get::<_, Vec<u8>>(0)?,
                        (r.get::<_, u8>(1)?, r.get::<_, String>(2)?),
                    );
                }
            }
            tx.execute("DELETE FROM files WHERE dataset_id=?", [&id])?;
            let mut stmt=tx.prepare("INSERT INTO files(dataset_id,rel_path,entry_type,size,mtime_ns,content_hash,extra_json,sha256,link_dir,digest_origin,digest_source) VALUES (?,?,?,?,?,?,?,?,?,?,?)")?;
            for row in rows {
                let extra = if matches!(mode, WriteMode::Update(_)) {
                    annotations
                        .remove(row.rel_path.as_os_str().as_bytes())
                        .filter(|(kind, _)| *kind == row.entry_type as u8)
                        .map(|(_, json)| json)
                } else if row.extra.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&row.extra)?)
                };
                stmt.execute(params![
                    id,
                    row.rel_path.as_os_str().as_bytes(),
                    row.entry_type as u8,
                    row.size,
                    row.mtime_ns,
                    row.content_hash.as_slice(),
                    extra,
                    row.sha256.as_ref().map(|hash| hash.as_slice()),
                    row.link_dir,
                    row.origin.map(|o| o.as_str()),
                    row.source
                ])?;
            }
        }
        profiles::validate(&tx, &id)?;
        tx.commit()?;
        Ok(())
    }
}
use crate::view::{Definition, SavedView};
fn view_row(row: &rusqlite::Row<'_>) -> BackendResult<SavedView> {
    let name: String = row.get(0)?;
    let definition = Definition::read(&name, &row.get::<_, String>(1)?)?;
    Ok(SavedView {
        keys: definition.plan.keys(),
        steps: definition.plan.describe(),
        definition,
        owner: row.get(2)?,
        created_at: row.get(3)?,
        updated_at: row.get(4)?,
        source: String::new(),
    })
}
impl DatasetBackend for SqliteBackend {
    fn save_view(&self, def: &Definition, overwrite: bool) -> BackendResult<()> {
        let t = crate::utils::now();
        let count = self.writable()?.execute(
            "INSERT INTO views(name,definition,owner,created_at,updated_at)
            VALUES (?1,?2,?3,?4,?4) ON CONFLICT(name) DO UPDATE SET
            definition=excluded.definition,updated_at=excluded.updated_at WHERE ?5",
            params![
                def.name,
                serde_json::to_string(def)?,
                crate::utils::get_username()?,
                t,
                overwrite
            ],
        )?;
        if count == 0 {
            return Err(BackendError::Io {
                source: io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("View already exists: {}", def.name),
                ),
            });
        }
        Ok(())
    }
    fn get_view(&self, name: &str) -> BackendResult<Option<SavedView>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(
            "SELECT name,definition,owner,created_at,updated_at FROM views WHERE name=?",
        )?;
        stmt.query([name])?.next()?.map(view_row).transpose()
    }
    fn list_views(&self) -> BackendResult<Vec<SavedView>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(
            "SELECT name,definition,owner,created_at,updated_at FROM views ORDER BY name",
        )?;
        let mut rows = stmt.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            match view_row(row) {
                Ok(v) => out.push(v),
                // One unreadable definition must not hide the others.
                Err(e @ BackendError::InvalidInput(_)) => log::warn!("{e}"),
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
    fn delete_view(&self, name: &str) -> BackendResult<()> {
        if self
            .writable()?
            .execute("DELETE FROM views WHERE name=?", [name])?
            == 0
        {
            return Err(crate::view::missing(name));
        }
        Ok(())
    }
    fn db_path(&self) -> BackendResult<&Path> {
        Ok(&self.cfg.db_path)
    }
    fn hold(&self, m: &MetaData, status: DataSetBusyStatus) -> BackendResult<Option<MetaData>> {
        let held = MetaData {
            busy_status: status,
            busy_owner: Some(holder()?),
            busy_since: Some(crate::utils::now()),
            ..m.clone()
        };
        let id = m.id();
        let conn = self.writable()?;
        let mut marked = conn.execute(
            "UPDATE datasets SET busy_status=?,busy_owner=?,busy_since=?
             WHERE id=? AND busy_status IS NULL",
            params![status.as_str(), held.busy_owner, held.busy_since, id],
        )?;
        // No baseline yet: a first registration. Nothing is checked or cleared
        // here, the registration itself does that when it is written.
        if marked == 0 && m.hash.is_empty() {
            marked = conn.execute(
                "INSERT OR IGNORE INTO datasets(id,name,tag,hash,path,description_path,script_path,
                 owner,merkle_version,created_at,updated_at,busy_status,busy_owner,busy_since)
                 VALUES (?,?,?,'',?,?,?,?,?,?,?,?,?,?)",
                params![
                    id,
                    m.name,
                    m.tag,
                    path_text(&m.path)?,
                    path_text(&m.description_path)?,
                    path_text(&m.script_path)?,
                    m.owner,
                    m.merkle_version,
                    held.busy_since,
                    held.busy_since,
                    status.as_str(),
                    held.busy_owner,
                    held.busy_since
                ],
            )?;
            // A registration that stopped without cleaning up: take it over.
            if marked == 0 {
                let left: Option<Option<String>> = conn
                    .query_row(
                        "SELECT busy_owner FROM datasets WHERE id=? AND hash=''",
                        [&id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(owner) = left
                    && owner.as_deref().is_none_or(|o| abandoned(o))
                {
                    marked = conn.execute(
                        "UPDATE datasets SET busy_status=?,busy_owner=?,busy_since=?
                         WHERE id=? AND hash='' AND busy_owner IS ?",
                        params![status.as_str(), held.busy_owner, held.busy_since, id, owner],
                    )?;
                }
            }
        }
        Ok((marked == 1).then_some(held))
    }
    fn mark_status(&self, id: &str, status: DataSetBusyStatus) -> BackendResult<()> {
        let busy = status != DataSetBusyStatus::Free;
        let owner = if busy { Some(holder()?) } else { None };
        let conn = self.writable()?;
        // A placeholder has no registration to go back to.
        if !busy && conn.execute("DELETE FROM datasets WHERE id=? AND hash=''", [id])? == 1 {
            return Ok(());
        }
        updated(
            conn.execute(
                "UPDATE datasets SET busy_status=?,busy_owner=?,busy_since=? WHERE id=?",
                params![
                    busy.then(|| status.as_str()),
                    owner,
                    busy.then(crate::utils::now),
                    id
                ],
            )?,
            id,
        )
    }
    fn get_metadata(&self, id: &str) -> BackendResult<MetaData> {
        let c = self.conn()?;
        read_registration(&c, id)
    }
    fn list_all_metadata(&self) -> BackendResult<Vec<MetaData>> {
        let c = self.conn()?;
        let mut stmt = c.prepare(SELECT)?;
        let mut rows = stmt.query([])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            result.push(read_meta(row)?);
        }
        Ok(result)
    }
    fn save_metadata(&self, m: &MetaData) -> BackendResult<()> {
        self.save(m, None)
    }
    fn write_dataset(&self, m: &MetaData, rows: &[FileRow], mode: WriteMode) -> BackendResult<()> {
        self.save(m, Some((rows, mode)))
    }
    fn list_files(&self, id: &str) -> BackendResult<Vec<FileRow>> {
        let c = self.conn()?;
        read_files(&c, id)
    }
    fn write_file_extra(
        &self,
        id: &str,
        changes: &[(PathBuf, Extra)],
        merge: bool,
    ) -> BackendResult<()> {
        let mut c = self.writable()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        {
            let mut read =
                tx.prepare("SELECT extra_json FROM files WHERE dataset_id=? AND rel_path=?")?;
            let mut stmt =
                tx.prepare("UPDATE files SET extra_json=? WHERE dataset_id=? AND rel_path=?")?;
            for (path, change) in changes {
                let key = path.as_os_str().as_bytes();
                let prior = read
                    .query_row(params![id, key], |r| r.get::<_, Option<String>>(0))
                    .optional()?
                    .ok_or_else(|| {
                        BackendError::InvalidInput(format!("Unknown file in {id}: {path:?}"))
                    })?;
                let mut extra = if merge {
                    serde_json::from_str::<Extra>(prior.as_deref().unwrap_or("{}"))?
                } else {
                    Extra::new()
                };
                extra.extend(change.clone());
                stmt.execute(params![serde_json::to_string(&extra)?, id, key])?;
            }
        }
        updated(
            tx.execute(
                "UPDATE datasets SET updated_at=? WHERE id=?",
                params![crate::utils::now(), id],
            )?,
            id,
        )?;
        profiles::validate(&tx, id)?;
        tx.commit()?;
        Ok(())
    }
    fn set_extra(&self, id: &str, extra: Extra) -> BackendResult<()> {
        let mut c = self.writable()?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let prior = tx
            .query_row("SELECT extra_json FROM datasets WHERE id=?", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .ok_or_else(|| missing(id))?;
        let mut merged: Extra = serde_json::from_str(&prior)?;
        merged.extend(extra);
        updated(
            tx.execute(
                "UPDATE datasets SET extra_json=?,updated_at=? WHERE id=?",
                params![serde_json::to_string(&merged)?, crate::utils::now(), id],
            )?,
            id,
        )?;
        profiles::validate(&tx, id)?;
        tx.commit()?;
        Ok(())
    }
    fn unlock(&self, m: &MetaData) -> BackendResult<()> {
        let conn = self.writable()?;
        if conn.execute(
            "DELETE FROM datasets WHERE id=? AND hash='' AND coalesce(busy_status,'free')=?
             AND busy_owner IS ? AND busy_since IS ?",
            params![m.id(), m.busy_status.as_str(), m.busy_owner, m.busy_since],
        )? == 1
        {
            return Ok(());
        }
        unchanged(
            conn.execute(
                "UPDATE datasets SET busy_status=NULL,busy_owner=NULL,busy_since=NULL
             WHERE id=? AND coalesce(busy_status,'free')=? AND busy_owner IS ? AND busy_since IS ?",
                params![m.id(), m.busy_status.as_str(), m.busy_owner, m.busy_since],
            )?,
            m.id(),
        )
    }
    fn relocate(
        &self,
        before: &MetaData,
        path: &Path,
        rows: Option<&[FileRow]>,
    ) -> BackendResult<()> {
        let mut conn = self.writable()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let id = before.id();
        unchanged(tx.execute("UPDATE datasets SET path=?,content_updated_at=?,updated_at=max(coalesce(updated_at,0),?)
            WHERE id=? AND path=? AND hash=? AND merkle_version=? AND content_updated_at IS ?
            AND coalesce(busy_status,'free')='free'",
            params![path_text(path)?,crate::utils::content_stamp(),crate::utils::now(),id,path_text(&before.path)?,before.hash,before.merkle_version,before.content_updated_at])?,id.clone())?;
        if let Some(rows) = rows {
            let mut stmt =
                tx.prepare("UPDATE files SET mtime_ns=? WHERE dataset_id=? AND rel_path=?")?;
            for row in rows {
                if stmt.execute(params![
                    row.mtime_ns,
                    id,
                    row.rel_path.as_os_str().as_bytes()
                ])? != 1
                {
                    return Err(BackendError::Changed { id });
                }
            }
        }
        tx.execute("DELETE FROM hash_checkpoints WHERE dataset_id=?", [&id])?;
        tx.commit()?;
        Ok(())
    }
    fn mark_measured(&self, m: &MetaData) -> BackendResult<()> {
        self.writable()?.execute(
            "UPDATE files SET digest_origin='measured'
             WHERE dataset_id=?1 AND digest_origin='provided' AND EXISTS (
               SELECT 1 FROM datasets WHERE id=?1 AND hash=?2 AND merkle_version=?3
               AND content_updated_at IS ?4)",
            params![m.id(), m.hash, m.merkle_version, m.content_updated_at],
        )?;
        Ok(())
    }
    fn record_verify(&self, m: &MetaData, status: &str, mode: &str, at: i64) -> BackendResult<()> {
        unchanged(
            self.writable()?.execute(
                "UPDATE datasets SET last_verified_at=?,last_verify_status=?,last_verify_mode=?
             WHERE id=? AND hash=? AND path=? AND merkle_version=? AND content_updated_at IS ?
             AND coalesce(busy_status,'free') IN ('free','reading','verifying')",
                params![
                    at,
                    status,
                    mode,
                    m.id(),
                    m.hash,
                    path_text(&m.path)?,
                    m.merkle_version,
                    m.content_updated_at
                ],
            )?,
            m.id(),
        )
    }
    fn check_is_referenced(&self, id: &str) -> BackendResult<Vec<String>> {
        let c = self.conn()?;
        let mut stmt =
            c.prepare("SELECT child_id FROM dataset_deps WHERE parent_id=? ORDER BY child_id")?;
        Ok(stmt
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }
    fn delete_metadata(&self, id: &str) -> BackendResult<()> {
        updated(
            self.writable()?
                .execute("DELETE FROM datasets WHERE id=?", [id])?,
            id,
        )
    }
}
