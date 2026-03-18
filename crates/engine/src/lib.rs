mod config;
mod error;
mod linear;
mod prompt;
mod runner;
mod session;
mod state;
mod types;
mod webhook;
mod workdir;

use std::path::Path;

use tokio::task::JoinHandle;
use tracing::info;

use crate::config::Config;
use crate::webhook::WebhookState;
pub use error::EngineError;

pub enum EngineStatus {
    Idle,
    Busy,
}

pub struct Engine {
    config: Config,
    server_handle: JoinHandle<()>,
    tunnel_handle: Option<tokio::process::Child>,
}

impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError> {
        // Load .env from the same directory as config file
        if let Some(dir) = config_path.parent() {
            let env_path = dir.join(".env");
            if env_path.exists() {
                if let Err(e) = dotenvy::from_path(&env_path) {
                    tracing::warn!(path = %env_path.display(), error = %e, ".env load failed");
                }
            }
        }

        let config = Config::load(config_path)?;
        info!(
            repo_count = config.repos().len(),
            "config loaded"
        );

        // Webhook server setup
        let webhook_secret = std::env::var("LINEAR_WEBHOOK_SECRET")
            .map_err(|_| EngineError::Webhook("LINEAR_WEBHOOK_SECRET env var is required".into()))?;
        let port: u16 = std::env::var("CYRUS_SERVER_PORT")
            .unwrap_or_else(|_| "3456".into())
            .parse()
            .map_err(|e| EngineError::Webhook(format!("invalid CYRUS_SERVER_PORT: {e}")))?;

        let state = WebhookState { webhook_secret };
        let router = webhook::webhook_router(state);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| EngineError::Webhook(format!("failed to bind port {port}: {e}")))?;

        info!(port, "axum server listening");

        let server_handle = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, router).await {
                tracing::error!("axum server error: {e}");
            }
        });

        // Cloudflare tunnel (optional)
        let tunnel_handle = if let Ok(token) = std::env::var("CLOUDFLARE_TOKEN") {
            info!("starting cloudflared tunnel");
            let child = tokio::process::Command::new("cloudflared")
                .args(["tunnel", "run", "--token", &token, "cc4linear"])
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| EngineError::Webhook(format!("failed to start cloudflared: {e}")))?;
            Some(child)
        } else {
            info!("CLOUDFLARE_TOKEN not set, skipping tunnel");
            None
        };

        Ok(Self {
            config,
            server_handle,
            tunnel_handle,
        })
    }

    pub async fn shutdown(mut self) {
        info!("engine shutting down");
        self.server_handle.abort();
        if let Some(ref mut child) = self.tunnel_handle {
            let _ = child.kill().await;
        }
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus::Idle
    }
}
