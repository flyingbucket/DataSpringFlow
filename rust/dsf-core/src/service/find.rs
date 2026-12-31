use super::{DSFService, Extra, MetaData, PathBuf, RegistryEntry, Result, ScopedMetaData};
use crate::{
    merkle::EntryType,
    utils::hashres_to_hex,
    view::{Filter, Row, Scope},
};

impl From<MetaData> for RegistryEntry {
    fn from(m: MetaData) -> Self {
        Self {
            id: m.id(),
            path: m.path,
            file_count: m.file_count,
            total_bytes: m.total_bytes,
            last_verified_at: m.last_verified_at,
            last_verify_status: m.last_verify_status,
            extra: m.extra,
        }
    }
}

#[derive(serde::Serialize, Debug)]
pub struct FileHit {
    pub dataset_id: String,
    pub path: PathBuf,
    pub rel_path: PathBuf,
    pub size: u64,
    pub content_hash: String,
    pub sha256: Option<String>,
    pub extra: Extra,
}
impl DSFService {
    pub fn find(
        &self,
        filters: &[String],
        scope: Scope,
        prefix: Option<&str>,
    ) -> Result<Vec<ScopedMetaData>> {
        self.find_with_warnings(filters, scope, prefix, |_| {})
    }
    pub fn find_with_warnings(
        &self,
        filters: &[String],
        scope: Scope,
        prefix: Option<&str>,
        mut warn: impl FnMut(&str),
    ) -> Result<Vec<ScopedMetaData>> {
        let filter = Filter::parse(filters, false)?;
        let mut rows = self.backend.list_scoped(scope)?;
        if let Some(prefix) = prefix {
            rows.retain(|m| m.1.id().starts_with(prefix));
        }
        for key in filter.absent(&rows) {
            warn(&key);
        }
        let mut found = Vec::new();
        for m in rows {
            if filter.matches(Row::Dataset(&m.1))? {
                found.push(m);
            }
        }
        found.sort_by_cached_key(|m| m.1.id());
        Ok(found)
    }
    pub fn find_files(
        &self,
        filters: &[String],
        file_filters: &[String],
        scope: Scope,
    ) -> Result<Vec<FileHit>> {
        let filter = Filter::parse(file_filters, true)?;
        let mut hits = vec![];
        for ScopedMetaData(source, m) in self.find(filters, scope, None)? {
            let id = m.id();
            let root = std::path::absolute(&m.path)?;
            m.require_current()?;
            for f in self
                .backend
                .get_backend_by_addr(Some(&source))?
                .list_files(&id)?
            {
                if f.entry_type != EntryType::File || !filter.matches(Row::File(&f))? {
                    continue;
                }
                let path = if f.rel_path == std::path::Path::new(".")
                    || f.rel_path.as_os_str().is_empty()
                {
                    root.clone()
                } else {
                    root.join(&f.rel_path)
                };
                hits.push(FileHit {
                    dataset_id: id.clone(),
                    path,
                    rel_path: f.rel_path,
                    size: f.size,
                    content_hash: hashres_to_hex(f.content_hash),
                    sha256: f.sha256.map(hashres_to_hex),
                    extra: f.extra,
                });
            }
        }
        Ok(hits)
    }
}
