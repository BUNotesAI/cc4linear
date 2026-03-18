mod config;
mod error;
mod linear;
mod mcp;
mod prompt;
mod runner;
mod session;
mod state;
mod store;
mod types;
mod webhook;
mod workdir;

use std::path::Path;
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tracing::info;

use crate::config::Config;
use crate::linear::{LinearClient, OAuthToken};
use crate::session::SessionManager;
use crate::types::WebhookEvent;
use crate::webhook::WebhookState;
pub use error::EngineError;

pub enum EngineStatus {
    Idle,
    Busy,
}

pub struct Engine {
    _config: Config,
    session_manager: Arc<SessionManager>,
    server_handle: JoinHandle<()>,
    tunnel_handle: Option<tokio::process::Child>,
    event_loop_handle: JoinHandle<()>,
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

        // Build LinearClient from global token
        let linear_client = Arc::new(LinearClient::new(OAuthToken {
            access_token: config.linear_token.clone(),
            refresh_token: config.linear_refresh_token.clone(),
        }));

        // Open persistent store
        let db_path = config_path
            .parent()
            .unwrap_or(Path::new("."))
            .join("cc4linear.db");
        let store = Arc::new(store::Store::open(&db_path)?);

        // Session manager
        let session_manager = Arc::new(SessionManager::new(
            Arc::clone(&linear_client),
            Arc::clone(&store),
        ));

        // Restore any sessions that were active before restart
        session_manager.restore_sessions().await;

        // Webhook channel (bounded, backpressure if 64 events queued)
        let (event_tx, event_rx) = mpsc::channel::<WebhookEvent>(64);

        // Webhook server setup
        let webhook_secret = std::env::var("LINEAR_WEBHOOK_SECRET")
            .map_err(|_| EngineError::Webhook("LINEAR_WEBHOOK_SECRET env var is required".into()))?;
        let port: u16 = std::env::var("CYRUS_SERVER_PORT")
            .unwrap_or_else(|_| "3456".into())
            .parse()
            .map_err(|e| EngineError::Webhook(format!("invalid CYRUS_SERVER_PORT: {e}")))?;

        let state = WebhookState {
            webhook_secret,
            event_tx,
        };
        let router = webhook::webhook_router(state, Arc::clone(&linear_client));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .map_err(|e| EngineError::Webhook(format!("failed to bind port {port}: {e}")))?;

        info!(port, "axum server listening");

        let server_handle = tokio::spawn(async move {
            if let Err(e) = axum::serve(listener, router).await {
                tracing::error!("axum server error: {e}");
            }
        });

        // Event loop: receives webhook events, dispatches to session manager
        let sm = Arc::clone(&session_manager);
        let cfg = config.clone();
        let event_loop_handle = tokio::spawn(event_loop(event_rx, sm, cfg));

        // Cloudflare tunnel (optional)
        let tunnel_handle = if let Ok(token) = std::env::var("CLOUDFLARE_TOKEN") {
            info!("starting cloudflared tunnel");
            let child = tokio::process::Command::new("cloudflared")
                .args(["tunnel", "--protocol", "http2", "run", "--token", &token, "cc4linear"])
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| EngineError::Webhook(format!("failed to start cloudflared: {e}")))?;
            Some(child)
        } else {
            info!("CLOUDFLARE_TOKEN not set, skipping tunnel");
            None
        };

        Ok(Self {
            _config: config,
            session_manager,
            server_handle,
            tunnel_handle,
            event_loop_handle,
        })
    }

    pub async fn shutdown(mut self) {
        info!("engine shutting down");
        self.event_loop_handle.abort();
        self.server_handle.abort();
        self.session_manager.stop_all().await;
        if let Some(ref mut child) = self.tunnel_handle {
            let _ = child.kill().await;
        }
    }

    pub fn status(&self) -> EngineStatus {
        if self.session_manager.active_count() > 0 {
            EngineStatus::Busy
        } else {
            EngineStatus::Idle
        }
    }
}

async fn event_loop(
    mut rx: mpsc::Receiver<WebhookEvent>,
    session_manager: Arc<SessionManager>,
    config: Config,
) {
    info!("event loop started");
    while let Some(event) = rx.recv().await {
        session_manager.handle_event(event, &config).await;
    }
    info!("event loop ended (channel closed)");
}
