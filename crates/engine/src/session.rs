use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::{mpsc, RwLock};
use tracing::{debug, error, info, warn};

use crate::config::{Config, RepoConfig, RepoMode};
use crate::linear::LinearClient;
use crate::prompt::{self, PromptIssue};
use crate::runner::{self, CcMessage, Runner};
use crate::store::Store;
use crate::types::{IssueMinimal, WebhookEvent};
use crate::workdir::{WorkContext, Workdir};
use crate::EngineError;

/// Maximum activity body length posted to Linear (chars).
const MAX_ACTIVITY_LEN: usize = 10_000;

#[derive(Debug)]
#[allow(dead_code)] // fields used for session tracking and future cleanup
struct ActiveSession {
    session_id: String,
    issue_id: String,
    repo_id: String,
    runner: Runner,
    work_ctx: WorkContext,
    repo_path: String,
}

pub(crate) struct SessionManager {
    sessions: RwLock<HashMap<String, ActiveSession>>,
    issue_session_map: RwLock<HashMap<String, String>>,
    linear: Arc<LinearClient>,
    store: Arc<Store>,
}

impl SessionManager {
    pub(crate) fn new(linear: Arc<LinearClient>, store: Arc<Store>) -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            issue_session_map: RwLock::new(HashMap::new()),
            linear,
            store,
        }
    }

    pub(crate) fn active_count(&self) -> usize {
        // try_read to avoid blocking the status check
        self.sessions.try_read().map_or(0, |s| s.len())
    }

    /// Check all active sessions for liveness and clean up dead ones.
    /// Called periodically by the cleanup timer.
    pub(crate) async fn cleanup_dead_sessions(&self) {
        let session_ids: Vec<String> = {
            let sessions = self.sessions.read().await;
            sessions.keys().cloned().collect()
        };

        let mut dead: Vec<(String, String)> = Vec::new(); // (session_id, issue_id)

        {
            let sessions = self.sessions.read().await;
            for sid in &session_ids {
                if let Some(session) = sessions.get(sid) {
                    match session.runner.is_alive() {
                        Ok(false) => {
                            dead.push((sid.clone(), session.issue_id.clone()));
                        }
                        Err(e) => {
                            warn!(session_id = %sid, error = %e, "liveness check failed");
                            dead.push((sid.clone(), session.issue_id.clone()));
                        }
                        Ok(true) => {}
                    }
                }
            }
        }

        if dead.is_empty() {
            debug!("cleanup: all sessions alive");
            return;
        }

        let mut sessions = self.sessions.write().await;
        let mut issue_map = self.issue_session_map.write().await;
        for (sid, issue_id) in &dead {
            sessions.remove(sid);
            issue_map.remove(issue_id);
            self.store.complete_session(sid, "completed").ok();
            info!(session_id = %sid, issue_id = %issue_id, "cleaned up dead session");
        }
    }

    pub(crate) async fn stop_all(&self) {
        let mut sessions = self.sessions.write().await;
        let count = sessions.len();
        for (sid, session) in sessions.drain() {
            if let Err(e) = session.runner.stop() {
                warn!(session_id = %sid, error = %e, "failed to stop runner during shutdown");
            }
        }
        info!(count, "stopped all sessions");
    }

    /// Restore active sessions from SQLite on restart.
    /// For each session with status='running', reconnect to the tmux pane,
    /// rebuild in-memory state, and restart JSONL polling from the saved byte offset.
    pub(crate) async fn restore_sessions(&self) {
        let active = match self.store.get_active_sessions() {
            Ok(rows) => rows,
            Err(e) => {
                warn!(error = %e, "failed to load active sessions from database");
                return;
            }
        };

        if active.is_empty() {
            debug!("no active sessions to restore");
            return;
        }

        info!(count = active.len(), "restoring sessions from database");

        for row in active {
            let pane_id = match &row.pane_id {
                Some(id) if !id.is_empty() => id.clone(),
                _ => {
                    warn!(session_id = %row.session_id, "no pane_id, marking completed");
                    self.store.complete_session(&row.session_id, "error").ok();
                    continue;
                }
            };

            // Try reconnecting to tmux pane
            let runner = match Runner::reconnect(&pane_id, &row.session_id) {
                Ok(r) => r,
                Err(e) => {
                    info!(session_id = %row.session_id, pane = %pane_id, error = %e, "pane gone, marking completed");
                    self.store.complete_session(&row.session_id, "completed").ok();
                    continue;
                }
            };

            // Check if CC is still running in the pane (not just a shell prompt)
            match runner.is_alive() {
                Ok(false) => {
                    info!(session_id = %row.session_id, pane = %pane_id, "CC exited, marking completed");
                    self.store.complete_session(&row.session_id, "completed").ok();
                    continue;
                }
                Err(e) => {
                    warn!(session_id = %row.session_id, error = %e, "liveness check failed, skipping");
                    self.store.complete_session(&row.session_id, "error").ok();
                    continue;
                }
                Ok(true) => {} // CC still running, proceed
            }

            let work_ctx = WorkContext {
                path: PathBuf::from(&row.work_dir),
                branch: row.branch.clone(),
            };

            let active_session = ActiveSession {
                session_id: row.session_id.clone(),
                issue_id: row.issue_id.clone(),
                repo_id: row.repo_id.clone(),
                runner,
                work_ctx: work_ctx.clone(),
                repo_path: row.repo_path.clone(),
            };

            self.issue_session_map
                .write()
                .await
                .insert(row.issue_id.clone(), row.session_id.clone());
            self.sessions
                .write()
                .await
                .insert(row.session_id.clone(), active_session);

            // Restart JSONL poller from saved offset
            let jsonl_path = resolve_jsonl_path(&work_ctx.path, &row.session_id);
            let (msg_tx, msg_rx) = mpsc::channel::<CcMessage>(256);
            let linear = Arc::clone(&self.linear);
            let store_poll = Arc::clone(&self.store);
            let store_consume = Arc::clone(&self.store);
            let sid = row.session_id.clone();
            let sid_poll = row.session_id.clone();
            let bytes_offset = row.bytes_read as u64;

            tokio::spawn(runner::poll_jsonl(
                jsonl_path,
                msg_tx,
                store_poll,
                sid_poll,
                bytes_offset,
            ));
            tokio::spawn(consume_output(sid, msg_rx, linear, store_consume));

            info!(
                session_id = %row.session_id,
                issue = %row.issue_identifier,
                pane = %pane_id,
                bytes_offset,
                "session restored"
            );
        }
    }

    pub(crate) async fn handle_event(&self, event: WebhookEvent, config: &Config) {
        match event {
            WebhookEvent::SessionCreated {
                issue,
                session_id,
                comment,
                guidance,
            } => {
                self.handle_session_created(config, *issue, session_id, comment, guidance)
                    .await;
            }
            WebhookEvent::SessionPrompted {
                session_id,
                body,
                signal,
            } => {
                info!(session_id = %session_id, signal = ?signal, "session prompted");

                let sessions = self.sessions.read().await;
                if let Some(session) = sessions.get(&session_id) {
                    if let Err(e) = session.runner.send_prompt(&body) {
                        error!(session_id = %session_id, error = %e, "failed to send prompt");
                    }
                } else {
                    warn!(session_id = %session_id, "prompt for unknown session");
                }
            }
            WebhookEvent::IssueUpdated { issue_id, changes } => {
                info!(
                    issue_id = %issue_id,
                    title_changed = changes.previous_title.is_some(),
                    desc_changed = changes.previous_description.is_some(),
                    "issue updated"
                );
                // Future: notify running session about issue changes
            }
            WebhookEvent::Unassigned { issue_id } => {
                info!(issue_id = %issue_id, "issue unassigned");
                self.stop_session_for_issue(&issue_id).await;
            }
        }
    }

    async fn handle_session_created(
        &self,
        config: &Config,
        issue: IssueMinimal,
        session_id: String,
        comment: Option<String>,
        guidance: Vec<String>,
    ) {
        let repo = match match_repo(config, &issue) {
            Ok(r) => r,
            Err(e) => {
                warn!(error = %e, "failed to match repo for issue");
                return;
            }
        };

        info!(
            session_id = %session_id,
            issue_id = %issue.id,
            issue_identifier = %issue.identifier,
            repo_id = %repo.id,
            repo_name = %repo.name,
            mode = ?repo.mode,
            "session created, matched repo"
        );

        // 1. Prepare workdir
        let work_ctx = match Workdir::prepare(repo, &issue.id, &config.project_dir) {
            Ok(ctx) => ctx,
            Err(e) => {
                error!(error = %e, "failed to prepare workdir");
                return;
            }
        };

        // 2. Create worktree if Project mode
        if repo.mode == RepoMode::Project {
            if let Err(e) =
                Workdir::create_worktree(std::path::Path::new(&repo.repository_path), &work_ctx)
            {
                error!(error = %e, "failed to create worktree");
                return;
            }
        }

        // 3. Assemble prompt
        let prompt_issue = PromptIssue {
            identifier: issue.identifier.clone(),
            title: issue.title.clone(),
            description: issue.description.clone(),
            url: issue.url.clone(),
            branch_name: issue.branch_name.clone(),
            labels: issue.labels.clone(),
        };
        let prompt_text = prompt::assemble(&prompt_issue, comment.as_deref(), &guidance);
        debug!(prompt_len = prompt_text.len(), "prompt assembled");

        // 4. Build MCP config (Linear query tool pointing to our server)
        let port = config.port;
        let mcp_config = serde_json::json!({
            "mcpServers": {
                "cc4linear-tools": {
                    "type": "sse",
                    "url": format!("http://127.0.0.1:{port}/mcp")
                }
            }
        });

        // 5. Launch CC runner
        let runner = match Runner::start(
            &work_ctx.path,
            &repo.name,
            &issue.id,
            &session_id,
            Some(&mcp_config),
        ) {
            Ok(r) => r,
            Err(e) => {
                error!(error = %e, "failed to start runner");
                return;
            }
        };

        // 6. Wait for CC to be ready (poll for ❯ prompt + MCP settle)
        if let Err(e) = runner.wait_for_ready().await {
            error!(error = %e, "failed waiting for CC ready");
        }

        // 7. Send prompt
        if let Err(e) = runner.send_prompt(&prompt_text) {
            error!(error = %e, "failed to send initial prompt");
        }

        // Save pane_id before runner moves into ActiveSession
        let pane_id_str = runner.pane_id().to_string();

        // Track session
        let active = ActiveSession {
            session_id: session_id.clone(),
            issue_id: issue.id.clone(),
            repo_id: repo.id.clone(),
            runner,
            work_ctx: work_ctx.clone(),
            repo_path: repo.repository_path.clone(),
        };

        self.issue_session_map
            .write()
            .await
            .insert(issue.id.clone(), session_id.clone());
        self.sessions.write().await.insert(session_id.clone(), active);

        debug!(session_id = %session_id, issue_id = %issue.id, "session tracked");

        // Persist session to store
        if let Err(e) = self.store.insert_session(
            &session_id,
            &issue.id,
            &issue.identifier,
            &repo.id,
            Some(pane_id_str.as_str()),
            &work_ctx.path.to_string_lossy(),
            work_ctx.branch.as_deref(),
            &repo.repository_path,
        ) {
            warn!(error = %e, "failed to persist session");
        }
        self.store.upsert_issue_repo(&issue.id, &repo.id).ok();

        // 7. Spawn output collection task
        let jsonl_path = resolve_jsonl_path(&work_ctx.path, &session_id);
        let (msg_tx, msg_rx) = mpsc::channel::<CcMessage>(256);
        let linear = Arc::clone(&self.linear);
        let sid = session_id.clone();
        let store_poll = Arc::clone(&self.store);
        let store_consume = Arc::clone(&self.store);
        let sid_poll = session_id.clone();

        debug!(jsonl_path = %jsonl_path.display(), "spawning JSONL poller and output consumer");
        tokio::spawn(runner::poll_jsonl(jsonl_path, msg_tx, store_poll, sid_poll, 0));
        tokio::spawn(consume_output(sid, msg_rx, linear, store_consume));
    }

    async fn stop_session_for_issue(&self, issue_id: &str) {
        let session_id = {
            let map = self.issue_session_map.read().await;
            map.get(issue_id).cloned()
        };

        let Some(sid) = session_id else {
            debug!(issue_id, "no active session for issue, nothing to stop");
            return;
        };

        let mut sessions = self.sessions.write().await;
        if let Some(session) = sessions.remove(&sid) {
            if let Err(e) = session.runner.stop() {
                warn!(session_id = %sid, error = %e, "failed to stop runner");
            }

            // Cleanup worktree if Project mode
            if session.work_ctx.branch.is_some() {
                if let Err(e) = Workdir::cleanup(
                    std::path::Path::new(&session.repo_path),
                    &session.work_ctx,
                ) {
                    warn!(session_id = %sid, error = %e, "worktree cleanup failed");
                }
            }

            self.store.complete_session(&sid, "completed").ok();
            info!(session_id = %sid, issue_id, "session stopped");
        }
        self.issue_session_map.write().await.remove(issue_id);
    }
}

/// Consume CC output messages, collect assistant text per turn, post to Linear.
async fn consume_output(
    session_id: String,
    mut rx: mpsc::Receiver<CcMessage>,
    linear: Arc<LinearClient>,
    store: Arc<Store>,
) {
    let mut text_buffer = String::new();

    while let Some(msg) = rx.recv().await {
        match msg {
            CcMessage::Entry {
                entry_type,
                message,
                ..
            } => {
                if entry_type == "assistant" {
                    // Extract text from content array
                    if let Some(content) = message.get("content").and_then(|c| c.as_array()) {
                        for item in content {
                            if item.get("type").and_then(|t| t.as_str()) == Some("text") {
                                if let Some(text) = item.get("text").and_then(|t| t.as_str()) {
                                    if !text_buffer.is_empty() {
                                        text_buffer.push('\n');
                                    }
                                    text_buffer.push_str(text);
                                }
                            }
                        }
                    } else {
                        debug!(session_id = %session_id, "assistant message has no content array");
                    }
                }
            }
            CcMessage::TurnComplete { duration_ms } => {
                if !text_buffer.is_empty() {
                    let body = truncate_activity(&text_buffer);
                    debug!(
                        session_id = %session_id,
                        body_len = body.len(),
                        duration_ms,
                        "posting turn activity"
                    );
                    match linear.post_activity(&session_id, &body, "continue").await {
                        Ok(()) => {
                            store
                                .record_activity(
                                    &session_id,
                                    body.len() as i64,
                                    "continue",
                                    "ok",
                                    None,
                                )
                                .ok();
                        }
                        Err(e) => {
                            warn!(error = %e, "failed to post activity");
                            store
                                .record_activity(
                                    &session_id,
                                    body.len() as i64,
                                    "continue",
                                    "error",
                                    Some(&e.to_string()),
                                )
                                .ok();
                        }
                    }
                    text_buffer.clear();
                }
            }
        }
    }

    // Channel closed — CC exited. Post final activity if there's remaining text.
    if !text_buffer.is_empty() {
        let body = truncate_activity(&text_buffer);
        info!(session_id = %session_id, "posting final activity");
        match linear.post_activity(&session_id, &body, "stop").await {
            Ok(()) => {
                store
                    .record_activity(&session_id, body.len() as i64, "stop", "ok", None)
                    .ok();
            }
            Err(e) => {
                warn!(error = %e, "failed to post final activity");
                store
                    .record_activity(
                        &session_id,
                        body.len() as i64,
                        "stop",
                        "error",
                        Some(&e.to_string()),
                    )
                    .ok();
            }
        }
    } else {
        info!(session_id = %session_id, "session output channel closed");
    }
}

/// Truncate to MAX_ACTIVITY_LEN: 70% head + 30% tail with separator.
fn truncate_activity(text: &str) -> String {
    if text.len() <= MAX_ACTIVITY_LEN {
        return text.to_string();
    }

    let separator = "\n\n... (truncated) ...\n\n";
    let available = MAX_ACTIVITY_LEN - separator.len();
    let head_take = available * 70 / 100;
    let tail_take = available - head_take;

    // Find safe char boundaries
    let head_end = text
        .char_indices()
        .take_while(|(i, _)| *i < head_take)
        .last()
        .map(|(i, c)| i + c.len_utf8())
        .unwrap_or(head_take.min(text.len()));

    let tail_start_target = text.len().saturating_sub(tail_take);
    let tail_start = text
        .char_indices()
        .find(|(i, _)| *i >= tail_start_target)
        .map(|(i, _)| i)
        .unwrap_or(tail_start_target);

    format!("{}{}{}", &text[..head_end], separator, &text[tail_start..])
}

/// Resolve the CC project directory for JSONL polling.
/// CC stores session logs in `~/.claude/projects/<key>/` where key is the
/// workdir path with both `/` and `_` replaced by `-`.
/// Resolve the CC project directory for JSONL polling.
/// CC replaces `/`, `_`, and `.` with `-` in the path to form the project key.
fn resolve_project_dir(work_path: &std::path::Path) -> PathBuf {
    let key = work_path
        .to_string_lossy()
        .replace('/', "-")
        .replace('_', "-")
        .replace('.', "-");
    let home = dirs::home_dir().unwrap_or_default();
    home.join(".claude/projects").join(key)
}

/// Resolve the exact JSONL file path for a CC session.
fn resolve_jsonl_path(work_path: &std::path::Path, session_id: &str) -> PathBuf {
    resolve_project_dir(work_path).join(format!("{session_id}.jsonl"))
}

/// Match an issue to a repository by project_key, falling back to the first
/// active Workspace-mode repo.
pub(crate) fn match_repo<'a>(
    config: &'a Config,
    issue: &IssueMinimal,
) -> Result<&'a RepoConfig, EngineError> {
    let repos = config.repos();

    // First: find active repo where project_keys contains issue.project_key
    if let Some(ref key) = issue.project_key {
        if let Some(repo) = repos.iter().find(|r| {
            r.is_active
                && r.project_keys
                    .as_ref()
                    .is_some_and(|keys| keys.contains(key))
        }) {
            return Ok(repo);
        }
    }

    // Fallback: first active Workspace-mode repo
    repos
        .iter()
        .find(|r| r.is_active && r.mode == RepoMode::Workspace)
        .ok_or_else(|| {
            EngineError::Config("no active Workspace-mode repo available as fallback".into())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_config() -> Config {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "repositories": [
                {
                    "id": "keyed",
                    "name": "Keyed Repo",
                    "repositoryPath": "/tmp/keyed",
                    "baseBranch": "main",
                    "workspaceBaseDir": "/tmp/wt",
                    "projectKeys": ["my-project"],
                    "isActive": true,
                    "mode": "project"
                },
                {
                    "id": "fallback",
                    "name": "Fallback",
                    "repositoryPath": "/tmp/fallback",
                    "baseBranch": "main",
                    "isActive": true,
                    "mode": "workspace"
                }
            ]
        }"#;
        serde_json::from_str(json).unwrap()
    }

    fn make_issue(project_key: Option<&str>) -> IssueMinimal {
        IssueMinimal {
            id: "issue-1".into(),
            identifier: "PROJ-1".into(),
            title: "Test issue".into(),
            description: None,
            url: "https://linear.app/test".into(),
            branch_name: None,
            project_key: project_key.map(String::from),
            team_key: "PROJ".into(),
            state_name: "In Progress".into(),
            state_type: "started".into(),
            labels: vec![],
        }
    }

    #[test]
    fn test_match_repo_by_project_key() {
        let config = make_config();
        let issue = make_issue(Some("my-project"));
        let repo = match_repo(&config, &issue).unwrap();
        assert_eq!(repo.id, "keyed");
    }

    #[test]
    fn test_match_repo_fallback_to_workspace() {
        let config = make_config();
        let issue = make_issue(Some("unknown-project"));
        let repo = match_repo(&config, &issue).unwrap();
        assert_eq!(repo.id, "fallback");
    }

    #[test]
    fn test_match_repo_inactive_skipped() {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "repositories": [
                {
                    "id": "inactive-keyed",
                    "name": "Inactive Keyed",
                    "repositoryPath": "/tmp/inactive",
                    "baseBranch": "main",
                    "projectKeys": ["my-project"],
                    "isActive": false,
                    "mode": "project"
                },
                {
                    "id": "active-ws",
                    "name": "Active WS",
                    "repositoryPath": "/tmp/active",
                    "baseBranch": "main",
                    "isActive": true,
                    "mode": "workspace"
                }
            ]
        }"#;
        let config: Config = serde_json::from_str(json).unwrap();
        let issue = make_issue(Some("my-project"));
        let repo = match_repo(&config, &issue).unwrap();
        assert_eq!(repo.id, "active-ws");
    }

    #[test]
    fn test_match_repo_no_project_key_falls_back() {
        let config = make_config();
        let issue = make_issue(None);
        let repo = match_repo(&config, &issue).unwrap();
        assert_eq!(repo.id, "fallback");
    }

    #[test]
    fn test_truncate_activity_short() {
        let text = "Hello, world!";
        assert_eq!(truncate_activity(text), text);
    }

    #[test]
    fn test_truncate_activity_long() {
        let text = "A".repeat(15_000);
        let result = truncate_activity(&text);
        assert!(result.len() <= MAX_ACTIVITY_LEN + 50); // small margin for separator
        assert!(result.contains("... (truncated) ..."));
        assert!(result.starts_with("AAA"));
        assert!(result.ends_with("AAA"));
    }

    #[test]
    fn test_truncate_activity_exact_limit() {
        let text = "B".repeat(MAX_ACTIVITY_LEN);
        assert_eq!(truncate_activity(&text), text);
    }

    #[test]
    fn test_resolve_project_dir() {
        let path = std::path::Path::new("/home/user/codes/my-project");
        let result = resolve_project_dir(path);
        let key = result.file_name().unwrap().to_string_lossy();
        assert_eq!(key, "-home-user-codes-my-project");
    }

    #[test]
    fn test_resolve_project_dir_underscores_and_dots() {
        let path = std::path::Path::new("/home/user/my_workspace/some.repo");
        let result = resolve_project_dir(path);
        let key = result.file_name().unwrap().to_string_lossy();
        assert_eq!(key, "-home-user-my-workspace-some-repo");
    }

    #[test]
    fn test_resolve_jsonl_path() {
        let path = std::path::Path::new("/home/user/codes/my-project");
        let result = resolve_jsonl_path(path, "abc-123");
        assert!(result.to_string_lossy().ends_with("-home-user-codes-my-project/abc-123.jsonl"));
    }
}
