mod config;
mod error;
mod linear;
mod mcp;
mod prompt;
mod runner;
mod session;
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
    cleanup_handle: JoinHandle<()>,
}

impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError> {
        let config = Config::load(config_path)?;
        info!(
            repo_count = config.repos().len(),
            "config loaded"
        );

        // Build LinearClient from global token
        let linear_client = Arc::new(LinearClient::new(
            OAuthToken {
                access_token: config.linear_token.clone(),
                refresh_token: config.linear_refresh_token.clone(),
            },
            config.linear_client_id.clone().unwrap_or_default(),
            config.linear_client_secret.clone().unwrap_or_default(),
            config_path.to_path_buf(),
        ));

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
        let port = config.port;
        let state = WebhookState {
            webhook_secret: config.webhook_secret.clone(),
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
        let tunnel_handle = if let Some(ref token) = config.cloudflare_token {
            let protocol = config.tunnel_protocol.as_str();
            info!(protocol = %protocol, "starting cloudflared tunnel");
            let mut child = tokio::process::Command::new("cloudflared")
                .args(["tunnel", "--protocol", protocol, "run", "--token", token, "cc4linear"])
                .stderr(std::process::Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| EngineError::Webhook(format!("failed to start cloudflared: {e}")))?;

            // Spawn a task to read cloudflared stderr and log connection details
            if let Some(stderr) = child.stderr.take() {
                tokio::spawn(async move {
                    use tokio::io::{AsyncBufReadExt, BufReader};
                    let reader = BufReader::new(stderr);
                    let mut lines = reader.lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        // ERR check first — ERR lines may also contain connIndex=
                        if line.contains("ERR") {
                            tracing::warn!(tunnel_log = %line, "cloudflared error");
                        } else if line.contains("Registered tunnel connection")
                            || line.contains("Connection registered")
                        {
                            // Connection established: ip, location, protocol, connIndex
                            info!(tunnel_log = %line, "cloudflared connection established");
                        } else if line.contains("Initial protocol")
                            || line.contains("Generated Connector ID")
                            || line.contains("Starting tunnel")
                            || line.contains("Version ")
                        {
                            info!(tunnel_log = %line, "cloudflared");
                        } else if line.contains("INF") {
                            tracing::debug!(tunnel_log = %line, "cloudflared");
                        } else if line.contains("WRN") {
                            tracing::warn!(tunnel_log = %line, "cloudflared warning");
                        }
                    }
                });
            }

            Some(child)
        } else {
            info!("CLOUDFLARE_TOKEN not set, skipping tunnel");
            None
        };

        // Periodic cleanup: kill stale tmux windows + dead sessions every 30 minutes
        let cleanup_sm = Arc::clone(&session_manager);
        let cleanup_handle = tokio::spawn(async move {
            use tokio::time::{sleep, Duration};
            const INTERVAL_MINS: u64 = 30;
            const MAX_AGE_MINS: u64 = 90;
            loop {
                sleep(Duration::from_secs(INTERVAL_MINS * 60)).await;
                runner::kill_stale_windows(MAX_AGE_MINS);
                cleanup_sm.cleanup_dead_sessions().await;
            }
        });

        Ok(Self {
            _config: config,
            session_manager,
            server_handle,
            tunnel_handle,
            event_loop_handle,
            cleanup_handle,
        })
    }

    pub async fn shutdown(mut self) {
        info!("engine shutting down");
        self.cleanup_handle.abort();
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
