//! A metadata-only snapshot shared by the overview, workspace and force graph.
use dsf_core::backend::{BackendAddr, ScopedMetaData};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Clone)]
pub struct Dataset {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub owner: String,
    pub scope: &'static str,
    pub status: &'static str,
    /// Who holds the dataset while it is not free, and since when (Unix seconds).
    pub busy_owner: Option<String>,
    pub busy_since: Option<i64>,
    pub dependencies: Vec<String>,
    pub downstream: usize,
    /// Searched, never sent to a page.
    #[serde(skip)]
    pub extra: dsf_core::merkle::Extra,
    #[serde(skip)]
    pub description_path: std::path::PathBuf,
}

pub struct Registry {
    pub datasets: Vec<Dataset>,
    pub roots: usize,
    pub links: usize,
}

/// The registry as last read, with the stamp it had then. Reading every
/// registration takes longer than everything else a page does, so it is done
/// again only after a registry has been written.
#[derive(Default)]
pub struct Kept(std::sync::Mutex<Option<(Vec<i64>, std::sync::Arc<Registry>)>>);

impl Kept {
    pub fn read(
        &self,
        service: &dsf_core::service::DSFService,
    ) -> Result<std::sync::Arc<Registry>, dsf_core::DsfError> {
        // Held while reading: requests arriving together read the registry once.
        let mut kept = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // The stamp is taken first. A write that lands while the rows are read
        // leaves the older stamp beside them, and the next request reads again.
        let stamp = service.change_stamp()?;
        if let Some((known, registry)) = kept.as_ref()
            && *known == stamp
        {
            return Ok(registry.clone());
        }
        let registry = std::sync::Arc::new(Registry::new(service.list_all_metadata()?));
        *kept = Some((stamp, registry.clone()));
        Ok(registry)
    }
}

impl Registry {
    pub fn new(rows: Vec<ScopedMetaData>) -> Self {
        // StackedBackend lists private entries first. Match query_meta and
        // resolve_local_backend when the same name@tag appears in both layers.
        let mut seen = HashSet::new();
        let mut datasets = Vec::new();
        let mut references = HashMap::new();
        let mut roots = 0;
        let mut links = 0;
        for ScopedMetaData(backend, mut meta) in rows {
            let id = meta.id();
            if !seen.insert(id.clone()) {
                continue;
            }
            meta.dependencies.sort_unstable();
            meta.dependencies.dedup();
            roots += usize::from(meta.dependencies.is_empty());
            links += meta.dependencies.len();
            for dep in &meta.dependencies {
                *references.entry(dep.clone()).or_insert(0) += 1;
            }
            datasets.push(Dataset {
                id,
                name: meta.name,
                tag: meta.tag,
                owner: meta.owner,
                scope: match backend {
                    BackendAddr::Private { .. } => "Private",
                    BackendAddr::Global { .. } => "Global",
                },
                status: meta.busy_status.as_str(),
                busy_owner: meta.busy_owner,
                busy_since: meta.busy_since,
                dependencies: meta.dependencies,
                downstream: 0,
                extra: meta.extra,
                description_path: meta.description_path,
            });
        }
        for dataset in &mut datasets {
            dataset.downstream = references.get(&dataset.id).copied().unwrap_or(0);
        }
        Self {
            datasets,
            roots,
            links,
        }
    }

    /// The datasets an operation holds right now, the most recent first. One
    /// without a start time comes last: nothing says how long it has been held.
    /// How many datasets an operation holds now.
    pub fn held(&self) -> usize {
        self.datasets.iter().filter(|d| d.status != "free").count()
    }

    pub fn active(&self) -> Vec<Dataset> {
        let mut held: Vec<Dataset> = self
            .datasets
            .iter()
            .filter(|d| d.status != "free")
            .cloned()
            .collect();
        held.sort_by(|a, b| {
            b.busy_since
                .cmp(&a.busy_since)
                .then_with(|| a.id.cmp(&b.id))
        });
        held
    }

    /// One page of the datasets that answer the search, and how many do in
    /// all. Every word must match the ID, the owner or, when `text` is given,
    /// the extra metadata or the description. A search that finds nothing is
    /// tried again with a typo allowed per word. Matches by ID or owner come
    /// first, otherwise registry order is kept. `first` leads the list when it
    /// matches, so the dataset that is open stays in view.
    pub fn page(
        &self,
        find: &Find,
        limit: usize,
        text: Option<&crate::search::Snapshot>,
    ) -> (Vec<Dataset>, usize) {
        let kind = |d: &&Dataset| match find.kind.as_str() {
            "root" => d.dependencies.is_empty(),
            "derived" => !d.dependencies.is_empty(),
            _ => true,
        };
        let answer = |query: &crate::search::Query| -> Vec<(u8, &Dataset)> {
            self.datasets
                .iter()
                .filter(kind)
                .filter_map(|d| query.rank(d, text).map(|rank| (rank, d)))
                .collect()
        };
        let query = crate::search::Query::parse(&find.q);
        let mut hits = answer(&query);
        if let (true, false, Some(text)) = (hits.is_empty(), query.is_empty(), text) {
            hits = answer(&query.tolerant(text));
        }
        // Stable: equal ranks stay in registry order.
        hits.sort_by_key(|(rank, d)| (find.first.as_deref() != Some(d.id.as_str()), *rank));
        let total = hits.len();
        let items = hits
            .into_iter()
            .skip(find.offset)
            .take(limit)
            .map(|(_, d)| d.clone())
            .collect();
        (items, total)
    }
}

/// Which datasets a list shows.
#[derive(serde::Deserialize, Default)]
pub struct Find {
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub offset: usize,
    pub first: Option<String>,
    #[serde(default)]
    pub sidebar: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{DatasetList, GraphView, IndexView};
    use askama::Template;
    use dsf_core::backend::GlobalBackendAddr;
    use dsf_core::core::{DataSetBusyStatus, MetaData};

    fn row(name: &str, dependencies: &[&str]) -> ScopedMetaData {
        ScopedMetaData(
            BackendAddr::Private {
                username: "alice".into(),
            },
            MetaData {
                name: name.into(),
                tag: "v1".into(),
                owner: "alice".into(),
                dependencies: dependencies.iter().map(|s| s.to_string()).collect(),
                busy_status: DataSetBusyStatus::Free,
                path: "/private/path".into(),
                hash: "private-hash".into(),
                description_path: Default::default(),
                script_path: Default::default(),
                ..Default::default()
            },
        )
    }

    fn held(name: &str, status: DataSetBusyStatus, since: Option<i64>) -> ScopedMetaData {
        let mut row = row(name, &[]);
        row.1.busy_status = status;
        row.1.busy_owner = Some("bob".into());
        row.1.busy_since = since;
        row
    }

    #[test]
    fn activity_lists_only_held_datasets_newest_first_and_marks_long_holds() {
        use crate::views::{ActivityRows, LONG_HELD_SECS};
        let now = 1_000_000;
        let registry = Registry::new(vec![
            row("free", &[]),
            held(
                "old",
                DataSetBusyStatus::Modifying,
                Some(now - LONG_HELD_SECS - 1),
            ),
            held("undated", DataSetBusyStatus::Deleting, None),
            held("new", DataSetBusyStatus::Reading, Some(now - 5)),
            held(
                "edge",
                DataSetBusyStatus::Creating,
                Some(now - LONG_HELD_SECS),
            ),
        ]);
        let rows = ActivityRows::new(&registry, now);
        let seen: Vec<_> = rows
            .items
            .iter()
            .map(|item| (item.dataset.name.as_str(), item.long))
            .collect();
        assert_eq!(
            seen,
            [
                ("new", false),
                ("edge", false),
                ("old", true),
                ("undated", false)
            ]
        );
        let page = rows.render().unwrap();
        assert!(page.contains(r#"data-count="4""#));
        assert!(page.contains(r#"class="busy reading""#));
        assert!(page.contains("bob"));
        assert!(!page.contains("free@v1"));

        let idle = ActivityRows::new(&Registry::new(vec![row("free", &[])]), now);
        let page = idle.render().unwrap();
        assert!(page.contains(r#"data-count="0""#));
        assert!(page.contains("Nothing is running"));
    }

    #[test]
    fn a_held_dataset_carries_a_marker_in_the_overview_and_the_sidebar() {
        let registry = Registry::new(vec![
            row("free", &[]),
            held("busy", DataSetBusyStatus::Modifying, Some(42)),
        ]);
        for sidebar in [false, true] {
            let find = Find {
                sidebar,
                ..Default::default()
            };
            let list = DatasetList::new(&registry, &find, None).render().unwrap();
            assert_eq!(list.matches(r#"class="busy "#).count(), 1, "{list}");
            assert!(list.contains(r#"class="busy modifying" data-since="42""#));
            assert!(list.contains("held by bob"));
        }
    }

    #[test]
    fn counts_distinct_direct_edges_and_includes_isolated_datasets() {
        let registry = Registry::new(vec![
            row("a", &[]),
            row("b", &["a@v1", "a@v1"]),
            row("c", &["a@v1", "b@v1"]),
            row("isolated", &[]),
        ]);
        assert_eq!((registry.roots, registry.links), (2, 3));
        let downstream: Vec<_> = registry.datasets.iter().map(|d| d.downstream).collect();
        assert_eq!(downstream, [2, 1, 0, 0]);
        assert_eq!(registry.datasets[1].dependencies, ["a@v1"]);
    }

    #[test]
    fn private_metadata_shadows_global_but_retains_unresolved_dependencies() {
        let mut global = row("a", &[]);
        global.0 = BackendAddr::Global {
            addr: GlobalBackendAddr::Sqlite {
                config_path: Default::default(),
            },
        };
        let registry = Registry::new(vec![row("a", &["missing@v1"]), global]);
        assert_eq!(registry.datasets.len(), 1);
        assert_eq!(registry.datasets[0].scope, "Private");
        assert_eq!(registry.datasets[0].dependencies, ["missing@v1"]);
        assert_eq!((registry.roots, registry.links), (0, 1));
    }

    #[test]
    fn empty_registry_renders_an_empty_state_on_both_pages() {
        let index = IndexView::new(Registry::new(vec![])).render().unwrap();
        let graph = GraphView {
            held: 0,
            dataset_count: 0,
            links: 0,
            limit: 300,
        }
        .render()
        .unwrap();
        for page in [index, graph] {
            assert!(page.contains("No datasets registered"));
        }
    }

    #[test]
    fn escapes_names_in_html_and_links_and_keeps_paths_out_of_pages() {
        let registry = Registry::new(vec![row("a&b #+<test>", &[])]);
        let graph = serde_json::to_string(&crate::graph::plain(&registry, None, 300)).unwrap();
        let index = IndexView::new(registry).render().unwrap();
        assert!(index.contains("id=a%26b%20%23%2B%3Ctest%3E%40v1"));
        assert!(!index.contains("<test>"));
        for page in [index, graph] {
            assert!(!page.contains("/private/path"));
            assert!(!page.contains("private-hash"));
        }
    }

    #[test]
    fn a_page_holds_a_bounded_slice_and_search_reaches_every_dataset() {
        let names: Vec<String> = (0..500).map(|i| format!("set{i:03}")).collect();
        let mut rows: Vec<_> = names.iter().map(|n| row(n, &[])).collect();
        rows.push(row("derived", &["set000@v1"]));
        let registry = Registry::new(rows);

        let find = |q: &str, kind: &str, offset, first: Option<&str>| Find {
            q: q.into(),
            kind: kind.into(),
            offset,
            first: first.map(Into::into),
            sidebar: false,
        };
        let ids = |f: Find| {
            let (items, total) = registry.page(&f, 60, None);
            (items.into_iter().map(|d| d.id).collect::<Vec<_>>(), total)
        };
        let (first_page, total) = ids(find("", "", 0, None));
        assert_eq!((first_page.len(), total), (60, 501));
        assert_eq!(first_page[0], "set000@v1");
        // Pages follow each other without overlap, also when one dataset leads.
        let (lead, _) = ids(find("", "", 0, Some("set499@v1")));
        let (next, _) = ids(find("", "", 60, Some("set499@v1")));
        assert_eq!(
            (lead[0].as_str(), lead[59].as_str()),
            ("set499@v1", "set058@v1")
        );
        assert_eq!(next[0], "set059@v1");
        let (last, _) = ids(find("", "", 480, Some("set499@v1")));
        assert_eq!(last.len(), 21);
        assert!(!last.contains(&"set499@v1".to_string()));

        assert_eq!(ids(find("SET49", "", 0, None)).1, 10);
        assert_eq!(
            ids(find("alice", "derived", 0, None)),
            (vec!["derived@v1".into()], 1)
        );
        assert_eq!(ids(find("", "root", 0, None)).1, 500);
        assert_eq!(ids(find("nothing", "", 0, None)), (vec![], 0));

        // The overview carries one page, however large the registry is.
        let page = IndexView::new(Registry::new(names.iter().map(|n| row(n, &[])).collect()))
            .render()
            .unwrap();
        assert_eq!(page.matches("class=\"dataset-card\"").count(), 60);
        assert!(page.contains("data-total=\"500\""));
        let more = DatasetList::new(&registry, &find("", "", 480, None), None)
            .render()
            .unwrap();
        assert!(!more.contains("data-next"));
    }
}
