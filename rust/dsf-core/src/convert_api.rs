use crate::core::MetaData;
use crate::dag::DatasetGraph;
use dsf_api::{MetaDetailDto, WebGraphEdge, WebGraphNode, WebGraphResponse};

impl From<MetaData> for MetaDetailDto {
    fn from(meta: MetaData) -> Self {
        let id = format!("{}@{}", meta.name, meta.tag);

        let busy_status = meta.busy_status.as_str().to_string();

        Self {
            id,
            name: meta.name,
            tag: meta.tag,
            hash: meta.hash,
            path: meta.path.to_string_lossy().into_owned(),
            description_path: meta.description_path.to_string_lossy().into_owned(),
            script_path: meta.script_path.to_string_lossy().into_owned(),
            owner: meta.owner,
            dependencies: meta.dependencies,
            busy_status,
            extra: serde_json::Value::Object(meta.extra),
            merkle_version: meta.merkle_version,
            sha256_enabled: meta.sha256_enabled,
            file_count: meta.file_count,
            total_bytes: meta.total_bytes,
            created_at: meta.created_at,
            updated_at: meta.updated_at,
            script_hash: meta.script_hash,
            script_commit: meta.script_commit,
            last_verified_at: meta.last_verified_at,
            last_verify_status: meta.last_verify_status,
            last_verify_mode: meta.last_verify_mode,
            busy_owner: meta.busy_owner,
            busy_since: meta.busy_since,
        }
    }
}

impl From<DatasetGraph> for WebGraphResponse {
    fn from(value: DatasetGraph) -> Self {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();

        for (id, dataset) in &value.datasets {
            nodes.push(WebGraphNode {
                last_verified_at: dataset.metadata.last_verified_at,
                last_verify_mode: dataset.metadata.last_verify_mode.clone(),
                busy_status: dataset.metadata.busy_status.to_string(),
                id: id.clone(),
                status: dataset.detailed_status.status.to_string(),
                owner: Some(dataset.metadata.owner.clone()),
            });
        }

        for (node_id, deps) in &value.adj_list {
            for dep_id in deps {
                edges.push(WebGraphEdge {
                    // 表示 node_id 依赖于 dep_id
                    source: node_id.clone(),
                    target: dep_id.clone(),
                });
            }
        }

        WebGraphResponse { nodes, edges }
    }
}
