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
    /// Retries per transient file read error (default 3)
    #[arg(long, global = true)]
    pub retries: Option<u8>,
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Copy, Clone, Debug, ValueEnum)]
pub enum RelocateCheck {
    Quick,
    Full,
}

#[derive(clap::Args, Debug)]
pub struct QueryArgs {
    /// Dataset ID in format: name@tag
    id: String,
    /// Verification Level
    #[arg(short, long, value_enum)]
    level: Option<VerifyLevel>,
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
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// Install pydsf into the active Python virtual environment from a local wheel
    VenvInstall(crate::venv_install::Args),
    /// Check for or install a signed DSF release
    SelfUpdate(crate::update::Args),
    /// Report the newest supported schema without opening a database
    #[command(hide = true)]
    SchemaVersion,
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

    /// Refresh a generated description if it still has its original contents
    Describe {
        #[arg(long, required = true)]
        regenerate: bool,
        id: String,
        #[arg(long)]
        global: bool,
    },
    /// Manage versioned JSON Schemas and prefix requirements
    Profile {
        #[command(subcommand)]
        command: crate::profiles::ProfileCommand,
    },
    /// Manage saved metadata views
    View {
        #[command(subcommand)]
        command: crate::views::ViewCommand,
    },
    /// List private (or --global) registrations without scanning data
    List {
        #[arg(long)]
        global: bool,
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Run a query from a YAML or JSON plan file, from query text, or the query of a saved view
    Collect {
        #[arg(required_unless_present_any = ["view", "expr"], conflicts_with_all = ["view", "expr"])]
        file: Option<PathBuf>,
        #[arg(long, conflicts_with = "expr")]
        view: Option<String>,
        /// A query written with the pydsf operators, for example
        /// 'svc.datasets().filter(col("owner") == "alice")'. Only the query
        /// operators and constants are understood; no Python runs
        #[arg(long, value_name = "TEXT")]
        expr: Option<String>,
        /// Print the plan as JSON instead of running it. No registry is opened
        #[arg(long)]
        plan: bool,
        /// With --view: use the definition saved in the global registry
        #[arg(long, requires = "view")]
        global: bool,
        #[arg(long)]
        json: bool,
    },
    /// Change a registration's location after comparing the new manifest
    Relocate {
        id: String,
        #[arg(long)]
        path: PathBuf,
        #[arg(long, value_enum, default_value_t=RelocateCheck::Quick)]
        check: RelocateCheck,
        #[arg(long)]
        global: bool,
    },
    /// Show saved metadata by default. Select a verification level explicitly to read files
    Query(QueryArgs),
    /// Verify the registered contents (full by default)
    Verify(QueryArgs),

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
        /// Read one dataset object per JSONL line, skipping existing IDs unless --overwrite
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long, required_unless_present = "from", conflicts_with = "from")]
        name: Option<String>,
        #[arg(long, required_unless_present = "from", conflicts_with = "from")]
        tag: Option<String>,
        #[arg(long, required_unless_present = "from", conflicts_with = "from")]
        path: Option<PathBuf>,
        #[arg(long, required_unless_present = "from", conflicts_with = "from")]
        script_path: Option<PathBuf>,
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
        /// Dependency verification: none, recorded (default), quick, full
        #[arg(long)]
        deps_check: Option<DepsCheck>,
        #[arg(long)]
        script_commit: Option<String>,
        /// Additional key=value metadata (repeatable)
        #[arg(long)]
        extra: Vec<String>,
        /// JSON object of dataset metadata
        #[arg(long)]
        extra_file: Option<PathBuf>,
        /// JSONL list of every regular file: path, size, optional sha256 and source.
        /// Files with a sha256 are not read; the others are read and hashed
        #[arg(long, conflicts_with = "from")]
        files: Option<PathBuf>,
        /// With --files: read every file and compare it with its listed sha256
        #[arg(long, requires = "files")]
        measure: bool,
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
    /// Replace each file’s extra object using JSONL. Use --merge to retain unspecified keys
    SetFileExtra {
        id: String,
        #[arg(long)]
        merge: bool,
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
        #[arg(long, default_value = "127.0.0.1")]
        host: IpAddr,
        /// Permit full lineage verification in addition to Quick
        #[arg(long)]
        allow_full_verify: bool,

        /// Port to listen on
        #[arg(short, long, default_value_t = 8080)]
        port: u16,
        /// Serve the manual under /docs/ from this mkdocs output directory
        /// instead of the installed one
        #[arg(long, value_name = "DIR")]
        docs: Option<PathBuf>,
    },
}

#[derive(Copy, Clone, PartialEq, Eq, ValueEnum, Debug)]
pub enum VerifyLevel {
    MetaOnly,
    SelfOnly,
    Deep,
}

pub async fn run(cli: Cli) -> anyhow::Result<()> {
    if !matches!(
        cli.command,
        Commands::VenvInstall(_)
            | Commands::SelfUpdate(_)
            | Commands::SchemaVersion
            | Commands::Init { .. }
    ) && std::env::current_exe().is_ok_and(|p| p != std::path::Path::new("/usr/local/bin/dsf"))
        && let Ok(cfg) = dsf_core::backend::effective_config()
        && let dsf_core::backend::VersionCheck::Mismatch { local, global } =
            dsf_core::backend::global_version(&cfg)
    {
        eprintln!(
            "Warning: user dsf {local} differs from global dsf {global}. Run dsf self-update."
        );
    }
    let progress = report::progress();
    let options = |quick| HashOptions {
        mode: if quick {
            VerifyMode::Quick
        } else {
            VerifyMode::Full
        },
        retries: cli.retries,
        jobs: cli.jobs.map(|j| j.get()),
        progress: Some(&progress as &dsf_core::merkle::Progress<'_>),
    };
    let service = || -> Result<_> { Ok(DSFService::new(build_backend_auto()?)) };
    match cli.command {
        Commands::VenvInstall(args) => crate::venv_install::run(args),
        Commands::SelfUpdate(args) => crate::update::run(args),
        Commands::SchemaVersion => {
            println!("{}", dsf_core::backend::migrations::VERSION);
            Ok(())
        }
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
                for path in [&m.path, &m.script_path, &m.description_path] {
                    if !path.is_absolute() {
                        eprintln!(
                            "Warning: legacy relative path for {}: {} (unchanged)",
                            m.id(),
                            path.display()
                        );
                    }
                }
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
        Commands::Query(args) => {
            let level = args.level.unwrap_or(if args.quick || args.show_diff {
                VerifyLevel::SelfOnly
            } else {
                VerifyLevel::MetaOnly
            });
            handle_query(
                &args.id,
                level,
                args.show_diff,
                args.global,
                args.json,
                options(args.quick),
            )
        }
        Commands::Verify(args) => handle_query(
            &args.id,
            args.level.unwrap_or(VerifyLevel::SelfOnly),
            args.show_diff,
            args.global,
            args.json,
            options(args.quick),
        ),
        Commands::Describe { id, global, .. } => {
            let updated =
                service()?.regenerate_description(&id, get_target_addr(global).as_ref())?;
            println!("{} {id}", if updated { "regenerated" } else { "skipped" });
            Ok(())
        }
        Commands::Profile { command } => crate::profiles::run(&service()?, command),
        Commands::View { command } => crate::views::run(&service()?, command),
        Commands::List {
            global,
            prefix,
            json,
        } => {
            let rows =
                service()?.list_registry(get_target_addr(global).as_ref(), prefix.as_deref())?;
            if json {
                println!("{}", serde_json::to_string(&rows)?);
            } else {
                println!("ID\tPATH\tFILES\tBYTES\tVERIFIED_AT\tSTATUS");
                for m in rows {
                    println!(
                        "{}\t{}\t{}\t{}\t{}\t{}",
                        m.id,
                        m.path.display(),
                        m.file_count.map_or("-".into(), |n| n.to_string()),
                        m.total_bytes.map_or("-".into(), |n| n.to_string()),
                        m.last_verified_at.map_or("-".into(), |n| n.to_string()),
                        m.last_verify_status.as_deref().unwrap_or("unverified")
                    );
                }
            }
            Ok(())
        }
        Commands::Collect {
            file,
            view,
            expr,
            plan: print_plan,
            global,
            json,
        } => {
            let plan = match (file, expr, view) {
                (Some(file), ..) => crate::definitions::read(&file)?,
                (None, Some(text), _) => dsf_core::query::parse_text(&text)?,
                (None, None, Some(name)) => service()?.view_definition(&name, global)?.plan,
                (None, None, None) => unreachable!("clap requires one of them"),
            };
            if print_plan {
                println!("{}", serde_json::to_string(&plan)?);
                return Ok(());
            }
            let table = service()?.collect(&plan)?;
            if json {
                println!("{}", serde_json::to_string(&table)?);
            } else {
                println!("{}", table.columns.join("\t"));
                for row in &table.rows {
                    let cells: Vec<_> = row.iter().map(ToString::to_string).collect();
                    println!("{}", cells.join("\t"));
                }
            }
            Ok(())
        }
        Commands::Relocate {
            id,
            path,
            check,
            global,
        } => {
            service()?.relocate(
                &id,
                &path,
                get_target_addr(global).as_ref(),
                options(matches!(check, RelocateCheck::Quick)),
            )?;
            println!("Relocated {id} to {}", std::path::absolute(path)?.display());
            Ok(())
        }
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
            from,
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
            files,
            measure,
            global,
        } => {
            if let Some(manifest) = from {
                if owner_nickname.is_some()
                    || description_path.is_some()
                    || !dependencies.is_empty()
                    || script_commit.is_some()
                    || !extra.is_empty()
                    || extra_file.is_some()
                    || force_heal
                {
                    bail!(
                        "With --from, specify dataset metadata and dependencies in each JSONL object"
                    );
                }
                return crate::batch::register(
                    &service()?,
                    &manifest,
                    get_target_addr(global).as_ref(),
                    options(false),
                    overwrite,
                    sha256,
                    deps_check,
                );
            }
            let opts = RegisterOptions {
                name: name.context("missing name")?,
                tag: tag.context("missing tag")?,
                path: path.context("missing path")?,
                script_path: script_path.context("missing script path")?,
                owner_nickname,
                description_path,
                dependencies,
                force_heal,
                overwrite,
                sha256,
                deps_check: deps_check.unwrap_or(DepsCheck::Recorded),
                script_commit,
                extra: report::extras(extra, extra_file)?,
                files: files.map(dsf_core::service::FileList::Path),
                measure,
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
        Commands::SetFileExtra {
            id,
            from,
            global,
            merge,
        } => {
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
            let target = get_target_addr(global);
            if merge {
                service()?.merge_file_extra(&id, &changes, target.as_ref())?;
            } else {
                service()?.set_file_extra(&id, &changes, target.as_ref())?;
            }
            Ok(())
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

        Commands::Serve {
            host,
            port,
            allow_full_verify,
            docs,
        } => {
            let manual = manual_dir(docs)?;
            handle_serve(
                host,
                port,
                allow_full_verify,
                cli.jobs.map(|n| n.get()),
                manual,
            )
            .await?;
            Ok(())
        }
    }
}

/// Resolves the CLI `--global` flag into the StackedBackend Routing Address
pub(crate) fn get_target_addr(global: bool) -> Option<BackendAddr> {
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
    use dsf_core::core::DataSetStatus::*;
    let code = match res.status {
        Healthy => return Ok(()),
        Broken => 2,
        BrokenDeps => 3,
        Busy(_) => 4,
        Unverified => 1,
    };
    Err(CommandExit(code).into())
}

#[derive(Debug)]
pub struct CommandExit(pub u8);
impl std::fmt::Display for CommandExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "command exited with status {}", self.0)
    }
}
impl std::error::Error for CommandExit {}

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

/// The manual `dsf serve` hosts: the given directory, or the one the installer
/// placed beside the registry. The system CLI never serves pages out of a home
/// directory.
///
/// Manuals of other packages are the subdirectories of `docs.d` in the same
/// data directory. The installer replaces `docs` as a whole, so they cannot
/// live inside it.
fn manual_dir(explicit: Option<PathBuf>) -> Result<dsf_web::manual::Manual> {
    let built = |dir: &std::path::Path| dir.join("index.html").is_file();
    let global = PathBuf::from("/var/lib/dataspringflow");
    let own = directories::BaseDirs::new().map(|b| b.data_dir().join("dataspringflow"));
    let system =
        std::env::current_exe().is_ok_and(|exe| exe == PathBuf::from("/usr/local/bin/dsf"));
    let data_dirs: Vec<PathBuf> = if system {
        vec![global]
    } else {
        own.into_iter().chain([global]).collect()
    };
    let extensions = data_dirs
        .iter()
        .map(|dir| dir.join("docs.d"))
        .find(|dir| dir.is_dir())
        .unwrap_or_else(|| data_dirs[0].join("docs.d"));
    let main = match explicit {
        Some(dir) if built(&dir) => Some(dir),
        Some(dir) => bail!(
            "{} holds no index.html. Pass the output of mkdocs build.",
            dir.display()
        ),
        None => data_dirs
            .iter()
            .map(|dir| dir.join("docs"))
            .find(|dir| built(dir)),
    };
    Ok(dsf_web::manual::Manual { main, extensions })
}

async fn handle_serve(
    host: IpAddr,
    port: u16,
    allow_full_verify: bool,
    jobs: Option<usize>,
    manual: dsf_web::manual::Manual,
) -> anyhow::Result<()> {
    let mut backend = build_backend_auto()?;
    if let Some(n) = jobs {
        backend.jobs = n;
    }
    let service = DSFService::new(backend);

    // 调用之前定义的 run_server
    if !host.is_loopback() {
        eprintln!(
            "Warning: {host} exposes an unauthenticated registry. Restrict access with a firewall or authenticated proxy."
        );
    }
    match &manual.main {
        Some(dir) => println!("Manual under /docs/ from {}", dir.display()),
        None => println!("No manual installed: /docs/ explains how to add one"),
    }
    println!(
        "Manuals of other packages under /docs/x/ from {}",
        manual.extensions.display()
    );
    run_server(service, host, port, allow_full_verify, manual).await?;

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
            Commands::Query(QueryArgs {
                id,
                level,
                show_diff,
                global,
                ..
            }) => {
                assert_eq!(id, "mnist@v1");
                assert!(level.is_none());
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
