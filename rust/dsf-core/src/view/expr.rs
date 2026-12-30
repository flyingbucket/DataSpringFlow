use crate::{DsfError, backend::BackendResult as Result, core::MetaData};
use jiff::{
    Timestamp,
    civil::{Date, DateTime},
    tz::TimeZone,
};
use serde_json::Value;

#[derive(Debug)]
pub(super) enum Expr {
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
}
impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            rest: text.trim_start(),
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
        let name = self.ident()?;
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
        let ts = |t: Option<i64>| t.map(|n| n.to_string()).into_iter().collect();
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
            Self::Extra(keys) => {
                let value = m
                    .extra
                    .get(&keys[0])
                    .and_then(|v| keys[1..].iter().try_fold(v, |v, k| v.get(k.as_str())));
                match value {
                    Some(Value::Array(a)) => a.iter().filter_map(scalar).collect(),
                    v => v.and_then(scalar).into_iter().collect(),
                }
            }
            Self::Date(n, x) => x
                .values(m)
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
                let end = y.values(m).first().and_then(|s| instant(s));
                x.values(m)
                    .iter()
                    .filter_map(|s| instant(s))
                    .flat_map(|t| months(t, end))
                    .collect()
            }
        }
    }
}
enum Op {
    Exists,
    Missing,
    Equal,
    NotEqual,
    Prefix,
}
pub(super) struct Condition(Expr, Op, String);
impl Condition {
    pub fn parse(s: &str) -> Result<Self> {
        let mut p = Parser::new(s);
        let e = p.expr(0)?;
        let op = if p.eat("!=") {
            Op::NotEqual
        } else if p.eat("^=") {
            Op::Prefix
        } else if p.eat("=") {
            Op::Equal
        } else if p.eat("exists") {
            Op::Exists
        } else if p.eat("missing") {
            Op::Missing
        } else {
            return Err(p.err("expected =, !=, ^=, exists or missing"));
        };
        let val = if matches!(op, Op::Exists | Op::Missing) {
            String::new()
        } else if p.rest.starts_with('"') {
            p.quoted()?
        } else {
            let v = p.rest.trim_end();
            if v.is_empty() || v.contains(char::is_whitespace) || v.starts_with('=') {
                return Err(p.err("expected literal (quote spaces)"));
            }
            p.rest = "";
            v.into()
        };
        p.end()?;
        Ok(Self(e, op, val))
    }
    pub fn matches(&self, m: &MetaData) -> bool {
        let v = self.0.values(m);
        match self.1 {
            Op::Exists => !v.is_empty(),
            Op::Missing => v.is_empty(),
            Op::Equal => v.contains(&self.2),
            Op::NotEqual => !v.is_empty() && !v.contains(&self.2),
            Op::Prefix => v.iter().any(|x| x.starts_with(&self.2)),
        }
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
        assert!(!Condition::parse("extra.no != x").unwrap().matches(&m));
        assert!(Condition::parse("extra.no missing").unwrap().matches(&m));
    }
}
