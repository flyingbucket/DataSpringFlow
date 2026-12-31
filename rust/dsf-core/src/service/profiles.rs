use super::{BackendAddr, DSFService, Result};
use crate::backend::{Profile, Violation};
use serde_json::Value;

impl DSFService {
    pub fn profile_add(
        &self,
        id: &str,
        schema: &Value,
        target: Option<&BackendAddr>,
    ) -> Result<bool> {
        let db = self.definition_writer(target)?;
        if let Some(text) = schema.get("description_template").and_then(Value::as_str) {
            super::description::render(text, &super::Extra::new())?;
        }
        db.profile_add(id, schema)
    }
    pub fn profile_list(&self, target: Option<&BackendAddr>) -> Result<Vec<Profile>> {
        self.backend.sqlite_by_addr(target)?.profile_list()
    }
    pub fn profile_schema(&self, id: &str, target: Option<&BackendAddr>) -> Result<Value> {
        self.backend.sqlite_by_addr(target)?.profile_schema(id)
    }
    pub fn profile_delete(&self, id: &str, target: Option<&BackendAddr>) -> Result<()> {
        self.definition_writer(target)?.profile_delete(id)
    }
    pub fn profile_require(
        &self,
        prefix: &str,
        name: &str,
        target: Option<&BackendAddr>,
    ) -> Result<()> {
        self.definition_writer(target)?
            .profile_require(prefix, name)
    }
    pub fn profile_check(
        &self,
        prefix: Option<&str>,
        target: Option<&BackendAddr>,
    ) -> Result<Vec<Violation>> {
        self.backend.sqlite_by_addr(target)?.profile_check(prefix)
    }
}
