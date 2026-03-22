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
    pub fn prepare(repo: &RepoConfig, issue_id: &str, project_dir: &str) -> Result<WorkContext, EngineError> {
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
                let path = Path::new(project_dir).join(&repo.name).join(&branch);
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
            if stderr.contains("already exists") || stderr.contains("already checked out") {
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
            project_keys: None,
            is_active: true,
        }
    }

    #[test]
    fn test_workspace_mode_returns_repo_path() {
        let repo = test_repo(RepoMode::Workspace, "/tmp/workspace-test");
        let ctx = Workdir::prepare(&repo, "PROJ-1", "/tmp/worktrees").unwrap();
        assert_eq!(ctx.path, PathBuf::from("/tmp/workspace-test"));
        assert!(ctx.branch.is_none());
    }

    #[test]
    fn test_project_mode_computes_worktree_path() {
        let repo = test_repo(RepoMode::Project, "/tmp/project-test");
        let ctx = Workdir::prepare(&repo, "PROJ-42", "/tmp/worktrees").unwrap();
        assert_eq!(ctx.path, PathBuf::from("/tmp/worktrees/test/feat/proj-42"));
        assert_eq!(ctx.branch, Some("feat/proj-42".into()));
    }

    #[test]
    fn test_workspace_mode_branch_is_none() {
        let repo = test_repo(RepoMode::Workspace, "/tmp/ws");
        let ctx = Workdir::prepare(&repo, "ANY-99", "/tmp/worktrees").unwrap();
        assert!(ctx.branch.is_none());
    }

    #[test]
    fn test_issue_id_lowercased_in_branch() {
        let repo = test_repo(RepoMode::Project, "/tmp/repo");
        let ctx = Workdir::prepare(&repo, "UPPER-CASE-123", "/tmp/wt").unwrap();
        assert_eq!(ctx.branch, Some("feat/upper-case-123".into()));
        assert_eq!(ctx.path, PathBuf::from("/tmp/wt/test/feat/upper-case-123"));
    }
}
