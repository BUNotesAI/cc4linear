use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "cc4linear", about = "Linear → Claude Code automation")]
struct Cli {
    /// Path to config file
    #[arg(short, long, default_value = "~/.cc4linear/config.json")]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    // TODO: init tracing, start engine
    Ok(())
}
