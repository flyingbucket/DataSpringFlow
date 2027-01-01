//! Queries and views through the service, with results worked out by hand.
//! Every query also carries `check` steps, so SQL and memory must agree as well.
use dsf_core::backend::{SqliteConfig, StackedBackend, StackedBackendConfig};
use dsf_core::query::Plan;
use dsf_core::service::{DSFService, RegisterOptions};
use dsf_core::view::{Definition, Selection};
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;

struct Registry {
    dir: TempDir,
    svc: DSFService,
}
impl Registry {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let cfg = StackedBackendConfig::new(SqliteConfig::new(dir.path().join("dsf.db")), vec![]);
        let svc = DSFService::new(StackedBackend::new(cfg).unwrap());
        Self { dir, svc }
    }
    /// Register a directory with the given files (path, size) and metadata.
    fn add(&self, name: &str, files: &[(&str, usize)], extra: Value) {
        let root = self.dir.path().join(name);
        for (rel, size) in files {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![b'x'; *size]).unwrap();
        }
        let script = self.dir.path().join("script.py");
        fs::write(&script, "").unwrap();
        self.svc
            .register(
                RegisterOptions {
                    name: name.into(),
                    tag: "v1".into(),
                    path: root,
                    script_path: script,
                    extra: serde_json::from_value(extra).unwrap(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
    }
    /// Run steps with a check after each one; rows sorted by their JSON text.
    fn run(&self, source: &str, steps: Value) -> Vec<Value> {
        let mut checked = vec![json!("check")];
        for step in steps.as_array().unwrap() {
            checked.extend([step.clone(), json!("check")]);
        }
        let plan: Plan =
            serde_json::from_value(json!({"source": source, "steps": checked})).unwrap();
        let table = self.svc.collect(&plan).unwrap();
        let Value::Array(mut rows) = serde_json::to_value(table).unwrap() else {
            unreachable!()
        };
        rows.sort_by_key(|r| r.to_string());
        rows
    }
    fn error(&self, source: &str, steps: Value) -> String {
        serde_json::from_value::<Plan>(json!({"source": source, "steps": steps}))
            .map_err(dsf_core::DsfError::from)
            .and_then(|p| self.svc.collect(&p))
            .unwrap_err()
            .to_string()
    }
}
/// Compare the rows of a query with the expected rows, in any order.
macro_rules! same {
    ($found:expr, $expected:expr $(,)?) => {
        assert_eq!($found, rows(json!($expected)))
    };
}
/// Expected rows in the order `run` returns them.
fn rows(expected: Value) -> Vec<Value> {
    let Value::Array(mut rows) = expected else {
        unreachable!()
    };
    rows.sort_by_key(|r| r.to_string());
    rows
}
fn col(name: &str) -> Value {
    json!({"col": name})
}

/// A covers January and February, B only January.
fn two_months() -> Registry {
    let r = Registry::new();
    r.add(
        "a",
        &[("jan.dat", 60), ("sub/feb.dat", 40)],
        json!({"kind": "raw", "start": "2026-01-10", "end": "2026-03-01"}),
    );
    r.add(
        "b",
        &[("jan.dat", 50)],
        json!({"kind": "raw", "start": "2026-01-01T00:00:00Z", "end": "2026-02-01"}),
    );
    r
}
fn by_month() -> Value {
    json!([
        {"filter": {"eq": [col("extra.kind"), {"lit": "raw"}]}},
        {"with_columns": {
            "kind": col("extra.kind"),
            "month": {"date_range": [col("extra.start"), col("extra.end"), "month"]}}},
        {"explode": "month"},
    ])
}
fn then(mut steps: Value, more: Value) -> Value {
    steps
        .as_array_mut()
        .unwrap()
        .extend(more.as_array().unwrap().iter().cloned());
    steps
}
fn sum_bytes(keys: Value) -> Value {
    json!({"group_by": {"keys": keys, "agg": {"n": "count", "bytes": {"sum": col("total_bytes")}}}})
}

#[test]
fn sums_follow_the_rows_and_unique_removes_repeats() {
    let r = two_months();
    let month = json!({"kind": col("kind"), "month": col("month")});
    same!(
        r.run(
            "datasets",
            then(by_month(), json!([sum_bytes(month.clone())]))
        ),
        [
            json!({"kind": "raw", "month": "2026-01", "n": 2, "bytes": 150}),
            json!({"kind": "raw", "month": "2026-02", "n": 1, "bytes": 100}),
        ]
    );
    let kind = json!({"kind": col("kind")});
    // A has two rows after the explode, so it is added twice.
    same!(
        r.run(
            "datasets",
            then(by_month(), json!([sum_bytes(kind.clone())]))
        ),
        [json!({"kind": "raw", "n": 3, "bytes": 250})]
    );
    // Aggregating an aggregate adds the monthly totals: the same 250.
    let again = json!({"group_by": {"keys": kind, "agg": {"bytes": {"sum": col("bytes")}, "months": "count"}}});
    same!(
        r.run(
            "datasets",
            then(by_month(), json!([sum_bytes(month), again]))
        ),
        [json!({"kind": "raw", "bytes": 250, "months": 2})]
    );
    let once = json!([
        {"select": {"id": col("id"), "kind": col("kind"), "total_bytes": col("total_bytes")}},
        "unique",
        sum_bytes(json!({"kind": col("kind")})),
    ]);
    same!(
        r.run("datasets", then(by_month(), once)),
        [json!({"kind": "raw", "n": 2, "bytes": 150})]
    );
    let distinct = json!([{"group_by": {"agg": {"n": {"count_distinct": col("id")}, "first": {"min": col("month")}, "last": {"max": col("month")}}}}]);
    same!(
        r.run("datasets", then(by_month(), distinct)),
        [json!({"n": 2, "first": "2026-01", "last": "2026-02"})]
    );
}

#[test]
fn files_carry_their_dataset_and_skip_directories() {
    let r = two_months();
    r.svc
        .set_file_extra(
            "a@v1",
            &[
                (
                    "jan.dat".into(),
                    serde_json::from_value(json!({"date": "2026-01-10", "tags": ["x", "y"]}))
                        .unwrap(),
                ),
                (
                    "sub/feb.dat".into(),
                    serde_json::from_value(json!({"date": "2026-02-03"})).unwrap(),
                ),
            ],
            None,
        )
        .unwrap();
    let rows = r.run(
        "files",
        json!([{"select": {"id": col("dataset.id"), "rel_path": col("rel_path"), "size": col("size"),
            "kind": col("dataset.extra.kind"), "date": col("extra.date"), "entry_type": col("entry_type")}}]),
    );
    assert_eq!(
        rows,
        [
            json!({"id": "a@v1", "rel_path": "jan.dat", "size": 60, "kind": "raw", "date": "2026-01-10", "entry_type": "file"}),
            json!({"id": "a@v1", "rel_path": "sub/feb.dat", "size": 40, "kind": "raw", "date": "2026-02-03", "entry_type": "file"}),
            json!({"id": "b@v1", "rel_path": "jan.dat", "size": 50, "kind": "raw", "date": null, "entry_type": "file"}),
        ]
    );
    let root = r.dir.path().join("a");
    same!(
        r.run("files", json!([
            {"filter": {"and": [
                {"ge": [{"to_timestamp": col("extra.date")}, {"lit": 1769904000}]},
                {"starts_with": [col("rel_path"), "sub/"]}]}},
            {"select": {"path": col("path"), "month": {"date_trunc": ["month", col("extra.date")]}}}])),
        [json!({"path": root.join("sub/feb.dat"), "month": "2026-02"})]
    );
    // Days with data and bytes per month, from the files themselves.
    same!(
        r.run("files", json!([
            {"filter": {"not": {"is_null": col("extra.date")}}},
            {"group_by": {"keys": {"month": {"date_trunc": ["month", col("extra.date")]}},
                "agg": {"days": {"count_distinct": col("extra.date")}, "bytes": {"sum": col("size")}}}}])),
        [json!({"month": "2026-01", "days": 1, "bytes": 60}), json!({"month": "2026-02", "days": 1, "bytes": 40})]
    );
    same!(
        r.run("files", json!([{"filter": {"contains": [col("extra.tags"), "y"]}}, {"select": {"rel_path": col("rel_path")}}])),
        [json!({"rel_path": "jan.dat"})]
    );
}

#[test]
fn values_keep_their_types() {
    let r = Registry::new();
    for (name, x) in [
        ("i", json!(1)),
        ("f", json!(1.0)),
        ("t", json!("1")),
        ("b", json!(true)),
        ("h", json!(1.5)),
    ] {
        r.add(name, &[("f", 1)], json!({"x": x, "list": [x, x, "z"]}));
    }
    r.add("none", &[("f", 1)], json!({"list": []}));
    r.add("null", &[("f", 1)], json!({"x": null, "list": "single"}));
    let names = |condition: Value| -> Vec<String> {
        r.run(
            "datasets",
            json!([{"filter": condition}, {"select": {"name": col("name")}}]),
        )
        .iter()
        .map(|row| row["name"].as_str().unwrap().to_owned())
        .collect()
    };
    let x = || col("extra.x");
    assert_eq!(names(json!({"eq": [x(), {"lit": 1}]})), ["f", "i"]);
    assert_eq!(names(json!({"eq": [x(), {"lit": "1"}]})), ["t"]);
    assert_eq!(names(json!({"eq": [x(), {"lit": true}]})), ["b"]);
    // A different type is a different value; a missing value is neither.
    assert_eq!(names(json!({"ne": [x(), {"lit": 1}]})), ["b", "h", "t"]);
    assert_eq!(names(json!({"gt": [x(), {"lit": 1}]})), ["h"]);
    assert_eq!(names(json!({"le": [x(), {"lit": "1"}]})), ["t"]);
    assert_eq!(
        names(json!({"is_in": [x(), [1, "1", 2.5]]})),
        ["f", "i", "t"]
    );
    assert_eq!(names(json!({"is_null": x()})), ["none", "null"]);
    assert_eq!(
        names(json!({"not": {"eq": [x(), {"lit": 1}]}})),
        ["b", "h", "t"]
    );
    assert_eq!(
        names(json!({"or": [{"eq": [x(), {"lit": 1.5}]}, {"is_null": x()}]})),
        ["h", "none", "null"]
    );
    assert_eq!(
        names(json!({"contains": [col("extra.list"), 1]})),
        ["f", "i"]
    );
    assert_eq!(names(json!({"starts_with": [x(), "1"]})), ["t"]);
    assert_eq!(names(x()), ["b"]);

    let count = |steps: Value| {
        r.run(
            "datasets",
            then(
                steps,
                json!([{"group_by": {"keys": {"x": x()}, "agg": {"n": "count"}}}]),
            ),
        )
    };
    // 1 and 1.0 are one number; "1" and true stay apart; no value is its own group.
    same!(
        count(json!([])),
        [
            json!({"x": "1", "n": 1}),
            json!({"x": 1, "n": 2}),
            json!({"x": 1.5, "n": 1}),
            json!({"x": null, "n": 2}),
            json!({"x": true, "n": 1}),
        ]
    );
    same!(
        r.run("datasets", json!([{"group_by": {"agg": {
            "kinds": {"count_distinct": x()}, "sum": {"sum": x()}, "low": {"min": x()}, "high": {"max": x()}}}}])),
        [json!({"kinds": 4, "sum": 4.5, "low": 1, "high": "1"})]
    );
    // An empty array and a missing value keep their row; a scalar is its own element.
    let exploded = r.run("datasets", json!([{"explode": "extra.list"}, {"select": {"name": col("name"), "v": col("extra.list")}}]));
    assert_eq!(exploded.len(), 5 * 3 + 2);
    assert!(exploded.contains(&json!({"name": "none", "v": null})));
    assert!(exploded.contains(&json!({"name": "null", "v": "single"})));
    assert_eq!(
        exploded
            .iter()
            .filter(|row| **row == json!({"name": "b", "v": true}))
            .count(),
        2
    );
    assert_eq!(
        r.run(
            "datasets",
            json!([{"explode": "extra.list"}, {"select": {"v": col("extra.list")}}, "unique"])
        )
        .len(),
        7
    );
}

#[test]
fn mistakes_are_reported_before_anything_runs() {
    let r = two_months();
    for (steps, wanted) in [
        (
            json!([{"filter": col("extra.kind")}, {"filter": col("nope")}]),
            "step 2 (filter): unknown column \"nope\"",
        ),
        (
            json!([{"select": {"n": col("name")}}, {"filter": col("id")}]),
            "available: n",
        ),
        (
            json!([{"filter": {"lt": [col("name"), {"lit": 3}]}}]),
            "cannot compare text with number",
        ),
        (
            json!([{"filter": col("name")}]),
            "expected a condition, got text",
        ),
        (
            json!([{"group_by": {"agg": {"s": {"sum": col("name")}}}}]),
            "cannot sum text",
        ),
        (json!([{"explode": "total_bytes"}]), "not an array"),
        (
            json!([{"with_columns": {"a b\"": col("id")}}]),
            "invalid column",
        ),
        (
            json!([{"filter": {"eq": [col("id"), {"lit": null}]}}]),
            "a string, boolean",
        ),
    ] {
        let e = r.error("datasets", steps);
        assert!(e.contains(wanted), "{e}");
    }
    let long: Vec<_> = (0..65).map(|_| json!("unique")).collect();
    assert!(
        r.error("datasets", json!(long))
            .contains("at most 64 steps")
    );
    // Long chains stay flat: no parser stack overflow.
    let chain: Vec<_> = (0..64)
        .map(|i| json!({"with_columns": {format!("c{i}"): {"date_trunc": ["day", col("created_at")]}}}))
        .collect();
    assert_eq!(r.run("datasets", json!(chain)).len(), 2);
}

fn view(name: &str, source: &str, steps: Value) -> Definition {
    Definition::new(
        name.into(),
        serde_json::from_value(json!({"source": source, "steps": steps})).unwrap(),
        None,
    )
}
fn show(r: &Registry, name: &str, at: &[&str], depth: Option<usize>) -> Value {
    let at: Vec<String> = at.iter().map(|s| s.to_string()).collect();
    let sel = Selection {
        at: &at,
        depth,
        members: true,
    };
    serde_json::to_value(r.svc.view_show(name, false, sel).unwrap()).unwrap()
}

#[test]
fn a_view_counts_each_dataset_once_at_every_level() {
    let r = two_months();
    r.add("c", &[("x", 7)], json!({"kind": "other"}));
    let keys = json!({"kind": col("extra.kind"), "month": col("month")});
    let steps = then(by_month(), json!([sum_bytes(keys)]));
    let report = r
        .svc
        .view_create(&view("months", "datasets", steps), false, None)
        .unwrap();
    assert_eq!(report.dataset_count, 2);
    assert_eq!(report.missing["month"], 0);

    let tree = show(&r, "months", &[], None);
    // A appears in two months but counts once in the total and under its kind.
    assert_eq!(
        (
            tree["dataset_count"].as_u64(),
            tree["file_count"].as_u64(),
            tree["total_bytes"].as_u64()
        ),
        (Some(2), Some(3), Some(150))
    );
    assert_eq!(tree["members"], json!(["a@v1", "b@v1"]));
    assert_eq!(tree["statuses"]["unverified"], 2);
    let raw = &tree["groups"]["raw"];
    assert_eq!(raw["total_bytes"], 150);
    assert_eq!(raw["groups"]["2026-01"]["total_bytes"], 150);
    assert_eq!(raw["groups"]["2026-02"]["total_bytes"], 100);
    assert_eq!(raw["groups"]["2026-02"]["members"], json!(["a@v1"]));
    assert_eq!(
        show(&r, "months", &["raw", "2026-02"], None),
        raw["groups"]["2026-02"]
    );
    assert_eq!(show(&r, "months", &[], Some(0))["groups"], json!({}));
    let at = ["raw".to_string(), "2026-03".to_string()];
    let sel = Selection {
        at: &at,
        depth: None,
        members: false,
    };
    assert!(
        r.svc
            .view_show("months", false, sel)
            .unwrap_err()
            .to_string()
            .contains("unknown group path")
    );

    // The files of the member datasets, also for a single group.
    let files = r.svc.view_files("months", false, &[], "", (0, 10)).unwrap();
    assert_eq!(files.total, 3);
    let listed: Vec<_> = files
        .files
        .iter()
        .map(|f| (f.dataset_id.as_str(), f.rel_path.as_str(), f.size))
        .collect();
    assert_eq!(
        listed,
        [
            ("a@v1", "jan.dat", 60),
            ("a@v1", "sub/feb.dat", 40),
            ("b@v1", "jan.dat", 50)
        ]
    );
    assert_eq!(
        files.files[1].path,
        r.dir.path().join("a/sub/feb.dat").to_str().unwrap()
    );
    let feb = ["raw".to_string(), "2026-02".to_string()];
    assert_eq!(
        r.svc
            .view_files("months", false, &feb, "", (0, 10))
            .unwrap()
            .total,
        2
    );
    assert_eq!(
        r.svc
            .view_files("months", false, &[], "FEB", (0, 10))
            .unwrap()
            .total,
        1
    );
    let page = r.svc.view_files("months", false, &[], "", (2, 1)).unwrap();
    assert_eq!((page.total, page.files[0].dataset_id.as_str()), (3, "b@v1"));

    // Without an aggregation the view is the datasets of its rows; missing keys get a name.
    r.svc
        .view_create(&view("all", "datasets", json!([])), false, None)
        .unwrap();
    assert_eq!(show(&r, "all", &[], None)["total_bytes"], 157);
    let by_kind =
        json!([{"group_by": {"keys": {"start": col("extra.start")}, "agg": {"n": "count"}}}]);
    let report = r
        .svc
        .view_create(&view("starts", "datasets", by_kind), false, None)
        .unwrap();
    assert_eq!((report.dataset_count, report.missing["start"]), (3, 1));
    assert_eq!(
        show(&r, "starts", &[], None)["groups"]["(未设置)"]["members"],
        json!(["c@v1"])
    );

    // A select that drops the ID and a unique before the aggregation change nothing here.
    let narrow = json!([{"select": {"kind": col("extra.kind")}}, "unique", {"group_by": {"keys": {"kind": col("kind")}, "agg": {"n": "count"}}}]);
    r.svc
        .view_create(&view("kinds", "datasets", narrow), false, None)
        .unwrap();
    let kinds = show(&r, "kinds", &[], None);
    assert_eq!(kinds["groups"]["raw"]["members"], json!(["a@v1", "b@v1"]));
    assert_eq!(kinds["total_bytes"], 157);

    let listed = serde_json::to_value(r.svc.view_list(None).unwrap()).unwrap();
    assert_eq!(listed[2]["name"], "months");
    assert_eq!(listed[2]["keys"], json!(["kind", "month"]));
    assert_eq!(listed[2]["steps"][2], "explode(month)");
    assert!(
        r.svc
            .view_create(&view("months", "datasets", json!([])), false, None)
            .is_err()
    );
    assert!(
        r.svc
            .view_create(
                &view("bad", "datasets", json!([{"filter": col("nope")}])),
                false,
                None
            )
            .is_err()
    );
}

#[test]
fn a_view_over_files_selects_files() {
    let r = two_months();
    r.svc
        .set_file_extra(
            "a@v1",
            &[(
                "sub/feb.dat".into(),
                serde_json::from_value(json!({"day": "2026-02-03"})).unwrap(),
            )],
            None,
        )
        .unwrap();
    let steps = json!([
        {"filter": {"starts_with": [col("rel_path"), "jan"]}},
        {"group_by": {"keys": {"day": col("extra.day")}, "agg": {"bytes": {"sum": col("size")}}}},
    ]);
    r.svc
        .view_create(&view("january", "files", steps), false, None)
        .unwrap();
    let tree = show(&r, "january", &[], None);
    assert_eq!(
        (
            tree["dataset_count"].as_u64(),
            tree["file_count"].as_u64(),
            tree["total_bytes"].as_u64()
        ),
        (Some(2), Some(2), Some(110))
    );
    let files = r
        .svc
        .view_files("january", false, &[], "", (0, 10))
        .unwrap();
    assert_eq!(files.total, 2);
    assert!(
        files
            .files
            .iter()
            .all(|f| f.rel_path == "jan.dat" && f.sha256.is_none())
    );

    // Checks never reach a saved view.
    let checked = view("checked", "files", json!(["check", "unique", "check"]));
    assert_eq!(checked.plan.describe(), ["unique()"]);
    r.svc.view_create(&checked, false, None).unwrap();
    assert_eq!(show(&r, "checked", &[], None)["total_bytes"], 150);
}

#[test]
fn views_saved_by_earlier_versions_are_reported() {
    let r = two_months();
    r.svc
        .view_create(&view("new", "datasets", json!([])), false, None)
        .unwrap();
    let db = rusqlite::Connection::open(r.dir.path().join("dsf.db")).unwrap();
    db.execute(
        "INSERT INTO views VALUES('old', ?1, 'me', 0, 0)",
        [r#"{"version":1,"name":"old","description":null,"scope":"all","where":[],"group_by":["tag"]}"#],
    )
    .unwrap();
    let names: Vec<_> = r
        .svc
        .view_list(None)
        .unwrap()
        .into_iter()
        .map(|v| v.definition.name)
        .collect();
    assert_eq!(names, ["new"]);
    let e = r.svc.view_definition("old", false).unwrap_err().to_string();
    assert!(
        e.contains("Views saved before v0.5.2 have to be created again"),
        "{e}"
    );
    r.svc.view_delete("old", None).unwrap();
}

#[test]
fn a_reader_takes_the_beginning_of_a_result_within_a_time_limit() {
    use dsf_core::DsfError;
    use std::time::Duration;
    let registry = Registry::new();
    for name in ["a", "b", "c"] {
        registry.add(name, &[("x", 1), ("y", 2)], json!({"kind": "raw"}));
    }
    let minute = Duration::from_secs(60);
    let plan = dsf_core::query::parse_text(
        r#"svc.files().filter(col("dataset.extra.kind") == "raw").select("rel_path")"#,
    )
    .unwrap();

    // Six rows exist; the reader keeps two and still learns how many there are.
    let (table, total) = registry.svc.collect_first(&plan, 2, minute).unwrap();
    assert_eq!((table.rows.len(), total), (2, 6));
    assert_eq!(table.columns, ["rel_path"]);
    let (table, total) = registry.svc.collect_first(&plan, 100, minute).unwrap();
    assert_eq!((table.rows.len(), total), (6, 6));
    let (table, total) = registry.svc.collect_first(&plan, 0, minute).unwrap();
    assert_eq!((table.rows.len(), total), (0, 6));
    // Query text and a plan file are the same query.
    assert_eq!(registry.svc.collect(&plan).unwrap().rows.len(), 6);

    // With no time at all the query is stopped, and says so.
    let stopped = registry
        .svc
        .collect_first(&plan, 2, Duration::ZERO)
        .unwrap_err();
    assert!(
        matches!(stopped, DsfError::QueryStopped { seconds: 0 }),
        "{stopped}"
    );
    // A query without rows has nothing to stop at; it just ends.
    let none = dsf_core::query::parse_text(r#"svc.files().filter(col("size") > 99)"#).unwrap();
    assert_eq!(registry.svc.collect_first(&none, 2, minute).unwrap().1, 0);
}
