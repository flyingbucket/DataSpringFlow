//! Registration from a caller's file list: listed SHA-256 digests are taken as
//! given, everything else is read. Nothing depends on what a file is called.

use dsf_core::{backend::*, core::*, merkle::*, service::*};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{fs, path::Path, sync::Mutex};
use tempfile::tempdir;

const ID: &str = "data@v1";
const FILES: [(&str, &str); 3] = [
    ("manifest.json", "{}"),
    ("a.bin", "abc"),
    ("sub/b.bin", "xyz"),
];

fn sha(data: &str) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn setup(root: &Path) -> (DSFService, RegisterOptions) {
    let cfg = SqliteConfig::new(root.join("registry.db"));
    let service =
        DSFService::new(StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap());
    let path = root.join("sample");
    fs::create_dir_all(path.join("sub")).unwrap();
    for (name, data) in FILES {
        fs::write(path.join(name), data).unwrap();
    }
    let opts = RegisterOptions {
        name: "data".into(),
        tag: "v1".into(),
        path,
        script_path: root.into(),
        ..Default::default()
    };
    (service, opts)
}

/// Every file listed with its size; the named ones without a digest.
fn listing(without_digest: &[&str]) -> Option<FileList> {
    let rows = FILES
        .iter()
        .map(|(name, data)| {
            let mut row = json!({"path": name, "size": data.len(), "source": "vendor list"});
            if !without_digest.contains(name) {
                row["sha256"] = json!(sha(data));
            }
            serde_json::from_value(row).unwrap()
        })
        .collect();
    Some(FileList::Rows(rows))
}

/// Registers and returns the number of content bytes that were read.
fn register(svc: &DSFService, opts: RegisterOptions) -> Result<u64, dsf_core::DsfError> {
    let read = Mutex::new(0);
    let callback = |e: ProgressEvent| {
        *read.lock().unwrap() = e.bytes_read;
        Ok(())
    };
    let hashing = HashOptions {
        progress: Some(&callback),
        ..Default::default()
    };
    svc.register_with(opts, None, hashing)?;
    Ok(*read.lock().unwrap())
}

fn origins(svc: &DSFService) -> Vec<(String, Option<Origin>)> {
    svc.list_files(ID, None)
        .unwrap()
        .into_iter()
        .filter(|r| r.entry_type == EntryType::File)
        .map(|r| (r.rel_path.display().to_string(), r.origin))
        .collect()
}

fn root_hash(svc: &DSFService) -> String {
    svc.activity(ID, None).unwrap().hash
}

#[test]
fn listed_digests_are_adopted_without_reading() {
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    opts.files = listing(&[]);
    assert_eq!(register(&svc, opts).unwrap(), 0);
    let meta = svc.activity(ID, None).unwrap();
    assert_eq!(meta.merkle_version, SHA256_LEAVES);
    assert!(meta.sha256_enabled);
    assert_eq!(meta.file_count, Some(3));
    let rows = svc.list_files(ID, None).unwrap();
    for row in rows.iter().filter(|r| r.entry_type == EntryType::File) {
        let data = FILES
            .iter()
            .find(|(n, _)| Path::new(n) == row.rel_path)
            .unwrap()
            .1;
        assert_eq!(row.origin, Some(Origin::Provided));
        assert_eq!(row.source.as_deref(), Some("vendor list"));
        assert_eq!(
            row.sha256.unwrap().as_slice(),
            Sha256::digest(data).as_slice()
        );
        assert_eq!(row.content_hash, row.sha256.unwrap());
    }
}

#[test]
fn only_files_without_a_digest_are_read_whatever_they_are_called() {
    for unlisted in ["manifest.json", "sub/b.bin"] {
        let root = tempdir().unwrap();
        let (svc, mut opts) = setup(root.path());
        opts.files = listing(&[unlisted]);
        let size = FILES.iter().find(|(n, _)| *n == unlisted).unwrap().1.len() as u64;
        assert_eq!(register(&svc, opts).unwrap(), size);
        for (path, origin) in origins(&svc) {
            let expected = if path == unlisted {
                Origin::Measured
            } else {
                Origin::Provided
            };
            assert_eq!(origin, Some(expected), "{path}");
        }
    }
}

#[test]
fn the_root_hash_does_not_depend_on_who_computed_the_digests() {
    let mut roots = Vec::new();
    for (without, measure) in [(&[][..], false), (&["a.bin"][..], false), (&[][..], true)] {
        let root = tempdir().unwrap();
        let (svc, mut opts) = setup(root.path());
        opts.files = listing(without);
        opts.measure = measure;
        let read = register(&svc, opts).unwrap();
        if measure {
            assert_eq!(read, 8);
            assert!(
                origins(&svc)
                    .iter()
                    .all(|(_, o)| *o == Some(Origin::Measured))
            );
        }
        roots.push(root_hash(&svc));
    }
    assert!(roots.iter().all(|r| *r == roots[0]));

    // The default rule hashes the same bytes to another root, with the same SHA-256.
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    opts.sha256 = true;
    svc.register(opts, None).unwrap();
    assert_eq!(svc.activity(ID, None).unwrap().merkle_version, VERSION);
    assert_ne!(root_hash(&svc), roots[0]);
    for row in svc.list_files(ID, None).unwrap() {
        assert_eq!(row.origin, None);
        if row.entry_type == EntryType::File {
            assert_ne!(row.content_hash, row.sha256.unwrap());
        }
    }
}

#[test]
fn a_list_that_disagrees_with_the_directory_is_refused() {
    let root = tempdir().unwrap();
    let (svc, opts) = setup(root.path());
    let refused = |files: Option<FileList>, measure: bool, part: &str| {
        let mut opts = opts.clone();
        opts.files = files;
        opts.measure = measure;
        let message = register(&svc, opts).unwrap_err().to_string();
        assert!(message.contains(part), "{message}");
        assert!(svc.activity(ID, None).is_err(), "nothing may be registered");
    };
    let rows = |edit: &dyn Fn(&mut Vec<serde_json::Value>)| {
        let mut rows: Vec<_> = FILES
            .iter()
            .map(|(n, d)| json!({"path": n, "size": d.len(), "sha256": sha(d)}))
            .collect();
        edit(&mut rows);
        Some(FileList::Rows(
            rows.into_iter()
                .map(|r| serde_json::from_value(r).unwrap())
                .collect(),
        ))
    };
    // A file on disk that the list does not name.
    refused(
        rows(&|r| drop(r.remove(0))),
        false,
        "not in the file list: manifest.json",
    );
    // A listed file that does not exist.
    refused(
        rows(&|r| r.push(json!({"path": "ghost", "size": 1}))),
        false,
        "not a regular file of the dataset: ghost",
    );
    // A directory is not a regular file.
    refused(
        rows(&|r| r.push(json!({"path": "sub", "size": 0}))),
        false,
        "not a regular file of the dataset: sub",
    );
    refused(
        rows(&|r| r[1]["size"] = json!(4)),
        false,
        "size differs from the file list: a.bin",
    );
    refused(
        rows(&|r| r.push(r[1].clone())),
        false,
        "names a path twice: a.bin",
    );
    refused(
        rows(&|r| r[1]["path"] = json!("../a.bin")),
        false,
        "must be relative and normalized",
    );
    // A wrong digest goes unnoticed unless the caller asks for measurement.
    let wrong = rows(&|r| r[1]["sha256"] = json!(sha("ABC")));
    refused(wrong, true, "differs from the file list: a.bin");
    // measure needs a list.
    refused(None, true, "file list");
}

#[test]
fn full_verification_turns_provided_digests_into_measured_ones() {
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    let path = opts.path.clone();
    opts.files = listing(&[]);
    register(&svc, opts).unwrap();
    let before = root_hash(&svc);
    let quick = HashOptions {
        mode: VerifyMode::Quick,
        ..Default::default()
    };
    let status = |opts| svc.verify_self_with(ID, false, None, opts).unwrap().status;

    assert_eq!(status(quick), DataSetStatus::Healthy);
    assert!(
        origins(&svc)
            .iter()
            .all(|(_, o)| *o == Some(Origin::Provided))
    );
    assert_eq!(status(HashOptions::default()), DataSetStatus::Healthy);
    assert!(
        origins(&svc)
            .iter()
            .all(|(_, o)| *o == Some(Origin::Measured))
    );
    assert_eq!(root_hash(&svc), before);
    let row = &svc.list_files(ID, None).unwrap()[0];
    assert_eq!(row.source.as_deref(), Some("vendor list"));

    // Same size, other bytes: only reading the content can tell.
    let file = path.join("a.bin");
    let stamp = fs::metadata(&file).unwrap().modified().unwrap();
    fs::write(&file, "ABC").unwrap();
    fs::File::open(&file).unwrap().set_modified(stamp).unwrap();
    assert_eq!(status(HashOptions::default()), DataSetStatus::Broken);
}

#[test]
fn a_wrong_provided_digest_is_found_by_full_verification_and_stays_provided() {
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    let mut rows = match listing(&[]).unwrap() {
        FileList::Rows(rows) => rows,
        FileList::Path(_) => unreachable!(),
    };
    rows[1].sha256 = Some(Sha256::digest("ABC").into());
    opts.files = Some(FileList::Rows(rows));
    register(&svc, opts).unwrap();
    let result = svc.verify_self(ID, false, None).unwrap();
    assert_eq!(result.status, DataSetStatus::Broken);
    assert!(
        origins(&svc)
            .iter()
            .all(|(_, o)| *o == Some(Origin::Provided))
    );
}

#[test]
fn update_keeps_the_rule_and_measures() {
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    let path = opts.path.clone();
    opts.files = listing(&[]);
    register(&svc, opts).unwrap();
    let before = root_hash(&svc);
    fs::write(path.join("c.bin"), "new").unwrap();
    svc.update_merkle(ID, None).unwrap();
    let meta = svc.activity(ID, None).unwrap();
    assert_eq!(meta.merkle_version, SHA256_LEAVES);
    assert_ne!(meta.hash, before);
    assert_eq!(meta.file_count, Some(4));
    assert!(
        origins(&svc)
            .iter()
            .all(|(_, o)| *o == Some(Origin::Measured))
    );
    assert_eq!(
        svc.verify_self(ID, false, None).unwrap().status,
        DataSetStatus::Healthy
    );
}

#[test]
fn a_list_can_be_read_from_a_jsonl_file_and_content_compared_across_rules() {
    let root = tempdir().unwrap();
    let (svc, mut opts) = setup(root.path());
    let list = root.path().join("files.jsonl");
    let lines: Vec<_> = FILES
        .iter()
        .map(|(n, d)| json!({"path": n, "size": d.len(), "sha256": sha(d)}).to_string())
        .collect();
    fs::write(&list, lines.join("\n") + "\n\n").unwrap();
    let mut other = opts.clone();
    let template = opts.clone();
    opts.files = Some(FileList::Path(list.clone()));
    assert_eq!(register(&svc, opts).unwrap(), 0);

    // The same directory under the default rule, with and without SHA-256.
    other.name = "plain".into();
    other.sha256 = true;
    svc.register(other.clone(), None).unwrap();
    let report = svc.compare(ID, "plain@v1").unwrap();
    assert_eq!(
        (
            report.shared.len(),
            report.only_a.len(),
            report.only_b.len()
        ),
        (3, 0, 0)
    );
    other.name = "nosha".into();
    other.sha256 = false;
    svc.register(other, None).unwrap();
    let message = svc.compare(ID, "nosha@v1").unwrap_err().to_string();
    assert!(message.contains("no SHA-256"), "{message}");

    fs::write(&list, "{\"path\": \"a.bin\"}\n").unwrap();
    let mut bad = template;
    bad.name = "bad".into();
    bad.files = Some(FileList::Path(list));
    let message = svc.register(bad, None).unwrap_err().to_string();
    assert!(message.contains("line 1"), "{message}");
}

#[test]
fn listed_digests_must_be_lowercase_hex_of_the_right_length() {
    for digest in ["abc", &sha("abc").to_uppercase(), &"z".repeat(64)] {
        let row = json!({"path": "a.bin", "size": 3, "sha256": digest});
        assert!(
            serde_json::from_value::<ListedFile>(row).is_err(),
            "{digest}"
        );
    }
    let row = json!({"path": "a.bin", "size": 3, "mode": "provided"});
    assert!(serde_json::from_value::<ListedFile>(row).is_err());
}
