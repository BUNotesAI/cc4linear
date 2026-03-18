use clap::Parser;
use std::path::PathBuf;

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
    let _cli = Cli::parse();
    // TODO: init tracing, start engine
    Ok(())
}
