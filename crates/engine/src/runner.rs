use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tokio::sync::mpsc;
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

#[derive(Debug, Clone)]
pub(crate) enum CcMessage {
    Text { text: String, role: String },
    ToolUse { name: String, input: Value },
    ToolResult { tool_use_id: String, content: String },
    TurnComplete,
    SessionId(String),
}

pub(crate) fn parse_jsonl_line(line: &str) -> Option<CcMessage> {
    let v: Value = serde_json::from_str(line).ok()?;

    // Check for sessionId field (session discovery)
    if let Some(sid) = v.get("sessionId").and_then(|s| s.as_str()) {
        return Some(CcMessage::SessionId(sid.to_string()));
    }

    let msg_type = v.get("type")?.as_str()?;
    match msg_type {
        "text" => {
            let text = v.get("text")?.as_str()?.to_string();
            let role = v
                .get("role")
                .and_then(|r| r.as_str())
                .unwrap_or("unknown")
                .to_string();
            Some(CcMessage::Text { text, role })
        }
        "tool_use" => {
            let name = v.get("name")?.as_str()?.to_string();
            let input = v.get("input").cloned().unwrap_or(Value::Null);
            Some(CcMessage::ToolUse { name, input })
        }
        "tool_result" => {
            let id = v.get("tool_use_id")?.as_str()?.to_string();
            let content = v
                .get("content")
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .to_string();
            Some(CcMessage::ToolResult {
                tool_use_id: id,
                content,
            })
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

pub(crate) async fn poll_jsonl(project_dir: std::path::PathBuf, tx: mpsc::Sender<CcMessage>) {
    use tokio::time::{sleep, Duration};

    // Wait for JSONL file to appear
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
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "jsonl"))
        .max_by_key(|e| e.metadata().ok().and_then(|m| m.modified().ok()))
        .map(|e| e.path())
}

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
        assert!(parse_jsonl_line(line).is_none());
    }

    #[test]
    fn test_parse_jsonl_invalid_json() {
        assert!(parse_jsonl_line("not json at all").is_none());
    }
}
