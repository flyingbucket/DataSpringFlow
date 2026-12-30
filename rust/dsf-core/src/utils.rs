use crate::core::MetaDataError;
use crate::merkle::HashRes;

use std::path::Path;

use crate::backend::{BackendResult, DsfError};
use whoami;

pub fn hashres_to_hex(bytes: HashRes) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);

    for &b in &bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }

    out
}

pub(crate) fn validate_name_tag(name: &str, tag: &str) -> BackendResult<()> {
    for part in [name, tag] {
        if !(1..=128).contains(&part.len())
            || part.starts_with('.')
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        {
            return Err(DsfError::InvalidInput(format!(
                "Invalid name/tag {part:?}: expected 1-128 ASCII letters, digits, dots, underscores or hyphens, no leading dot"
            )));
        }
    }
    Ok(())
}
pub fn validate_dataset_id(id: &str) -> BackendResult<()> {
    let parts: Vec<&str> = id.split('@').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(DsfError::InvalidInput(format!(
            "Illegal id {id}, expected name@tag"
        )));
    }
    validate_name_tag(parts[0], parts[1])
}

pub fn ensure_exists(p: &Path, arg_name: &str) -> BackendResult<()> {
    std::fs::metadata(p).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!(
                "{arg_name} path doesn't exist or is inaccessible: {}: {e}",
                p.display()
            ),
        )
    })?;
    Ok(())
}

#[cfg(unix)]
pub fn is_root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

pub fn get_username() -> Result<String, MetaDataError> {
    whoami::username()
        .map_err(|e| MetaDataError::OwnerResolveFailed(format!("OS username unavailable: {e}")))
}

pub(crate) fn content_stamp() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as i64
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn display_path(path: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    match path.to_str() {
        Some(s) => s.into(),
        None => path
            .as_os_str()
            .as_bytes()
            .iter()
            .map(|b| format!("%{b:02X}"))
            .collect(),
    }
}
