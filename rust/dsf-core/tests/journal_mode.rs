use dsf_core::backend::{SqliteBackend, SqliteConfig};
use std::time::{Duration, Instant};
use tempfile::tempdir;

fn config(path: &std::path::Path, wal: bool) -> SqliteConfig {
    let mut cfg = SqliteConfig::new(path.to_owned());
    cfg.wal = wal;
    cfg.busy_timeout_ms = 300;
    cfg
}

// Leaving WAL needs exclusive access and SQLite does not call the busy handler for
// it. A registry reopened in the other journal mode right after it was dropped used
// to fail at once on machines with one or two CPUs.
#[test]
fn reopening_in_the_other_journal_mode_right_after_a_drop_succeeds() {
    let root = tempdir().unwrap();
    let path = root.path().join("dsf.db");
    for round in 0..20 {
        drop(SqliteBackend::new(config(&path, round % 2 == 0)).unwrap());
    }
}

#[test]
fn journal_mode_switch_waits_for_another_connection_only_until_the_busy_timeout() {
    let root = tempdir().unwrap();
    let path = root.path().join("dsf.db");
    drop(SqliteBackend::new(config(&path, true)).unwrap());
    // A connection that goes away within the timeout only delays the switch.
    let reader = rusqlite::Connection::open(&path).unwrap();
    let closer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(reader);
    });
    drop(SqliteBackend::new(config(&path, false)).unwrap());
    closer.join().unwrap();
    // One that stays makes the switch give up after the timeout, not hang.
    drop(SqliteBackend::new(config(&path, true)).unwrap());
    let reader = rusqlite::Connection::open(&path).unwrap();
    let _: i64 = reader
        .query_row("SELECT count(*) FROM datasets", [], |r| r.get(0))
        .unwrap();
    let started = Instant::now();
    assert!(SqliteBackend::new(config(&path, false)).is_err());
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_secs(5));
}
