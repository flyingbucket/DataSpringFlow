use crate::cli::get_target_addr;
use anyhow::{Context, Result};
use clap::Subcommand;
use dsf_core::service::DSFService;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Register an immutable name/version with a JSON or YAML schema
    Add {
        #[arg(required_unless_present = "from")]
        id: Option<String>,
        #[arg(long, required_unless_present = "from")]
        schema: Option<PathBuf>,
        /// Directory of JSON or YAML profiles
        #[arg(long,conflicts_with_all=["id","schema"])]
        from: Option<PathBuf>,
        #[arg(long)]
        global: bool,
    },
    /// List profiles in the selected registry
    List {
        #[arg(long)]
        global: bool,
        #[arg(long)]
        json: bool,
    },
    /// Print the original JSON Schema
    Show {
        id: String,
        #[arg(long)]
        global: bool,
    },
    /// Delete an unreferenced profile version
    Delete {
        id: String,
        #[arg(long)]
        global: bool,
    },
    /// Report violations without modifying registrations
    Check {
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long)]
        global: bool,
        #[arg(long)]
        json: bool,
    },
    /// Require datasets with this name prefix to declare a version of the profile
    Require {
        prefix: String,
        name: String,
        #[arg(long)]
        global: bool,
    },
}
pub fn run(svc: &DSFService, command: ProfileCommand) -> Result<()> {
    match command {
        ProfileCommand::Add {
            id,
            schema,
            from,
            global,
        } => {
            if let Some(dir) = from {
                return crate::definitions::import(&dir, |doc: serde_json::Value| {
                    let (id, schema) = crate::definitions::profile(doc)?;
                    Ok(svc.profile_add(&id, &schema, get_target_addr(global).as_ref())?)
                });
            }
            let id = id.context("missing profile ID")?;
            let schema: serde_json::Value =
                crate::definitions::read(&schema.context("missing schema path")?)?;
            let created = svc.profile_add(&id, &schema, get_target_addr(global).as_ref())?;
            println!("{} {id}", if created { "created" } else { "skipped" });
        }
        ProfileCommand::List { global, json } => {
            let rows = svc.profile_list(get_target_addr(global).as_ref())?;
            if json {
                println!("{}", serde_json::to_string(&rows)?);
            } else {
                for r in rows {
                    println!("{}/{}\t{}\t{}", r.name, r.version, r.owner, r.created_at);
                }
            }
        }
        ProfileCommand::Show { id, global } => println!(
            "{}",
            serde_json::to_string_pretty(
                &svc.profile_schema(&id, get_target_addr(global).as_ref())?
            )?
        ),
        ProfileCommand::Delete { id, global } => {
            svc.profile_delete(&id, get_target_addr(global).as_ref())?
        }
        ProfileCommand::Check {
            prefix,
            global,
            json,
        } => {
            let rows = svc.profile_check(prefix.as_deref(), get_target_addr(global).as_ref())?;
            if json {
                println!("{}", serde_json::to_string(&rows)?);
            } else {
                for r in rows {
                    println!("{}\t{}", r.id, r.reason);
                }
            }
        }
        ProfileCommand::Require {
            prefix,
            name,
            global,
        } => svc.profile_require(&prefix, &name, get_target_addr(global).as_ref())?,
    }
    Ok(())
}
