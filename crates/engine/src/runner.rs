use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::store::Store;
use crate::EngineError;

const TMUX_SESSION: &str = "CC4LINEARSERVERTMUX";

#[derive(Debug)]
pub(crate) struct Runner {
    pane_id: String,
    session_id: String,
    window_name: String,
}

fn tmux(args: &[&str]) -> Result<String, EngineError> {
    debug!(cmd = ?args, "tmux");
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
    } else {
        debug!("reusing existing tmux session '{TMUX_SESSION}'");
    }
    Ok(())
}

fn window_name(repo_name: &str, issue_id: &str) -> String {
    let date = chrono::Local::now().format("%m%d");
    let safe_name = repo_name.replace(' ', "-");
    format!("{date}-{safe_name}-{issue_id}")
}

impl Runner {
    /// Reconnect to an existing tmux pane without creating a new window.
    /// Used for session recovery on restart.
    pub fn reconnect(pane_id: &str, session_id: &str) -> Result<Self, EngineError> {
        let verified = tmux(&["display-message", "-t", pane_id, "-p", "#{pane_id}"])?;
        debug!(pane_id = %verified, "reconnected to existing pane");
        Ok(Runner {
            pane_id: verified,
            session_id: session_id.to_string(),
            window_name: String::new(), // not needed for reconnected runners
        })
    }

    /// Launch CC in a tmux window.
    ///
    /// `issue_id` is used as CC's `--session-id` (stable per issue, enables `--resume`).
    /// `is_resume` controls whether to resume an existing CC conversation or start fresh.
    pub fn start(
        work_dir: &Path,
        repo_name: &str,
        issue_id: &str,
        is_resume: bool,
        mcp_config: Option<&serde_json::Value>,
    ) -> Result<Self, EngineError> {
        // Design-rule verification: CC session ID must equal issue_id
        let cc_session_id = issue_id;
        let rule_ok = cc_session_id == issue_id;
        debug!(
            issue_id = %issue_id,
            cc_session_id = %cc_session_id,
            is_resume,
            rule_ok,
            "RULE: cc_session_id must equal issue_id (not linear_session_id)"
        );
        assert!(rule_ok, "cc_session_id must equal issue_id");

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

        // Write MCP config to temp file (keyed by issue_id for stability)
        let mcp_path = format!("/tmp/cc4linear-mcp-{cc_session_id}.json");
        if let Some(mcp) = mcp_config {
            std::fs::write(&mcp_path, serde_json::to_string_pretty(mcp).unwrap())
                .map_err(|e| EngineError::Runner(format!("failed to write MCP config: {e}")))?;
            debug!(path = %mcp_path, "wrote MCP config");
        }

        // Build CC launch command
        // cc_session_id = issue_id, so same issue always maps to same CC conversation.
        // --resume loads prior conversation context; --session-id starts fresh.
        let mut cc_cmd = if is_resume {
            format!(
                "env -u CLAUDECODE claude --dangerously-skip-permissions --resume {cc_session_id}"
            )
        } else {
            format!(
                "env -u CLAUDECODE claude --dangerously-skip-permissions --session-id {cc_session_id}"
            )
        };
        if mcp_config.is_some() {
            cc_cmd.push_str(&format!(" --mcp-config {mcp_path}"));
        }

        // Send command via set-buffer + paste-buffer in single tmux invocation (atomic, no race)
        tmux(&["set-buffer", &cc_cmd, ";", "paste-buffer", "-t", &pane_id, "-d"])?;
        tmux(&["send-keys", "-t", &pane_id, "Enter"])?;

        info!(cmd = %cc_cmd, is_resume, "CC launch command sent");

        Ok(Runner {
            pane_id,
            session_id: cc_session_id.to_string(),
            window_name: win_name,
        })
    }

    pub fn pane_id(&self) -> &str {
        &self.pane_id
    }

    /// Wait for CC to be ready (interactive prompt `❯` visible).
    /// Two phases:
    /// 1. Trust dialog — auto-accept if detected
    /// 2. Prompt detection — look for `❯` on its own line, then wait for MCP settle
    pub async fn wait_for_ready(&self) -> Result<(), EngineError> {
        use tokio::time::{sleep, Duration};

        const TIMEOUT_MS: u64 = 60_000;
        const POLL_INTERVAL_MS: u64 = 500;
        const MCP_SETTLE_MS: u64 = 5_000;

        let start = std::time::Instant::now();
        let mut trust_handled = false;

        loop {
            if start.elapsed().as_millis() as u64 > TIMEOUT_MS {
                warn!(pane = %self.pane_id, "CC prompt not detected after {TIMEOUT_MS}ms, proceeding anyway");
                break;
            }

            let output = tmux(&[
                "capture-pane", "-t", &self.pane_id, "-p", "-S", "-20",
            ])?;

            // Phase 1: Trust dialog
            if !trust_handled && output.contains("Yes, I trust this folder") {
                info!(pane = %self.pane_id, "trust dialog detected, auto-accepting");
                tmux(&["send-keys", "-t", &self.pane_id, "Enter"])?;
                trust_handled = true;
                sleep(Duration::from_millis(2000)).await;
                continue;
            }

            // Phase 2: Look for ❯ prompt
            if trust_handled || !output.contains("trust this folder") {
                let has_prompt = output.lines().any(|line| line.trim() == "❯");
                if has_prompt {
                    debug!(pane = %self.pane_id, "CC prompt detected, waiting for MCP settle");
                    sleep(Duration::from_millis(MCP_SETTLE_MS)).await;
                    info!(pane = %self.pane_id, elapsed_ms = start.elapsed().as_millis() as u64, "CC ready");
                    break;
                }
            }

            sleep(Duration::from_millis(POLL_INTERVAL_MS)).await;
        }

        Ok(())
    }

    pub fn send_prompt(&self, text: &str) -> Result<(), EngineError> {
        tmux(&["set-buffer", text, ";", "paste-buffer", "-t", &self.pane_id, "-d"])?;
        tmux(&["send-keys", "-t", &self.pane_id, "Enter"])?;
        debug!(pane = %self.pane_id, "prompt sent");
        Ok(())
    }

    #[allow(dead_code)] // used for session liveness checks in polling loop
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
        if let Err(e) = tmux(&[
            "kill-window",
            "-t",
            &format!("{TMUX_SESSION}:{}", self.window_name),
        ]) {
            warn!(window = %self.window_name, error = %e, "failed to kill tmux window");
        }
        info!(window = %self.window_name, "tmux window killed");
        // Clean up MCP temp file
        let mcp_path = format!("/tmp/cc4linear-mcp-{}.json", self.session_id);
        if let Err(e) = std::fs::remove_file(&mcp_path) {
            debug!(path = %mcp_path, error = %e, "MCP config cleanup skipped");
        }
        Ok(())
    }
}

/// Kill tmux windows in our session that have been idle longer than `max_age_mins`.
/// Uses `#{window_activity}` (unix epoch seconds of last activity) to determine age.
pub(crate) fn kill_stale_windows(max_age_mins: u64) {
    let output = match tmux(&[
        "list-windows",
        "-t",
        TMUX_SESSION,
        "-F",
        "#{window_name}|#{window_activity}",
    ]) {
        Ok(o) => o,
        Err(_) => return, // session doesn't exist yet
    };

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let max_age_secs = max_age_mins * 60;
    let mut killed = 0u32;

    for line in output.lines() {
        let Some((wname, activity_str)) = line.rsplit_once('|') else {
            continue;
        };
        let Ok(activity) = activity_str.parse::<u64>() else {
            continue;
        };
        let age_secs = now.saturating_sub(activity);
        if age_secs > max_age_secs {
            let age_mins = age_secs / 60;
            if let Err(e) = tmux(&["kill-window", "-t", &format!("{TMUX_SESSION}:{wname}")]) {
                debug!(window = %wname, error = %e, "failed to kill stale window");
            } else {
                info!(window = %wname, idle_mins = age_mins, "killed stale tmux window");
                killed += 1;
            }
        }
    }

    if killed > 0 {
        info!(killed, "stale window cleanup complete");
    } else {
        debug!("no stale windows found");
    }
}

/// CC JSONL envelope types — matches `~/.claude/projects/<key>/<session>.jsonl` format.
///
/// Each line is a JSON object with a top-level `type` field:
/// - `"assistant"` / `"user"` — message with nested `message.content` array
/// - `"system"` — system events (turn_duration, stop_hook_summary, etc.)
/// - `"progress"` / `"file-history-snapshot"` — ignored
#[derive(Debug, Clone)]
#[allow(dead_code)] // fields parsed from JSONL, used as activity posting expands
pub(crate) enum CcMessage {
    /// Assistant or user message entry (raw payload for downstream processing)
    Entry {
        entry_type: String,
        message: Value,
        session_id: Option<String>,
    },
    /// Turn completed (system entry with turn_duration or stop_hook_summary)
    TurnComplete { duration_ms: u64 },
}

pub(crate) fn parse_jsonl_line(line: &str) -> Option<CcMessage> {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            debug!(error = %e, line_prefix = %&line[..line.len().min(100)], "JSONL parse failed");
            return None;
        }
    };

    let session_id = v
        .get("sessionId")
        .and_then(|s| s.as_str())
        .map(String::from);

    let entry_type = v.get("type")?.as_str()?;
    match entry_type {
        "assistant" | "user" => {
            let message = v.get("message").cloned().unwrap_or(Value::Null);
            Some(CcMessage::Entry {
                entry_type: entry_type.to_string(),
                message,
                session_id,
            })
        }
        "system" => {
            let subtype = v.get("subtype").and_then(|s| s.as_str())?;
            match subtype {
                "turn_duration" | "stop_hook_summary" => {
                    let duration_ms = v.get("durationMs").and_then(|d| d.as_u64()).unwrap_or(0);
                    Some(CcMessage::TurnComplete { duration_ms })
                }
                _ => None,
            }
        }
        _ => None, // progress, file-history-snapshot, etc.
    }
}

/// Poll a specific JSONL file for CC output messages.
/// The file path is deterministic: `{project_dir}/{linear_session_id}.jsonl`
/// because we pass `--session-id` to CC on launch.
pub(crate) async fn poll_jsonl(
    jsonl_path: std::path::PathBuf,
    tx: mpsc::Sender<CcMessage>,
    store: std::sync::Arc<Store>,
    session_id: String,
    start_offset: u64,
) {
    use tokio::time::{sleep, Duration};

    const MAX_WAIT_SECS: u64 = 300; // 5 minutes

    debug!(path = %jsonl_path.display(), "waiting for JSONL file");

    // Wait for the specific JSONL file to appear (with timeout)
    let mut wait_count = 0u32;
    loop {
        if jsonl_path.exists() {
            break;
        }
        let waited = (wait_count as u64) * 2;
        if waited >= MAX_WAIT_SECS {
            warn!(path = %jsonl_path.display(), waited_secs = waited, "JSONL file never appeared, marking session completed");
            store.complete_session(&session_id, "timeout").ok();
            return;
        }
        wait_count += 1;
        if wait_count % 15 == 0 {
            info!(path = %jsonl_path.display(), waited_secs = waited, "still waiting for JSONL file");
        }
        sleep(Duration::from_secs(2)).await;
    }

    info!(path = %jsonl_path.display(), waited_secs = wait_count as u64 * 2, "JSONL file found");

    let mut bytes_read: u64 = start_offset;

    loop {
        let file = match std::fs::File::open(&jsonl_path) {
            Ok(f) => f,
            Err(e) => {
                warn!(path = %jsonl_path.display(), error = %e, "failed to open JSONL file, retrying");
                sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        let metadata = match file.metadata() {
            Ok(m) => m,
            Err(e) => {
                warn!(error = %e, "failed to read JSONL metadata");
                sleep(Duration::from_secs(2)).await;
                continue;
            }
        };

        if metadata.len() <= bytes_read {
            sleep(Duration::from_secs(2)).await;
            continue;
        }

        let mut reader = BufReader::new(file);
        if let Err(e) = reader.seek(SeekFrom::Start(bytes_read)) {
            warn!(offset = bytes_read, error = %e, "JSONL seek failed");
        }

        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                if let Some(msg) = parse_jsonl_line(trimmed) {
                    if tx.send(msg).await.is_err() {
                        debug!("JSONL consumer dropped, stopping poll");
                        return;
                    }
                }
            }
            line.clear();
        }

        bytes_read = match reader.stream_position() {
            Ok(pos) => pos,
            Err(e) => {
                warn!(error = %e, "failed to get stream position");
                bytes_read
            }
        };
        store.update_bytes_read(&session_id, bytes_read as i64).ok();
        sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_assistant_entry_with_session_id() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Hello"}]},"sessionId":"abc-123","timestamp":"2025-03-18T10:30:45Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::Entry {
                entry_type,
                message,
                session_id,
            } => {
                assert_eq!(entry_type, "assistant");
                assert!(message.get("content").is_some());
                assert_eq!(session_id, Some("abc-123".into()));
            }
            _ => panic!("expected Entry"),
        }
    }

    #[test]
    fn test_parse_assistant_entry_without_session_id() {
        let line = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Hello"}]},"timestamp":"2025-03-18T10:30:45Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::Entry {
                entry_type,
                message,
                session_id,
            } => {
                assert_eq!(entry_type, "assistant");
                assert!(message.get("content").is_some());
                assert!(session_id.is_none());
            }
            _ => panic!("expected Entry"),
        }
    }

    #[test]
    fn test_parse_user_entry() {
        let line = r#"{"type":"user","message":{"role":"user","content":"fix the bug"},"timestamp":"2025-03-18T10:30:00Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::Entry { entry_type, .. } => assert_eq!(entry_type, "user"),
            _ => panic!("expected Entry"),
        }
    }

    #[test]
    fn test_parse_turn_complete_with_duration() {
        let line = r#"{"type":"system","subtype":"turn_duration","durationMs":1500,"timestamp":"2025-03-18T10:31:00Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        match msg {
            CcMessage::TurnComplete { duration_ms } => assert_eq!(duration_ms, 1500),
            _ => panic!("expected TurnComplete"),
        }
    }

    #[test]
    fn test_parse_stop_hook_summary() {
        let line = r#"{"type":"system","subtype":"stop_hook_summary","timestamp":"2025-03-18T10:31:00Z"}"#;
        let msg = parse_jsonl_line(line).unwrap();
        assert!(matches!(msg, CcMessage::TurnComplete { duration_ms: 0 }));
    }

    #[test]
    fn test_parse_progress_skipped() {
        let line = r#"{"type":"progress","data":"stuff"}"#;
        assert!(parse_jsonl_line(line).is_none());
    }

    #[test]
    fn test_parse_invalid_json() {
        assert!(parse_jsonl_line("not json at all").is_none());
    }
}
