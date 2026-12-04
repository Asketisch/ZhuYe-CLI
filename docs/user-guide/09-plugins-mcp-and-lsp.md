# 第 9 章：插件生态、MCP 与 LSP 集成

<p align="center">  <b>中文</b> · <a href="09-plugins-mcp-and-lsp.en.md">English</a>  </p>

> 本章介绍 ZhuYe-CLI 集成的全部内置插件与外部插件体系、插件配置热重载机制，以及 MCP（Model Context Protocol）客户端和 LSP（Language Server Protocol）语言服务诊断的配置与使用方式。

---

## 9.1 内置与门控插件全表（13 个）

`zhuye-agent` 仓库提供了 13 个官方内置/示例插件，分为**进程内 RuntimePlugin / 门控插件**（无需额外安装，直接在 `config.toml` 中通过 `enabled_plugins` / `disabled_plugins` 控制）与**需要编译/安装的二进制扩展插件**：

### 1. 开箱即用 / 门控插件（直接在 `config.toml` 控制）

| 插件 ID | 默认状态 | 能力说明 | 配置段 |
|---|---|---|---|
| `model-routing` | **默认开启** | 进程内 RuntimePlugin：启发式分级路由、`effort` 映射、`fallbacks` 降级、配额冷却与 `models.dev` 刷新（支持热重载） | `[plugins.config.model-routing]` |
| `background-watch` | **默认开启** | 进程内 RuntimePlugin：`background_wait`/`background_kill` 工具、防轮询 hook 与空闲自动唤醒（支持热重载） | `[plugins.config.background-watch]` |
| `smart-switch` | **默认开启** | 对声明 `[quota]` 的凭据周期轮询厂商余额/配额 API，提前冷却与充值恢复 | `[[model_group.credentials]]` |
| `web-search` | **默认开启** | 注册 `web_search`（Brave Search API）工具；禁用后工具不进注册表 | `[web_search]` |
| `notebook` | **默认开启** | 注册 `notebook_edit` Jupyter `.ipynb` 单元格编辑工具 | — |
| `tool-defer` | **默认关闭** | 开启后注册 `deferred_call`，对大量 MCP 工具进行按需延迟加载，节省 prompt schema token | `[plugins].enabled_plugins` |
| `goal-queue` | **默认关闭** | 注册 `goal` / `queue` 工具并启动 FIFO 持久任务队列调度 driver | `[plugins].enabled_plugins` |
| `verify-hooks` | **默认关闭** | 等价于启用 `verification` 与 `test_runner` 两个校验内置 hook | `[plugins].enabled_plugins` |
| `lsp` | 随 `[lsp_servers]` | LSP 集成总开关；加入 `disabled_plugins` 后整体关闭 LSP 工具与服务启动 | `[lsp_servers]` |

启用或禁用示例（编辑 `~/.zhuye/config.toml`）：

```toml
[plugins]
enabled_plugins = ["goal-queue@inline", "tool-defer@inline"]
disabled_plugins = ["web-search"]   # 禁用默认开启的门控插件
```

### 2. 仓库自带外部扩展插件（需安装与启用）

在 `zhuye-agent/plugins/` 下还包含以下全能力插件（部分包含原生二进制，安装前需先跑对应构建脚本）：

- `plugin-demo`（ID：`demo@inline`）：六类插件能力（commands / agents / skills / hooks / mcp_servers / wasm_tools）完整样例。
- `computer-use`（`computer-use@inline`）：桌面截屏与键鼠控制（macOS 需授予屏幕录制与辅助功能权限）。
- `browser`（`browser@inline`）：受控浏览器自动化 MCP 工具面。
- `git-tools`（`git-tools@inline`）：分支/PR 摘要、Diff 统计、Checkpoint 与 Stop 自动快照。
- `shell`（`shell@inline`）：常驻后台 shell 会话池（适合 REPL / dev server）。
- `kms`（`kms@inline`）：本地 Markdown 多 Wiki 知识库检索与洞见固化。

---

## 9.2 管理外部插件与热重载

### 插件存储结构

```text
~/.zhuye/
├── config.toml                     # [plugins].enabled_plugins 为权威启用表
└── plugins/
    ├── installed_plugins.json      # 安装登记表（id → scope / version / install_path）
    ├── marketplaces.json           # 已注册的插件市场
    └── cache/<marketplace>/<plugin>/<version>/
```

### 安装、启用与查看

- **查看已装插件**：在 TUI 中输入 `/plugin`（或 `/plugins`）即可打开 `Installed Plugins` 浮层，查看全部已安装插件及其启用状态。
- **安装 / 市场管理**：插件的 `install` / `enable` / `disable` / `marketplace` CLI 管理命令位于核心引擎二进制 `zhuye plugin ...`（详见 `zhuye-agent/docs/plugins.md`）；安装后也可直接编辑 `~/.zhuye/config.toml` 的 `[plugins].enabled_plugins` 与 `[plugins.config.<name>]`。
- **热重载行为**：
  - 修改 `config.toml` 中的 `[plugins]` 或 `[plugins.config.<name>]` 时，运行中的 TUI 会自动热重载外部插件、`model-routing`、`background-watch` 及插件提供的 slash 命令（并立即刷新 `/` 弹窗列表）。
  - 纯工具门控型插件（`web-search`、`notebook`、`goal-queue`、`verify-hooks`、`lsp`、`smart-switch`、`tool-defer`）的启停在启动期装配，修改后需重启 TUI 生效。

---

## 9.3 MCP（Model Context Protocol）客户端集成

ZhuYe-CLI 内置完整 MCP 客户端，支持 `stdio`、`http`（`streamable-http`）与 `sse` 三种传输，支持工具热同步、MCP 资源与 Prompt 模板工具，以及客户端侧 OAuth 认证。

### 配置示例（`~/.zhuye/config.toml`）

#### 1. Stdio 本地子进程型 MCP Server

```toml
[mcp_servers.filesystem]
type = "stdio"                      # 缺省默认 stdio
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/path/to/workspace"]
env = { NODE_ENV = "production" }   # 仅放行显式声明的环境变量，隔离宿主密钥
timeout_ms = 30000
always_load = true                  # 配合 tool-defer 使用时强制常驻加载
```

#### 2. Streamable HTTP / SSE 远程 MCP Server（含 OAuth）

```toml
[mcp_servers.remote-api]
type = "http"                       # 可选: stdio | http (streamable-http) | sse
url = "https://mcp.example.com/mcp"
headers = { "X-Custom" = "value" }
timeout_ms = 30000

[mcp_servers.remote-api.oauth]
token_env = "MY_MCP_TOKEN"          # 推荐：从环境变量读取 Bearer Token（避免明文落盘）
# 或使用 client_credentials / refresh_token：
# grant_type = "client_credentials"
# client_id = "..."
# client_secret = "..."
# token_url = "https://auth.example.com/oauth/token"  # 省略时按受保护资源元数据自动发现
```

### 运行时能力与行为

- **工具命名与安全下限**：MCP 暴露的工具自动注册为 `mcp__<server>__<tool>`，并强制应用 `Prompt` 安全审批下限与 Prompt Injection 扫描（发现恶意描述会直接拒绝注册）。
- **内置 MCP 资源与 Prompts 工具**：引擎自动注册 `ListMcpResourcesTool`、`ReadMcpResourceTool`、`ListMcpPromptsTool`、`GetMcpPromptTool`，Agent 可直接读取 MCP server 提供的资源与 Prompt。
- **动态热同步与配置热重载**：
  - 当服务端发出 `notifications/tools/list_changed` 时，TUI 实时反注册下线工具并挂载新增工具。
  - 修改 `config.toml` 中的 `[mcp_servers]` 会触发实时重连与工具同步。
- **查看配置**：在 TUI 中输入 `/mcp` 查看已配置的 MCP server 列表。
- **已知限制（MCP Elicitation）**：若某个 MCP server 发起 `elicitation/create` 交互式表单请求，当前 TUI 尚无对应表单 UI，会按 fail-closed 立即回执 `cancel` 并在对话流打印 Notice 告知请求来源，避免服务端无限等待超时。

---

## 9.4 LSP（Language Server Protocol）集成

通过配置语言服务器，让 Agent 在编辑代码时实时获取编译类型错误与诊断信息：

### 配置示例（`~/.zhuye/config.toml`）

```toml
[lsp_servers.rust]
command = "rust-analyzer"
args = []
file_patterns = [
  { glob = "**/*.rs", language_id = "rust" }
]
# root_uri = "file:///path/to/project"
# timeout_ms = 10000

[lsp_servers.typescript]
command = "typescript-language-server"
args = ["--stdio"]
file_patterns = [
  { glob = "**/*.ts", language_id = "typescript" },
  { glob = "**/*.tsx", language_id = "typescriptreact" }
]
```

### 使用与状态检查

- **自动启动与诊断收集**：TUI 启动时自动拉起匹配的 LSP server（失败仅记录警告，不阻塞启动），并持续缓存服务端推送的 `publishDiagnostics`。
- **固定文件句柄安全读取**：同步文档内容给 LSP 时通过固定文件句柄读取，拒绝符号链接越界。
- **TUI 查看诊断**：输入 `/lsp` 查看已连接的 LSP server、缓存文档数与当前诊断条目总数。
- **粗粒度禁用**：在 `[plugins].disabled_plugins` 中加入 `"lsp"` 可一键整体禁用所有 `[lsp_servers]` 启动而不必删除配置。
