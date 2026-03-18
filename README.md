# cc4linear-rs

Claude Code for Linear — monitors Linear issues, launches fully interactive Claude Code sessions via tmux PTY control, and streams activity updates back to Linear.

## How It Works

1. **Webhook** — Linear `AgentSessionEvent` webhook arrives via Cloudflare tunnel → axum server with HMAC-SHA256 verification
2. **Repo routing** — Issue matched to a repo by `project_keys`; unmatched issues fall back to the first Workspace-type repo
3. **Workdir** — Project mode creates an isolated git worktree per issue; Workspace mode uses the repo path directly
4. **CC session** — Claude Code launched in a tmux window (interactive mode, `--dangerously-skip-permissions`), prompt injected via `set-buffer`/`paste-buffer`
5. **Output collection** — Polls `~/.claude/projects/<key>/<session-id>.jsonl` for structured assistant/system messages
6. **Activity posting** — Thoughts, actions, and responses posted back to Linear as agent activities

### PTY Architecture

Unlike the upstream [Cyrus](https://github.com/ceedaragents/cyrus) (which uses the Claude Agent SDK), this project runs Claude Code as a fully interactive CLI process:

- **Input**: `tmux set-buffer` + `paste-buffer` (atomic, avoids shell interpolation)
- **Runtime**: Claude Code in a tmux pane with all built-in tools available
- **Output**: Reads envelope-format JSONL from `~/.claude/projects/<key>/<session>.jsonl`
- **MCP**: Injects `cc4linear-tools` config via `--mcp-config` for `linear_query` tool
- **Readiness**: Two-phase detection — polls for `❯` prompt + 5s MCP settle time
- **Liveness**: Reverse detection via `pane_current_command` (shell = CC exited) + `capture-pane` content

## Architecture

Deep Module design — 2 crates with a 3-method public API:

```
cc4linear-rs/
├── Cargo.toml                # workspace root
├── crates/
│   ├── app/                  # thin shell: CLI (clap), logging (tracing-subscriber), signals
│   └── engine/               # deep module: all core logic
│       ├── config.rs          # config.json + .env loading
│       ├── webhook.rs         # axum server + HMAC verification + Cloudflare tunnel
│       ├── types.rs           # webhook event types + parsing
│       ├── linear.rs          # GraphQL client + OAuth token refresh + activity posting
│       ├── session.rs         # orchestrator: state machine + repo routing
│       ├── workdir.rs         # Project → worktree, Workspace → direct path
│       ├── prompt.rs          # system prompt + issue context XML assembly
│       ├── runner.rs          # tmux lifecycle + CC launch + JSONL polling + liveness
│       ├── store.rs           # SQLite persistence (rusqlite)
│       ├── mcp.rs             # cc4linear-tools JSON-RPC handler
│       └── error.rs           # EngineError enum
```

### Engine Public API

```rust
impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError>;
    pub async fn shutdown(mut self);
    pub fn status(&self) -> EngineStatus;
}
```

## Installation

```bash
# Install from GitHub (requires Rust toolchain)
cargo install --git https://github.com/BUNotesAI/cc4linear

# Or clone and build locally
git clone https://github.com/BUNotesAI/cc4linear.git
cd cc4linear
cargo build --release
```

## Quick Start

```bash
# Run (reads ~/.cc4linear/config.json by default)
cc4linear

# Run with custom config path
cc4linear --config /path/to/config.json

# Debug logging
CC4LINEAR_LOG_LEVEL=debug cc4linear
```

### Configuration

Config file at `~/.cc4linear/config.json`:

```json
{
  "linearWorkspaceId": "ws-uuid",
  "linearWorkspaceName": "MyWorkspace",
  "linearToken": "lin_oauth_xxx",
  "linearRefreshToken": "lin_refresh_xxx",
  "linearClientId": "xxx",
  "linearClientSecret": "xxx",
  "webhookSecret": "whsec_xxx",
  "cloudflareToken": "ey...",
  "port": 3456,
  "tunnelProtocol": "auto",
  "projectDir": "~/.cc4linear/worktrees",
  "repositories": [
    {
      "id": "repo-uuid",
      "name": "my-project",
      "repositoryPath": "/path/to/repo",
      "baseBranch": "main",
      "isActive": true,
      "mode": "project",
      "projectKeys": ["PROJ"]
    }
  ]
}
```

| Field | Required | Description |
|-------|----------|-------------|
| `linearToken` | Yes | OAuth access token (`lin_oauth_*`) |
| `linearRefreshToken` | No | OAuth refresh token for auto-renewal |
| `linearClientId` | No | OAuth client ID (needed for token refresh) |
| `linearClientSecret` | No | OAuth client secret (needed for token refresh) |
| `webhookSecret` | Yes | OAuth app's webhook signing secret |
| `cloudflareToken` | No | Cloudflare tunnel token (omit to skip tunnel) |
| `port` | No | Webhook server port (default: `3456`) |
| `tunnelProtocol` | No | `auto`, `http2`, or `quic` (default: `auto`) |
| `projectDir` | No | Parent directory for git worktrees (default: `~/.cc4linear/worktrees`) |

Each repository entry maps a local Git repo to Linear:

| Field | Description |
|-------|-------------|
| `mode` | `project` — creates a git worktree per issue; `workspace` — uses repo path directly |
| `projectKeys` | Linear team/project prefixes (e.g., `["PROJ"]` matches issues like `PROJ-123`). When a webhook arrives, the issue's team key is matched against this list to route it to the correct repo. Unmatched issues fall back to the first `workspace`-mode repo. |

The only environment variable is `CC4LINEAR_LOG_LEVEL` (default: `info`), used by the `app` crate for log filtering.

### Persistence

Session state is stored in `~/.cc4linear/cc4linear.db` (SQLite):
- **sessions** — active/completed sessions with tmux pane IDs and JSONL offsets
- **issue_repos** — cached issue-to-repo mappings
- **activities** — activity history posted to Linear

On restart, active sessions are automatically recovered — reconnects to existing tmux panes and resumes JSONL polling from the saved byte offset.

## Requirements

- Rust 1.85+ (edition 2024)
- tmux
- Claude Code CLI (`claude`)
- `cloudflared` (optional, for public webhook URL)

## Development

```bash
# Run tests (53 tests)
cargo test

# Lint
cargo clippy

# Build release
cargo build --release
```

## Credits

Inspired by [Cyrus](https://github.com/ceedaragents/cyrus) by Ceedar Agents.

Built on:
- [Linear API](https://linear.app/developers)
- [Claude Code](https://www.claude.com/product/claude-code) by Anthropic
