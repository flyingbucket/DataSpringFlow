use std::path::PathBuf;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Report availability without downloading assets (exit 10 when newer)
    #[arg(long, conflicts_with_all=["from","version","rollback"])]
    check: bool,
    /// Select an exact version, including a prerelease
    #[arg(long, conflicts_with = "rollback")]
    version: Option<String>,
    /// Skip the confirmation prompt
    #[arg(long)]
    yes: bool,
    /// Continue despite busy datasets, checkpoints or running processes
    #[arg(long)]
    force: bool,
    /// Use a local installer and signed checksums, without any networking
    #[arg(long, requires = "sums", conflicts_with = "rollback")]
    from: Option<PathBuf>,
    #[arg(long, requires = "from")]
    sums: Option<PathBuf>,
    /// Defaults to SHA256SUMS.minisig next to --sums
    #[arg(long, requires = "sums")]
    sig: Option<PathBuf>,
    /// Restore dsf.prev only if the database is still compatible
    #[arg(long)]
    rollback: bool,
}

#[cfg(not(all(feature = "self-update", target_os = "linux", target_arch = "x86_64")))]
pub fn run(_: Args) -> anyhow::Result<()> {
    if cfg!(feature = "self-update") {
        anyhow::bail!("No installer available for this platform")
    }
    anyhow::bail!("This build does not include self-update")
}

#[cfg(all(feature = "self-update", target_os = "linux", target_arch = "x86_64"))]
mod enabled;
#[cfg(all(feature = "self-update", target_os = "linux", target_arch = "x86_64"))]
mod transport;
#[cfg(all(feature = "self-update", target_os = "linux", target_arch = "x86_64"))]
pub use enabled::run;
