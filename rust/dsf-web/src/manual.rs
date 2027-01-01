//! The manual built by `mkdocs build`, served from a directory under `/docs/`.
//! It is installed next to the registry, so the pages match the running version
//! and nothing is fetched from another site.
//!
//! Other packages add their own manual as `<extensions>/<name>/`, served under
//! `/docs/x/<name>/`. The installer replaces the manual's directory as a whole
//! on every upgrade, so those live beside it, not inside it.
//! `/docs/x/` always means those manuals: a page of the main manual named `x`
//! would not be reachable.
use askama::Template;
use askama_web::WebTemplate;
use axum::{
    Extension,
    extract::State,
    http::{StatusCode, Uri, header},
    response::{IntoResponse, Redirect, Response},
};
use percent_encoding::percent_decode_str;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Where the manuals are.
pub struct Manual {
    /// The manual of this version, if one is installed.
    pub main: Option<PathBuf>,
    /// The directory whose subdirectories are manuals of other packages. It
    /// need not exist.
    pub extensions: PathBuf,
}

#[derive(Template, WebTemplate)]
#[template(path = "manual_missing.html")]
struct Missing {
    held: usize,
    extensions: String,
}

#[derive(Template, WebTemplate)]
#[template(path = "manual_extensions.html")]
struct Extensions {
    held: usize,
    names: Vec<String>,
    directory: String,
}

/// The file a request path below a manual names. `None` when the path leaves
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

/// The manual of another package that a name selects. The name is one plain
/// path segment, and the manual is a real directory: a link in its place could
/// point anywhere on the machine.
fn extension(extensions: &Path, name: &str) -> Option<PathBuf> {
    let plain = name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    let root = extensions.join(name);
    (plain && root.symlink_metadata().is_ok_and(|meta| meta.is_dir())).then_some(root)
}

/// The manuals of other packages that can be opened, in name order.
fn extension_names(extensions: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(extensions)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            extension(extensions, name).is_some_and(|root| root.join("index.html").is_file())
        })
        .collect();
    names.sort_unstable();
    names
}

/// Answer for `rest` inside the manual at `root`, which is served under `prefix`.
async fn page(root: &Path, prefix: &str, rest: &str) -> Response {
    // mkdocs links to a page as a directory; without the slash its relative
    // links would resolve one level too high.
    if !rest.is_empty() && !rest.ends_with('/') && resolve(root, rest).is_some() {
        let decoded = percent_decode_str(rest).decode_utf8_lossy();
        if root.join(decoded.as_ref()).is_dir() {
            return Redirect::permanent(&format!("{prefix}{rest}/")).into_response();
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

pub async fn serve(
    Extension(manual): Extension<Arc<Manual>>,
    Extension(kept): Extension<Arc<crate::registry::Kept>>,
    State(service): State<Arc<dsf_core::service::DSFService>>,
    uri: Uri,
) -> Response {
    let Some(rest) = uri.path().strip_prefix("/docs/") else {
        // Relative links in the pages need the trailing slash.
        return Redirect::permanent("/docs/").into_response();
    };
    if rest == "x" {
        return Redirect::permanent("/docs/x/").into_response();
    }
    if let Some(rest) = rest.strip_prefix("x/") {
        if rest.is_empty() {
            return Extensions {
                held: crate::web_wrapper::held(service, kept).await,
                names: extension_names(&manual.extensions),
                directory: manual.extensions.display().to_string(),
            }
            .into_response();
        }
        let (name, inner) = rest.split_once('/').unwrap_or((rest, ""));
        let Some(root) = extension(&manual.extensions, name) else {
            return (StatusCode::NOT_FOUND, "No such manual").into_response();
        };
        if !rest.contains('/') {
            return Redirect::permanent(&format!("/docs/x/{name}/")).into_response();
        }
        return page(&root, &format!("/docs/x/{name}/"), inner).await;
    }
    match &manual.main {
        Some(root) => page(root, "/docs/", rest).await,
        None => (
            StatusCode::NOT_FOUND,
            Missing {
                held: crate::web_wrapper::held(service, kept).await,
                extensions: manual.extensions.display().to_string(),
            },
        )
            .into_response(),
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

    #[test]
    fn another_package_adds_a_manual_as_a_real_directory_with_a_plain_name() {
        let dir = tempfile::tempdir().unwrap();
        let extensions = dir.path().join("docs.d");
        fs::create_dir_all(extensions.join("handbook/reference")).unwrap();
        fs::write(extensions.join("handbook/index.html"), "home").unwrap();
        fs::write(extensions.join("handbook/reference/index.html"), "api").unwrap();
        fs::create_dir_all(extensions.join("unbuilt")).unwrap();
        fs::create_dir_all(dir.path().join("elsewhere")).unwrap();
        fs::write(dir.path().join("elsewhere/index.html"), "outside").unwrap();
        std::os::unix::fs::symlink(dir.path().join("elsewhere"), extensions.join("linked"))
            .unwrap();

        let root = extension(&extensions, "handbook").unwrap();
        assert_eq!(root, extensions.join("handbook"));
        assert!(resolve(&root, "reference/").is_some());
        assert_eq!(resolve(&root, "../linked/index.html"), None);
        for refused in [
            "linked",
            "missing",
            "..",
            ".hidden",
            "a/b",
            "",
            "%61ggriver",
        ] {
            assert_eq!(extension(&extensions, refused), None, "{refused}");
        }
        // Only a manual that has been built is offered.
        assert_eq!(extension_names(&extensions), ["handbook"]);
        assert!(extension_names(&dir.path().join("absent")).is_empty());
    }

    #[tokio::test]
    async fn requests_below_x_reach_the_other_manuals_and_the_rest_the_main_one() {
        let dir = tempfile::tempdir().unwrap();
        let main = dir.path().join("docs");
        let extensions = dir.path().join("docs.d");
        fs::create_dir_all(&main).unwrap();
        fs::write(main.join("index.html"), "main manual").unwrap();
        fs::create_dir_all(extensions.join("handbook/reference")).unwrap();
        fs::write(extensions.join("handbook/index.html"), "other manual").unwrap();
        fs::write(extensions.join("handbook/reference/index.html"), "api").unwrap();

        // The pages of the workbench around a manual carry the activity mark.
        use dsf_core::backend::{SqliteConfig, StackedBackend, StackedBackendConfig};
        let cfg = SqliteConfig::new(dir.path().join("registry.db"));
        let service = Arc::new(dsf_core::service::DSFService::new(
            StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap(),
        ));
        let get = async |manual: &Arc<Manual>, path: &str| -> (StatusCode, String, String) {
            let response = serve(
                Extension(manual.clone()),
                Extension(Default::default()),
                State(service.clone()),
                path.parse().unwrap(),
            )
            .await;
            let status = response.status();
            let location = response
                .headers()
                .get(header::LOCATION)
                .map(|value| value.to_str().unwrap().to_owned())
                .unwrap_or_default();
            let body = axum::body::to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap();
            (
                status,
                location,
                String::from_utf8_lossy(&body).into_owned(),
            )
        };
        let manual = Arc::new(Manual {
            main: Some(main),
            extensions,
        });
        assert_eq!(get(&manual, "/docs/").await.2, "main manual");
        assert_eq!(get(&manual, "/docs/x/handbook/").await.2, "other manual");
        assert_eq!(get(&manual, "/docs/x/handbook/reference/").await.2, "api");
        assert_eq!(get(&manual, "/docs/x").await.1, "/docs/x/");
        assert_eq!(
            get(&manual, "/docs/x/handbook").await.1,
            "/docs/x/handbook/"
        );
        assert_eq!(
            get(&manual, "/docs/x/handbook/reference").await.1,
            "/docs/x/handbook/reference/"
        );
        let (status, _, list) = get(&manual, "/docs/x/").await;
        assert_eq!(status, StatusCode::OK);
        assert!(list.contains(r#"href="/docs/x/handbook/""#), "{list}");
        // The navigation leads here: nothing in the main manual links to it.
        assert!(list.contains(r#"<a href="/docs/x/"><svg>"#), "{list}");
        for missing in [
            "/docs/x/absent/",
            "/docs/x/handbook/absent.html",
            "/docs/x/../docs/",
        ] {
            assert_eq!(
                get(&manual, missing).await.0,
                StatusCode::NOT_FOUND,
                "{missing}"
            );
        }

        // Without the main manual the other ones are still served.
        let manual = Arc::new(Manual {
            main: None,
            extensions: manual.extensions.clone(),
        });
        let (status, _, page) = get(&manual, "/docs/").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(page.contains("docs.d"), "{page}");
        assert_eq!(get(&manual, "/docs/x/handbook/").await.2, "other manual");
    }
}
