//! Query text → [`Plan`], without running Python.
//!
//! The text is a query written with the operators of the Python binding:
//!
//! ```text
//! first = date(2026, 1, 1)
//! svc.datasets().filter(col("created_at") >= first).group_by("owner").agg(n=count())
//! ```
//!
//! In Python the arguments of an operator are ordinary expressions that Python
//! evaluates first, so any code may stand there. Here only a closed set is
//! understood: the query operators, and constant expressions made of literals,
//! arithmetic, `date`, `datetime`, `timedelta` and names assigned earlier.
//! Everything else is refused with its position. Nothing in the text is ever
//! executed: it can only become a plan, and a plan can only read.
use super::{Agg, Expr, GroupBy, Literal, Named, Plan, Source, Step, Unit};
use crate::view::Scope;
use jiff::{Span, civil::Date, tz::TimeZone};
use std::collections::HashMap;
use std::fmt;

/// Longest text read. A query is a few lines.
const MAX_TEXT: usize = 64 * 1024;
/// Deepest nesting of parentheses, brackets and unary operators: the parser
/// recurses once per level.
const MAX_NESTING: usize = 48;
const DAY: i128 = 86_400_000_000;

/// Why a text is not a query, and where.
#[derive(Debug, Clone, PartialEq)]
pub struct TextError {
    pub message: String,
    /// Both count from 1; the column counts characters.
    pub line: usize,
    pub column: usize,
}
impl fmt::Display for TextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}
impl std::error::Error for TextError {}

/// An error at a byte offset of the text.
struct Fail(String, usize);
type Parsed<T> = Result<T, Fail>;
fn fail<T>(message: impl Into<String>, at: usize) -> Parsed<T> {
    Err(Fail(message.into(), at))
}
const IN_PYTHON: &str =
    "Only pydsf query operators and constants are understood here; run this in Python";

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Int(i128),
    Float(f64),
    Str(String),
    Op(&'static str),
    Newline,
    End,
}
struct Token {
    tok: Tok,
    at: usize,
}

/// Longest first. The last row is only recognised so that the parser can say
/// what is not supported, instead of the reader stopping at a character.
const OPS: [&str; 29] = [
    "==", "!=", "<=", ">=", "**", "//", "(", ")", "[", "]", ",", ".", "=", "<", ">", "&", "|", "~",
    "+", "-", "*", "/", ":", "{", "}", ";", "%", "^", "@",
];

fn lex(text: &str) -> Parsed<Vec<Token>> {
    let bytes = text.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        match c {
            b' ' | b'\t' | b'\r' => i += 1,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => i += 2,
            b'\n' => {
                // Inside brackets a line break is only layout, as in Python. So is
                // one before a line that starts with a dot: Python wants such a
                // chain in parentheses, but nothing else can be meant by it.
                let continues = text[i..]
                    .lines()
                    .map(str::trim_start)
                    .find(|line| !line.is_empty() && !line.starts_with('#'))
                    .is_some_and(|line| line.starts_with('.'));
                if depth == 0
                    && !continues
                    && !matches!(out.last().map(|t| &t.tok), None | Some(Tok::Newline))
                {
                    out.push(Token {
                        tok: Tok::Newline,
                        at: i,
                    });
                }
                i += 1;
            }
            b'"' | b'\'' => {
                let (value, end) = string(text, i)?;
                out.push(Token {
                    tok: Tok::Str(value),
                    at: i,
                });
                i = end;
            }
            b'0'..=b'9' => {
                let (tok, end) = number(text, i)?;
                out.push(Token { tok, at: i });
                i = end;
            }
            b'.' if bytes.get(i + 1).is_some_and(u8::is_ascii_digit) => {
                let (tok, end) = number(text, i)?;
                out.push(Token { tok, at: i });
                i = end;
            }
            _ if c == b'_' || c.is_ascii_alphabetic() => {
                let start = i;
                while i < bytes.len() && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric()) {
                    i += 1;
                }
                if matches!(bytes.get(i), Some(b'"' | b'\'')) {
                    // f"…" would be evaluated by Python, and r"…" reads escapes differently.
                    return fail(
                        "string prefixes such as f, r and b are not supported; write a plain string",
                        start,
                    );
                }
                out.push(Token {
                    tok: Tok::Name(text[start..i].to_owned()),
                    at: start,
                });
            }
            _ => {
                let Some(op) = OPS.iter().find(|op| text[i..].starts_with(**op)) else {
                    let shown = text[i..].chars().next().unwrap_or(' ');
                    return fail(format!("unexpected character {shown:?}. {IN_PYTHON}"), i);
                };
                match *op {
                    "(" | "[" => depth += 1,
                    ")" | "]" => depth = depth.saturating_sub(1),
                    _ => {}
                }
                out.push(Token {
                    tok: Tok::Op(op),
                    at: i,
                });
                i += op.len();
            }
        }
    }
    out.push(Token {
        tok: Tok::End,
        at: text.len(),
    });
    Ok(out)
}

/// A quoted string starting at `start`, and the offset after its closing quote.
fn string(text: &str, start: usize) -> Parsed<(String, usize)> {
    let quote = text[start..].chars().next().unwrap_or('"');
    if text[start..].starts_with(&quote.to_string().repeat(3)) {
        return fail("triple-quoted strings are not supported", start);
    }
    let mut out = String::new();
    let mut chars = text[start + 1..].char_indices();
    while let Some((offset, c)) = chars.next() {
        let at = start + 1 + offset;
        match c {
            _ if c == quote => return Ok((out, at + 1)),
            '\n' => break,
            '\\' => {
                let Some((_, escaped)) = chars.next() else {
                    break;
                };
                let digits = match escaped {
                    'x' => 2,
                    'u' => 4,
                    'U' => 8,
                    _ => 0,
                };
                out.push(match escaped {
                    '\\' | '\'' | '"' => escaped,
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    '0' => '\0',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'x' | 'u' | 'U' => {
                        let hex: String = chars.by_ref().take(digits).map(|x| x.1).collect();
                        let code = (hex.len() == digits)
                            .then(|| u32::from_str_radix(&hex, 16).ok())
                            .flatten()
                            .and_then(char::from_u32);
                        match code {
                            Some(c) => c,
                            None => return fail("invalid escape in string", at),
                        }
                    }
                    // Python keeps an unknown escape as written and warns; refusing
                    // it avoids guessing what was meant.
                    _ => return fail(format!("unsupported escape \\{escaped} in string"), at),
                });
            }
            _ => out.push(c),
        }
    }
    fail("string is not closed", start)
}

fn number(text: &str, start: usize) -> Parsed<(Tok, usize)> {
    let bytes = text.as_bytes();
    let mut i = start;
    let mut float = false;
    while i < bytes.len() {
        match bytes[i] {
            b'0'..=b'9' | b'_' => i += 1,
            b'.' if !float => {
                float = true;
                i += 1;
            }
            b'e' | b'E' => {
                float = true;
                i += 1;
                if matches!(bytes.get(i), Some(b'+' | b'-')) {
                    i += 1;
                }
            }
            _ => break,
        }
    }
    if bytes.get(i).is_some_and(|c| c.is_ascii_alphabetic()) {
        return fail("invalid number", start);
    }
    let digits = text[start..i].replace('_', "");
    let tok = if float {
        match digits.parse::<f64>() {
            Ok(x) if x.is_finite() => Tok::Float(x),
            _ => return fail("invalid number", start),
        }
    } else {
        match digits.parse::<i128>() {
            Ok(n) => Tok::Int(n),
            Err(_) => return fail("integer is too large", start),
        }
    };
    Ok((tok, i))
}

/// What an expression of the text evaluates to.
#[derive(Debug, Clone)]
enum Value {
    Expr(Expr),
    Agg(Agg),
    None,
    Bool(bool),
    Int(i128),
    Float(f64),
    Str(String),
    List(Vec<(Value, usize)>),
    Date(Date),
    /// A `datetime` with a timezone, as microseconds since the Unix epoch.
    Moment(i128),
    /// A `timedelta`, in microseconds.
    Delta(i128),
    /// A fixed offset from UTC, in seconds.
    Zone(i64),
    Query(Plan),
    Group(Plan, Named<Expr>),
    /// A query after `collect()`: nothing may follow.
    Done(Plan),
    Builtin(&'static str),
    Method(Box<Value>, String),
}
impl Value {
    fn kind(&self) -> &'static str {
        match self {
            Self::Expr(_) => "an expression",
            Self::Agg(_) => "an aggregation",
            Self::None => "None",
            Self::Bool(_) => "a bool",
            Self::Int(_) => "an int",
            Self::Float(_) => "a float",
            Self::Str(_) => "a str",
            Self::List(_) => "a list",
            Self::Date(_) => "a date",
            Self::Moment(_) => "a datetime",
            Self::Delta(_) => "a timedelta",
            Self::Zone(_) => "a timezone",
            Self::Query(_) | Self::Done(_) => "a query",
            Self::Group(..) => "a group_by",
            Self::Builtin(_) | Self::Method(..) => "a function",
        }
    }
}

/// Names that mean something without being assigned, and the attributes they have.
const BUILTINS: [&str; 13] = [
    "svc",
    "q",
    "col",
    "lit",
    "count",
    "count_distinct",
    "to_timestamp",
    "date_trunc",
    "date_range",
    "date",
    "datetime",
    "timedelta",
    "timezone",
];
const QUERY_FUNCTIONS: [&str; 10] = [
    "col",
    "lit",
    "count",
    "count_distinct",
    "to_timestamp",
    "date_trunc",
    "date_range",
    "sum",
    "min",
    "max",
];
const KEYWORDS: [&str; 24] = [
    "and", "or", "not", "in", "is", "if", "else", "for", "while", "lambda", "import", "from",
    "def", "class", "return", "with", "as", "del", "global", "try", "yield", "await", "assert",
    "pass",
];

fn literal(value: &Value, at: usize) -> Parsed<Literal> {
    Ok(match value {
        Value::Bool(x) => Literal::Bool(*x),
        Value::Str(x) => Literal::Text(x.clone()),
        Value::Float(x) if x.is_finite() => Literal::Float(*x),
        Value::Float(_) => return fail("NaN and infinity are not supported", at),
        Value::Int(n) => match i64::try_from(*n) {
            Ok(n) => Literal::Int(n),
            Err(_) => return fail(format!("integer {n} does not fit in 64 bits"), at),
        },
        // As the Python binding does: midnight UTC of the day, in Unix seconds.
        Value::Date(day) => match TimeZone::UTC.to_timestamp(day.at(0, 0, 0, 0)) {
            Ok(t) => Literal::Int(t.as_second()),
            Err(_) => return fail("date is out of range", at),
        },
        Value::Moment(micros) => Literal::Int(micros.div_euclid(1_000_000) as i64),
        Value::None => {
            return fail(
                "cannot compare with None; use is_null() to find missing values",
                at,
            );
        }
        other => {
            return fail(
                format!(
                    "{} cannot be a constant of a query; supported: str, int, float, bool, date and datetime with a timezone",
                    other.kind()
                ),
                at,
            );
        }
    })
}

fn to_expr(value: Value, at: usize) -> Parsed<Expr> {
    match value {
        Value::Expr(e) => Ok(e),
        Value::Agg(_) => fail("an aggregation belongs in agg(name=…)", at),
        other => literal(&other, at).map(Expr::Lit),
    }
}

/// A column given by name or as an expression. A string here is a column name.
fn to_column(value: Value, at: usize) -> Parsed<Expr> {
    match value {
        Value::Expr(e) => Ok(e),
        Value::Str(name) => Ok(Expr::Col(name)),
        other => fail(
            format!(
                "expected a column name or an expression, found {}",
                other.kind()
            ),
            at,
        ),
    }
}

fn condition(value: Value, at: usize) -> Parsed<Expr> {
    match value {
        Value::Expr(e) => Ok(e),
        other => fail(format!("expected a condition, found {}", other.kind()), at),
    }
}

fn unit(value: &Value, at: usize) -> Parsed<Unit> {
    match value {
        Value::Str(s) if s == "year" => Ok(Unit::Year),
        Value::Str(s) if s == "month" => Ok(Unit::Month),
        Value::Str(s) if s == "day" => Ok(Unit::Day),
        _ => fail("the unit must be \"year\", \"month\" or \"day\"", at),
    }
}

fn int(value: &Value, what: &str, at: usize) -> Parsed<i128> {
    match value {
        Value::Int(n) => Ok(*n),
        other => fail(format!("{what} must be an int, found {}", other.kind()), at),
    }
}

fn date(year: i128, month: i128, day: i128, at: usize) -> Parsed<Date> {
    // Python's range; a civil date before year 1 has no meaning in the registry.
    if !(1..=9999).contains(&year) {
        return fail("year must be between 1 and 9999", at);
    }
    match (i8::try_from(month), i8::try_from(day)) {
        (Ok(month), Ok(day)) => Date::new(year as i16, month, day).or(fail("no such date", at)),
        _ => fail("no such date", at),
    }
}

/// `day` moved by the whole days of a timedelta, as Python moves a date: the
/// rest of the timedelta is dropped. Subtracting negates that number of days,
/// it does not round the negated timedelta, so `date - timedelta(hours=1)` is
/// the same day while `date + timedelta(hours=-1)` is the day before.
fn shift(day: Date, delta: i128, subtract: bool, at: usize) -> Parsed<Date> {
    let whole = delta.div_euclid(DAY);
    let days = i64::try_from(if subtract { -whole } else { whole })
        .ok()
        .and_then(|days| Span::new().try_days(days).ok());
    match days.and_then(|span| day.checked_add(span).ok()) {
        Some(day) if day.year() >= 1 => Ok(day),
        _ => fail("date is out of range", at),
    }
}

type Args = Vec<(Option<String>, Value, usize)>;

/// Match call arguments to parameter names, positional first.
fn bind(args: Args, names: &[&str], call: &str) -> Parsed<Vec<Option<(Value, usize)>>> {
    let mut slots: Vec<Option<(Value, usize)>> = names.iter().map(|_| None).collect();
    let mut position = 0;
    for (name, value, arg_at) in args {
        let slot = match &name {
            Some(name) => match names.iter().position(|n| n == name) {
                Some(slot) => slot,
                None => return fail(format!("{call}() has no argument {name}"), arg_at),
            },
            None => {
                position += 1;
                position - 1
            }
        };
        if slot >= slots.len() {
            return fail(
                format!("{call}() takes at most {} arguments", names.len()),
                arg_at,
            );
        }
        if slots[slot].is_some() {
            return fail(format!("{call}() got {} twice", names[slot]), arg_at);
        }
        slots[slot] = Some((value, arg_at));
    }
    Ok(slots)
}

fn required(
    slot: Option<(Value, usize)>,
    call: &str,
    name: &str,
    at: usize,
) -> Parsed<(Value, usize)> {
    slot.map_or_else(|| fail(format!("{call}() needs {name}"), at), Ok)
}

fn no_args(args: &Args, call: &str, at: usize) -> Parsed<()> {
    if args.is_empty() {
        Ok(())
    } else {
        fail(format!("{call}() takes no arguments"), at)
    }
}

/// Columns given by position (a name, or `col(…)`) and by keyword.
fn named(args: Args, what: &str, at: usize, may_be_empty: bool) -> Parsed<Named<Expr>> {
    let mut out: Vec<(String, Expr)> = Vec::new();
    for (name, value, arg_at) in args {
        let (name, expr) = match (name, value) {
            (Some(name), value) => (name, to_expr(value, arg_at)?),
            (None, Value::Str(column)) => (column.clone(), Expr::Col(column)),
            (None, Value::Expr(Expr::Col(column))) => (column.clone(), Expr::Col(column)),
            (None, _) => {
                return fail(
                    "name an expression with a keyword, for example month=…",
                    arg_at,
                );
            }
        };
        if out.iter().any(|x| x.0 == name) {
            return fail(format!("column {name} is given twice"), arg_at);
        }
        out.push((name, expr));
    }
    if out.is_empty() && !may_be_empty {
        return fail(format!("{what}() needs at least one column"), at);
    }
    Ok(Named(out))
}

fn aggregations(args: Args, keys: Named<Expr>, at: usize) -> Parsed<Step> {
    let mut out: Vec<(String, Agg)> = Vec::new();
    for (name, value, arg_at) in args {
        let Some(name) = name else {
            return fail("name each aggregation, for example n=count()", arg_at);
        };
        let Value::Agg(agg) = value else {
            return fail(
                format!(
                    "{name} is not an aggregation; use count(), count_distinct(), q.sum(), q.min() or q.max()"
                ),
                arg_at,
            );
        };
        if out.iter().any(|x| x.0 == name) {
            return fail(format!("column {name} is given twice"), arg_at);
        }
        out.push((name, agg));
    }
    if keys.0.is_empty() && out.is_empty() {
        return fail("agg() needs a grouping key or an aggregation", at);
    }
    Ok(Step::GroupBy(GroupBy {
        keys,
        agg: Named(out),
    }))
}

fn source(which: Source, args: Args) -> Parsed<Value> {
    let call = if which == Source::Datasets {
        "datasets"
    } else {
        "files"
    };
    let mut slots = bind(args, &["scope"], call)?;
    let scope = match slots.remove(0) {
        None => Scope::All,
        Some((Value::Str(s), _)) if s == "all" => Scope::All,
        Some((Value::Str(s), _)) if s == "private" => Scope::Private,
        Some((Value::Str(s), _)) if s == "global" => Scope::Global,
        Some((_, at)) => return fail("scope must be \"all\", \"private\" or \"global\"", at),
    };
    Ok(Value::Query(Plan {
        source: which,
        scope,
        steps: Vec::new(),
    }))
}

fn call_builtin(name: &'static str, args: Args, at: usize) -> Parsed<Value> {
    Ok(match name {
        "svc.datasets" => source(Source::Datasets, args)?,
        "svc.files" => source(Source::Files, args)?,
        "col" => {
            let mut slots = bind(args, &["path"], name)?;
            match required(slots.remove(0), name, "a column name", at)? {
                (Value::Str(path), _) => Value::Expr(Expr::Col(path)),
                (_, at) => return fail("a column name must be a string", at),
            }
        }
        "lit" => {
            let mut slots = bind(args, &["value"], name)?;
            let (value, at) = required(slots.remove(0), name, "a value", at)?;
            Value::Expr(Expr::Lit(literal(&value, at)?))
        }
        "count" => {
            no_args(&args, name, at)?;
            Value::Agg(Agg::Count)
        }
        "count_distinct" | "sum" | "min" | "max" | "to_timestamp" => {
            let mut slots = bind(args, &["column"], name)?;
            let (value, at) = required(slots.remove(0), name, "a column", at)?;
            let column = to_column(value, at)?;
            match name {
                "count_distinct" => Value::Agg(Agg::CountDistinct(column)),
                "sum" => Value::Agg(Agg::Sum(column)),
                "min" => Value::Agg(Agg::Min(column)),
                "max" => Value::Agg(Agg::Max(column)),
                _ => Value::Expr(Expr::ToTimestamp(Box::new(column))),
            }
        }
        "date_trunc" => {
            let mut slots = bind(args, &["unit", "column"], name)?;
            let (column, column_at) = required(slots.remove(1), name, "a column", at)?;
            let (value, unit_at) = required(slots.remove(0), name, "a unit", at)?;
            Value::Expr(Expr::DateTrunc(
                unit(&value, unit_at)?,
                Box::new(to_column(column, column_at)?),
            ))
        }
        "date_range" => {
            let mut slots = bind(args, &["start", "end", "unit"], name)?;
            let (value, unit_at) = required(slots.remove(2), name, "a unit", at)?;
            let (end, end_at) = required(slots.remove(1), name, "an end", at)?;
            let (start, start_at) = required(slots.remove(0), name, "a start", at)?;
            Value::Expr(Expr::DateRange(
                Box::new(to_column(start, start_at)?),
                Box::new(to_column(end, end_at)?),
                unit(&value, unit_at)?,
            ))
        }
        "date" => {
            let mut slots = bind(args, &["year", "month", "day"], name)?;
            let mut part = |label: &str| -> Parsed<i128> {
                let (value, at) = required(slots.remove(0), name, label, at)?;
                int(&value, label, at)
            };
            let (year, month, day) = (part("year")?, part("month")?, part("day")?);
            Value::Date(date(year, month, day, at)?)
        }
        "datetime" => {
            let names = [
                "year",
                "month",
                "day",
                "hour",
                "minute",
                "second",
                "microsecond",
                "tzinfo",
            ];
            let mut slots = bind(args, &names, name)?;
            let zone = match slots.pop().flatten() {
                Some((Value::Zone(seconds), _)) => seconds,
                Some((other, at)) => {
                    return fail(
                        format!("tzinfo must be a timezone, found {}", other.kind()),
                        at,
                    );
                }
                // The Python binding refuses a datetime without a timezone too: it
                // would silently mean the timezone of whichever machine runs it.
                None => {
                    return fail(
                        "datetime needs a timezone, for example tzinfo=timezone.utc",
                        at,
                    );
                }
            };
            let mut parts = [0i128; 7];
            for (i, slot) in slots.into_iter().enumerate() {
                parts[i] = match slot {
                    Some((value, at)) => int(&value, names[i], at)?,
                    None if i < 3 => return fail(format!("datetime() needs {}", names[i]), at),
                    None => 0,
                };
            }
            let day = date(parts[0], parts[1], parts[2], at)?;
            let [hour, minute, second, micro] = [parts[3], parts[4], parts[5], parts[6]];
            if !(0..24).contains(&hour)
                || !(0..60).contains(&minute)
                || !(0..60).contains(&second)
                || !(0..1_000_000).contains(&micro)
            {
                return fail("no such time of day", at);
            }
            let local = day.at(hour as i8, minute as i8, second as i8, micro as i32 * 1000);
            match TimeZone::UTC.to_timestamp(local) {
                Ok(t) => {
                    Value::Moment(i128::from(t.as_microsecond()) - i128::from(zone) * 1_000_000)
                }
                Err(_) => return fail("datetime is out of range", at),
            }
        }
        "timedelta" => {
            // The order of Python's signature.
            let names = [
                ("days", DAY),
                ("seconds", 1_000_000),
                ("microseconds", 1),
                ("milliseconds", 1_000),
                ("minutes", 60_000_000),
                ("hours", 3_600_000_000),
                ("weeks", 7 * DAY),
            ];
            let slots = bind(args, &names.map(|x| x.0), name)?;
            let mut total: i128 = 0;
            for (slot, (label, size)) in slots.into_iter().zip(names) {
                if let Some((value, at)) = slot {
                    let part = int(&value, label, at)?.checked_mul(size);
                    total = match part.and_then(|part| total.checked_add(part)) {
                        Some(total) => total,
                        None => return fail("timedelta is out of range", at),
                    };
                }
            }
            if total.abs() > 999_999_999 * DAY {
                return fail("timedelta is out of range", at);
            }
            Value::Delta(total)
        }
        "timezone" => {
            let mut slots = bind(args, &["offset"], name)?;
            match required(slots.remove(0), name, "an offset", at)? {
                (Value::Delta(micros), _) if micros % 1_000_000 == 0 && micros.abs() < DAY => {
                    Value::Zone((micros / 1_000_000) as i64)
                }
                (_, at) => {
                    return fail(
                        "timezone() takes a timedelta of whole seconds within one day",
                        at,
                    );
                }
            }
        }
        _ => return fail(format!("{name} cannot be called. {IN_PYTHON}"), at),
    })
}

fn call_method(receiver: Value, method: &str, args: Args, at: usize) -> Parsed<Value> {
    Ok(match (receiver, method) {
        (Value::Expr(e), "is_null") => {
            no_args(&args, method, at)?;
            Value::Expr(Expr::IsNull(Box::new(e)))
        }
        (Value::Expr(e), "is_in") => {
            let mut slots = bind(args, &["values"], method)?;
            match required(slots.remove(0), method, "a list", at)? {
                (Value::List(items), _) => {
                    let values: Parsed<Vec<Literal>> =
                        items.iter().map(|(v, at)| literal(v, *at)).collect();
                    Value::Expr(Expr::IsIn(Box::new(e), values?))
                }
                (_, at) => return fail("is_in needs a list, for example [7, 8, \"next\"]", at),
            }
        }
        (Value::Expr(e), "starts_with") => {
            let mut slots = bind(args, &["prefix"], method)?;
            match required(slots.remove(0), method, "a string", at)? {
                (Value::Str(prefix), _) => Value::Expr(Expr::StartsWith(Box::new(e), prefix)),
                (_, at) => return fail("starts_with needs a string", at),
            }
        }
        (Value::Expr(e), "contains") => {
            let mut slots = bind(args, &["value"], method)?;
            let (value, at) = required(slots.remove(0), method, "a value", at)?;
            Value::Expr(Expr::Contains(Box::new(e), literal(&value, at)?))
        }
        (Value::Expr(e), "count_distinct" | "sum" | "min" | "max") => {
            no_args(&args, method, at)?;
            Value::Agg(match method {
                "count_distinct" => Agg::CountDistinct(e),
                "sum" => Agg::Sum(e),
                "min" => Agg::Min(e),
                _ => Agg::Max(e),
            })
        }
        (Value::Query(mut plan), _) => {
            let step = match method {
                "filter" => {
                    if args.is_empty() {
                        return fail("filter() needs at least one condition", at);
                    }
                    let mut conditions = Vec::new();
                    for (name, value, arg_at) in args {
                        if name.is_some() {
                            return fail("filter() takes conditions, not keywords", arg_at);
                        }
                        conditions.push(condition(value, arg_at)?);
                    }
                    Step::Filter(if conditions.len() == 1 {
                        conditions.remove(0)
                    } else {
                        Expr::And(conditions)
                    })
                }
                "with_columns" => {
                    if let Some((_, _, arg_at)) = args.iter().find(|arg| arg.0.is_none()) {
                        return fail("with_columns() takes name=expression", *arg_at);
                    }
                    Step::WithColumns(named(args, method, at, false)?)
                }
                "select" => Step::Select(named(args, method, at, false)?),
                "explode" => {
                    let mut slots = bind(args, &["column"], method)?;
                    match required(slots.remove(0), method, "a column name", at)? {
                        (Value::Str(column), _) => Step::Explode(column),
                        (_, at) => return fail("explode needs a column name", at),
                    }
                }
                "unique" => {
                    no_args(&args, method, at)?;
                    Step::Unique
                }
                "group_by" => return Ok(Value::Group(plan, named(args, method, at, true)?)),
                "agg" => aggregations(args, Named(Vec::new()), at)?,
                "collect" => {
                    no_args(&args, method, at)?;
                    return Ok(Value::Done(plan));
                }
                // It reads whole tables into memory to test the compiler.
                "check" => {
                    return fail("check() is for debugging in Python and is not run here", at);
                }
                _ => return fail(format!("a query has no operator {method}. {IN_PYTHON}"), at),
            };
            plan.steps.push(step);
            Value::Query(plan)
        }
        (Value::Group(mut plan, keys), "agg") => {
            plan.steps.push(aggregations(args, keys, at)?);
            Value::Query(plan)
        }
        (Value::Group(..), _) => return fail("group_by() must be followed by agg()", at),
        (Value::Done(_), _) => return fail("nothing can follow collect()", at),
        (other, _) => {
            return fail(
                format!("{} has no method {method} here. {IN_PYTHON}", other.kind()),
                at,
            );
        }
    })
}

fn attribute(value: Value, name: &str, at: usize) -> Parsed<Value> {
    Ok(match (&value, name) {
        (Value::Builtin("svc"), "datasets") => Value::Builtin("svc.datasets"),
        (Value::Builtin("svc"), "files") => Value::Builtin("svc.files"),
        (Value::Builtin("svc"), _) => {
            return fail(
                format!("svc.{name} is not a query; start with svc.datasets() or svc.files()"),
                at,
            );
        }
        (Value::Builtin("q"), _) => match QUERY_FUNCTIONS.iter().copied().find(|f| *f == name) {
            Some(function) => Value::Builtin(function),
            None => return fail(format!("q.{name} is not a query function"), at),
        },
        // `import datetime` style: datetime.date, datetime.timezone.utc …
        (Value::Builtin("datetime"), "date") => Value::Builtin("date"),
        (Value::Builtin("datetime"), "datetime") => Value::Builtin("datetime"),
        (Value::Builtin("datetime"), "timedelta") => Value::Builtin("timedelta"),
        (Value::Builtin("datetime"), "timezone") => Value::Builtin("timezone"),
        (Value::Builtin("timezone"), "utc") => Value::Zone(0),
        (Value::Expr(_) | Value::Query(_) | Value::Group(..) | Value::Done(_), _) => {
            Value::Method(Box::new(value), name.to_owned())
        }
        (other, _) => {
            return fail(
                format!("{} has no attribute {name} here. {IN_PYTHON}", other.kind()),
                at,
            );
        }
    })
}

fn compare(op: &'static str, left: Value, right: Value, at: usize) -> Parsed<Value> {
    // With the constant on the left Python asks the expression on the right,
    // which answers with the mirrored comparison: 5 < col("x") is col("x") > 5.
    let (op, left, right) = match (&left, &right) {
        (Value::Expr(_), _) => (op, left, right),
        (_, Value::Expr(_)) => {
            let mirrored = match op {
                "<" => ">",
                "<=" => ">=",
                ">" => "<",
                ">=" => "<=",
                same => same,
            };
            (mirrored, right, left)
        }
        _ => {
            return fail(
                "a comparison needs a column on one side, for example col(\"tag\") == \"v1\"",
                at,
            );
        }
    };
    let pair = Box::new((to_expr(left, at)?, to_expr(right, at)?));
    Ok(Value::Expr(match op {
        "==" => Expr::Eq(pair),
        "!=" => Expr::Ne(pair),
        "<" => Expr::Lt(pair),
        "<=" => Expr::Le(pair),
        ">" => Expr::Gt(pair),
        _ => Expr::Ge(pair),
    }))
}

fn arithmetic(op: &'static str, left: Value, right: Value, at: usize) -> Parsed<Value> {
    use Value::{Date as D, Delta, Float, Int, Moment, Str};
    let overflow = || Fail("number is out of range".into(), at);
    Ok(match (op, left, right) {
        ("+", Int(a), Int(b)) => Int(a.checked_add(b).ok_or_else(overflow)?),
        ("-", Int(a), Int(b)) => Int(a.checked_sub(b).ok_or_else(overflow)?),
        ("*", Int(a), Int(b)) => Int(a.checked_mul(b).ok_or_else(overflow)?),
        // True division, as in Python 3: 7 / 2 is 3.5.
        ("/", Int(_) | Float(_), Int(0)) => return fail("division by zero", at),
        ("/", Int(_) | Float(_), Float(b)) if b == 0.0 => return fail("division by zero", at),
        (_, Int(a), Int(b)) => Float(a as f64 / b as f64),
        (_, Int(a), Float(b)) => float(op, a as f64, b),
        (_, Float(a), Int(b)) => float(op, a, b as f64),
        (_, Float(a), Float(b)) => float(op, a, b),
        ("+", Str(a), Str(b)) => Str(a + &b),
        ("+", D(day), Delta(delta)) | ("+", Delta(delta), D(day)) => {
            D(shift(day, delta, false, at)?)
        }
        ("-", D(day), Delta(delta)) => D(shift(day, delta, true, at)?),
        ("+", Moment(t), Delta(delta)) | ("+", Delta(delta), Moment(t)) => Moment(t + delta),
        ("-", Moment(t), Delta(delta)) => Moment(t - delta),
        ("+", Delta(a), Delta(b)) => Delta(a + b),
        ("-", Delta(a), Delta(b)) => Delta(a - b),
        ("*", Delta(a), Int(b)) | ("*", Int(b), Delta(a)) => {
            Delta(a.checked_mul(b).ok_or_else(overflow)?)
        }
        (_, Value::Expr(_), _) | (_, _, Value::Expr(_)) => {
            return fail(
                "arithmetic on columns is not supported; compute on constants only",
                at,
            );
        }
        (_, left, right) => {
            return fail(
                format!(
                    "{op} is not supported between {} and {}. {IN_PYTHON}",
                    left.kind(),
                    right.kind()
                ),
                at,
            );
        }
    })
}

fn float(op: &str, a: f64, b: f64) -> Value {
    Value::Float(match op {
        "+" => a + b,
        "-" => a - b,
        "*" => a * b,
        _ => a / b,
    })
}

struct Parser<'a> {
    tokens: &'a [Token],
    next: usize,
    depth: usize,
    names: HashMap<String, Value>,
}

impl Parser<'_> {
    fn peek(&self) -> &Tok {
        &self.tokens[self.next].tok
    }
    fn at(&self) -> usize {
        self.tokens[self.next].at
    }
    fn take(&mut self, op: &'static str) -> bool {
        let found = *self.peek() == Tok::Op(op);
        self.next += usize::from(found);
        found
    }
    fn expect(&mut self, op: &'static str) -> Parsed<()> {
        if self.take(op) {
            return Ok(());
        }
        match self.peek() {
            Tok::Name(word) if matches!(word.as_str(), "and" | "or" | "not") => fail(
                "use &, | and ~ to combine conditions, with each comparison in parentheses",
                self.at(),
            ),
            Tok::Op(found) => fail(
                format!("unexpected {found}; expected {op}. {IN_PYTHON}"),
                self.at(),
            ),
            _ => fail(format!("expected {op}"), self.at()),
        }
    }
    fn nested<T>(&mut self, inner: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        if self.depth == MAX_NESTING {
            return fail("the expression is nested too deeply", self.at());
        }
        self.depth += 1;
        let out = inner(self);
        self.depth -= 1;
        out
    }

    /// comparison := bitor (op bitor)?
    fn expression(&mut self) -> Parsed<(Value, usize)> {
        let (left, at) = self.binary(0)?;
        let op = match self.peek() {
            Tok::Op(op @ ("==" | "!=" | "<" | "<=" | ">" | ">=")) => *op,
            _ => return Ok((left, at)),
        };
        let op_at = self.at();
        self.next += 1;
        let (right, _) = self.binary(0)?;
        if let Tok::Op("==" | "!=" | "<" | "<=" | ">" | ">=") = self.peek() {
            // Python reads a == 1 & b == 2 as a == (1 & b) == 2, since & binds
            // tighter than a comparison, and refuses it on expressions.
            return fail(
                "comparisons cannot be chained; put each one in parentheses: (a == 1) & (b == 2)",
                self.at(),
            );
        }
        Ok((compare(op, left, right, op_at)?, at))
    }

    /// Binary operators below a comparison, loosest first: `|`, `&`, `+ -`, `* /`.
    fn binary(&mut self, level: usize) -> Parsed<(Value, usize)> {
        const LEVELS: [&[&str]; 4] = [&["|"], &["&"], &["+", "-"], &["*", "/"]];
        let Some(ops) = LEVELS.get(level) else {
            return self.unary();
        };
        let (mut left, at) = self.binary(level + 1)?;
        loop {
            let op = match self.peek() {
                Tok::Op(op) if ops.contains(op) => *op,
                _ => return Ok((left, at)),
            };
            let op_at = self.at();
            self.next += 1;
            let (right, right_at) = self.binary(level + 1)?;
            left = match op {
                "|" | "&" => {
                    // `a == 1 & b == 2` arrives here as `1 & b`: & binds tighter
                    // than a comparison. Python refuses it too, less helpfully.
                    if matches!(left, Value::Expr(_)) != matches!(right, Value::Expr(_)) {
                        return fail(
                            format!(
                                "{op} combines conditions; put each comparison in parentheses: (a == 1) {op} (b == 2)"
                            ),
                            op_at,
                        );
                    }
                    let pair = vec![condition(left, at)?, condition(right, right_at)?];
                    Value::Expr(if op == "|" {
                        Expr::Or(pair)
                    } else {
                        Expr::And(pair)
                    })
                }
                _ => arithmetic(op, left, right, op_at)?,
            };
        }
    }

    fn unary(&mut self) -> Parsed<(Value, usize)> {
        let at = self.at();
        let op = match self.peek() {
            Tok::Op(op @ ("-" | "+" | "~")) => *op,
            _ => return self.postfix(),
        };
        self.next += 1;
        let (value, value_at) = self.nested(Self::unary)?;
        let value = match (op, value) {
            ("~", Value::Expr(e)) => Value::Expr(Expr::Not(Box::new(e))),
            ("~", other) => {
                return fail(
                    format!("~ negates a condition, found {}", other.kind()),
                    value_at,
                );
            }
            ("-", Value::Int(n)) => Value::Int(-n),
            ("-", Value::Float(x)) => Value::Float(-x),
            ("-", Value::Delta(d)) => Value::Delta(-d),
            ("+", value @ (Value::Int(_) | Value::Float(_))) => value,
            (_, other) => {
                return fail(
                    format!("{op} cannot be applied to {}", other.kind()),
                    value_at,
                );
            }
        };
        Ok((value, at))
    }

    fn postfix(&mut self) -> Parsed<(Value, usize)> {
        let at = self.at();
        let mut value = self.atom()?;
        loop {
            if self.take(".") {
                let name_at = self.at();
                let Tok::Name(name) = self.peek().clone() else {
                    return fail("expected a name after .", name_at);
                };
                self.next += 1;
                value = attribute(value, &name, name_at)?;
            } else if *self.peek() == Tok::Op("(") {
                let call_at = self.at();
                let args = self.nested(Self::arguments)?;
                value = match value {
                    Value::Builtin(name) => call_builtin(name, args, call_at)?,
                    Value::Method(receiver, method) => {
                        call_method(*receiver, &method, args, call_at)?
                    }
                    other => {
                        return fail(format!("{} cannot be called", other.kind()), call_at);
                    }
                };
            } else if *self.peek() == Tok::Op("[") {
                return fail(format!("indexing is not supported. {IN_PYTHON}"), self.at());
            } else {
                return match value {
                    // A method or function that was named but not called.
                    Value::Method(..) => fail("expected ( to call it", self.at()),
                    Value::Builtin(name)
                        if !matches!(name, "svc" | "q" | "datetime" | "timezone") =>
                    {
                        fail("expected ( to call it", self.at())
                    }
                    value => Ok((value, at)),
                };
            }
        }
    }

    fn arguments(&mut self) -> Parsed<Args> {
        self.expect("(")?;
        let mut args = Args::new();
        let mut keyword_seen = false;
        while !self.take(")") {
            let at = self.at();
            let keyword = match (self.peek(), &self.tokens[self.next + 1].tok) {
                (Tok::Name(name), Tok::Op("=")) => Some(name.clone()),
                _ => None,
            };
            if keyword.is_some() {
                self.next += 2;
                keyword_seen = true;
            } else if keyword_seen {
                return fail("a positional argument cannot follow a keyword argument", at);
            }
            let (value, _) = self.expression()?;
            args.push((keyword, value, at));
            if !self.take(",") {
                self.expect(")")?;
                break;
            }
        }
        Ok(args)
    }

    fn atom(&mut self) -> Parsed<Value> {
        let at = self.at();
        let tok = self.peek().clone();
        self.next += 1;
        Ok(match tok {
            Tok::Int(n) => Value::Int(n),
            Tok::Float(x) => Value::Float(x),
            Tok::Str(s) => {
                if let Tok::Str(_) = self.peek() {
                    return fail("join strings with +", self.at());
                }
                Value::Str(s)
            }
            Tok::Name(name) => match name.as_str() {
                "True" => Value::Bool(true),
                "False" => Value::Bool(false),
                "None" => Value::None,
                "and" | "or" | "not" => {
                    return fail(
                        "use &, | and ~ to combine conditions, with each comparison in parentheses",
                        at,
                    );
                }
                "import" | "from" => {
                    return fail(
                        "nothing needs importing: col, count, date and the other names are ready to use",
                        at,
                    );
                }
                // Bare, these are Python's own functions over Python values.
                "sum" | "min" | "max" => {
                    return fail(
                        format!("{name} is Python's own function; the aggregation is q.{name}(…)"),
                        at,
                    );
                }
                word if KEYWORDS.contains(&word) => {
                    return fail(format!("{word} is not supported. {IN_PYTHON}"), at);
                }
                word => match (
                    self.names.get(word),
                    BUILTINS.iter().copied().find(|b| *b == word),
                ) {
                    (Some(value), _) => value.clone(),
                    (None, Some(builtin)) => Value::Builtin(builtin),
                    (None, None) => {
                        return fail(format!("unknown name {word}. {IN_PYTHON}"), at);
                    }
                },
            },
            Tok::Op(open @ ("(" | "[")) => {
                let close = if open == "(" { ")" } else { "]" };
                self.nested(|parser| {
                    let mut items = Vec::new();
                    let mut comma = false;
                    while !parser.take(close) {
                        items.push(parser.expression()?);
                        if parser.take(",") {
                            comma = true;
                        } else {
                            parser.expect(close)?;
                            break;
                        }
                    }
                    // (x) is x; [x], (x,) and (x, y) are sequences.
                    Ok(if open == "(" && !comma && items.len() == 1 {
                        items.remove(0).0
                    } else if open == "(" && items.is_empty() {
                        return fail("expected an expression", at);
                    } else {
                        Value::List(items)
                    })
                })?
            }
            Tok::End | Tok::Newline => return fail("expected an expression", at),
            Tok::Op(op) => return fail(format!("unexpected {op}"), at),
        })
    }

    /// Assignment lines, then the query.
    fn program(&mut self) -> Parsed<Plan> {
        loop {
            while *self.peek() == Tok::Newline {
                self.next += 1;
            }
            let at = self.at();
            if *self.peek() == Tok::End {
                return fail(
                    "expected a query: start with svc.datasets() or svc.files()",
                    at,
                );
            }
            if let (Tok::Name(name), Tok::Op("=")) = (self.peek(), &self.tokens[self.next + 1].tok)
            {
                let name = name.clone();
                if BUILTINS.contains(&name.as_str())
                    || KEYWORDS.contains(&name.as_str())
                    || matches!(
                        name.as_str(),
                        "sum" | "min" | "max" | "True" | "False" | "None"
                    )
                {
                    return fail(format!("{name} cannot be assigned"), at);
                }
                self.next += 2;
                let (value, _) = self.expression()?;
                if let Value::Done(_) = value {
                    return fail("collect() belongs at the end of the last line", at);
                }
                self.names.insert(name, value);
                if !matches!(self.peek(), Tok::Newline | Tok::End) {
                    return fail("expected the end of the line", self.at());
                }
                continue;
            }
            let (value, _) = self.expression()?;
            while *self.peek() == Tok::Newline {
                self.next += 1;
            }
            if *self.peek() != Tok::End {
                return fail("the query must be the last line", self.at());
            }
            return match value {
                Value::Query(plan) | Value::Done(plan) => Ok(plan),
                Value::Group(..) => fail("group_by() must be followed by agg()", self.at()),
                other => fail(
                    format!("the last line must be a query, found {}", other.kind()),
                    at,
                ),
            };
        }
    }
}

/// Turn query text into a plan whose names and shapes have been checked.
/// Nothing is read from a registry.
pub fn parse(text: &str) -> Result<Plan, TextError> {
    let located = |Fail(message, at): Fail| {
        let before = &text[..at.min(text.len())];
        TextError {
            message,
            line: before.matches('\n').count() + 1,
            column: before.rsplit('\n').next().unwrap_or("").chars().count() + 1,
        }
    };
    if text.len() > MAX_TEXT {
        return Err(located(Fail("the query text is too long".into(), 0)));
    }
    let tokens = lex(text).map_err(located)?;
    let mut parser = Parser {
        tokens: &tokens,
        next: 0,
        depth: 0,
        names: HashMap::new(),
    };
    let start = tokens.first().map_or(0, |t| t.at);
    let plan = parser.program().map_err(located)?;
    // Unknown columns, mismatched types and oversized plans, found by the compiler.
    plan.verify()
        .map_err(|e| located(Fail(e.to_string(), start)))?;
    Ok(plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    fn plan(text: &str) -> Json {
        serde_json::to_value(parse(text).unwrap_or_else(|e| panic!("{text}: {e}"))).unwrap()
    }
    fn steps(text: &str) -> Json {
        plan(text)["steps"].clone()
    }
    fn refused(text: &str) -> (String, usize, usize) {
        let e = parse(text).expect_err(text);
        (e.message, e.line, e.column)
    }

    #[test]
    fn every_operator_becomes_the_step_the_python_binding_writes() {
        assert_eq!(
            plan("svc.datasets()"),
            json!({"source": "datasets", "scope": "all", "steps": []})
        );
        assert_eq!(plan("svc.files('global').collect()")["scope"], "global");
        assert_eq!(plan("svc.files(scope=\"private\")")["source"], "files");
        assert_eq!(
            steps(
                r#"svc.datasets()
                .filter(col("extra.source") == "lab", col("extra.batch") >= 5)
                .with_columns(month=date_range("extra.start", "extra.end", "month"))
                .explode("month")
                .select("id", col("owner"), "created_at", size=col("total_bytes"))
                .unique()
                .group_by("owner", m=date_trunc("month", "created_at"))
                .agg(n=count(), b=q.sum("size"), lo=q.min(col("size")), hi=col("size").max(),
                     d=count_distinct("id"))
                .collect()"#
            ),
            json!([
                {"filter": {"and": [
                    {"eq": [{"col": "extra.source"}, {"lit": "lab"}]},
                    {"ge": [{"col": "extra.batch"}, {"lit": 5}]},
                ]}},
                {"with_columns": {"month": {"date_range": [
                    {"col": "extra.start"}, {"col": "extra.end"}, "month"]}}},
                {"explode": "month"},
                {"select": {"id": {"col": "id"}, "owner": {"col": "owner"},
                            "created_at": {"col": "created_at"},
                            "size": {"col": "total_bytes"}}},
                "unique",
                {"group_by": {
                    "keys": {"owner": {"col": "owner"},
                             "m": {"date_trunc": ["month", {"col": "created_at"}]}},
                    "agg": {"n": "count", "b": {"sum": {"col": "size"}},
                            "lo": {"min": {"col": "size"}}, "hi": {"max": {"col": "size"}},
                            "d": {"count_distinct": {"col": "id"}}},
                }},
            ])
        );
        // agg() without group_by() is one group without keys.
        assert_eq!(
            steps("svc.datasets().agg(n=count())"),
            json!([{"group_by": {"keys": {}, "agg": {"n": "count"}}}])
        );
    }

    #[test]
    fn expressions_follow_the_precedence_and_the_mirroring_of_python() {
        let filter = |condition: &str| {
            steps(&format!("svc.datasets().filter({condition})"))[0]["filter"].clone()
        };
        let (a, b, c) = (
            json!({"eq": [{"col": "tag"}, {"lit": "a"}]}),
            json!({"eq": [{"col": "tag"}, {"lit": "b"}]}),
            json!({"is_null": {"col": "owner"}}),
        );
        let (ta, tb, tc) = (
            r#"(col("tag") == "a")"#,
            r#"(col("tag") == "b")"#,
            r#"col("owner").is_null()"#,
        );
        // & binds tighter than |, ~ tighter than both, and both group to the left.
        assert_eq!(
            filter(&format!("{ta} | {tb} & ~{tc}")),
            json!({"or": [a, {"and": [b, {"not": c}]}]})
        );
        assert_eq!(
            filter(&format!("{ta} & {tb} & {tc}")),
            json!({"and": [{"and": [a, b]}, c]})
        );
        assert_eq!(
            filter(&format!("({ta} | {tb}) & {tc}")),
            json!({"and": [{"or": [a, b]}, c]})
        );
        // A constant on the left mirrors the comparison.
        assert_eq!(
            filter(r#"5 < col("file_count")"#),
            json!({"gt": [{"col": "file_count"}, {"lit": 5}]})
        );
        assert_eq!(
            filter(r#""v1" == col("tag")"#),
            json!({"eq": [{"col": "tag"}, {"lit": "v1"}]})
        );
        assert_eq!(
            filter(r#"col("name") != col("owner")"#),
            json!({"ne": [{"col": "name"}, {"col": "owner"}]})
        );
        assert_eq!(
            filter(
                r#"col("extra.k").is_in([7, "x", True]) & col("name").starts_with("raw") & col("extra.tags").contains(1.5)"#
            ),
            json!({"and": [{"and": [
                {"is_in": [{"col": "extra.k"}, [7, "x", true]]},
                {"starts_with": [{"col": "name"}, "raw"]}]},
                {"contains": [{"col": "extra.tags"}, 1.5]}]})
        );
        assert_eq!(
            filter(r#"col("tag").is_in(("a", "b"))"#),
            json!({"is_in": [{"col": "tag"}, ["a", "b"]]})
        );
        assert_eq!(
            filter(r#"to_timestamp("extra.start") >= lit(0)"#),
            json!({"ge": [{"to_timestamp": {"col": "extra.start"}}, {"lit": 0}]})
        );
        assert_eq!(
            filter(r#"q.col("tag") == 'it\'s "q"\n\u00e9'"#)["eq"][1]["lit"],
            "it's \"q\"\né"
        );
    }

    #[test]
    fn constants_are_computed_as_python_computes_them() {
        let lit = |constant: &str| {
            steps(&format!(
                "svc.datasets().filter(col(\"extra.v\") >= {constant})"
            ))[0]["filter"]["ge"][1]["lit"]
                .clone()
        };
        assert_eq!(lit("2 + 3 * 4 - 1"), 13);
        assert_eq!(lit("(2 + 3) * -4"), -20);
        assert_eq!(lit("7 / 2"), 3.5);
        assert_eq!(lit("4 / 2"), 2.0);
        assert!(lit("4 / 2").is_f64());
        assert_eq!(lit("1_000 * 2.5"), 2500.0);
        assert_eq!(lit("1e3 + .5"), 1000.5);
        assert_eq!(lit("\"ra\" + 'w'"), "raw");
        assert_eq!(lit("9223372036854775807"), i64::MAX);
        // Midnight UTC of the day; a datetime is floored to the second.
        assert_eq!(lit("date(2026, 1, 1)"), 1_767_225_600);
        assert_eq!(lit("date(year=2026, month=1, day=1)"), 1_767_225_600);
        assert_eq!(
            lit("datetime(2026, 1, 1, tzinfo=timezone.utc)"),
            1_767_225_600
        );
        assert_eq!(
            lit(
                "datetime.datetime(2026, 1, 1, 8, tzinfo=datetime.timezone(datetime.timedelta(hours=8)))"
            ),
            1_767_225_600
        );
        assert_eq!(
            lit("datetime(2026, 1, 1, 0, 0, 1, 999999, timezone.utc)"),
            1_767_225_601
        );
        assert_eq!(
            lit("datetime(1969, 12, 31, 23, 59, 59, 500000, tzinfo=timezone.utc)"),
            -1
        );
        assert_eq!(lit("date(2026, 1, 1) + timedelta(days=30)"), 1_769_817_600);
        assert_eq!(lit("date(2026, 3, 1) - timedelta(days=1)"), 1_772_236_800);
        // Only the whole days of a timedelta move a date.
        assert_eq!(lit("date(2026, 1, 1) + timedelta(hours=47)"), 1_767_312_000);
        assert_eq!(lit("date(2026, 1, 1) - timedelta(hours=1)"), 1_767_225_600);
        assert_eq!(lit("date(2026, 1, 1) + timedelta(hours=-1)"), 1_767_139_200);
        assert_eq!(
            lit("datetime(2026, 1, 1, tzinfo=timezone.utc) - 2 * timedelta(weeks=1, minutes=-1)"),
            1_767_225_600 - 2 * (7 * 86_400 - 60)
        );
        assert_eq!(lit("date(2024, 2, 29)"), 1_709_164_800);

        assert_eq!(
            steps(
                "first = date(2026, 1, 1)\nweek = timedelta(7)\nlab = svc.datasets().filter(col(\"extra.source\") == \"lab\")\n\n# newest\nlab.filter(col(\"created_at\") >= first + week)"
            ),
            json!([
                {"filter": {"eq": [{"col": "extra.source"}, {"lit": "lab"}]}},
                {"filter": {"ge": [{"col": "created_at"}, {"lit": 1_767_830_400}]}},
            ])
        );
    }

    #[test]
    fn what_is_not_a_pydsf_query_is_refused_with_its_position() {
        let cases: [(&str, &str, usize, usize); 34] = [
            (
                "svc.datasets().filter(len(\"abc\") == col(\"x\"))",
                "unknown name len",
                1,
                23,
            ),
            (
                "svc.datasets().filter(col(\"owner\") == \"A\".lower())",
                "has no attribute lower",
                1,
                43,
            ),
            (
                "svc.datasets().filter(col(\"x\") == max(1, 2))",
                "the aggregation is q.max",
                1,
                35,
            ),
            ("import os\nsvc.datasets()", "nothing needs importing", 1, 1),
            ("from pydsf import col", "nothing needs importing", 1, 1),
            (
                "svc.datasets().filter(col(\"a\") == 1 and col(\"b\") == 2)",
                "use &, | and ~",
                1,
                37,
            ),
            (
                "svc.datasets().filter(not col(\"a\").is_null())",
                "use &, | and ~",
                1,
                23,
            ),
            (
                "svc.datasets().filter(col(\"a\") == 1 & col(\"b\") == 2)",
                "put each comparison in parentheses",
                1,
                37,
            ),
            (
                "svc.datasets().filter(1 < col(\"a\") < 5)",
                "cannot be chained",
                1,
                36,
            ),
            (
                "svc.datasets().filter(col(\"a\") == None)",
                "use is_null()",
                1,
                32,
            ),
            (
                "svc.datasets().filter(col(\"a\") == [1, 2])",
                "a list cannot be a constant",
                1,
                32,
            ),
            (
                "svc.datasets().filter(col(\"a\") + 1 == 2)",
                "arithmetic on columns",
                1,
                32,
            ),
            (
                "svc.datasets().filter(1 == 2)",
                "needs a column on one side",
                1,
                25,
            ),
            (
                "svc.datasets().filter(True & col(\"a\").is_null())",
                "put each comparison in parentheses",
                1,
                28,
            ),
            (
                "svc.datasets().filter(~5 == col(\"a\"))",
                "~ negates a condition",
                1,
                24,
            ),
            (
                "svc.datasets().filter(col(\"a\") == 9223372036854775808)",
                "does not fit in 64 bits",
                1,
                32,
            ),
            (
                "svc.datasets().filter(col(\"a\") == 1 / 0)",
                "division by zero",
                1,
                37,
            ),
            (
                "svc.datasets().filter(col(\"a\") == f\"x\")",
                "string prefixes",
                1,
                35,
            ),
            (
                "svc.datasets().filter(col(\"a\") == \"x)",
                "string is not closed",
                1,
                35,
            ),
            (
                "svc.datasets().filter(col(\"a\") >= datetime(2026, 1, 1))",
                "needs a timezone",
                1,
                43,
            ),
            (
                "svc.datasets().filter(col(\"a\") >= date(2026, 2, 30))",
                "no such date",
                1,
                39,
            ),
            (
                "svc.datasets().filter(col(\"a\") >= date(2026, 1, 1) + 1)",
                "not supported between a date and an int",
                1,
                52,
            ),
            (
                "svc.datasets().filter(col(\"a\") >= [x for x in y])",
                "unknown name x",
                1,
                36,
            ),
            (
                "svc.datasets().filter(col(\"a\")[0] == 1)",
                "indexing is not supported",
                1,
                31,
            ),
            (
                "svc.datasets().filter(lambda r: r)",
                "lambda is not supported",
                1,
                23,
            ),
            ("svc.datasets().check()", "check() is for debugging", 1, 21),
            (
                "svc.datasets().delete()",
                "a query has no operator delete",
                1,
                22,
            ),
            ("svc.delete(\"raw@v1\")", "svc.delete is not a query", 1, 5),
            (
                "svc.datasets().group_by(\"owner\")",
                "must be followed by agg()",
                1,
                33,
            ),
            (
                "svc.datasets().agg(n=col(\"x\"))",
                "n is not an aggregation",
                1,
                20,
            ),
            (
                "svc.datasets().filter(count())",
                "expected a condition, found an aggregation",
                1,
                23,
            ),
            ("x = 1", "expected a query", 1, 6),
            (
                "svc.datasets()\nsvc.files()",
                "the query must be the last line",
                2,
                1,
            ),
            ("col = 1\nsvc.datasets()", "col cannot be assigned", 1, 1),
        ];
        let mut wrong = Vec::new();
        for (text, message, line, column) in cases {
            let (found, at_line, at_column) = refused(text);
            if !found.contains(message) || (at_line, at_column) != (line, column) {
                wrong.push(format!("{text}\n    {at_line}:{at_column} {found}"));
            }
        }
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
        // The compiler's checks still apply: a column that does not exist.
        let (message, ..) = refused("svc.datasets().filter(col(\"nope\") == 1)");
        assert!(message.contains("nope"), "{message}");
        // Deep nesting and long texts end in an error, not in a crash.
        assert!(
            refused(&format!("svc.datasets().filter({}1", "(".repeat(5000)))
                .0
                .contains("nested too deeply")
        );
        assert!(
            refused(&format!(
                "svc.datasets().filter({}5 == col(\"a\"))",
                "-".repeat(5000)
            ))
            .0
            .contains("nested too deeply")
        );
        assert!(refused(&"#".repeat(MAX_TEXT + 1)).0.contains("too long"));
    }
}
