//! Random operator chains over random registries: SQL and the in-memory
//! evaluation have to agree after every step.
use super::{Agg, Expr, GroupBy, Literal, Named, Plan, Session, Source, Step, Unit};
use crate::{
    DsfError,
    backend::{SqliteBackend, SqliteConfig},
    view::Scope,
};
use rusqlite::{Connection, params};
use serde_json::{Value as Json, json};
use std::{path::Path, time::Duration};

struct Random(u64);
impl Random {
    fn next(&mut self) -> u64 {
        // SplitMix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    fn pick<T: Clone>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len())].clone()
    }
}

fn scalar(r: &mut Random) -> Json {
    r.pick(&[
        json!("a"),
        json!("ab"),
        json!("é\"x"),
        json!(""),
        json!("1"),
        json!(1),
        json!(1.0),
        json!(-2.5),
        json!(0.1),
        json!(9_007_199_254_740_993i64),
        json!(true),
        json!(false),
        json!(null),
        json!("2026-01-31"),
        json!("2026-03-01T01:00:00+02:00"),
        json!(1_790_000_000),
    ])
}
fn extra(r: &mut Random) -> Json {
    let mut out = json!({});
    for key in ["x", "y"] {
        if !r.one_in(4) {
            out[key] = scalar(r);
        }
    }
    if !r.one_in(4) {
        let n = r.below(4);
        out["list"] = (0..n).map(|_| scalar(r)).collect();
    }
    if r.one_in(3) {
        out["list"] = scalar(r);
    }
    if !r.one_in(3) {
        out["deep"] = json!({"a.b": scalar(r), "list": [[1], {"k": "v"}, "a"]});
    }
    let month = 1 + r.below(6);
    out["start"] = json!(format!("2026-{month:02}-15"));
    if !r.one_in(4) {
        let month = 1 + r.below(8);
        out["end"] = json!(format!("2026-{month:02}-15T12:30:00.75Z"));
    }
    out
}
/// Two registries that share some IDs, with directories, links and odd paths.
fn registries(r: &mut Random, dir: &Path) -> [std::path::PathBuf; 2] {
    ["private#1.db", "global.db"].map(|name| {
        let path = dir.join(name);
        drop(SqliteBackend::new(SqliteConfig::new(path.clone()).build()).unwrap());
        let mut c = Connection::open(&path).unwrap();
        let tx = c.transaction().unwrap();
        for i in 0..12 {
            if r.one_in(3) {
                continue;
            }
            let root = r.pick(&["/data/a", "/data/b/", "/"]);
            tx.execute(
                "INSERT INTO datasets(id,name,tag,hash,path,description_path,script_path,owner,
                 merkle_version,file_count,total_bytes,created_at,last_verified_at,last_verify_status,extra_json)
                 VALUES(?1,?2,'v1','h',?3,'','','me',2,?4,?5,?6,?7,?8,?9)",
                params![
                    format!("d{i}@v1"),
                    format!("d{i}"),
                    root,
                    r.below(4) as i64,
                    r.below(100) as i64,
                    1_790_000_000 + r.below(100_000_000) as i64,
                    (!r.one_in(2)).then(|| r.below(9) as i64),
                    r.pick(&[None, Some("healthy"), Some("broken"), Some("broken_deps")]),
                    extra(r).to_string(),
                ],
            )
            .unwrap();
            for (j, rel) in [".", "a/b.dat", "c.dat", "d"].iter().enumerate() {
                if r.one_in(3) {
                    continue;
                }
                let kind = r.pick(&[0, 0, 0, 1, 2]);
                tx.execute(
                    "INSERT INTO files(dataset_id,rel_path,entry_type,size,mtime_ns,content_hash,extra_json,sha256,link_dir)
                     VALUES(?1,?2,?3,?4,?5,zeroblob(32),?6,?7,?8)",
                    params![
                        format!("d{i}@v1"),
                        rel.as_bytes(),
                        kind,
                        r.below(50) as i64,
                        j as i64 * 1_500_000_000 - 1_200_000_000,
                        (!r.one_in(3)).then(|| extra(r).to_string()),
                        (kind == 0 && r.one_in(2)).then_some([7u8; 32]),
                        kind == 2 && r.one_in(2),
                    ],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
        path
    })
}

/// Mostly a column that exists at this point of the chain, sometimes a field
/// below it or a name that may not exist. Steps with mistakes are discarded, so
/// the generator does not track types.
fn column(r: &mut Random, visible: &[String]) -> Expr {
    let fields = [
        "x",
        "y",
        "list",
        "deep.\"a.b\"",
        "deep.list",
        "start",
        "end",
        "k",
    ];
    let other = [
        "p",
        "q",
        "extra",
        "id",
        "size",
        "dataset.extra",
        "dataset.id",
    ];
    // Half of the time a field of the additional metadata: that is where values
    // of every type meet.
    let objects: Vec<_> = visible.iter().filter(|c| c.ends_with("extra")).collect();
    let mut name = if r.one_in(8) {
        r.pick(&other).to_string()
    } else if !objects.is_empty() && r.one_in(2) {
        r.pick(&objects).clone()
    } else {
        r.pick(visible)
    };
    if name.ends_with("extra") && !r.one_in(8) || r.one_in(12) {
        name = format!("{name}.{}", r.pick(&fields));
    }
    Expr::Col(name)
}
fn literal(r: &mut Random) -> Literal {
    r.pick(&[
        Literal::Text("a".into()),
        Literal::Text("é\"x".into()),
        Literal::Text("1".into()),
        Literal::Text("healthy".into()),
        Literal::Text("2026-02".into()),
        Literal::Int(1),
        Literal::Int(9_007_199_254_740_992),
        Literal::Float(0.1),
        Literal::Float(20.5),
        Literal::Bool(true),
        Literal::Bool(false),
        Literal::Int(1_770_000_000),
    ])
}
fn expression(r: &mut Random, s: &[String], depth: usize) -> Expr {
    if depth == 0 || r.one_in(3) {
        return if r.one_in(6) {
            Expr::Lit(literal(r))
        } else {
            column(r, s)
        };
    }
    let unit = r.pick(&[Unit::Year, Unit::Month, Unit::Day]);
    let mut e = || Box::new(expression(r, s, depth - 1));
    match (e(), e()) {
        (a, b) => match r.below(12) {
            0..5 => condition(r, s, depth),
            5 => Expr::ToTimestamp(a),
            6 | 7 => Expr::DateTrunc(unit, a),
            8 | 9 => Expr::DateRange(a, b, if unit == Unit::Day { Unit::Month } else { unit }),
            _ => *a,
        },
    }
}
fn condition(r: &mut Random, s: &[String], depth: usize) -> Expr {
    let depth = depth.saturating_sub(1);
    let a = expression(r, s, depth);
    let b = if r.one_in(3) {
        expression(r, s, depth)
    } else {
        Expr::Lit(literal(r))
    };
    let two = Box::new((a.clone(), b));
    let a = Box::new(a);
    match r.below(14) {
        0 => Expr::Eq(two),
        1 => Expr::Ne(two),
        2 => Expr::Lt(two),
        3 => Expr::Le(two),
        4 => Expr::Gt(two),
        5 => Expr::Ge(two),
        6 => Expr::IsNull(a),
        7 => Expr::IsIn(a, (0..r.below(4)).map(|_| literal(r)).collect()),
        8 => Expr::StartsWith(a, r.pick(&["", "a", "é", "/data"]).into()),
        9 => Expr::Contains(a, literal(r)),
        10 => Expr::Not(Box::new(condition(r, s, depth))),
        11 | 12 => Expr::And(vec![condition(r, s, depth), condition(r, s, depth)]),
        _ => Expr::Or(vec![condition(r, s, depth), condition(r, s, depth)]),
    }
}
/// A step of the wanted kind that is valid after `plan`, if one is found.
fn step(r: &mut Random, plan: &mut Plan, s: &[String], kind: usize) -> bool {
    let name = |r: &mut Random| r.pick(&["p", "q", "extra.x", "id", "size"]).to_string();
    // Whether the plan stays valid with this step; `keep` leaves it in place.
    let mut valid = |step: Step, keep: bool| {
        plan.steps.push(step);
        let ok = plan.verify().is_ok();
        if !(ok && keep) {
            plan.steps.pop();
        }
        ok
    };
    for _ in 0..40 {
        let step = match kind {
            0..3 => Step::Filter(condition(r, s, 3)),
            3..6 => Step::WithColumns(Named(vec![(name(r), expression(r, s, 3))])),
            6 => {
                let mut columns: Vec<(String, Expr)> = Vec::new();
                for _ in 0..1 + r.below(5) {
                    let e = expression(r, s, 2);
                    let name = match &e {
                        Expr::Col(c) if !r.one_in(3) => c.clone(),
                        _ => name(r),
                    };
                    let mut more = columns.clone();
                    more.push((name.clone(), e));
                    if columns.iter().all(|c| c.0 != name)
                        && valid(Step::Select(Named(more.clone())), false)
                    {
                        columns = more;
                    }
                }
                if columns.is_empty() {
                    continue;
                }
                Step::Select(Named(columns))
            }
            7..9 => match column(r, s) {
                Expr::Col(c) => Step::Explode(c),
                _ => unreachable!(),
            },
            9 => Step::Unique,
            _ => {
                // Add keys and aggregations one at a time, keeping the valid ones.
                let mut g = GroupBy {
                    keys: Named(vec![]),
                    agg: Named(vec![("n".into(), Agg::Count)]),
                };
                for n in ["p", "extra.x", "q", "size", "id"] {
                    let mut more = g.clone();
                    let e = expression(r, s, 2);
                    if n == "p" || n == "extra.x" {
                        if r.one_in(3) {
                            continue;
                        }
                        more.keys.0.push((n.into(), e));
                    } else {
                        more.agg.0.push((
                            n.into(),
                            match r.below(4) {
                                0 => Agg::CountDistinct(e),
                                1 => Agg::Sum(e),
                                2 => Agg::Min(e),
                                _ => Agg::Max(e),
                            },
                        ));
                    }
                    if valid(Step::GroupBy(more.clone()), false) {
                        g = more;
                    }
                }
                Step::GroupBy(g)
            }
        };
        if valid(step, true) {
            return true;
        }
    }
    false
}

fn open(paths: &[std::path::PathBuf]) -> Session {
    let list: Vec<_> = paths
        .iter()
        .map(|p| p.as_path())
        .zip(["private", "global"])
        .collect();
    Session::open(&list, Duration::from_secs(5)).unwrap()
}

#[test]
fn random_chains_agree_after_every_step() {
    let mut r = Random(20_261_231);
    let (mut chains, mut steps, mut filled, mut aggregated_twice) = (0, 0, 0, 0);
    let mut kinds = std::collections::BTreeMap::new();
    let rounds = std::env::var("DSF_RANDOM_ROUNDS").map_or(12, |x| x.parse().unwrap());
    for round in 0..rounds {
        let dir = tempfile::tempdir().unwrap();
        let paths = registries(&mut r, dir.path());
        let session = open(if round % 3 == 0 { &paths[..1] } else { &paths });
        for _ in 0..100 {
            let source = r.pick(&[Source::Datasets, Source::Files]);
            let mut plan = Plan {
                source,
                scope: Scope::All,
                steps: vec![Step::Check],
            };
            for _ in 0..1 + r.below(9) {
                let visible: Vec<_> = super::compile::compile(&plan)
                    .unwrap()
                    .columns()
                    .into_iter()
                    .map(|c| c.0)
                    .collect();
                let kind = r.below(12);
                if step(&mut r, &mut plan, &visible, kind) {
                    steps += 1;
                    *kinds.entry(plan.steps.last().unwrap().name()).or_insert(0) += 1;
                }
                plan.steps.push(Step::Check);
            }
            match session.collect(&plan) {
                Ok(t) => filled += usize::from(!t.rows.is_empty()),
                Err(e) => panic!("{e}\n{}", plan.describe().join("\n")),
            }
            let groups = plan.steps.iter().filter(|s| matches!(s, Step::GroupBy(_)));
            aggregated_twice += usize::from(groups.count() > 1);
            chains += 1;
        }
    }
    println!(
        "{chains} chains, {steps} steps, {filled} with rows, {aggregated_twice} aggregated repeatedly, {kinds:?}"
    );
    assert!(filled * 3 > chains && aggregated_twice * 10 > chains);
}

#[test]
fn check_reports_broken_sql() {
    let mut r = Random(7);
    let dir = tempfile::tempdir().unwrap();
    let paths = registries(&mut r, dir.path());
    let session = open(&paths);
    let plan: Plan = serde_json::from_value(json!({"source":"datasets","steps":[
        {"select":{"registry":{"col":"registry"}}}, "check", "unique", "check"
    ]}))
    .unwrap();
    assert_eq!(session.collect(&plan).unwrap().rows.len(), 2);
    let broken = session
        .run(&plan, &|sql| sql.replace("SELECT DISTINCT", "SELECT"))
        .unwrap_err();
    assert!(matches!(broken, DsfError::CheckFailed { .. }));
    let text = broken.to_string();
    for wanted in [
        "check at step 4",
        "Only in SQL:\n  [\"global\"] ×",
        "SELECT",
    ] {
        assert!(text.contains(wanted), "{text}");
    }
}
