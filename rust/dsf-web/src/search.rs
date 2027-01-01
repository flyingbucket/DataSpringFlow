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
        }
    }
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
