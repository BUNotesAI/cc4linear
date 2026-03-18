# cc4linear-rs 重构设计方案

## 参考项目

- **原项目**: `/Users/alexwang/codes/vibe-coding/cc4linear-cljs`（TS + CLJS，~42k LOC）
- **原项目 GitHub**: `BUNotesAI/cc4linear`
- **原项目架构文档**: `cc4linear-cljs/docs/architecture.md`
- **原项目踩坑记录**: `cc4linear-cljs/docs/learning.md`

## 设计决策

| 决策 | 选择 | 原因 |
|------|------|------|
| 语言 | 纯 Rust，零 TS | Linear SDK 用 GraphQL 替代，MCP 用手写 JSON-RPC |
| 架构 | Deep Module（2 crate：app 薄壳 + engine 深模块） | 窄接口、厚实现、复杂度不外泄 |
| HTTP | axum | 替代 fastify |
| Linear API | reqwest + 手写 GraphQL query | 替代 @linear/sdk（~6 个 query/mutation） |
| Webhook 验证 | hmac-sha256 | 替代 LinearWebhookClient.verify() |
| CC 交互 | tmux 仿真交互模式 | 和原项目一致，非 `-p` 管道模式 |
| CC 输出 | 轮询 `~/.claude/projects/<key>/<session>.jsonl` | CC 自己写的日志文件 |
| MCP 配置 | 写临时文件 + `--mcp-config` 参数 | 不污染 workspace 目录 |
| 配置格式 | 兼容现有 `~/.cc4linear/config.json` | 零迁移切换 |

## 整体架构

```
cc4linear-rs/
├── Cargo.toml              # workspace root
├── crates/
│   ├── app/                # 二进制入口（薄壳）
│   └── engine/             # 一切核心逻辑（深模块）
```

### engine 对外接口（3 个方法）

```rust
pub struct Engine { /* 私有 */ }

impl Engine {
    pub async fn start(config_path: &Path) -> Result<Self, EngineError>;
    pub async fn shutdown(&self);
    pub fn status(&self) -> EngineStatus;  // idle | busy
}
```

### engine 内部模块（`pub(crate)`）

| 模块 | 职责 |
|------|------|
| `webhook` | axum server + HMAC 签名验证 + Cloudflare tunnel 启动 |
| `linear` | GraphQL client + OAuth refresh + activity posting（token 刷新内部自动） |
| `session` | 唯一编排者：状态机、repo 路由、协调所有其他模块 |
| `runner` | tmux 生命周期 + JSONL 轮询解析 + CC 存活检测 |
| `workdir` | Project → git worktree 创建/清理；Workspace → 直接返回 repo path |
| `prompt` | 系统 prompt + issue context + XML 组装 |
| `config` | serde 反序列化 config.json + dotenvy 加载 .env + notify 热更新 |
| `mcp` | cc4linear-tools JSON-RPC handler（axum 路由） |

### 数据流

```
Linear webhook POST /webhook
    │
    ▼
┌─ webhook ──────────────────────────────┐
│  HMAC-SHA256 验证 → 解析 payload       │
│  输出: WebhookEvent (枚举)             │
└────────────┬───────────────────────────┘
             │
             ▼
┌─ session ──────────────────────────────┐
│  匹配 repo (project_keys 匹配)        │
│  无匹配 → 第一个 Workspace 兜底       │
│  查 issue 详情 (linear 模块)           │
│  状态机推进: 新建 or 续接 session       │
│  调 workdir 准备工作目录               │
│  调 prompt 组装提示词                  │
│  调 runner 启动 CC                     │
│  收集输出 → 调 linear 发 activity      │
└────────────────────────────────────────┘
```

## 核心类型

```rust
// --- Webhook 事件 ---
enum WebhookEvent {
    SessionCreated { issue_id: String, session_id: String, ... },
    SessionPrompted { session_id: String, body: String, signal: Signal },
    IssueUpdated { issue_id: String, changes: IssueChanges },
    Unassigned { issue_id: String },
}

// --- Repo 配置 ---
struct RepoConfig {
    id: String,
    name: String,
    repository_path: PathBuf,
    mode: RepoMode,
    base_branch: String,
    linear_workspace_id: String,
    linear_token: String,
    linear_refresh_token: Option<String>,
    worktree_base: Option<PathBuf>,
    project_keys: Option<Vec<String>>,
    is_active: bool,
}

enum RepoMode {
    Project,    // 创建 git worktree
    Workspace,  // 直接在 repo path 操作（兜底）
}

// --- Session 状态机 ---
enum SessionState {
    Pending,
    Running { runner_id: Id },
    Completed { summary: String },
}

// --- 工作目录（统一两种模式） ---
struct WorkContext {
    path: PathBuf,
    branch: Option<String>,  // Project 有 branch，Workspace 为 None
}
```

## 各模块接口

```rust
// --- webhook ---
pub(crate) struct WebhookServer { ... }
impl WebhookServer {
    async fn start(port: u16, secret: &str) -> Self;
    fn events(&self) -> broadcast::Receiver<WebhookEvent>;
}

// --- linear ---
pub(crate) struct LinearClient { ... }
impl LinearClient {
    async fn new(token: OAuthToken) -> Self;
    async fn get_issue(&self, id: &str) -> Result<Issue>;
    async fn post_activity(&self, session_id: &str, content: Activity) -> Result<()>;
    async fn update_issue_state(&self, id: &str, state_id: &str) -> Result<()>;
    fn verify_webhook(body: &[u8], signature: &str, secret: &str) -> bool;
    // token refresh 内部自动处理，调用方无感
}

// --- workdir ---
pub(crate) struct Workdir { ... }
impl Workdir {
    fn prepare(repo: &RepoConfig, issue_id: &str) -> Result<WorkContext>;
    fn cleanup(ctx: &WorkContext) -> Result<()>;
}

// --- prompt ---
pub(crate) fn assemble(issue: &Issue, comment: Option<&str>, config: &PromptConfig) -> String;

// --- runner ---
pub(crate) struct Runner { ... }
impl Runner {
    async fn start(work_ctx: &WorkContext, prompt: &str, mcp_config: &Value) -> Self;
    fn messages(&self) -> broadcast::Receiver<CcMessage>;
    async fn send_prompt(&self, text: &str) -> Result<()>;
    async fn is_alive(&self) -> bool;
    async fn stop(&self);
}

// --- config ---
pub(crate) struct Config { ... }
impl Config {
    fn load(path: &Path) -> Result<Self>;
    fn repos(&self) -> &[RepoConfig];
    fn on_change(&self) -> watch::Receiver<()>;
}

// --- mcp ---
pub(crate) fn mcp_router(linear: &LinearClient) -> axum::Router;
```

## Repo 路由逻辑

```rust
fn match_repo(&self, issue: &IssueMinimal) -> &RepoConfig {
    // 1. 精确匹配：project_keys 与 issue 的 project/team 匹配
    if let Some(repo) = self.config.repos().iter().find(|r| {
        r.is_active && r.project_keys.as_ref()
            .map_or(false, |keys| keys.iter().any(|k| issue.matches_key(k)))
    }) {
        return repo;
    }

    // 2. 兜底：第一个 Workspace 类型的 repo
    self.config.repos().iter()
        .find(|r| r.is_active && matches!(r.mode, RepoMode::Workspace))
        .expect("至少需要一个 Workspace 类型的 repo 作为兜底")
}
```

## Runner 实现细节

CC 以**仿真交互模式**运行在 tmux 里（非 `-p` 管道模式）：

```rust
impl Runner {
    async fn start(work_ctx: &WorkContext, prompt: &str, mcp_config: &Value) -> Self {
        // 1. MCP 配置写到临时文件（不污染 workspace）
        let mcp_path = format!("/tmp/cc4linear-mcp-{}.json", session_id);
        write_mcp_config(&mcp_path, mcp_config);

        // 2. 创建 tmux window
        tmux(&["new-window", "-t", "cc4linear", "-n", &window_name,
               "-c", &work_ctx.path]);

        // 3. 发送 CC 启动命令（交互模式）
        let cmd = format!(
            "env -u CLAUDECODE claude --dangerously-skip-permissions --mcp-config {}",
            mcp_path
        );
        tmux(&["send-keys", "-t", &pane, &cmd, "Enter"]);

        // 4. 等 CC 就绪后发送 prompt
        wait_for_cc_ready(&pane).await;
        send_text(&pane, prompt);

        // 5. 后台轮询 ~/.claude/projects/<key>/<session>.jsonl
        let project_dir = resolve_project_dir(&work_ctx.path);
        tokio::spawn(poll_jsonl(project_dir, tx));
    }
}
```

### CC 存活检测

```rust
async fn is_alive(&self) -> bool {
    // 1. pane_current_command 是否为 shell？（反向判断更可靠）
    let cmd = tmux_cmd(&["display-message", "-t", &self.pane,
                         "-p", "#{pane_current_command}"]).await;
    let is_shell = matches!(cmd.trim(), "zsh" | "bash" | "sh" | "fish" | "dash");
    if is_shell { return false; }

    // 2. pane 内容是否含 "Resume this session with:"？
    let content = tmux_cmd(&["capture-pane", "-t", &self.pane, "-p"]).await;
    if content.contains("Resume this session with:") { return false; }

    true
}
```

## Linear GraphQL（替代 @linear/sdk）

~6 个硬编码 query/mutation，~300 行 Rust：

- `ISSUE_QUERY` — 查 issue 详情（含 comments、labels、state）
- `VIEWER_QUERY` — 查当前用户
- `CREATE_ACTIVITY` — 发 activity 到 Linear（thought/action/response）
- `UPDATE_ISSUE_STATE` — 更新 issue 状态
- `UPLOAD_FILE` — 上传文件
- `SESSION_SELECT` — agent session 选择

OAuth token 自动刷新：`RwLock<OAuthToken>`，每次请求前检查是否需要刷新。

Webhook 签名验证：`hmac-sha256`，十几行代码。

## 错误处理

- 内部模块报错向上传播 `Result<T, EngineError>`
- `session` 层捕获后：详细信息记日志，概要发 activity 到 Linear
- 不做自动重试，不做 fallback

## 持久化

```rust
// ~/.cc4linear/state.json
struct PersistedState {
    issue_repo_map: HashMap<String, String>,      // issue_id → repo_id
    active_sessions: Vec<PersistedSession>,        // 重启恢复用
}
```

## 日志

- `tracing` crate + `tracing-subscriber`
- 环境变量 `CC4LINEAR_LOG_LEVEL`（兼容现有配置）

## Rust 依赖清单

| crate | 用途 |
|-------|------|
| `tokio` | async runtime |
| `axum` | HTTP server |
| `reqwest` | HTTP client（Linear API） |
| `serde` / `serde_json` | 序列化 |
| `clap` | CLI 参数解析 |
| `tracing` / `tracing-subscriber` | 日志 |
| `thiserror` | 错误类型 |
| `hmac` / `sha2` / `hex` | webhook 签名验证 |
| `dotenvy` | .env 加载 |
| `notify` | 文件变更监听 |

## MVP 实现计划

### Phase 1: 骨架（能编译跑起来）
- Cargo workspace 搭建（app + engine）
- config 加载 `~/.cc4linear/config.json` + `.env`
- axum server 启动 + Cloudflare tunnel（`Command::new("cloudflared")`）
- `/webhook` 端点 + HMAC 签名验证
- `/status` 端点
- 验证：`curl POST /webhook` 能收到并验证

### Phase 2: Linear 交互
- GraphQL client（reqwest + 手写 query）
- OAuth token 自动刷新
- `get_issue`、`post_activity`、`update_issue_state`
- 验证：能查 issue、发 activity

### Phase 3: 核心流程
- session 状态机（SessionManager）
- repo 路由（project_keys 匹配 + Workspace 兜底）
- workdir（Project → worktree，Workspace → 直通）
- prompt 组装
- 持久化 state.json
- 验证：webhook 进来能路由到 repo、准备好工作目录

### Phase 4: Runner
- tmux 窗口管理
- CC 启动（交互模式 + `--mcp-config` 临时文件）
- JSONL 文件轮询解析
- CC 存活检测
- `send_prompt`（mid-implementation prompting）
- 验证：能启动 CC、读取输出、发送追加消息

### Phase 5: 闭环
- 输出消费 → `post_activity` 回 Linear
- cc4linear-tools MCP endpoint（axum JSON-RPC handler）
- worktree 清理
- 端到端测试：Linear 发 issue → CC 处理 → 回复到 Linear
