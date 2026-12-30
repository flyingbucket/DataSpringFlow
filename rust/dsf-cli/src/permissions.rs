use anyhow::{Context, Result, bail, ensure};
use clap::{Args, ValueEnum};
use directories::{BaseDirs, ProjectDirs};
use dsf_core::{
    backend::{GlobalBackendAddr, SqliteBackend, SqliteConfig, StackedBackendConfig},
    config::{AppConfig, DEFAULT_ADMIN, GLOBAL_CONFIG, Groups, InstallMode},
    utils::{get_username, is_root},
};
use std::{
    fs,
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
    process::Command,
};
use walkdir::WalkDir;

#[derive(Debug, Args, Default)]
pub struct GroupOptions {
    /// Group allowed to write the global registry
    #[arg(long, requires = "global")]
    admin_group: Option<String>,
    /// Restrict reads to this group and the administrators
    #[arg(long, requires = "global")]
    reader_group: Option<String>,
    /// Explicitly opt in to cross-user private registry audit
    #[arg(long, requires = "global", conflicts_with = "no_audit")]
    auditor_group: Option<String>,
    /// Disable private registry audit (default for new installations)
    #[arg(long, requires = "global")]
    no_audit: bool,
    /// Reapply permissions from the existing global configuration
    #[arg(long, requires = "global")]
    reapply_permissions: bool,
}
#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Role {
    Admin,
    Auditor,
    Reader,
}
fn run(cmd: &mut Command) -> Result<()> {
    let output = cmd
        .output()
        .with_context(|| format!("Could not run {cmd:?}"))?;
    ensure!(
        output.status.success(),
        "{cmd:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
fn exists(group: &str) -> Result<bool> {
    ensure!(
        !group.is_empty()
            && !group.starts_with('-')
            && group
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c)),
        "Invalid group name {group:?}"
    );
    match Command::new("getent")
        .args(["group", group])
        .output()?
        .status
        .code()
    {
        Some(0) => Ok(true),
        Some(2) => Ok(false),
        _ => bail!("Unable to resolve group {group}"),
    }
}
fn groups() -> Result<Groups> {
    Ok(AppConfig::read(Path::new(GLOBAL_CONFIG))?.global_groups())
}
fn project() -> Result<ProjectDirs> {
    ProjectDirs::from("io", "flyingbucket", "dataspringflow")
        .context("Cannot determine user directories")
}
fn config(db: SqliteConfig) -> AppConfig {
    AppConfig {
        hash: Default::default(),
        update: Default::default(),
        mode: InstallMode::User,
        config_path: None,
        groups: None,
        backend: StackedBackendConfig::new(db, vec![]),
    }
}
pub fn init(global: bool, options: GroupOptions) -> Result<()> {
    if global {
        init_global(options)?
    } else {
        init_user()?
    }
    println!("Initialization finished successfully.");
    Ok(())
}

fn init_global(options: GroupOptions) -> Result<()> {
    ensure!(is_root(), "Global installation requires root privileges");
    let file = Path::new(GLOBAL_CONFIG);
    let data = Path::new("/var/lib/dataspringflow");
    let existing = file.try_exists()?;
    ensure!(
        existing || !options.reapply_permissions,
        "No existing global config to reapply"
    );
    let mut cfg = if existing {
        AppConfig::read(file)?
    } else {
        config(SqliteConfig::new(data.join("dsf.db")))
    };
    ensure!(
        cfg.backend.private_sqlite_cfg.db_path.parent() == Some(data),
        "Global database must be inside {}",
        data.display()
    );
    let mut g = if existing {
        cfg.global_groups()
    } else {
        Groups::default()
    };
    if let Some(admin) = options.admin_group {
        g.admin = admin
    }
    if let Some(reader) = options.reader_group {
        g.reader = Some(reader)
    }
    if options.no_audit {
        g.auditor = None
    } else if let Some(auditor) = options.auditor_group {
        g.auditor = Some(auditor)
    }
    for group in std::iter::once(&g.admin).chain(&g.reader).chain(&g.auditor) {
        if !exists(group)? {
            run(Command::new("groupadd").arg(group))?;
            if !g.managed.contains(group) {
                g.managed.push(group.clone())
            }
        }
    }
    fs::create_dir_all(file.parent().unwrap())?;
    fs::create_dir_all(data)?;
    ensure!(
        !data.is_symlink(),
        "Refusing a symlinked registry directory"
    );
    // Restrict access before opening or migrating any database with file paths.
    if g.reader.is_some() {
        fs::set_permissions(data, fs::Permissions::from_mode(0o700))?;
    }
    fs::create_dir_all(data.join("descriptions"))?;
    ensure!(
        !cfg.backend.private_sqlite_cfg.db_path.is_symlink(),
        "Refusing a symlinked database"
    );
    // A read-only process cannot recreate missing WAL sidecar files.
    cfg.backend.private_sqlite_cfg.wal = false;
    SqliteBackend::new(cfg.backend.private_sqlite_cfg.clone())?;
    apply_permissions(data, &g, true)?;
    cfg.groups = Some(g);
    fs::write(file, serde_yaml::to_string(&cfg)?)?;
    fs::set_permissions(file, fs::Permissions::from_mode(0o644))?;
    Ok(())
}

fn apply_permissions(data: &Path, g: &Groups, change_owner: bool) -> Result<()> {
    for entry in WalkDir::new(data)
        .contents_first(true)
        .follow_root_links(false)
    {
        let item = entry?;
        let path = item.path();
        let meta = fs::symlink_metadata(path)?;
        ensure!(
            meta.is_dir() || (meta.is_file() && meta.nlink() == 1),
            "Refusing special or linked registry entry {}",
            path.display()
        );
        if change_owner {
            run(Command::new("chown")
                .args(["-h", &format!("root:{}", g.admin), "--"])
                .arg(path))?;
        }
        let dir = meta.is_dir();
        let restricted = g.reader.is_some();
        let mode = match (dir, restricted) {
            (true, true) => 0o2770,
            (true, false) => 0o2775,
            (false, true) => 0o660,
            (false, false) => 0o664,
        };
        // Reset obsolete named and default reader ACLs on this registry only.
        if restricted || Command::new("setfacl").arg("--version").output().is_ok() {
            run(Command::new("setfacl").args(["-b", "--"]).arg(path))?;
            if dir {
                run(Command::new("setfacl").args(["-k", "--"]).arg(path))?;
            }
        }
        fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        if let Some(reader) = &g.reader {
            run(Command::new("setfacl")
                .args(["-m", &format!("g:{reader}:rX"), "--"])
                .arg(path))?;
            if dir {
                run(Command::new("setfacl")
                    .args([
                        "-d",
                        "-m",
                        &format!("u::rwx,g::rwx,g:{reader}:r-x,m::rwx,o::---"),
                        "--",
                    ])
                    .arg(path))?;
            }
        } else if dir && Command::new("setfacl").arg("--version").output().is_ok() {
            run(Command::new("setfacl")
                .args(["-d", "-m", "u::rwx,g::rwx,o::r-x", "--"])
                .arg(path))?;
        }
    }
    Ok(())
}

fn init_user() -> Result<()> {
    let dirs = project()?;
    let data = dirs.data_dir();
    let file = dirs.config_dir().join("config.yaml");
    fs::create_dir_all(dirs.config_dir())?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(data)?;
    fs::create_dir_all(data.join("descriptions"))?;
    let mut cfg = if file.try_exists()? {
        AppConfig::read(&file)?
    } else {
        let mut db = SqliteConfig::new(data.join("dsf.db"));
        db.wal = true;
        config(db)
    };
    let global = Path::new(GLOBAL_CONFIG);
    let mut auditor = None;
    if global.try_exists()? {
        let g = groups()?;
        for group in std::iter::once(&g.admin).chain(&g.reader).chain(&g.auditor) {
            ensure!(
                exists(group)?,
                "Missing configured group {group}. Ask the administrator to reapply permissions."
            );
        }
        let addr = GlobalBackendAddr::Sqlite {
            config_path: global.into(),
        };
        if !cfg.backend.global_repos.contains(&addr) {
            cfg.backend.global_repos.push(addr)
        }
        auditor = g.auditor;
        if auditor.is_some() {
            cfg.backend.private_sqlite_cfg.wal = false;
        }
    }
    SqliteBackend::new(cfg.backend.private_sqlite_cfg.clone())?;
    fs::write(file, serde_yaml::to_string(&cfg)?)?;
    if let Some(group) = auditor {
        fs::write(dirs.config_dir().join("audit-group"), &group)?;
        audit_acl(data, &group, false)?;
    } else {
        println!("未启用审计，未修改家目录权限");
    }
    Ok(())
}
fn audit_acl(data: &Path, group: &str, revoke: bool) -> Result<()> {
    ensure!(exists(group)?, "Unknown group {group}");
    let base = BaseDirs::new().context("Cannot determine user home")?;
    let home = base.home_dir();
    audit_acl_at(data, home, group, revoke)
}
fn audit_acl_at(data: &Path, home: &Path, group: &str, revoke: bool) -> Result<()> {
    let mut parents: Vec<_> = data
        .ancestors()
        .skip(1)
        .take_while(|p| p.starts_with(home))
        .collect();
    parents.reverse();
    let change = |path: &Path, flags: &[&str], perm: &str| -> Result<()> {
        let rule = if revoke {
            format!("g:{group}")
        } else {
            format!("g:{group}:{perm}")
        };
        let action = if revoke { "-x" } else { "-m" };
        println!("setfacl {flags:?} {action} {rule} {}", path.display());
        run(Command::new("setfacl")
            .args(flags)
            .args([action, &rule, "--"])
            .arg(path))
    };
    for parent in parents {
        change(parent, &[], "--x")?;
    }
    if data.try_exists()? {
        change(data, &["-R", "-P"], "rX")?;
        for item in WalkDir::new(data).follow_root_links(false) {
            let item = item?;
            if item.file_type().is_dir() {
                change(item.path(), &["-d"], "rX")?;
            }
        }
    }
    Ok(())
}
pub fn revoke(previous: Option<String>) -> Result<()> {
    let dirs = project()?;
    let saved = dirs.config_dir().join("audit-group");
    let name = if let Some(name) = previous {
        name
    } else if saved.try_exists()? {
        fs::read_to_string(&saved)?
    } else {
        if Path::new(GLOBAL_CONFIG).exists() {
            groups()?.auditor.unwrap_or_else(|| DEFAULT_ADMIN.into())
        } else {
            DEFAULT_ADMIN.into()
        }
    };
    audit_acl(dirs.data_dir(), name.trim(), true)?;
    if saved.try_exists()? && fs::read_to_string(&saved)?.trim() == name.trim() {
        fs::remove_file(saved)?;
    }
    Ok(())
}
fn role_group(g: &Groups, role: Role) -> Result<&str> {
    let group = match role {
        Role::Admin => return Ok(&g.admin),
        Role::Reader => g.reader.as_deref().context("Global access is public")?,
        Role::Auditor => g.auditor.as_deref().context("Audit disabled")?,
    };
    ensure!(
        g.managed.iter().any(|m| m == group),
        "Group {group} is externally managed. Ask its administrator to manage membership."
    );
    Ok(group)
}
pub fn grant(username: Option<String>, role: Role) -> Result<()> {
    let g = groups()?;
    let group = role_group(&g, role)?;
    ensure!(exists(group)?, "Group {group} does not exist");
    let user = match username {
        Some(s) => s,
        None => get_username()?,
    };
    ensure!(
        !user.is_empty() && !user.starts_with('-'),
        "Invalid username"
    );
    let mut command = if is_root() {
        Command::new("usermod")
    } else {
        let mut c = Command::new("sudo");
        c.arg("usermod");
        c
    };
    run(command.args(["-aG", group, "--", &user]))?;
    println!("Granted {group} to {user}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_membership_is_not_managed() {
        let g = Groups {
            reader: Some("external".into()),
            auditor: Some("audit".into()),
            managed: vec!["audit".into()],
            ..Default::default()
        };
        assert!(role_group(&g, Role::Reader).is_err());
        assert_eq!(role_group(&g, Role::Auditor).unwrap(), "audit");
        assert_eq!(role_group(&g, Role::Admin).unwrap(), DEFAULT_ADMIN);
    }
    #[test]
    fn audit_can_be_revoked_without_changing_other_acls() {
        if Command::new("setfacl").arg("--version").output().is_err() {
            return;
        }
        let home = tempfile::tempdir().unwrap();
        let gid = fs::metadata(home.path()).unwrap().gid().to_string();
        let data = home.path().join(".local/share/dataspringflow");
        fs::create_dir_all(data.join("descriptions")).unwrap();
        let db = data.join("dsf.db");
        fs::write(&db, "").unwrap();
        let read = |path: &Path| {
            let out = Command::new("getfacl")
                .args(["-cn"])
                .arg(path)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };
        audit_acl_at(&data, home.path(), &gid, false).unwrap();
        assert!(read(home.path()).contains(&format!("group:{gid}:--x")));
        assert!(read(&db).contains(&format!("group:{gid}:r--")));
        assert!(read(&data).contains(&format!("default:group:{gid}:r-x")));
        audit_acl_at(&data, home.path(), &gid, true).unwrap();
        for path in [home.path(), &data, &db] {
            assert!(!read(path).contains(&format!("group:{gid}:")));
        }
    }
    #[test]
    fn reader_acl_is_inherited_and_can_be_removed() {
        if Command::new("setfacl").arg("--version").output().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let gid = fs::metadata(dir.path()).unwrap().gid();
        let g = Groups {
            reader: Some(gid.to_string()),
            ..Default::default()
        };
        let db = dir.path().join("db");
        fs::write(&db, "").unwrap();
        apply_permissions(dir.path(), &g, false).unwrap();
        let new = dir.path().join("description");
        fs::write(&new, "").unwrap();
        for p in [&db, &new] {
            assert_eq!(fs::metadata(p).unwrap().mode() & 0o777, 0o660);
            let acl = Command::new("getfacl")
                .args(["-cn"])
                .arg(p)
                .output()
                .unwrap();
            assert!(String::from_utf8_lossy(&acl.stdout).contains(&format!("group:{gid}:r")));
        }
        apply_permissions(dir.path(), &Groups::default(), false).unwrap();
        assert_eq!(fs::metadata(&db).unwrap().mode() & 0o777, 0o664);
        assert_eq!(fs::metadata(dir.path()).unwrap().mode() & 0o7777, 0o2775);
    }
}
