//! Plan → one SQL statement.
//!
//! Every step that computes something becomes one common table expression reading
//! from the previous one. They stay flat because nested subqueries overflow
//! SQLite's parser on long chains.
//!
//! Physical columns are `b<i>` (source), `c<i>` (computed) and `t<i>` (the JSON
//! class of a computed value whose class depends on the row). User column names
//! never reach the SQL text; values are always bound as parameters.
use super::{
    Agg, Class, Expr, GroupBy, Literal, Named, Plan, Source, Step, Unit, at_step, canonical,
    invalid, parse_path, resolve, source_columns,
};
use crate::backend::BackendResult as Result;
use rusqlite::types::Value as Param;
use std::collections::BTreeSet;

const MAX_SQL: usize = 256 * 1024;

impl Class {
    fn tag(self) -> &'static str {
        match self {
            Self::Bool => "b",
            Self::Number => "n",
            Self::Text => "t",
            Self::Array => "a",
            Self::Object => "o",
        }
    }
    pub(super) fn from_tag(tag: &str) -> Option<Self> {
        Some(match tag {
            "b" => Self::Bool,
            "n" => Self::Number,
            "t" => Self::Text,
            "a" => Self::Array,
            "o" => Self::Object,
            _ => return None,
        })
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Bool => "boolean",
            Self::Number => "number",
            Self::Text => "text",
            Self::Array => "array",
            Self::Object => "object",
        }
    }
    fn json_types(self) -> &'static str {
        match self {
            Self::Bool => "('true','false')",
            Self::Number => "('integer','real')",
            Self::Text => "('text')",
            Self::Array => "('array')",
            Self::Object => "('object')",
        }
    }
}
impl Literal {
    pub(super) fn class(&self) -> Class {
        match self {
            Self::Bool(_) => Class::Bool,
            Self::Int(_) | Self::Float(_) => Class::Number,
            Self::Text(_) => Class::Text,
        }
    }
    fn param(&self) -> Param {
        match self {
            Self::Bool(x) => Param::Integer((*x).into()),
            Self::Int(x) => Param::Integer(*x),
            Self::Float(x) => Param::Real(*x),
            Self::Text(x) => Param::Text(x.clone()),
        }
    }
}

/// How the class of a value is known.
#[derive(Clone)]
enum Tag {
    Static(Class),
    /// A `t<i>` column.
    Column(String),
    /// A `json_type(...)` call.
    Json(String),
}
#[derive(Clone)]
struct Sql {
    value: String,
    tag: Tag,
}
fn from_json_type(sql: &str) -> String {
    format!(
        "CASE {sql} WHEN 'true' THEN 'b' WHEN 'false' THEN 'b' WHEN 'integer' THEN 'n' WHEN 'real' THEN 'n' WHEN 'text' THEN 't' WHEN 'array' THEN 'a' WHEN 'object' THEN 'o' END"
    )
}
impl Sql {
    fn of(class: Class, value: String) -> Self {
        Self {
            value,
            tag: Tag::Static(class),
        }
    }
    fn class(&self) -> Option<Class> {
        match self.tag {
            Tag::Static(c) => Some(c),
            _ => None,
        }
    }
    /// Test the class of a row-dependent value.
    fn is(&self, class: Class) -> String {
        match &self.tag {
            Tag::Static(c) => i32::from(*c == class).to_string(),
            Tag::Column(t) => format!("{t}='{}'", class.tag()),
            Tag::Json(t) => format!("{t} IN {}", class.json_types()),
        }
    }
    fn tag(&self) -> String {
        match &self.tag {
            Tag::Static(c) => format!("'{}'", c.tag()),
            Tag::Column(t) => t.clone(),
            Tag::Json(t) => from_json_type(t),
        }
    }
    /// The value when it has this class, otherwise NULL.
    fn only(&self, class: Class) -> String {
        if self.class() == Some(class) {
            self.value.clone()
        } else {
            format!("CASE WHEN {} THEN {} END", self.is(class), self.value)
        }
    }
}

#[derive(Clone)]
struct Column {
    name: String,
    sql: Sql,
    /// Index of an unchanged source column.
    source: Option<usize>,
}

pub(super) struct Compiler {
    source: Source,
    available: Vec<(String, Class)>,
    params: Vec<Param>,
    /// Bodies of s1, s2, … The source query s0 is written last, with only the
    /// columns that turned out to be needed.
    steps: Vec<String>,
    visible: Vec<Column>,
    used: BTreeSet<usize>,
    fresh: usize,
}

/// The registries a query reads: attached schema name and registry label.
/// Earlier ones hide equal IDs in later ones.
pub(super) type Databases = [(&'static str, &'static str)];

pub(super) fn compile(plan: &Plan) -> Result<Compiler> {
    let mut c = Compiler::new(plan.source);
    plan.validate()?;
    for (i, step) in plan.steps.iter().enumerate() {
        c.step(step).map_err(|e| at_step(i, step, e))?;
    }
    Ok(c)
}

impl Compiler {
    pub(super) fn new(source: Source) -> Self {
        let available = source_columns(source);
        let visible = available
            .iter()
            .enumerate()
            .map(|(i, (name, class))| Column {
                name: name.clone(),
                sql: Sql::of(*class, format!("b{i}")),
                source: Some(i),
            })
            .collect();
        Self {
            source,
            available,
            params: vec![],
            steps: vec![],
            visible,
            used: BTreeSet::new(),
            fresh: 0,
        }
    }
    pub(super) fn step(&mut self, step: &Step) -> Result<()> {
        match step {
            Step::Check => Ok(()),
            Step::Filter(e) => {
                let e = self.expr(e)?;
                let condition = condition(&e)?;
                self.push(|from| format!("SELECT * FROM {from} WHERE {condition}"))
            }
            Step::WithColumns(x) => {
                for c in self.compute(x)? {
                    self.set(c);
                }
                Ok(())
            }
            Step::Select(x) => {
                self.visible = self.compute(x)?;
                Ok(())
            }
            Step::Explode(path) => self.explode(path),
            Step::Unique => {
                self.use_visible();
                let mut columns = self.physical();
                let mut seen = BTreeSet::new();
                columns.retain(|c| seen.insert(c.clone()));
                self.push(|from| format!("SELECT DISTINCT {} FROM {from}", columns.join(",")))
            }
            Step::GroupBy(g) => self.group(g),
        }
    }
    fn push(&mut self, body: impl FnOnce(&str) -> String) -> Result<()> {
        let body = body(&format!("s{}", self.steps.len()));
        self.steps.push(body);
        if self.steps.iter().map(String::len).sum::<usize>() > MAX_SQL {
            return invalid("query is too complex");
        }
        Ok(())
    }
    fn set(&mut self, column: Column) {
        match self.visible.iter_mut().find(|c| c.name == column.name) {
            Some(old) => *old = column,
            None => self.visible.push(column),
        }
    }
    fn next(&mut self) -> usize {
        self.fresh += 1;
        self.fresh
    }
    fn param(&mut self, p: Param) -> String {
        self.params.push(p);
        format!("?{}", self.params.len())
    }
    fn mark(&mut self, source: Option<usize>) {
        self.used.extend(source);
    }
    fn use_visible(&mut self) {
        self.used
            .extend(self.visible.iter().filter_map(|c| c.source));
    }
    /// The columns of every visible value, including class columns.
    fn physical(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in &self.visible {
            out.push(c.sql.value.clone());
            if let Tag::Column(t) = &c.sql.tag {
                out.push(t.clone());
            }
        }
        out
    }
    fn find(&self, path: &str) -> Result<(usize, Vec<String>)> {
        resolve(
            path,
            |name| self.visible.iter().position(|c| c.name == name),
            || {
                self.visible
                    .iter()
                    .map(|c| c.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        )
    }
    /// Name an expression as output columns; returns the select items as well.
    fn output(&mut self, name: &str, e: Sql, items: &mut Vec<String>) -> Column {
        let n = self.next();
        items.push(format!("{} AS c{n}", e.value));
        let tag = match e.tag {
            Tag::Static(c) => Tag::Static(c),
            _ => {
                items.push(format!("{} AS t{n}", e.tag()));
                Tag::Column(format!("t{n}"))
            }
        };
        Column {
            name: name.into(),
            sql: Sql {
                value: format!("c{n}"),
                tag,
            },
            source: None,
        }
    }
    fn compute(&mut self, x: &Named<Expr>) -> Result<Vec<Column>> {
        let mut items = Vec::new();
        let mut out = Vec::new();
        for (name, e) in &x.0 {
            // A plain column only gets another name.
            if let Expr::Col(path) = e
                && let (i, rest) = self.find(path)?
                && rest.is_empty()
            {
                out.push(Column {
                    name: name.clone(),
                    ..self.visible[i].clone()
                });
                continue;
            }
            let e = self.expr(e)?;
            out.push(self.output(name, e, &mut items));
        }
        if !items.is_empty() {
            self.push(|from| format!("SELECT *,{} FROM {from}", items.join(",")))?;
        }
        Ok(out)
    }
    fn explode(&mut self, path: &str) -> Result<()> {
        let e = self.expr(&Expr::Col(path.into()))?;
        let element = from_json_type("j.type");
        let n = self.next();
        let (value, tag) = match e.class() {
            Some(Class::Array) => ("j.value".to_owned(), element),
            Some(c) => return invalid(format!("{path} is {}, not an array", c.name())),
            // Anything but an array counts as its own single element.
            None => (
                format!(
                    "CASE WHEN {} THEN j.value ELSE {} END",
                    e.is(Class::Array),
                    e.value
                ),
                format!(
                    "CASE WHEN {} THEN {element} ELSE {} END",
                    e.is(Class::Array),
                    e.tag()
                ),
            ),
        };
        let array = e.only(Class::Array);
        self.push(|from| {
            format!(
                "SELECT {from}.*,{value} AS c{n},{tag} AS t{n} FROM {from} LEFT JOIN json_each({array}) AS j"
            )
        })?;
        self.set(Column {
            name: canonical(&parse_path(path)?),
            sql: Sql {
                value: format!("c{n}"),
                tag: Tag::Column(format!("t{n}")),
            },
            source: None,
        });
        Ok(())
    }
    fn group(&mut self, g: &GroupBy) -> Result<()> {
        let mut items = Vec::new();
        let mut out = Vec::new();
        for (name, e) in &g.keys.0 {
            let e = self.expr(e)?;
            out.push(self.output(name, e, &mut items));
        }
        let keys = items.len();
        for (name, a) in &g.agg.0 {
            let e = self.aggregate(a)?;
            out.push(self.output(name, e, &mut items));
        }
        let group = if keys == 0 {
            String::new()
        } else {
            let positions: Vec<_> = (1..=keys).map(|i| i.to_string()).collect();
            format!(" GROUP BY {}", positions.join(","))
        };
        self.push(|from| format!("SELECT {} FROM {from}{group}", items.join(",")))?;
        self.visible = out;
        Ok(())
    }
    fn aggregate(&mut self, a: &Agg) -> Result<Sql> {
        let Some(input) = a.input() else {
            return Ok(Sql::of(Class::Number, "count(*)".into()));
        };
        let e = self.expr(input)?;
        let number = |sql| Ok(Sql::of(Class::Number, sql));
        match a {
            Agg::Count => unreachable!(),
            Agg::CountDistinct(_) if e.class().is_some() => {
                number(format!("count(DISTINCT {})", e.value))
            }
            // `true` and 1, or an array and equal text, share one SQL value.
            Agg::CountDistinct(_) => number(format!(
                "(count(DISTINCT {})+count(DISTINCT {})+count(DISTINCT {})+count(DISTINCT CASE WHEN {} OR {} THEN {} END))",
                e.only(Class::Bool),
                e.only(Class::Array),
                e.only(Class::Object),
                e.is(Class::Number),
                e.is(Class::Text),
                e.value
            )),
            Agg::Sum(_) => match e.class() {
                Some(Class::Number | Class::Bool) => number(format!("sum({})", e.value)),
                Some(c) => invalid(format!("cannot sum {}", c.name())),
                None => number(format!(
                    "sum(CASE WHEN {} OR {} THEN {} END)",
                    e.is(Class::Number),
                    e.is(Class::Bool),
                    e.value
                )),
            },
            Agg::Min(_) | Agg::Max(_) => {
                let f = if matches!(a, Agg::Min(_)) {
                    "min"
                } else {
                    "max"
                };
                match e.class() {
                    Some(c @ (Class::Number | Class::Text)) => {
                        Ok(Sql::of(c, format!("{f}({})", e.value)))
                    }
                    Some(c) => invalid(format!("cannot take the {f} of {}", c.name())),
                    // Numbers sort before text, as in SQLite.
                    None => {
                        let n = format!("{f}({})", e.only(Class::Number));
                        let t = format!("{f}({})", e.only(Class::Text));
                        let ((x, tx), (y, ty)) = if f == "min" {
                            ((&n, "n"), (&t, "t"))
                        } else {
                            ((&t, "t"), (&n, "n"))
                        };
                        Ok(Sql {
                            value: format!("coalesce({x},{y})"),
                            tag: Tag::Column(format!(
                                "CASE WHEN {x} IS NOT NULL THEN '{tx}' WHEN {y} IS NOT NULL THEN '{ty}' END"
                            )),
                        })
                    }
                }
            }
        }
    }
    fn expr(&mut self, e: &Expr) -> Result<Sql> {
        let sql = self.expression(e)?;
        if sql.value.len() > MAX_SQL / 4 {
            return invalid("expression is too complex");
        }
        Ok(sql)
    }
    fn expression(&mut self, e: &Expr) -> Result<Sql> {
        let boolean = |sql| Ok(Sql::of(Class::Bool, sql));
        match e {
            Expr::Col(path) => {
                let (i, rest) = self.find(path)?;
                let column = self.visible[i].clone();
                self.mark(column.source);
                if rest.is_empty() {
                    return Ok(column.sql);
                }
                if let Some(c) = column.sql.class().filter(|c| *c != Class::Object) {
                    return invalid(format!("{} is {} and has no fields", column.name, c.name()));
                }
                let object = column.sql.only(Class::Object);
                let keys: String = rest.iter().map(|k| format!(".\"{k}\"")).collect();
                let p = self.param(Param::Text(format!("${keys}")));
                Ok(Sql {
                    value: format!("json_extract({object},{p})"),
                    tag: Tag::Json(format!("json_type({object},{p})")),
                })
            }
            Expr::Lit(v) => {
                let p = self.param(v.param());
                Ok(Sql::of(v.class(), p))
            }
            Expr::Eq(x) => self.compare(x, "="),
            Expr::Ne(x) => self.compare(x, "<>"),
            Expr::Lt(x) => self.compare(x, "<"),
            Expr::Le(x) => self.compare(x, "<="),
            Expr::Gt(x) => self.compare(x, ">"),
            Expr::Ge(x) => self.compare(x, ">="),
            Expr::And(xs) | Expr::Or(xs) => {
                let op = if matches!(e, Expr::And(_)) {
                    " AND "
                } else {
                    " OR "
                };
                let mut out = Vec::new();
                for x in xs {
                    out.push(condition(&self.expr(x)?)?);
                }
                boolean(format!("({})", out.join(op)))
            }
            Expr::Not(x) => {
                let x = condition(&self.expr(x)?)?;
                boolean(format!("(NOT {x})"))
            }
            Expr::IsNull(x) => {
                let x = self.expr(x)?;
                boolean(format!("({} IS NULL)", x.value))
            }
            Expr::IsIn(x, values) => {
                let x = self.expr(x)?;
                let mut found = Vec::new();
                for class in [Class::Bool, Class::Number, Class::Text] {
                    let list: Vec<_> = values
                        .iter()
                        .filter(|v| v.class() == class)
                        .map(|v| self.param(v.param()))
                        .collect();
                    if list.is_empty() {
                        continue;
                    }
                    match x.class() {
                        Some(c) if c != class => return mismatch(c, class),
                        _ => found.push(format!(
                            "({} AND {} IN ({}))",
                            x.is(class),
                            x.value,
                            list.join(",")
                        )),
                    }
                }
                let found = if found.is_empty() {
                    "0".into()
                } else {
                    found.join(" OR ")
                };
                boolean(format!(
                    "CASE WHEN {} IS NULL THEN NULL ELSE ({found}) END",
                    x.value
                ))
            }
            Expr::StartsWith(x, prefix) => {
                let x = self.expr(x)?;
                let n = self.param(Param::Integer(prefix.chars().count() as i64));
                let p = self.param(Param::Text(prefix.clone()));
                let test = format!("substr({},1,{n})={p}", x.value);
                match x.class() {
                    Some(Class::Text) => boolean(format!("({test})")),
                    Some(c) => mismatch(c, Class::Text),
                    None => boolean(format!(
                        "CASE WHEN {} IS NULL THEN NULL WHEN {} THEN {test} ELSE 0 END",
                        x.value,
                        x.is(Class::Text)
                    )),
                }
            }
            Expr::Contains(x, v) => {
                let x = self.expr(x)?;
                if let Some(c) = x.class().filter(|c| *c != Class::Array) {
                    return invalid(format!("contains needs an array, got {}", c.name()));
                }
                let p = self.param(v.param());
                boolean(format!(
                    "CASE WHEN {} IS NULL THEN NULL WHEN {} THEN EXISTS(SELECT 1 FROM json_each({}) AS j WHERE j.type IN {} AND j.value={p}) ELSE 0 END",
                    x.value,
                    x.is(Class::Array),
                    x.value,
                    v.class().json_types()
                ))
            }
            Expr::ToTimestamp(x) => Ok(Sql::of(Class::Number, self.time(x)?)),
            Expr::DateTrunc(unit, x) => {
                let format = match unit {
                    Unit::Year => "%Y",
                    Unit::Month => "%Y-%m",
                    Unit::Day => "%Y-%m-%d",
                };
                let t = self.time(x)?;
                Ok(Sql::of(
                    Class::Text,
                    format!("strftime('{format}',{t},'unixepoch')"),
                ))
            }
            Expr::DateRange(a, b, unit) => {
                let (a, b) = (self.time(a)?, self.time(b)?);
                Ok(Sql::of(
                    Class::Array,
                    format!("dsf_date_range({a},{b},'{}')", unit.name()),
                ))
            }
        }
    }
    /// A time given as Unix seconds or as ISO 8601 text.
    fn time(&mut self, e: &Expr) -> Result<String> {
        let e = self.expr(e)?;
        match e.class() {
            Some(Class::Number | Class::Text) => Ok(format!("dsf_timestamp({})", e.value)),
            Some(c) => invalid(format!("expected a time, got {}", c.name())),
            None => Ok(format!(
                "dsf_timestamp(CASE WHEN {} OR {} THEN {} END)",
                e.is(Class::Number),
                e.is(Class::Text),
                e.value
            )),
        }
    }
    fn compare(&mut self, x: &(Expr, Expr), op: &str) -> Result<Sql> {
        let (a, b) = (self.expr(&x.0)?, self.expr(&x.1)?);
        let equality = matches!(op, "=" | "<>");
        for c in [a.class(), b.class()].into_iter().flatten() {
            if matches!(c, Class::Array | Class::Object) || (!equality && c == Class::Bool) {
                return invalid(format!("cannot compare {} with {op}", c.name()));
            }
        }
        let test = format!("{}{op}{}", a.value, b.value);
        let same = match (a.class(), b.class()) {
            (Some(x), Some(y)) if x != y => return mismatch(x, y),
            (Some(_), Some(_)) => return Ok(Sql::of(Class::Bool, format!("({test})"))),
            (Some(c), None) => b.is(c),
            (None, Some(c)) => a.is(c),
            (None, None) if equality => format!("{}={}", a.tag(), b.tag()),
            (None, None) => format!(
                "({} AND {} OR {} AND {})",
                a.is(Class::Number),
                b.is(Class::Number),
                a.is(Class::Text),
                b.is(Class::Text)
            ),
        };
        // Values of different classes are unequal and have no order.
        Ok(Sql::of(
            Class::Bool,
            if equality {
                format!(
                    "CASE WHEN {} IS NULL OR {} IS NULL THEN NULL WHEN {same} THEN {test} ELSE {} END",
                    a.value,
                    b.value,
                    i32::from(op == "<>")
                )
            } else {
                format!("CASE WHEN {same} THEN {test} END")
            },
        ))
    }

    /// Keep a source column in the current table, visible or not. Only valid
    /// while no step has narrowed the physical columns (unique, group_by).
    pub(super) fn keep(&mut self, name: &str) -> String {
        let i = self
            .available
            .iter()
            .position(|c| c.0 == name)
            .expect("known source column");
        self.mark(Some(i));
        format!("b{i}")
    }
    /// Display text of an expression, NULL when it has no value.
    pub(super) fn label(&mut self, e: &Expr) -> Result<String> {
        let e = self.expr(e)?;
        Ok(match e.class() {
            Some(Class::Bool) => {
                format!(
                    "CASE {} WHEN 1 THEN 'true' WHEN 0 THEN 'false' END",
                    e.value
                )
            }
            Some(_) => format!("CAST({} AS TEXT)", e.value),
            None => format!(
                "CASE WHEN {} THEN CASE {} WHEN 1 THEN 'true' ELSE 'false' END ELSE CAST({} AS TEXT) END",
                e.is(Class::Bool),
                e.value,
                e.value
            ),
        })
    }
    pub(super) fn bind(&mut self, p: Param) -> String {
        self.param(p)
    }
    pub(super) fn params(&self) -> &[Param] {
        &self.params
    }
    /// Result column names, each with its class unless a class column follows it.
    pub(super) fn columns(&self) -> Vec<(String, Option<Class>)> {
        self.visible
            .iter()
            .map(|c| (c.name.clone(), c.sql.class()))
            .collect()
    }
    /// The statement returning every visible column.
    pub(super) fn select(&mut self, databases: &Databases) -> String {
        self.use_visible();
        let items = self.physical().join(",");
        self.with(databases, |from| format!("SELECT {items} FROM {from}"))
    }
    /// The common table expressions followed by a caller's query on the last one.
    pub(super) fn with(&self, databases: &Databases, query: impl FnOnce(&str) -> String) -> String {
        let mut sql = format!("WITH s0 AS ({})", self.source(databases));
        for (i, body) in self.steps.iter().enumerate() {
            sql.push_str(&format!(",\ns{} AS ({body})", i + 1));
        }
        sql.push('\n');
        sql.push_str(&query(&format!("s{}", self.steps.len())));
        sql
    }
    fn source(&self, databases: &Databases) -> String {
        let branch = |i: usize, (db, label): (&str, &str)| {
            let mut items: Vec<_> = self
                .used
                .iter()
                .map(|&i| {
                    format!(
                        "{} AS b{i}",
                        source_sql(self.source, &self.available[i].0, label)
                    )
                })
                .collect();
            if items.is_empty() {
                items.push("1".into());
            }
            let mut wheres = Vec::new();
            let from = match self.source {
                Source::Datasets => format!("{db}.datasets d"),
                Source::Files => {
                    wheres.push("f.entry_type<>1 AND f.link_dir=0".to_owned());
                    format!("{db}.datasets d JOIN {db}.files f ON f.dataset_id=d.id")
                }
            };
            for (earlier, _) in &databases[..i] {
                wheres.push(format!("d.id NOT IN (SELECT id FROM {earlier}.datasets)"));
            }
            let wheres = if wheres.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", wheres.join(" AND "))
            };
            format!("SELECT {} FROM {from}{wheres}", items.join(","))
        };
        databases
            .iter()
            .enumerate()
            .map(|(i, db)| branch(i, *db))
            .collect::<Vec<_>>()
            .join(" UNION ALL ")
    }
}
fn mismatch<T>(a: Class, b: Class) -> Result<T> {
    invalid(format!("cannot compare {} with {}", a.name(), b.name()))
}
fn condition(e: &Sql) -> Result<String> {
    match e.class() {
        Some(Class::Bool) | None => Ok(e.only(Class::Bool)),
        Some(c) => invalid(format!("expected a condition, got {}", c.name())),
    }
}
fn source_sql(source: Source, name: &str, registry: &str) -> String {
    let dataset = |name: &str| match name {
        "status" => "coalesce(d.last_verify_status,'unverified')".into(),
        "registry" => format!("'{registry}'"),
        "extra" => "d.extra_json".into(),
        name => format!("d.{name}"),
    };
    let digest = |c: &str| format!("CASE WHEN {c} IS NOT NULL THEN lower(hex({c})) END");
    if source == Source::Datasets {
        return dataset(name);
    }
    if let Some(name) = name.strip_prefix("dataset.") {
        return dataset(name);
    }
    match name {
        // Paths are stored as raw bytes.
        "rel_path" => "CAST(f.rel_path AS TEXT)".into(),
        "path" => "CASE WHEN CAST(f.rel_path AS TEXT) IN ('','.') THEN d.path ELSE rtrim(d.path,'/')||'/'||CAST(f.rel_path AS TEXT) END".into(),
        "entry_type" => "CASE f.entry_type WHEN 0 THEN 'file' ELSE 'symlink' END".into(),
        "mtime" => "(f.mtime_ns-((f.mtime_ns%1000000000)+1000000000)%1000000000)/1000000000".into(),
        "content_hash" => digest("f.content_hash"),
        "sha256" => digest("f.sha256"),
        "extra" => "f.extra_json".into(),
        name => format!("f.{name}"),
    }
}
