//! The query box: a query written with the pydsf operators, parsed here into
//! a plan and run on a read-only snapshot. No Python runs; see
//! `dsf_core::query::parse_text` for what the text may contain.
use askama::Template;
use askama_web::WebTemplate;
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use dsf_core::{
    DsfError,
    query::{Value, parse_text},
    service::DSFService,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

/// Rows a result shows. The page is for looking at a result, not for exporting
/// it, and a query over files can return hundreds of thousands of rows.
pub const SHOWN: usize = 200;
/// A query still running after this long is stopped: the server answers one
/// query at a time, and a reader would not wait longer anyway.
pub const TIME_LIMIT: Duration = Duration::from_secs(20);

#[derive(Template, WebTemplate)]
#[template(path = "query.html")]
pub struct Page {
    held: usize,
    shown: usize,
    seconds: u64,
}
pub async fn page(
    axum::Extension(kept): axum::Extension<Arc<crate::registry::Kept>>,
    State(service): State<Arc<DSFService>>,
) -> Page {
    Page {
        held: crate::web_wrapper::held(service, kept).await,
        shown: SHOWN,
        seconds: TIME_LIMIT.as_secs(),
    }
}

/// Held while a query runs. A second query is told to wait instead of being
/// queued, so a page left open cannot pile work onto the registry.
#[derive(Clone, Default)]
pub struct Slot(Arc<tokio::sync::Mutex<()>>);

/// Held while the values of a column are looked up for the condition builder.
/// Separate from `Slot`: a lookup the page starts by itself must never be the
/// reason a reader's own query is refused.
#[derive(Clone, Default)]
pub struct ValueSlot(Arc<tokio::sync::Mutex<()>>);

/// Groups read for a value lookup, and values offered from them.
const VALUE_GROUPS: usize = 20_000;
const VALUES_OFFERED: usize = 50;
/// A lookup is a convenience; it gives up long before a query would.
const VALUE_TIME_LIMIT: Duration = Duration::from_secs(5);

#[derive(serde::Deserialize)]
pub struct ValuesOf {
    column: String,
}

#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Offered {
    value: Value,
    datasets: i64,
}

/// The values a column takes, the most used first. Anything that goes wrong
/// answers with no values: the reader can still type one.
pub async fn values(
    Extension(slot): Extension<ValueSlot>,
    State(service): State<Arc<DSFService>>,
    axum::extract::Query(asked): axum::extract::Query<ValuesOf>,
) -> Json<Vec<Offered>> {
    use dsf_core::query::{Agg, Expr, GroupBy, Named, Plan, Source, Step};
    let Ok(permit) = slot.0.try_lock_owned() else {
        return Json(Vec::new());
    };
    // Built from the column name alone: no query text is involved.
    let plan = Plan {
        source: Source::Datasets,
        scope: Default::default(),
        steps: vec![Step::GroupBy(GroupBy {
            keys: Named(vec![("v".into(), Expr::Col(asked.column))]),
            agg: Named(vec![("n".into(), Agg::Count)]),
        })],
    };
    let found = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        service.collect_first(&plan, VALUE_GROUPS, VALUE_TIME_LIMIT)
    })
    .await;
    let Ok(Ok((table, _))) = found else {
        return Json(Vec::new());
    };
    let mut offered: Vec<Offered> = table
        .rows
        .into_iter()
        .filter_map(|mut row| {
            let datasets = match row.pop()? {
                Value::Int(n) => n,
                _ => return None,
            };
            // Lists and objects cannot be typed into a value box.
            match row.pop()? {
                Value::Null | Value::Json(_) => None,
                value => Some(Offered { value, datasets }),
            }
        })
        .collect();
    offered.sort_by(|a, b| {
        b.datasets
            .cmp(&a.datasets)
            .then_with(|| a.value.to_string().cmp(&b.value.to_string()))
    });
    offered.truncate(VALUES_OFFERED);
    Json(offered)
}

#[derive(serde::Deserialize)]
pub struct Request {
    text: String,
}

#[derive(serde::Serialize, Debug)]
pub struct Answer {
    columns: Vec<String>,
    /// At most `SHOWN` rows.
    rows: Vec<Vec<Value>>,
    /// Rows the query returned in all.
    total: usize,
    seconds: f64,
}

/// Why there is no result. `line` and `column` point into the text when the
/// text itself is at fault.
#[derive(serde::Serialize, Debug)]
pub struct Refusal {
    message: String,
    line: Option<usize>,
    column: Option<usize>,
}
type Refused = (StatusCode, Json<Refusal>);
fn refuse(status: StatusCode, message: impl Into<String>) -> Refused {
    (
        status,
        Json(Refusal {
            message: message.into(),
            line: None,
            column: None,
        }),
    )
}

/// The query in the address: `GET /api/query?q=<text>`.
#[derive(serde::Deserialize)]
pub struct Asked {
    #[serde(default)]
    q: String,
}

/// A query only reads, so it is a `GET`: that passes a gateway that lets
/// nothing else through. The answer is the registry at this moment, and no
/// cache may keep it.
pub async fn ask(
    slot: Extension<Slot>,
    service: State<Arc<DSFService>>,
    Query(asked): Query<Asked>,
) -> Response {
    let mut response = run(slot, service, Json(Request { text: asked.q }))
        .await
        .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The same for a text too long for an address, in the body.
pub async fn run(
    Extension(slot): Extension<Slot>,
    State(service): State<Arc<DSFService>>,
    Json(request): Json<Request>,
) -> Result<Json<Answer>, Refused> {
    // Parsed before the slot is taken: a typo costs nothing and waits for nobody.
    let plan = parse_text(&request.text).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            Json(Refusal {
                message: e.message,
                line: Some(e.line),
                column: Some(e.column),
            }),
        )
    })?;
    let Ok(permit) = slot.0.try_lock_owned() else {
        return Err(refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "Another query is running. Try again in a moment.",
        ));
    };
    let started = Instant::now();
    let found = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        service.collect_first(&plan, SHOWN, TIME_LIMIT)
    })
    .await
    .map_err(|e| {
        log::error!("Query task: {e}");
        refuse(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Could not run the query.",
        )
    })?;
    match found {
        Ok((table, total)) => Ok(Json(Answer {
            columns: table.columns,
            rows: table.rows,
            total,
            seconds: started.elapsed().as_secs_f64(),
        })),
        Err(e @ DsfError::QueryStopped { .. }) => {
            Err(refuse(StatusCode::REQUEST_TIMEOUT, e.to_string()))
        }
        // The plan was valid, so what is left is the registry: the scope asked
        // for is not configured, or may not be read.
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::InvalidInput
                    | std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::PermissionDenied
            ) =>
        {
            Err(refuse(StatusCode::BAD_REQUEST, e.to_string()))
        }
        Err(e) => {
            log::error!("Query: {e}");
            Err(refuse(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Could not run the query.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsf_core::{
        backend::{SqliteConfig, StackedBackend, StackedBackendConfig},
        service::RegisterOptions,
    };

    fn service(root: &std::path::Path, names: &[&str]) -> Arc<DSFService> {
        let cfg = SqliteConfig::new(root.join("registry.db"));
        let service =
            DSFService::new(StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap());
        for name in names {
            let path = root.join(name);
            std::fs::write(&path, "abc").unwrap();
            let options = RegisterOptions {
                name: (*name).into(),
                tag: "v1".into(),
                path,
                script_path: root.into(),
                ..Default::default()
            };
            service.register(options, None).unwrap();
        }
        Arc::new(service)
    }
    async fn ask(
        slot: &Slot,
        service: &Arc<DSFService>,
        text: &str,
    ) -> Result<Answer, (StatusCode, Refusal)> {
        let request = Request { text: text.into() };
        run(
            Extension(slot.clone()),
            State(service.clone()),
            Json(request),
        )
        .await
        .map(|answer| answer.0)
        .map_err(|(status, refusal)| (status, refusal.0))
    }

    #[tokio::test]
    async fn a_query_answers_with_rows_and_a_refused_text_with_its_position() {
        let root = tempfile::tempdir().unwrap();
        let service = service(root.path(), &["raw", "derived"]);
        let slot = Slot::default();

        let answer = ask(
            &slot,
            &service,
            r#"svc.datasets().filter(col("name") == "raw").select("id", "tag")"#,
        )
        .await
        .unwrap();
        assert_eq!(answer.columns, ["id", "tag"]);
        assert_eq!(
            serde_json::to_value(&answer.rows).unwrap(),
            serde_json::json!([["raw@v1", "v1"]])
        );
        assert_eq!(answer.total, 1);
        let answer = ask(&slot, &service, "svc.datasets().agg(n=count())")
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&answer.rows).unwrap(),
            serde_json::json!([[2]])
        );

        let (status, refusal) = ask(&slot, &service, "svc.datasets()\n  .filter(len(1))")
            .await
            .unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!((refusal.line, refusal.column), (Some(2), Some(11)));
        assert!(
            refusal.message.contains("unknown name len"),
            "{}",
            refusal.message
        );
        // A registry that is not configured is the reader's to fix, not a server fault.
        let (status, refusal) = ask(&slot, &service, r#"svc.datasets("global")"#)
            .await
            .unwrap_err();
        assert_eq!((status, refusal.line), (StatusCode::BAD_REQUEST, None));
    }

    #[tokio::test]
    async fn the_values_of_a_column_are_looked_up_without_taking_a_querys_turn() {
        let root = tempfile::tempdir().unwrap();
        let cfg = SqliteConfig::new(root.path().join("registry.db"));
        let service =
            DSFService::new(StackedBackend::new(StackedBackendConfig::new(cfg, vec![])).unwrap());
        for (name, venue) in [("a", "XNAS"), ("b", "XNYS"), ("c", "XNAS"), ("d", "")] {
            let path = root.path().join(name);
            std::fs::write(&path, "abc").unwrap();
            let extra = if venue.is_empty() {
                serde_json::json!({"tags": ["x"]})
            } else {
                serde_json::json!({"venue": venue, "tags": ["x"]})
            };
            let options = RegisterOptions {
                name: name.into(),
                tag: "v1".into(),
                path,
                script_path: root.path().into(),
                extra: extra.as_object().cloned().unwrap(),
                ..Default::default()
            };
            service.register(options, None).unwrap();
        }
        let service = Arc::new(service);
        let lookups = ValueSlot::default();
        let ask_values = |column: &str| {
            values(
                Extension(lookups.clone()),
                State(service.clone()),
                axum::extract::Query(ValuesOf {
                    column: column.into(),
                }),
            )
        };
        let shown = |offered: Json<Vec<Offered>>| -> Vec<(String, i64)> {
            offered
                .0
                .into_iter()
                .map(|o| (o.value.to_string(), o.datasets))
                .collect()
        };
        // Most used first; a dataset without the key and list values are left out.
        assert_eq!(
            shown(ask_values("extra.venue").await),
            [("XNAS".into(), 2), ("XNYS".into(), 1)]
        );
        assert_eq!(shown(ask_values("extra.tags").await), []);
        assert_eq!(shown(ask_values("tag").await), [("v1".into(), 4)]);
        // A column that does not exist offers nothing; it is not an error for the page.
        assert_eq!(shown(ask_values("nope").await), []);

        // While a lookup holds its slot, a query still runs; and the other way round.
        let queries = Slot::default();
        let looking = lookups.0.clone().try_lock_owned().unwrap();
        assert_eq!(
            ask(&queries, &service, "svc.datasets()")
                .await
                .unwrap()
                .total,
            4
        );
        assert_eq!(
            shown(ask_values("tag").await),
            [],
            "a second lookup gives way"
        );
        drop(looking);
        let running = queries.0.clone().try_lock_owned().unwrap();
        assert_eq!(shown(ask_values("tag").await), [("v1".into(), 4)]);
        drop(running);
    }

    #[tokio::test]
    async fn a_second_query_waits_its_turn_but_a_typo_is_answered_at_once() {
        let root = tempfile::tempdir().unwrap();
        let service = service(root.path(), &["raw"]);
        let slot = Slot::default();
        let running = slot.0.clone().try_lock_owned().unwrap();

        let (status, refusal) = ask(&slot, &service, "svc.datasets()").await.unwrap_err();
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert!(refusal.message.contains("Another query is running"));
        let (status, _) = ask(&slot, &service, "svc.dataset()").await.unwrap_err();
        assert_eq!(status, StatusCode::BAD_REQUEST);

        drop(running);
        assert_eq!(
            ask(&slot, &service, "svc.datasets()").await.unwrap().total,
            1
        );
    }

    #[tokio::test]
    async fn a_query_in_the_address_answers_like_one_in_the_body_and_is_not_kept() {
        let root = tempfile::tempdir().unwrap();
        let service = service(root.path(), &["raw", "derived"]);
        let slot = Slot::default();
        let text = r#"svc.datasets().filter(col("name") == "raw").select("id", "tag")"#;
        let get = |q: &str| {
            super::ask(
                Extension(slot.clone()),
                State(service.clone()),
                Query(Asked { q: q.into() }),
            )
        };

        let response = get(text).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        let answer: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let posted = ask(&slot, &service, text).await.unwrap();
        assert_eq!(answer["rows"], serde_json::to_value(&posted.rows).unwrap());
        assert_eq!(answer["total"], 1);

        // Without a text it is refused as an empty text is, and that is not kept either.
        let response = get("").await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        assert_eq!(
            ask(&slot, &service, "").await.unwrap_err().0,
            StatusCode::BAD_REQUEST
        );
    }
}
