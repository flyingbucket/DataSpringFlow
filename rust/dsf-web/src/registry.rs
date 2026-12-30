//! A metadata-only snapshot shared by the overview, workspace and force graph.
use dsf_core::backend::{BackendAddr, ScopedMetaData};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Serialize)]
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::views::{GraphView, IndexView};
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
                merkle_tree_path: Default::default(),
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
        let index = IndexView {
            registry: Registry::new(vec![]),
        }
        .render()
        .unwrap();
        let graph = GraphView {
            datasets_json: "[]".into(),
            dataset_count: 0,
            links: 0,
        }
        .render()
        .unwrap();
        for page in [index, graph] {
            assert!(page.contains("No datasets registered"));
        }
    }

    #[test]
    fn escapes_names_in_html_and_links_and_keeps_paths_out_of_graph() {
        let registry = Registry::new(vec![row("a&b #+<test>", &[])]);
        let json = serde_json::to_string(&registry.datasets).unwrap();
        let graph = GraphView {
            datasets_json: json,
            dataset_count: 1,
            links: 0,
        }
        .render()
        .unwrap();
        let index = IndexView { registry }.render().unwrap();
        assert!(index.contains("id=a%26b%20%23%2B%3Ctest%3E%40v1"));
        for page in [index, graph] {
            assert!(!page.contains("<test>"));
            assert!(!page.contains("/private/path"));
            assert!(!page.contains("private-hash"));
        }
    }
}
