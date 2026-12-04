# Chapter 11: Configuration Reference, Env Vars, Hot Reload & Troubleshooting

<p align="center">  <a href="11-configuration-and-troubleshooting.md">中文</a> · <b>English</b>  </p>

> This chapter provides a complete annotated `~/.zhuye/config.toml` reference template, a hot-reload vs restart matrix, the full environment variables table, and a troubleshooting FAQ.

---

## 11.1 Complete `config.toml` Reference Template

> All sections and fields are optional. Unknown keys are ignored, while TOML syntax errors print `⚠ 警告: ... 解析失败` at startup and fall back to defaults.

```toml
config_version = 2

[active]
group = "anthropic"
# credential = "primary"
# max_iterations = 50
tools = []
disallowed_tools = []
bundled_skills = false
agents_md = true
persona = true

[[model_group]]
id = "anthropic"
label = "Claude Official"
endpoint = "anthropic"              # openai | anthropic | ollama | google
api_key = "sk-ant-..."
base_url = "https://api.anthropic.com"
model = "claude-sonnet-4-5"         # Or "free" for dynamic discovery
# responses_api = false             # openai endpoint only: use /v1/responses
# temperature = 0.3
# max_tokens = 8192
timeout_secs = 300
# keep_alive_secs = 600             # ollama only
# num_ctx = 32768                   # ollama only
# num_gpu = 99                      # ollama only

[[model_group.credentials]]
label = "primary"
api_key = "sk-ant-..."
weight = 1
cooldown_override_secs = 60
[model_group.credentials.quota]
window_secs = 18000
max_tokens = 1000000
# check_via = "kimi"

[model]
context_window = 200000
reasoning_effort = "high"           # low | medium | high | xhigh | max | ultra

[context_windows]
"MiniMax-M3" = 1000000

[model_discovery]
enabled = true
timeout_secs = 20
prefer = "code"
always_free = []
free_id_patterns = []

[routing]
max_attempts = 10

[plugins]
enabled_plugins = []
disabled_plugins = []

[plugins.config.model-routing]
auto_tier = true
hysteresis = 2
fallbacks = ["openai/gpt-4o"]
quota_tracking = true
models_dev_refresh = true

[plugins.config.background-watch]
auto_wake_on_finish = true
include_failed = true
default_wait_timeout_ms = 120000
kill_tool_enabled = true

[subagent_models.openai]
api_key = "sk-..."
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"

[[subagents]]
name = "Explorer"
role = "explorer"
system_prompt = ""
allowed_tools = ["bash", "read", "grep", "glob"]
allowed_skills = []
max_turns = 15

[coordinator]
enabled = false
max_workers = 4

[compact]
trigger_ratio = 0.85

[token_budget]
# session_total_tokens = 500000
# per_turn_input_tokens = 120000

[task_budget]
# total_tokens = 100000
# deadline_seconds = 1800
# subagent_dispatches = 8
# final_answer_tokens = 8000

[cache_warming]
enabled = false
min_expected_savings_usd = 0.05
idle_probability = 0.15
min_context_tokens = 1024
refresh_margin_secs = 10
max_idle_window_secs = 1800
max_turn_window_secs = 3600

[tool_results]
max_inline_bytes = 12000
preview_chars = 2000
persist = true

[tool_journal]
strict = false

[turn_scheduling]
serial = false

[dynamic_context]
enabled = false

[provenance]
mode = "observe"

[sandbox]
os_level = true
writable_dirs = []
allow_network = false

[permissions]
allow = []
deny = []

[prompt_guard]
enabled = true

[sanitize]
enabled = true
marker = "[REDACTED]"
disable_default_patterns = false
pii = "observe"
extra_patterns = []

[hooks]
disabled = []

[ask_user_question]
enabled = true
max_questions = 4
max_options = 4
default_timeout_secs = 900

[goal]
max_turns = 20
verify_timeout_seconds = 120

[web_search]
# api_key = "BSA..."

[telemetry]
enabled = true
redact = true
record_tool_schemas = false
activity = true

[analytics]
enabled = false

[notifications.tui]
enabled = true
on_turn_complete = true
on_approval = true
on_error = true
channels = ["bel"]
```

---

## 11.2 Hot Reload vs Restart Matrix

| Sections Changed | Behavior |
|---|---|
| `[[model_group]]`, `[active]` (`group`/`model`/`max_iterations`), `[model]`, `[context_windows]`, `[model_discovery]` | **Live reload**: rebuilds `ModelRegistry` when needed, swaps active/subagent default models, updates window overrides & cache generation |
| `prompts`, `[compact]`, `[token_budget]`, `[subagent_models]`, `[cache_warming]`, `[coordinator]` | **Live reload** immediately |
| `[plugins]` (external, `model-routing`, `background-watch`), `[plugins.config.*]` | **Live reload** + rescans custom slash commands |
| `[mcp_servers]` | **Live reconnect** & tool sync (keeps old servers on invalid config) |
| `[hooks]` (`enabled` / `disabled`) | **Live toggle** on `HookEngine` |
| Pure gated plugins (`web-search`, `notebook`, `goal-queue`, `verify-hooks`, `lsp`, `smart-switch`, `tool-defer`) | **Requires TUI restart** |
| `[sandbox]`, `[telemetry]`, `[analytics]`, `[active].tools` / `disallowed_tools` / `agents_md` / `persona` | **Requires TUI restart** |

---

## 11.3 Environment Variables Reference

| Variable | Purpose |
|---|---|
| `ZHUYE_HOME` | Relocates `~/.zhuye` data directory |
| `ZHUYE_MODEL` | Overrides model spec (`mock/mock-1` for offline mode) |
| `ZHUYE_PROVIDER` | Overrides active model group ID |
| `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` | Fallback credentials for `openai` / `anthropic` groups |
| `GEMINI_API_KEY` / `GOOGLE_API_KEY` | Fallback credentials for `google` group (`GEMINI_API_KEY` preferred) |
| `OLLAMA_HOST` / `OLLAMA_API_KEY` | Fallback host/key for `ollama` group |
| `BRAVE_API_KEY` | API key for `web_search` |
| `ZHUYE_CLI_FULLSCREEN` | `=1` enables alternate-screen fullscreen mode |
| `ZHUYE_CLI_THEME` | Theme (`dark` \| `light` \| `no-color`) |
| `NO_COLOR` | Any value disables all colors (overrides `ZHUYE_CLI_THEME`) |
| `ZHUYE_CLI_COLOR_PROBE` | `=0` disables startup terminal color probe |
| `ZHUYE_TUI_MOUSE` | `1`/`true` enables opt-in mouse capture |
| `ZHUYE_SCREEN_READER` | `1`/`true` enables screen-reader friendly output |
| `ZHUYE_CLI_TOOL_STREAM` | `=0` disables incremental tool output streaming |
| `ZHUYE_SANDBOX_OS_LEVEL` | `0` disables OS sandbox; `1` forces it on |
| `ZHUYE_SANDBOX_STRICT_PATHS` | `=1` fails closed on Linux if nested paths cannot be protected |
| `ZHUYE_PROMPT_GUARD` | `1`/`0` force-enables or disables prompt injection guard |
| `ZHUYE_MEMORY_BACKEND` | `markdown` (default) \| `sqlite` |
| `ZHUYE_MEMORY_CONSOLIDATION` | `session` \| `project` \| `user` |
| `ZHUYE_MEMORY_CONSOLIDATE_SECS` | Markdown memory consolidation interval (default `300`, `0` disables) |
| `ZHUYE_AUTO_COMPACT_INPUT_TOKENS` | Highest-priority compaction token threshold override |
| `ZHUYE_MODELS_DEV_REFRESH` | `=0` disables background `models.dev` refresh |
| `ZHUYE_CRON_TICK_SECS` | Cron tick interval (`1..3600`, default `30`) |
| `ZHUYE_AUTOPILOT_TICK_SECS` | Autopilot tick interval (`1..3600`, default `30`) |
| `VISUAL` / `EDITOR` | External editor launched by `Ctrl+G` |
| `RUST_LOG` | Logging filter (default `warn,zhuye=info`) |

---

## 11.4 Troubleshooting FAQ

1. **Error: `未配置任何可用模型组`** — Set `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`, configure `[[model_group]]` in `~/.zhuye/config.toml`, or run with `ZHUYE_MODEL=mock/mock-1`.
2. **Startup warning: `config.toml 解析失败`** — Fix TOML syntax errors in `~/.zhuye/config.toml`; TUI fell back to default config so it would not crash.
3. **`model = "free"` fails on startup** — Verify gateway `/models` connectivity and ensure `[model_discovery].enabled` is not `false`.
4. **Error: `stdin/stdout is not a terminal`** — Interactive TUI requires a real TTY; use headless `zhuye-cli` subcommands for scripts/pipes.
5. **Pressing `Enter` during a busy turn does nothing** — Submissions are ignored while busy (draft preserved); wait for the spinner to stop or press `Esc` to interrupt first.
6. **`Ctrl+Shift+D` exits instead of opening Diff** — Most terminals send `0x04` identically to `Ctrl+D`. Use `/diff` instead.
7. **Installed plugin missing from `/plugin` or `/`** — Ensure `[plugins].enabled_plugins` uses the manifest's `name@marketplace`, not the directory name. Restart TUI for pure gated plugins.
8. **`Ctrl+C` did not exit immediately** — While busy or inside a picker, the first `Ctrl+C` interrupts/closes; press `Ctrl+C` twice within 1.5 seconds to force exit.
