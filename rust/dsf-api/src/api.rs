use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]

pub struct IdQuery {
    pub id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct MetaDetailDto {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub hash: String,
    pub path: String,
    pub description_path: String,
    pub script_path: String,
    pub owner: String,
    pub dependencies: Vec<String>,

    pub busy_status: String,
    pub extra: serde_json::Value,
    pub merkle_version: u32,
    #[serde(default)]
    pub sha256_enabled: bool,
    pub file_count: Option<u64>,
    pub total_bytes: Option<u64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub script_hash: Option<String>,
    pub script_commit: Option<String>,
    pub last_verified_at: Option<i64>,
    pub last_verify_status: Option<String>,
    pub last_verify_mode: Option<String>,
    pub busy_owner: Option<String>,
    pub busy_since: Option<i64>,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ReferrerDto {
    pub backend_name: String,
    pub referrer_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct GraphQuery {
    pub root_id: String,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct DatasetMetaDto {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub owner: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WebGraphNode {
    pub last_verified_at: Option<i64>,
    pub last_verify_mode: Option<String>,
    pub busy_status: String,
    pub id: String,
    pub status: String,
    pub owner: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WebGraphEdge {
    pub source: String,
    pub target: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WebGraphResponse {
    pub nodes: Vec<WebGraphNode>,
    pub edges: Vec<WebGraphEdge>,
}
