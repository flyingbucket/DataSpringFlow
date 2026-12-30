use askama::Template;
use askama_web::WebTemplate;
use axum::{
    Json,
    extract::{Query, State},
    http::StatusCode,
};
use dsf_core::{
    service::DSFService,
    view::{Group, SavedView, Selection, path},
};
use std::sync::Arc;

#[derive(Template, WebTemplate)]
#[template(path = "grouping.html")]
pub struct Page;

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
                prefix: None,
            },
        )
    })
    .await
    .map_err(internal)?
    .map(Json)
    .map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => (StatusCode::NOT_FOUND, "View not found"),
        std::io::ErrorKind::InvalidInput => (StatusCode::BAD_REQUEST, "Invalid view or group path"),
        _ => internal(e),
    })
}
