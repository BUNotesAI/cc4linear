use std::path::Path;
use std::process::Command;

use tracing::{debug, info};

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
        work_dir: &Path,
        repo_name: &str,
        issue_id: &str,
        session_id: &str,
        mcp_config: Option<&serde_json::Value>,
    ) -> Result<Self, EngineError> {
        ensure_session()?;

        let win_name = window_name(repo_name, issue_id);

        // Create window and get pane ID
        let pane_id = tmux(&[
            "new-window",
            "-P",
            "-F",
            "#{pane_id}",
            "-t",
            TMUX_SESSION,
            "-n",
            &win_name,
            "-c",
            work_dir.to_str().unwrap_or("."),
        ])?;

        info!(pane = %pane_id, window = %win_name, "tmux window created");

        // Suppress update prompts
        let _ = tmux(&[
            "set-environment",
            "-t",
            TMUX_SESSION,
            "DISABLE_AUTO_UPDATE",
            "true",
        ]);
        let _ = tmux(&[
            "set-environment",
            "-t",
            TMUX_SESSION,
            "DISABLE_UPDATE_PROMPT",
            "true",
        ]);

        // Write MCP config to temp file
        let mcp_path = format!("/tmp/cc4linear-mcp-{session_id}.json");
        if let Some(mcp) = mcp_config {
            std::fs::write(&mcp_path, serde_json::to_string_pretty(mcp).unwrap())
                .map_err(|e| EngineError::Runner(format!("failed to write MCP config: {e}")))?;
        }

        // Build CC launch command
        let mut cc_cmd = "env -u CLAUDECODE claude --dangerously-skip-permissions".to_string();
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
        tmux(&["set-buffer", text])?;
        tmux(&["paste-buffer", "-t", &self.pane_id, "-d"])?;
        tmux(&["send-keys", "-t", &self.pane_id, "Enter"])?;
        debug!(pane = %self.pane_id, "prompt sent");
        Ok(())
    }

    pub fn is_alive(&self) -> Result<bool, EngineError> {
        // Layer 1: pane_current_command — if it's a shell, CC has exited
        let cmd = tmux(&[
            "display-message",
            "-t",
            &self.pane_id,
            "-p",
            "#{pane_current_command}",
        ])?;
        let is_shell = matches!(cmd.trim(), "zsh" | "bash" | "sh" | "fish" | "dash");
        if is_shell {
            return Ok(false);
        }

        // Layer 2: capture pane content — check for CC exit marker
        let content = tmux(&[
            "capture-pane",
            "-t",
            &self.pane_id,
            "-p",
            "-S",
            "-50",
        ])?;
        if content.contains("Resume this session with:") {
            return Ok(false);
        }

        Ok(true)
    }

    pub fn stop(&self) -> Result<(), EngineError> {
        let _ = tmux(&[
            "kill-window",
            "-t",
            &format!("{TMUX_SESSION}:{}", self.window_name),
        ]);
        info!(window = %self.window_name, "tmux window killed");
        // Clean up MCP temp file
        let mcp_path = format!("/tmp/cc4linear-mcp-{}.json", self.session_id);
        let _ = std::fs::remove_file(&mcp_path);
        Ok(())
    }
}
