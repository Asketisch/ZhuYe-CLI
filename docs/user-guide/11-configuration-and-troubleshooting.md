# 第 11 章：全量配置速查、环境变量、热重载与排障

<p align="center">  <b>中文</b> · <a href="11-configuration-and-troubleshooting.en.md">English</a>  </p>

> 本章汇集 `~/.zhuye/config.toml` 全节完整配置模板、热重载实时生效与需重启的边界表、所有环境变量速查表，以及高频问题排障手册。

---

## 11.1 `~/.zhuye/config.toml` 全量配置参考模板

> 所有字段均为可选；未知 TOML 键会被忽略不报错。但若发生 TOML **语法错误**，TUI 启动时会在终端打印显式告警 `⚠ 警告: ... 解析失败`，并回退到默认配置继续启动。

```toml
config_version = 2

[active]
group = "anthropic"                 # 活跃模型组 id
# credential = "primary"            # 可选：钉选该组内某条凭据 label
# max_iterations = 50               # 单回合最大工具迭代步数
tools = []                          # 非空时作为工具白名单求交
disallowed_tools = []               # 工具黑名单求并
bundled_skills = false              # 是否启用内置 15 个编码向技能包（默认 false）
agents_md = true                    # 是否首轮注入 AGENTS.md（默认 true）
persona = true                      # 是否注入 persona.toml 与 active 偏好（默认 true）

[[model_group]]
id = "anthropic"
label = "Claude Official"
endpoint = "anthropic"              # openai | anthropic | ollama | google
api_key = "sk-ant-..."
base_url = "https://api.anthropic.com"
model = "claude-sonnet-4-5"         # 可填 "free" 启用动态免费模型发现
# responses_api = false             # 仅 openai 端点：true 时走 /v1/responses
# temperature = 0.3
# max_tokens = 8192
timeout_secs = 300
# keep_alive_secs = 600             # 仅 ollama
# num_ctx = 32768                   # 仅 ollama
# num_gpu = 99                      # 仅 ollama

[[model_group.credentials]]
label = "primary"
api_key = "sk-ant-..."
weight = 1
cooldown_override_secs = 60
[model_group.credentials.quota]
window_secs = 18000
max_tokens = 1000000
# check_via = "kimi"                # kimi/zhipu/minimax/zenmux 或 9 家钱包源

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
enabled_plugins = []                # 如 ["goal-queue@inline"]
disabled_plugins = []               # 如 ["web-search", "model-routing"]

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
# trigger_tokens = 90000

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
mode = "observe"                    # observe | enforce | off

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

## 11.2 配置热重载生效矩阵

保存 `~/.zhuye/config.toml` 后，`ConfigWatcher` 会自动触发热重载并在 TUI 推送 `🔄 配置已重载 · 变更段: ...` 通知。注意不同配置段的生效时机：

| 配置段 | 热重载行为 |
|---|---|
| `[[model_group]]`、`[active]`（group/model/max_iterations）、`[model]`、`[context_windows]`、`[model_discovery]` | **即时重建** `ModelRegistry` 池、更新当前/子代理默认模型、刷新上下文窗口覆盖表与缓存代际 |
| `prompts`、`[compact]`、`[token_budget]`、`[subagent_models]`、`[cache_warming]`、`[coordinator]` | **即时生效**（`cache_warming` 关闭时立刻取消在飞保温任务） |
| `[plugins]`（外部插件 & `model-routing` / `background-watch`）与 `[plugins.config.*]` | **即时重载**插件并重扫自定义 slash 命令目录、刷新 `/` 弹窗列表 |
| `[mcp_servers]` | **即时重连**并同步增删 MCP 工具（若配置校验失败则保留旧连接并告警） |
| `[hooks]`（`enabled` / `disabled` 开关） | **即时切换** HookEngine 启用状态 |
| 门控纯工具插件开关（`web-search` / `notebook` / `goal-queue` / `verify-hooks` / `lsp` / `smart-switch` / `tool-defer`） | **需重启 TUI**（注册门控在 bootstrap 期完成） |
| `[sandbox]`、`[telemetry]`、`[analytics]`、`[active].tools` / `disallowed_tools` / `agents_md` / `persona` | **需重启 TUI / 下个新进程生效** |

---

## 11.3 环境变量大全

| 环境变量 | 说明 |
|---|---|
| `ZHUYE_HOME` | 覆盖默认数据目录 `~/.zhuye` |
| `ZHUYE_MODEL` | 覆盖当前模型 spec；设为 `mock/mock-1` 启动离线零网络模式 |
| `ZHUYE_PROVIDER` | 显式覆盖活跃模型组 ID |
| `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` | 同名模型组 `openai` / `anthropic` 的凭据兜底 |
| `GEMINI_API_KEY` / `GOOGLE_API_KEY` | 同名模型组 `google` 的凭据兜底（前者优先） |
| `OLLAMA_HOST` / `OLLAMA_API_KEY` | 同名模型组 `ollama` 的地址与凭据兜底 |
| `BRAVE_API_KEY` | `web_search` 工具的 API Key（优先或配合 `[web_search].api_key`） |
| `ZHUYE_CLI_FULLSCREEN` | `=1` 启动全屏备用屏模式（等价 `--fullscreen`） |
| `ZHUYE_CLI_THEME` | 主题：`dark` \| `light` \| `no-color` |
| `NO_COLOR` | 存在即剥离全部终端颜色（优先级高于 `ZHUYE_CLI_THEME`） |
| `ZHUYE_CLI_COLOR_PROBE` | `=0` 禁用启动期终端前景色/背景色探测，`=1` 强制开启 |
| `ZHUYE_TUI_MOUSE` | `1`/`true` 开启鼠标捕获，`0`/`false` 强制关闭（默认关） |
| `ZHUYE_SCREEN_READER` | `1`/`true` 开启读屏无障碍模式（静态文本替代旋转动画与进度块） |
| `ZHUYE_CLI_TOOL_STREAM` | `0` 关闭工具输出流式增量渲染（默认开） |
| `ZHUYE_SANDBOX_OS_LEVEL` | `0` 强制关闭 OS 沙箱，`1` 强制开启（优先于 `[sandbox].os_level`） |
| `ZHUYE_SANDBOX_STRICT_PATHS` | `=1` 在 Linux Landlock 无法保护嵌套敏感路径时拒绝执行 |
| `ZHUYE_PROMPT_GUARD` | `1`/`true` 强制开启、`0`/`false` 强制关闭提示注入守卫（优先于 `[prompt_guard]`） |
| `ZHUYE_MEMORY_BACKEND` | `markdown`（默认）\| `sqlite`（启用 `memory.db` + FTS5 中文检索） |
| `ZHUYE_MEMORY_CONSOLIDATION` | `session` \| `project` \| `user`（Markdown 模式下启用 compact 记忆固化） |
| `ZHUYE_MEMORY_CONSOLIDATE_SECS` | Markdown 后台记忆整理周期（默认 `300` 秒，`0` 禁用） |
| `ZHUYE_AUTO_COMPACT_INPUT_TOKENS` | 绝对输入 token 自动压缩阈值（最高优先级） |
| `ZHUYE_MODELS_DEV_REFRESH` | `=0` 禁用 `models.dev` 24h 后台刷新 |
| `ZHUYE_CRON_TICK_SECS` | Cron 调度器轮询间隔秒数（`1..3600`，默认 `30`） |
| `ZHUYE_AUTOPILOT_TICK_SECS` | Autopilot 调度器轮询间隔秒数（`1..3600`，默认 `30`） |
| `VISUAL` / `EDITOR` | 按 `Ctrl+G` 时调用的外部编辑器 |
| `RUST_LOG` | 日志过滤规则（默认 `warn,zhuye=info`） |

---

## 11.4 常见问题排障（FAQ）

1. **启动报错 `未配置任何可用模型组`**
   - 确认已设置 `ANTHROPIC_API_KEY` / `OPENAI_API_KEY`，或在 `~/.zhuye/config.toml` 中正确定义了 `[[model_group]]` 与 `model` 字段；或临时使用 `ZHUYE_MODEL=mock/mock-1` 验证。
2. **启动提示 `⚠ 警告: ~/.zhuye/config.toml 解析失败`**
   - 说明 `config.toml` 存在 TOML 语法错误，TUI 已回退默认配置以防崩溃。请修复 TOML 语法（如漏写引号、重复表头），保存后会触发热重载或重启生效。
3. **设置 `model = "free"` 启动失败**
   - 检查网络是否连通网关 `/models` 接口、以及 `[model_discovery].enabled` 是否被设为了 `false`。
4. **管道运行报 `stdin/stdout is not a terminal (Device not configured)`**
   - 交互式 TUI 必须运行在真实 TTY 下；脚本化处理请使用 `zhuye-cli session ...` / `traces ...` 等 headless 子命令，或核心 `zhuye exec` / `zhuye serve`。
5. **在回合运行中敲 `/loop stop` 或命令按 Enter 没反应**
   - 当前设计中，**忙碌回合期间按 Enter 提交会被吞掉且保留草稿**。请等 HUD 忙碌 spinner 消失进入空闲窗口后再按 Enter 提交（或先按 `Esc` 中断当前回合）。
6. **按 `Ctrl+Shift+D` 没有打开 Diff，反而退出了 TUI**
   - 绝大多数终端无法区分 `Ctrl+D` 与 `Ctrl+Shift+D`（均发送 `0x04` 字节），会被识别为 `Ctrl+D` 退出。请直接输入 `/diff` 打开 Diff 面板。
7. **插件安装了但在 `/plugin` 或 `/` 命令弹窗里看不到**
   - 检查 `~/.zhuye/config.toml` 的 `[plugins].enabled_plugins` 是否使用的是 `plugin.toml` 中声明的 **`name@marketplace`**（注意是 manifest 的 `name`，不是目录名！）。纯门控插件改动后需重启 TUI。
8. **按 `Ctrl+C` 没立刻退出**
   - 当回合正在忙碌或有 Picker 浮层打开时，首次 `Ctrl+C` 用于中断回合或关闭浮层，防止误丢会话；在 **1.5 秒内连按两次 `Ctrl+C`** 即可强制退出。
