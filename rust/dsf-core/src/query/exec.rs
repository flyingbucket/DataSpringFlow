//! Run compiled queries on a read-only snapshot of one or two registries.
use super::{
    Class, Plan, Source, Step, Table, Unit, Value,
    compile::{Compiler, compile},
    memory, time,
};
use crate::{DsfError, backend::BackendResult as Result};
use rusqlite::{
    Connection, OpenFlags,
    functions::{Context, FunctionFlags},
    params_from_iter,
    types::{Value as Param, ValueRef},
};
use std::{
    cmp::Ordering,
    collections::HashMap,
    path::Path,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// Both registries attached read-only to an empty in-memory database, inside one
/// read transaction. The service's own connections are not involved.
pub(crate) struct Session {
    c: Connection,
    databases: Vec<(&'static str, &'static str)>,
}

fn uri(path: &Path) -> Result<String> {
    let path = std::path::absolute(path)?;
    let Some(text) = path.to_str() else {
        return super::invalid(format!("Non-UTF-8 registry path: {path:?}"));
    };
    let text = text
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    Ok(format!("file:{text}?mode=ro"))
}
fn timestamp(v: ValueRef<'_>) -> Option<i64> {
    match v {
        ValueRef::Integer(x) => Some(x),
        ValueRef::Real(x) => Some(x.floor() as i64),
        ValueRef::Text(x) => std::str::from_utf8(x).ok().and_then(time::seconds),
        _ => None,
    }
}
fn date_range(c: &Context<'_>) -> rusqlite::Result<Option<String>> {
    let unit = match c.get_raw(2).as_str().unwrap_or_default() {
        "year" => Unit::Year,
        "month" => Unit::Month,
        _ => Unit::Day,
    };
    let Some(start) = c.get::<Option<i64>>(0)? else {
        return Ok(None);
    };
    time::range(start, c.get(1)?, unit)
        .map(|x| x.map(|x| serde_json::Value::from(x).to_string()))
        .map_err(|e| rusqlite::Error::UserFunctionError(e.into()))
}

impl Session {
    /// `registries` are database files with their labels, in order of precedence.
    pub(crate) fn open(registries: &[(&Path, &'static str)], timeout: Duration) -> Result<Self> {
        let c = Connection::open_in_memory_with_flags(
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_URI
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        c.busy_timeout(timeout)?;
        let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
        c.create_scalar_function("dsf_timestamp", 1, flags, |c| Ok(timestamp(c.get_raw(0))))?;
        c.create_scalar_function("dsf_date_range", 3, flags, date_range)?;
        let mut databases = Vec::new();
        for ((path, label), name) in registries.iter().zip(["r0", "r1"]) {
            c.execute(&format!("ATTACH ?1 AS {name}"), [uri(path)?])?;
            databases.push((name, *label));
        }
        c.execute_batch("BEGIN")?;
        for (name, _) in &databases {
            // The first read fixes this database's snapshot.
            c.query_row(
                &format!("SELECT count(*) FROM {name}.sqlite_schema"),
                [],
                |_| Ok(()),
            )?;
        }
        Ok(Self { c, databases })
    }
    pub(super) fn databases(&self) -> &[(&'static str, &'static str)] {
        &self.databases
    }
    pub(super) fn connection(&self) -> &Connection {
        &self.c
    }

    /// Registrations made before file records existed have nothing to query.
    pub(super) fn warn_without_files(&self) -> Result<()> {
        for (name, label) in &self.databases {
            let n: i64 = self.c.query_row(
                &format!("SELECT count(*) FROM {name}.datasets WHERE merkle_version=1"),
                [],
                |r| r.get(0),
            )?;
            if n != 0 {
                log::warn!(
                    "{n} {label} dataset(s) have no file records and are missing from this query. Run dsf update on them"
                );
            }
        }
        Ok(())
    }

    pub(crate) fn collect(&self, plan: &Plan) -> Result<Table> {
        self.run(plan, &|sql| sql)
    }
    /// `edit` changes the SQL before it runs, so tests can break it on purpose.
    pub(super) fn run(&self, plan: &Plan, edit: &dyn Fn(String) -> String) -> Result<Table> {
        // Report every mistake in the plan before reading anything.
        let mut compiled = compile(plan)?;
        if plan.source == Source::Files {
            self.warn_without_files()?;
        }
        let mut memory: Option<Table> = None;
        let mut done = 0;
        for (i, _) in plan
            .steps
            .iter()
            .enumerate()
            .filter(|(_, s)| **s == Step::Check)
        {
            let table = match &mut memory {
                Some(t) => t,
                None => memory.insert(memory::load(&self.c, plan.source, &self.databases)?),
            };
            for step in &plan.steps[done..i] {
                table.step(step)?;
            }
            done = i;
            let mut prefix = compile(&Plan {
                steps: plan.steps[..i].to_vec(),
                ..plan.clone()
            })?;
            let sql = edit(prefix.select(&self.databases));
            let found = self.query(&sql, &prefix)?;
            if let Some(difference) = difference(&found, table) {
                return Err(DsfError::CheckFailed {
                    message: format!(
                        "check at step {}: {difference}\nSQL:\n{sql}\nparameters: {:?}",
                        i + 1,
                        prefix.params()
                    ),
                });
            }
        }
        let sql = edit(compiled.select(&self.databases));
        self.query(&sql, &compiled)
    }

    /// The first `keep` rows of a query and how many rows it has in all, for a
    /// reader that shows the beginning of a result. The query is stopped once it
    /// has run for `limit`. `check` steps are not run.
    pub(crate) fn collect_first(
        &self,
        plan: &Plan,
        keep: usize,
        limit: Duration,
    ) -> Result<(Table, usize)> {
        let mut compiled = compile(plan)?;
        if plan.source == Source::Files {
            self.warn_without_files()?;
        }
        let sql = compiled.select(&self.databases);
        let started = Instant::now();
        // Between rows the loop below looks at the clock itself. A single step
        // can take long too, for example one aggregation over every file, so a
        // second thread interrupts the statement when the time is up.
        let interrupt = self.c.get_interrupt_handle();
        let (finished, waiting) = mpsc::channel::<()>();
        let watchdog = std::thread::spawn(move || {
            if waiting.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
                interrupt.interrupt();
            }
        });
        let found = self.rows(&sql, &compiled, keep, Some(started + limit));
        drop(finished);
        let _ = watchdog.join();
        found.map_err(|e| {
            if started.elapsed() >= limit {
                DsfError::QueryStopped {
                    seconds: limit.as_secs(),
                }
            } else {
                e
            }
        })
    }
    fn query(&self, sql: &str, compiled: &Compiler) -> Result<Table> {
        self.rows(sql, compiled, usize::MAX, None)
            .map(|found| found.0)
    }
    /// At most `keep` rows, and the number of rows the statement returned.
    fn rows(
        &self,
        sql: &str,
        compiled: &Compiler,
        keep: usize,
        deadline: Option<Instant>,
    ) -> Result<(Table, usize)> {
        let columns = compiled.columns();
        let mut stmt = self.c.prepare(sql)?;
        let mut rows = stmt.query(params_from_iter::<&[Param]>(compiled.params()))?;
        let mut out = Vec::new();
        let mut total = 0;
        while let Some(r) = rows.next()? {
            total += 1;
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Err(DsfError::InvalidInput("time limit reached".into()));
            }
            // Rows past the kept ones are counted, not built.
            if out.len() == keep {
                continue;
            }
            let mut row = Vec::with_capacity(columns.len());
            let mut i = 0;
            for (_, class) in &columns {
                let v = r.get_ref(i)?;
                i += 1;
                let class = match class {
                    Some(c) => Some(*c),
                    None => {
                        i += 1;
                        r.get_ref(i - 1)?
                            .as_str_or_null()
                            .ok()
                            .flatten()
                            .and_then(Class::from_tag)
                    }
                };
                row.push(match (memory::cell(v), class) {
                    (Value::Null, _) => Value::Null,
                    (Value::Int(x), Some(Class::Bool)) => Value::Bool(x != 0),
                    (Value::Text(x), Some(Class::Array | Class::Object)) => {
                        Value::Json(Arc::new(serde_json::from_str(&x)?))
                    }
                    (v, _) => v,
                });
            }
            out.push(row);
        }
        Ok((
            Table {
                columns: columns.into_iter().map(|c| c.0).collect(),
                rows: out,
            },
            total,
        ))
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Float(_), Value::Float(_) | Value::Int(_)) | (Value::Int(_), Value::Float(_)) => {
            let f = |v: &Value| match v {
                Value::Int(x) => *x as f64,
                Value::Float(x) => *x,
                _ => f64::NAN,
            };
            let (a, b) = (f(a), f(b));
            a == b || (a - b).abs() <= 1e-9 * a.abs().max(b.abs())
        }
        _ => a.compare(b) == Some(Ordering::Equal),
    }
}
/// Compare two tables as multisets of rows.
fn difference(sql: &Table, memory: &Table) -> Option<String> {
    if sql.columns != memory.columns {
        return Some(format!(
            "columns differ. SQL: {:?}; memory: {:?}",
            sql.columns, memory.columns
        ));
    }
    let rank = |v: &Value| match v {
        Value::Null => 0,
        Value::Bool(_) => 1,
        Value::Int(_) | Value::Float(_) => 2,
        Value::Text(_) => 3,
        Value::Json(v) if v.is_array() => 4,
        Value::Json(_) => 5,
    };
    // Columns holding inexact numbers decide last, so that a rounding difference
    // cannot change the order of otherwise different rows.
    let inexact: Vec<bool> = (0..sql.columns.len())
        .map(|i| {
            let mut rows = sql.rows.iter().chain(&memory.rows);
            rows.any(|r| matches!(r[i], Value::Float(_)))
        })
        .collect();
    let order = |a: &&Vec<Value>, b: &&Vec<Value>| {
        let by = |wanted: bool| {
            (0..inexact.len())
                .filter(|&i| inexact[i] == wanted)
                .map(|i| {
                    let (a, b) = (&a[i], &b[i]);
                    rank(a)
                        .cmp(&rank(b))
                        .then_with(|| a.compare(b).unwrap_or(Ordering::Equal))
                })
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal)
        };
        by(false).then_with(|| by(true))
    };
    let mut left: Vec<_> = sql.rows.iter().collect();
    let mut right: Vec<_> = memory.rows.iter().collect();
    left.sort_by(order);
    right.sort_by(order);
    let equal = |a: &[Value], b: &[Value]| a.iter().zip(b).all(|(a, b)| same(a, b));
    if left.len() == right.len() && left.iter().zip(&right).all(|(a, b)| equal(a, b)) {
        return None;
    }
    let text = |row: &[Value]| serde_json::to_string(row).unwrap_or_else(|_| format!("{row:?}"));
    let mut counts: HashMap<String, i64> = HashMap::new();
    for row in &left {
        *counts.entry(text(row)).or_default() += 1;
    }
    for row in &right {
        *counts.entry(text(row)).or_default() -= 1;
    }
    let sample = |positive: bool| {
        let mut rows: Vec<_> = counts
            .iter()
            .filter(|(_, n)| if positive { **n > 0 } else { **n < 0 })
            .map(|(row, n)| format!("  {row} ×{}", n.abs()))
            .collect();
        rows.sort();
        rows.truncate(5);
        rows.join("\n")
    };
    Some(format!(
        "SQL returned {} rows, the in-memory evaluation {}.\nColumns: {:?}\nOnly in SQL:\n{}\nOnly in memory:\n{}",
        left.len(),
        right.len(),
        sql.columns,
        sample(true),
        sample(false)
    ))
}
