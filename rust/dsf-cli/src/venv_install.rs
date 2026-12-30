//! Install the Python binding without opening or migrating a registry.
use anyhow::{Context, Result, ensure};
use directories::BaseDirs;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Use the active environment's python -m pip (default). Leave project files alone.
    #[arg(long, conflicts_with = "uv")]
    pip: bool,
    /// Run uv add in the current project and sync the active environment.
    #[arg(long)]
    uv: bool,
    /// Use a local dataspringflow wheel matching the CLI version.
    #[arg(long, value_name = "PATH")]
    wheel: Option<PathBuf>,
}

fn matches_version(path: &Path) -> bool {
    path.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
        s.starts_with(concat!("dataspringflow-", env!("CARGO_PKG_VERSION"), "-"))
            && s.ends_with(".whl")
    })
}

fn find_wheel(dir: &Path) -> Result<Option<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("Cannot read {}", dir.display())),
    };
    let mut found = None;
    for entry in entries {
        let path = entry?.path();
        if matches_version(&path) && path.is_file() {
            ensure!(
                found.is_none(),
                "Multiple dataspringflow {VERSION} wheels in {}. Select one with --wheel PATH.",
                dir.display()
            );
            found = Some(path);
        }
    }
    Ok(found)
}

fn wheel_path(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        let path = path
            .canonicalize()
            .with_context(|| format!("Cannot open {}", path.display()))?;
        ensure!(
            path.is_file() && matches_version(&path),
            "Expected a dataspringflow-{VERSION}-*.whl file"
        );
        return Ok(path);
    }

    let exe = env::current_exe()?;
    // The system CLI must not prefer a user's stale or untrusted wheel.
    if exe != Path::new("/usr/local/bin/dsf") {
        if let Some(base) = BaseDirs::new()
            && let Some(path) = find_wheel(&base.data_dir().join("dataspringflow/py"))?
        {
            return Ok(path);
        }
        // maturin build writes to target/wheels beside target/{debug,release}.
        if let Some(profile) = exe.parent()
            && matches!(
                profile.file_name().and_then(|s| s.to_str()),
                Some("debug" | "release")
            )
            && let Some(target) = profile.parent()
            && let Some(path) = find_wheel(&target.join("wheels"))?
        {
            return Ok(path);
        }
    }
    find_wheel(Path::new("/var/lib/dataspringflow/py"))?
        .with_context(|| format!("No local dataspringflow {VERSION} wheel. Run the matching DSF installer or pass --wheel PATH."))
}

pub fn run(args: Args) -> Result<()> {
    let venv = env::var_os("VIRTUAL_ENV")
        .filter(|v| !v.is_empty())
        .context("Activate a Python virtual environment first (source .venv/bin/activate).")?;
    let venv = PathBuf::from(venv)
        .canonicalize()
        .context("Invalid VIRTUAL_ENV")?;
    let python = venv.join("bin/python");
    ensure!(
        venv.join("pyvenv.cfg").is_file() && python.is_file(),
        "{} is not a Python virtual environment",
        venv.display()
    );

    // Do not canonicalize bin/python: venv interpreters are commonly symlinks.
    let valid = Command::new(&python)
        .args([
            "-I",
            "-c",
            r#"
import os, sys
active = sys.prefix != sys.base_prefix and os.path.samefile(sys.prefix, sys.argv[1])
sys.exit(0 if active and sys.version_info >= (3, 9) else 1)
"#,
        ])
        .arg(&venv)
        .status()
        .context("Cannot check virtual environment interpreter")?;
    ensure!(
        valid.success(),
        "Activate a valid Python 3.9+ virtual environment"
    );
    if args.uv {
        ensure!(
            env::current_dir()?
                .ancestors()
                .any(|dir| dir.join("pyproject.toml").is_file()),
            "No pyproject.toml found. Run dsf venv-install --uv inside a uv project, or use dsf venv-install --pip."
        );
    }
    let wheel = wheel_path(args.wheel)?;
    println!("Installing {} into {}", wheel.display(), venv.display());
    if args.uv {
        // Older uv versions ignore VIRTUAL_ENV for project commands unless this is set.
        let status = Command::new("uv")
            .args(["add", "--offline", "--no-python-downloads", "--python"])
            .arg(&python)
            .arg(&wheel)
            .env("UV_PROJECT_ENVIRONMENT", &venv)
            .env_remove("UV_NO_SYNC")
            .env_remove("UV_FROZEN")
            .env_remove("UV_PROJECT")
            .env_remove("UV_WORKING_DIRECTORY")
            .status()
            .context("Cannot run uv. Install uv or use dsf venv-install --pip.")?;
        ensure!(
            status.success(),
            "uv add failed ({status}). Check the project's Python requirements and offline dependency cache."
        );
    } else {
        let status = Command::new(&python)
            .args([
                "-I",
                "-m",
                "pip",
                "--isolated",
                "--require-virtualenv",
                "--disable-pip-version-check",
                "--no-cache-dir",
                "install",
                "--no-index",
                "--no-deps",
            ])
            .env("PIP_CONFIG_FILE", "/dev/null")
            .arg(&wheel)
            .status()
            .context("Cannot run the virtual environment's pip")?;
        ensure!(
            status.success(),
            "pip failed ({status}). If pip is missing, run python -m ensurepip or use dsf venv-install --uv in a uv project."
        );
    }
    let check = Command::new(&python)
        .args([
            "-I",
            "-c",
            r#"
import sys, pydsf
from importlib.metadata import version
from pathlib import Path
local = Path(pydsf.__file__).is_relative_to(sys.prefix)
sys.exit(0 if local and version("dataspringflow") == sys.argv[1] else 1)
"#,
            VERSION,
        ])
        .status()?;
    ensure!(
        check.success(),
        "Cannot verify pydsf {VERSION} in {}",
        venv.display()
    );
    println!(
        "Verified pydsf (dataspringflow {VERSION}) in {}",
        venv.display()
    );
    Ok(())
}
