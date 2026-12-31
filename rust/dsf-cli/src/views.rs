use crate::cli::get_target_addr;
use anyhow::{Context, Result};
use clap::Subcommand;
use dsf_core::{
    service::DSFService,
    view::{Definition, Group, Scope, Selection, path},
};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum ViewCommand {
    /// Save the view defined in a YAML or JSON file: name, description and plan
    Create {
        #[arg(long, required_unless_present = "from", conflicts_with = "from")]
        file: Option<PathBuf>,
        /// Import each JSON or YAML view in a directory
        #[arg(long)]
        from: Option<PathBuf>,
        #[arg(long)]
        overwrite: bool,
        /// Save in the global registry. With --from, also read global datasets only
        #[arg(long)]
        global: bool,
    },
    /// List definitions and their source registries
    List {
        #[arg(long)]
        global: bool,
        #[arg(long)]
        json: bool,
    },
    /// Expand a view, optionally below a slash-separated group path
    Show {
        name: String,
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        members: bool,
        #[arg(long)]
        depth: Option<usize>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        global: bool,
    },
    /// List the files a view selects, optionally below a group path
    Files {
        name: String,
        #[arg(long)]
        at: Option<String>,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        global: bool,
    },
    /// Export a portable YAML definition
    Export {
        name: String,
        #[arg(long)]
        global: bool,
    },
    /// Remove the view definition only
    Delete {
        name: String,
        #[arg(long)]
        global: bool,
    },
}

pub fn run(service: &DSFService, command: ViewCommand) -> Result<()> {
    match command {
        ViewCommand::Create {
            file,
            from,
            overwrite,
            global,
        } => {
            let target = get_target_addr(global);
            if let Some(dir) = from {
                return crate::definitions::import(&dir, |mut def: Definition| {
                    if global {
                        def.plan.scope = Scope::Global;
                    }
                    Ok(service.view_import(&def, overwrite, target.as_ref())?)
                });
            }
            let file = file.context("missing --file")?;
            let def: Definition = crate::definitions::read(&file)?;
            let coverage = service.view_create(&def, overwrite, target.as_ref())?;
            println!("{}: {} datasets", def.name, coverage.dataset_count);
            for (k, n) in coverage.missing {
                println!("{k}: {n} missing");
            }
        }
        ViewCommand::List { global, json } => {
            let rows = service.view_list(get_target_addr(global).as_ref())?;
            if json {
                println!("{}", serde_json::to_string(&rows)?);
            } else {
                for v in rows {
                    println!(
                        "{}\t{}\t{}\t{}",
                        v.source,
                        v.definition.name,
                        v.keys.join(" / "),
                        v.definition.description.unwrap_or_default()
                    );
                }
            }
        }
        ViewCommand::Show {
            name,
            at,
            members,
            depth,
            json,
            global,
        } => {
            let at = path(at.as_deref());
            let result = service.view_show(
                &name,
                global,
                Selection {
                    at: &at,
                    members,
                    depth: depth.or(if json { None } else { Some(1) }),
                },
            )?;
            print_group(&result, json)?;
        }
        ViewCommand::Files {
            name,
            at,
            json,
            global,
        } => {
            let at = path(at.as_deref());
            // Pages keep memory bounded on views that select very many files.
            let (mut offset, size) = (0, 100_000);
            if json {
                print!("[");
            }
            loop {
                let page = service.view_files(&name, global, &at, "", (offset, size))?;
                for (i, f) in page.files.iter().enumerate() {
                    if json {
                        let comma = if offset + i as u64 == 0 { "" } else { "," };
                        print!("{comma}{}", serde_json::to_string(f)?);
                    } else {
                        println!("{}", f.path);
                    }
                }
                offset += page.files.len() as u64;
                if page.files.is_empty() || offset >= page.total {
                    break;
                }
            }
            if json {
                println!("]");
            }
        }
        ViewCommand::Export { name, global } => print!(
            "{}",
            crate::definitions::yaml(&service.view_definition(&name, global)?)?
        ),
        ViewCommand::Delete { name, global } => {
            service.view_delete(&name, get_target_addr(global).as_ref())?
        }
    }
    Ok(())
}
fn print_group(g: &Group, json: bool) -> Result<()> {
    fn show(g: &Group, label: &str, indent: usize) {
        let s = &g.statuses;
        let time = |t: Option<i64>| t.map_or_else(|| "-".into(), |n| n.to_string());
        println!(
            "{:indent$}{label}\t{}\t{}\t{}\t{}/{}/{}/{}\t{}{}\t{}",
            "",
            g.dataset_count,
            g.file_count,
            g.total_bytes,
            s.healthy,
            s.broken,
            s.broken_deps,
            s.unverified,
            time(g.oldest_verified_at),
            if g.never_verified { " (never)" } else { "" },
            time(g.latest_created_at)
        );
        for (key, group) in &g.groups {
            show(group, key, indent + 2)
        }
    }
    if json {
        println!("{}", serde_json::to_string(g)?);
    } else {
        println!(
            "GROUP\tDATASETS\tFILES\tBYTES\tHEALTHY/BROKEN/DEPS/UNVERIFIED\tOLDEST CHECK\tLATEST REGISTRATION"
        );
        show(g, "Total", 0);
        if let Some(ids) = &g.members {
            for id in ids {
                println!("{id}");
            }
        }
    }
    Ok(())
}
