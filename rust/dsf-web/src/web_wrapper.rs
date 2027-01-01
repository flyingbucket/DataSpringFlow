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
use crate::registry::{Find, Kept, Registry};
use crate::views::{
    ActivityRows, ActivityView, DatasetList, DatasetWorkspaceView, DetailedPanelView, GraphView,
    IndexView, ReferrersView,
};

#[derive(RustEmbed)]
#[folder = "assets"]
struct FrontendAssets;

/// Where pages link their assets: a path that names the contents of all of
/// them, so a browser may keep what it fetched from there for good. A build
/// with any asset changed serves them from another path.
pub(crate) fn assets() -> &'static str {
    static PREFIX: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let mut names: Vec<_> = FrontendAssets::iter().collect();
        names.sort_unstable();
        // FNV-1a over every name and content hash: the same for the same assets.
        let mut stamp: u64 = 0xcbf2_9ce4_8422_2325;
        for name in names {
            let hash = FrontendAssets::get(&name).map(|file| file.metadata.sha256_hash());
            for byte in name.bytes().chain(hash.into_iter().flatten()) {
                stamp = (stamp ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("/assets/{stamp:016x}")
    });
    &PREFIX
}

/// An asset under the path of `assets()` never changes and is kept by the
/// browser. Under plain `/assets/` the browser asks each time and is told when
/// its copy is still the one.
async fn static_handler(uri: Uri, headers: axum::http::HeaderMap) -> impl IntoResponse {
    let path = uri.path().trim_start_matches('/');
    let stamp = assets().trim_start_matches("/assets/");
    let named = path
        .strip_prefix(stamp)
        .and_then(|rest| rest.strip_prefix('/'));
    let Some(content) = FrontendAssets::get(named.unwrap_or(path)) else {
        return (StatusCode::NOT_FOUND, "Static Asset Not Found").into_response();
    };
    let mime = mime_guess::from_path(named.unwrap_or(path)).first_or_octet_stream();
    if named.is_some() {
        return (
            [
                (header::CONTENT_TYPE, mime.as_ref()),
                (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            ],
            content.data.into_owned(),
        )
            .into_response();
    }
    let hash = content.metadata.sha256_hash();
    let tag = format!(
        "\"{}\"",
        hash.iter().map(|b| format!("{b:02x}")).collect::<String>()
    );
    let kept = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(',').any(|each| each.trim() == tag));
    let caching = [
        (header::CACHE_CONTROL, "no-cache".to_string()),
        (header::ETAG, tag),
    ];
    if kept {
        return (StatusCode::NOT_MODIFIED, caching).into_response();
    }
    (
        caching,
        [(header::CONTENT_TYPE, mime.as_ref())],
        content.data.into_owned(),
    )
        .into_response()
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
        .route("/views", get(crate::grouping::page))
        .route("/api/views", get(crate::grouping::list))
        .route("/api/view", get(crate::grouping::show))
        .route("/api/view/files", get(crate::grouping::files))
        .route("/api/view/result", get(crate::grouping::result))
        .route("/graph", get(graph_ui_handler))
        .route("/api/graph", get(crate::graph::show))
        .route("/workspace", get(workspace_ui_handler))
        .route("/query", get(crate::query::page))
        .route("/api/query", get(crate::query::ask).post(crate::query::run))
        .route("/api/query/fields", get(query_fields_handler))
        .route("/api/query/values", get(crate::query::values))
        .layer(axum::Extension(crate::query::ValueSlot::default()))
        .layer(axum::Extension(crate::query::Slot::default()))
        .route("/activity", get(activity_ui_handler))
        .route("/ui/activity", get(activity_rows_ui_handler))
        .route("/ui/datasets", get(dataset_list_ui_handler))
        .route("/api/suggest", get(suggest_handler))
        .route("/ui/panel", get(detailed_panel_ui_handler))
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
        .layer(axum::Extension(Arc::new(Kept::default())))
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

/// The registry for a page: the one kept, or a new reading after a change.
pub(crate) fn registry(
    service: &DSFService,
    kept: &Kept,
) -> Result<Arc<Registry>, (StatusCode, &'static str)> {
    kept.read(service).map_err(|err| {
        log::error!("Registry unavailable: {err}");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not load the registry.",
        )
    })
}

async fn index_ui_handler(
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Result<IndexView, (StatusCode, &'static str)> {
    Ok(IndexView::new(registry(&service, &kept)?))
}

/// The next page of the overview or the sidebar, or the answer to a search.
async fn dataset_list_ui_handler(
    axum::Extension(index): axum::Extension<Arc<crate::search::Index>>,
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    Query(find): Query<Find>,
    State(service): State<Arc<DSFService>>,
) -> Result<DatasetList, (StatusCode, &'static str)> {
    // Off the async threads: a search may read description files that changed.
    tokio::task::spawn_blocking(move || {
        let registry = registry(&service, &kept)?;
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
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Result<Json<Vec<crate::fields::Field>>, (StatusCode, &'static str)> {
    tokio::task::spawn_blocking(move || {
        registry(&service, &kept).map(|registry| Json(crate::fields::fields(&registry)))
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

/// What is running now. On a blocking thread: the page asks again every few
/// seconds while it is open, and the registry is read again after each change.
async fn activity(
    service: Arc<DSFService>,
    kept: Arc<Kept>,
) -> Result<ActivityRows, (StatusCode, &'static str)> {
    tokio::task::spawn_blocking(move || {
        registry(&service, &kept)
            .map(|registry| ActivityRows::new(&registry, dsf_core::utils::now()))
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
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Result<ActivityView, (StatusCode, &'static str)> {
    let rows = activity(service, kept).await?;
    Ok(ActivityView {
        held: rows.items.len(),
        rows,
    })
}

async fn activity_rows_ui_handler(
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Result<ActivityRows, (StatusCode, &'static str)> {
    activity(service, kept).await
}

/// How many datasets are held, for the mark in the navigation of a page that
/// does not read the registry otherwise. The mark is an extra: a registry that
/// cannot be read leaves it out and the page is shown all the same.
pub(crate) async fn held(service: Arc<DSFService>, kept: Arc<Kept>) -> usize {
    tokio::task::spawn_blocking(move || registry(&service, &kept).map_or(0, |r| r.held()))
        .await
        .unwrap_or(0)
}

/// Completions for the word being typed in the search box. Answered from the
/// text kept for searching; the registry is read only when that has aged.
async fn suggest_handler(
    axum::Extension(index): axum::Extension<Arc<crate::search::Index>>,
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    Query(find): Query<Find>,
    State(service): State<Arc<DSFService>>,
) -> Result<Json<Vec<crate::search::Suggestion>>, (StatusCode, &'static str)> {
    if let Some(snapshot) = index.fresh() {
        return Ok(Json(snapshot.suggest(&find.q)));
    }
    tokio::task::spawn_blocking(move || {
        let registry = registry(&service, &kept)?;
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
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Result<GraphView, (StatusCode, &'static str)> {
    let registry = registry(&service, &kept)?;
    Ok(GraphView {
        held: registry.held(),
        dataset_count: registry.datasets.len(),
        links: registry.links,
        limit: crate::graph::NODE_LIMIT,
    })
}

/// The workspace with the dataset its address names already in it: the page
/// is one request, and only choosing another dataset asks for a panel.
async fn workspace_ui_handler(
    axum::Extension(kept): axum::Extension<Arc<Kept>>,
    axum::Extension(policy): axum::Extension<VerifyPolicy>,
    Query(params): Query<std::collections::HashMap<String, String>>,
    State(service): State<Arc<DSFService>>,
) -> Result<DatasetWorkspaceView, (StatusCode, &'static str)> {
    let registry = registry(&service, &kept)?;
    let active_id = params.get("id").cloned();
    let global = params.get("global").is_some_and(|s| s == "true");
    let (panel, problem) = match active_id.clone() {
        None => (None, None),
        Some(id) => match panel(service, policy.full, id, global).await {
            Ok(Some(panel)) => (Some(panel), None),
            Ok(None) => (None, Some("Dataset not found in this registry.")),
            Err(_) => (None, Some("Unable to load data. Please try again.")),
        },
    };
    let find = Find {
        first: active_id,
        sidebar: true,
        ..Default::default()
    };
    Ok(DatasetWorkspaceView {
        held: registry.held(),
        dataset_count: registry.datasets.len(),
        list: DatasetList::new(&registry, &find, None),
        panel,
        problem,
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

/// Everything the panel of one dataset shows, read in one go: its metadata,
/// description, referrers and recorded lineage. `None` when no registry has it.
async fn panel(
    service: Arc<DSFService>,
    allow_full_verify: bool,
    id: String,
    global: bool,
) -> Result<Option<DetailedPanelView>, StatusCode> {
    // Off the async threads: the description is a file, and the rest are queries.
    tokio::task::spawn_blocking(move || {
        let found = global
            .then(|| service.global_addr())
            .transpose()
            .and_then(|addr| Ok((service.query_meta(&id, addr.as_ref())?, addr)));
        let (rows, addr) = match found {
            Ok(found) => found,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                log::error!("Failed to load {id}: {err}");
                return Err(StatusCode::INTERNAL_SERVER_ERROR);
            }
        };
        let Some(row) = rows.into_iter().next() else {
            return Ok(None);
        };
        let detail: MetaDetailDto = row.1.into();
        let description =
            description::load(std::path::Path::new(&detail.description_path), &detail.id);
        let referrers = match service.check_is_referenced(&detail.id) {
            Ok(rows) => Some(ReferrersView {
                warning: rows.warning,
                referrers: rows
                    .into_iter()
                    .map(|row| ReferrerDto {
                        backend_name: row.0.to_string(),
                        referrer_id: row.1,
                    })
                    .collect(),
            }),
            Err(err) => {
                log::error!("Failed to load referrers for {}: {err}", detail.id);
                None
            }
        };
        let lineage = match service.saved_graph(&detail.id, addr.as_ref()) {
            Ok(graph) => serde_json::to_string(&WebGraphResponse::from(graph))
                .ok()
                // Inside a script element: no text of a dataset may end it.
                .map(|json| json.replace('<', "\\u003c")),
            Err(err) => {
                log::error!("Failed to build the lineage of {}: {err}", detail.id);
                None
            }
        };
        Ok(Some(DetailedPanelView {
            allow_full_verify,
            global,
            detail,
            description,
            referrers,
            lineage,
        }))
    })
    .await
    .unwrap_or_else(|err| {
        log::error!("Dataset panel: {err}");
        Err(StatusCode::INTERNAL_SERVER_ERROR)
    })
}

async fn detailed_panel_ui_handler(
    axum::Extension(policy): axum::Extension<VerifyPolicy>,
    Query(query): Query<ScopedQuery>,
    State(service): State<Arc<DSFService>>,
) -> impl IntoResponse {
    match panel(service, policy.full, query.id, query.global).await {
        Ok(Some(panel)) => panel.into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(status) => status.into_response(),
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

    #[tokio::test]
    async fn assets_are_kept_under_their_stamp_and_checked_under_the_plain_path() {
        let get = async |path: &str, known: Option<&str>| {
            let mut headers = axum::http::HeaderMap::new();
            if let Some(tag) = known {
                headers.insert(header::IF_NONE_MATCH, tag.parse().unwrap());
            }
            static_handler(path.parse().unwrap(), headers)
                .await
                .into_response()
        };
        let text = |response: &axum::response::Response, name| {
            response.headers()[name].to_str().unwrap().to_string()
        };
        // The router hands the handler the path below /assets.
        let stamp = assets().strip_prefix("/assets").unwrap();
        assert_eq!(stamp.len(), 17);

        let kept = get(&format!("{stamp}/app.css"), None).await;
        assert_eq!(kept.status(), StatusCode::OK);
        assert_eq!(text(&kept, header::CONTENT_TYPE), "text/css");
        assert!(text(&kept, header::CACHE_CONTROL).contains("immutable"));

        let plain = get("/app.css", None).await;
        assert_eq!(plain.status(), StatusCode::OK);
        assert_eq!(text(&plain, header::CACHE_CONTROL), "no-cache");
        let tag = text(&plain, header::ETAG);
        assert_eq!(
            get("/app.css", Some(&tag)).await.status(),
            StatusCode::NOT_MODIFIED
        );
        assert_eq!(
            get("/app.css", Some("\"other\"")).await.status(),
            StatusCode::OK
        );

        // Another build's stamp is not an asset of this one.
        for missing in ["/0000000000000000/app.css", "/missing.css"] {
            assert_eq!(get(missing, None).await.status(), StatusCode::NOT_FOUND);
        }
        // Pages link to the stamped path only.
        let page = IndexView::new(Registry::new(vec![])).to_string();
        assert!(page.contains(&format!("{}/app.css", assets())));
        assert!(!page.contains("\"/assets/app"));
    }

    #[tokio::test]
    async fn the_registry_is_read_again_only_after_it_was_written() {
        let root = tempfile::tempdir().unwrap();
        let open = || {
            let cfg = SqliteConfig::new(root.path().join("registry.db"));
            DSFService::new(StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap())
        };
        let register = |service: &DSFService, name: &str| {
            let path = root.path().join(name);
            std::fs::write(&path, name).unwrap();
            service
                .register(
                    RegisterOptions {
                        name: name.into(),
                        tag: "v1".into(),
                        path,
                        script_path: root.path().into(),
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
        };
        let service = open();
        let kept = Kept::default();
        register(&service, "first");

        let read = registry(&service, &kept).unwrap();
        assert_eq!(read.datasets.len(), 1);
        // Nothing was written: the same reading answers, without the rows.
        assert!(Arc::ptr_eq(&read, &registry(&service, &kept).unwrap()));

        // Written by this server.
        register(&service, "second");
        let read = registry(&service, &kept).unwrap();
        assert_eq!(read.datasets.len(), 2);

        // Written by another process, as a registration from the command line is.
        register(&open(), "third");
        let read = registry(&service, &kept).unwrap();
        assert_eq!(read.datasets.len(), 3);
        assert!(Arc::ptr_eq(&read, &registry(&service, &kept).unwrap()));
    }

    #[tokio::test]
    async fn a_workspace_page_brings_the_panel_of_its_dataset_with_it() {
        let root = tempfile::tempdir().unwrap();
        let cfg = SqliteConfig::new(root.path().join("registry.db"));
        let service = Arc::new(DSFService::new(
            StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap(),
        ));
        for (name, dependencies) in [("source", vec![]), ("derived", vec!["source@v1".into()])] {
            let path = root.path().join(name);
            std::fs::write(&path, name).unwrap();
            service
                .register(
                    RegisterOptions {
                        name: name.into(),
                        tag: "v1".into(),
                        path,
                        script_path: root.path().into(),
                        dependencies,
                        ..Default::default()
                    },
                    None,
                )
                .unwrap();
        }
        let kept = Arc::new(Kept::default());
        let open = async |id: Option<&str>| {
            let params = id.map(|id| ("id".to_string(), id.to_string()));
            workspace_ui_handler(
                axum::Extension(kept.clone()),
                axum::Extension(VerifyPolicy {
                    full: false,
                    slot: Arc::new(tokio::sync::Mutex::new(())),
                }),
                Query(params.into_iter().collect()),
                State(service.clone()),
            )
            .await
            .unwrap()
            .to_string()
        };

        let page = open(Some("source@v1")).await;
        // Metadata, the referrer and the recorded lineage are in the page.
        assert!(page.contains("<dt>Dataset ID</dt><dd><code>source@v1</code></dd>"));
        assert!(page.contains("/workspace?id=derived%40v1"));
        let lineage = page
            .split_once(r#"<script type="application/json" id="dag-data">"#)
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .expect("the lineage is in the page")
            .0;
        let graph: WebGraphResponse = serde_json::from_str(lineage).unwrap();
        assert_eq!(graph.nodes[0].id, "source@v1");
        // Nothing is left for the page to ask for when it has loaded.
        assert!(!page.contains(r#"hx-trigger="load""#));
        assert!(page.contains(r#"<span id="active-count" hidden></span>"#));

        assert!(
            open(Some("absent@v1"))
                .await
                .contains("Dataset not found in this registry.")
        );
        assert!(
            open(None)
                .await
                .contains("Select a registered dataset to inspect its metadata.")
        );
    }
}
