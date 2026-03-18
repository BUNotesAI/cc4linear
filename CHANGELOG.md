# Changelog

## [Unreleased]

### Added
- Cargo workspace with `app` (thin shell) + `engine` (deep module) crates
- Config loading from `~/.cc4linear/config.json` with `.env` support
- Webhook endpoint with HMAC-SHA256 signature verification
- Linear GraphQL client with OAuth token auto-refresh
- Webhook event parsing: AgentSessionEvent, AppUserNotification, Issue update
- Session manager with repo routing by project_keys + Workspace fallback
- Workdir module: Project mode (git worktree) + Workspace mode (direct path)
- Prompt assembly with XML structure
- Runner: tmux window management, CC launch, JSONL polling
- Full pipeline wired: webhook → session → workdir → prompt → runner
- Activity posting: CC output → Linear agent activities with 70/30 truncation
- MCP JSON-RPC endpoint for cc4linear-tools (linear_query tool)
- SQLite persistence (`~/.cc4linear/cc4linear.db`) — sessions, issue-repo cache, activity history
- Session recovery on restart — reconnect to existing tmux panes, resume JSONL polling from saved offset
- Cloudflare tunnel integration
- Tracing-based logging with CC4LINEAR_LOG_LEVEL control
