//! What the dependency graph page draws. A registry of any size stays readable
//! because a saved view can stand in for its datasets: each group of the view is
//! one node, and the dependencies between their members are summed.
use crate::registry::{Dataset, Registry};
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use dsf_core::{
    service::DSFService,
    view::{Group, Selection, path},
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Nodes one graph shows at most.
pub const NODE_LIMIT: usize = 300;
/// Stands for every dataset outside the part of the registry being shown.
const OUTSIDE: &str = "outside";

#[derive(Serialize, Default)]
pub struct Node {
    pub id: String,
    /// The group's own name, or a dataset's name without the tag.
    pub label: String,
    /// `root`, `derived` and `broken` are datasets; `group` and `outside` stand
    /// for many.
    pub kind: &'static str,
    pub datasets: u64,
    pub bytes: u64,
    /// Dependencies between two members of the same group.
    pub internal: u64,
    /// `owner · scope · status` of a dataset.
    pub about: Option<String>,
}
#[derive(Serialize, PartialEq, Debug)]
pub struct Edge {
    pub from: String,
    pub to: String,
    /// Dependencies this edge stands for.
    pub count: u64,
}
#[derive(Serialize, Default)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Groups or datasets left out because the graph would exceed the limit.
    pub hidden: usize,
}

fn edges(counts: BTreeMap<(String, String), u64>) -> Vec<Edge> {
    counts
        .into_iter()
        .map(|((from, to), count)| Edge { from, to, count })
        .collect()
}
fn outside() -> Node {
    Node {
        id: OUTSIDE.into(),
        label: "Other datasets".into(),
        kind: "outside",
        ..Default::default()
    }
}

/// One node per dataset: all of them, or only `only`. A dependency that is not
/// registered appears as a broken node; one that leads out of `only` ends at a
/// single node for everything else.
pub fn plain(registry: &Registry, only: Option<&[String]>, limit: usize) -> Graph {
    let wanted: Option<HashSet<&str>> = only.map(|ids| ids.iter().map(String::as_str).collect());
    let inside = |id: &str| wanted.as_ref().is_none_or(|w| w.contains(id));
    let known: HashSet<&str> = registry.datasets.iter().map(|d| d.id.as_str()).collect();
    let mut shown: Vec<&Dataset> = registry.datasets.iter().filter(|d| inside(&d.id)).collect();
    let hidden = shown.len().saturating_sub(limit);
    if hidden > 0 {
        // Keep the datasets that carry the most dependencies.
        shown.sort_by_key(|d| std::cmp::Reverse(d.dependencies.len() + d.downstream));
        shown.truncate(limit);
    }
    let drawn: HashSet<&str> = shown.iter().map(|d| d.id.as_str()).collect();
    let mut counts = BTreeMap::new();
    let mut missing = Vec::new();
    let mut link = |from: &str, to: &str| {
        *counts.entry((from.to_owned(), to.to_owned())).or_insert(0) += 1;
    };
    for d in &registry.datasets {
        let here = drawn.contains(d.id.as_str());
        for dep in &d.dependencies {
            match (drawn.contains(dep.as_str()), here) {
                (true, true) => link(dep, &d.id),
                (true, false) if !inside(&d.id) => link(dep, OUTSIDE),
                (false, true) if !known.contains(dep.as_str()) => {
                    if !missing.contains(dep) {
                        missing.push(dep.clone());
                    }
                    link(dep, &d.id)
                }
                (false, true) if !inside(dep) => link(OUTSIDE, &d.id),
                _ => {}
            }
        }
    }
    let mut nodes: Vec<Node> = shown
        .iter()
        .map(|d| Node {
            id: d.id.clone(),
            label: d.name.clone(),
            kind: if d.dependencies.is_empty() {
                "root"
            } else {
                "derived"
            },
            datasets: 1,
            about: Some(format!("{} · {} · {}", d.owner, d.scope, d.status)),
            ..Default::default()
        })
        .collect();
    nodes.extend(missing.into_iter().map(|id| Node {
        label: id.clone(),
        id,
        kind: "broken",
        ..Default::default()
    }));
    if counts.keys().any(|(a, b)| a == OUTSIDE || b == OUTSIDE) {
        nodes.push(outside());
    }
    Graph {
        nodes,
        edges: edges(counts),
        hidden,
    }
}

/// One node per subgroup of `group`, which was loaded one level deep with its
/// members. The last level of a view has no subgroups and shows its datasets.
pub fn grouped(registry: &Registry, group: &Group, limit: usize) -> Graph {
    if group.groups.is_empty() {
        return plain(
            registry,
            Some(group.members.as_deref().unwrap_or(&[])),
            limit,
        );
    }
    let mut shown: Vec<(&String, &Group)> = group.groups.iter().collect();
    let hidden = shown.len().saturating_sub(limit);
    if hidden > 0 {
        shown.sort_by_key(|(_, g)| std::cmp::Reverse(g.dataset_count));
        shown.truncate(limit);
    }
    // A dataset belongs to several groups when the view explodes a list.
    let mut groups_of: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, (_, g)) in shown.iter().enumerate() {
        for id in g.members.iter().flatten() {
            groups_of.entry(id).or_default().push(i);
        }
    }
    let id_of = |i: usize| format!("group:{}", shown[i].0);
    let known: HashSet<&str> = registry.datasets.iter().map(|d| d.id.as_str()).collect();
    let mut internal = vec![0u64; shown.len()];
    let mut counts = BTreeMap::new();
    for d in &registry.datasets {
        let to = groups_of.get(d.id.as_str());
        for dep in &d.dependencies {
            match (groups_of.get(dep.as_str()), to) {
                (None, None) => {}
                (Some(from), None) => {
                    for &a in from {
                        *counts.entry((id_of(a), OUTSIDE.to_owned())).or_insert(0) += 1;
                    }
                }
                // An unregistered dependency shows as broken among the datasets.
                (None, Some(_)) if !known.contains(dep.as_str()) => {}
                (None, Some(to)) => {
                    for &b in to {
                        *counts.entry((OUTSIDE.to_owned(), id_of(b))).or_insert(0) += 1;
                    }
                }
                (Some(from), Some(to)) => {
                    for &a in from {
                        for &b in to {
                            if a == b {
                                internal[a] += 1;
                            } else {
                                *counts.entry((id_of(a), id_of(b))).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut nodes: Vec<Node> = shown
        .iter()
        .enumerate()
        .map(|(i, (key, g))| Node {
            id: id_of(i),
            label: (*key).clone(),
            kind: "group",
            datasets: g.dataset_count,
            bytes: g.total_bytes,
            internal: internal[i],
            about: None,
        })
        .collect();
    if !counts.is_empty() && counts.keys().any(|(a, b)| a == OUTSIDE || b == OUTSIDE) {
        nodes.push(outside());
    }
    Graph {
        nodes,
        edges: edges(counts),
        hidden,
    }
}

#[derive(serde::Deserialize)]
pub struct GraphQuery {
    /// A saved view to group by. Without one every dataset is a node.
    view: Option<String>,
    #[serde(default)]
    global: bool,
    at: Option<String>,
}
type Error = (StatusCode, &'static str);

pub async fn show(
    axum::Extension(kept): axum::Extension<Arc<crate::registry::Kept>>,
    State(s): State<Arc<DSFService>>,
    Query(q): Query<GraphQuery>,
) -> Result<Json<Graph>, Error> {
    tokio::task::spawn_blocking(move || {
        let registry = crate::web_wrapper::registry(&s, &kept)?;
        let Some(view) = q.view.filter(|v| !v.is_empty()) else {
            return Ok(plain(&registry, None, NODE_LIMIT));
        };
        let selection = Selection {
            at: &path(q.at.as_deref()),
            depth: Some(1),
            members: true,
        };
        let group = s
            .view_show(&view, q.global, selection)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => (StatusCode::NOT_FOUND, "View not found"),
                std::io::ErrorKind::InvalidInput => {
                    (StatusCode::BAD_REQUEST, "Invalid view or group path")
                }
                _ => {
                    log::error!("Graph of view {view}: {e}");
                    (StatusCode::INTERNAL_SERVER_ERROR, "Could not load the view")
                }
            })?;
        Ok(grouped(&registry, &group, NODE_LIMIT))
    })
    .await
    .map_err(|e| {
        log::error!("Graph: {e}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the graph",
        )
    })?
    .map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsf_core::backend::{BackendAddr, ScopedMetaData};
    use dsf_core::core::MetaData;

    fn registry(rows: &[(&str, &[&str])]) -> Registry {
        Registry::new(
            rows.iter()
                .map(|(name, deps)| {
                    ScopedMetaData(
                        BackendAddr::Private {
                            username: "alice".into(),
                        },
                        MetaData {
                            name: (*name).into(),
                            tag: "v1".into(),
                            owner: "alice".into(),
                            dependencies: deps.iter().map(|d| format!("{d}@v1")).collect(),
                            ..Default::default()
                        },
                    )
                })
                .collect(),
        )
    }
    fn group(children: &[(&str, &[&str])]) -> Group {
        let mut top = Group::default();
        for (key, members) in children {
            let child = Group {
                dataset_count: members.len() as u64,
                members: Some(members.iter().map(|m| format!("{m}@v1")).collect()),
                ..Default::default()
            };
            top.groups.insert((*key).into(), child);
        }
        top
    }
    fn summary(g: &Graph) -> (Vec<String>, Vec<(String, String, u64)>) {
        (
            g.nodes
                .iter()
                .map(|n| format!("{}:{}", n.kind, n.id))
                .collect(),
            g.edges
                .iter()
                .map(|e| (e.from.clone(), e.to.clone(), e.count))
                .collect(),
        )
    }
    fn edge(from: &str, to: &str, count: u64) -> (String, String, u64) {
        (from.into(), to.into(), count)
    }

    const ROWS: &[(&str, &[&str])] = &[
        ("raw1", &[]),
        ("raw2", &[]),
        ("clean1", &["raw1"]),
        ("clean2", &["raw1", "raw2"]),
        ("report", &["clean1", "clean2", "gone"]),
    ];

    #[test]
    fn every_dataset_is_a_node_and_an_unregistered_dependency_is_broken() {
        let (nodes, edges) = summary(&plain(&registry(ROWS), None, 300));
        assert_eq!(
            nodes,
            [
                "root:raw1@v1",
                "root:raw2@v1",
                "derived:clean1@v1",
                "derived:clean2@v1",
                "derived:report@v1",
                "broken:gone@v1"
            ]
        );
        assert_eq!(edges.len(), 6);
        assert!(edges.contains(&edge("gone@v1", "report@v1", 1)));
    }

    #[test]
    fn groups_replace_their_members_and_sum_the_dependencies_between_them() {
        let top = group(&[("raw", &["raw1", "raw2"]), ("clean", &["clean1", "clean2"])]);
        let graph = grouped(&registry(ROWS), &top, 300);
        let (nodes, edges) = summary(&graph);
        assert_eq!(
            nodes,
            ["group:group:clean", "group:group:raw", "outside:outside"]
        );
        // Three dependencies lead from raw to clean; the report is in no group.
        assert_eq!(
            edges,
            [
                edge("group:clean", "outside", 2),
                edge("group:raw", "group:clean", 3)
            ]
        );
        assert_eq!(graph.nodes[0].datasets, 2);

        // Dependencies inside one group are counted on it, not drawn.
        let one = group(&[("all", &["raw1", "raw2", "clean1", "clean2", "report"])]);
        let graph = grouped(&registry(ROWS), &one, 300);
        assert_eq!((graph.nodes.len(), graph.edges.len()), (1, 0));
        assert_eq!(graph.nodes[0].internal, 5);
    }

    #[test]
    fn the_last_level_shows_its_datasets_and_what_they_connect_to_elsewhere() {
        let leaf = Group {
            members: Some(vec!["clean1@v1".into(), "clean2@v1".into()]),
            ..Default::default()
        };
        let (nodes, edges) = summary(&grouped(&registry(ROWS), &leaf, 300));
        assert_eq!(
            nodes,
            ["derived:clean1@v1", "derived:clean2@v1", "outside:outside"]
        );
        assert_eq!(
            edges,
            [
                edge("clean1@v1", "outside", 1),
                edge("clean2@v1", "outside", 1),
                edge("outside", "clean1@v1", 1),
                edge("outside", "clean2@v1", 2),
            ]
        );
    }

    #[test]
    fn a_graph_never_exceeds_the_limit_and_says_what_it_left_out() {
        let names: Vec<String> = (0..50).map(|i| format!("d{i:02}")).collect();
        let mut rows: Vec<(&str, &[&str])> = names.iter().map(|n| (n.as_str(), &[][..])).collect();
        rows.push(("hub", &["d00", "d01"]));
        let registry = registry(&rows);
        let graph = plain(&registry, None, 10);
        assert_eq!((graph.nodes.len(), graph.hidden), (10, 41));
        // The connected datasets are the ones kept.
        let ids: Vec<_> = graph.nodes.iter().take(3).map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["hub@v1", "d00@v1", "d01@v1"]);
        assert_eq!(graph.edges.len(), 2);

        let children: Vec<(&str, &[&str])> = names.iter().map(|n| (n.as_str(), &[][..])).collect();
        let graph = grouped(&registry, &group(&children), 10);
        assert_eq!((graph.nodes.len(), graph.hidden), (10, 40));
    }
}
