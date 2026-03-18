use std::path::Path;

use serde::Deserialize;

use crate::EngineError;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoMode {
    Project,
    Workspace,
}

impl Default for RepoMode {
    fn default() -> Self {
        Self::Project
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepoConfig {
    pub id: String,
    pub name: String,
    pub repository_path: String,
    pub base_branch: String,
    pub linear_workspace_id: String,
    pub linear_workspace_name: String,
    pub linear_token: String,
    pub linear_refresh_token: Option<String>,
    pub is_active: bool,
    pub workspace_base_dir: Option<String>,
    pub project_keys: Option<Vec<String>>,
    #[serde(default)]
    pub mode: RepoMode,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    repositories: Vec<RepoConfig>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, EngineError> {
        let content = std::fs::read_to_string(path)?;
        let config: Config = serde_json::from_str(&content)?;
        Ok(config)
    }

    pub fn repos(&self) -> &[RepoConfig] {
        &self.repositories
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_deserialize_config() {
        let json = r#"{
            "repositories": [
                {
                    "id": "repo-1",
                    "name": "Project Repo",
                    "repositoryPath": "/home/user/project",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws-uuid-1",
                    "linearWorkspaceName": "MyWorkspace",
                    "linearToken": "lin_oauth_abc",
                    "linearRefreshToken": "lin_refresh_abc",
                    "isActive": true,
                    "workspaceBaseDir": "/home/user/worktrees",
                    "projectKeys": ["PROJ"],
                    "mode": "project"
                },
                {
                    "id": "repo-2",
                    "name": "Workspace Repo",
                    "repositoryPath": "/home/user/workspace",
                    "baseBranch": "develop",
                    "linearWorkspaceId": "ws-uuid-2",
                    "linearWorkspaceName": "OtherWorkspace",
                    "linearToken": "lin_oauth_xyz",
                    "isActive": false
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        let repos = config.repos();

        assert_eq!(repos.len(), 2);

        // First repo: Project mode with all fields
        assert_eq!(repos[0].id, "repo-1");
        assert_eq!(repos[0].name, "Project Repo");
        assert_eq!(repos[0].repository_path, "/home/user/project");
        assert_eq!(repos[0].base_branch, "main");
        assert_eq!(repos[0].linear_workspace_id, "ws-uuid-1");
        assert_eq!(repos[0].linear_workspace_name, "MyWorkspace");
        assert_eq!(repos[0].linear_token, "lin_oauth_abc");
        assert_eq!(repos[0].linear_refresh_token, Some("lin_refresh_abc".to_string()));
        assert!(repos[0].is_active);
        assert_eq!(repos[0].workspace_base_dir, Some("/home/user/worktrees".to_string()));
        assert_eq!(repos[0].project_keys, Some(vec!["PROJ".to_string()]));
        assert_eq!(repos[0].mode, RepoMode::Project);

        // Second repo: defaults for optional fields
        assert_eq!(repos[1].id, "repo-2");
        assert_eq!(repos[1].name, "Workspace Repo");
        assert_eq!(repos[1].repository_path, "/home/user/workspace");
        assert_eq!(repos[1].base_branch, "develop");
        assert_eq!(repos[1].linear_workspace_id, "ws-uuid-2");
        assert_eq!(repos[1].linear_workspace_name, "OtherWorkspace");
        assert_eq!(repos[1].linear_token, "lin_oauth_xyz");
        assert_eq!(repos[1].linear_refresh_token, None);
        assert!(!repos[1].is_active);
        assert_eq!(repos[1].workspace_base_dir, None);
        assert_eq!(repos[1].project_keys, None);
        assert_eq!(repos[1].mode, RepoMode::Project);
    }

    #[test]
    fn test_deserialize_with_project_keys() {
        let json = r#"{
            "repositories": [
                {
                    "id": "repo-keys",
                    "name": "Multi-Key Repo",
                    "repositoryPath": "/path/to/repo",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws-id",
                    "linearWorkspaceName": "ws",
                    "linearToken": "lin_oauth_tok",
                    "isActive": true,
                    "projectKeys": ["KEY1", "KEY2", "KEY3"]
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        let repos = config.repos();

        assert_eq!(repos.len(), 1);
        assert_eq!(
            repos[0].project_keys,
            Some(vec!["KEY1".to_string(), "KEY2".to_string(), "KEY3".to_string()])
        );
    }

    #[test]
    fn test_repo_mode_defaults_to_project() {
        let json = r#"{
            "repositories": [
                {
                    "id": "no-mode",
                    "name": "No Mode Repo",
                    "repositoryPath": "/path",
                    "baseBranch": "main",
                    "linearWorkspaceId": "ws",
                    "linearWorkspaceName": "ws",
                    "linearToken": "tok",
                    "isActive": true
                },
                {
                    "id": "ws-mode",
                    "name": "Workspace Mode Repo",
                    "repositoryPath": "/path2",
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
        let repos = config.repos();

        assert_eq!(repos[0].mode, RepoMode::Project);
        assert_eq!(repos[1].mode, RepoMode::Workspace);
    }
}
