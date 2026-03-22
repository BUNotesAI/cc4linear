use std::path::Path;

use serde::Deserialize;

use crate::EngineError;

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RepoMode {
    Project,
    Workspace,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
pub struct RepoConfig {
    pub id: String,
    pub name: String,
    pub repository_path: String,
    pub base_branch: String,
    pub is_active: bool,
    pub mode: RepoMode,
    pub project_keys: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TunnelProtocol {
    Auto,
    Http2,
    Quic,
}

impl TunnelProtocol {
    pub fn as_str(&self) -> &str {
        match self {
            TunnelProtocol::Auto => "auto",
            TunnelProtocol::Http2 => "http2",
            TunnelProtocol::Quic => "quic",
        }
    }
}

impl Default for TunnelProtocol {
    fn default() -> Self {
        TunnelProtocol::Auto
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)] // fields deserialized from config.json, used as features expand
pub struct Config {
    pub linear_workspace_id: String,
    pub linear_workspace_name: String,
    pub linear_token: String,
    pub linear_refresh_token: Option<String>,
    pub linear_client_id: Option<String>,
    pub linear_client_secret: Option<String>,
    pub webhook_secret: String,
    pub cloudflare_token: Option<String>,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default)]
    pub tunnel_protocol: TunnelProtocol,
    #[serde(default = "default_project_dir")]
    pub project_dir: String,
    repositories: Vec<RepoConfig>,
}

fn default_port() -> u16 {
    3456
}

fn default_project_dir() -> String {
    dirs::home_dir()
        .unwrap_or_default()
        .join(".cc4linear/worktrees")
        .to_string_lossy()
        .to_string()
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, EngineError> {
        let content = std::fs::read_to_string(path)?;
        let mut config: Config = serde_json::from_str(&content)?;
        // Expand ~ to home directory in all paths
        config.expand_tilde_paths();
        Ok(config)
    }

    /// Expand `~` prefix to the user's home directory in all path fields.
    /// Config JSON often uses `~/.cc4linear/worktrees` but code needs absolute paths
    /// for JSONL path computation to match what Claude Code actually uses.
    fn expand_tilde_paths(&mut self) {
        let home = dirs::home_dir().unwrap_or_default();
        let expand = |s: &mut String| {
            if s.starts_with("~/") {
                *s = home.join(&s[2..]).to_string_lossy().to_string();
            }
        };
        expand(&mut self.project_dir);
        for repo in &mut self.repositories {
            expand(&mut repo.repository_path);
        }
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
            "linearWorkspaceId": "ws-uuid-1",
            "linearWorkspaceName": "MyWorkspace",
            "linearToken": "lin_oauth_abc",
            "linearRefreshToken": "lin_refresh_abc",
            "webhookSecret": "whsec_test",
            "repositories": [
                {
                    "id": "repo-1",
                    "name": "Project Repo",
                    "repositoryPath": "/home/user/project",
                    "baseBranch": "main",
                    "isActive": true,
                    "mode": "project",
                    "projectKeys": ["PROJ"]
                },
                {
                    "id": "repo-2",
                    "name": "Workspace Repo",
                    "repositoryPath": "/home/user/workspace",
                    "baseBranch": "develop",
                    "isActive": false,
                    "mode": "workspace"
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        assert_eq!(config.linear_workspace_id, "ws-uuid-1");
        assert_eq!(config.linear_workspace_name, "MyWorkspace");
        assert_eq!(config.linear_token, "lin_oauth_abc");
        assert_eq!(
            config.linear_refresh_token,
            Some("lin_refresh_abc".to_string())
        );
        // tunnelProtocol omitted → defaults to auto
        assert_eq!(config.tunnel_protocol, TunnelProtocol::Auto);

        let repos = config.repos();
        assert_eq!(repos.len(), 2);

        assert_eq!(repos[0].id, "repo-1");
        assert_eq!(repos[0].name, "Project Repo");
        assert_eq!(repos[0].repository_path, "/home/user/project");
        assert_eq!(repos[0].base_branch, "main");
        assert!(repos[0].is_active);
        assert_eq!(repos[0].mode, RepoMode::Project);
        assert_eq!(
            repos[0].project_keys,
            Some(vec!["PROJ".to_string()])
        );

        assert_eq!(repos[1].id, "repo-2");
        assert_eq!(repos[1].mode, RepoMode::Workspace);
        assert!(!repos[1].is_active);
        assert_eq!(repos[1].project_keys, None);
    }

    #[test]
    fn test_mode_is_required() {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "repositories": [
                {
                    "id": "no-mode",
                    "name": "No Mode Repo",
                    "repositoryPath": "/path",
                    "baseBranch": "main",
                    "isActive": true
                }
            ]
        }"#;

        let result: Result<Config, _> = serde_json::from_str(json);
        assert!(result.is_err(), "mode field should be required");
    }

    #[test]
    fn test_deserialize_with_project_keys() {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "repositories": [
                {
                    "id": "repo-keys",
                    "name": "Multi-Key Repo",
                    "repositoryPath": "/path/to/repo",
                    "baseBranch": "main",
                    "isActive": true,
                    "mode": "project",
                    "projectKeys": ["KEY1", "KEY2", "KEY3"]
                }
            ]
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        let repos = config.repos();

        assert_eq!(repos.len(), 1);
        assert_eq!(
            repos[0].project_keys,
            Some(vec![
                "KEY1".to_string(),
                "KEY2".to_string(),
                "KEY3".to_string()
            ])
        );
    }

    #[test]
    fn test_tunnel_protocol_http2() {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "tunnelProtocol": "http2",
            "repositories": []
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        assert_eq!(config.tunnel_protocol, TunnelProtocol::Http2);
        assert_eq!(config.tunnel_protocol.as_str(), "http2");
    }

    #[test]
    fn test_tunnel_protocol_quic() {
        let json = r#"{
            "linearWorkspaceId": "ws",
            "linearWorkspaceName": "ws",
            "linearToken": "tok",
            "webhookSecret": "whsec_test",
            "tunnelProtocol": "quic",
            "repositories": []
        }"#;

        let config: Config = serde_json::from_str(json).unwrap();
        assert_eq!(config.tunnel_protocol, TunnelProtocol::Quic);
        assert_eq!(config.tunnel_protocol.as_str(), "quic");
    }
}
