use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

use tracing::debug;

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
            debug!(path = %path.display(), "state file not found, using defaults");
            return Ok(Self::default());
        }
        let content = std::fs::read_to_string(path)?;
        let state: Self = serde_json::from_str(&content)
            .map_err(|e| EngineError::Config(format!("failed to parse state: {e}")))?;
        debug!(
            path = %path.display(),
            issues = state.issue_repo_map.len(),
            sessions = state.active_sessions.len(),
            "state loaded"
        );
        Ok(state)
    }

    pub fn save(&self, path: &Path) -> Result<(), EngineError> {
        let content = serde_json::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        debug!(path = %path.display(), "state saved");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_round_trip() {
        let mut state = PersistedState::default();
        state
            .issue_repo_map
            .insert("issue-1".into(), "repo-a".into());
        state.active_sessions.push(PersistedSession {
            session_id: "s1".into(),
            issue_id: "issue-1".into(),
            repo_id: "repo-a".into(),
            pane_id: Some("%42".into()),
        });
        let file = tempfile::NamedTempFile::new().unwrap();
        state.save(file.path()).unwrap();
        let loaded = PersistedState::load(file.path()).unwrap();
        assert_eq!(loaded.issue_repo_map.get("issue-1").unwrap(), "repo-a");
        assert_eq!(loaded.active_sessions.len(), 1);
        assert_eq!(loaded.active_sessions[0].session_id, "s1");
        assert_eq!(loaded.active_sessions[0].pane_id.as_deref(), Some("%42"));
    }

    #[test]
    fn test_load_missing_file_returns_default() {
        let state = PersistedState::load(Path::new(
            "/tmp/nonexistent-cc4linear-state-test.json",
        ))
        .unwrap();
        assert!(state.issue_repo_map.is_empty());
        assert!(state.active_sessions.is_empty());
    }
}
