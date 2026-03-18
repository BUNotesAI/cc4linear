use clap::Parser;
use std::path::PathBuf;

use cc4linear_engine::Engine;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(name = "cc4linear", about = "Linear → Claude Code automation")]
struct Cli {
    /// Path to config file
    #[arg(short, long, default_value_os_t = default_config_path())]
    config: PathBuf,
}

fn default_config_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".cc4linear/config.json")
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Default to info, but suppress noisy h2/hyper frame-level debug logs
    let filter = EnvFilter::try_from_env("CC4LINEAR_LOG_LEVEL")
        .unwrap_or_else(|_| EnvFilter::new("info"))
        .add_directive("h2=info".parse().unwrap())
        .add_directive("hyper_util=info".parse().unwrap())
        .add_directive("hyper=info".parse().unwrap());
    tracing_subscriber::fmt().with_env_filter(filter).init();

    let cli = Cli::parse();
    info!("cc4linear starting");

    let engine = Engine::start(&cli.config).await?;

    tokio::signal::ctrl_c().await?;

    engine.shutdown().await;
    Ok(())
}
