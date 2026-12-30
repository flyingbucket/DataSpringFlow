use anyhow::{Result, bail};
use dsf_core::{
    DsfError,
    backend::BackendAddr,
    merkle::HashOptions,
    service::{DSFService, DepsCheck, RegisterOptions},
};
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
};

/// Schedule one dependency layer at a time. Each registration receives an
/// explicit share of the same file-reader budget, including dependency checks.
pub fn register(
    svc: &DSFService,
    path: &Path,
    target: Option<&BackendAddr>,
    options: HashOptions<'_>,
    overwrite: bool,
    sha256: bool,
    check: Option<DepsCheck>,
) -> Result<()> {
    let jobs = options.jobs.unwrap_or_else(|| svc.jobs()).max(1);
    let mut pending = Vec::new();
    let mut results = Vec::new();
    let mut ids = HashSet::new();
    for (i, line) in BufReader::new(File::open(path)?).lines().enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let mut row: RegisterOptions = match serde_json::from_str(&line) {
            Ok(row) => row,
            Err(e) => {
                results.push(json!({"line":i+1,"outcome":"failed","reason":e.to_string()}));
                continue;
            }
        };
        let id = format!("{}@{}", row.name, row.tag);
        if !ids.insert(id.clone()) {
            results.push(
                json!({"line":i+1,"id":id,"outcome":"failed","reason":"duplicate ID in manifest"}),
            );
            continue;
        }
        row.overwrite = overwrite;
        row.sha256 |= sha256;
        if let Some(check) = check {
            row.deps_check = check;
        }
        pending.push((i + 1, id, row));
    }
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(jobs.min(pending.len().max(1)))
        .build()?;
    let mut failed = HashSet::new();
    while !pending.is_empty() {
        let (ready, wait): (Vec<_>, Vec<_>) = pending
            .into_iter()
            .partition(|(_, _, row)| !row.dependencies.iter().any(|dep| ids.contains(dep)));
        if ready.is_empty() {
            for (line, id, _) in wait {
                results.push(
                    json!({"line":line,"id":id,"outcome":"failed","reason":"dependency cycle"}),
                );
            }
            break;
        }
        let readers = (jobs / ready.len()).max(1);
        let outcomes = pool.install(|| {
            ready
                .into_par_iter()
                .map(|(line, id, row)| {
                    let result =
                        if let Some(dep) = row.dependencies.iter().find(|d| failed.contains(*d)) {
                            Err(DsfError::InvalidInput(format!("dependency failed: {dep}")))
                        } else {
                            svc.register_with(
                                row,
                                target,
                                HashOptions {
                                    jobs: Some(readers),
                                    progress: None,
                                    ..options
                                },
                            )
                        };
                    let status = match result {
                        Ok(()) => json!({"line":line,"id":id,"outcome":"registered"}),
                        Err(DsfError::AlreadyExists { .. }) if !overwrite => {
                            json!({"line":line,"id":id,"outcome":"skipped"})
                        }
                        Err(e) => {
                            json!({"line":line,"id":id,"outcome":"failed","reason":e.to_string()})
                        }
                    };
                    (id, status)
                })
                .collect::<Vec<_>>()
        });
        for (id, status) in outcomes {
            ids.remove(&id);
            if status["outcome"] == "failed" {
                failed.insert(id);
            }
            results.push(status);
        }
        pending = wait;
    }
    results.sort_by_key(|r: &Value| r["line"].as_u64());
    let failures = results.iter().filter(|r| r["outcome"] == "failed").count();
    for r in results {
        println!("{r}");
    }
    if failures != 0 {
        bail!("{failures} registration(s) failed");
    }
    Ok(())
}
