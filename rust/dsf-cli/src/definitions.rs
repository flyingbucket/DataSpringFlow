use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{fs, path::Path};

pub fn read(path: &Path) -> Result<Value> {
    let file = fs::File::open(path)?;
    Ok(
        if path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            serde_json::from_reader(file)?
        } else {
            serde_yaml::from_reader(file)?
        },
    )
}

pub fn import(dir: &Path, mut save: impl FnMut(Value) -> Result<bool>) -> Result<()> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "json" | "yaml" | "yml"))
        {
            paths.push(path);
        }
    }
    paths.sort();
    let mut failures = 0;
    for path in paths {
        let result = match read(&path).and_then(&mut save) {
            Ok(true) => serde_json::json!({"file":path,"outcome":"created"}),
            Ok(false) => serde_json::json!({"file":path,"outcome":"skipped"}),
            Err(e) => {
                failures += 1;
                serde_json::json!({"file":path,"outcome":"failed","reason":format!("{e:#}")})
            }
        };
        println!("{result}");
    }
    if failures != 0 {
        bail!("{failures} definition(s) failed");
    }
    Ok(())
}

pub fn profile(mut doc: Value) -> Result<(String, Value)> {
    let obj = doc.as_object_mut().context("expected a profile object")?;
    let id = if let Some(id) = obj.remove("id") {
        id.as_str().context("expected id: name/version")?.to_owned()
    } else {
        let name = obj.remove("name").context("missing profile name")?;
        let name = name.as_str().context("expected profile name string")?;
        let version = obj.remove("version").context("missing profile version")?;
        ensure!(
            version.is_string() || version.is_u64(),
            "expected version string or integer"
        );
        format!(
            "{name}/{}",
            version
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| version.to_string())
        )
    };
    if let Some(schema) = obj.remove("schema") {
        ensure!(obj.is_empty(), "put all profile fields inside schema");
        Ok((id, schema))
    } else {
        ensure!(!obj.is_empty(), "missing profile schema");
        Ok((id, doc))
    }
}
