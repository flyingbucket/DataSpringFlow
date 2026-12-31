use super::{
    BackendAddr, DSFService, DsfError, MetaData, Result, description_name, validate_dataset_id,
};
use crate::backend::DatasetBackend;
use serde_json::Value;
use std::{fs, io::Write, path::Path};

const MARKER: &str = "<!-- dsf-generated blake3=";

pub(super) fn render(mut text: &str, extra: &super::Extra) -> Result<String> {
    let mut body = String::new();
    while let Some((before, rest)) = text.split_once("{{") {
        body.push_str(before);
        let (expr, tail) = rest
            .split_once("}}")
            .ok_or_else(|| DsfError::InvalidInput("unterminated description placeholder".into()))?;
        let key = expr
            .trim()
            .strip_prefix("extra.")
            .filter(|v| !v.split('.').any(str::is_empty))
            .ok_or_else(|| {
                DsfError::InvalidInput(format!(
                    "expected extra.field in description template, got {expr:?}"
                ))
            })?;
        let mut parts = key.split('.');
        let first = parts.next().unwrap();
        if let Some(value) = extra
            .get(first)
            .and_then(|x| parts.try_fold(x, |v, k| v.get(k)))
        {
            match value {
                Value::String(s) => body.push_str(s),
                Value::Null => {}
                v => body.push_str(&v.to_string()),
            }
        }
        text = tail;
    }
    body.push_str(text);
    if !body.ends_with('\n') {
        body.push('\n');
    }
    let digest = blake3::hash(body.as_bytes());
    Ok(format!("{body}{MARKER}{} -->\n", digest.to_hex()))
}

pub(super) fn intact(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some((body, end)) = text.rsplit_once(MARKER) else {
        return false;
    };
    body.ends_with('\n') && end == format!("{} -->\n", blake3::hash(body.as_bytes()).to_hex())
}

impl DSFService {
    pub(super) fn generated_description(
        &self,
        meta: &MetaData,
        target: Option<&BackendAddr>,
    ) -> Result<Option<String>> {
        let Some(key) = meta.extra.get("meta_schema").and_then(Value::as_str) else {
            return Ok(None);
        };
        let schema = self.profile_schema(key, target)?;
        schema
            .get("description_template")
            .and_then(Value::as_str)
            .map(|text| render(text, &meta.extra))
            .transpose()
    }
    pub fn regenerate_description(&self, id: &str, target: Option<&BackendAddr>) -> Result<bool> {
        validate_dataset_id(id)?;
        let db = self.backend.sqlite_by_addr(target)?;
        if db.is_readonly() {
            return Err(DsfError::PermissionDenied {
                message: "read-only registry".into(),
            });
        }
        let meta = db.get_metadata(id)?;
        let path = &meta.description_path;
        let dir = std::path::absolute(db.db_path()?.with_file_name("descriptions"))?;
        if *path != dir.join(description_name(id)) || !path.symlink_metadata()?.is_file() {
            return Ok(false);
        }
        let old = fs::read(path)?;
        if !intact(&old) {
            return Ok(false);
        }
        let Some(new) = self.generated_description(&meta, target)? else {
            return Ok(false);
        };
        replace_if_unchanged(path, &old, &new)
    }
}

fn replace_if_unchanged(path: &Path, old: &[u8], new: &str) -> Result<bool> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    temp.write_all(new.as_bytes())?;
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() || fs::read(path)? != old {
        return Ok(false);
    }
    temp.as_file().set_permissions(metadata.permissions())?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    Ok(true)
}
