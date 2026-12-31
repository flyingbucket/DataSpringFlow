use dsf_core::{DsfError, backend::*, core::*, merkle::*, service::*};
use std::{
    fs,
    path::Path,
    sync::Mutex,
    time::{Duration, SystemTime},
};
use tempfile::tempdir;

fn setup(root: &Path) -> (DSFService, RegisterOptions, SqliteConfig) {
    let cfg = SqliteConfig::new(root.join("registry.db"));
    let service = DSFService::new(
        StackedBackend::new(StackedBackendConfig::new(cfg.clone(), vec![])).unwrap(),
    );
    let path = root.join("sample");
    fs::create_dir(&path).unwrap();
    fs::write(path.join("a"), "abc").unwrap();
    let opts = RegisterOptions {
        name: "data".into(),
        tag: "v1".into(),
        path,
        script_path: root.into(),
        ..Default::default()
    };
    (service, opts, cfg)
}
const ID: &str = "data@v1";

#[test]
fn quick_reuses_old_entries_but_full_reads_every_byte() {
    let root = tempdir().unwrap();
    let (svc, opts, _) = setup(root.path());
    let a = opts.path.join("a");
    let b = opts.path.join("b");
    fs::write(&b, "xyz").unwrap();
    let old = SystemTime::now() - Duration::from_secs(30);
    for p in [&a, &b] {
        fs::File::open(p).unwrap().set_modified(old).unwrap();
    }
    svc.register(opts, None).unwrap();
    let events = Mutex::new(Vec::new());
    let callback = |e: ProgressEvent| {
        events.lock().unwrap().push(e);
        Ok(())
    };
    let opts = HashOptions {
        mode: VerifyMode::Quick,
        jobs: Some(1),
        retries: None,
        progress: Some(&callback),
    };
    let check = || svc.verify_self_with(ID, true, None, opts).unwrap();
    let read = || events.lock().unwrap().last().unwrap().bytes_read;
    assert_eq!(check().status, DataSetStatus::Healthy);
    assert_eq!(read(), 0);
    fs::write(&a, "XYZ").unwrap();
    fs::File::open(&a).unwrap().set_modified(old).unwrap();
    assert_eq!(check().status, DataSetStatus::Healthy);
    assert_eq!(read(), 0);
    assert_eq!(
        svc.verify_self(ID, false, None).unwrap().status,
        DataSetStatus::Broken
    );
    fs::write(&b, "1234").unwrap();
    assert_eq!(check().status, DataSetStatus::Broken);
    assert_eq!(read(), 4);
    fs::File::open(&a)
        .unwrap()
        .set_modified(SystemTime::now() + Duration::from_secs(20))
        .unwrap();
    check();
    assert_eq!(read(), 7);
    let m = svc.query_meta(ID, None).unwrap().remove(0).1;
    assert_eq!(m.last_verify_mode.as_deref(), Some("quick"));
    assert_eq!(m.last_verify_status.as_deref(), Some("broken"));
}

#[test]
fn sha256_tracks_only_regular_files_without_changing_merkle() {
    let root = tempdir().unwrap();
    let (svc, mut opts, cfg) = setup(root.path());
    fs::create_dir(opts.path.join("dir")).unwrap();
    fs::write(opts.path.join("dir/empty"), b"").unwrap();
    std::os::unix::fs::symlink("a", opts.path.join("link")).unwrap();
    svc.register(opts.clone(), None).unwrap();
    let meta = || svc.query_meta(ID, None).unwrap().remove(0).1;
    let baseline = meta();
    assert!(!baseline.sha256_enabled);
    assert!(
        svc.list_files(ID, None)
            .unwrap()
            .iter()
            .all(|r| r.sha256.is_none())
    );

    opts.sha256 = true;
    opts.overwrite = true;
    svc.register(opts.clone(), None).unwrap();
    assert_eq!(meta().hash, baseline.hash);
    assert!(meta().sha256_enabled);
    let rows = svc.list_files(ID, None).unwrap();
    assert_eq!(rows.len(), 4);
    for row in &rows {
        let digest = row.sha256.map(dsf_core::utils::hashres_to_hex);
        match row.rel_path.to_str().unwrap() {
            "a" => assert_eq!(
                digest.as_deref(),
                Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
            ),
            "dir/empty" => assert_eq!(
                digest.as_deref(),
                Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
            ),
            "dir" | "link" => assert_eq!(digest, None),
            other => panic!("Unexpected entry {other}"),
        }
    }

    let conn = rusqlite::Connection::open(cfg.db_path).unwrap();
    conn.execute_batch("CREATE TRIGGER reject BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT,'write rejected'); END;").unwrap();
    opts.sha256 = false;
    assert!(svc.register(opts, None).is_err());
    assert!(meta().sha256_enabled);
    assert_eq!(svc.list_files(ID, None).unwrap(), rows);
}

#[test]
fn failed_replacement_preserves_hash_files_and_metadata() {
    let root = tempdir().unwrap();
    let (svc, opts, cfg) = setup(root.path());
    svc.register(opts.clone(), None).unwrap();
    let meta = || svc.query_meta(ID, None).unwrap().remove(0).1;
    let before = meta();
    assert_eq!((before.file_count, before.total_bytes), (Some(1), Some(3)));
    let old = svc.list_files(ID, None).unwrap();
    let conn = rusqlite::Connection::open(cfg.db_path).unwrap();
    conn.execute_batch("CREATE TRIGGER reject BEFORE INSERT ON files BEGIN SELECT RAISE(ABORT,'write rejected'); END;").unwrap();
    fs::write(opts.path.join("a"), "changed").unwrap();
    assert!(svc.update_merkle(ID, None).is_err());
    assert_eq!(before.hash, meta().hash);
    assert_eq!(old, svc.list_files(ID, None).unwrap());
    conn.execute_batch(
        "DROP TRIGGER reject; UPDATE datasets SET merkle_version=1; DELETE FROM files",
    )
    .unwrap();
    assert!(matches!(
        svc.verify_self(ID, false, None),
        Err(DsfError::NeedsRehash { .. })
    ));
    assert!(matches!(
        svc.list_files(ID, None),
        Err(DsfError::NeedsRehash { .. })
    ));
    svc.update_merkle(ID, None).unwrap();
    assert_eq!(
        svc.verify_self(ID, false, None).unwrap().status,
        DataSetStatus::Healthy
    );
    svc.delete_metadata(ID, true, None).unwrap();
    assert_eq!(
        conn.query_row("SELECT COUNT(*) FROM files", [], |r| r.get::<_, usize>(0))
            .unwrap(),
        0
    );
}

#[test]
fn metadata_and_complete_diff() {
    let root = tempdir().unwrap();
    let (svc, opts, _) = setup(root.path());
    let path = opts.path.clone();
    for f in ["remove", "change"] {
        fs::write(path.join(f), "x").unwrap();
    }
    svc.register(opts, None).unwrap();
    let extra = serde_json::from_str(r#"{"rows":42}"#).unwrap();
    let hash = svc.query_meta(ID, None).unwrap()[0].1.hash.clone();
    svc.set_extra(ID, extra, None).unwrap();
    assert_eq!(svc.query_meta(ID, None).unwrap()[0].1.hash, hash);
    fs::remove_file(path.join("remove")).unwrap();
    fs::remove_file(path.join("change")).unwrap();
    fs::create_dir(path.join("change")).unwrap();
    fs::write(path.join("a"), "diff").unwrap();
    fs::write(path.join("add"), "new").unwrap();
    let diff = svc.verify_self(ID, true, None).unwrap().diff.unwrap();
    assert_eq!(diff.removed, ["remove"]);
    assert_eq!(diff.added, ["add"]);
    assert_eq!(diff.type_changed, ["change"]);
    assert_eq!(
        (diff.modified[0].old_size, diff.modified[0].new_size),
        (3, 4)
    );
}
#[test]
fn metadata_graph_recorded_dependencies_and_comparison_do_not_require_data() {
    let root = tempdir().unwrap();
    let (svc, mut opts, _) = setup(root.path());
    svc.register(opts.clone(), None).unwrap();
    let original = opts.path.clone();
    opts.name = "child".into();
    opts.dependencies = vec![ID.into()];
    opts.deps_check = DepsCheck::Recorded;
    assert!(svc.register(opts.clone(), None).is_err());
    svc.verify_self(ID, false, None).unwrap();
    fs::rename(original.join("a"), original.join("renamed")).unwrap();
    opts.path = root.path().join("new");
    fs::rename(&original, &opts.path).unwrap();
    svc.register(opts.clone(), None).unwrap();
    fs::remove_dir_all(&opts.path).unwrap();
    let graph = svc.query_dependency_graph("child@v1", None).unwrap();
    assert_eq!(
        graph.datasets[ID].detailed_status.status,
        DataSetStatus::Healthy
    );
    let report = svc.compare(ID, "child@v1").unwrap();
    assert_eq!(report.shared[0].a, ["a"]);
    assert_eq!(report.shared[0].b, ["renamed"]);
    let e = svc.verify_self(ID, false, None).unwrap_err();
    assert!(e.to_string().contains("sample"));
}
#[test]
fn non_utf8_file_names_round_trip() {
    use std::os::unix::ffi::OsStrExt;
    let root = tempdir().unwrap();
    let (svc, opts, _) = setup(root.path());
    for raw in [b"\xff", b"\xfe"] {
        fs::write(opts.path.join(std::ffi::OsStr::from_bytes(raw)), "same").unwrap();
    }
    svc.register(opts, None).unwrap();
    let rows = svc.list_files(ID, None).unwrap();
    assert_eq!(rows.len(), 3);
    assert_ne!(rows[1].rel_path, rows[2].rel_path);
    assert_eq!(rows[1].content_hash, rows[2].content_hash);
}
#[test]
#[ignore = "one-million-file SQLite throughput benchmark"]
fn million_file_transaction() {
    let root = tempdir().unwrap();
    let (_, _, cfg) = setup(root.path());
    let db = SqliteBackend::new(cfg).unwrap();
    let m = MetaData {
        name: "large".into(),
        tag: "v1".into(),
        merkle_version: 2,
        ..Default::default()
    };
    let files: Vec<_> = (0..1_000_000)
        .map(|i| FileRow {
            rel_path: format!("{i:07}.bin").into(),
            size: 1,
            mtime_ns: 0,
            entry_type: EntryType::File,
            content_hash: [0; 32],
            sha256: None,
            link_dir: false,
            extra: Extra::new(),
            origin: None,
            source: None,
        })
        .collect();
    let start = std::time::Instant::now();
    db.save_dataset(&m, &files).unwrap();
    eprintln!("1M rows inserted in {:?}", start.elapsed());
    drop(files);
    assert_eq!(db.list_files(&m.id()).unwrap().len(), 1_000_000);
}

#[test]
fn single_file_root_reuses_content_and_annotations() {
    let root = tempdir().unwrap();
    let (svc, mut opts, _) = setup(root.path());
    opts.path.push("a");
    fs::File::open(&opts.path)
        .unwrap()
        .set_modified(SystemTime::UNIX_EPOCH)
        .unwrap();
    svc.register(opts, None).unwrap();
    let extra = serde_json::from_str::<Extra>(r#"{"rows":2}"#).unwrap();
    svc.set_file_extra(ID, &[(".".into(), extra.clone())], None)
        .unwrap();
    svc.update_with(
        ID,
        None,
        HashOptions {
            mode: VerifyMode::Quick,
            jobs: Some(1),
            retries: None,
            progress: Some(&|p| {
                assert_eq!(p.bytes_read, 0);
                Ok(())
            }),
        },
    )
    .unwrap();
    assert_eq!(svc.list_files(ID, None).unwrap()[0].extra, extra);
}

#[test]
fn stale_verification_and_unlock_cannot_clobber_another_task() {
    let root = tempdir().unwrap();
    let (svc, opts, cfg) = setup(root.path());
    svc.register(opts.clone(), None).unwrap();
    let db = SqliteBackend::new(cfg).unwrap();
    let original = db.get_metadata(ID).unwrap();
    svc.mark_status(ID, DataSetBusyStatus::Modifying, None)
        .unwrap();
    let marker = svc.activity(ID, None).unwrap();
    assert!(db.record_verify(&original, "healthy", "full", 1).is_err());
    svc.mark_status(ID, DataSetBusyStatus::Deleting, None)
        .unwrap();
    assert!(matches!(
        svc.unlock(&marker, None),
        Err(DsfError::Changed { .. })
    ));
    assert_eq!(
        svc.activity(ID, None).unwrap().busy_status,
        DataSetBusyStatus::Deleting
    );
    svc.mark_status(ID, DataSetBusyStatus::Free, None).unwrap();
    fs::write(opts.path.join("a"), "new").unwrap();
    svc.update_merkle(ID, None).unwrap();
    assert!(matches!(
        db.record_verify(&original, "broken", "full", 1),
        Err(DsfError::Changed { .. })
    ));
    assert!(
        db.write_dataset(&original, &[], WriteMode::Update(&original))
            .is_err()
    );
    assert_eq!(
        db.get_metadata(ID).unwrap().last_verify_status.as_deref(),
        Some("healthy")
    );
    svc.delete_metadata(ID, true, None).unwrap();
    assert!(db.set_extra(ID, Extra::new()).is_err());
    assert!(db.get_metadata(ID).is_err());
}

#[test]
fn private_and_read_only_global_use_distinct_archives() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempdir().unwrap();
    let (svc, mut opts, cfg) = setup(root.path());
    drop(svc);
    let shared = root.path().join("shared");
    fs::create_dir(&shared).unwrap();
    let path = shared.join("dsf.db");
    let config_path = root.path().join("global.yaml");
    fs::write(&config_path,format!("groups: {{auditor: null}}\nbackend: {{private_sqlite_cfg: {{db_path: {}}}, global_repos: []}}",path.display())).unwrap();
    let addr = GlobalBackendAddr::Sqlite { config_path };
    let target = BackendAddr::Global { addr: addr.clone() };
    let open = || {
        DSFService::new(
            StackedBackend::new(StackedBackendConfig::new(cfg.clone(), vec![addr.clone()]))
                .unwrap(),
        )
    };
    let svc = open();
    svc.register(opts.clone(), Some(&target)).unwrap();
    let m = svc.activity(ID, Some(&target)).unwrap();
    assert_eq!(
        m.description_path,
        shared.join(format!("descriptions/{ID}.md"))
    );
    assert!(m.description_path.exists());
    drop(svc);
    let mut wal = SqliteConfig::new(path.clone());
    wal.wal = true;
    drop(SqliteBackend::new(wal).unwrap());
    drop(SqliteBackend::new(SqliteConfig::new(path.clone())).unwrap());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o555)).unwrap();
    let svc = open();
    assert_eq!(svc.list_files(ID, Some(&target)).unwrap().len(), 1);
    assert_eq!(
        svc.verify_self(ID, false, Some(&target)).unwrap().status,
        DataSetStatus::Healthy
    );
    if !dsf_core::utils::is_root() {
        assert_eq!(
            svc.update_merkle(ID, Some(&target)).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        assert_eq!(
            svc.activity(ID, Some(&target)).unwrap().last_verified_at,
            None
        );
    }
    opts.name = "copy".into();
    opts.dependencies = vec![ID.into()];
    opts.deps_check = DepsCheck::None;
    svc.register(opts, None).unwrap();
    assert_eq!(svc.compare(ID, "copy@v1").unwrap().shared.len(), 1);
    let refs = svc.check_is_referenced(ID).unwrap();
    assert_eq!(refs.references[0].1, "copy@v1");
    assert_eq!(refs.warning, Some("未包含其他用户的私有登记"));
    drop(svc);
    if !dsf_core::utils::is_root() {
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o000)).unwrap();
        let private = open();
        assert!(private.query_meta("copy@v1", None).is_ok());
        assert!(matches!(
            private.query_meta(ID, Some(&target)),
            Err(DsfError::PermissionDenied { .. })
        ));
    }
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn unreadable_subtree_is_never_silently_skipped() {
    use std::os::unix::fs::PermissionsExt;
    if dsf_core::utils::is_root() {
        return;
    }
    let root = tempdir().unwrap();
    let (svc, opts, _) = setup(root.path());
    let sub = opts.path.join("blocked");
    fs::create_dir(&sub).unwrap();
    let chmod = |mode| fs::set_permissions(&sub, fs::Permissions::from_mode(mode)).unwrap();
    chmod(0);
    let registration = svc.register(opts.clone(), None);
    chmod(0o700);
    assert!(registration.unwrap_err().to_string().contains("blocked"));
    svc.register(opts, None).unwrap();
    chmod(0);
    let verify = svc.verify_self(ID, true, None);
    chmod(0o700);
    assert!(verify.unwrap_err().to_string().contains("blocked"));
    assert_eq!(svc.activity(ID, None).unwrap().last_verified_at, None);
}

#[test]
fn force_heal_cannot_bypass_broken_ancestors() {
    let root = tempdir().unwrap();
    let (svc, mut opts, _) = setup(root.path());
    svc.register(opts.clone(), None).unwrap();
    let upstream = opts.path.join("a");
    opts.path = root.path().join("derived");
    fs::create_dir(&opts.path).unwrap();
    opts.name = "child".into();
    opts.dependencies = vec![ID.into()];
    svc.register(opts.clone(), None).unwrap();
    fs::write(upstream, "broken").unwrap();
    opts.name = "grandchild".into();
    opts.dependencies = vec!["child@v1".into()];
    opts.force_heal = true;
    assert!(svc.register(opts, None).is_err());
    assert_eq!(
        svc.activity("child@v1", None)
            .unwrap()
            .last_verify_status
            .as_deref(),
        Some("broken_deps")
    );
}
