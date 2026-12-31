//! What a saved view shows: the datasets and files it selects, their totals, and
//! the same totals level by level along the grouping keys.
//!
//! Only the steps before the first aggregation count, because afterwards rows no
//! longer belong to datasets. `unique` is skipped there: members are counted once
//! anyway, and the dataset of a row stays known even if `select` dropped its ID.
use super::{Plan, Source, Step, at_step, compile::Compiler, exec::Session, invalid, memory};
use crate::{
    backend::BackendResult as Result,
    view::{Coverage, Group, StatusCounts},
};
use rusqlite::{params, params_from_iter, types::Value as Param};
use serde::Serialize;

/// Group name of rows without a value for the key.
const UNSET: &str = "(未设置)";
const MAX_MEMBERSHIPS: i64 = 2_000_000;

#[derive(Serialize, Debug)]
pub struct FileRecord {
    pub dataset_id: String,
    pub registry: String,
    pub rel_path: String,
    pub path: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub extra: serde_json::Value,
}
/// One page of the files selected by a view, ordered by dataset and path.
#[derive(Serialize, Debug)]
pub struct FilePage {
    pub total: u64,
    pub files: Vec<FileRecord>,
}

impl Session {
    /// Store one row per dataset (or file) and group path in the temporary table
    /// `m`, limited to the groups below `at`. Returns the number of keys.
    fn members(&self, plan: &Plan, at: &[String]) -> Result<usize> {
        // Reject mistakes anywhere in the plan, also after the aggregation.
        plan.verify()?;
        let mut c = Compiler::new(plan.source);
        let grouping = plan.grouping();
        let end = grouping.map_or(plan.steps.len(), |g| g.0);
        for (i, step) in plan.steps[..end].iter().enumerate() {
            if *step != Step::Unique {
                c.step(step).map_err(|e| at_step(i, step, e))?;
            }
        }
        let mut items = Vec::new();
        let mut wheres = Vec::new();
        let keys = grouping.map_or(&[][..], |g| &g.1.keys.0);
        if at.len() > keys.len() {
            return invalid("group path is deeper than the view");
        }
        for (i, (_, key)) in keys.iter().enumerate() {
            let label = format!("coalesce({},'{UNSET}')", c.label(key)?);
            if let Some(wanted) = at.get(i) {
                let p = c.bind(Param::Text(wanted.clone()));
                wheres.push(format!("{label}={p}"));
            }
            items.push(format!("{label} AS k{i}"));
        }
        let prefix = match plan.source {
            Source::Datasets => "",
            Source::Files => {
                items.push(format!("{} AS rel", c.keep("rel_path")));
                items.push(format!("{} AS bytes", c.keep("size")));
                "dataset."
            }
        };
        let mut wanted = vec![
            ("id", "id"),
            ("registry", "registry"),
            ("status", "status"),
            ("last_verified_at", "verified"),
            ("created_at", "created"),
        ];
        if plan.source == Source::Datasets {
            wanted.extend([("file_count", "files"), ("total_bytes", "bytes")]);
        } else {
            self.warn_without_files()?;
        }
        for (name, label) in wanted {
            items.push(format!("{} AS {label}", c.keep(&format!("{prefix}{name}"))));
        }
        let filter = if wheres.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", wheres.join(" AND "))
        };
        let sql = c.with(self.databases(), |from| {
            format!(
                "SELECT DISTINCT {} FROM {from}{filter} LIMIT {}",
                items.join(","),
                MAX_MEMBERSHIPS + 1
            )
        });
        let db = self.connection();
        db.execute_batch("PRAGMA temp_store=MEMORY; DROP TABLE IF EXISTS temp.m")?;
        db.execute(
            &format!("CREATE TEMP TABLE m AS {sql}"),
            params_from_iter(c.params()),
        )?;
        let n: i64 = db.query_row("SELECT count(*) FROM m", [], |r| r.get(0))?;
        if n > MAX_MEMBERSHIPS {
            return invalid("too many group memberships; narrow the view");
        }
        if n == 0 && !at.is_empty() {
            return invalid("unknown group path");
        }
        Ok(keys.len())
    }

    pub(crate) fn coverage(&self, plan: &Plan) -> Result<Coverage> {
        self.members(plan, &[])?;
        let c = self.connection();
        let count = |sql: &str| c.query_row(sql, [UNSET], |r| r.get::<_, i64>(0));
        let mut missing = std::collections::BTreeMap::new();
        for (i, key) in plan.keys().into_iter().enumerate() {
            let n = count(&format!("SELECT count(DISTINCT id) FROM m WHERE k{i}=?"))?;
            missing.insert(key, n as usize);
        }
        Ok(Coverage {
            dataset_count: count("SELECT count(DISTINCT id) FROM m WHERE ? IS NOT NULL")? as usize,
            missing,
        })
    }

    /// Totals of the group at `at` and of `depth` levels below it. A dataset counts
    /// once in every total, however many rows or subgroups it appears in.
    pub(crate) fn panel(
        &self,
        plan: &Plan,
        at: &[String],
        depth: Option<usize>,
        members: bool,
    ) -> Result<Group> {
        let keys = self.members(plan, at)?;
        let depth = depth.unwrap_or(keys).min(keys - at.len());
        let mut root = Group::default();
        let columns = match plan.source {
            Source::Datasets => "id,files,bytes,status,verified,created",
            Source::Files => "id,rel,bytes,status,verified,created",
        };
        // From the deepest level upwards: each level is derived from the one below
        // it, which is never larger than the full list of memberships.
        let mut below = "m".to_owned();
        for level in (0..=depth).rev() {
            let k: String = (at.len()..at.len() + level)
                .map(|i| format!("k{i},"))
                .collect();
            // The memberships themselves are the level of the last key.
            let table = if at.len() + level == keys {
                below.clone()
            } else {
                let table = format!("level{level}");
                self.connection().execute_batch(&format!(
                    "DROP TABLE IF EXISTS temp.{table};
                     CREATE TEMP TABLE {table} AS SELECT DISTINCT {k}{columns} FROM {below}"
                ))?;
                table
            };
            let once = match plan.source {
                Source::Datasets => table.clone(),
                Source::Files => format!(
                    "(SELECT {k}id,count(*) AS files,sum(bytes) AS bytes,status,verified,created
                      FROM {table} GROUP BY {k}id)"
                ),
            };
            let group = if level == 0 {
                String::new()
            } else {
                format!("GROUP BY {}", k.trim_end_matches(','))
            };
            let mut stmt = self.connection().prepare(&format!(
                "SELECT {k}count(*),coalesce(sum(files),0),coalesce(sum(bytes),0),
                 coalesce(sum(status='healthy'),0),coalesce(sum(status='broken'),0),
                 coalesce(sum(status='broken_deps'),0),
                 min(verified),coalesce(sum(verified IS NULL),0),max(created)
                 FROM {once} {group}"
            ))?;
            let mut rows = stmt.query([])?;
            while let Some(r) = rows.next()? {
                let node = root.descend(r, level)?;
                let n = |i: usize| r.get::<_, u64>(level + i);
                let total = n(0)?;
                let (healthy, broken, broken_deps) = (n(3)?, n(4)?, n(5)?);
                *node = Group {
                    dataset_count: total,
                    file_count: n(1)?,
                    total_bytes: n(2)?,
                    statuses: StatusCounts {
                        healthy,
                        broken,
                        broken_deps,
                        unverified: total - healthy - broken - broken_deps,
                    },
                    oldest_verified_at: r.get(level + 6)?,
                    never_verified: n(7)? != 0,
                    latest_created_at: r.get(level + 8)?,
                    members: members.then(Vec::new),
                    // Deeper levels were filled in first.
                    groups: std::mem::take(&mut node.groups),
                };
            }
            if members {
                let mut stmt = self
                    .connection()
                    .prepare(&format!("SELECT DISTINCT {k}id FROM {table} ORDER BY id"))?;
                let mut rows = stmt.query([])?;
                while let Some(r) = rows.next()? {
                    let node = root.descend(r, level)?;
                    node.members.get_or_insert_default().push(r.get(level)?);
                }
            }
            below = table;
        }
        Ok(root)
    }

    /// Files selected by the view: its own rows, or every file of its datasets.
    pub(crate) fn files(
        &self,
        plan: &Plan,
        at: &[String],
        search: &str,
        offset: u64,
        limit: u64,
    ) -> Result<FilePage> {
        self.members(plan, at)?;
        let (ids, same) = match plan.source {
            Source::Datasets => ("id,registry", ""),
            Source::Files => ("id,registry,rel", " AND f.rel_path=CAST(x.rel AS BLOB)"),
        };
        let branches: Vec<_> = self
            .databases()
            .iter()
            .map(|(db, label)| {
                format!(
                    "SELECT x.id,x.registry,CAST(f.rel_path AS TEXT) AS rel,d.path,f.size,f.sha256,f.extra_json
                     FROM (SELECT DISTINCT {ids} FROM m WHERE registry='{label}') x
                     JOIN {db}.datasets d ON d.id=x.id
                     JOIN {db}.files f ON f.dataset_id=x.id{same}
                     WHERE f.entry_type<>1 AND f.link_dir=0
                       AND (?1='' OR instr(lower(x.id||'/'||CAST(f.rel_path AS TEXT)),lower(?1))>0)"
                )
            })
            .collect();
        let all = branches.join(" UNION ALL ");
        let c = self.connection();
        let total = c.query_row(&format!("SELECT count(*) FROM ({all})"), [search], |r| {
            r.get(0)
        })?;
        let mut stmt = c.prepare(&format!("{all} ORDER BY 1,3 LIMIT ?2 OFFSET ?3"))?;
        let mut rows = stmt.query(params![search, limit, offset])?;
        let mut files = Vec::new();
        while let Some(r) = rows.next()? {
            let text = |i| Ok::<_, rusqlite::Error>(memory::cell(r.get_ref(i)?).to_string());
            let (rel_path, root) = (text(2)?, text(3)?);
            files.push(FileRecord {
                dataset_id: r.get(0)?,
                registry: r.get(1)?,
                path: if matches!(rel_path.as_str(), "" | ".") {
                    root
                } else {
                    format!("{}/{rel_path}", root.trim_end_matches('/'))
                },
                rel_path,
                size: r.get(4)?,
                sha256: r
                    .get::<_, Option<[u8; 32]>>(5)?
                    .map(crate::utils::hashres_to_hex),
                extra: r
                    .get::<_, Option<String>>(6)?
                    .map(|s| serde_json::from_str(&s))
                    .transpose()?
                    .unwrap_or_else(|| serde_json::json!({})),
            });
        }
        Ok(FilePage { total, files })
    }
}
impl Group {
    fn descend(&mut self, r: &rusqlite::Row<'_>, level: usize) -> Result<&mut Self> {
        let mut node = self;
        for i in 0..level {
            node = node.groups.entry(r.get(i)?).or_default();
        }
        Ok(node)
    }
}
