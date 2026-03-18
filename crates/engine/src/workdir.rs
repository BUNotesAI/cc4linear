use std::path::{Path, PathBuf};
use std::process::Command;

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
                info!(path = %repo.repository_path, "workspace mode: using repo path directly");
                Ok(WorkContext {
                    path: PathBuf::from(&repo.repository_path),
                    branch: None,
                })
            }
            RepoMode::Project => {
                let branch = format!("feat/{}", issue_id.to_lowercase());
                let base_dir = repo.workspace_base_dir.as_deref().ok_or_else(|| {
                    EngineError::Workdir(
                        "project mode requires workspaceBaseDir in config".into(),
                    )
                })?;
                let path = Path::new(base_dir).join(&branch);
                info!(%branch, path = %path.display(), "project mode: computed worktree path");
                Ok(WorkContext {
                    path,
                    branch: Some(branch),
                })
            }
        }
    }

    pub fn create_worktree(repo_path: &Path, ctx: &WorkContext) -> Result<(), EngineError> {
        let branch = match &ctx.branch {
            Some(b) => b,
            None => return Ok(()),
        };

        info!(
            %branch,
            worktree = %ctx.path.display(),
            "creating git worktree"
        );

        let output = Command::new("git")
            .args([
                "worktree",
                "add",
                "-B",
                branch,
                &ctx.path.to_string_lossy(),
                "HEAD",
            ])
            .current_dir(repo_path)
            .output()
            .map_err(|e| EngineError::Workdir(format!("git worktree add failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("already exists") {
                info!(%branch, "worktree already exists, reusing");
                return Ok(());
            }
            return Err(EngineError::Workdir(format!(
                "git worktree add failed: {stderr}"
            )));
        }

        Ok(())
    }

    pub fn cleanup(repo_path: &Path, ctx: &WorkContext) -> Result<(), EngineError> {
        let branch = match &ctx.branch {
            Some(b) => b,
            None => return Ok(()),
        };

        info!(
            %branch,
            worktree = %ctx.path.display(),
            "removing git worktree"
        );

        let output = Command::new("git")
            .args(["worktree", "remove", "--force", &ctx.path.to_string_lossy()])
            .current_dir(repo_path)
            .output()
            .map_err(|e| EngineError::Workdir(format!("git worktree remove failed: {e}")))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(EngineError::Workdir(format!(
                "git worktree remove failed: {stderr}"
            )));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::RepoMode;

    fn test_repo(mode: RepoMode, path: &str) -> RepoConfig {
        RepoConfig {
            id: "test".into(),
            name: "test".into(),
            repository_path: path.into(),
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
        repo.workspace_base_dir = Some("/tmp/worktrees".into());
        let ctx = Workdir::prepare(&repo, "PROJ-42").unwrap();
        assert_eq!(ctx.path, PathBuf::from("/tmp/worktrees/feat/proj-42"));
        assert_eq!(ctx.branch, Some("feat/proj-42".into()));
    }

    #[test]
    fn test_project_mode_without_base_dir_errors() {
        let repo = test_repo(RepoMode::Project, "/tmp/project-test");
        let result = Workdir::prepare(&repo, "PROJ-1");
        assert!(result.is_err());
    }

    #[test]
    fn test_workspace_mode_branch_is_none() {
        let repo = test_repo(RepoMode::Workspace, "/tmp/ws");
        let ctx = Workdir::prepare(&repo, "ANY-99").unwrap();
        assert!(ctx.branch.is_none());
    }

    #[test]
    fn test_issue_id_lowercased_in_branch() {
        let mut repo = test_repo(RepoMode::Project, "/tmp/repo");
        repo.workspace_base_dir = Some("/tmp/wt".into());
        let ctx = Workdir::prepare(&repo, "UPPER-CASE-123").unwrap();
        assert_eq!(ctx.branch, Some("feat/upper-case-123".into()));
        assert_eq!(ctx.path, PathBuf::from("/tmp/wt/feat/upper-case-123"));
    }
}
