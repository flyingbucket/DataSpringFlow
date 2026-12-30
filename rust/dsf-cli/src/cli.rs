use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand, ValueEnum};
use colored::Colorize;
use dialoguer::Confirm;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::net::IpAddr;

use std::path::PathBuf;

use crate::permissions::{self, GroupOptions, Role};

use crate::report;
use dsf_core::backend::{BackendAddr, GlobalBackendAddr, SqliteBackend, build_backend_auto};
use dsf_core::config::{AppConfig, InstallMode};
use dsf_core::service::{DSFService, RegisterOptions};
use dsf_core::utils::*;
use dsf_core::{
    merkle::{Extra, HashOptions, VerifyMode},
    service::DepsCheck,
};
use dsf_web::run_server;

#[derive(Parser, Debug)]
#[command(
    name = "dsf",
    about = "DataSpringFlow: dataset registry with dependency tracking and BLAKE3 verification.",
    version
)]
pub struct Cli {
    /// Maximum parallel file readers (overrides hash.max_parallel_files)
    #[arg(long, global = true)]
    pub jobs: Option<std::num::NonZeroUsize>,
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Initialization and installation
    Init {
        /// Global installation (/etc/dataspringflow + /var/lib/dataspringflow)
        #[arg(long, default_value_t = false)]
        global: bool,
        #[command(flatten)]
        groups: GroupOptions,
    },

    /// Show current application environment and backend database configurations
    ShowConfig,
    /// Upgrade the registry schema and report old and new versions
    Migrate {
        #[arg(long)]
        global: bool,
    },

    /// Grant membership of a configured role
    Grant {
        /// The username to grant privileges. If omitted, uses current user.
        username: Option<String>,
        #[arg(long, value_enum, default_value = "admin")]
        role: Role,
    },
    /// Remove this user's previous audit ACLs
    RevokeAudit {
        /// Previous auditor group, if different from the saved configuration
        #[arg(long)]
        group: Option<String>,
    },

    /// Query metadata or verify the registered contents (full by default)
    #[command(alias = "verify")]
    Query {
        /// Dataset ID in format: name@tag
        id: String,
        /// Verification Level
        #[arg(short, long, value_enum, default_value_t = VerifyLevel::SelfOnly)]
        level: VerifyLevel,
        /// Show differences on verification failure
        #[arg(long, default_value_t = false)]
        show_diff: bool,
        /// Reuse hashes for unchanged size and mtime (not a full read)
        #[arg(long)]
        quick: bool,
        /// Machine-readable output including all requested differences
        #[arg(long)]
        json: bool,
        /// Query specifically against the global registry instead of private
        #[arg(long, default_value_t = false)]
        global: bool,
    },

    /// Move private registrations to the local global registry without reading file contents
    Promote {
        /// Private dataset IDs (name@tag). Dependencies are processed first.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        ids: Vec<String>,
        /// Select all private registrations
        #[arg(long)]
        all: bool,
        /// Keep private copies, which shadow global registrations
        #[arg(long)]
        keep: bool,
        /// Compare manifest metadata only (quick), or skip the scan (none)
        #[arg(long, default_value = "quick")]
        check: dsf_core::service::PromoteCheck,
        /// Preview outcomes without modifying either registry or descriptions
        #[arg(long)]
        dry_run: bool,
        /// Print an array of per-ID results
        #[arg(long)]
        json: bool,
    },

    /// Register new dataset
    Register {
        #[arg(long)]
        name: String,
        #[arg(long)]
        tag: String,
        #[arg(long)]
        path: PathBuf,
        #[arg(long)]
        script_path: PathBuf,
        #[arg(long)]
        owner_nickname: Option<String>,
        #[arg(long)]
        description_path: Option<PathBuf>,
        #[arg(long = "deps")]
        dependencies: Vec<String>,
        /// Update a changed direct dependency, then verify its entire subtree again
        #[arg(long, default_value_t = false)]
        force_heal: bool,
        /// Replace an existing registration only if it is free
        #[arg(long)]
        overwrite: bool,
        /// Compute SHA-256 for regular files in the same read as BLAKE3, also on updates
        #[arg(long)]
        sha256: bool,
        /// Dependency verification: none, recorded, quick, full
        #[arg(long, default_value = "full")]
        deps_check: DepsCheck,
        #[arg(long)]
        script_commit: Option<String>,
        /// Additional key=value metadata (repeatable)
        #[arg(long)]
        extra: Vec<String>,
        /// JSON object of dataset metadata
        #[arg(long)]
        extra_file: Option<PathBuf>,
        /// Register dataset directly to the global public registry
        #[arg(long, default_value_t = false)]
        global: bool,
    },

    /// Recalculate and update dataset hashes
    Update {
        id: String,
        /// Reuse unchanged file hashes
        #[arg(long)]
        quick: bool,
        /// Target the global public registry
        #[arg(long, default_value_t = false)]
        global: bool,
    },

    /// Merge key=value pairs without hashing
    SetExtra {
        id: String,
        #[arg(required = true)]
        pairs: Vec<String>,
        #[arg(long)]
        global: bool,
    },
    /// Apply JSONL rows containing path and extra, in one transaction
    SetFileExtra {
        id: String,
        #[arg(long)]
        from: PathBuf,
        #[arg(long)]
        global: bool,
    },
    /// Export registered files and archive metadata without scanning
    Export {
        id: String,
        #[arg(long, value_enum, default_value = "csv")]
        format: report::Format,
        #[arg(short, long)]
        output: Option<PathBuf>,
        #[arg(long)]
        global: bool,
    },
    /// Compare file contents across registries, ignoring names and directories
    Compare {
        a: String,
        b: String,
        #[arg(long)]
        json: bool,
    },
    /// Show and explicitly clear a stale activity marker
    Unlock {
        id: String,
        #[arg(long)]
        yes: bool,
        #[arg(long)]
        global: bool,
    },
    /// List downstream references and report audit coverage
    Referrers { id: String },
    /// Delete a dataset entry
    Delete {
        id: String,
        #[arg(long, default_value_t = false)]
        force: bool,
        #[arg(long, default_value_t = false)]
        yes: bool,
        /// Target the global public registry
        #[arg(long, default_value_t = false)]
        global: bool,
    },

    /// Start the DataSpringFlow Web UI server
    Serve {
        /// Host address to bind
        #[arg(long, default_value = "0.0.0.0")]
        host: IpAddr,

        /// Port to listen on
        #[arg(short, long, default_value_t = 8080)]
        port: u16,
    },
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum, Debug)]
pub enum VerifyLevel {
    MetaOnly,
    SelfOnly,
    Deep,
}

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    let progress = report::progress();
    let options = |quick| HashOptions {
        mode: if quick {
            VerifyMode::Quick
        } else {
            VerifyMode::Full
        },
        jobs: cli.jobs.map(|j| j.get()),
        progress: Some(&progress as &dsf_core::merkle::Progress<'_>),
    };
    let service = || -> Result<_> { Ok(DSFService::new(build_backend_auto()?)) };
    match cli.command {
        Commands::Init { global, groups } => permissions::init(global, groups),
        Commands::Migrate { global } => {
            let config = if global {
                serde_yaml::from_str::<AppConfig>(&fs::read_to_string(
                    AppConfig::get_local_global_path()?,
                )?)?
            } else {
                dsf_core::backend::effective_config()?
            };
            let db = SqliteBackend::new(config.backend.private_sqlite_cfg)?;
            use dsf_core::backend::DatasetBackend;
            for m in db.list_all_metadata()? {
                if validate_dataset_id(&m.id()).is_err() {
                    eprintln!("Warning: invalid legacy ID {:?} (unchanged)", m.id());
                }
            }
            println!(
                "Schema v{} -> v{}",
                db.previous_version,
                dsf_core::backend::migrations::VERSION
            );
            Ok(())
        }
        Commands::ShowConfig => handle_show_config(),
        Commands::Query {
            id,
            level,
            show_diff,
            quick,
            json,
            global,
        } => handle_query(&id, level, show_diff, global, json, options(quick)),
        Commands::Grant { username, role } => permissions::grant(username, role),
        Commands::RevokeAudit { group } => permissions::revoke(group),
        Commands::Promote {
            ids,
            all,
            keep,
            check,
            dry_run,
            json,
        } => {
            use dsf_core::service::{KEEP_WARNING, PromoteOptions};
            if keep {
                eprintln!("Warning: {KEEP_WARNING}");
            }
            if dry_run {
                eprintln!("Dry run: no registrations or descriptions will be changed.");
            }
            let results = DSFService::for_promotion(dry_run)?.promote(
                (!all).then_some(ids.as_slice()),
                PromoteOptions {
                    keep,
                    check,
                    dry_run,
                },
            )?;
            report::promotions(&results, json)
        }
        Commands::Register {
            name,
            tag,
            path,
            script_path,
            owner_nickname,
            description_path,
            dependencies,
            force_heal,
            overwrite,
            sha256,
            deps_check,
            script_commit,
            extra,
            extra_file,
            global,
        } => {
            let opts = RegisterOptions {
                name,
                tag,
                path,
                script_path,
                owner_nickname,
                description_path,
                dependencies,
                force_heal,
                overwrite,
                sha256,
                deps_check,
                script_commit,
                extra: report::extras(extra, extra_file)?,
            };
            service()?.register_with(opts, get_target_addr(global).as_ref(), options(false))?;
            println!("Successfully registered dataset.");
            Ok(())
        }
        Commands::Update { id, global, quick } => {
            let svc = service()?;
            let target = get_target_addr(global);
            svc.update_with(&id, target.as_ref(), options(quick))?;
            let m = svc.query_meta(&id, target.as_ref())?.remove(0).1;
            println!(
                "updated dataset {id}, new hash: {} ({})",
                m.hash,
                m.last_verify_mode.as_deref().unwrap_or("full")
            );
            Ok(())
        }
        Commands::SetExtra { id, pairs, global } => Ok(service()?.set_extra(
            &id,
            report::extras(pairs, None)?,
            get_target_addr(global).as_ref(),
        )?),
        Commands::SetFileExtra { id, from, global } => {
            #[derive(serde::Deserialize)]
            struct Row {
                path: PathBuf,
                extra: Extra,
            }
            let mut changes = Vec::new();
            for (i, line) in BufReader::new(File::open(from)?).lines().enumerate() {
                let item: Row = serde_json::from_str(&line?)
                    .with_context(|| format!("Invalid manifest line {}", i + 1))?;
                changes.push((item.path, item.extra));
            }
            Ok(service()?.set_file_extra(&id, &changes, get_target_addr(global).as_ref())?)
        }
        Commands::Export {
            id,
            format,
            output,
            global,
        } => {
            let svc = service()?;
            let target = get_target_addr(global);
            let m = svc.query_meta(&id, target.as_ref())?.remove(0).1;
            report::export(&m, svc.list_files(&id, target.as_ref())?, format, output)
        }
        Commands::Compare { a, b, json } => {
            let result = service()?.compare(&a, &b)?;
            if json {
                println!("{}", serde_json::to_string(&result)?)
            } else {
                for (label, groups) in [
                    ("Shared", &result.shared),
                    ("Only A", &result.only_a),
                    ("Only B", &result.only_b),
                ] {
                    println!("{label} ({})", groups.len());
                    for g in groups {
                        println!("{} A {:?} B {:?}", g.hash, g.a, g.b);
                    }
                }
                println!(
                    "Duplicates A {:?}\nDuplicates B {:?}",
                    result.duplicates_a, result.duplicates_b
                );
            }
            if !result.only_a.is_empty() || !result.only_b.is_empty() {
                bail!("File contents differ")
            }
            Ok(())
        }
        Commands::Unlock { id, global, yes } => {
            let svc = service()?;
            let target = get_target_addr(global);
            let m = svc.activity(&id, target.as_ref())?;
            report::metadata(&m);
            if !yes
                && !Confirm::new()
                    .with_prompt("Clear this activity marker?")
                    .default(false)
                    .interact()?
            {
                bail!("Unlock cancelled")
            }
            Ok(svc.unlock(&m, target.as_ref())?)
        }
        Commands::Referrers { id } => {
            let report = service()?.check_is_referenced(&id)?;
            if let Some(message) = report.warning {
                eprintln!("{message}");
            }
            for row in report {
                println!("{row}")
            }
            Ok(())
        }
        Commands::Delete {
            id,
            force,
            yes,
            global,
        } => handle_delete(&id, force, yes, global),

        Commands::Serve { host, port } => {
            handle_serve(host, port, cli.jobs.map(|n| n.get())).await?;
            Ok(())
        }
    }
}

/// Resolves the CLI `--global` flag into the StackedBackend Routing Address
fn get_target_addr(global: bool) -> Option<BackendAddr> {
    if global {
        Some(BackendAddr::Global {
            addr: GlobalBackendAddr::Sqlite {
                config_path: PathBuf::from("/etc/dataspringflow/config.yaml"),
            },
        })
    } else {
        None
    }
}

fn handle_show_config() -> Result<()> {
    println!(
        "{}",
        "=== DataSpringFlow Current Configuration ==="
            .green()
            .bold()
    );

    let app_cfg = match dsf_core::backend::effective_config() {
        Ok(cfg) => cfg,
        Err(e) => {
            println!("{}", "Failed to load configuration:".red().bold());
            println!("{}", e.to_string().yellow());
            return Ok(());
        }
    };

    let mode_str = match app_cfg.mode {
        InstallMode::User => "User",
        InstallMode::Global => "Global",
    };
    println!("{:<25} {}", "Environment Mode:".bold(), mode_str);

    let path_str = app_cfg
        .config_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "Not set / In-memory".to_string());
    println!("{:<25} {}", "Config File Path:".bold(), path_str);

    let sqlite_cfg = &app_cfg.backend.private_sqlite_cfg;
    println!(
        "{:<25} {}",
        "Private DB Path:".bold(),
        sqlite_cfg.db_path.display().to_string().cyan()
    );

    if !app_cfg.backend.global_repos.is_empty() {
        println!(
            "{:<25} {:?}",
            "Mounted Global Repos:".bold(),
            app_cfg.backend.global_repos
        );
    } else {
        println!("{:<25} {}", "Mounted Global Repos:".bold(), "None".dimmed());
    }

    println!(
        "{}",
        "===================================================="
            .green()
            .bold()
    );
    Ok(())
}

fn handle_query(
    id: &str,
    level: VerifyLevel,
    show_diff: bool,
    global: bool,
    json: bool,
    opts: HashOptions<'_>,
) -> Result<()> {
    let service = DSFService::new(build_backend_auto()?);
    let target = get_target_addr(global);
    if level == VerifyLevel::MetaOnly {
        let rows = service.query_meta(id, target.as_ref())?;
        if json {
            println!(
                "{}",
                serde_json::to_string(&rows.iter().map(|m| &m.1).collect::<Vec<_>>())?
            )
        } else {
            for row in rows {
                println!("Dataset exists [{}]", row.0);
                report::metadata(&row.1);
            }
        }
        return Ok(());
    }
    let res = if level == VerifyLevel::Deep {
        service.verify_deep_with(id, show_diff, target.as_ref(), opts)?
    } else {
        service.verify_self_with(id, show_diff, target.as_ref(), opts)?
    };
    if json {
        println!("{}", serde_json::to_string(&res)?)
    } else {
        report::verification(id, &res);
        report::metadata(&service.query_meta(id, target.as_ref())?.remove(0).1);
    }
    Ok(())
}
fn handle_delete(id: &str, force: bool, yes: bool, global: bool) -> Result<()> {
    let service = DSFService::new(build_backend_auto()?);
    let target = get_target_addr(global);

    if !yes {
        let m = service.activity(id, target.as_ref())?;
        let scope_str = if global {
            "global registry"
        } else {
            "private sandbox"
        };

        let ok = Confirm::new()
                .with_prompt(format!(
                    "id: {}\nPath: {:?}\nAre you sure you want to delete this dataset from the {}?\nnote: deletes metadata only, actual data on disk will be safe.",
                    id, m.path, scope_str
                ))
                .default(false)
                .interact()?;
        if !ok {
            bail!("Deletion cancelled by user.");
        }
    }
    service.delete_metadata(id, force, target.as_ref())?;
    println!(
        "{}",
        format!("Successfully deleted metadata for {id}").green()
    );
    Ok(())
}

async fn handle_serve(host: IpAddr, port: u16, jobs: Option<usize>) -> anyhow::Result<()> {
    let mut backend = build_backend_auto()?;
    if let Some(n) = jobs {
        backend.jobs = n;
    }
    let service = DSFService::new(backend);

    // 调用之前定义的 run_server
    run_server(service, host, port).await?;

    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use tempfile::tempdir;

    #[test]
    fn parse_query_default_level() {
        let cli = Cli::parse_from(["dsf", "query", "mnist@v1"]);
        match cli.command {
            Commands::Query {
                id,
                level,
                show_diff,
                global,
                ..
            } => {
                assert_eq!(id, "mnist@v1");
                assert_eq!(level, VerifyLevel::SelfOnly);
                assert!(!show_diff);
                assert!(!global);
            }
            _ => panic!("expected Query"),
        }
    }

    #[test]
    fn parse_init_flags() {
        let cli = Cli::parse_from(["dsf", "init", "--global"]);
        match cli.command {
            Commands::Init { global, .. } => {
                assert!(global);
            }
            _ => panic!("expected Init"),
        }
    }

    #[test]
    fn validate_dataset_id_accepts_normal_form() {
        assert!(validate_dataset_id("name@tag").is_ok());
    }

    #[test]
    fn ensure_exists_fails_for_missing_path() {
        let dir = tempdir().expect("create temp dir");
        let missing = dir.path().join("not_found.txt");
        let err = ensure_exists(&missing, "--path").unwrap_err().to_string();
        assert!(err.contains("--path"));
        assert!(err.contains("doesn't exist"));
    }
}
