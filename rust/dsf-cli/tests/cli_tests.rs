use assert_cmd::prelude::*;
use predicates::prelude::*;
use std::process::Command;

fn dsf() -> Command {
    Command::cargo_bin("dsf").expect("binary 'dsf' should be buildable")
}

#[test]
fn help_should_succeed_and_show_project_name() {
    dsf()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("DataSpringFlow"))
        .stdout(predicate::str::contains("query"))
        .stdout(predicate::str::contains("register"));
}

#[test]
fn version_should_succeed() {
    dsf()
        .arg("--version")
        .assert()
        .success()
        .stdout(predicate::str::contains("dsf"));
}

#[test]
fn no_args_should_fail_and_show_usage() {
    dsf()
        .assert()
        .failure()
        .stderr(predicate::str::contains("Usage").or(predicate::str::contains("USAGE")));
}

#[test]
fn query_without_id_should_fail() {
    dsf()
        .arg("query")
        .assert()
        .failure()
        .stderr(predicate::str::contains("required"));
}

#[test]
fn query_with_invalid_level_should_fail() {
    dsf()
        .args(["query", "mnist@v1", "--level", "super-deep"])
        .assert()
        .failure()
        .stderr(
            predicate::str::contains("invalid value")
                .or(predicate::str::contains("possible values")),
        );
}

#[test]
fn register_missing_required_args_should_fail() {
    dsf()
        .arg("register")
        .assert()
        .failure()
        .stderr(predicate::str::contains("required"));
}

#[test]
fn show_config_should_not_crash() {
    // 即使在没有预先配置文件的纯净容器中，也应该优雅输出或报错而不发生 panic 崩溃
    dsf().arg("show-config").assert().success().stdout(
        predicate::str::contains("=== DataSpringFlow Current Configuration ===")
            .or(predicate::str::contains("Failed to load configuration")),
    );
}

#[test]
fn init_global_parser_does_not_require_root() {
    dsf()
        .args(["init", "--global", "--help"])
        .assert()
        .success();
}

#[test]
fn archive_commands_round_trip_and_compare_offline() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("a"), b"abc").unwrap();
    let config = root.path().join("dataspringflow");
    fs::create_dir(&config).unwrap();
    let db = root.path().join("dsf.db");
    fs::write(
        config.join("config.yaml"),
        format!(
            "backend: {{private_sqlite_cfg: {{db_path: {}}}, global_repos: []}}",
            db.display()
        ),
    )
    .unwrap();
    let cli = || {
        let mut cmd = dsf();
        cmd.env("XDG_CONFIG_HOME", root.path());
        cmd
    };
    cli()
        .arg("migrate")
        .assert()
        .success()
        .stdout(predicate::str::contains("v0 -> v11"));
    let register = |name: &str, sha256: bool| {
        let mut cmd = cli();
        cmd.arg("register");
        if sha256 {
            cmd.arg("--sha256");
        }
        cmd.args(["--name", name, "--tag", "v1", "--path"])
            .arg(&data)
            .arg("--script-path")
            .arg(root.path())
            .args(["--jobs", "1", "--extra", "origin=demo"])
            .assert()
            .success()
            .stderr(predicate::str::contains("(3 read)"));
    };
    register("first", true);
    let manifest = root.path().join("files.jsonl");
    fs::write(
        &manifest,
        r#"{"path":"a","extra":{"rows":12,"part":"a,b"}}"#,
    )
    .unwrap();
    cli()
        .args(["set-file-extra", "first@v1", "--from"])
        .arg(&manifest)
        .assert()
        .success();
    fs::rename(data.join("a"), data.join("b")).unwrap();
    register("second", false);
    let result = cli()
        .args(["verify", "first@v1", "--show-diff", "--json"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    let diff = serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap();
    assert_eq!(diff["diff"]["removed"][0], "a");
    assert_eq!(diff["diff"]["added"][0], "b");
    fs::write(data.join("b"), "xyz").unwrap();
    cli().args(["update", "second@v1"]).assert().success();
    if !dsf_core::utils::is_root() {
        fs::set_permissions(&db, fs::Permissions::from_mode(0o444)).unwrap();
        cli()
            .args(["update", "first@v1"])
            .assert()
            .failure()
            .stderr(predicate::str::contains("Permission denied"));
        fs::set_permissions(&db, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::remove_dir_all(data).unwrap();
    cli()
        .args(["compare", "first@v1", "second@v1", "--json"])
        .assert()
        .failure()
        .stdout(predicate::str::contains("\"only_a\":[{"))
        .stdout(predicate::str::contains("\"only_b\":[{"));
    cli()
        .args(["export", "first@v1"])
        .assert()
        .success()
        .stdout(predicate::str::contains("\"a,b\""))
        .stdout(predicate::str::contains(
            "\"content_hash\",\"sha256\",\"extra.part\"",
        ))
        .stdout(predicate::str::contains(
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ))
        .stdout(predicate::str::contains(
            "6437b3ac38465133ffb63b75273a8db548c558465d79db03fd359c6cd5bd9d85",
        ));
    let result = cli()
        .args(["export", "first@v1", "--format", "jsonl"])
        .output()
        .unwrap();
    assert!(result.status.success());
    let lines: Vec<serde_json::Value> = String::from_utf8(result.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["_meta"]["merkle_version"], 2);
    assert_eq!(lines[1]["extra.rows"], 12);
    assert_eq!(
        lines[1]["sha256"],
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    for format in ["jsonl", "csv"] {
        cli()
            .args(["export", "second@v1", "--format", format])
            .assert()
            .success()
            .stdout(predicate::str::contains("sha256").not());
    }
}

#[test]
fn register_from_a_file_list_adopts_listed_digests() {
    use std::fs;
    let root = tempfile::tempdir().unwrap();
    let data = root.path().join("data");
    fs::create_dir(&data).unwrap();
    fs::write(data.join("a"), "abc").unwrap();
    fs::write(data.join("index"), "{}").unwrap();
    let config = root.path().join("dataspringflow");
    fs::create_dir(&config).unwrap();
    fs::write(
        config.join("config.yaml"),
        format!(
            "backend: {{private_sqlite_cfg: {{db_path: {}}}, global_repos: []}}",
            root.path().join("dsf.db").display()
        ),
    )
    .unwrap();
    let cli = || {
        let mut cmd = dsf();
        cmd.env("XDG_CONFIG_HOME", root.path());
        cmd
    };
    let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let list = root.path().join("files.jsonl");
    let register = |name: &str, extra: &[&str]| {
        let mut cmd = cli();
        cmd.args(["register", "--name", name, "--tag", "v1", "--path"])
            .arg(&data)
            .arg("--script-path")
            .arg(root.path())
            .arg("--files")
            .arg(&list)
            .args(extra);
        cmd.assert()
    };
    // Only the file without a digest is read: 2 of 5 bytes.
    fs::write(
        &list,
        format!(
            "{{\"path\":\"a\",\"size\":3,\"sha256\":\"{abc}\",\"source\":\"vendor list\"}}\n{{\"path\":\"index\",\"size\":2}}\n"
        ),
    )
    .unwrap();
    register("listed", &[])
        .success()
        .stderr(predicate::str::contains("(2 read)"));
    register("measured", &["--measure"])
        .success()
        .stderr(predicate::str::contains("(5 read)"));
    let export = cli()
        .args(["export", "listed@v1", "--format", "jsonl"])
        .output()
        .unwrap();
    let lines: Vec<serde_json::Value> = String::from_utf8(export.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines[0]["_meta"]["merkle_version"], 3);
    assert_eq!(lines[1]["path"], "a");
    assert_eq!(lines[1]["sha256"], abc);
    assert_eq!(lines[1]["digest_origin"], "provided");
    assert_eq!(lines[1]["digest_source"], "vendor list");
    assert_eq!(lines[2]["digest_origin"], "measured");
    // The directory holds a file the list does not name.
    fs::write(
        &list,
        format!("{{\"path\":\"a\",\"size\":3,\"sha256\":\"{abc}\"}}\n"),
    )
    .unwrap();
    register("short", &[])
        .failure()
        .stderr(predicate::str::contains("not in the file list: index"));
    // --measure and --files only make sense together, and not with --from.
    cli()
        .args(["register", "--name", "x", "--tag", "v1", "--path"])
        .arg(&data)
        .arg("--script-path")
        .arg(root.path())
        .arg("--measure")
        .assert()
        .failure();
}
