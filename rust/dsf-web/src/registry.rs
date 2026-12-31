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
    pub dependencies: Vec<String>,
    pub downstream: usize,
}

pub struct Registry {
    pub datasets: Vec<Dataset>,
    pub roots: usize,
    pub links: usize,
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
                dependencies: meta.dependencies,
                downstream: 0,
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

    /// One page of the datasets whose ID or owner contains `term`, in registry
    /// order, and how many match in all. `first` leads the list when it matches,
    /// so the dataset that is open stays in view.
    pub fn page(&self, find: &Find, limit: usize) -> (Vec<Dataset>, usize) {
        let term = find.q.trim().to_lowercase();
        let matches = |d: &&Dataset| {
            (term.is_empty()
                || d.id.to_lowercase().contains(&term)
                || d.owner.to_lowercase().contains(&term))
                && match find.kind.as_str() {
                    "root" => d.dependencies.is_empty(),
                    "derived" => !d.dependencies.is_empty(),
                    _ => true,
                }
        };
        let total = self.datasets.iter().filter(matches).count();
        let lead = self
            .datasets
            .iter()
            .filter(|d| find.first.as_deref() == Some(d.id.as_str()))
            .filter(matches);
        let rest = self
            .datasets
            .iter()
            .filter(|d| find.first.as_deref() != Some(d.id.as_str()))
            .filter(matches);
        let items = lead
            .chain(rest)
            .skip(find.offset)
            .take(limit)
            .cloned()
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
            let (items, total) = registry.page(&f, 60);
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
        let more = DatasetList::new(&registry, &find("", "", 480, None))
            .render()
            .unwrap();
        assert!(!more.contains("data-next"));
    }
}
