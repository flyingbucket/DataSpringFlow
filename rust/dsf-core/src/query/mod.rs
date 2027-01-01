//! Lazy queries over registered metadata.
//!
//! A [`Plan`] is plain data: a source and a chain of steps. Each step takes one
//! table and yields one table, so steps combine in any order. `compile` turns the
//! whole chain into a single SQL statement; `memory` evaluates the same chain
//! without SQL and only serves the `check` step.

mod compile;
mod exec;
mod memory;
mod panel;
#[cfg(test)]
mod random;
mod text;
mod time;

pub(crate) use exec::Session;
pub use panel::{FilePage, FileRecord};
pub use text::{TextError, parse as parse_text};

use crate::{DsfError, backend::BackendResult as Result, view::Scope};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::{Error as _, MapAccess, Visitor},
    ser::SerializeMap,
};
use std::fmt;

const MAX_STEPS: usize = 64;
const MAX_NODES: usize = 500;
const MAX_DEPTH: usize = 24;

fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(DsfError::InvalidInput(message.into()))
}

/// A constant. Dates are Unix seconds by the time they reach a plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Literal {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}
impl<'de> Deserialize<'de> for Literal {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = Literal;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a string, boolean, 64-bit integer or finite number")
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Literal, E> {
                Ok(Literal::Bool(v))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Literal, E> {
                Ok(Literal::Int(v))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Literal, E> {
                i64::try_from(v)
                    .map(Literal::Int)
                    .map_err(|_| E::custom("integer does not fit in 64 bits"))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Literal, E> {
                if v.is_finite() {
                    Ok(Literal::Float(v))
                } else {
                    Err(E::custom("number must be finite"))
                }
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Literal, E> {
                Ok(Literal::Text(v.into()))
            }
        }
        d.deserialize_any(V)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unit {
    Year,
    Month,
    Day,
}
impl Unit {
    fn name(self) -> &'static str {
        match self {
            Self::Year => "year",
            Self::Month => "month",
            Self::Day => "day",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Expr {
    Col(String),
    Lit(Literal),
    Eq(Box<(Expr, Expr)>),
    Ne(Box<(Expr, Expr)>),
    Lt(Box<(Expr, Expr)>),
    Le(Box<(Expr, Expr)>),
    Gt(Box<(Expr, Expr)>),
    Ge(Box<(Expr, Expr)>),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    IsNull(Box<Expr>),
    IsIn(Box<Expr>, Vec<Literal>),
    StartsWith(Box<Expr>, String),
    Contains(Box<Expr>, Literal),
    ToTimestamp(Box<Expr>),
    DateTrunc(Unit, Box<Expr>),
    DateRange(Box<Expr>, Box<Expr>, Unit),
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Agg {
    Count,
    CountDistinct(Expr),
    Sum(Expr),
    Min(Expr),
    Max(Expr),
}

/// Name → value pairs that keep their order in JSON and YAML.
#[derive(Debug, Clone, PartialEq)]
pub struct Named<T>(pub Vec<(String, T)>);
impl<T: Serialize> Serialize for Named<T> {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            map.serialize_entry(k, v)?;
        }
        map.end()
    }
}
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Named<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct V<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for V<T> {
            type Value = Named<T>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a mapping from column names")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Named<T>, A::Error> {
                let mut out: Vec<(String, T)> = Vec::new();
                while let Some((k, v)) = map.next_entry::<String, T>()? {
                    if out.iter().any(|x| x.0 == k) {
                        return Err(A::Error::custom(format!("duplicate column {k:?}")));
                    }
                    out.push((k, v));
                }
                Ok(Named(out))
            }
        }
        d.deserialize_map(V(std::marker::PhantomData))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupBy {
    #[serde(default = "no_keys")]
    pub keys: Named<Expr>,
    pub agg: Named<Agg>,
}
fn no_keys() -> Named<Expr> {
    Named(vec![])
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Filter(Expr),
    WithColumns(Named<Expr>),
    Select(Named<Expr>),
    Explode(String),
    Unique,
    GroupBy(GroupBy),
    /// Compare SQL with the in-memory evaluation here. Never saved in a view.
    Check,
}
impl Step {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Filter(_) => "filter",
            Self::WithColumns(_) => "with_columns",
            Self::Select(_) => "select",
            Self::Explode(_) => "explode",
            Self::Unique => "unique",
            Self::GroupBy(_) => "group_by",
            Self::Check => "check",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Datasets,
    Files,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub source: Source,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default)]
    pub steps: Vec<Step>,
}

impl Expr {
    fn children(&self) -> Vec<&Expr> {
        match self {
            Self::Col(_) | Self::Lit(_) => vec![],
            Self::Eq(x) | Self::Ne(x) | Self::Lt(x) | Self::Le(x) | Self::Gt(x) | Self::Ge(x) => {
                vec![&x.0, &x.1]
            }
            Self::And(xs) | Self::Or(xs) => xs.iter().collect(),
            Self::Not(x)
            | Self::IsNull(x)
            | Self::IsIn(x, _)
            | Self::StartsWith(x, _)
            | Self::Contains(x, _)
            | Self::ToTimestamp(x)
            | Self::DateTrunc(_, x) => vec![x],
            Self::DateRange(x, y, _) => vec![x, y],
        }
    }
    fn validate(&self) -> Result<()> {
        let mut todo = vec![(self, 1)];
        let mut nodes = 0;
        while let Some((e, depth)) = todo.pop() {
            nodes += 1;
            if nodes > MAX_NODES || depth > MAX_DEPTH {
                return invalid("expression is too large; use is_in or split it into steps");
            }
            match e {
                Self::Col(path) => {
                    parse_path(path)?;
                }
                Self::And(xs) | Self::Or(xs) if xs.is_empty() => {
                    return invalid("and/or need at least one condition");
                }
                Self::Lit(Literal::Float(x)) if !x.is_finite() => {
                    return invalid("number must be finite");
                }
                _ => {}
            }
            todo.extend(e.children().into_iter().map(|c| (c, depth + 1)));
        }
        Ok(())
    }
}
impl Agg {
    fn input(&self) -> Option<&Expr> {
        match self {
            Self::Count => None,
            Self::CountDistinct(x) | Self::Sum(x) | Self::Min(x) | Self::Max(x) => Some(x),
        }
    }
}
impl Plan {
    /// Check names, sizes and shapes. Column references are resolved by `compile`.
    fn validate(&self) -> Result<()> {
        if self.steps.iter().filter(|s| **s != Step::Check).count() > MAX_STEPS {
            return invalid(format!("a query can have at most {MAX_STEPS} steps"));
        }
        let named = |names: Vec<&String>, exprs: Vec<&Expr>| -> Result<()> {
            for (i, name) in names.iter().enumerate() {
                if canonical(&parse_path(name)?) != **name {
                    return invalid(format!("invalid column name {name:?}"));
                }
                if names[..i].contains(name) {
                    return invalid(format!("duplicate column {name:?}"));
                }
            }
            exprs.into_iter().try_for_each(Expr::validate)
        };
        for (i, step) in self.steps.iter().enumerate() {
            match step {
                Step::Filter(e) => e.validate(),
                Step::WithColumns(x) | Step::Select(x) if x.0.is_empty() => {
                    invalid("expected at least one column")
                }
                Step::WithColumns(x) | Step::Select(x) => named(
                    x.0.iter().map(|x| &x.0).collect(),
                    x.0.iter().map(|x| &x.1).collect(),
                ),
                Step::Explode(x) => parse_path(x).map(|_| ()),
                Step::GroupBy(g) if g.keys.0.is_empty() && g.agg.0.is_empty() => {
                    invalid("expected a key or an aggregation")
                }
                Step::GroupBy(g) => named(
                    g.keys
                        .0
                        .iter()
                        .map(|x| &x.0)
                        .chain(g.agg.0.iter().map(|x| &x.0))
                        .collect(),
                    g.keys
                        .0
                        .iter()
                        .map(|x| &x.1)
                        .chain(g.agg.0.iter().filter_map(|x| x.1.input()))
                        .collect(),
                ),
                Step::Unique | Step::Check => Ok(()),
            }
            .map_err(|e| at_step(i, step, e))?;
        }
        Ok(())
    }
    /// Validate every column reference without reading a registry.
    pub fn verify(&self) -> Result<()> {
        compile::compile(self).map(|_| ())
    }
    /// The plan as saved in a view.
    pub fn without_checks(mut self) -> Self {
        self.steps.retain(|s| *s != Step::Check);
        self
    }
    /// The first grouping, which defines the levels shown for a view.
    pub fn grouping(&self) -> Option<(usize, &GroupBy)> {
        self.steps.iter().enumerate().find_map(|(i, s)| match s {
            Step::GroupBy(g) => Some((i, g)),
            _ => None,
        })
    }
    pub fn keys(&self) -> Vec<String> {
        self.grouping()
            .map(|(_, g)| g.keys.0.iter().map(|x| x.0.clone()).collect())
            .unwrap_or_default()
    }
    /// One readable line per step.
    pub fn describe(&self) -> Vec<String> {
        self.steps.iter().map(ToString::to_string).collect()
    }
}
fn at_step(i: usize, step: &Step, e: DsfError) -> DsfError {
    match e {
        DsfError::InvalidInput(m) => {
            DsfError::InvalidInput(format!("step {} ({}): {m}", i + 1, step.name()))
        }
        e => e,
    }
}

/// Split `extra."a.b".c` into its segments.
fn parse_path(text: &str) -> Result<Vec<String>> {
    let bad = |why: &str| invalid(format!("invalid column {text:?}: {why}"));
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let part;
        if let Some(t) = rest.strip_prefix('"') {
            let Some(end) = t.find('"') else {
                return bad("missing closing quote");
            };
            part = &t[..end];
            rest = &t[end + 1..];
            if !(rest.is_empty() || rest.starts_with('.')) {
                return bad("expected a dot after the closing quote");
            }
        } else {
            let end = rest.find('.').unwrap_or(rest.len());
            part = &rest[..end];
            rest = &rest[end..];
        }
        if part.is_empty() {
            return bad("empty name");
        }
        // SQLite JSON paths have no way to escape these inside a key.
        if part
            .chars()
            .any(|c| matches!(c, '"' | '\\') || c.is_control())
        {
            return bad("quotes, backslashes and control characters are not supported");
        }
        out.push(part.to_owned());
        match rest.strip_prefix('.') {
            Some(t) => rest = t,
            None => return Ok(out),
        }
    }
}
fn canonical(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| {
            if p.contains('.') {
                format!("\"{p}\"")
            } else {
                p.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(".")
}
/// The longest existing column that starts the path, and the keys below it.
fn resolve(
    path: &str,
    find: impl Fn(&str) -> Option<usize>,
    names: impl Fn() -> String,
) -> Result<(usize, Vec<String>)> {
    let mut parts = parse_path(path)?;
    for n in (1..=parts.len()).rev() {
        if let Some(i) = find(&canonical(&parts[..n])) {
            return Ok((i, parts.split_off(n)));
        }
    }
    invalid(format!("unknown column {path:?}; available: {}", names()))
}

/// Columns of the two sources. In `files`, dataset columns carry a `dataset.` prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Bool,
    Number,
    Text,
    Array,
    Object,
}
const DATASET_COLUMNS: &[(&str, Class)] = &[
    ("id", Class::Text),
    ("name", Class::Text),
    ("tag", Class::Text),
    ("owner", Class::Text),
    ("path", Class::Text),
    ("description_path", Class::Text),
    ("script_path", Class::Text),
    ("script_commit", Class::Text),
    ("hash", Class::Text),
    ("file_count", Class::Number),
    ("total_bytes", Class::Number),
    ("created_at", Class::Number),
    ("updated_at", Class::Number),
    ("last_verified_at", Class::Number),
    ("status", Class::Text),
    ("registry", Class::Text),
    ("extra", Class::Object),
];
const FILE_COLUMNS: &[(&str, Class)] = &[
    ("rel_path", Class::Text),
    ("path", Class::Text),
    ("entry_type", Class::Text),
    ("size", Class::Number),
    ("mtime", Class::Number),
    ("content_hash", Class::Text),
    ("sha256", Class::Text),
    ("digest_origin", Class::Text),
    ("digest_source", Class::Text),
    ("extra", Class::Object),
];
/// The columns a query over `source` starts with, and the kind of value each
/// holds: `text`, `number`, `bool`, `array` or `object`. For a reader that
/// offers them; the compiler uses the same table.
pub fn columns(source: Source) -> Vec<(String, &'static str)> {
    source_columns(source)
        .into_iter()
        .map(|(name, class)| {
            let kind = match class {
                Class::Bool => "bool",
                Class::Number => "number",
                Class::Text => "text",
                Class::Array => "array",
                Class::Object => "object",
            };
            (name, kind)
        })
        .collect()
}
/// The column that reads one key of the extra metadata, given the keys from
/// the top down. `None` when a key cannot be written as a column.
pub fn extra_column(keys: &[String]) -> Option<String> {
    let mut parts = vec!["extra".to_owned()];
    parts.extend(keys.iter().cloned());
    let column = canonical(&parts);
    (parse_path(&column).ok()? == parts).then_some(column)
}
fn source_columns(source: Source) -> Vec<(String, Class)> {
    match source {
        Source::Datasets => DATASET_COLUMNS
            .iter()
            .map(|(n, c)| ((*n).into(), *c))
            .collect(),
        Source::Files => FILE_COLUMNS
            .iter()
            .map(|(n, c)| ((*n).into(), *c))
            .chain(
                DATASET_COLUMNS
                    .iter()
                    .map(|(n, c)| (format!("dataset.{n}"), *c)),
            )
            .collect(),
    }
}

/// One cell of a result.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(std::sync::Arc<str>),
    /// An array or object from the additional metadata, or a date range.
    Json(std::sync::Arc<serde_json::Value>),
}
impl Serialize for Value {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        match self {
            Self::Null => s.serialize_none(),
            Self::Bool(x) => s.serialize_bool(*x),
            Self::Int(x) => s.serialize_i64(*x),
            Self::Float(x) => s.serialize_f64(*x),
            Self::Text(x) => s.serialize_str(x),
            Self::Json(x) => x.serialize(s),
        }
    }
}
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Value>>,
}
/// Serialized as a list of records in column order.
impl Serialize for Table {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        struct Record<'a>(&'a [String], &'a [Value]);
        impl Serialize for Record<'_> {
            fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
                s.collect_map(self.0.iter().zip(self.1))
            }
        }
        s.collect_seq(self.rows.iter().map(|r| Record(&self.columns, r)))
    }
}
impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Null => Ok(()),
            Self::Text(s) => f.write_str(s),
            v => f.write_str(&serde_json::to_string(v).map_err(|_| fmt::Error)?),
        }
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&serde_json::to_string(self).map_err(|_| fmt::Error)?)
    }
}
impl fmt::Display for Expr {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let nested = |e: &Expr| match e {
            Self::And(_)
            | Self::Or(_)
            | Self::Eq(_)
            | Self::Ne(_)
            | Self::Lt(_)
            | Self::Le(_)
            | Self::Gt(_)
            | Self::Ge(_) => format!("({e})"),
            e => e.to_string(),
        };
        let join = |xs: &[Expr], op: &str| xs.iter().map(nested).collect::<Vec<_>>().join(op);
        let two = |x: &(Expr, Expr), op: &str| format!("{} {op} {}", nested(&x.0), nested(&x.1));
        f.write_str(&match self {
            Self::Col(c) => c.clone(),
            Self::Lit(v) => v.to_string(),
            Self::Eq(x) => two(x, "=="),
            Self::Ne(x) => two(x, "!="),
            Self::Lt(x) => two(x, "<"),
            Self::Le(x) => two(x, "<="),
            Self::Gt(x) => two(x, ">"),
            Self::Ge(x) => two(x, ">="),
            Self::And(xs) => join(xs, " & "),
            Self::Or(xs) => join(xs, " | "),
            Self::Not(x) => format!("~{}", nested(x)),
            Self::IsNull(x) => format!("{}.is_null()", nested(x)),
            Self::IsIn(x, v) => format!(
                "{}.is_in([{}])",
                nested(x),
                v.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::StartsWith(x, v) => {
                format!("{}.starts_with({})", nested(x), Literal::Text(v.clone()))
            }
            Self::Contains(x, v) => format!("{}.contains({v})", nested(x)),
            Self::ToTimestamp(x) => format!("to_timestamp({x})"),
            Self::DateTrunc(u, x) => format!("date_trunc({:?}, {x})", u.name()),
            Self::DateRange(x, y, u) => format!("date_range({x}, {y}, {:?})", u.name()),
        })
    }
}
impl fmt::Display for Agg {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Count => f.write_str("count()"),
            Self::CountDistinct(x) => write!(f, "count_distinct({x})"),
            Self::Sum(x) => write!(f, "sum({x})"),
            Self::Min(x) => write!(f, "min({x})"),
            Self::Max(x) => write!(f, "max({x})"),
        }
    }
}
impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fn list<T: fmt::Display>(x: &Named<T>) -> String {
            x.0.iter()
                .map(|(k, v)| {
                    let v = v.to_string();
                    if *k == v { v } else { format!("{k}={v}") }
                })
                .collect::<Vec<_>>()
                .join(", ")
        }
        match self {
            Self::Filter(e) => write!(f, "filter({e})"),
            Self::WithColumns(x) => write!(f, "with_columns({})", list(x)),
            Self::Select(x) => write!(f, "select({})", list(x)),
            Self::Explode(x) => write!(f, "explode({x})"),
            Self::Unique => f.write_str("unique()"),
            Self::GroupBy(g) => write!(f, "group_by({}).agg({})", list(&g.keys), list(&g.agg)),
            Self::Check => f.write_str("check()"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_split_and_round_trip() {
        for (text, parts) in [
            ("a", vec!["a"]),
            ("extra.a.b", vec!["extra", "a", "b"]),
            ("extra.\"a.b\".c", vec!["extra", "a.b", "c"]),
        ] {
            assert_eq!(parse_path(text).unwrap(), parts);
            assert_eq!(canonical(&parse_path(text).unwrap()), text);
        }
        for text in ["", ".", "a.", ".a", "a..b", "\"a", "\"a\"b", "a\\b", "a\"b"] {
            assert!(parse_path(text).is_err(), "{text}");
        }
    }

    #[test]
    fn plans_keep_column_order_and_reject_bad_shapes() {
        let text = r#"{"source":"datasets","steps":[{"with_columns":{"z":{"col":"id"},"a":{"lit":1}}},"unique",{"group_by":{"keys":{"z":{"col":"z"}},"agg":{"n":"count","m":{"max":{"col":"a"}}}}}]}"#;
        let plan: Plan = serde_json::from_str(text).unwrap();
        plan.verify().unwrap();
        assert_eq!(
            plan.describe(),
            [
                "with_columns(z=id, a=1)",
                "unique()",
                "group_by(z).agg(n=count(), m=max(a))"
            ]
        );
        assert_eq!(plan.keys(), ["z"]);
        let saved = serde_json::to_string(&plan).unwrap();
        assert!(saved.contains(r#"{"z":{"col":"id"},"a":{"lit":1}}"#));
        for (steps, wanted) in [
            (
                r#"[{"filter":{"col":"nope"}}]"#,
                "step 1 (filter): unknown column \"nope\"",
            ),
            (r#"[{"select":{}}]"#, "at least one column"),
            (r#"[{"explode":"id"}]"#, "id is text"),
            (
                r#"[{"filter":{"gt":[{"col":"id"},{"lit":1}]}}]"#,
                "cannot compare text with number",
            ),
            (
                r#"[{"filter":{"eq":[{"col":"id"},{"lit":18446744073709551615}]}}]"#,
                "64 bits",
            ),
            (
                r#"[{"select":{"a":{"col":"id"},"a":{"col":"tag"}}}]"#,
                "duplicate column",
            ),
            (r#"[{"sort":"id"}]"#, "unknown variant"),
        ] {
            let e = serde_json::from_str::<Plan>(&format!(
                r#"{{"source":"datasets","steps":{steps}}}"#
            ))
            .map_err(DsfError::from)
            .and_then(|p| p.verify())
            .unwrap_err()
            .to_string();
            assert!(e.contains(wanted), "{e}");
        }
    }
}
