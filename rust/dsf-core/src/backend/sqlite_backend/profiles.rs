use super::{SqliteBackend, missing};
use crate::merkle::{Extra, FileRow};
use crate::{
    DsfError,
    backend::BackendResult as Result,
    utils::{get_username, now, validate_name_tag},
};
use jsonschema::Validator;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::Value;
use std::{collections::HashMap, ffi::OsStr, os::unix::ffi::OsStrExt};

#[derive(serde::Serialize)]
pub struct Profile {
    pub name: String,
    pub version: String,
    pub schema: Value,
    pub owner: String,
    pub created_at: i64,
}
#[derive(serde::Serialize)]
pub struct Violation {
    pub id: String,
    pub reason: String,
}

fn split(id: &str) -> Result<(&str, &str)> {
    let (name, version) = id.split_once('/').ok_or_else(|| {
        DsfError::InvalidInput(format!("meta_schema: expected name/version, got {id:?}"))
    })?;
    validate_name_tag(name, version)
        .map_err(|e| DsfError::InvalidInput(format!("meta_schema {id:?}: {e}")))?;
    Ok((name, version))
}

struct Compiled {
    dataset: Validator,
    file: Option<Validator>,
}
impl Compiled {
    fn new(schema: &Value) -> Result<Self> {
        let invalid = |why: String| DsfError::InvalidInput(format!("invalid profile: {why}"));
        if !schema.is_object() {
            return Err(invalid("expected a JSON Schema object".into()));
        }
        if schema
            .get("description_template")
            .is_some_and(|v| !v.is_string())
        {
            return Err(invalid("description_template must be a string".into()));
        }
        let section = |key: &str| {
            schema
                .get(key)
                .or_else(|| schema.get("$defs")?.get(key))
                .or_else(|| schema.get("definitions")?.get(key))
        };
        let compile = |label: &str, part: &Value| -> Result<Validator> {
            let mut value = part.clone();
            if let Some(obj) = value.as_object_mut() {
                for k in ["$schema", "$defs", "definitions"] {
                    if let Some(v) = schema.get(k)
                        && !obj.contains_key(k)
                    {
                        obj.insert(k.into(), v.clone());
                    }
                }
            }
            jsonschema::validator_for(&value)
                .map_err(|e| invalid(format!("{label}{}: {e}", e.instance_path())))
        };
        let dataset = section("dataset").unwrap_or(schema);
        Ok(Self {
            dataset: compile("dataset", dataset)?,
            file: section("file").map(|s| compile("file", s)).transpose()?,
        })
    }
}

fn lookup(c: &Connection, id: &str) -> Result<Value> {
    let (name, version) = split(id)?;
    let raw: String = c
        .query_row(
            "SELECT schema_json FROM profiles WHERE name=? AND version=?",
            [name, version],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| DsfError::InvalidInput(format!("meta_schema: unknown profile {id:?}")))?;
    Ok(serde_json::from_str(&raw)?)
}

// Read the final stored objects in the same transaction as the write. NULL means
// no file annotation has been supplied. An explicitly written {} is validated.
struct Audit<'a> {
    db: &'a Connection,
    rules: Vec<(String, String)>,
    compiled: HashMap<String, Compiled>,
}
impl<'a> Audit<'a> {
    fn new(db: &'a Connection) -> Result<Self> {
        let rules = db
            .prepare("SELECT prefix,name FROM profile_rules ORDER BY prefix")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Self {
            db,
            rules,
            compiled: HashMap::new(),
        })
    }
    fn check(
        &mut self,
        id: &str,
        name: &str,
        value: &Value,
        incoming: Option<&[FileRow]>,
    ) -> Result<Vec<String>> {
        let mut errors = vec![];
        let key = value.get("meta_schema");
        for (prefix, required) in &self.rules {
            if name.starts_with(prefix)
                && key
                    .and_then(Value::as_str)
                    .and_then(|s| s.split_once('/'))
                    .map(|p| p.0)
                    != Some(required)
            {
                errors.push(format!(
                    "dataset/meta_schema: prefix {prefix:?} requires {required}/<version>"
                ));
            }
        }
        let Some(key) = key else { return Ok(errors) };
        let Some(key) = key.as_str() else {
            errors.push("dataset/meta_schema: expected a name/version string".into());
            return Ok(errors);
        };
        if !self.compiled.contains_key(key) {
            match lookup(self.db, key).and_then(|schema| Compiled::new(&schema)) {
                Ok(v) => {
                    self.compiled.insert(key.into(), v);
                }
                Err(DsfError::InvalidInput(why)) => {
                    errors.push(why);
                    return Ok(errors);
                }
                Err(e) => return Err(e),
            }
        }
        let profile = &self.compiled[key];
        for e in profile.dataset.iter_errors(value) {
            errors.push(format!("dataset{}: {e}", e.instance_path()));
        }
        if let Some(file) = &profile.file {
            let mut check_file = |path: &OsStr, extra: &Value| {
                for e in file.iter_errors(extra) {
                    errors.push(format!("file {path:?}{}: {e}", e.instance_path()));
                }
            };
            if let Some(files) = incoming {
                for f in files.iter().filter(|f| !f.extra.is_empty()) {
                    check_file(f.rel_path.as_os_str(), &Value::Object(f.extra.clone()));
                }
            } else {
                let mut stmt=self.db.prepare_cached(
                    "SELECT rel_path,extra_json FROM files WHERE dataset_id=? AND extra_json IS NOT NULL"
                )?;
                let mut rows = stmt.query([id])?;
                while let Some(row) = rows.next()? {
                    let extra: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
                    let path = row.get::<_, Vec<u8>>(0)?;
                    check_file(OsStr::from_bytes(&path), &extra);
                }
            }
        }
        Ok(errors)
    }
}
pub(super) fn validate(db: &Connection, id: &str) -> Result<()> {
    let (name, raw): (String, String) = db
        .query_row(
            "SELECT name,extra_json FROM datasets WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| missing(id))?;
    let errors = Audit::new(db)?.check(id, &name, &serde_json::from_str(&raw)?, None)?;
    require_valid(id, errors)
}
fn require_valid(id: &str, errors: Vec<String>) -> Result<()> {
    if !errors.is_empty() {
        return Err(DsfError::InvalidInput(format!(
            "{id}: {}",
            errors.join("; ")
        )));
    }
    Ok(())
}

impl SqliteBackend {
    // Reject invalid inputs before hashing or copying descriptions. The write
    // transaction checks again in case the registry changed in the meantime.
    pub(crate) fn preflight_profile(
        &self,
        id: &str,
        name: &str,
        extra: &Extra,
        files: &[FileRow],
    ) -> Result<()> {
        let db = self.conn()?;
        let errors =
            Audit::new(&db)?.check(id, name, &Value::Object(extra.clone()), Some(files))?;
        require_valid(id, errors)
    }
    pub(crate) fn profile_add(&self, id: &str, schema: &Value) -> Result<bool> {
        let (name, version) = split(id)?;
        Compiled::new(schema)?;
        let mut db = self.writable()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let inserted=tx.execute("INSERT INTO profiles(name,version,schema_json,owner,created_at) VALUES(?,?,?,?,?) ON CONFLICT(name,version) DO NOTHING",
            params![name,version,schema.to_string(),get_username()?,now()])?!=0;
        if !inserted && lookup(&tx, id)? != *schema {
            return Err(DsfError::InvalidInput(format!(
                "profile {id} is immutable, add a new version"
            )));
        }
        tx.commit()?;
        Ok(inserted)
    }
    pub(crate) fn profile_list(&self) -> Result<Vec<Profile>> {
        let db = self.conn()?;
        let mut stmt = db.prepare(
            "SELECT name,version,schema_json,owner,created_at FROM profiles ORDER BY name,version",
        )?;
        let mut rows = stmt.query([])?;
        let mut result = vec![];
        while let Some(r) = rows.next()? {
            result.push(Profile {
                name: r.get(0)?,
                version: r.get(1)?,
                schema: serde_json::from_str(&r.get::<_, String>(2)?)?,
                owner: r.get(3)?,
                created_at: r.get(4)?,
            });
        }
        Ok(result)
    }
    pub(crate) fn profile_schema(&self, id: &str) -> Result<Value> {
        let db = self.conn()?;
        lookup(&db, id)
    }
    pub(crate) fn profile_delete(&self, id: &str) -> Result<()> {
        let (name, version) = split(id)?;
        let mut db = self.writable()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let count: i64 = tx.query_row(
            "SELECT count(*) FROM datasets WHERE json_extract(extra_json,'$.meta_schema')=?",
            [id],
            |r| r.get(0),
        )?;
        if count > 0 {
            return Err(DsfError::InvalidInput(format!(
                "{id} referenced by {count} dataset(s)"
            )));
        }
        if tx.execute(
            "DELETE FROM profiles WHERE name=? AND version=?",
            [name, version],
        )? == 0
        {
            return Err(DsfError::InvalidInput(format!("unknown profile {id}")));
        }
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn profile_require(&self, prefix: &str, name: &str) -> Result<()> {
        validate_name_tag(prefix, name)?;
        let mut db = self.writable()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM profiles WHERE name=?)",
            [name],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(DsfError::InvalidInput(format!(
                "unknown profile name {name}"
            )));
        }
        tx.execute("INSERT INTO profile_rules(prefix,name) VALUES(?,?) ON CONFLICT(prefix) DO UPDATE SET name=excluded.name",[prefix,name])?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn profile_check(&self, prefix: Option<&str>) -> Result<Vec<Violation>> {
        let mut db = self.conn()?;
        let tx = db.transaction()?;
        let mut audit = Audit::new(&tx)?;
        let mut stmt =
            tx.prepare("SELECT id,name,extra_json FROM datasets WHERE instr(id,?)=1 ORDER BY id")?;
        let mut rows = stmt.query([prefix.unwrap_or("")])?;
        let mut reports = vec![];
        while let Some(r) = rows.next()? {
            let id = r.get::<_, String>(0)?;
            for reason in audit.check(
                &id,
                &r.get::<_, String>(1)?,
                &serde_json::from_str(&r.get::<_, String>(2)?)?,
                None,
            )? {
                reports.push(Violation {
                    id: id.clone(),
                    reason,
                });
            }
        }
        Ok(reports)
    }
}
