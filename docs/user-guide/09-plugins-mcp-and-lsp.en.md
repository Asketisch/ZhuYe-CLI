# Chapter 9: Plugins, MCP & LSP Integration

<p align="center">  <a href="09-plugins-mcp-and-lsp.md">中文</a> · <b>English</b>  </p>

> This chapter covers all 13 bundled and gated plugins, external plugin management and hot reload, MCP (Model Context Protocol) client setup with OAuth and live tool syncing, and LSP diagnostics integration.

---

## 9.1 Bundled & Gated Plugins

### In-Process / Gated Plugins (Controlled via `config.toml`)

| Plugin ID | Default | Capabilities | Config Section |
|---|---|---|---|
| `model-routing` | **Enabled** | In-process `RuntimePlugin`: heuristic `TierRouter`, `effort` routing, `fallbacks`, quota cooldowns, `models.dev` refresh (hot-reloadable) | `[plugins.config.model-routing]` |
| `background-watch` | **Enabled** | In-process `RuntimePlugin`: `background_wait`/`background_kill`, anti-polling hook, auto-wake on idle (hot-reloadable) | `[plugins.config.background-watch]` |
| `smart-switch` | **Enabled** | Polls provider balance/quota APIs for credentials with `[quota]` | `[[model_group.credentials]]` |
| `web-search` | **Enabled** | Registers `web_search` (Brave Search API); disabling omits it from `ToolRegistry` | `[web_search]` |
| `notebook` | **Enabled** | Registers `notebook_edit` for Jupyter `.ipynb` cells | — |
| `tool-defer` | **Disabled** | Registers `deferred_call` for on-demand MCP tool expansion | `[plugins].enabled_plugins` |
| `goal-queue` | **Disabled** | Registers `goal` and `queue` tools with persistent FIFO queue driver | `[plugins].enabled_plugins` |
| `verify-hooks` | **Disabled** | Enables `verification` and `test_runner` built-in hooks | `[plugins].enabled_plugins` |
| `lsp` | Follows `[lsp_servers]` | Coarse disable gate for LSP integration when added to `disabled_plugins` | `[lsp_servers]` |

```toml
[plugins]
enabled_plugins = ["goal-queue@inline", "tool-defer@inline"]
disabled_plugins = ["web-search"]
```

### External Built-in Plugins (`zhuye-agent/plugins/`)

`plugin-demo` (`demo@inline`), `computer-use`, `browser`, `git-tools`, `shell`, and `kms` (binary-backed plugins must be built first before enabling).

---

## 9.2 External Plugin Management & Hot Reload

- Inspect installed plugins in the TUI with `/plugin` (or `/plugins`).
- Install/enable/marketplace CLI commands live in the core `zhuye plugin ...` binary (or edit `[plugins]` directly in `~/.zhuye/config.toml`).
- **Hot Reload**: Editing `[plugins]` or `[plugins.config.<name>]` reloads disk plugins, `model-routing`, `background-watch`, and plugin slash commands live. Pure gated plugins (`web-search`, `notebook`, `goal-queue`, `verify-hooks`, `lsp`, `smart-switch`, `tool-defer`) require restarting the TUI to change.

---

## 9.3 MCP Client Integration

ZhuYe-CLI includes a full MCP client supporting `stdio`, `http` (`streamable-http`), and `sse` transports:

```toml
[mcp_servers.filesystem]
type = "stdio"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/path/to/workspace"]
env = { NODE_ENV = "production" }
timeout_ms = 30000
always_load = true

[mcp_servers.remote-api]
type = "http"
url = "https://mcp.example.com/mcp"

[mcp_servers.remote-api.oauth]
token_env = "MY_MCP_TOKEN"          # Or client_credentials / refresh_token
```

- **Tool Naming & Guards**: Tools register as `mcp__<server>__<tool>` with a minimum `Prompt` permission floor and prompt-injection definition scanning.
- **Built-in MCP Resource & Prompt Tools**: `ListMcpResourcesTool`, `ReadMcpResourceTool`, `ListMcpPromptsTool`, `GetMcpPromptTool`.
- **Live Sync**: Supports `notifications/tools/list_changed` and `[mcp_servers]` hot reload. Run `/mcp` in TUI to list configured servers.
- **Limitation (`McpElicitation`)**: Because the TUI does not yet render interactive MCP elicitation forms, `elicitation/create` requests immediately fail closed with `cancel` and display a Notice.

---

## 9.4 LSP Integration

```toml
[lsp_servers.rust]
command = "rust-analyzer"
args = []
file_patterns = [
  { glob = "**/*.rs", language_id = "rust" }
]
```

- Starts configured language servers at boot without blocking startup and caches `publishDiagnostics`.
- Run `/lsp` in TUI to inspect connected servers, cached documents, and diagnostic counts.
- Add `"lsp"` to `[plugins].disabled_plugins` to disable all LSP startup without deleting `[lsp_servers]`.
