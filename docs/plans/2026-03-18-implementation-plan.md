# cc4linear-rs Implementation Plan

> **For Claude:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task.

**Goal:** Build a pure-Rust replacement for cc4linear-cljs that receives Linear webhooks, routes issues to repos, launches Claude Code in tmux, and posts results back as Linear activities.

**Architecture:** 2-crate Cargo workspace — thin `app` binary shell + deep `engine` module with 3-method public API (`start`, `shutdown`, `status`). All complexity lives inside `engine` behind `pub(crate)` modules: webhook, linear, session, runner, workdir, prompt, config, mcp.

**Tech Stack:** Rust, tokio, axum, reqwest, serde, clap, tracing, hmac/sha2, dotenvy

---

## Phase 1: Skeleton (compile + run)

### Task 1: Cargo Workspace Setup

**Files:**
- Create: `Cargo.toml` (workspace root)
- Create: `crates/app/Cargo.toml`
- Create: `crates/app/src/main.rs`
- Create: `crates/engine/Cargo.toml`
- Create: `crates/engine/src/lib.rs`

**Step 1: Create workspace root Cargo.toml**

```toml
[workspace]
resolver = "2"
members = ["crates/app", "crates/engine"]
```

**Step 2: Create engine crate**

`crates/engine/Cargo.toml`:
```toml
[package]
name = "cc4linear-engine"
version = "0.1.0"
edition = "2021"

[dependencies]
tokio = { version = "1", features = ["full"] }
axum = "0.8"
reqwest = { version = "0.12", features = ["json"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
thiserror = "2"
hmac = "0.12"
sha2 = "0.10"
hex = "0.4"
dotenvy = "0.15"
clap = { version = "4", features = ["derive"] }
tower-http = { version = "0.6", features = ["trace"] }
```

`crates/engine/src/lib.rs`:
```rust
mod config;
mod error;
mod webhook;

pub use error::EngineError;

pub enum EngineStatus {
    Idle,
    Busy,
}

pub struct Engine;

impl Engine {
    pub async fn start(config_path: &std::path::Path) -> Result<Self, EngineError> {
        todo!()
    }

    pub async fn shutdown(&self) {
        todo!()
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus::Idle
    }
}
```

**Step 3: Create app crate**

`crates/app/Cargo.toml`:
```toml
[package]
name = "cc4linear"
version = "0.1.0"
edition = "2021"

[dependencies]
cc4linear-engine = { path = "../engine" }
clap = { version = "4", features = ["derive"] }
tokio = { version = "1", features = ["full"] }
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
```

`crates/app/src/main.rs`:
```rust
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
```

Also add `anyhow = "1"` to app's dependencies.

**Step 4: Verify it compiles**

Run: `cargo build`
Expected: Compiles with warnings about unused/todo

**Step 5: Commit**

```bash
git add Cargo.toml crates/
git commit -m "feat: scaffold Cargo workspace with app + engine crates"
```

---

### Task 2: Error Types

**Files:**
- Create: `crates/engine/src/error.rs`

**Step 1: Write EngineError**

```rust
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("config error: {0}")]
    Config(String),

    #[error("webhook error: {0}")]
    Webhook(String),

    #[error("linear API error: {0}")]
    Linear(String),

    #[error("runner error: {0}")]
    Runner(String),

    #[error("workdir error: {0}")]
    Workdir(String),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),
}
```

**Step 2: Verify it compiles**

Run: `cargo build`

**Step 3: Commit**

```bash
git add crates/engine/src/error.rs
git commit -m "feat: add EngineError type with thiserror"
```

---

### Task 3: Config Loading

**Files:**
- Create: `crates/engine/src/config.rs`
- Test: inline `#[cfg(test)]` module

**Step 1: Write the failing test**

In `crates/engine/src/config.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_config() {
        let json = r#"{
            "repositories": [
                {
                    "id": "test-repo",
                    "name": "Test Repo",
                    "repositoryPath": "/tmp/test-repo",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws-123",
                    "linearWorkspaceName": "testspace",
                    "linearToken": "lin_oauth_test",
                    "isActive": true,
                    "workspaceBaseDir": "/tmp/worktrees"
                },
                {
                    "id": "workspace-repo",
                    "name": "Workspace",
                    "mode": "workspace",
                    "repositoryPath": "/tmp/workspace",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws-123",
                    "linearWorkspaceName": "testspace",
                    "linearToken": "lin_oauth_test",
                    "isActive": true
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        assert_eq!(config.repositories.len(), 2);

        let repo = &config.repositories[0];
        assert_eq!(repo.id, "test-repo");
        assert_eq!(repo.repository_path.to_str().unwrap(), "/tmp/test-repo");
        assert!(matches!(repo.mode, RepoMode::Project));
        assert_eq!(repo.base_branch, "main");
        assert!(repo.is_active);
        assert!(repo.project_keys.is_none());

        let ws = &config.repositories[1];
        assert!(matches!(ws.mode, RepoMode::Workspace));
    }

    #[test]
    fn test_deserialize_with_project_keys() {
        let json = r#"{
            "repositories": [
                {
                    "id": "keyed",
                    "name": "Keyed Repo",
                    "repositoryPath": "/tmp/keyed",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws-1",
                    "linearWorkspaceName": "space",
                    "linearToken": "tok",
                    "isActive": true,
                    "projectKeys": ["proj-a", "proj-b"]
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        let keys = config.repositories[0].project_keys.as_ref().unwrap();
        assert_eq!(keys, &["proj-a", "proj-b"]);
    }

    #[test]
    fn test_repo_mode_defaults_to_project() {
        let json = r#"{
            "repositories": [{
                "id": "x", "name": "x", "repositoryPath": "/tmp/x",
                "baseBranch": "main", "linearWorkspaceId": "w",
                "linearWorkspaceName": "w", "linearToken": "t", "isActive": true
            }]
        }"#;
        let config: Config = serde_json::from_str(json).unwrap();
        assert!(matches!(config.repositories[0].mode, RepoMode::Project));
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine config::tests`
Expected: FAIL — `Config` not defined

**Step 3: Write implementation**

```rust
use serde::Deserialize;
use std::path::{Path, PathBuf};

use crate::EngineError;

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Config {
    pub repositories: Vec<RepoConfig>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RepoConfig {
    pub id: String,
    pub name: String,
    pub repository_path: PathBuf,
    #[serde(default)]
    pub mode: RepoMode,
    pub base_branch: String,
    pub linear_workspace_id: String,
    pub linear_workspace_name: String,
    pub linear_token: String,
    pub linear_refresh_token: Option<String>,
    pub workspace_base_dir: Option<PathBuf>,
    pub project_keys: Option<Vec<String>>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum RepoMode {
    #[default]
    Project,
    Workspace,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, EngineError> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| EngineError::Config(format!("failed to read {}: {e}", path.display())))?;
        serde_json::from_str(&content)
            .map_err(|e| EngineError::Config(format!("failed to parse config: {e}")))
    }

    pub fn repos(&self) -> &[RepoConfig] {
        &self.repositories
    }
}
```

**Step 4: Run test to verify it passes**

Run: `cargo test -p cc4linear-engine config::tests`
Expected: 3 tests PASS

**Step 5: Verify against real config**

Run: `cargo test -p cc4linear-engine` (all engine tests)

**Step 6: Commit**

```bash
git add crates/engine/src/config.rs
git commit -m "feat: config loading with serde deserialization"
```

---

### Task 4: Env Loading + Tracing Init

**Files:**
- Modify: `crates/engine/src/lib.rs`
- Modify: `crates/app/src/main.rs`

**Step 1: Add env loading to Engine::start**

In `lib.rs`, update `Engine::start`:
```rust
use std::path::Path;
use tracing::info;

pub struct Engine {
    config: config::Config,
}

impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError> {
        // Load .env from same directory as config
        if let Some(parent) = config_path.parent() {
            let env_path = parent.join(".env");
            if env_path.exists() {
                dotenvy::from_path(&env_path).ok();
                info!(path = %env_path.display(), "loaded .env");
            }
        }

        let config = config::Config::load(config_path)?;
        info!(repos = config.repos().len(), "config loaded");

        Ok(Engine { config })
    }
}
```

**Step 2: Set up tracing in main.rs**

```rust
use clap::Parser;
use std::path::PathBuf;
use tracing::info;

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
    // Init tracing from CC4LINEAR_LOG_LEVEL or default INFO
    let filter = std::env::var("CC4LINEAR_LOG_LEVEL").unwrap_or_else(|_| "info".to_string());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .init();

    let cli = Cli::parse();
    info!(config = %cli.config.display(), "starting cc4linear");

    let engine = cc4linear_engine::Engine::start(&cli.config).await?;
    info!("engine started");

    // Wait for ctrl-c
    tokio::signal::ctrl_c().await?;
    info!("shutting down");
    engine.shutdown().await;

    Ok(())
}
```

Add `dirs = "6"` and `anyhow = "1"` to app's `Cargo.toml`.

**Step 3: Verify it compiles and runs**

Run: `cargo run -- --config ~/.cc4linear/config.json`
Expected: Prints log lines showing config loaded with N repos, then waits for ctrl-c

**Step 4: Commit**

```bash
git add crates/
git commit -m "feat: env loading, tracing init, CLI entry point"
```

---

### Task 5: Webhook Server + HMAC Verification

**Files:**
- Create: `crates/engine/src/webhook.rs`
- Modify: `crates/engine/src/lib.rs`

**Step 1: Write the failing test for HMAC verification**

In `crates/engine/src/webhook.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_verify_signature_valid() {
        let body = br#"{"action":"create","type":"AgentSessionEvent"}"#;
        let secret = "test-secret";

        // Compute expected signature
        use hmac::{Hmac, Mac};
        use sha2::Sha256;
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body);
        let sig = hex::encode(mac.finalize().into_bytes());

        assert!(verify_signature(body, &sig, secret));
    }

    #[test]
    fn test_verify_signature_invalid() {
        let body = br#"{"action":"create"}"#;
        let secret = "test-secret";
        assert!(!verify_signature(body, "bad-signature", secret));
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine webhook::tests`
Expected: FAIL

**Step 3: Write webhook module implementation**

```rust
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use serde_json::{json, Value};
use std::sync::Arc;
use tracing::{debug, info, warn};

pub(crate) fn verify_signature(body: &[u8], signature: &str, secret: &str) -> bool {
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    let expected = hex::encode(mac.finalize().into_bytes());
    expected == signature
}

#[derive(Clone)]
pub(crate) struct WebhookState {
    pub webhook_secret: String,
}

pub(crate) fn webhook_router(state: WebhookState) -> Router {
    Router::new()
        .route("/webhook", post(handle_webhook))
        .route("/status", get(handle_status))
        .with_state(Arc::new(state))
}

async fn handle_webhook(
    State(state): State<Arc<WebhookState>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let signature = match headers.get("linear-signature").and_then(|v| v.to_str().ok()) {
        Some(sig) => sig,
        None => {
            warn!("webhook: missing linear-signature header");
            return (StatusCode::UNAUTHORIZED, Json(json!({"error": "missing signature"})));
        }
    };

    if !verify_signature(&body, signature, &state.webhook_secret) {
        warn!("webhook: invalid signature");
        return (StatusCode::UNAUTHORIZED, Json(json!({"error": "invalid signature"})));
    }

    let payload: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => {
            warn!(%e, "webhook: failed to parse body");
            return (StatusCode::BAD_REQUEST, Json(json!({"error": "invalid JSON"})));
        }
    };

    let action = payload.get("action").and_then(|v| v.as_str()).unwrap_or("unknown");
    let event_type = payload.get("type").and_then(|v| v.as_str()).unwrap_or("unknown");
    info!(action, event_type, "webhook received");
    debug!(?payload, "webhook payload");

    // TODO: parse into WebhookEvent and dispatch to session manager

    (StatusCode::OK, Json(json!({"success": true})))
}

async fn handle_status() -> impl IntoResponse {
    Json(json!({"status": "ok"}))
}
```

**Step 4: Run tests to verify they pass**

Run: `cargo test -p cc4linear-engine webhook::tests`
Expected: 2 tests PASS

**Step 5: Commit**

```bash
git add crates/engine/src/webhook.rs
git commit -m "feat: webhook endpoint with HMAC-SHA256 signature verification"
```

---

### Task 6: Cloudflare Tunnel + Server Startup

**Files:**
- Modify: `crates/engine/src/lib.rs`
- Modify: `crates/engine/src/webhook.rs`

**Step 1: Wire up Engine::start to launch axum server + cloudflared**

Update `Engine::start` in `lib.rs`:
```rust
use std::sync::Arc;
use tokio::process::Command as TokioCommand;
use tokio::task::JoinHandle;

pub struct Engine {
    config: config::Config,
    server_handle: JoinHandle<()>,
    tunnel_handle: Option<tokio::process::Child>,
}

impl Engine {
    pub async fn start(config_path: &std::path::Path) -> Result<Self, EngineError> {
        // ... env + config loading (existing code) ...

        let webhook_secret = std::env::var("LINEAR_WEBHOOK_SECRET")
            .map_err(|_| EngineError::Config("LINEAR_WEBHOOK_SECRET not set".into()))?;

        let port: u16 = std::env::var("CC4LINEAR_PORT")
            .unwrap_or_else(|_| "3456".to_string())
            .parse()
            .map_err(|_| EngineError::Config("invalid CC4LINEAR_PORT".into()))?;

        // Start axum server
        let state = webhook::WebhookState { webhook_secret };
        let app = webhook::webhook_router(state);
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await
            .map_err(|e| EngineError::Webhook(format!("bind failed: {e}")))?;
        info!(port, "HTTP server listening");

        let server_handle = tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });

        // Start cloudflared tunnel
        let tunnel_handle = if let Ok(token) = std::env::var("CLOUDFLARE_TOKEN") {
            let child = TokioCommand::new("cloudflared")
                .args(["tunnel", "run", "--token", &token, "cc4linear"])
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| EngineError::Webhook(format!("cloudflared failed: {e}")))?;
            info!("cloudflared tunnel started");
            Some(child)
        } else {
            info!("no CLOUDFLARE_TOKEN, skipping tunnel");
            None
        };

        Ok(Engine { config, server_handle, tunnel_handle })
    }

    pub async fn shutdown(&self) {
        info!("engine shutting down");
        self.server_handle.abort();
    }

    pub fn status(&self) -> EngineStatus {
        EngineStatus::Idle
    }
}
```

**Step 2: Verify end-to-end**

Run: `cargo run -- --config ~/.cc4linear/config.json`
Then in another terminal: `curl -s http://localhost:3456/status`
Expected: `{"status":"ok"}`

Test webhook with bad signature:
```bash
curl -s -X POST http://localhost:3456/webhook \
  -H "Content-Type: application/json" \
  -H "linear-signature: bad" \
  -d '{"test":true}'
```
Expected: `{"error":"invalid signature"}`

**Step 3: Commit**

```bash
git add crates/
git commit -m "feat: axum server + cloudflared tunnel startup"
```

---

## Phase 2: Linear Interaction

### Task 7: Webhook Event Parsing

**Files:**
- Create: `crates/engine/src/types.rs`
- Modify: `crates/engine/src/webhook.rs`

**Step 1: Write the failing test for event parsing**

In `crates/engine/src/types.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_session_created() {
        let payload = serde_json::json!({
            "action": "create",
            "type": "AgentSessionEvent",
            "data": {
                "agentSession": {
                    "id": "sess-123",
                    "issue": {
                        "id": "issue-456",
                        "identifier": "PROJ-42",
                        "title": "Fix bug",
                        "description": "The bug description",
                        "url": "https://linear.app/team/issue/PROJ-42",
                        "branchName": "feat/proj-42-fix-bug",
                        "project": { "key": "my-project" },
                        "team": { "key": "PROJ" },
                        "state": { "name": "In Progress", "type": "started" },
                        "labels": { "nodes": [{"name": "Bug"}] }
                    },
                    "comment": {
                        "body": "Please fix this"
                    },
                    "guidance": ["Use TDD", "Write tests first"]
                }
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionCreated { issue, session_id, comment, guidance } => {
                assert_eq!(session_id, "sess-123");
                assert_eq!(issue.id, "issue-456");
                assert_eq!(issue.identifier, "PROJ-42");
                assert_eq!(issue.title, "Fix bug");
                assert_eq!(issue.project_key.as_deref(), Some("my-project"));
                assert_eq!(issue.team_key, "PROJ");
                assert_eq!(comment.as_deref(), Some("Please fix this"));
                assert_eq!(guidance, vec!["Use TDD", "Write tests first"]);
            }
            _ => panic!("expected SessionCreated"),
        }
    }

    #[test]
    fn test_parse_session_prompted() {
        let payload = serde_json::json!({
            "action": "create",
            "type": "AgentSessionEvent",
            "data": {
                "agentActivity": {
                    "sessionId": "sess-123",
                    "content": { "body": "Can you also add tests?" },
                    "user": { "id": "usr-1", "name": "Alex" },
                    "signal": null
                }
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionPrompted { session_id, body, signal } => {
                assert_eq!(session_id, "sess-123");
                assert_eq!(body, "Can you also add tests?");
                assert!(signal.is_none());
            }
            _ => panic!("expected SessionPrompted"),
        }
    }

    #[test]
    fn test_parse_stop_signal() {
        let payload = serde_json::json!({
            "action": "create",
            "type": "AgentSessionEvent",
            "data": {
                "agentActivity": {
                    "sessionId": "sess-123",
                    "content": { "body": "stop" },
                    "user": { "id": "usr-1", "name": "Alex" },
                    "signal": "stop"
                }
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::SessionPrompted { signal, .. } => {
                assert_eq!(signal, Some(Signal::Stop));
            }
            _ => panic!("expected SessionPrompted"),
        }
    }

    #[test]
    fn test_parse_unassigned() {
        let payload = serde_json::json!({
            "action": "create",
            "type": "AppUserNotification",
            "data": {
                "type": "issueUnassignedFromYou",
                "issueId": "issue-789"
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::Unassigned { issue_id } => {
                assert_eq!(issue_id, "issue-789");
            }
            _ => panic!("expected Unassigned"),
        }
    }

    #[test]
    fn test_parse_issue_updated() {
        let payload = serde_json::json!({
            "action": "update",
            "type": "Issue",
            "data": {
                "id": "issue-100",
                "title": "New Title",
                "description": "New desc"
            },
            "updatedFrom": {
                "title": "Old Title"
            }
        });

        let event = WebhookEvent::parse(&payload).unwrap();
        match event {
            WebhookEvent::IssueUpdated { issue_id, changes } => {
                assert_eq!(issue_id, "issue-100");
                assert_eq!(changes.title.as_deref(), Some("New Title"));
                assert_eq!(changes.description.as_deref(), Some("New desc"));
                assert_eq!(changes.previous_title.as_deref(), Some("Old Title"));
            }
            _ => panic!("expected IssueUpdated"),
        }
    }

    #[test]
    fn test_parse_unknown_returns_none() {
        let payload = serde_json::json!({
            "action": "delete",
            "type": "Comment",
            "data": {}
        });

        let event = WebhookEvent::parse(&payload);
        assert!(event.is_none());
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine types::tests`
Expected: FAIL

**Step 3: Write types + parsing**

```rust
use serde_json::Value;

#[derive(Debug, Clone)]
pub(crate) struct IssueMinimal {
    pub id: String,
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    pub branch_name: Option<String>,
    pub project_key: Option<String>,
    pub team_key: String,
    pub state_name: String,
    pub state_type: String,
    pub labels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Signal {
    Stop,
    Continue,
    Auth,
    Select,
}

impl Signal {
    fn parse(s: &str) -> Option<Self> {
        match s {
            "stop" => Some(Signal::Stop),
            "continue" => Some(Signal::Continue),
            "auth" => Some(Signal::Auth),
            "select" => Some(Signal::Select),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct IssueChanges {
    pub title: Option<String>,
    pub description: Option<String>,
    pub previous_title: Option<String>,
    pub previous_description: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum WebhookEvent {
    SessionCreated {
        issue: IssueMinimal,
        session_id: String,
        comment: Option<String>,
        guidance: Vec<String>,
    },
    SessionPrompted {
        session_id: String,
        body: String,
        signal: Option<Signal>,
    },
    IssueUpdated {
        issue_id: String,
        changes: IssueChanges,
    },
    Unassigned {
        issue_id: String,
    },
}

impl WebhookEvent {
    pub fn parse(payload: &Value) -> Option<Self> {
        let action = payload.get("action")?.as_str()?;
        let event_type = payload.get("type")?.as_str()?;
        let data = payload.get("data")?;

        match (event_type, action) {
            ("AgentSessionEvent", "create") => {
                if let Some(session) = data.get("agentSession") {
                    // SessionCreated
                    let issue_data = session.get("issue")?;
                    let issue = IssueMinimal {
                        id: issue_data.get("id")?.as_str()?.to_string(),
                        identifier: issue_data.get("identifier")?.as_str()?.to_string(),
                        title: issue_data.get("title")?.as_str()?.to_string(),
                        description: issue_data.get("description").and_then(|v| v.as_str()).map(String::from),
                        url: issue_data.get("url")?.as_str()?.to_string(),
                        branch_name: issue_data.get("branchName").and_then(|v| v.as_str()).map(String::from),
                        project_key: issue_data.get("project")
                            .and_then(|p| p.get("key"))
                            .and_then(|k| k.as_str())
                            .map(String::from),
                        team_key: issue_data.get("team")
                            .and_then(|t| t.get("key"))
                            .and_then(|k| k.as_str())?
                            .to_string(),
                        state_name: issue_data.get("state")
                            .and_then(|s| s.get("name"))
                            .and_then(|n| n.as_str())
                            .unwrap_or("Unknown")
                            .to_string(),
                        state_type: issue_data.get("state")
                            .and_then(|s| s.get("type"))
                            .and_then(|t| t.as_str())
                            .unwrap_or("unknown")
                            .to_string(),
                        labels: issue_data.get("labels")
                            .and_then(|l| l.get("nodes"))
                            .and_then(|n| n.as_array())
                            .map(|arr| arr.iter()
                                .filter_map(|l| l.get("name").and_then(|n| n.as_str()))
                                .map(String::from)
                                .collect())
                            .unwrap_or_default(),
                    };

                    let session_id = session.get("id")?.as_str()?.to_string();
                    let comment = session.get("comment")
                        .and_then(|c| c.get("body"))
                        .and_then(|b| b.as_str())
                        .map(String::from);
                    let guidance = session.get("guidance")
                        .and_then(|g| g.as_array())
                        .map(|arr| arr.iter()
                            .filter_map(|v| v.as_str())
                            .map(String::from)
                            .collect())
                        .unwrap_or_default();

                    Some(WebhookEvent::SessionCreated { issue, session_id, comment, guidance })
                } else if let Some(activity) = data.get("agentActivity") {
                    // SessionPrompted
                    let session_id = activity.get("sessionId")?.as_str()?.to_string();
                    let body = activity.get("content")
                        .and_then(|c| c.get("body"))
                        .and_then(|b| b.as_str())?
                        .to_string();
                    let signal = activity.get("signal")
                        .and_then(|s| s.as_str())
                        .and_then(Signal::parse);

                    Some(WebhookEvent::SessionPrompted { session_id, body, signal })
                } else {
                    None
                }
            }
            ("AppUserNotification", "create") => {
                let notif_type = data.get("type")?.as_str()?;
                if notif_type == "issueUnassignedFromYou" {
                    let issue_id = data.get("issueId")?.as_str()?.to_string();
                    Some(WebhookEvent::Unassigned { issue_id })
                } else {
                    None
                }
            }
            ("Issue", "update") => {
                let issue_id = data.get("id")?.as_str()?.to_string();
                let updated_from = payload.get("updatedFrom");
                let changes = IssueChanges {
                    title: data.get("title").and_then(|v| v.as_str()).map(String::from),
                    description: data.get("description").and_then(|v| v.as_str()).map(String::from),
                    previous_title: updated_from
                        .and_then(|u| u.get("title"))
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    previous_description: updated_from
                        .and_then(|u| u.get("description"))
                        .and_then(|v| v.as_str())
                        .map(String::from),
                };
                Some(WebhookEvent::IssueUpdated { issue_id, changes })
            }
            _ => None,
        }
    }
}
```

**Step 4: Run tests to verify they pass**

Run: `cargo test -p cc4linear-engine types::tests`
Expected: 6 tests PASS

**Step 5: Wire parsing into webhook handler**

Update `handle_webhook` in `webhook.rs` to call `WebhookEvent::parse(&payload)` and log the result.

**Step 6: Commit**

```bash
git add crates/engine/src/types.rs
git commit -m "feat: webhook event parsing for all Linear event types"
```

---

### Task 8: Linear GraphQL Client

**Files:**
- Create: `crates/engine/src/linear.rs`

**Step 1: Write the failing test for query building**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_issue_query_structure() {
        let query = issue_query("issue-123");
        assert!(query.contains("issue(id:"));
        assert!(query.contains("issue-123"));
        assert!(query.contains("identifier"));
        assert!(query.contains("title"));
        assert!(query.contains("description"));
        assert!(query.contains("comments"));
        assert!(query.contains("labels"));
        assert!(query.contains("state"));
    }

    #[test]
    fn test_create_activity_mutation_structure() {
        let mutation = create_activity_mutation("sess-1", "Hello from agent", "continue");
        assert!(mutation.contains("agentActivityCreate"));
        assert!(mutation.contains("sess-1"));
        assert!(mutation.contains("Hello from agent"));
        assert!(mutation.contains("continue"));
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine linear::tests`

**Step 3: Write LinearClient implementation**

```rust
use reqwest::Client;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{debug, info, warn};

use crate::EngineError;

const LINEAR_API_URL: &str = "https://api.linear.app/graphql";
const LINEAR_OAUTH_URL: &str = "https://api.linear.app/oauth/token";

#[derive(Debug, Clone)]
pub(crate) struct OAuthToken {
    pub access_token: String,
    pub refresh_token: Option<String>,
}

pub(crate) struct LinearClient {
    client: Client,
    token: Arc<RwLock<OAuthToken>>,
    client_id: String,
    client_secret: String,
}

impl LinearClient {
    pub fn new(token: OAuthToken) -> Self {
        let client_id = std::env::var("LINEAR_CLIENT_ID").unwrap_or_default();
        let client_secret = std::env::var("LINEAR_CLIENT_SECRET").unwrap_or_default();
        Self {
            client: Client::new(),
            token: Arc::new(RwLock::new(token)),
            client_id,
            client_secret,
        }
    }

    async fn graphql(&self, query: &str) -> Result<Value, EngineError> {
        let token = self.token.read().await;
        let resp = self.client
            .post(LINEAR_API_URL)
            .bearer_auth(&token.access_token)
            .json(&json!({"query": query}))
            .send()
            .await?;

        if resp.status() == 401 {
            drop(token);
            self.refresh_token().await?;
            // Retry with new token
            let token = self.token.read().await;
            let resp = self.client
                .post(LINEAR_API_URL)
                .bearer_auth(&token.access_token)
                .json(&json!({"query": query}))
                .send()
                .await?;
            let body: Value = resp.json().await?;
            return Ok(body);
        }

        let body: Value = resp.json().await?;
        if let Some(errors) = body.get("errors") {
            return Err(EngineError::Linear(format!("GraphQL errors: {errors}")));
        }
        Ok(body)
    }

    async fn refresh_token(&self) -> Result<(), EngineError> {
        let mut token = self.token.write().await;
        let refresh = token.refresh_token.as_ref()
            .ok_or_else(|| EngineError::Linear("no refresh token".into()))?;

        info!("refreshing OAuth token");
        let resp = self.client
            .post(LINEAR_OAUTH_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("client_id", &self.client_id),
                ("client_secret", &self.client_secret),
                ("refresh_token", refresh),
            ])
            .send()
            .await?;

        let body: Value = resp.json().await?;
        token.access_token = body.get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| EngineError::Linear("no access_token in refresh response".into()))?
            .to_string();
        if let Some(new_refresh) = body.get("refresh_token").and_then(|v| v.as_str()) {
            token.refresh_token = Some(new_refresh.to_string());
        }
        info!("OAuth token refreshed");
        Ok(())
    }

    pub async fn get_issue(&self, id: &str) -> Result<Value, EngineError> {
        let query = issue_query(id);
        let resp = self.graphql(&query).await?;
        resp.get("data").and_then(|d| d.get("issue")).cloned()
            .ok_or_else(|| EngineError::Linear(format!("issue {id} not found")))
    }

    pub async fn post_activity(
        &self,
        session_id: &str,
        body: &str,
        signal: &str,
    ) -> Result<(), EngineError> {
        let mutation = create_activity_mutation(session_id, body, signal);
        self.graphql(&mutation).await?;
        Ok(())
    }

    pub async fn update_issue_state(
        &self,
        issue_id: &str,
        state_id: &str,
    ) -> Result<(), EngineError> {
        let mutation = format!(
            r#"mutation {{ issueUpdate(id: "{issue_id}", input: {{ stateId: "{state_id}" }}) {{ success }} }}"#
        );
        self.graphql(&mutation).await?;
        Ok(())
    }
}

fn issue_query(id: &str) -> String {
    format!(r#"query {{
  issue(id: "{id}") {{
    id
    identifier
    title
    description
    url
    branchName
    project {{ key name }}
    team {{ key name }}
    state {{ id name type }}
    labels {{ nodes {{ name }} }}
    comments(first: 50) {{
      nodes {{
        id
        body
        createdAt
        user {{ id name }}
      }}
    }}
  }}
}}"#)
}

fn create_activity_mutation(session_id: &str, body: &str, signal: &str) -> String {
    // Escape body for GraphQL string
    let escaped = body.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    format!(r#"mutation {{
  agentActivityCreate(input: {{
    agentSessionId: "{session_id}"
    content: {{ type: "comment", body: "{escaped}" }}
    signal: "{signal}"
  }}) {{
    success
  }}
}}"#)
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine linear::tests`
Expected: PASS

**Step 5: Commit**

```bash
git add crates/engine/src/linear.rs
git commit -m "feat: Linear GraphQL client with OAuth token refresh"
```

---

## Phase 3: Core Flow

### Task 9: Workdir Module (Project + Workspace modes)

**Files:**
- Create: `crates/engine/src/workdir.rs`

**Step 1: Write the failing test**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use crate::config::RepoMode;

    #[test]
    fn test_workspace_mode_returns_repo_path() {
        let repo = test_repo(RepoMode::Workspace, "/tmp/workspace-test");
        let ctx = Workdir::prepare(&repo, "PROJ-1").unwrap();
        assert_eq!(ctx.path, PathBuf::from("/tmp/workspace-test"));
        assert!(ctx.branch.is_none());
    }

    #[test]
    fn test_project_mode_computes_worktree_path() {
        let mut repo = test_repo(RepoMode::Project, "/tmp/project-test");
        repo.workspace_base_dir = Some(PathBuf::from("/tmp/worktrees"));
        let ctx = Workdir::prepare(&repo, "PROJ-42").unwrap();
        assert!(ctx.path.starts_with("/tmp/worktrees"));
        assert!(ctx.path.to_str().unwrap().contains("PROJ-42"));
        assert!(ctx.branch.is_some());
    }

    fn test_repo(mode: RepoMode, path: &str) -> crate::config::RepoConfig {
        crate::config::RepoConfig {
            id: "test".into(),
            name: "test".into(),
            repository_path: PathBuf::from(path),
            mode,
            base_branch: "main".into(),
            linear_workspace_id: "ws".into(),
            linear_workspace_name: "ws".into(),
            linear_token: "tok".into(),
            linear_refresh_token: None,
            workspace_base_dir: None,
            project_keys: None,
            is_active: true,
        }
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine workdir::tests`

**Step 3: Write implementation**

```rust
use std::path::PathBuf;
use tracing::info;

use crate::config::{RepoConfig, RepoMode};
use crate::EngineError;

#[derive(Debug, Clone)]
pub(crate) struct WorkContext {
    pub path: PathBuf,
    pub branch: Option<String>,
}

pub(crate) struct Workdir;

impl Workdir {
    pub fn prepare(repo: &RepoConfig, issue_id: &str) -> Result<WorkContext, EngineError> {
        match repo.mode {
            RepoMode::Workspace => {
                info!(path = %repo.repository_path.display(), "workspace mode: using repo directly");
                Ok(WorkContext {
                    path: repo.repository_path.clone(),
                    branch: None,
                })
            }
            RepoMode::Project => {
                let base = repo.workspace_base_dir.as_ref()
                    .ok_or_else(|| EngineError::Workdir(
                        "project mode requires workspaceBaseDir".into()
                    ))?;
                let branch = format!("feat/{}", issue_id.to_lowercase());
                let worktree_path = base.join(&branch);

                info!(
                    repo = %repo.name,
                    worktree = %worktree_path.display(),
                    branch = %branch,
                    "project mode: creating worktree"
                );

                // git worktree add (will be called at runtime)
                Ok(WorkContext {
                    path: worktree_path,
                    branch: Some(branch),
                })
            }
        }
    }

    pub fn create_worktree(repo_path: &std::path::Path, ctx: &WorkContext) -> Result<(), EngineError> {
        if let Some(branch) = &ctx.branch {
            let output = std::process::Command::new("git")
                .args(["worktree", "add", "-B", branch, ctx.path.to_str().unwrap(), "HEAD"])
                .current_dir(repo_path)
                .output()
                .map_err(|e| EngineError::Workdir(format!("git worktree add failed: {e}")))?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                // If worktree already exists, that's fine
                if !stderr.contains("already exists") {
                    return Err(EngineError::Workdir(format!("git worktree add: {stderr}")));
                }
            }
        }
        Ok(())
    }

    pub fn cleanup(ctx: &WorkContext) -> Result<(), EngineError> {
        if ctx.branch.is_some() {
            // Remove worktree
            let _ = std::process::Command::new("git")
                .args(["worktree", "remove", "--force", ctx.path.to_str().unwrap()])
                .output();
            info!(path = %ctx.path.display(), "worktree removed");
        }
        Ok(())
    }
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine workdir::tests`
Expected: PASS

**Step 5: Commit**

```bash
git add crates/engine/src/workdir.rs
git commit -m "feat: workdir module with Project/Workspace modes"
```

---

### Task 10: Prompt Assembly

**Files:**
- Create: `crates/engine/src/prompt.rs`

**Step 1: Write the failing test**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_assemble_full_prompt() {
        let issue = PromptIssue {
            identifier: "PROJ-42".into(),
            title: "Fix authentication bug".into(),
            description: Some("Users can't login after password reset".into()),
            url: "https://linear.app/team/issue/PROJ-42".into(),
            branch_name: Some("feat/proj-42-fix-auth".into()),
            labels: vec!["Bug".into(), "Auth".into()],
        };

        let result = assemble(
            &issue,
            Some("Please fix this ASAP"),
            &["Use TDD".into()],
        );

        // Assert the ENTIRE prompt structure
        let expected = "\
<issue>
<identifier>PROJ-42</identifier>
<title>Fix authentication bug</title>
<description>Users can't login after password reset</description>
<url>https://linear.app/team/issue/PROJ-42</url>
<branch>feat/proj-42-fix-auth</branch>
<labels>Bug, Auth</labels>
</issue>

<guidance>
- Use TDD
</guidance>

<task>Please fix this ASAP</task>";

        assert_eq!(result, expected);
    }

    #[test]
    fn test_assemble_minimal_prompt() {
        let issue = PromptIssue {
            identifier: "PROJ-1".into(),
            title: "Simple task".into(),
            description: None,
            url: "https://linear.app/x".into(),
            branch_name: None,
            labels: vec![],
        };

        let result = assemble(&issue, None, &[]);

        let expected = "\
<issue>
<identifier>PROJ-1</identifier>
<title>Simple task</title>
<url>https://linear.app/x</url>
</issue>";

        assert_eq!(result, expected);
    }

    #[test]
    fn test_xml_escaping() {
        let issue = PromptIssue {
            identifier: "T-1".into(),
            title: "Fix <script> & \"quotes\"".into(),
            description: None,
            url: "https://example.com".into(),
            branch_name: None,
            labels: vec![],
        };

        let result = assemble(&issue, None, &[]);
        assert!(result.contains("Fix &lt;script&gt; &amp; &quot;quotes&quot;"));
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine prompt::tests`

**Step 3: Write implementation**

```rust
#[derive(Debug)]
pub(crate) struct PromptIssue {
    pub identifier: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    pub branch_name: Option<String>,
    pub labels: Vec<String>,
}

pub(crate) fn assemble(
    issue: &PromptIssue,
    comment: Option<&str>,
    guidance: &[String],
) -> String {
    let mut parts = Vec::new();

    // Issue context
    let mut issue_xml = String::from("<issue>\n");
    issue_xml.push_str(&format!("<identifier>{}</identifier>\n", xml_escape(&issue.identifier)));
    issue_xml.push_str(&format!("<title>{}</title>\n", xml_escape(&issue.title)));
    if let Some(desc) = &issue.description {
        issue_xml.push_str(&format!("<description>{}</description>\n", xml_escape(desc)));
    }
    issue_xml.push_str(&format!("<url>{}</url>\n", xml_escape(&issue.url)));
    if let Some(branch) = &issue.branch_name {
        issue_xml.push_str(&format!("<branch>{}</branch>\n", xml_escape(branch)));
    }
    if !issue.labels.is_empty() {
        issue_xml.push_str(&format!("<labels>{}</labels>\n", issue.labels.join(", ")));
    }
    issue_xml.push_str("</issue>");
    parts.push(issue_xml);

    // Guidance
    if !guidance.is_empty() {
        let items: String = guidance.iter()
            .map(|g| format!("- {g}"))
            .collect::<Vec<_>>()
            .join("\n");
        parts.push(format!("<guidance>\n{items}\n</guidance>"));
    }

    // Task (from comment)
    if let Some(comment) = comment {
        parts.push(format!("<task>{}</task>", xml_escape(comment)));
    }

    parts.join("\n\n")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine prompt::tests`
Expected: 3 tests PASS

**Step 5: Commit**

```bash
git add crates/engine/src/prompt.rs
git commit -m "feat: prompt assembly with XML structure and escaping"
```

---

### Task 11: Session Manager + Repo Routing

**Files:**
- Create: `crates/engine/src/session.rs`

**Step 1: Write failing test for repo routing**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, RepoConfig, RepoMode};
    use std::path::PathBuf;

    fn make_config() -> Config {
        Config {
            repositories: vec![
                RepoConfig {
                    id: "keyed".into(),
                    name: "Keyed Repo".into(),
                    repository_path: PathBuf::from("/tmp/keyed"),
                    mode: RepoMode::Project,
                    base_branch: "main".into(),
                    linear_workspace_id: "ws".into(),
                    linear_workspace_name: "ws".into(),
                    linear_token: "tok".into(),
                    linear_refresh_token: None,
                    workspace_base_dir: Some(PathBuf::from("/tmp/wt")),
                    project_keys: Some(vec!["my-project".into()]),
                    is_active: true,
                },
                RepoConfig {
                    id: "fallback".into(),
                    name: "Fallback".into(),
                    repository_path: PathBuf::from("/tmp/fallback"),
                    mode: RepoMode::Workspace,
                    base_branch: "main".into(),
                    linear_workspace_id: "ws".into(),
                    linear_workspace_name: "ws".into(),
                    linear_token: "tok".into(),
                    linear_refresh_token: None,
                    workspace_base_dir: None,
                    project_keys: None,
                    is_active: true,
                },
            ],
        }
    }

    #[test]
    fn test_match_repo_by_project_key() {
        let config = make_config();
        let issue = crate::types::IssueMinimal {
            id: "i1".into(),
            identifier: "PROJ-1".into(),
            title: "test".into(),
            description: None,
            url: "".into(),
            branch_name: None,
            project_key: Some("my-project".into()),
            team_key: "PROJ".into(),
            state_name: "".into(),
            state_type: "".into(),
            labels: vec![],
        };
        let repo = match_repo(&config, &issue);
        assert_eq!(repo.id, "keyed");
    }

    #[test]
    fn test_match_repo_fallback_to_workspace() {
        let config = make_config();
        let issue = crate::types::IssueMinimal {
            id: "i2".into(),
            identifier: "OTHER-1".into(),
            title: "test".into(),
            description: None,
            url: "".into(),
            branch_name: None,
            project_key: Some("unknown-project".into()),
            team_key: "OTHER".into(),
            state_name: "".into(),
            state_type: "".into(),
            labels: vec![],
        };
        let repo = match_repo(&config, &issue);
        assert_eq!(repo.id, "fallback");
    }

    #[test]
    fn test_match_repo_inactive_skipped() {
        let mut config = make_config();
        config.repositories[0].is_active = false;
        let issue = crate::types::IssueMinimal {
            id: "i3".into(),
            identifier: "PROJ-1".into(),
            title: "test".into(),
            description: None,
            url: "".into(),
            branch_name: None,
            project_key: Some("my-project".into()),
            team_key: "PROJ".into(),
            state_name: "".into(),
            state_type: "".into(),
            labels: vec![],
        };
        let repo = match_repo(&config, &issue);
        assert_eq!(repo.id, "fallback");
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine session::tests`

**Step 3: Write session module**

```rust
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::RwLock;
use tracing::{info, warn};

use crate::config::{Config, RepoConfig, RepoMode};
use crate::types::{IssueMinimal, WebhookEvent};
use crate::EngineError;

#[derive(Debug, Clone)]
pub(crate) enum SessionState {
    Pending,
    Running { pane_id: String },
    Completed { summary: String },
}

#[derive(Debug)]
struct Session {
    id: String,
    issue_id: String,
    repo_id: String,
    state: SessionState,
}

pub(crate) struct SessionManager {
    sessions: Arc<RwLock<HashMap<String, Session>>>,
    issue_repo_map: Arc<RwLock<HashMap<String, String>>>,
}

impl SessionManager {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            issue_repo_map: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn handle_event(&self, event: WebhookEvent, config: &Config) {
        match event {
            WebhookEvent::SessionCreated { issue, session_id, comment, guidance } => {
                let repo = match_repo(config, &issue);
                info!(
                    session = %session_id,
                    issue = %issue.identifier,
                    repo = %repo.name,
                    "new session → repo matched"
                );

                self.issue_repo_map.write().await
                    .insert(issue.id.clone(), repo.id.clone());

                let session = Session {
                    id: session_id.clone(),
                    issue_id: issue.id.clone(),
                    repo_id: repo.id.clone(),
                    state: SessionState::Pending,
                };
                self.sessions.write().await.insert(session_id, session);

                // TODO: prepare workdir, assemble prompt, start runner
            }
            WebhookEvent::SessionPrompted { session_id, body, signal } => {
                info!(session = %session_id, "session prompted");
                // TODO: send prompt to runner
            }
            WebhookEvent::Unassigned { issue_id } => {
                info!(issue = %issue_id, "issue unassigned");
                // TODO: stop runner if active
            }
            WebhookEvent::IssueUpdated { issue_id, changes } => {
                info!(issue = %issue_id, "issue updated");
                // TODO: notify runner of changes
            }
        }
    }
}

pub(crate) fn match_repo<'a>(config: &'a Config, issue: &IssueMinimal) -> &'a RepoConfig {
    // 1. Exact match: project_keys
    if let Some(repo) = config.repos().iter().find(|r| {
        r.is_active && r.project_keys.as_ref()
            .map_or(false, |keys| {
                keys.iter().any(|k| {
                    issue.project_key.as_deref() == Some(k.as_str())
                })
            })
    }) {
        return repo;
    }

    // 2. Fallback: first active Workspace-type repo
    config.repos().iter()
        .find(|r| r.is_active && matches!(r.mode, RepoMode::Workspace))
        .expect("at least one active Workspace repo required as fallback")
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine session::tests`
Expected: 3 tests PASS

**Step 5: Commit**

```bash
git add crates/engine/src/session.rs
git commit -m "feat: session manager with repo routing by project_keys"
```

---

### Task 12: Persisted State

**Files:**
- Create: `crates/engine/src/state.rs`

**Step 1: Write failing test**

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn test_round_trip() {
        let mut state = PersistedState::default();
        state.issue_repo_map.insert("issue-1".into(), "repo-a".into());
        state.active_sessions.push(PersistedSession {
            session_id: "s1".into(),
            issue_id: "issue-1".into(),
            repo_id: "repo-a".into(),
            pane_id: Some("%42".into()),
        });

        let mut file = NamedTempFile::new().unwrap();
        state.save(file.path()).unwrap();

        let loaded = PersistedState::load(file.path()).unwrap();
        assert_eq!(loaded.issue_repo_map.get("issue-1").unwrap(), "repo-a");
        assert_eq!(loaded.active_sessions.len(), 1);
        assert_eq!(loaded.active_sessions[0].session_id, "s1");
    }

    #[test]
    fn test_load_missing_file_returns_default() {
        let state = PersistedState::load(std::path::Path::new("/tmp/nonexistent-cc4linear-test.json")).unwrap();
        assert!(state.issue_repo_map.is_empty());
        assert!(state.active_sessions.is_empty());
    }
}
```

Add `tempfile = "3"` to engine's `[dev-dependencies]`.

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine state::tests`

**Step 3: Write implementation**

```rust
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use crate::EngineError;

#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct PersistedState {
    pub issue_repo_map: HashMap<String, String>,
    pub active_sessions: Vec<PersistedSession>,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct PersistedSession {
    pub session_id: String,
    pub issue_id: String,
    pub repo_id: String,
    pub pane_id: Option<String>,
}

impl PersistedState {
    pub fn load(path: &Path) -> Result<Self, EngineError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        serde_json::from_str(&content)
            .map_err(|e| EngineError::Config(format!("failed to parse state: {e}")))
    }

    pub fn save(&self, path: &Path) -> Result<(), EngineError> {
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        Ok(())
    }
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine state::tests`
Expected: 2 tests PASS

**Step 5: Commit**

```bash
git add crates/engine/src/state.rs
git commit -m "feat: persisted state with JSON serialization"
```

---

## Phase 4: Runner

### Task 13: Tmux Helper Functions

**Files:**
- Create: `crates/engine/src/runner.rs`

**Step 1: Write tmux command helper (unit-testable parts)**

```rust
use std::process::Command;
use tracing::{debug, info, warn};

use crate::EngineError;

const TMUX_SESSION: &str = "cc4linear";

pub(crate) struct Runner {
    pane_id: String,
    session_id: String,
    window_name: String,
}

fn tmux(args: &[&str]) -> Result<String, EngineError> {
    let output = Command::new("tmux")
        .args(args)
        .output()
        .map_err(|e| EngineError::Runner(format!("tmux command failed: {e}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(EngineError::Runner(format!("tmux error: {stderr}")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn ensure_session() -> Result<(), EngineError> {
    if tmux(&["has-session", "-t", TMUX_SESSION]).is_err() {
        tmux(&["new-session", "-d", "-s", TMUX_SESSION, "-x", "200", "-y", "50"])?;
        info!("created tmux session '{TMUX_SESSION}'");
    }
    Ok(())
}

fn window_name(repo_name: &str, issue_id: &str) -> String {
    let date = chrono::Local::now().format("%m%d");
    format!("{date}-{repo_name}-{issue_id}")
}

impl Runner {
    pub fn start(
        work_dir: &std::path::Path,
        repo_name: &str,
        issue_id: &str,
        session_id: &str,
        mcp_config: Option<&serde_json::Value>,
    ) -> Result<Self, EngineError> {
        ensure_session()?;

        let win_name = window_name(repo_name, issue_id);

        // Create window and get pane ID
        let pane_id = tmux(&[
            "new-window", "-P", "-F", "#{pane_id}",
            "-t", TMUX_SESSION, "-n", &win_name,
            "-c", work_dir.to_str().unwrap_or("."),
        ])?;

        info!(pane = %pane_id, window = %win_name, "tmux window created");

        // Suppress update prompts
        let _ = tmux(&["set-environment", "-t", TMUX_SESSION, "DISABLE_AUTO_UPDATE", "true"]);
        let _ = tmux(&["set-environment", "-t", TMUX_SESSION, "DISABLE_UPDATE_PROMPT", "true"]);

        // Write MCP config to temp file
        let mcp_path = format!("/tmp/cc4linear-mcp-{session_id}.json");
        if let Some(mcp) = mcp_config {
            std::fs::write(&mcp_path, serde_json::to_string_pretty(mcp).unwrap())?;
        }

        // Build CC launch command
        let mut cc_cmd = format!(
            "env -u CLAUDECODE claude --dangerously-skip-permissions"
        );
        if mcp_config.is_some() {
            cc_cmd.push_str(&format!(" --mcp-config {mcp_path}"));
        }

        // Send command via set-buffer + paste-buffer (safe escaping)
        tmux(&["set-buffer", &cc_cmd])?;
        tmux(&["paste-buffer", "-t", &pane_id, "-d"])?;
        tmux(&["send-keys", "-t", &pane_id, "Enter"])?;

        info!(cmd = %cc_cmd, "CC launch command sent");

        Ok(Runner {
            pane_id,
            session_id: session_id.to_string(),
            window_name: win_name,
        })
    }

    pub fn send_prompt(&self, text: &str) -> Result<(), EngineError> {
        // Use set-buffer + paste-buffer for safe text injection
        tmux(&["set-buffer", text])?;
        tmux(&["paste-buffer", "-t", &self.pane_id, "-d"])?;
        tmux(&["send-keys", "-t", &self.pane_id, "Enter"])?;
        debug!(pane = %self.pane_id, "prompt sent");
        Ok(())
    }

    pub fn is_alive(&self) -> Result<bool, EngineError> {
        // Layer 1: check pane_current_command
        let cmd = tmux(&[
            "display-message", "-t", &self.pane_id,
            "-p", "#{pane_current_command}",
        ])?;
        let is_shell = matches!(cmd.trim(), "zsh" | "bash" | "sh" | "fish" | "dash");
        if is_shell {
            return Ok(false);
        }

        // Layer 2: capture pane content
        let content = tmux(&[
            "capture-pane", "-t", &self.pane_id, "-p", "-S", "-50",
        ])?;
        if content.contains("Resume this session with:") {
            return Ok(false);
        }

        Ok(true)
    }

    pub fn stop(&self) -> Result<(), EngineError> {
        let _ = tmux(&["kill-window", "-t", &format!("{TMUX_SESSION}:{}", self.window_name)]);
        info!(window = %self.window_name, "tmux window killed");
        // Clean up MCP temp file
        let mcp_path = format!("/tmp/cc4linear-mcp-{}.json", self.session_id);
        let _ = std::fs::remove_file(&mcp_path);
        Ok(())
    }
}
```

Add `chrono = "0.4"` to engine dependencies.

**Step 2: Verify it compiles**

Run: `cargo build`

**Step 3: Commit**

```bash
git add crates/engine/src/runner.rs
git commit -m "feat: runner module with tmux window management and CC launch"
```

---

### Task 14: JSONL Polling

**Files:**
- Modify: `crates/engine/src/runner.rs`

**Step 1: Write failing test for JSONL line parsing**

Add to `runner.rs`:
```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_jsonl_text_message() {
        let line = r#"{"type":"text","text":"hello","role":"assistant","timestamp":"2025-03-18T10:30:45Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::Text { text, role } => {
                assert_eq!(text, "hello");
                assert_eq!(role, "assistant");
            }
            _ => panic!("expected Text"),
        }
    }

    #[test]
    fn test_parse_jsonl_tool_use() {
        let line = r#"{"type":"tool_use","name":"Read","input":{"file_path":"/tmp/x"}}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::ToolUse { name, .. } => assert_eq!(name, "Read"),
            _ => panic!("expected ToolUse"),
        }
    }

    #[test]
    fn test_parse_jsonl_turn_complete() {
        let line = r#"{"type":"system","subtype":"stop_hook_summary","timestamp":"2025-03-18T10:31:00Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        assert!(matches!(msg, CcMessage::TurnComplete));
    }

    #[test]
    fn test_parse_jsonl_unknown_skipped() {
        let line = r#"{"type":"unknown_type","data":"stuff"}"#;
        let msg = parse_jsonl_line(line);
        assert!(msg.is_none());
    }

    #[test]
    fn test_parse_jsonl_invalid_json() {
        let msg = parse_jsonl_line("not json at all");
        assert!(msg.is_none());
    }
}
```

**Step 2: Run test to verify it fails**

Run: `cargo test -p cc4linear-engine runner::tests`

**Step 3: Write JSONL parsing + polling**

```rust
use serde_json::Value;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub(crate) enum CcMessage {
    Text { text: String, role: String },
    ToolUse { name: String, input: Value },
    ToolResult { tool_use_id: String, content: String },
    TurnComplete,
    SessionId(String),
}

fn parse_jsonl_line(line: &str) -> Option<CcMessage> {
    let v: Value = serde_json::from_str(line).ok()?;

    // Check for sessionId field (session discovery)
    if let Some(sid) = v.get("sessionId").and_then(|s| s.as_str()) {
        return Some(CcMessage::SessionId(sid.to_string()));
    }

    let msg_type = v.get("type")?.as_str()?;
    match msg_type {
        "text" => {
            let text = v.get("text")?.as_str()?.to_string();
            let role = v.get("role").and_then(|r| r.as_str()).unwrap_or("unknown").to_string();
            Some(CcMessage::Text { text, role })
        }
        "tool_use" => {
            let name = v.get("name")?.as_str()?.to_string();
            let input = v.get("input").cloned().unwrap_or(Value::Null);
            Some(CcMessage::ToolUse { name, input })
        }
        "tool_result" => {
            let id = v.get("tool_use_id")?.as_str()?.to_string();
            let content = v.get("content").and_then(|c| c.as_str()).unwrap_or("").to_string();
            Some(CcMessage::ToolResult { tool_use_id: id, content })
        }
        "system" => {
            let subtype = v.get("subtype").and_then(|s| s.as_str())?;
            match subtype {
                "turn_duration" | "stop_hook_summary" => Some(CcMessage::TurnComplete),
                _ => None,
            }
        }
        _ => None,
    }
}

pub(crate) async fn poll_jsonl(
    project_dir: std::path::PathBuf,
    tx: mpsc::Sender<CcMessage>,
) {
    use tokio::time::{sleep, Duration};

    // Wait for JSONL file to appear (up to 90 seconds)
    let jsonl_path = loop {
        if let Some(path) = find_latest_jsonl(&project_dir) {
            break path;
        }
        sleep(Duration::from_secs(2)).await;
    };

    info!(path = %jsonl_path.display(), "found JSONL file");

    let mut bytes_read: u64 = 0;

    loop {
        let file = match std::fs::File::open(&jsonl_path) {
            Ok(f) => f,
            Err(_) => {
                sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        let metadata = file.metadata().unwrap();
        if metadata.len() <= bytes_read {
            sleep(Duration::from_secs(2)).await;
            continue;
        }

        let mut reader = BufReader::new(file);
        reader.seek(SeekFrom::Start(bytes_read)).ok();

        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if let Some(msg) = parse_jsonl_line(trimmed) {
                    if tx.send(msg).await.is_err() {
                        return; // receiver dropped
                    }
                }
            }
            line.clear();
        }

        bytes_read = reader.stream_position().unwrap_or(bytes_read);
        sleep(Duration::from_secs(2)).await;
    }
}

fn find_latest_jsonl(dir: &std::path::Path) -> Option<std::path::PathBuf> {
    std::fs::read_dir(dir).ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().map_or(false, |ext| ext == "jsonl"))
        .max_by_key(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
        .map(|e| e.path())
}
```

**Step 4: Run tests**

Run: `cargo test -p cc4linear-engine runner::tests`
Expected: 5 tests PASS

**Step 5: Commit**

```bash
git add crates/engine/src/runner.rs
git commit -m "feat: JSONL polling with line-by-line parsing"
```

---

## Phase 5: Close the Loop

### Task 15: Wire Everything Together in Engine::start

**Files:**
- Modify: `crates/engine/src/lib.rs`
- Modify: `crates/engine/src/webhook.rs`

**Step 1: Connect webhook events to session manager**

Update `Engine` to hold session manager and connect webhook handler → session manager via `tokio::sync::mpsc` channel:

```rust
pub struct Engine {
    config: config::Config,
    session_manager: Arc<session::SessionManager>,
    server_handle: JoinHandle<()>,
    tunnel_handle: Option<tokio::process::Child>,
    event_loop_handle: JoinHandle<()>,
}
```

Webhook handler sends parsed `WebhookEvent` through channel. Engine spawns event loop task that receives events and calls `session_manager.handle_event()`.

**Step 2: SessionManager.handle_event triggers workdir → prompt → runner**

Fill in the `SessionCreated` arm:
1. Call `Workdir::prepare(repo, issue_id)` → `WorkContext`
2. Call `Workdir::create_worktree(repo_path, ctx)` (for Project mode)
3. Call `prompt::assemble(issue, comment, guidance)` → prompt string
4. Call `Runner::start(work_ctx, repo_name, issue_id, session_id, mcp_config)` → Runner
5. Spawn `poll_jsonl` task
6. Collect messages → call `linear.post_activity()` on `TurnComplete`

**Step 3: Fill in SessionPrompted arm**

Call `runner.send_prompt(body)` for the matching session.

**Step 4: Fill in Unassigned arm**

Call `runner.stop()` for any session linked to that issue.

**Step 5: Verify end-to-end**

Run: `cargo run -- --config ~/.cc4linear/config.json`
Then send a test webhook via curl (with valid HMAC signature).

**Step 6: Commit**

```bash
git add crates/
git commit -m "feat: wire webhook → session → workdir → prompt → runner pipeline"
```

---

### Task 16: Activity Posting (Output → Linear)

**Files:**
- Modify: `crates/engine/src/session.rs`

**Step 1: Add output consumer logic**

In the JSONL poll loop, collect `CcMessage::Text` messages with `role == "assistant"`. On `TurnComplete`:
1. Join collected text messages
2. Truncate to 10,000 chars (70% head + 30% tail)
3. Call `linear.post_activity(session_id, body, "continue")`
4. Clear buffer for next turn

On session completion (CC exits / is_alive returns false):
1. Post final activity with signal `"stop"`
2. Update session state to `Completed`

**Step 2: Verify with live Linear**

Manually trigger a webhook, observe activity posted to Linear issue.

**Step 3: Commit**

```bash
git add crates/engine/src/session.rs
git commit -m "feat: post CC output as Linear agent activities"
```

---

### Task 17: MCP Endpoint (cc4linear-tools)

**Files:**
- Create: `crates/engine/src/mcp.rs`

**Step 1: Write failing test for JSON-RPC handler**

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_jsonrpc_request() {
        let req = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}"#;
        let parsed: JsonRpcRequest = serde_json::from_str(req).unwrap();
        assert_eq!(parsed.method, "tools/list");
        assert_eq!(parsed.id, 1);
    }
}
```

**Step 2: Write MCP axum route handler**

Implement a minimal JSON-RPC router that handles:
- `tools/list` → returns available tools
- `tools/call` → dispatches to tool handlers

For MVP, expose one tool: `linear_query` — forwards a GraphQL query to Linear API and returns the result. This replaces the `linear-graphql-cli` subprocess used in the original project.

**Step 3: Wire into webhook_router**

Add `/mcp` route to the axum router.

**Step 4: Test with CC**

Start engine with MCP config pointing to `http://localhost:3456/mcp`. Verify CC can list and call tools.

**Step 5: Commit**

```bash
git add crates/engine/src/mcp.rs
git commit -m "feat: MCP JSON-RPC endpoint for cc4linear-tools"
```

---

### Task 18: End-to-End Verification

**Step 1: Start engine**

```bash
CC4LINEAR_LOG_LEVEL=debug cargo run -- --config ~/.cc4linear/config.json
```

**Step 2: Verify Cloudflare tunnel**

```bash
curl https://cc4linear.aimeme.me/status
```
Expected: `{"status":"ok"}`

**Step 3: Assign an issue to agent in Linear**

1. Create a test issue in Linear
2. Assign to agent
3. Observe logs showing: webhook received → repo matched → workdir prepared → CC launched
4. Observe CC output appearing in logs
5. Observe activity posted to Linear

**Step 4: Test mid-session prompting**

Add a comment to the issue mentioning the agent. Observe the prompt forwarded to CC.

**Step 5: Test unassign**

Unassign the issue. Observe CC stopped and window killed.

**Step 6: Commit any fixes**

```bash
git add -A
git commit -m "fix: end-to-end integration fixes"
```

---

### Task 19: CHANGELOG + Final Cleanup

**Files:**
- Create: `CHANGELOG.md`

**Step 1: Write CHANGELOG**

```markdown
# Changelog

## [Unreleased]

### Added
- Cargo workspace with `app` (thin shell) + `engine` (deep module) crates
- Config loading from `~/.cc4linear/config.json` with `.env` support
- Webhook endpoint with HMAC-SHA256 signature verification
- Linear GraphQL client with OAuth token auto-refresh
- Webhook event parsing: AgentSessionEvent, AppUserNotification, Issue update
- Session manager with repo routing by project_keys + Workspace fallback
- Workdir module: Project mode (git worktree) + Workspace mode (direct path)
- Prompt assembly with XML structure
- Runner: tmux window management, CC launch, JSONL polling
- Activity posting: CC output → Linear agent activities
- MCP JSON-RPC endpoint for cc4linear-tools
- Persisted state (issue-repo map, active sessions)
- Cloudflare tunnel integration
- Tracing-based logging with CC4LINEAR_LOG_LEVEL control
```

**Step 2: Run full test suite + clippy**

```bash
cargo test && cargo clippy
```

**Step 3: Commit**

```bash
git add CHANGELOG.md
git commit -m "docs: add CHANGELOG for initial implementation"
```

---

## Summary

| Phase | Tasks | What You Get |
|-------|-------|-------------|
| 1: Skeleton | Tasks 1–6 | Compiling workspace, config loading, webhook server with HMAC, cloudflared tunnel |
| 2: Linear | Tasks 7–8 | Webhook event parsing, GraphQL client with OAuth refresh |
| 3: Core Flow | Tasks 9–12 | Workdir, prompt assembly, session manager with routing, persisted state |
| 4: Runner | Tasks 13–14 | Tmux management, CC launch, JSONL polling |
| 5: Close Loop | Tasks 15–19 | Full pipeline wired, activity posting, MCP, end-to-end verified |
