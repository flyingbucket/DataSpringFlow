use crate::{DsfError, backend::BackendResult as Result, query::Plan};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Default, Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Private,
    Global,
    #[default]
    All,
}
impl std::str::FromStr for Scope {
    type Err = DsfError;
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "private" => Ok(Self::Private),
            "global" => Ok(Self::Global),
            "all" => Ok(Self::All),
            _ => Err(DsfError::InvalidInput(
                "scope must be private, global or all".into(),
            )),
        }
    }
}
const VERSION: u8 = 2;
fn version() -> u8 {
    VERSION
}
/// A saved query. Its first grouping defines the levels to browse.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(default = "version")]
    pub version: u8,
    pub name: String,
    pub description: Option<String>,
    pub plan: Plan,
}
impl Definition {
    pub fn new(name: String, plan: Plan, description: Option<String>) -> Self {
        Self {
            version: VERSION,
            name,
            description,
            plan: plan.without_checks(),
        }
    }
    pub(crate) fn validate(&self) -> Result<()> {
        crate::utils::validate_name_tag(&self.name, "view")?;
        if self.version != VERSION {
            return Err(DsfError::InvalidInput(format!(
                "expected view definition version {VERSION}, found {}",
                self.version
            )));
        }
        self.plan.verify()
    }
    /// Read a stored definition. Views saved before v0.5.2 used another format.
    pub(crate) fn read(name: &str, text: &str) -> Result<Self> {
        let mut def: Self = serde_json::from_str(text).map_err(|e| {
            DsfError::InvalidInput(format!(
                "View {name} cannot be read. Views saved before v0.5.2 have to be created again: {e}"
            ))
        })?;
        def.name = name.to_owned();
        Ok(def)
    }
}

#[derive(Serialize, Debug)]
pub struct SavedView {
    #[serde(flatten)]
    pub definition: Definition,
    /// Grouping levels, and one readable line per step.
    pub keys: Vec<String>,
    pub steps: Vec<String>,
    pub owner: String,
    pub created_at: i64,
    pub updated_at: i64,
    pub source: String,
}
#[derive(Serialize, Default, Debug)]
pub struct StatusCounts {
    pub healthy: u64,
    pub broken: u64,
    pub broken_deps: u64,
    pub unverified: u64,
}
#[derive(Serialize, Default, Debug)]
pub struct Group {
    pub dataset_count: u64,
    pub file_count: u64,
    pub total_bytes: u64,
    pub statuses: StatusCounts,
    pub oldest_verified_at: Option<i64>,
    pub never_verified: bool,
    pub latest_created_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<String>>,
    pub groups: BTreeMap<String, Group>,
}
#[derive(Serialize, Debug)]
pub struct Coverage {
    pub dataset_count: usize,
    pub missing: BTreeMap<String, usize>,
}
#[derive(Default)]
pub struct Selection<'a> {
    pub at: &'a [String],
    /// Levels to expand; every level when absent.
    pub depth: Option<usize>,
    pub members: bool,
}

/// Slash-separated lookup; escape a literal slash as ~1 and a tilde as ~0.
pub fn path(at: Option<&str>) -> Vec<String> {
    at.into_iter()
        .flat_map(|s| s.split('/'))
        .map(|s| s.replace("~1", "/").replace("~0", "~"))
        .collect()
}

pub(crate) fn missing(name: &str) -> DsfError {
    std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("View not found: {name}"),
    )
    .into()
}
