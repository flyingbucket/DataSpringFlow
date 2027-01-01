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

use dsf_api::{DatasetMetaDto, IdQuery, MetaDetailDto, ReferrerDto, api::WebGraphResponse};
use dsf_core::service::DSFService;

use crate::description;
use crate::registry::{Find, Registry};
use crate::views::{
    ActivityRows, ActivityView, DatasetList, DatasetWorkspaceView, DetailedPanelView, GraphView,
    IndexView, ReferrersView,
};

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

#[derive(Clone)]
struct VerifyPolicy {
    full: bool,
    slot: Arc<tokio::sync::Mutex<()>>,
}

pub async fn run_server(
    service: DSFService,
    host: IpAddr,
    port: u16,
    allow_full_verify: bool,
    manual: crate::manual::Manual,
) -> anyhow::Result<()> {
    let shared_service = Arc::new(service);

    let app = Router::new()
        .route("/", get(index_ui_handler))
        .route("/views", get(|| async { crate::grouping::Page }))
        .route("/api/views", get(crate::grouping::list))
        .route("/api/view", get(crate::grouping::show))
        .route("/api/view/files", get(crate::grouping::files))
        .route("/api/view/result", get(crate::grouping::result))
        .route("/graph", get(graph_ui_handler))
        .route("/api/graph", get(crate::graph::show))
        .route("/workspace", get(workspace_ui_handler))
        .route("/query", get(crate::query::page))
        .route("/api/query", post(crate::query::run))
        .route("/api/query/fields", get(query_fields_handler))
        .route("/api/query/values", get(crate::query::values))
        .layer(axum::Extension(crate::query::ValueSlot::default()))
        .layer(axum::Extension(crate::query::Slot::default()))
        .route("/activity", get(activity_ui_handler))
        .route("/ui/activity", get(activity_rows_ui_handler))
        .route("/api/activity", get(activity_count_handler))
        .route("/ui/datasets", get(dataset_list_ui_handler))
        .route("/api/suggest", get(suggest_handler))
        .route("/ui/panel", get(detailed_panel_ui_handler))
        .route("/ui/referrers", get(referrers_ui_handler))
        // ==== 核心 API 路由（保持不变） ====
        .route("/api/metadata", get(list_all_metadata_handler))
        .route("/api/dependencies", get(dependency_graph_handler))
        .route("/api/verify", post(verify_handler))
        .route("/api/meta", get(query_meta_handler))
        .route("/api/referrers", get(check_referenced_handler))
        .route("/docs", get(crate::manual::serve))
        .route("/docs/", get(crate::manual::serve))
        .route("/docs/{*page}", get(crate::manual::serve))
        .layer(axum::Extension(Arc::new(manual)))
        .layer(axum::Extension(Arc::new(crate::search::Index::default())))
        // 静态资源路由
        .nest_service("/assets", get(static_handler))
        .layer(axum::Extension(VerifyPolicy {
            full: allow_full_verify,
            slot: Arc::new(tokio::sync::Mutex::new(())),
        }))
        .with_state(shared_service);

    let addr = SocketAddr::new(host, port);
    let listener = tokio::net::TcpListener::bind(&addr).await?;

    println!("DataSpringFlow Web UI running on http://{}", addr);

    axum::serve(listener, app).await?;
    Ok(())
}

pub(crate) fn registry(service: &DSFService) -> Result<Registry, (StatusCode, &'static str)> {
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
    Ok(IndexView::new(registry(&service)?))
}

/// The next page of the overview or the sidebar, or the answer to a search.
async fn dataset_list_ui_handler(
    axum::Extension(index): axum::Extension<Arc<crate::search::Index>>,
    Query(find): Query<Find>,
    State(service): State<Arc<DSFService>>,
) -> Result<DatasetList, (StatusCode, &'static str)> {
    // Off the async threads: a search may read description files that changed.
    tokio::task::spawn_blocking(move || {
        let registry = registry(&service)?;
        let text = (!find.q.trim().is_empty()).then(|| index.snapshot(&registry.datasets));
        Ok(DatasetList::new(&registry, &find, text.as_deref()))
    })
    .await
    .map_err(|err| {
        log::error!("Dataset search: {err}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the registry.",
        )
    })?
}

/// The columns and metadata keys the condition builder offers.
async fn query_fields_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<Json<Vec<crate::fields::Field>>, (StatusCode, &'static str)> {
    tokio::task::spawn_blocking(move || {
        registry(&service).map(|registry| Json(crate::fields::fields(&registry)))
    })
    .await
    .map_err(|err| {
        log::error!("Query fields: {err}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the registry.",
        )
    })?
}

/// What is running now. The registry is read on a blocking thread: the page
/// asks again every few seconds while it is open.
async fn activity(service: Arc<DSFService>) -> Result<ActivityRows, (StatusCode, &'static str)> {
    tokio::task::spawn_blocking(move || {
        registry(&service).map(|registry| ActivityRows::new(&registry, dsf_core::utils::now()))
    })
    .await
    .map_err(|err| {
        log::error!("Activity lookup: {err}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the registry.",
        )
    })?
}

async fn activity_ui_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<ActivityView, (StatusCode, &'static str)> {
    Ok(ActivityView {
        rows: activity(service).await?,
    })
}

async fn activity_rows_ui_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<ActivityRows, (StatusCode, &'static str)> {
    activity(service).await
}

/// How many datasets are held, for the mark in the navigation.
async fn activity_count_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<Json<serde_json::Value>, (StatusCode, &'static str)> {
    let rows = activity(service).await?;
    Ok(Json(serde_json::json!({ "count": rows.items.len() })))
}

/// Completions for the word being typed in the search box. Answered from the
/// text kept for searching; the registry is read only when that has aged.
async fn suggest_handler(
    axum::Extension(index): axum::Extension<Arc<crate::search::Index>>,
    Query(find): Query<Find>,
    State(service): State<Arc<DSFService>>,
) -> Result<Json<Vec<crate::search::Suggestion>>, (StatusCode, &'static str)> {
    if let Some(snapshot) = index.fresh() {
        return Ok(Json(snapshot.suggest(&find.q)));
    }
    tokio::task::spawn_blocking(move || {
        let registry = registry(&service)?;
        Ok(Json(index.snapshot(&registry.datasets).suggest(&find.q)))
    })
    .await
    .map_err(|err| {
        log::error!("Suggestions: {err}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the registry.",
        )
    })?
}

async fn graph_ui_handler(
    State(service): State<Arc<DSFService>>,
) -> Result<GraphView, (StatusCode, &'static str)> {
    let registry = registry(&service)?;
    Ok(GraphView {
        dataset_count: registry.datasets.len(),
        links: registry.links,
        limit: crate::graph::NODE_LIMIT,
    })
}

async fn workspace_ui_handler(
    Query(params): Query<std::collections::HashMap<String, String>>,
    State(service): State<Arc<DSFService>>,
) -> Result<DatasetWorkspaceView, (StatusCode, &'static str)> {
    let registry = registry(&service)?;
    let active_id = params.get("id").cloned();
    let find = Find {
        first: active_id.clone(),
        sidebar: true,
        ..Default::default()
    };
    Ok(DatasetWorkspaceView {
        dataset_count: registry.datasets.len(),
        list: DatasetList::new(&registry, &find, None),
        active_id,
        global: params.get("global").is_some_and(|s| s == "true"),
    })
}

/// Direct dependencies are already present in the metadata, including missing IDs.
#[derive(serde::Deserialize)]
struct ScopedQuery {
    #[serde(alias = "root_id")]
    id: String,
    #[serde(default)]
    global: bool,
}

async fn detailed_panel_ui_handler(
    axum::Extension(policy): axum::Extension<VerifyPolicy>,
    Query(query): Query<ScopedQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    let target = query.global.then(|| service.global_addr()).transpose();
    match target.and_then(|addr| service.query_meta(&query.id, addr.as_ref())) {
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
                    allow_full_verify: policy.full,
                    global: query.global,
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
    Query(query): Query<ScopedQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    log::debug!("[DAG_API] Received request for root_id: '{}'", query.id);
    let start_instant = std::time::Instant::now();
    let target = query.global.then(|| service.global_addr()).transpose();
    match target.and_then(|addr| service.saved_graph(&query.id, addr.as_ref())) {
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
                query.id,
                start_instant.elapsed(),
                e
            );
            (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "error": format!("Failed to build DAG for '{}': {e}", query.id)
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
    #[serde(default)]
    global: bool,
    id: String,
    mode: Option<dsf_core::merkle::VerifyMode>,
}

async fn verify_handler(
    axum::Extension(policy): axum::Extension<VerifyPolicy>,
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
    if mode == dsf_core::merkle::VerifyMode::Full && !policy.full {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({"error":"Full verification is disabled. Start dsf serve with --allow-full-verify."}))).into_response();
    }
    let Ok(permit) = policy.slot.try_lock_owned() else {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({"error":"Verification already in progress"})),
        )
            .into_response();
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        service.verify_deep_with(
            &query.id,
            true,
            query
                .global
                .then(|| service.global_addr())
                .transpose()?
                .as_ref(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use dsf_core::{
        backend::{SqliteConfig, StackedBackend, StackedBackendConfig},
        merkle::VerifyMode,
        service::RegisterOptions,
    };

    #[tokio::test]
    async fn verification_policy_controls_modes_and_rejects_overlapping_requests() {
        let root = tempfile::tempdir().unwrap();
        let cfg = SqliteConfig::new(root.path().join("registry.db"));
        let service = Arc::new(DSFService::new(
            StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap(),
        ));
        let path = root.path().join("sample");
        std::fs::write(&path, "abc").unwrap();
        service
            .register(
                RegisterOptions {
                    name: "data".into(),
                    tag: "v1".into(),
                    path,
                    script_path: root.path().into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();

        let policy = VerifyPolicy {
            full: false,
            slot: Arc::new(tokio::sync::Mutex::new(())),
        };
        let verify = |policy: &VerifyPolicy, mode| {
            verify_handler(
                axum::Extension(policy.clone()),
                Query(VerifyQuery {
                    global: false,
                    id: "data@v1".into(),
                    mode,
                }),
                State(service.clone()),
                Default::default(),
            )
        };
        let last_mode = || {
            service
                .query_meta("data@v1", None)
                .unwrap()
                .remove(0)
                .1
                .last_verify_mode
        };
        let full = Some(VerifyMode::Full);
        let quick = Some(VerifyMode::Quick);
        assert_eq!(
            verify(&policy, full).await.into_response().status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(last_mode(), None);
        assert_eq!(
            verify(&policy, None).await.into_response().status(),
            StatusCode::OK
        );
        assert_eq!(last_mode().as_deref(), Some("quick"));

        let enabled = VerifyPolicy {
            full: true,
            ..policy
        };
        // Simulate a worker already holding this server's slot, without timing a file read.
        let active = enabled.slot.lock().await;
        for mode in [quick, full] {
            assert_eq!(
                verify(&enabled, mode).await.into_response().status(),
                StatusCode::CONFLICT
            );
        }
        drop(active);
        assert_eq!(
            verify(&enabled, full).await.into_response().status(),
            StatusCode::OK
        );
        assert_eq!(last_mode().as_deref(), Some("full"));
        assert_eq!(
            verify(&enabled, quick).await.into_response().status(),
            StatusCode::OK
        );
        assert_eq!(last_mode().as_deref(), Some("quick"));
    }
}
