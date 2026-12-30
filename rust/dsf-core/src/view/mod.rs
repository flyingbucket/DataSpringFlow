mod expr;

use self::expr::{Condition, Expr};
use crate::{DsfError, backend::BackendResult as Result, core::MetaData};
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
fn version() -> u8 {
    1
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    #[serde(default = "version")]
    pub version: u8,
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub scope: Scope,
    #[serde(default, rename = "where")]
    pub filters: Vec<String>,
    pub group_by: Vec<String>,
}
impl Definition {
    pub fn new(
        name: String,
        group_by: Vec<String>,
        filters: Vec<String>,
        scope: Scope,
        description: Option<String>,
    ) -> Self {
        Self {
            version: version(),
            name,
            group_by,
            filters,
            scope,
            description,
        }
    }
    pub(crate) fn compile(&self) -> Result<Plan> {
        crate::utils::validate_name_tag(&self.name, "view")?;
        if self.version != 1 || self.group_by.is_empty() || self.group_by.len() > 32 {
            return Err(DsfError::InvalidInput(
                "expected definition version 1 and 1–32 grouping keys".into(),
            ));
        }
        Ok(Plan {
            keys: self
                .group_by
                .iter()
                .map(|s| Expr::parse(s))
                .collect::<Result<_>>()?,
            filters: self
                .filters
                .iter()
                .map(|s| Condition::parse(s))
                .collect::<Result<_>>()?,
        })
    }
}

#[derive(Serialize, Debug)]
pub struct SavedView {
    #[serde(flatten)]
    pub definition: Definition,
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
    pub depth: Option<usize>,
    pub members: bool,
    pub prefix: Option<&'a str>,
}
pub(crate) struct Plan {
    keys: Vec<Expr>,
    filters: Vec<Condition>,
}
impl Plan {
    pub fn evaluate(
        &self,
        rows: Vec<MetaData>,
        def: &Definition,
        sel: Selection<'_>,
    ) -> Result<(Group, Coverage)> {
        let mut root = Group::default();
        let mut missing = vec![0; self.keys.len()];
        let mut count = 0;
        if sel.at.len() > self.keys.len() {
            return Err(DsfError::InvalidInput(
                "group path is deeper than the view".into(),
            ));
        }
        let depth = sel
            .depth
            .unwrap_or(self.keys.len())
            .min(self.keys.len() - sel.at.len());
        let mut budget = 2_000_000usize;
        for row in rows {
            let id = row.id();
            if sel.prefix.is_some_and(|p| !id.starts_with(p))
                || !self.filters.iter().all(|f| f.matches(&row))
            {
                continue;
            }
            count += 1;
            let mut levels = Vec::new();
            for (i, k) in self.keys.iter().enumerate() {
                let mut values = k.values(&row);
                if values.is_empty() {
                    missing[i] += 1;
                    values.push("(未设置)".into());
                }
                values.sort_unstable();
                values.dedup();
                levels.push(values);
            }
            if !sel
                .at
                .iter()
                .zip(&levels)
                .all(|(name, nodes)| nodes.contains(name))
            {
                continue;
            }
            // Each row contributes once per parent, even when its descendants
            // include multiple months or repeated array elements.
            root.insert(
                &row,
                &id,
                &levels[sel.at.len()..][..depth],
                sel.members,
                &mut budget,
            )?;
        }
        if !sel.at.is_empty() && root.dataset_count == 0 {
            return Err(DsfError::InvalidInput("unknown group path".into()));
        }
        if sel.members && root.members.is_none() {
            root.members = Some(vec![])
        }
        Ok((
            root,
            Coverage {
                dataset_count: count,
                missing: def.group_by.iter().cloned().zip(missing).collect(),
            },
        ))
    }
}
impl Group {
    fn insert(
        &mut self,
        m: &MetaData,
        id: &str,
        levels: &[Vec<String>],
        members: bool,
        budget: &mut usize,
    ) -> Result<()> {
        *budget = budget.checked_sub(1).ok_or_else(|| {
            DsfError::InvalidInput("too many group memberships; narrow the view or depth".into())
        })?;
        self.dataset_count += 1;
        self.file_count += m.file_count.unwrap_or(0);
        self.total_bytes += m.total_bytes.unwrap_or(0);
        match m.last_verify_status.as_deref() {
            Some("healthy") => self.statuses.healthy += 1,
            Some("broken") => self.statuses.broken += 1,
            Some("broken_deps") => self.statuses.broken_deps += 1,
            _ => self.statuses.unverified += 1,
        }
        if let Some(t) = m.last_verified_at {
            self.oldest_verified_at = Some(self.oldest_verified_at.map_or(t, |old| old.min(t)));
        } else {
            self.never_verified = true;
        }
        self.latest_created_at = self.latest_created_at.max(m.created_at);
        if members {
            self.members
                .get_or_insert_with(Vec::new)
                .push(id.to_owned());
        }
        if let Some((keys, rest)) = levels.split_first() {
            for key in keys {
                self.groups
                    .entry(key.clone())
                    .or_default()
                    .insert(m, id, rest, members, budget)?;
            }
        }
        Ok(())
    }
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
