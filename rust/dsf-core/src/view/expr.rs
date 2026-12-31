use crate::merkle::FileRow;
use crate::{DsfError, backend::BackendResult as Result, core::MetaData};
use jiff::{
    Timestamp,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use serde_json::Value;
use std::cmp::Ordering;

#[derive(Clone, Copy)]
pub(crate) enum Row<'a> {
    Dataset(&'a MetaData),
    File(&'a FileRow),
}

#[derive(Debug)]
pub(super) enum Expr {
    FileField(String),
    Name,
    Tag,
    Owner,
    Path,
    Status,
    Created,
    Updated,
    Verified,
    Extra(Vec<String>),
    Segment(usize),
    Date(usize, Box<Expr>),
    Months(Box<Expr>, Box<Expr>),
}

struct Parser<'a> {
    text: &'a str,
    rest: &'a str,
    file: bool,
}
impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            rest: text.trim_start(),
            file: false,
        }
    }
    fn err(&self, why: &str) -> DsfError {
        let column = self.text[..self.text.len() - self.rest.len()]
            .chars()
            .count()
            + 1;
        DsfError::InvalidInput(format!("{why} at column {column} in {:?}", self.text))
    }
    fn eat(&mut self, s: &str) -> bool {
        if let Some(t) = self.rest.strip_prefix(s) {
            self.rest = t.trim_start();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, s: &str) -> Result<()> {
        if self.eat(s) {
            Ok(())
        } else {
            Err(self.err(&format!("expected {s}")))
        }
    }
    fn ident(&mut self) -> Result<&'a str> {
        let n = self
            .rest
            .bytes()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
            .count();
        if n == 0 {
            return Err(self.err("expected identifier"));
        }
        let (v, t) = self.rest.split_at(n);
        self.rest = t.trim_start();
        Ok(v)
    }
    fn quoted(&mut self) -> Result<String> {
        let mut parser = serde_json::Deserializer::from_str(self.rest).into_iter::<String>();
        let v = parser
            .next()
            .and_then(|v| v.ok())
            .ok_or_else(|| self.err("invalid quoted string"))?;
        self.rest = self.rest[parser.byte_offset()..].trim_start();
        Ok(v)
    }
    fn end(&self) -> Result<()> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(self.err("unexpected input"))
        }
    }
    fn expr(&mut self, depth: u8) -> Result<Expr> {
        if depth > 16 {
            return Err(self.err("expression nested too deeply"));
        }
        let start = self.rest;
        if self.file && self.rest.starts_with('"') {
            return Ok(Expr::Extra(vec![self.quoted()?]));
        }
        let name = self.ident()?;
        if self.file
            && !(self.rest.starts_with('(') && matches!(name, "year" | "month" | "day" | "months"))
            && !(name == "extra" && self.rest.starts_with('.'))
        {
            return Ok(match name {
                "rel_path" | "size" | "mtime" | "sha256" => Expr::FileField(name.into()),
                _ => Expr::Extra(vec![name.into()]),
            });
        }
        Ok(match name {
            "name" => Expr::Name,
            "tag" => Expr::Tag,
            "owner" => Expr::Owner,
            "path" => Expr::Path,
            "status" => Expr::Status,
            "created_at" => Expr::Created,
            "updated_at" => Expr::Updated,
            "last_verified_at" => Expr::Verified,
            "extra" => {
                self.expect(".")?;
                let mut parts = Vec::new();
                loop {
                    parts.push(if self.rest.starts_with('"') {
                        self.quoted()?
                    } else {
                        self.ident()?.into()
                    });
                    if !self.eat(".") {
                        break;
                    }
                }
                Expr::Extra(parts)
            }
            "segment" => {
                self.expect("(")?;
                self.expect("name")?;
                self.expect(",")?;
                let err = self.err("expected a positive segment number");
                let n = self
                    .ident()?
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| i.checked_sub(1))
                    .ok_or(err)?;
                self.expect(")")?;
                Expr::Segment(n)
            }
            "year" | "month" | "day" | "months" => {
                self.expect("(")?;
                let x = Box::new(self.expr(depth + 1)?);
                let expr = if name == "months" {
                    self.expect(",")?;
                    Expr::Months(x, Box::new(self.expr(depth + 1)?))
                } else {
                    Expr::Date(
                        match name {
                            "year" => 4,
                            "month" => 7,
                            _ => 10,
                        },
                        x,
                    )
                };
                self.expect(")")?;
                expr
            }
            _ => {
                self.rest = start;
                return Err(self.err("unknown field or function"));
            }
        })
    }
}

fn instant(value: &str) -> Option<Timestamp> {
    if let Ok(s) = value.parse::<i64>() {
        return Timestamp::from_second(s).ok();
    }
    if let Ok(t) = value.parse::<Timestamp>() {
        return Some(t);
    }
    let dt = if value.len() == 10 {
        value.parse::<Date>().ok()?.at(0, 0, 0, 0)
    } else {
        value.parse::<DateTime>().ok()?
    };
    TimeZone::UTC.to_timestamp(dt).ok()
}
fn months(start: Timestamp, end: Option<Timestamp>) -> Vec<String> {
    let index = |t: Timestamp| {
        let d = t.to_zoned(TimeZone::UTC);
        i32::from(d.year()) * 12 + i32::from(d.month()) - 1
    };
    let first = index(start);
    let last = match end {
        None => first,
        Some(t) if t <= start => return vec![],
        Some(t) => index(t - std::time::Duration::from_nanos(1)),
    };
    (first..=last)
        .map(|n| format!("{:04}-{:02}", n.div_euclid(12), n.rem_euclid(12) + 1))
        .collect()
}
fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(_) | Value::Bool(_) => Some(v.to_string()),
        _ => None,
    }
}
impl Expr {
    pub fn parse(s: &str) -> Result<Self> {
        let mut parser = Parser::new(s);
        let expr = parser.expr(0)?;
        parser.end()?;
        Ok(expr)
    }
    pub fn values(&self, m: &MetaData) -> Vec<String> {
        self.read(Row::Dataset(m))
    }
    fn read(&self, row: Row<'_>) -> Vec<String> {
        let ts = |t: Option<i64>| t.map(|n| n.to_string()).into_iter().collect();
        match self {
            Self::FileField(key) => {
                let Row::File(f) = row else { return vec![] };
                match key.as_str() {
                    "rel_path" => vec![f.rel_path.display().to_string()],
                    "size" => vec![f.size.to_string()],
                    "mtime" => vec![f.mtime_ns.div_euclid(1_000_000_000).to_string()],
                    _ => f
                        .sha256
                        .map(crate::utils::hashres_to_hex)
                        .into_iter()
                        .collect(),
                }
            }
            Self::Extra(keys) => {
                let value = match row {
                    Row::Dataset(m) => &m.extra,
                    Row::File(f) => &f.extra,
                }
                .get(&keys[0])
                .and_then(|v| keys[1..].iter().try_fold(v, |v, k| v.get(k.as_str())));
                match value {
                    Some(Value::Array(a)) => a.iter().filter_map(scalar).collect(),
                    v => v.and_then(scalar).into_iter().collect(),
                }
            }
            Self::Date(n, x) => x
                .read(row)
                .iter()
                .filter_map(|s| instant(s))
                .map(|t| {
                    t.to_zoned(TimeZone::UTC)
                        .date()
                        .to_string()
                        .chars()
                        .take(*n)
                        .collect()
                })
                .collect(),
            Self::Months(x, y) => {
                let end = y.read(row).first().and_then(|s| instant(s));
                x.read(row)
                    .iter()
                    .filter_map(|s| instant(s))
                    .flat_map(|t| months(t, end))
                    .collect()
            }
            _ => {
                let Row::Dataset(m) = row else { return vec![] };
                match self {
                    Self::Name => vec![m.name.clone()],
                    Self::Tag => vec![m.tag.clone()],
                    Self::Owner => vec![m.owner.clone()],
                    Self::Path => vec![m.path.display().to_string()],
                    Self::Status => vec![
                        m.last_verify_status
                            .as_deref()
                            .unwrap_or("unverified")
                            .into(),
                    ],
                    Self::Created => ts(m.created_at),
                    Self::Updated => ts(m.updated_at),
                    Self::Verified => ts(m.last_verified_at),
                    Self::Segment(n) => m
                        .name
                        .split('.')
                        .nth(*n)
                        .map(str::to_owned)
                        .into_iter()
                        .collect(),
                    _ => unreachable!(),
                }
            }
        }
    }
}
enum Op {
    Exists,
    Missing,
    Equal(String),
    NotEqual(String),
    Prefix(String),
    In(Vec<String>),
    Compare(Ordering, bool, String),
    Overlaps(Expr, String, String),
}

impl Parser<'_> {
    fn literal(&mut self, grouped: bool) -> Result<String> {
        if self.rest.starts_with('"') {
            return self.quoted();
        }
        let end = if grouped {
            self.rest.find([',', ')']).unwrap_or(self.rest.len())
        } else {
            self.rest.len()
        };
        let value = self.rest[..end].trim_end();
        if value.is_empty()
            || value.contains(char::is_whitespace)
            || value.starts_with('=')
            || (grouped && value.contains('('))
        {
            return Err(self.err("expected literal (quote spaces)"));
        }
        self.rest = self.rest[end..].trim_start();
        Ok(value.into())
    }
}

fn compare(a: &str, b: &str, source: &str) -> Result<Ordering> {
    if let (Some(x), Some(y)) = (instant(a), instant(b)) {
        return Ok(x.cmp(&y));
    }
    if let (Ok(x), Ok(y)) = (a.parse::<i128>(), b.parse::<i128>()) {
        return Ok(x.cmp(&y));
    }
    if let (Ok(x), Ok(y)) = (a.parse::<f64>(), b.parse::<f64>())
        && x.is_finite()
        && y.is_finite()
    {
        return Ok(x.partial_cmp(&y).unwrap());
    }
    Err(DsfError::InvalidInput(format!(
        "cannot compare {a:?} and {b:?} in {source:?}: expected dates, Unix seconds or numbers"
    )))
}

struct Condition(Expr, Op, String);
impl Condition {
    fn parse(s: &str, file: bool) -> Result<Self> {
        let mut p = Parser::new(s);
        p.file = file;
        if p.rest
            .strip_prefix("overlaps")
            .is_some_and(|t| t.trim_start().starts_with('('))
        {
            p.eat("overlaps");
            p.expect("(")?;
            let x = p.expr(0)?;
            p.expect(",")?;
            let y = p.expr(0)?;
            p.expect(",")?;
            let a = p.literal(true)?;
            p.expect(",")?;
            let b = p.literal(true)?;
            p.expect(")")?;
            p.end()?;
            compare(&a, &b, s)?;
            return Ok(Self(x, Op::Overlaps(y, a, b), s.into()));
        }
        let e = p.expr(0)?;
        let op = if p.eat("!=") {
            Op::NotEqual(p.literal(false)?)
        } else if p.eat("^=") {
            Op::Prefix(p.literal(false)?)
        } else if p.eat("=") {
            Op::Equal(p.literal(false)?)
        } else if p.eat("exists") {
            Op::Exists
        } else if p.eat("missing") {
            Op::Missing
        } else if p.eat("in") {
            p.expect("(")?;
            let mut values = vec![p.literal(true)?];
            while p.eat(",") {
                values.push(p.literal(true)?);
            }
            p.expect(")")?;
            Op::In(values)
        } else if p.rest.starts_with(['<', '>']) {
            let order = if p.eat("<") {
                Ordering::Less
            } else {
                p.expect(">")?;
                Ordering::Greater
            };
            let inclusive = p.eat("=");
            Op::Compare(order, inclusive, p.literal(false)?)
        } else {
            return Err(p.err("expected =, !=, ^=, exists, missing, in, <, <=, > or >="));
        };
        p.end()?;
        Ok(Self(e, op, s.into()))
    }
    fn matches(&self, row: Row<'_>) -> Result<bool> {
        let v = self.0.read(row);
        Ok(match &self.1 {
            Op::Exists => !v.is_empty(),
            Op::Missing => v.is_empty(),
            Op::Equal(y) => v.contains(y),
            Op::NotEqual(y) => !v.is_empty() && !v.contains(y),
            Op::Prefix(y) => v.iter().any(|x| x.starts_with(y)),
            Op::In(ys) => v.iter().any(|x| ys.contains(x)),
            Op::Compare(order, inclusive, y) => {
                for x in v {
                    let c = compare(&x, y, &self.2)?;
                    if c == *order || (*inclusive && c.is_eq()) {
                        return Ok(true);
                    }
                }
                false
            }
            Op::Overlaps(end, a, b) => {
                let ends = end.read(row);
                let lt = |x: &str, y: &str| compare(x, y, &self.2).map(Ordering::is_lt);
                if !lt(a, b)? || ends.is_empty() {
                    return Ok(false);
                }
                for x in v {
                    for y in &ends {
                        if lt(&x, y)? && lt(&x, b)? && lt(a, y)? {
                            return Ok(true);
                        }
                    }
                }
                false
            }
        })
    }
}

pub(crate) struct Filter(Vec<Condition>);
impl Filter {
    pub fn parse(filters: &[String], file: bool) -> Result<Self> {
        filters
            .iter()
            .map(|s| Condition::parse(s, file))
            .collect::<Result<_>>()
            .map(Self)
    }
    pub fn matches(&self, row: Row<'_>) -> Result<bool> {
        for f in &self.0 {
            if !f.matches(row)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub fn absent(&self, rows: &[crate::backend::ScopedMetaData]) -> Vec<String> {
        fn collect(expr: &Expr, rows: &[crate::backend::ScopedMetaData], out: &mut Vec<String>) {
            match expr {
                Expr::Extra(keys) if !rows.iter().any(|m| !expr.values(&m.1).is_empty()) => {
                    out.push(format!("extra.{}", keys.join(".")))
                }
                Expr::Date(_, x) => collect(x, rows, out),
                Expr::Months(x, y) => {
                    collect(x, rows, out);
                    collect(y, rows, out);
                }
                _ => {}
            }
        }
        let mut out = vec![];
        for Condition(x, op, _) in &self.0 {
            collect(x, rows, &mut out);
            if let Op::Overlaps(y, ..) = op {
                collect(y, rows, &mut out);
            }
        }
        out.sort();
        out.dedup();
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utc_and_end_exclusive() {
        let mut m = MetaData {
            created_at: Some(0),
            ..Default::default()
        };
        m.extra.insert(
            "a.b".into(),
            serde_json::json!({"a":"2026-03-01T00:30:00+02:00","b":"2026-05-01"}),
        );
        let run = |x: &str| Expr::parse(x).unwrap().values(&m);
        assert_eq!(run("day(created_at)"), ["1970-01-01"]);
        assert_eq!(
            run(r#"months(extra."a.b".a, extra."a.b".b)"#),
            ["2026-02", "2026-03", "2026-04"]
        );
        assert_eq!(run(r#"months(extra."a.b".a,extra.end)"#), ["2026-02"]);
        for s in ["foo(tag)", "year(", "segment(name, 0)", "extra.", "name()"] {
            assert!(Expr::parse(s).unwrap_err().to_string().contains("column"));
        }
        assert!(
            !Condition::parse("extra.no != x", false)
                .unwrap()
                .matches(Row::Dataset(&m))
                .unwrap()
        );
        assert!(
            Condition::parse("extra.no missing", false)
                .unwrap()
                .matches(Row::Dataset(&m))
                .unwrap()
        );
    }
}
