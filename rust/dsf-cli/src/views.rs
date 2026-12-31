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
    /// Save a grouping rule, or import a definition exported as YAML
    Create {
        #[arg(required_unless_present_any = ["file","from"])]
        name: Option<String>,
        #[arg(long,conflicts_with_all=["name","group_by","filters","description","scope"])]
        file: Option<PathBuf>,
        /// Import each JSON or YAML view in a directory
        #[arg(long,conflicts_with_all=["file","name","group_by","filters","description"])]
        from: Option<PathBuf>,
        #[arg(long, required_unless_present_any = ["file","from"])]
        group_by: Vec<String>,
        #[arg(long = "where")]
        filters: Vec<String>,
        #[arg(long)]
        scope: Option<Scope>,
        #[arg(long)]
        description: Option<String>,
        #[arg(long)]
        overwrite: bool,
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
            name,
            file,
            from,
            group_by,
            filters,
            scope,
            description,
            overwrite,
            global,
        } => {
            if let Some(dir) = from {
                let target = get_target_addr(global);
                return crate::definitions::import(&dir, |doc| {
                    let mut def: Definition = serde_json::from_value(doc)?;
                    if let Some(scope) = scope.or(global.then_some(Scope::Global)) {
                        def.scope = scope;
                    }
                    Ok(service.view_import(&def, overwrite, target.as_ref())?)
                });
            }
            let def = if let Some(file) = file {
                serde_yaml::from_reader(std::fs::File::open(file)?)?
            } else {
                Definition::new(
                    name.context("missing name")?,
                    group_by,
                    filters,
                    scope.unwrap_or(if global { Scope::Global } else { Scope::All }),
                    description,
                )
            };
            let coverage =
                service.view_create(&def, overwrite, get_target_addr(global).as_ref())?;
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
                        v.definition.group_by.join(" / "),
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
                    prefix: None,
                },
            )?;
            print_group(&result, json)?;
        }
        ViewCommand::Export { name, global } => print!(
            "{}",
            serde_yaml::to_string(&service.view_definition(&name, global)?)?
        ),
        ViewCommand::Delete { name, global } => {
            service.view_delete(&name, get_target_addr(global).as_ref())?
        }
    }
    Ok(())
}
pub fn temporary(
    service: &DSFService,
    group_by: Vec<String>,
    filters: Vec<String>,
    global: bool,
    prefix: Option<&str>,
    json: bool,
) -> Result<()> {
    let def = Definition::new(
        "preview".into(),
        group_by,
        filters,
        if global { Scope::Global } else { Scope::All },
        None,
    );
    let group = service.group(
        &def,
        Selection {
            prefix,
            depth: if json { None } else { Some(1) },
            ..Default::default()
        },
    )?;
    print_group(&group, json)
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
