//! What a condition can be about: the columns of a dataset and the keys of the
//! extra metadata that occur in the registry. The condition builder offers them.
use crate::registry::Registry;
use dsf_core::query::{Source, columns, extra_column};
use serde::Serialize;
use std::collections::HashMap;

/// Keys offered at most, the most used first. A registry whose datasets each
/// carry their own keys would otherwise fill the page.
const MAX_KEYS: usize = 400;
/// Nested objects are followed this deep.
const MAX_DEPTH: usize = 6;
const TIMES: [&str; 3] = ["created_at", "updated_at", "last_verified_at"];

#[derive(Serialize, Debug, PartialEq)]
pub struct Field {
    /// As written in `col("…")`.
    pub column: String,
    /// `text`, `number`, `bool`, `array`, `time` or, for a key whose values
    /// differ in kind, `mixed`.
    pub kind: &'static str,
    /// Datasets that have a value for it; `None` for a column every dataset has.
    pub datasets: Option<usize>,
}

fn walk(
    value: &serde_json::Value,
    path: &mut Vec<String>,
    seen: &mut Vec<(Vec<String>, &'static str)>,
) {
    let kind = match value {
        serde_json::Value::Object(map) if path.len() < MAX_DEPTH => {
            for (key, value) in map {
                path.push(key.clone());
                walk(value, path, seen);
                path.pop();
            }
            return;
        }
        // Deeper objects are not offered key by key.
        serde_json::Value::Object(_) | serde_json::Value::Null => return,
        serde_json::Value::Bool(_) => "bool",
        serde_json::Value::Number(_) => "number",
        serde_json::Value::String(_) => "text",
        serde_json::Value::Array(_) => "array",
    };
    seen.push((path.clone(), kind));
}

pub fn fields(registry: &Registry) -> Vec<Field> {
    let mut out: Vec<Field> = columns(Source::Datasets)
        .into_iter()
        // The whole of `extra` is offered key by key below.
        .filter(|(_, kind)| *kind != "object")
        .map(|(column, kind)| Field {
            kind: if TIMES.contains(&column.as_str()) {
                "time"
            } else {
                kind
            },
            column,
            datasets: None,
        })
        .collect();
    let mut keys: HashMap<Vec<String>, (usize, &'static str)> = HashMap::new();
    for dataset in &registry.datasets {
        let mut seen = Vec::new();
        for (key, value) in &dataset.extra {
            walk(value, &mut vec![key.clone()], &mut seen);
        }
        for (path, kind) in seen {
            let entry = keys.entry(path).or_insert((0, kind));
            entry.0 += 1;
            if entry.1 != kind {
                entry.1 = "mixed";
            }
        }
    }
    let mut keys: Vec<Field> = keys
        .into_iter()
        .filter_map(|(path, (datasets, kind))| {
            Some(Field {
                column: extra_column(&path)?,
                kind,
                datasets: Some(datasets),
            })
        })
        .collect();
    keys.sort_by(|a, b| {
        b.datasets
            .cmp(&a.datasets)
            .then_with(|| a.column.cmp(&b.column))
    });
    keys.truncate(MAX_KEYS);
    out.extend(keys);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dsf_core::backend::{BackendAddr, ScopedMetaData};
    use dsf_core::core::MetaData;

    fn row(name: &str, extra: serde_json::Value) -> ScopedMetaData {
        ScopedMetaData(
            BackendAddr::Private {
                username: "alice".into(),
            },
            MetaData {
                name: name.into(),
                tag: "v1".into(),
                extra: extra.as_object().cloned().unwrap_or_default(),
                ..Default::default()
            },
        )
    }

    #[test]
    fn offers_the_columns_and_the_keys_that_occur_most_used_first() {
        let registry = Registry::new(vec![
            row(
                "a",
                serde_json::json!({"market": {"venue": "XNAS", "depth": 10}, "symbols": ["A"], "a.b": true, "note": null}),
            ),
            row(
                "b",
                serde_json::json!({"market": {"venue": "XNYS", "depth": "full"}, "symbols": ["B"]}),
            ),
            row(
                "c",
                serde_json::json!({"market": {"venue": "XNAS"}, "bad\"key": 1}),
            ),
        ]);
        let found = fields(&registry);
        let column = |name: &str| found.iter().find(|f| f.column == name);
        assert_eq!(
            found[0],
            Field {
                column: "id".into(),
                kind: "text",
                datasets: None
            }
        );
        assert_eq!(column("total_bytes").unwrap().kind, "number");
        assert_eq!(column("created_at").unwrap().kind, "time");
        assert!(column("extra").is_none());

        let keys: Vec<_> = found
            .iter()
            .filter(|f| f.datasets.is_some())
            .map(|f| (f.column.as_str(), f.kind, f.datasets.unwrap()))
            .collect();
        assert_eq!(
            keys,
            [
                ("extra.market.venue", "text", 3),
                ("extra.market.depth", "mixed", 2),
                ("extra.symbols", "array", 2),
                // A key with a dot is quoted, as col() wants it.
                ("extra.\"a.b\"", "bool", 1),
            ]
        );
        // Every offered column is one the parser accepts.
        for field in &found {
            let text = format!("svc.datasets().filter(col({:?}).is_null())", field.column);
            dsf_core::query::parse_text(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        }
    }
}
