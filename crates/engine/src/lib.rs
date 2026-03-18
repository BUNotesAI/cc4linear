mod config;
mod error;
mod webhook;

use std::path::Path;

use tracing::info;

use crate::config::Config;
pub use error::EngineError;

pub enum EngineStatus {
    Idle,
    Busy,
}

pub struct Engine {
    config: Config,
}

impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError> {
        // Load .env from the same directory as config file
        if let Some(dir) = config_path.parent() {
            let env_path = dir.join(".env");
            if env_path.exists() {
                dotenvy::from_path(&env_path).ok();
            }
        }

        let config = Config::load(config_path)?;
        info!(
            repo_count = config.repos().len(),
            "config loaded"
        );

        Ok(Self { config })
    }

    pub async fn shutdown(&self) {
        info!("engine shutting down");
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus::Idle
    }
}
