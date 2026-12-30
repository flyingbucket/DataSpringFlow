use axum::{
    Json, Router,
    extract::{Query, State},
    http::{StatusCode, Uri, header},
    response::IntoResponse,
    routing::{get, post},
};
use rust_embed::RustEmbed;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use dsf_api::{
    DatasetMetaDto, GraphQuery, IdQuery, MetaDetailDto, ReferrerDto, api::WebGraphResponse,
};
use dsf_core::service::DSFService;

use crate::description;
use crate::registry::Registry;
use crate::views::{DatasetWorkspaceView, DetailedPanelView, GraphView, IndexView, ReferrersView};

#[derive(RustEmbed)]
#[folder = "assets"]
struct FrontendAssets;

// 静态资源文件处理器：提供 assets 下的 js, css 物理文件
async fn static_handler(uri: Uri) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');
    match FrontendAssets::get(path) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            (
                [(header::CONTENT_TYPE, mime.as_ref())],
                content.data.into_owned(),
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "Static Asset Not Found").into_response(),
    }
}

pub async fn run_server(service: DSFService, host: IpAddr, port: u16) -> anyhow::Result<()> {
    let shared_service = Arc::new(service);

    let app = Router::new()
        .route("/", get(index_ui_handler))
        .route("/graph", get(graph_ui_handler))
        .route("/workspace", get(workspace_ui_handler))
        .route("/ui/panel", get(detailed_panel_ui_handler))
        .route("/ui/referrers", get(referrers_ui_handler))
        // ==== 核心 API 路由（保持不变） ====
        .route("/api/metadata", get(list_all_metadata_handler))
        .route("/api/dependencies", get(dependency_graph_handler))
        .route("/api/verify", post(verify_handler))
        .route("/api/meta", get(query_meta_handler))
        .route("/api/referrers", get(check_referenced_handler))
        // 静态资源路由
        .nest_service("/assets", get(static_handler))
        .with_state(shared_service);

    let addr = SocketAddr::new(host, port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;

    println!("DataSpringFlow Web UI running on http://{}", addr);

    axum::serve(listener, app).await?;
    Ok(())
}

fn registry(service: &DSFService) -> Result<Registry, (StatusCode, &'static str)> {
    service
        .list_all_metadata()
        .map(Registry::new)
        .map_err(|err| {
            log::error!("Registry unavailable: {err}");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not load the registry.",
            )
        })
}

async fn index_ui_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<IndexView, (StatusCode, &'static str)> {
    Ok(IndexView {
        registry: registry(&service)?,
    })
}

async fn graph_ui_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<GraphView, (StatusCode, &'static str)> {
    let registry = registry(&service)?;
    let datasets_json = serde_json::to_string(&registry.datasets).map_err(|_| {
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not render the graph.",
        )
    })?;
    Ok(GraphView {
        datasets_json,
        dataset_count: registry.datasets.len(),
        links: registry.links,
    })
}

async fn workspace_ui_handler(
    Query(params): Query<std::collections::HashMap<String, String>>,
    State(service): State<Arc<DSFService>>,
) -> Result<DatasetWorkspaceView, (StatusCode, &'static str)> {
    let datasets = registry(&service)?.datasets;
    let active_id = params.get("id").cloned();
    Ok(DatasetWorkspaceView {
        datasets,
        active_id,
    })
}

/// Direct dependencies are already present in the metadata, including missing IDs.
async fn detailed_panel_ui_handler(
    Query(query): Query<IdQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    match service.query_meta(&query.id, None) {
        Ok(rows) => match rows.into_iter().next() {
            Some(row) => {
                let detail: MetaDetailDto = row.1.into();
                let path = detail.description_path.clone();
                let id = detail.id.clone();
                let description = tokio::task::spawn_blocking(move || {
                    description::load(std::path::Path::new(&path), &id)
                })
                .await
                .unwrap_or(Err("Could not load the description."));
                DetailedPanelView {
                    detail,
                    description,
                }
                .into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            StatusCode::NOT_FOUND.into_response()
        }
        Err(err) => {
            log::error!("Failed to load {}: {err}", query.id);
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

async fn referrers_ui_handler(
    Query(query): Query<IdQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    match service.check_is_referenced(&query.id) {
        Ok(rows) => ReferrersView {
            warning: rows.warning,
            referrers: rows
                .into_iter()
                .map(|row| ReferrerDto {
                    backend_name: row.0.to_string(),
                    referrer_id: row.1,
                })
                .collect(),
        }
        .into_response(),
        Err(err) => {
            log::error!("Failed to load referrers for {}: {err}", query.id);
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// 接口 A：列出所有数据集元数据
async fn list_all_metadata_handler(State(service): State<Arc<DSFService>>) -> impl IntoResponse {
    match service.list_all_metadata() {
        Ok(scoped_list) => {
            let dto_list: Vec<DatasetMetaDto> = scoped_list
                .into_iter()
                .map(|item| {
                    let meta = item.1;
                    DatasetMetaDto {
                        id: format!("{}@{}", meta.name, meta.tag),
                        name: meta.name,
                        tag: meta.tag,
                        owner: Some(meta.owner),
                    }
                })
                .collect();

            (StatusCode::OK, Json(dto_list)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Database query failed: {e}") })),
        )
            .into_response(),
    }
}

/// 接口 B：查询指定依赖拓扑子图
async fn dependency_graph_handler(
    Query(query): Query<GraphQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    log::debug!(
        "[DAG_API] Received request for root_id: '{}'",
        query.root_id
    );
    let start_instant = std::time::Instant::now();
    match service.query_dependency_graph(&query.root_id, None) {
        Ok(dataset_graph) => {
            let db_elapsed = start_instant.elapsed();

            let convert_start = std::time::Instant::now();
            let web_graph: WebGraphResponse = dataset_graph.into();
            let convert_elapsed = convert_start.elapsed();
            let total_elapsed = start_instant.elapsed();

            log::debug!(
                "[DAG_API] Success! Total: {:?}, DB/Algorithm: {:?}, Serialization: {:?}",
                total_elapsed,
                db_elapsed,
                convert_elapsed
            );
            (StatusCode::OK, Json(web_graph)).into_response()
        }
        Err(e) => {
            log::error!(
                "[DAG_API] Failed to build DAG for '{}' after {:?}: {:?}",
                query.root_id,
                start_instant.elapsed(),
                e
            );
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("Failed to build DAG for '{}': {e}", query.root_id)
                })),
            )
                .into_response()
        }
    }
}

/// 接口 C：根据 ID 查询单条/多条匹配的元数据详细信息
async fn query_meta_handler(
    Query(query): Query<IdQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    match service.query_meta(&query.id, None) {
        Ok(scoped_metas) => {
            if scoped_metas.is_empty() {
                return (
                    StatusCode::NOT_FOUND,
                    Json(
                        serde_json::json!({ "error": format!("Dataset '{}' not found", query.id) }),
                    ),
                )
                    .into_response();
            }

            let details: Vec<MetaDetailDto> = scoped_metas
                .into_iter()
                .map(|item| {
                    let meta = item.1;
                    meta.into()
                })
                .collect();

            (StatusCode::OK, Json(details)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to query metadata: {e}") })),
        )
            .into_response(),
    }
}

/// 接口 D：查询哪些外部数据集依赖了当前数据集（反向依赖查询）
async fn check_referenced_handler(
    Query(query): Query<IdQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    match service.check_is_referenced(&query.id) {
        Ok(scoped_ids) => {
            let limited=scoped_ids.warning.is_some();
            let referrers: Vec<ReferrerDto> = scoped_ids
                .into_iter()
                .map(|s_id| {
                    ReferrerDto {
                        backend_name: s_id.0.to_string(),
                        referrer_id: s_id.1.clone(),
                    }
                })
                .collect();

            let scope=if limited{"limited"}else{"configured"};
            ([("x-dsf-reference-scope",scope)],Json(referrers)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": format!("Failed to check references for '{}': {e}", query.id) })),
        )
            .into_response(),
    }
}

#[derive(serde::Deserialize)]
struct VerifyQuery {
    id: String,
    mode: Option<dsf_core::merkle::VerifyMode>,
}

async fn verify_handler(
    Query(query): Query<VerifyQuery>,
    State(service): State<Arc<DSFService>>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    if headers
        .get("sec-fetch-site")
        .is_some_and(|site| site != "same-origin" && site != "none")
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    let mode = query.mode.unwrap_or(dsf_core::merkle::VerifyMode::Quick);
    match tokio::task::spawn_blocking(move || {
        service.verify_deep_with(
            &query.id,
            true,
            None,
            dsf_core::merkle::HashOptions {
                mode,
                ..Default::default()
            },
        )
    })
    .await
    {
        Ok(Ok(result)) => Json(result).into_response(),
        Ok(Err(e)) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error":e.to_string()})),
        )
            .into_response(),
        Err(e) => {
            log::error!("Verification task failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
