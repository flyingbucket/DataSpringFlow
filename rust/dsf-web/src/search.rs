//! Text the search box looks through besides the ID and the owner: the extra
//! metadata and the description of every dataset.
//!
//! Descriptions are files, so their text is kept between requests and a file is
//! read again only after it changed. A search never reads a file per keystroke.
use crate::registry::Dataset;
use dsf_core::merkle::Extra;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long the kept text answers searches before the registry is compared again.
const FRESH: Duration = Duration::from_secs(30);
/// Description text kept per dataset. A longer file is searched up to here.
const INDEXED: usize = 32 * 1024;
/// Words this long or longer are looked up with a typo allowed.
const TOLERANT_FROM: usize = 4;
/// Spellings tried in place of one word that matched nothing.
const NEAR: usize = 8;

/// The searchable text of one dataset, lowercased.
pub struct Entry {
    /// One `path=value` line per leaf of the extra metadata, with dots between
    /// nested keys.
    extra: String,
    description: Arc<str>,
    source: Option<(PathBuf, SystemTime, u64)>,
}

/// The text of every dataset at one moment, and the words that occur in it.
#[derive(Default)]
pub struct Snapshot {
    entries: HashMap<String, Entry>,
    vocabulary: Vec<String>,
    /// Dataset IDs in registry order, as written.
    ids: Vec<String>,
    /// The keys of the extra metadata, the most used first.
    keys: Vec<Key>,
}

/// One key of the extra metadata, and the values it takes.
struct Key {
    /// Keys from the top down joined by dots, as written and lowercased.
    path: String,
    lower: String,
    datasets: usize,
    /// The most frequent values as written, with how many datasets hold each.
    values: Vec<(String, usize)>,
}

/// Values remembered per key. A key that holds something different in every
/// dataset, such as a job number, is not worth completing.
const MAX_VALUES: usize = 300;

/// What the search box can offer for the word being typed.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Suggestion {
    /// The word to put in place of the one being typed.
    pub text: String,
    /// `dataset`, `key`, `value` or `spelling`.
    pub kind: &'static str,
    /// Datasets behind a key or a value.
    pub datasets: Option<usize>,
}

#[derive(Default)]
pub struct Index(Mutex<Option<(Instant, Arc<Snapshot>)>>);

fn flatten(prefix: &str, value: &serde_json::Value, out: &mut String) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                let path = if prefix.is_empty() {
                    key.to_lowercase()
                } else {
                    format!("{prefix}.{}", key.to_lowercase())
                };
                flatten(&path, value, out);
            }
        }
        serde_json::Value::Array(items) => items.iter().for_each(|item| flatten(prefix, item, out)),
        serde_json::Value::String(text) => out.push_str(&format!(
            "{prefix}={}\n",
            text.to_lowercase().replace('\n', " ")
        )),
        serde_json::Value::Null => {}
        other => out.push_str(&format!("{prefix}={other}\n")),
    }
}

fn extra_lines(extra: &Extra) -> String {
    let mut out = String::new();
    for (key, value) in extra {
        flatten(&key.to_lowercase(), value, &mut out);
    }
    out
}

/// Plain words worth correcting a typo towards: not hashes, not fragments.
fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| (TOLERANT_FROM..=32).contains(&word.len()))
}

impl Index {
    /// The text kept, when it is recent enough to answer without the registry.
    pub fn fresh(&self) -> Option<Arc<Snapshot>> {
        let kept = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        kept.as_ref()
            .filter(|(built, _)| built.elapsed() < FRESH)
            .map(|(_, snapshot)| snapshot.clone())
    }

    /// The text to search, compared with the registry at most every `FRESH`.
    pub fn snapshot(&self, datasets: &[Dataset]) -> Arc<Snapshot> {
        // Held while building: two searches arriving together read the files once.
        let mut kept = self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((built, snapshot)) = kept.as_ref()
            && built.elapsed() < FRESH
        {
            return snapshot.clone();
        }
        let before = kept
            .take()
            .map(|(_, snapshot)| snapshot)
            .unwrap_or_default();
        let snapshot = Arc::new(Snapshot::build(datasets, &before));
        *kept = Some((Instant::now(), snapshot.clone()));
        snapshot
    }
}

impl Snapshot {
    fn build(datasets: &[Dataset], before: &Snapshot) -> Self {
        let mut vocabulary = HashSet::new();
        let mut entries = HashMap::with_capacity(datasets.len());
        for dataset in datasets {
            let source = std::fs::symlink_metadata(&dataset.description_path)
                .ok()
                .filter(|meta| meta.is_file())
                .and_then(|meta| {
                    Some((
                        dataset.description_path.clone(),
                        meta.modified().ok()?,
                        meta.len(),
                    ))
                });
            let description = match before.entries.get(&dataset.id) {
                // Same file, same time, same size: the text kept is still its text.
                Some(old) if source.is_some() && old.source == source => old.description.clone(),
                _ if source.is_some() => {
                    let mut text = crate::description::text(&dataset.description_path)
                        .unwrap_or_default()
                        .to_lowercase();
                    let mut end = text.len().min(INDEXED);
                    while !text.is_char_boundary(end) {
                        end -= 1;
                    }
                    text.truncate(end);
                    text.into()
                }
                _ => "".into(),
            };
            let extra = extra_lines(&dataset.extra);
            let id = dataset.id.to_lowercase();
            let owner = dataset.owner.to_lowercase();
            for word in [&id, &owner, &extra, &*description]
                .into_iter()
                .flat_map(|t| words(t))
            {
                if !vocabulary.contains(word) {
                    vocabulary.insert(word.to_owned());
                }
            }
            entries.insert(
                dataset.id.clone(),
                Entry {
                    extra,
                    description,
                    source,
                },
            );
        }
        let mut vocabulary: Vec<String> = vocabulary.into_iter().collect();
        vocabulary.sort_unstable();
        Self {
            entries,
            vocabulary,
            ids: datasets.iter().map(|d| d.id.clone()).collect(),
            keys: keys(datasets),
        }
    }

    /// Completions for the last word of `typed`: dataset IDs and metadata keys
    /// that contain it, after `key:` the values of that key, and a nearby
    /// spelling when the word occurs nowhere.
    pub fn suggest(&self, typed: &str) -> Vec<Suggestion> {
        // A finished word, or none, has nothing to complete.
        let Some(word) = typed.split(' ').next_back().filter(|w| !w.is_empty()) else {
            return Vec::new();
        };
        let word = word.to_lowercase();
        if let Some((key, value)) = word.split_once(':') {
            // The values of every key this names: `venue` and `market.venue` alike.
            let mut found: Vec<(&str, &str, usize)> = Vec::new();
            for named in self.keys.iter().filter(|k| names(&k.lower, key)) {
                let last = named.path.rsplit('.').next().unwrap_or(&named.path);
                for (held, datasets) in &named.values {
                    // A value with a space cannot be typed as one word of a search.
                    if held.to_lowercase().contains(value) && !held.contains(char::is_whitespace) {
                        found.push((last, held, *datasets));
                    }
                }
            }
            found.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(b.1)));
            found.dedup_by(|a, b| a.1.eq_ignore_ascii_case(b.1));
            return found
                .into_iter()
                .take(SUGGESTED_VALUES)
                .map(|(key, value, datasets)| Suggestion {
                    text: format!("{key}:{value}"),
                    kind: "value",
                    datasets: Some(datasets),
                })
                .collect();
        }
        let mut out: Vec<Suggestion> = Vec::new();
        let mut seen = HashSet::new();
        for key in &self.keys {
            let last = key.path.rsplit('.').next().unwrap_or(&key.path);
            // Keys are offered by their last part, which is what a search matches.
            if last.to_lowercase().contains(&word) && seen.insert(last.to_lowercase()) {
                out.push(Suggestion {
                    text: format!("{last}:"),
                    kind: "key",
                    datasets: Some(key.datasets),
                });
            }
            if out.len() == SUGGESTED_KEYS {
                break;
            }
        }
        let ids = self
            .ids
            .iter()
            .filter(|id| id.to_lowercase().contains(&word))
            .take(SUGGESTED_IDS);
        out.extend(ids.map(|id| Suggestion {
            text: id.clone(),
            kind: "dataset",
            datasets: None,
        }));
        // Nothing holds the word as typed: offer what it may have been meant to be.
        if out.is_empty() && !self.occurs(&word) {
            let near = Query::parse(&word).tolerant(self);
            out.extend(
                near.0
                    .into_iter()
                    .flat_map(|w| w.near)
                    .take(3)
                    .map(|text| Suggestion {
                        text,
                        kind: "spelling",
                        datasets: None,
                    }),
            );
        }
        out
    }

    fn occurs(&self, word: &str) -> bool {
        self.entries
            .values()
            .any(|entry| entry.extra.contains(word) || entry.description.contains(word))
    }
}

const SUGGESTED_KEYS: usize = 4;
const SUGGESTED_IDS: usize = 6;
const SUGGESTED_VALUES: usize = 10;

/// Whether a search word `key` names the metadata key at `path`: the whole
/// path or its last parts, as `Entry::pair` matches.
fn names(path: &str, key: &str) -> bool {
    path == key
        || path
            .strip_suffix(key)
            .is_some_and(|rest| rest.ends_with('.'))
}

/// A leaf value as a reader would type it.
fn shown(value: &serde_json::Value) -> Option<String> {
    match value {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(_) | serde_json::Value::Bool(_) => Some(value.to_string()),
        _ => None,
    }
}

fn leaves(prefix: &str, value: &serde_json::Value, out: &mut HashSet<(String, Option<String>)>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, value) in map {
                leaves(&format!("{prefix}.{key}"), value, out);
            }
        }
        serde_json::Value::Array(items) => {
            out.insert((prefix.to_owned(), None));
            for item in items {
                leaves(prefix, item, out);
            }
        }
        serde_json::Value::Null => {}
        leaf => {
            out.insert((prefix.to_owned(), None));
            out.insert((prefix.to_owned(), shown(leaf)));
        }
    }
}

/// Every key of the extra metadata with its most frequent values.
fn keys(datasets: &[Dataset]) -> Vec<Key> {
    let mut counts: HashMap<String, (usize, HashMap<String, usize>)> = HashMap::new();
    for dataset in datasets {
        // Once per dataset, however often a list repeats a value.
        let mut found = HashSet::new();
        for (key, value) in &dataset.extra {
            leaves(key, value, &mut found);
        }
        for (path, value) in found {
            let entry = counts.entry(path).or_default();
            match value {
                None => entry.0 += 1,
                Some(value) if entry.1.len() < MAX_VALUES || entry.1.contains_key(&value) => {
                    *entry.1.entry(value).or_default() += 1;
                }
                Some(_) => {}
            }
        }
    }
    let mut keys: Vec<Key> = counts
        .into_iter()
        .map(|(path, (datasets, values))| {
            let mut values: Vec<(String, usize)> = values.into_iter().collect();
            values.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            Key {
                lower: path.to_lowercase(),
                path,
                datasets,
                values,
            }
        })
        .collect();
    keys.sort_by(|a, b| {
        b.datasets
            .cmp(&a.datasets)
            .then_with(|| a.path.cmp(&b.path))
    });
    keys
}

/// Whether `a` becomes `b` with at most `limit` single-character edits.
fn within(a: &[u8], b: &[u8], limit: usize) -> bool {
    if a.len().abs_diff(b.len()) > limit {
        return false;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        let mut least = row[0];
        for (j, y) in b.iter().enumerate() {
            let next = (diagonal + usize::from(x != y))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diagonal = row[j + 1];
            row[j + 1] = next;
            least = least.min(next);
        }
        if least > limit {
            return false;
        }
    }
    row[b.len()] <= limit
}

struct Word {
    text: String,
    /// `key:value`, matched against the extra metadata only.
    pair: Option<(String, String)>,
    /// Other spellings, tried when the search as typed finds nothing.
    near: Vec<String>,
}

/// What the search box holds: every word must match, in any order.
pub struct Query(Vec<Word>);

impl Query {
    pub fn parse(q: &str) -> Self {
        Self(
            q.split_whitespace()
                .map(|word| {
                    let text = word.to_lowercase();
                    let pair = text
                        .split_once(':')
                        .filter(|(key, value)| {
                            !value.is_empty()
                                && !key.is_empty()
                                && key.chars().all(|c| {
                                    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
                                })
                        })
                        .map(|(key, value)| (key.to_owned(), value.to_owned()));
                    Word {
                        text,
                        pair,
                        near: Vec::new(),
                    }
                })
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Allow one typo in a word of 4 to 7 letters and two in a longer one, by
    /// also accepting the words of the registry that are that close.
    pub fn tolerant(mut self, snapshot: &Snapshot) -> Self {
        for word in &mut self.0 {
            let typed = word.text.as_bytes();
            if typed.len() < TOLERANT_FROM || !typed.iter().all(u8::is_ascii_alphanumeric) {
                continue;
            }
            let limit = if typed.len() < 8 { 1 } else { 2 };
            word.near = snapshot
                .vocabulary
                .iter()
                .filter(|known| within(typed, known.as_bytes(), limit))
                .take(NEAR)
                .cloned()
                .collect();
        }
        self
    }

    /// How well a dataset answers the search: 0 by its ID or owner, 1 by its
    /// metadata or description, `None` when some word matches nothing.
    pub fn rank(&self, dataset: &Dataset, snapshot: Option<&Snapshot>) -> Option<u8> {
        let id = dataset.id.to_lowercase();
        let owner = dataset.owner.to_lowercase();
        let entry = snapshot.and_then(|snapshot| snapshot.entries.get(&dataset.id));
        let mut rank = 0;
        for word in &self.0 {
            let spellings = || std::iter::once(&word.text).chain(&word.near);
            let found = if spellings()
                .any(|s| id.contains(s.as_str()) || owner.contains(s.as_str()))
            {
                0
            } else if entry.is_some_and(|entry| {
                word.pair
                    .as_ref()
                    .is_some_and(|(key, value)| entry.pair(key, value))
                    || spellings().any(|s| {
                        entry.extra.contains(s.as_str()) || entry.description.contains(s.as_str())
                    })
            }) {
                1
            } else {
                return None;
            };
            rank = rank.max(found);
        }
        Some(rank)
    }
}

impl Entry {
    /// Whether some leaf of the extra metadata named `key`, or ending in
    /// `.key`, holds `value`.
    fn pair(&self, key: &str, value: &str) -> bool {
        self.extra.lines().any(|line| {
            line.split_once('=').is_some_and(|(path, held)| {
                (path == key
                    || path
                        .strip_suffix(key)
                        .is_some_and(|rest| rest.ends_with('.')))
                    && held.contains(value)
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{Find, Registry};
    use dsf_core::backend::{BackendAddr, ScopedMetaData};
    use dsf_core::core::MetaData;
    use std::fs;
    use std::path::Path;

    fn row(name: &str, extra: serde_json::Value, description: &Path) -> ScopedMetaData {
        ScopedMetaData(
            BackendAddr::Private {
                username: "alice".into(),
            },
            MetaData {
                name: name.into(),
                tag: "v1".into(),
                owner: "alice".into(),
                extra: extra.as_object().cloned().unwrap_or_default(),
                description_path: description.into(),
                ..Default::default()
            },
        )
    }

    fn found(registry: &Registry, snapshot: Option<&Snapshot>, q: &str) -> Vec<String> {
        let find = Find {
            q: q.into(),
            ..Default::default()
        };
        let (items, total) = registry.page(&find, 10, snapshot);
        assert_eq!(items.len(), total);
        items.into_iter().map(|d| d.name).collect()
    }

    #[test]
    fn words_match_descriptions_and_metadata_in_any_order_and_pairs_name_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let orders = dir.path().join("orders.md");
        fs::write(
            &orders,
            "# Orders\n\nNasdaq TotalView order book, 逐笔委托。",
        )
        .unwrap();
        let registry = Registry::new(vec![
            row(
                "orders",
                serde_json::json!({"market": {"venue": "XNAS", "book_depth": 10}, "symbols": ["AAPL", "MSFT"]}),
                &orders,
            ),
            row(
                "venue_notes",
                serde_json::json!({"note": "about venues"}),
                Path::new(""),
            ),
            row(
                "plain",
                serde_json::json!({}),
                &dir.path().join("missing.md"),
            ),
        ]);
        let index = Index::default();
        let snapshot = index.snapshot(&registry.datasets);
        let text = Some(&*snapshot);

        assert_eq!(
            found(&registry, text, ""),
            ["orders", "venue_notes", "plain"]
        );
        assert_eq!(found(&registry, text, "TOTALVIEW"), ["orders"]);
        assert_eq!(found(&registry, text, "逐笔"), ["orders"]);
        assert_eq!(found(&registry, text, "book nasdaq"), ["orders"]);
        assert_eq!(found(&registry, text, "nasdaq absent"), [] as [&str; 0]);
        assert_eq!(found(&registry, text, "msft"), ["orders"]);
        // The ID answers before the metadata does.
        assert_eq!(found(&registry, text, "venue"), ["venue_notes", "orders"]);
        // A pair names the key: the note that merely mentions venues is not meant.
        assert_eq!(found(&registry, text, "venue:xnas"), ["orders"]);
        assert_eq!(found(&registry, text, "market.venue:XNAS"), ["orders"]);
        assert_eq!(found(&registry, text, "book_depth:10"), ["orders"]);
        assert_eq!(found(&registry, text, "symbols:aapl alice"), ["orders"]);
        assert_eq!(found(&registry, text, "venue:xnys"), [] as [&str; 0]);
        assert_eq!(found(&registry, text, "enue:xnas"), [] as [&str; 0]);
        // Without the text only the ID and the owner answer, as before.
        assert_eq!(found(&registry, None, "totalview"), [] as [&str; 0]);
        assert_eq!(found(&registry, None, "alice plain"), ["plain"]);
    }

    #[test]
    fn the_word_being_typed_is_completed_from_ids_keys_values_and_spellings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        fs::write(&path, "Consolidated quotes").unwrap();
        let market = |venue: &str, kind: &str| serde_json::json!({"market": {"venue": venue, "data_type": kind}});
        let mut rows = vec![
            row("nasdaq_orders", market("XNAS", "orders"), &path),
            row("nasdaq_depth", market("XNAS", "depth"), Path::new("")),
            row("nyse_orders", market("XNYS", "orders"), Path::new("")),
            row(
                "other",
                serde_json::json!({"venue": "local desk", "symbols": ["AAPL", "AAPL", "MSFT"], "job": 7}),
                Path::new(""),
            ),
        ];
        rows.extend((0..MAX_VALUES + 5).map(|i| {
            row(
                &format!("n{i}"),
                serde_json::json!({"serial": format!("s{i}")}),
                Path::new(""),
            )
        }));
        let registry = Registry::new(rows);
        let snapshot = Index::default().snapshot(&registry.datasets);
        let offered = |typed: &str| -> Vec<(String, &'static str, Option<usize>)> {
            snapshot
                .suggest(typed)
                .into_iter()
                .map(|s| (s.text, s.kind, s.datasets))
                .collect()
        };
        let texts =
            |typed: &str| -> Vec<String> { offered(typed).into_iter().map(|s| s.0).collect() };

        // Keys by their last part, then the IDs that contain the word.
        assert_eq!(offered("ven"), [("venue:".into(), "key", Some(3))]);
        assert_eq!(texts("ORD"), ["nasdaq_orders@v1", "nyse_orders@v1"]);
        assert_eq!(
            texts("first nasdaq"),
            ["nasdaq_orders@v1", "nasdaq_depth@v1"]
        );
        // After the colon, the values of every key the word names, most used first.
        assert_eq!(
            offered("venue:"),
            [
                ("venue:XNAS".into(), "value", Some(2)),
                ("venue:XNYS".into(), "value", Some(1))
            ]
        );
        assert_eq!(texts("market.venue:xny"), ["venue:XNYS"]);
        assert_eq!(texts("data_type:o"), ["data_type:orders"]);
        // Each value once per dataset; numbers as typed.
        assert_eq!(
            offered("symbols:")[0],
            ("symbols:AAPL".into(), "value", Some(1))
        );
        assert_eq!(texts("job:"), ["job:7"]);
        assert_eq!(texts("nokey:x"), [] as [&str; 0]);
        // A word that occurs nowhere gets a nearby spelling; one that occurs gets none.
        assert_eq!(
            offered("consolidatde"),
            [("consolidated".into(), "spelling", None)]
        );
        assert_eq!(texts("consolidated"), [] as [&str; 0]);
        // Nothing to complete after a space or in an empty box.
        assert_eq!(texts("venue:XNAS "), [] as [&str; 0]);
        assert_eq!(texts(""), [] as [&str; 0]);
        // Bounded: IDs, and the values remembered for a key that never repeats.
        assert_eq!(
            texts("n").iter().filter(|t| t.ends_with("@v1")).count(),
            SUGGESTED_IDS
        );
        assert_eq!(texts("serial:").len(), SUGGESTED_VALUES);
        assert_eq!(
            snapshot
                .keys
                .iter()
                .find(|k| k.path == "serial")
                .unwrap()
                .values
                .len(),
            MAX_VALUES
        );
    }

    #[test]
    fn a_typo_is_forgiven_only_when_the_search_as_typed_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        fs::write(&path, "Consolidated quotes and imbalance messages").unwrap();
        let registry = Registry::new(vec![
            row("quotes", serde_json::json!({}), &path),
            row("quote_archive", serde_json::json!({}), Path::new("")),
        ]);
        let snapshot = Index::default().snapshot(&registry.datasets);
        let text = Some(&*snapshot);
        assert_eq!(found(&registry, text, "imbalence"), ["quotes"]);
        assert_eq!(found(&registry, text, "consolidatde"), ["quotes"]);
        // One edit away from "quote", which both names hold.
        assert_eq!(
            found(&registry, text, "quotse"),
            ["quotes", "quote_archive"]
        );
        // Three letters are too few to guess from, and three edits too many.
        assert_eq!(found(&registry, text, "quo"), ["quotes", "quote_archive"]);
        assert_eq!(found(&registry, text, "qut"), [] as [&str; 0]);
        assert_eq!(found(&registry, text, "imbxxxnce"), [] as [&str; 0]);
        // An exact answer is not widened by nearby words.
        assert_eq!(found(&registry, text, "quote_archive"), ["quote_archive"]);

        assert!(within(b"abcd", b"abcd", 0));
        assert!(within(b"abcd", b"abd", 1) && within(b"abcd", b"abxcd", 1));
        // Two letters swapped count as two edits.
        assert!(!within(b"abcd", b"bacd", 1) && within(b"abcd", b"bacd", 2));
        assert!(!within(b"kitten", b"sitting", 2) && within(b"kitten", b"sitting", 3));
        assert!(!within(b"abcd", b"abcdefg", 2));
    }

    #[test]
    fn a_description_is_read_again_only_after_it_changed_and_never_through_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        fs::write(&path, "first wording").unwrap();
        let secret = dir.path().join("secret.md");
        fs::write(&secret, "confidential").unwrap();
        let link = dir.path().join("link.md");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let long = dir.path().join("long.md");
        fs::write(&long, format!("{}needle", "é".repeat(INDEXED))).unwrap();
        let registry = Registry::new(vec![
            row("a", serde_json::json!({}), &path),
            row("linked", serde_json::json!({}), &link),
            row("long", serde_json::json!({}), &long),
        ]);
        let first = Snapshot::build(&registry.datasets, &Snapshot::default());
        assert!(first.entries["a@v1"].description.contains("first"));
        assert_eq!(&*first.entries["linked@v1"].description, "");
        // Text past the kept length is not searched, and the cut is on a character.
        assert!(!first.entries["long@v1"].description.contains("needle"));
        assert!(first.entries["long@v1"].description.len() <= INDEXED);

        let same = Snapshot::build(&registry.datasets, &first);
        assert!(Arc::ptr_eq(
            &first.entries["a@v1"].description,
            &same.entries["a@v1"].description
        ));

        fs::write(&path, "second wording, longer").unwrap();
        let changed = Snapshot::build(&registry.datasets, &same);
        assert!(changed.entries["a@v1"].description.contains("second"));

        // Within the freshness window the index answers from what it kept.
        let index = Index::default();
        let kept = index.snapshot(&registry.datasets);
        fs::write(&path, "third").unwrap();
        assert!(Arc::ptr_eq(&kept, &index.snapshot(&registry.datasets)));
    }
}
