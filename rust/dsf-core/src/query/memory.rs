//! The same operators without SQL, used by `check` to test the compiler.
//!
//! Source tables are read whole with plain selects; every join, condition and
//! aggregation happens here. Only `time::range` and `time::seconds` are shared
//! with the SQL side.
use super::{
    Agg, Class, Expr, GroupBy, Literal, Named, Source, Step, Table, Value, canonical, invalid,
    parse_path, resolve, source_columns, time,
};
use crate::backend::BackendResult as Result;
use rusqlite::{Connection, types::ValueRef};
use serde_json::Value as Json;
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::Arc,
};

impl Value {
    pub(super) fn class(&self) -> Option<Class> {
        Some(match self {
            Self::Null => return None,
            Self::Bool(_) => Class::Bool,
            Self::Int(_) | Self::Float(_) => Class::Number,
            Self::Text(_) => Class::Text,
            Self::Json(v) if v.is_array() => Class::Array,
            Self::Json(_) => Class::Object,
        })
    }
    fn from_json(v: &Json) -> Self {
        match v {
            Json::Null => Self::Null,
            Json::Bool(x) => Self::Bool(*x),
            Json::Number(x) => x
                .as_i64()
                .map(Self::Int)
                .or_else(|| x.as_f64().map(Self::Float))
                .unwrap_or(Self::Null),
            Json::String(x) => Self::Text(x.as_str().into()),
            v => Self::Json(Arc::new(v.clone())),
        }
    }
    fn text(x: impl Into<Arc<str>>) -> Self {
        Self::Text(x.into())
    }
    fn truth(&self) -> Option<bool> {
        match self {
            Self::Bool(x) => Some(*x),
            _ => None,
        }
    }
    /// Order within one class; `None` across classes.
    pub(super) fn compare(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Bool(a), Self::Bool(b)) => Some(a.cmp(b)),
            (Self::Int(a), Self::Int(b)) => Some(a.cmp(b)),
            (Self::Float(a), Self::Float(b)) => a.partial_cmp(b),
            (Self::Int(a), Self::Float(b)) => int_float(*a, *b),
            (Self::Float(a), Self::Int(b)) => int_float(*b, *a).map(Ordering::reverse),
            (Self::Text(a), Self::Text(b)) => Some(a.cmp(b)),
            (Self::Json(a), Self::Json(b)) if a.is_array() == b.is_array() => {
                Some(a.to_string().cmp(&b.to_string()))
            }
            _ => None,
        }
    }
    fn key(&self) -> Key {
        match self {
            Self::Null => Key::Null,
            Self::Bool(x) => Key::Bool(*x),
            Self::Int(x) => Key::Int(*x),
            // Equal numbers group together whether written 1 or 1.0.
            Self::Float(x) if x.fract() == 0.0 && x.abs() < 9.2e18 => Key::Int(*x as i64),
            Self::Float(x) => Key::Float(x.to_bits()),
            Self::Text(x) => Key::Text(x.clone()),
            Self::Json(x) => Key::Json(x.to_string()),
        }
    }
}
/// Exact, also where an integer has no equal floating point number.
fn int_float(a: i64, b: f64) -> Option<Ordering> {
    if b.is_nan() {
        return None;
    }
    if b >= 9_223_372_036_854_775_808.0 {
        return Some(Ordering::Less);
    }
    if b < -9_223_372_036_854_775_808.0 {
        return Some(Ordering::Greater);
    }
    Some(
        a.cmp(&(b.trunc() as i64))
            .then(0.0f64.partial_cmp(&b.fract())?),
    )
}
#[derive(PartialEq, Eq, Hash)]
enum Key {
    Null,
    Bool(bool),
    Int(i64),
    Float(u64),
    Text(Arc<str>),
    Json(String),
}
impl From<&Literal> for Value {
    fn from(v: &Literal) -> Self {
        match v {
            Literal::Bool(x) => Self::Bool(*x),
            Literal::Int(x) => Self::Int(*x),
            Literal::Float(x) => Self::Float(*x),
            Literal::Text(x) => Self::text(x.as_str()),
        }
    }
}

pub(super) fn cell(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(x) => Value::Int(x),
        ValueRef::Real(x) => Value::Float(x),
        ValueRef::Text(x) => Value::text(String::from_utf8_lossy(x)),
        ValueRef::Blob(x) => Value::text(blake3::Hash::from_slice(x).map_or_else(
            |_| String::from_utf8_lossy(x).into_owned(),
            |h| h.to_hex().to_string(),
        )),
    }
}
fn object(v: ValueRef<'_>) -> Result<Value> {
    Ok(match v {
        ValueRef::Text(x) => Value::Json(Arc::new(serde_json::from_slice(x)?)),
        _ => Value::Null,
    })
}

/// Read a whole source table from every registry.
pub(super) fn load(
    c: &Connection,
    source: Source,
    databases: &super::compile::Databases,
) -> Result<Table> {
    let columns = source_columns(source).into_iter().map(|c| c.0).collect();
    let mut table = Table {
        columns,
        rows: vec![],
    };
    let mut taken = HashSet::new();
    for (db, label) in databases {
        let mut datasets = Vec::new();
        let mut stmt = c.prepare(&format!(
            "SELECT id,name,tag,owner,path,description_path,script_path,script_commit,hash,
             file_count,total_bytes,created_at,updated_at,last_verified_at,last_verify_status,
             extra_json FROM {db}.datasets"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let mut out = Vec::with_capacity(17);
            for i in 0..14 {
                out.push(cell(r.get_ref(i)?));
            }
            out.push(match cell(r.get_ref(14)?) {
                Value::Null => Value::text("unverified"),
                v => v,
            });
            out.push(Value::text(*label));
            out.push(object(r.get_ref(15)?)?);
            let Value::Text(id) = &out[0] else { continue };
            if taken.insert(id.clone()) {
                datasets.push(out);
            }
        }
        if source == Source::Datasets {
            table.rows.append(&mut datasets);
            continue;
        }
        let index: HashMap<Arc<str>, usize> = datasets
            .iter()
            .enumerate()
            .filter_map(|(i, row)| match &row[0] {
                Value::Text(id) => Some((id.clone(), i)),
                _ => None,
            })
            .collect();
        let mut stmt = c.prepare(&format!(
            "SELECT dataset_id,rel_path,entry_type,link_dir,size,mtime_ns,content_hash,sha256,
             digest_origin,digest_source,extra_json FROM {db}.files"
        ))?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let kind: i64 = r.get(2)?;
            if kind == 1 || r.get::<_, i64>(3)? != 0 {
                continue;
            }
            let Some(&i) = index.get(r.get::<_, String>(0)?.as_str()) else {
                continue;
            };
            let dataset = &datasets[i];
            let rel =
                String::from_utf8_lossy(r.get_ref(1)?.as_bytes().unwrap_or_default()).into_owned();
            let path = match &dataset[4] {
                Value::Text(root) if rel.is_empty() || rel == "." => Value::Text(root.clone()),
                Value::Text(root) => Value::text(format!("{}/{rel}", root.trim_end_matches('/'))),
                _ => Value::Null,
            };
            let mut out = vec![
                Value::text(rel),
                path,
                Value::text(if kind == 0 { "file" } else { "symlink" }),
                cell(r.get_ref(4)?),
                Value::Int(r.get::<_, i64>(5)?.div_euclid(1_000_000_000)),
            ];
            for i in 6..10 {
                out.push(cell(r.get_ref(i)?));
            }
            out.push(object(r.get_ref(10)?)?);
            out.extend_from_slice(dataset);
            table.rows.push(out);
        }
    }
    Ok(table)
}

impl Table {
    fn find(&self, path: &str) -> Result<(usize, Vec<String>)> {
        resolve(
            path,
            |name| self.columns.iter().position(|c| c == name),
            || self.columns.join(", "),
        )
    }
    pub(super) fn step(&mut self, step: &Step) -> Result<()> {
        match step {
            Step::Check => {}
            Step::Filter(e) => {
                let mut keep = Vec::with_capacity(self.rows.len());
                for row in &self.rows {
                    keep.push(self.eval(e, row)?.truth() == Some(true));
                }
                let mut keep = keep.into_iter();
                self.rows.retain(|_| keep.next().unwrap());
            }
            Step::WithColumns(x) => {
                let new = self.compute(x)?;
                let mut places = Vec::new();
                for (name, _) in &x.0 {
                    let i = self.columns.iter().position(|c| c == name);
                    places.push(i.unwrap_or_else(|| {
                        self.columns.push(name.clone());
                        self.columns.len() - 1
                    }));
                }
                for (row, new) in self.rows.iter_mut().zip(new) {
                    row.resize(self.columns.len(), Value::Null);
                    for (&i, v) in places.iter().zip(new) {
                        row[i] = v;
                    }
                }
            }
            Step::Select(x) => {
                self.rows = self.compute(x)?;
                self.columns = x.0.iter().map(|x| x.0.clone()).collect();
            }
            Step::Explode(path) => {
                let name = canonical(&parse_path(path)?);
                let e = Expr::Col(path.clone());
                let old = self.columns.iter().position(|c| *c == name);
                let mut rows = Vec::new();
                for row in &self.rows {
                    let v = self.eval(&e, row)?;
                    let values = match &v {
                        Value::Json(a) if a.is_array() => {
                            let a = a.as_array().unwrap();
                            if a.is_empty() {
                                vec![Value::Null]
                            } else {
                                a.iter().map(Value::from_json).collect()
                            }
                        }
                        _ => vec![v],
                    };
                    for v in values {
                        let mut row = row.clone();
                        match old {
                            Some(i) => row[i] = v,
                            None => row.push(v),
                        }
                        rows.push(row);
                    }
                }
                if old.is_none() {
                    self.columns.push(name);
                }
                self.rows = rows;
            }
            Step::Unique => {
                let mut seen = HashSet::new();
                self.rows
                    .retain(|row| seen.insert(row.iter().map(Value::key).collect::<Vec<_>>()));
            }
            Step::GroupBy(g) => self.group(g)?,
        }
        Ok(())
    }
    fn compute(&self, x: &Named<Expr>) -> Result<Vec<Vec<Value>>> {
        self.rows
            .iter()
            .map(|row| x.0.iter().map(|(_, e)| self.eval(e, row)).collect())
            .collect()
    }
    fn group(&mut self, g: &GroupBy) -> Result<()> {
        let mut index = HashMap::new();
        let mut groups: Vec<(Vec<Value>, Vec<usize>)> = Vec::new();
        if g.keys.0.is_empty() {
            groups.push((vec![], (0..self.rows.len()).collect()));
        } else {
            for (i, keys) in self.compute(&g.keys)?.into_iter().enumerate() {
                let key: Vec<_> = keys.iter().map(Value::key).collect();
                let at = *index.entry(key).or_insert_with(|| {
                    groups.push((keys, vec![]));
                    groups.len() - 1
                });
                groups[at].1.push(i);
            }
        }
        let mut rows = Vec::new();
        for (mut out, members) in groups {
            for (_, a) in &g.agg.0 {
                let values = match a.input() {
                    None => vec![],
                    Some(e) => members
                        .iter()
                        .map(|&i| self.eval(e, &self.rows[i]))
                        .collect::<Result<_>>()?,
                };
                out.push(match a {
                    Agg::Count => Value::Int(members.len() as i64),
                    Agg::CountDistinct(_) => {
                        let mut keys: HashSet<_> = values.iter().map(Value::key).collect();
                        keys.remove(&Key::Null);
                        Value::Int(keys.len() as i64)
                    }
                    Agg::Sum(_) => sum(&values)?,
                    Agg::Min(_) => extreme(values, Ordering::Less),
                    Agg::Max(_) => extreme(values, Ordering::Greater),
                });
            }
            rows.push(out);
        }
        self.columns = g
            .keys
            .0
            .iter()
            .map(|x| x.0.clone())
            .chain(g.agg.0.iter().map(|x| x.0.clone()))
            .collect();
        self.rows = rows;
        Ok(())
    }
    fn eval(&self, e: &Expr, row: &[Value]) -> Result<Value> {
        let boolean = |x: Option<bool>| Ok(x.map_or(Value::Null, Value::Bool));
        let order = |x: &(Expr, Expr), test: fn(Ordering) -> bool| {
            let (a, b) = (self.eval(&x.0, row)?, self.eval(&x.1, row)?);
            boolean(match (a.class(), b.class()) {
                (Some(Class::Number), Some(Class::Number))
                | (Some(Class::Text), Some(Class::Text)) => a.compare(&b).map(test),
                _ => None,
            })
        };
        let equal = |x: &(Expr, Expr)| -> Result<Option<bool>> {
            let (a, b) = (self.eval(&x.0, row)?, self.eval(&x.1, row)?);
            Ok((a != Value::Null && b != Value::Null)
                .then(|| a.compare(&b) == Some(Ordering::Equal)))
        };
        let time = |e: &Expr| -> Result<Option<i64>> {
            Ok(match self.eval(e, row)? {
                Value::Int(x) => Some(x),
                Value::Float(x) => Some(x.floor() as i64),
                Value::Text(x) => time::seconds(&x),
                _ => None,
            })
        };
        match e {
            Expr::Col(path) => {
                let (i, keys) = self.find(path)?;
                if keys.is_empty() {
                    return Ok(row[i].clone());
                }
                let Value::Json(v) = &row[i] else {
                    return Ok(Value::Null);
                };
                let found = keys
                    .iter()
                    .try_fold(&**v, |v, k| v.as_object().and_then(|o| o.get(k)));
                Ok(found.map_or(Value::Null, Value::from_json))
            }
            Expr::Lit(v) => Ok(v.into()),
            Expr::Eq(x) => boolean(equal(x)?),
            Expr::Ne(x) => boolean(equal(x)?.map(|x| !x)),
            Expr::Lt(x) => order(x, Ordering::is_lt),
            Expr::Le(x) => order(x, Ordering::is_le),
            Expr::Gt(x) => order(x, Ordering::is_gt),
            Expr::Ge(x) => order(x, Ordering::is_ge),
            Expr::And(xs) | Expr::Or(xs) => {
                // One decisive operand settles the result even next to missing ones.
                let decisive = matches!(e, Expr::Or(_));
                let mut out = Some(!decisive);
                for x in xs {
                    match self.eval(x, row)?.truth() {
                        Some(v) if v == decisive => return boolean(Some(decisive)),
                        Some(_) => {}
                        None => out = None,
                    }
                }
                boolean(out)
            }
            Expr::Not(x) => boolean(self.eval(x, row)?.truth().map(|x| !x)),
            Expr::IsNull(x) => boolean(Some(self.eval(x, row)? == Value::Null)),
            Expr::IsIn(x, values) => {
                let x = self.eval(x, row)?;
                boolean((x != Value::Null).then(|| {
                    values
                        .iter()
                        .any(|v| x.compare(&v.into()) == Some(Ordering::Equal))
                }))
            }
            Expr::StartsWith(x, prefix) => boolean(match self.eval(x, row)? {
                Value::Null => None,
                Value::Text(x) => Some(x.starts_with(prefix.as_str())),
                _ => Some(false),
            }),
            Expr::Contains(x, v) => boolean(match self.eval(x, row)? {
                Value::Null => None,
                Value::Json(a) => Some(a.as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| Value::from_json(x).compare(&v.into()) == Some(Ordering::Equal))
                })),
                _ => Some(false),
            }),
            Expr::ToTimestamp(x) => Ok(time(x)?.map_or(Value::Null, Value::Int)),
            Expr::DateTrunc(unit, x) => Ok(time(x)?
                .and_then(|t| time::trunc(t, *unit))
                .map_or(Value::Null, Value::text)),
            Expr::DateRange(a, b, unit) => {
                let (Some(a), b) = (time(a)?, time(b)?) else {
                    return Ok(Value::Null);
                };
                match time::range(a, b, *unit) {
                    Ok(x) => Ok(x.map_or(Value::Null, |x| Value::Json(Arc::new(x.into())))),
                    Err(e) => invalid(e),
                }
            }
        }
    }
}
fn sum(values: &[Value]) -> Result<Value> {
    let (mut ints, mut floats, mut real, mut any) = (0i128, 0f64, false, false);
    for v in values {
        match v {
            Value::Int(x) => ints += i128::from(*x),
            Value::Bool(x) => ints += i128::from(*x),
            Value::Float(x) => {
                floats += x;
                real = true;
            }
            _ => continue,
        }
        any = true;
    }
    if !any {
        Ok(Value::Null)
    } else if real {
        Ok(Value::Float(ints as f64 + floats))
    } else {
        i64::try_from(ints)
            .map(Value::Int)
            .or_else(|_| invalid("integer overflow in sum"))
    }
}
/// Numbers sort before text; other classes do not take part.
fn extreme(values: Vec<Value>, wanted: Ordering) -> Value {
    let rank = |v: &Value| matches!(v, Value::Text(_));
    values
        .into_iter()
        .filter(|v| matches!(v.class(), Some(Class::Number | Class::Text)))
        .reduce(|a, b| {
            let order = b.compare(&a).unwrap_or_else(|| rank(&b).cmp(&rank(&a)));
            if order == wanted { b } else { a }
        })
        .unwrap_or(Value::Null)
}
