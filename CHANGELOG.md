# Changelog

## [Unreleased]

### Changed
- Activity posting now streams assistant text as "thought" activities in real-time instead of batching until turn end — users can see CC's reasoning progress during long turns
- `post_activity` accepts `content_type` parameter ("thought" for intermediate reasoning, "response" for final results)

### Removed
- MCP module (`mcp.rs`, `linear_query` tool, `/mcp` endpoint) — CC never used this tool during task execution; future Linear state updates will go through engine's `LinearClient` directly
- MCP settle sleep (5s) from CC readiness check — no MCP servers to wait for; saves ~5s per session startup
- `--mcp-config` injection from CC launch command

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
- SQLite persistence (`~/.cc4linear/cc4linear.db`) — sessions, issue-repo cache, activity history
- Session recovery on restart — reconnect to existing tmux panes, resume JSONL polling from saved offset
- Cloudflare tunnel integration
- Tracing-based logging with CC4LINEAR_LOG_LEVEL control
