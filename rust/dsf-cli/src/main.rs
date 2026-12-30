use anyhow::Result;
use clap::Parser;
use dsf_cli::cli::{Cli, run};

#[tokio::main]
async fn main() -> Result<std::process::ExitCode> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => Ok(std::process::ExitCode::SUCCESS),
        Err(e) => match e.downcast::<dsf_cli::cli::VerificationExit>() {
            Ok(status) => Ok(status.0.into()),
            Err(e) => Err(e),
        },
    }
}
