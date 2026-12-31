//! The manual built by `mkdocs build`, served from a directory under `/docs/`.
//! It is installed next to the registry, so the pages match the running version
//! and nothing is fetched from another site.
use askama::Template;
use askama_web::WebTemplate;
use axum::{
    Extension,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use percent_encoding::percent_decode_str;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Where the manual is, if one is installed.
pub struct Manual(pub Option<PathBuf>);

#[derive(Template, WebTemplate)]
#[template(path = "manual_missing.html")]
struct Missing;

/// The file a request path below `/docs/` names. `None` when the path leaves
/// the manual's directory or names nothing in it.
fn resolve(root: &Path, rest: &str) -> Option<PathBuf> {
    let rest = percent_decode_str(rest).decode_utf8().ok()?;
    let relative = Path::new(rest.as_ref());
    if !relative
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let mut path = root.join(relative);
    if path.is_dir() {
        path.push("index.html");
    }
    // A link inside the manual must not lead out of it either.
    let path = path.canonicalize().ok()?;
    (path.starts_with(root.canonicalize().ok()?) && path.is_file()).then_some(path)
}

pub async fn serve(Extension(manual): Extension<Arc<Manual>>, uri: Uri) -> Response {
    let Some(root) = &manual.0 else {
        return (StatusCode::NOT_FOUND, Missing).into_response();
    };
    let Some(rest) = uri.path().strip_prefix("/docs/") else {
        // Relative links in the pages need the trailing slash.
        return Redirect::permanent("/docs/").into_response();
    };
    // mkdocs links to a page as a directory; without the slash its relative
    // links would resolve one level too high.
    if !rest.is_empty() && !rest.ends_with('/') && resolve(root, rest).is_some() {
        let decoded = percent_decode_str(rest).decode_utf8_lossy();
        if root.join(decoded.as_ref()).is_dir() {
            return Redirect::permanent(&format!("/docs/{rest}/")).into_response();
        }
    }
    let (status, path) = match resolve(root, rest) {
        Some(path) => (StatusCode::OK, path),
        None => match resolve(root, "404.html") {
            Some(page) => (StatusCode::NOT_FOUND, page),
            None => return (StatusCode::NOT_FOUND, "Not found in the manual").into_response(),
        },
    };
    match tokio::fs::read(&path).await {
        Ok(body) => {
            let mime = mime_guess::from_path(&path).first_or_octet_stream();
            (status, [(header::CONTENT_TYPE, mime.as_ref())], body).into_response()
        }
        Err(err) => {
            log::error!("Manual page {}: {err}", path.display());
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_request_reaches_pages_and_assets_but_nothing_outside_the_manual() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("docs");
        fs::create_dir_all(root.join("schema")).unwrap();
        fs::create_dir_all(root.join("assets")).unwrap();
        fs::write(root.join("index.html"), "home").unwrap();
        fs::write(root.join("schema/index.html"), "schema").unwrap();
        fs::write(root.join("assets/a b.css"), "css").unwrap();
        fs::write(dir.path().join("secret"), "secret").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), root.join("leak")).unwrap();

        let read = |rest: &str| resolve(&root, rest).map(|p| fs::read_to_string(p).unwrap());
        assert_eq!(read("").as_deref(), Some("home"));
        assert_eq!(read("schema/").as_deref(), Some("schema"));
        assert_eq!(read("schema/index.html").as_deref(), Some("schema"));
        assert_eq!(read("assets/a%20b.css").as_deref(), Some("css"));
        for outside in [
            "../secret",
            "schema/../../secret",
            "%2e%2e/secret",
            "/etc/passwd",
            "leak",
            "missing.html",
        ] {
            assert_eq!(read(outside), None, "{outside}");
        }
    }
}
