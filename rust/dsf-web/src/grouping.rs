use askama::Template;
use askama_web::WebTemplate;
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use dsf_core::{
    query::{FilePage, Value},
    service::DSFService,
    view::{Group, SavedView, Selection, path},
};
use std::sync::Arc;

#[derive(Template, WebTemplate)]
#[template(path = "grouping.html")]
pub struct Page {
    held: usize,
}
pub async fn page(
    axum::Extension(kept): axum::Extension<Arc<crate::registry::Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Page {
    Page {
        held: crate::web_wrapper::held(service, kept).await,
    }
}

#[derive(serde::Deserialize)]
pub struct ViewQuery {
    name: String,
    at: Option<String>,
    depth: Option<usize>,
    #[serde(default)]
    global: bool,
    #[serde(default)]
    members: bool,
}

type Error = (StatusCode, &'static str);
fn internal<E: std::fmt::Display>(e: E) -> Error {
    log::error!("View lookup: {e}");
    (StatusCode::INTERNAL_SERVER_ERROR, "Could not load views")
}
pub async fn list(State(s): State<Arc<DSFService>>) -> Result<Json<Vec<SavedView>>, Error> {
    tokio::task::spawn_blocking(move || s.view_list(None))
        .await
        .map_err(internal)?
        .map(Json)
        .map_err(internal)
}
fn failed(e: dsf_core::DsfError) -> Error {
    match e.kind() {
        std::io::ErrorKind::NotFound => (StatusCode::NOT_FOUND, "View not found"),
        std::io::ErrorKind::InvalidInput => (StatusCode::BAD_REQUEST, "Invalid view or group path"),
        _ => internal(e),
    }
}
pub async fn show(
    State(s): State<Arc<DSFService>>,
    Query(q): Query<ViewQuery>,
) -> Result<Json<Group>, Error> {
    tokio::task::spawn_blocking(move || {
        s.view_show(
            &q.name,
            q.global,
            Selection {
                at: &path(q.at.as_deref()),
                depth: Some(q.depth.unwrap_or(1)),
                members: q.members,
            },
        )
    })
    .await
    .map_err(internal)?
    .map(Json)
    .map_err(failed)
}

#[derive(serde::Deserialize)]
pub struct FilesQuery {
    name: String,
    at: Option<String>,
    #[serde(default)]
    global: bool,
    #[serde(default)]
    search: String,
    #[serde(default)]
    offset: u64,
}
const FILE_PAGE: u64 = 100;
pub async fn files(
    State(s): State<Arc<DSFService>>,
    Query(q): Query<FilesQuery>,
) -> Result<Json<FilePage>, Error> {
    tokio::task::spawn_blocking(move || {
        let at = path(q.at.as_deref());
        s.view_files(&q.name, q.global, &at, &q.search, (q.offset, FILE_PAGE))
    })
    .await
    .map_err(internal)?
    .map(Json)
    .map_err(failed)
}

/// The rows a view's query returns. The page shows the first of them.
#[derive(serde::Serialize)]
pub struct QueryResult {
    columns: Vec<String>,
    rows: Vec<Vec<Value>>,
    total: usize,
}
const RESULT_ROWS: usize = 200;
pub async fn result(
    State(s): State<Arc<DSFService>>,
    Query(q): Query<ViewQuery>,
) -> Result<Json<QueryResult>, Error> {
    tokio::task::spawn_blocking(move || {
        let table = s.collect(&s.view_definition(&q.name, q.global)?.plan)?;
        let total = table.rows.len();
        let mut rows = table.rows;
        rows.truncate(RESULT_ROWS);
        Ok(QueryResult {
            columns: table.columns,
            rows,
            total,
        })
    })
    .await
    .map_err(internal)?
    .map(Json)
    .map_err(failed)
}
