use crate::cli::get_target_addr;
use anyhow::Result;
use clap::Subcommand;
use dsf_core::service::DSFService;
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum ProfileCommand {
    /// Register an immutable name/version with a JSON or YAML schema
    Add {
        id: String,
        #[arg(long)]
        schema: PathBuf,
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
        ProfileCommand::Add { id, schema, global } => {
            let schema = serde_yaml::from_reader(std::fs::File::open(schema)?)?;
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
