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
    pub(crate) fn new() -> Self {
        Self {
            sessions: Arc::new(RwLock::new(HashMap::new())),
            issue_repo_map: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub(crate) async fn handle_event(&self, event: WebhookEvent, config: &Config) {
        match event {
            WebhookEvent::SessionCreated {
                issue,
                session_id,
                comment: _,
                guidance: _,
            } => {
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
                    "session created, matched repo"
                );

                // Track issue → repo mapping
                self.issue_repo_map
                    .write()
                    .await
                    .insert(issue.id.clone(), repo.id.clone());

                let session = Session {
                    id: session_id.clone(),
                    issue_id: issue.id.clone(),
                    repo_id: repo.id.clone(),
                    state: SessionState::Pending,
                };
                self.sessions.write().await.insert(session_id, session);

                // TODO: prepare workdir (worktree or direct path)
                // TODO: assemble prompt from issue + comment + guidance
                // TODO: launch CC runner in tmux
            }
            WebhookEvent::SessionPrompted {
                session_id,
                body: _,
                signal,
            } => {
                info!(
                    session_id = %session_id,
                    signal = ?signal,
                    "session prompted"
                );

                let sessions = self.sessions.read().await;
                if sessions.contains_key(&session_id) {
                    // TODO: forward prompt to running CC session
                    // TODO: handle signal (stop/continue/auth/select)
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

                // TODO: notify running session about issue changes
            }
            WebhookEvent::Unassigned { issue_id } => {
                info!(issue_id = %issue_id, "issue unassigned");

                // TODO: stop running session for this issue
            }
        }
    }
}

/// Match an issue to a repository by project_key, falling back to the first
/// active Workspace-mode repo.
pub(crate) fn match_repo<'a>(config: &'a Config, issue: &IssueMinimal) -> Result<&'a RepoConfig, EngineError> {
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
        .ok_or_else(|| EngineError::Config("no active Workspace-mode repo available as fallback".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_config() -> Config {
        let json = r#"{
            "repositories": [
                {
                    "id": "keyed",
                    "name": "Keyed Repo",
                    "repositoryPath": "/tmp/keyed",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws",
                    "linearWorkspaceName": "ws",
                    "linearToken": "tok",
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
                    "linearWorkspaceId": "ws",
                    "linearWorkspaceName": "ws",
                    "linearToken": "tok",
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
            "repositories": [
                {
                    "id": "inactive-keyed",
                    "name": "Inactive Keyed",
                    "repositoryPath": "/tmp/inactive",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws",
                    "linearWorkspaceName": "ws",
                    "linearToken": "tok",
                    "projectKeys": ["my-project"],
                    "isActive": false,
                    "mode": "project"
                },
                {
                    "id": "active-ws",
                    "name": "Active WS",
                    "repositoryPath": "/tmp/active",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws",
                    "linearWorkspaceName": "ws",
                    "linearToken": "tok",
                    "isActive": true,
                    "mode": "workspace"
                }
            ]
        }"#;
        let config: Config = serde_json::from_str(json).unwrap();
        let issue = make_issue(Some("my-project"));
        let repo = match_repo(&config, &issue).unwrap();
        // Inactive repo with matching key should be skipped; falls back to active workspace
        assert_eq!(repo.id, "active-ws");
    }

    #[test]
    fn test_match_repo_no_project_key_falls_back() {
        let config = make_config();
        let issue = make_issue(None);
        let repo = match_repo(&config, &issue).unwrap();
        assert_eq!(repo.id, "fallback");
    }
}
