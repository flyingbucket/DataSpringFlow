use super::{BackendError, BackendResult};
use rusqlite::{Connection, TransactionBehavior};
const STEPS: &[&str] = &[r#"CREATE TABLE IF NOT EXISTS datasets (
                id                TEXT PRIMARY KEY,
                name              TEXT NOT NULL,
                tag               TEXT NOT NULL,
                hash              TEXT NOT NULL,
                path              TEXT NOT NULL,
                description_path  TEXT NOT NULL,
                script_path       TEXT NOT NULL,
                owner             TEXT NOT NULL,
                dependencies_json TEXT NOT NULL,
                merkle_tree_path  TEXT NOT NULL,
                busy_status       TEXT DEFAULT NULL
            );

            CREATE UNIQUE INDEX IF NOT EXISTS idx_datasets_name_tag
            ON datasets(name, tag);
            "#,
    // v2: do not mix v1 digests with v2 file records.
    "CREATE TABLE files(
        dataset_id TEXT NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
        rel_path BLOB NOT NULL, entry_type INTEGER NOT NULL CHECK(entry_type IN (0,1,2)),
        size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
        content_hash BLOB NOT NULL CHECK(length(content_hash)=32),
        extra_json TEXT, PRIMARY KEY(dataset_id,rel_path)
    ) WITHOUT ROWID;
    ALTER TABLE datasets ADD COLUMN merkle_version INTEGER NOT NULL DEFAULT 1;
    ALTER TABLE datasets ADD COLUMN file_count INTEGER;
    ALTER TABLE datasets ADD COLUMN total_bytes INTEGER;
    ALTER TABLE datasets DROP COLUMN merkle_tree_path;",
    // v3
    "ALTER TABLE datasets ADD COLUMN created_at INTEGER;
    ALTER TABLE datasets ADD COLUMN updated_at INTEGER;
    ALTER TABLE datasets ADD COLUMN script_hash TEXT;
    ALTER TABLE datasets ADD COLUMN script_commit TEXT;
    ALTER TABLE datasets ADD COLUMN extra_json TEXT NOT NULL DEFAULT '{}';",
    // v4
    "ALTER TABLE datasets ADD COLUMN last_verified_at INTEGER;
    ALTER TABLE datasets ADD COLUMN last_verify_status TEXT;
    ALTER TABLE datasets ADD COLUMN last_verify_mode TEXT;",
    // v5: cross-registry parents deliberately have no foreign key.
    "CREATE TABLE dataset_deps(
        child_id TEXT NOT NULL REFERENCES datasets(id) ON DELETE CASCADE,
        parent_id TEXT NOT NULL, PRIMARY KEY(child_id,parent_id)
    ) WITHOUT ROWID;
    CREATE INDEX idx_deps_parent ON dataset_deps(parent_id);
    INSERT INTO dataset_deps SELECT DISTINCT d.id,j.value FROM datasets d,json_each(d.dependencies_json) j;
    ALTER TABLE datasets DROP COLUMN dependencies_json;",
    // v6
    "ALTER TABLE datasets ADD COLUMN busy_owner TEXT;
    ALTER TABLE datasets ADD COLUMN busy_since INTEGER;",
    // v7: existing files have no measured SHA-256. Never infer it from user annotations.
    "ALTER TABLE datasets ADD COLUMN sha256_enabled INTEGER NOT NULL DEFAULT 0 CHECK(sha256_enabled IN (0,1));
    ALTER TABLE files ADD COLUMN sha256 BLOB CHECK(sha256 IS NULL OR (entry_type=0 AND typeof(sha256)='blob' AND length(sha256)=32));",
    // v8: annotation writes do not invalidate an in-flight content operation.
    "ALTER TABLE datasets ADD COLUMN content_updated_at INTEGER;
     UPDATE datasets SET content_updated_at=updated_at*1000000000;
     ALTER TABLE files ADD COLUMN link_dir INTEGER NOT NULL DEFAULT 0;
     CREATE TABLE hash_checkpoints(
        dataset_id TEXT NOT NULL, root BLOB NOT NULL, rel_path BLOB NOT NULL,
        size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL, ctime_ns INTEGER NOT NULL,
        content_hash BLOB NOT NULL CHECK(length(content_hash)=32), sha256 BLOB CHECK(length(sha256)=32),
        PRIMARY KEY(dataset_id,root,rel_path)
     ) WITHOUT ROWID;
     CREATE TRIGGER clear_checkpoints AFTER DELETE ON datasets BEGIN
       DELETE FROM hash_checkpoints WHERE dataset_id=OLD.id;
     END;",
    // v9: view definitions only. Groups are always computed from metadata.
    "CREATE TABLE views(
        name TEXT PRIMARY KEY, definition TEXT NOT NULL, owner TEXT NOT NULL,
        created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
    );",
    // v10: local policy, without rewriting registrations, files or views.
    "CREATE TABLE profiles(
        name TEXT NOT NULL, version TEXT NOT NULL, schema_json TEXT NOT NULL,
        owner TEXT NOT NULL, created_at INTEGER NOT NULL, PRIMARY KEY(name,version)
    ) WITHOUT ROWID;
    CREATE TABLE profile_rules(prefix TEXT PRIMARY KEY, name TEXT NOT NULL) WITHOUT ROWID;",
    // v11: who computed a file's SHA-256 under the SHA-256 leaf rule, and the
    // caller's note about where a supplied digest comes from. Existing rows keep NULL.
    "ALTER TABLE files ADD COLUMN digest_origin TEXT CHECK(digest_origin IN ('provided','measured'));
    ALTER TABLE files ADD COLUMN digest_source TEXT;",
    // v12: busy states registering and verifying, which older versions cannot
    // read. A registration in progress is a placeholder row with an empty hash;
    // removing it keeps the checkpoints, so an interrupted registration resumes.
    "DROP TRIGGER clear_checkpoints;
     CREATE TRIGGER clear_checkpoints AFTER DELETE ON datasets WHEN OLD.hash<>'' BEGIN
       DELETE FROM hash_checkpoints WHERE dataset_id=OLD.id;
     END;",
];
pub const VERSION: usize = STEPS.len();
fn version(c: &Connection) -> BackendResult<usize> {
    Ok(c.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? as usize)
}
pub fn backup_path(db: &std::path::Path, version: usize) -> std::path::PathBuf {
    let mut file = db.as_os_str().to_owned();
    file.push(format!(".bak-v{version}"));
    file.into()
}

// The caller holds the writer reservation. A separate reader sees the last
// committed snapshot, including WAL pages, without racing another migration.
fn backup(tx: &Connection, current: usize) -> BackendResult<()> {
    let Some(path) = tx.path().filter(|p| !p.is_empty()) else {
        return Ok(());
    };
    if current == 0 && !tx.table_exists(None, "datasets")? {
        return Ok(());
    }
    let db = std::path::Path::new(path);
    let tmp = tempfile::NamedTempFile::new_in(db.parent().unwrap_or(std::path::Path::new(".")))?;
    let source = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.backup("main", tmp.path(), None)?;
    tmp.as_file().sync_all()?;
    let dest = backup_path(db, current);
    tmp.persist(&dest).map_err(|e| e.error)?;
    log::info!("Registry backup saved to {}", dest.display());
    for v in 0..current {
        let old = backup_path(db, v);
        if let Err(e) = std::fs::remove_file(&old)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn!("Could not remove previous backup {}: {e}", old.display());
        }
    }
    Ok(())
}

pub fn migrate(c: &mut Connection, readonly: bool) -> BackendResult<usize> {
    let before = version(c)?;
    if before > VERSION {
        return Err(BackendError::SchemaTooNew { version: before });
    }
    if before == VERSION {
        return Ok(before);
    }
    if readonly {
        return Err(BackendError::SchemaOutdated { version: before });
    }
    let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current = version(&tx)?;
    if current > VERSION {
        return Err(BackendError::SchemaTooNew { version: current });
    }
    if current < VERSION {
        backup(&tx, current)?;
    }
    for (i, sql) in STEPS.iter().enumerate().skip(current) {
        if i + 1 == 5 {
            // json_each also accepts objects and scalars. Reject malformed legacy
            // lists instead of silently converting them into different edges.
            let mut stmt = tx.prepare("SELECT dependencies_json FROM datasets")?;
            for value in stmt.query_map([], |r| r.get::<_, String>(0))? {
                serde_json::from_str::<Vec<String>>(&value?)?;
            }
        }
        tx.execute_batch(sql)?;
        if i + 1 == 8 {
            // A directory link has descendants or the empty directory digest.
            // Use the indexed raw-byte prefix range without touching the data.
            tx.execute(
                "UPDATE files AS f SET link_dir=1 WHERE entry_type=2 AND size=0 AND
                 (content_hash=? OR EXISTS (SELECT 1 FROM files AS child
                   WHERE child.dataset_id=f.dataset_id
                     AND child.rel_path>=CAST(f.rel_path||x'2f' AS BLOB)
                     AND child.rel_path<CAST(f.rel_path||x'30' AS BLOB)))",
                [blake3::hash(b"dsf-merkle-v2\0").as_bytes().as_slice()],
            )?;
            tx.execute_batch(
                "UPDATE datasets SET (file_count,total_bytes)=(
                    SELECT count(*),coalesce(sum(size),0) FROM files
                    WHERE dataset_id=datasets.id AND entry_type!=1 AND link_dir=0)
                 WHERE id IN (SELECT dataset_id FROM files WHERE entry_type=2);",
            )?;
        }
        tx.pragma_update(None, "user_version", (i + 1) as u32)?;
    }
    tx.commit()?;
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn legacy() -> Connection {
        let c = Connection::open_in_memory().unwrap();
        c.execute_batch(STEPS[0]).unwrap();
        c.execute_batch(r#"INSERT INTO datasets VALUES('a@v1','a','v1','old','/data','/description','/script','alice','["upstream@v1"]','old-path',NULL)"#).unwrap();
        c
    }
    #[test]
    fn preserves_legacy_registration_and_rejects_newer_versions() {
        let mut c = legacy();
        assert!(matches!(
            migrate(&mut c, true),
            Err(BackendError::SchemaOutdated { .. })
        ));
        assert_eq!(migrate(&mut c, false).unwrap(), 0);
        assert_eq!(migrate(&mut c, true).unwrap(), VERSION);
        let query = "SELECT count(*) FROM datasets d JOIN dataset_deps ON child_id=d.id WHERE parent_id='upstream@v1' AND d.path='/data' AND d.description_path='/description' AND d.owner='alice' AND d.hash='old' AND merkle_version=1 AND created_at IS NULL";
        assert_eq!(c.query_row(query, [], |r| r.get::<_, u32>(0)).unwrap(), 1);
        c.pragma_update(None, "user_version", 99).unwrap();
        assert!(matches!(
            migrate(&mut c, false),
            Err(BackendError::SchemaTooNew { .. })
        ));
    }
    #[test]
    fn v6_preserves_merkle_and_annotations_without_inventing_sha256() {
        let mut c = legacy();
        for step in &STEPS[1..6] {
            c.execute_batch(step).unwrap();
        }
        c.pragma_update(None, "user_version", 6).unwrap();
        c.execute_batch(
            r#"UPDATE datasets SET merkle_version=2;
            INSERT INTO files VALUES('a@v1',x'61',0,3,123,zeroblob(32),'{"sha256":"vendor"}');"#,
        )
        .unwrap();
        assert!(matches!(
            migrate(&mut c, true),
            Err(BackendError::SchemaOutdated { version: 6 })
        ));
        assert_eq!(migrate(&mut c, false).unwrap(), 6);
        assert_eq!(migrate(&mut c, false).unwrap(), VERSION);
        let preserved = c
            .query_row(
                r#"SELECT count(*) FROM files f JOIN datasets d ON f.dataset_id=d.id
            WHERE d.hash='old' AND d.merkle_version=2 AND d.sha256_enabled=0
            AND f.content_hash=zeroblob(32) AND f.extra_json='{"sha256":"vendor"}'
            AND f.sha256 IS NULL"#,
                [],
                |r| r.get::<_, u32>(0),
            )
            .unwrap();
        assert_eq!(preserved, 1);
        assert!(c.execute("UPDATE files SET sha256=x'ff'", []).is_err());
    }

    #[test]
    fn bad_legacy_dependencies_roll_back_every_step() {
        let mut c = legacy();
        c.execute_batch("UPDATE datasets SET dependencies_json='invalid'")
            .unwrap();
        assert!(migrate(&mut c, false).is_err());
        assert_eq!(version(&c).unwrap(), 0);
        assert_eq!(
            c.query_row("SELECT merkle_tree_path FROM datasets", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "old-path"
        );
        assert!(c.prepare("SELECT * FROM files").is_err());
    }
}
