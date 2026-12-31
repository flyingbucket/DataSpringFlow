use anyhow::{Context, Result, bail};
use dsf_core::{
    core::{DataSetVerifyRes, MetaData},
    merkle::{EntryType, Extra, FileRow, ProgressEvent},
    utils::{display_path, hashres_to_hex, now},
};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    fs::File,
    io::{self, IsTerminal, Write},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

pub fn progress() -> impl Fn(ProgressEvent) -> io::Result<()> + Sync {
    let tty = io::stderr().is_terminal();
    let last = Mutex::new(None::<Instant>);
    move |p| {
        let mut last = last
            .lock()
            .map_err(|_| io::Error::other("progress state failed"))?;
        let done = p.completed_files == p.total_files;
        let interval = if tty {
            Duration::from_millis(150)
        } else {
            Duration::from_secs(30)
        };
        if !done && last.is_some_and(|t| t.elapsed() < interval) {
            return Ok(());
        }
        let mut out = io::stderr().lock();
        if tty {
            let n = (p.completed_bytes as f64 * 24. / p.total_bytes.max(1) as f64) as usize;
            write!(out, "\r[{:<24}] ", "=".repeat(n.min(24)))?;
        }
        write!(
            out,
            "{} / {} files, {} / {} bytes ({} read)",
            p.completed_files, p.total_files, p.completed_bytes, p.total_bytes, p.bytes_read
        )?;
        if !tty || done {
            writeln!(out)?;
        }
        *last = if done { None } else { Some(Instant::now()) };
        Ok(())
    }
}

pub fn extras(pairs: Vec<String>, path: Option<PathBuf>) -> Result<Extra> {
    let mut map: Extra = match path {
        Some(p) => serde_json::from_reader(File::open(p)?)?,
        None => Extra::new(),
    };
    for pair in pairs {
        let (key, value) = pair.split_once('=').context("Expected key=value")?;
        if key.is_empty() {
            bail!("Empty metadata key")
        }
        map.insert(key.into(), Value::String(value.into()));
    }
    Ok(map)
}
pub fn promotions(results: &[dsf_core::service::PromoteResult], json: bool) -> Result<()> {
    use dsf_core::service::PromoteOutcome;
    let (mut moved, mut skipped, mut rejected) = (0, 0, 0);
    if json {
        println!("{}", serde_json::to_string(results)?);
    } else {
        println!("ID\tOUTCOME\tREASON");
    }
    for r in results {
        for warning in &r.warnings {
            eprintln!("Warning: {}: {warning}", r.id);
        }
        let status = match r.outcome {
            PromoteOutcome::Moved => {
                moved += 1;
                "moved"
            }
            PromoteOutcome::AlreadyGlobal => {
                skipped += 1;
                "already_global"
            }
            PromoteOutcome::Rejected => {
                rejected += 1;
                "rejected"
            }
        };
        if !json {
            println!("{}\t{status}\t{}", r.id, r.reason.as_deref().unwrap_or(""));
        }
    }
    eprintln!("moved={moved} already_global={skipped} rejected={rejected}");
    if rejected > 0 {
        bail!("{rejected} registration(s) rejected");
    }
    Ok(())
}

pub fn metadata(m: &MetaData) {
    println!(
        "id: {}\npath: {}\nhash: {} (Merkle v{})\nowner: {}\ndeps: {:?}\nfiles: {}  bytes: {}",
        m.id(),
        m.path.display(),
        m.hash,
        m.merkle_version,
        m.owner,
        m.dependencies,
        m.file_count.map_or("?".into(), |x| x.to_string()),
        m.total_bytes.map_or("?".into(), |x| x.to_string())
    );
    if m.sha256_enabled {
        println!("file SHA-256: enabled");
    }
    let time = |t: Option<i64>| {
        t.and_then(|x| jiff::Timestamp::from_second(x).ok())
            .map_or("unknown".into(), |x| x.to_string())
    };
    println!(
        "created: {}  updated: {}\nscript: {}  hash: {}  commit: {}\ndescription: {}\nextra: {}",
        time(m.created_at),
        time(m.updated_at),
        m.script_path.display(),
        m.script_hash.as_deref().unwrap_or("-"),
        m.script_commit.as_deref().unwrap_or("-"),
        m.description_path.display(),
        Value::Object(m.extra.clone())
    );
    println!(
        "last verification: {} {} {}\nactivity: {}",
        time(m.last_verified_at),
        m.last_verify_status.as_deref().unwrap_or("unverified"),
        m.last_verify_mode.as_deref().unwrap_or(""),
        m.busy_status
    );
    if let Some(t) = m.busy_since {
        println!(
            "held by {} since {} ({}s)",
            m.busy_owner.as_deref().unwrap_or("unknown"),
            time(Some(t)),
            now() - t
        );
    }
}
pub fn verification(id: &str, res: &DataSetVerifyRes) {
    crate::utils::print_query(id, res.status, &res.dep_status);
    println!("mode: {}", res.mode.as_str());
    if let Some(diff) = &res.diff {
        for (title, paths) in [
            ("Added", &diff.added),
            ("Removed", &diff.removed),
            ("Type changed", &diff.type_changed),
        ] {
            println!("{title} ({})", paths.len());
            for path in paths.iter().take(50) {
                println!("  {path}")
            }
        }
        println!("Modified ({})", diff.modified.len());
        for f in diff.modified.iter().take(50) {
            println!("  {}  {} -> {} bytes", f.path, f.old_size, f.new_size);
        }
    }
}
#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Format {
    Csv,
    Jsonl,
}

fn csv(out: &mut impl Write, values: impl IntoIterator<Item = String>) -> io::Result<()> {
    for (i, value) in values.into_iter().enumerate() {
        if i != 0 {
            write!(out, ",")?
        }
        write!(out, "\"{}\"", value.replace('"', "\"\""))?;
    }
    writeln!(out)
}
pub fn export(
    meta: &MetaData,
    files: Vec<FileRow>,
    format: Format,
    output: Option<PathBuf>,
) -> Result<()> {
    let mut out = io::BufWriter::new(match output {
        Some(path) => Box::new(File::create(path)?) as Box<dyn Write>,
        None => Box::new(io::stdout()),
    });
    let header = json!({"dataset_id":meta.id(),"root_hash":meta.hash,"merkle_version":meta.merkle_version,"exported_at":jiff::Timestamp::now().to_string()});
    let files = files
        .into_iter()
        .filter(|r| r.is_payload())
        .collect::<Vec<_>>();
    let keys: BTreeSet<_> = files.iter().flat_map(|r| r.extra.keys()).collect();
    // Present only for registrations made from a file list.
    let origins = meta.merkle_version == dsf_core::merkle::SHA256_LEAVES;
    match format {
        Format::Csv => {
            writeln!(out, "# {header}")?;
            csv(
                &mut out,
                ["path", "type", "size", "mtime", "content_hash"]
                    .map(str::to_owned)
                    .into_iter()
                    .chain(meta.sha256_enabled.then(|| "sha256".to_owned()))
                    .chain(
                        origins
                            .then(|| ["digest_origin", "digest_source"].map(str::to_owned))
                            .into_iter()
                            .flatten(),
                    )
                    .chain(keys.iter().map(|k| format!("extra.{k}"))),
            )?;
        }
        Format::Jsonl => writeln!(out, "{}", json!({"_meta":header}))?,
    }
    for row in &files {
        let time = jiff::Timestamp::from_nanosecond(i128::from(row.mtime_ns))?.to_string();
        let path = display_path(&row.rel_path);
        let kind = if row.entry_type == EntryType::Symlink {
            "symlink"
        } else {
            "file"
        };
        let hash = hashres_to_hex(row.content_hash);
        let sha256 = row.sha256.map(hashres_to_hex);
        match format {
            Format::Csv => csv(
                &mut out,
                [path, kind.into(), row.size.to_string(), time, hash]
                    .into_iter()
                    .chain(meta.sha256_enabled.then(|| sha256.unwrap_or_default()))
                    .chain(
                        origins
                            .then(|| {
                                [
                                    row.origin
                                        .map(|o| o.as_str().to_owned())
                                        .unwrap_or_default(),
                                    row.source.clone().unwrap_or_default(),
                                ]
                            })
                            .into_iter()
                            .flatten(),
                    )
                    .chain(keys.iter().map(|k| match row.extra.get(*k) {
                        None => String::new(),
                        Some(Value::String(s)) => s.clone(),
                        Some(v) => v.to_string(),
                    })),
            )?,
            Format::Jsonl => {
                let mut item = json!({"path":path,"type":kind,"size":row.size,"mtime":time,"content_hash":hash});
                if meta.sha256_enabled {
                    item["sha256"] = json!(sha256);
                }
                if origins {
                    item["digest_origin"] = json!(row.origin.map(|o| o.as_str()));
                    item["digest_source"] = json!(row.source);
                }
                for (key, value) in &row.extra {
                    item[format!("extra.{key}")] = value.clone();
                }
                writeln!(out, "{item}")?;
            }
        }
    }
    out.flush()?;
    Ok(())
}
