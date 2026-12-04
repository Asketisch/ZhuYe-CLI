# 第 4 章：模型接入、智能路由、配额与缓存优化

<p align="center">  <b>中文</b> · <a href="04-models-routing-and-quotas.en.md">English</a>  </p>

> 本章全面讲解 ZhuYe-CLI 的模型接入体系（`[[model_group]]`）、免费模型动态发现、多凭据加权轮换、`model-routing` v2 分级路由与降级、`smart-switch` 余额/配额主动监控、上下文窗口与自动压缩策略，以及 Prompt Cache 保温与任务树预算控制。

---

## 4.1 模型组（`[[model_group]]`）：唯一的模型接入单元

自配置格式 v2 起，`[[model_group]]` 是唯一的模型接入单元。每个模型组同时定义了**协议线格式（`endpoint`）**、**凭据池名称（`id`）**与默认参数。模型 spec 的写法固定为 `<group_id>/<model_name>`。

### 支持的四类协议端点

| `endpoint` | 适用厂商 / 服务 | 特有字段与认证说明 |
|---|---|---|
| `"openai"` | OpenAI 官方及所有 OpenAI 兼容网关（OpenRouter、DeepSeek、Kimi、智谱、SiliconFlow、vLLM、LM Studio 等） | 支持 `responses_api = true` 切换至 `/v1/responses`；`api_key = ""` 表示免 Key 本地/免费端点 |
| `"anthropic"` | Anthropic Claude 官方及兼容中转 | 支持免 Key 本地网关（需显式配置 `base_url`） |
| `"ollama"` | 本地 Ollama 推理服务 | 专属字段：`keep_alive_secs`、`num_ctx`、`num_gpu` |
| `"google"` | Google AI（Gemini `streamGenerateContent`） | 官方端点用 `x-goog-api-key`，第三方兼容网关（显式 `base_url`）用 Bearer |

### 完整模型组示例

```toml
[active]
group = "anthropic"                 # 当前活跃模型组 id
# credential = "primary"            # 可选：钉住组内某条凭据 label；不写则全池加权轮换

[[model_group]]
id = "anthropic"                    # 必填，不能含 '/' '[' ']'，不能叫 "mock"
label = "Claude Official"           # 展示名，缺省回退 id
endpoint = "anthropic"
api_key = "sk-ant-..."
base_url = "https://api.anthropic.com"
model = "claude-sonnet-4-5"
temperature = 0.3
max_tokens = 8192
timeout_secs = 300                  # 建连 + 读空闲超时（非整请求总时长，长流不断开）

[[model_group]]
id = "local-ollama"
endpoint = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen3:32b"
keep_alive_secs = 600
num_ctx = 32768
num_gpu = 99
```

### 活跃组解析优先级

启动时按以下顺序解析默认模型组（与模型 spec）：

1. 环境变量 `ZHUYE_PROVIDER`（显式覆盖）
2. 环境变量 `ZHUYE_MODEL` 为 `mock` 或 `mock/...`（离线 mock 特判）
3. `config.toml` 的 `[active].group`
4. `ZHUYE_MODEL` 前缀（仅当该前缀匹配已声明的组 `id` 时剥离；如模型本身带斜杠 `spark-2/qwen` 且 `spark-2` 不是组 id，则保留原样）
5. 第一个带有效凭据的模型组

> **v1 → v2 自动迁移**：如果你仍有旧版 `[anthropic]` / `[openai]` / `[ollama]` 或 `[subagent_providers]` 配置，引擎加载时会自动无损迁移为 `[[model_group]]` 与 `[subagent_models]`，写回时仅输出 v2 格式。

---

## 4.2 免费模型动态发现（`model = "free"`）

部分聚合网关的免费模型池经常变动。将模型组的 `model` 设为 `"free"` 后，ZhuYe-CLI 会在启动或运行 `/model` 时自动拉取 `/models` 接口挑选可用免费模型：

```toml
[[model_group]]
id = "kilo"
endpoint = "openai"
api_key = ""                                    # 免 Key 网关可留空
base_url = "https://api.kilo.ai/api/gateway"
model = "free"

[model_discovery]
enabled = true                                  # 设为 false 时 model="free" 会直接报错，不模糊兜底
timeout_secs = 20                               # 拉取 /models 超时时间
prefer = "code"                                 # 偏好：优先挑选 id 含该子串的免费模型（无匹配时回落任意免费）
always_free = ["union-alpha", "big-pickle"]     # 显式免费白名单（留空用内置默认）
free_id_patterns = ["-free", ":free", "/free"]  # 免费模型 id 匹配模式（留空用内置默认）
```

同时，内置的 `model-routing` 插件默认每 24 小时在后台刷新一次 `models.dev` 社区模型能力目录（离线 mock 或设 `ZHUYE_MODELS_DEV_REFRESH=0` 时自动跳过）。

---

## 4.3 多凭据池与钉选（Failover & Pinning）

在同一个模型组下可以通过 `[[model_group.credentials]]` 配置多把 API Key，支持权重分配、独立冷却时间与额度跟踪：

```toml
[[model_group]]
id = "deepseek"
endpoint = "openai"
base_url = "https://api.deepseek.com/v1"
model = "deepseek-chat"

[[model_group.credentials]]
label = "key-main"
api_key = "sk-main-..."
weight = 3                          # 加权轮询权重（默认 1）
cooldown_override_secs = 60         # 该凭据触发限流/故障时的冷却秒数

[[model_group.credentials]]
label = "key-backup"
api_key = "sk-backup-..."
weight = 1
```

- **默认全池加权轮换**：同组内多条凭据按 `weight` 分配，某条遇到 HTTP 429 / 402 / 5xx 失败后自动进入冷却并切换至备用凭据，同时在 TUI 展示 `↻ 路由切换` Notice。
- **钉选特定凭据**：设置 `[active].credential = "key-main"` 后，只要 `key-main` 健康就始终优先使用它，仅在它冷却时才 failover 到 `key-backup`。

---

## 4.4 `model-routing` v2：分级路由与跨模型降级

`model-routing` 是默认启用的进程内 `RuntimePlugin`，支持配置热重载，提供三大核心能力：

1. **启发式分级与迟滞防抖（`TierRouter`）**：根据输入复杂度、工具需求与连续失败在 `cheap` / `standard` / `flagship` 间自动升降档；`hysteresis = 2`（默认）防止频繁切模破坏 Prompt Cache。
2. **思考强度分级路由（`complexity`）**：将 `/effort`（`low` / `medium` / `high` / `xhigh` / `max` / `ultra`）映射到不同模型——简单任务自动用快/便宜模型，复杂任务自动切旗舰模型。
3. **跨模型降级链（`fallbacks`）**：当主模型所有凭据耗尽或全部冷却时，依次降级到备选模型，并在界面显示 `↘ 模型降级` 提示。

### 配置示例

推荐使用 `[plugins.config.model-routing]`（兼容并优先覆盖存量 `[routing.main]`）：

```toml
[plugins.config.model-routing]
auto_tier = true
hysteresis = 2
fallbacks = ["anthropic/claude-sonnet-4-5", "openai/gpt-4o"]
quota_tracking = true
models_dev_refresh = true

[plugins.config.model-routing.tiers]
cheap = "openai/gpt-4o-mini"
standard = "openai/gpt-4o"
flagship = "anthropic/claude-opus-4"

[plugins.config.model-routing.complexity]
low = "openai/gpt-4o-mini"
high = "anthropic/claude-opus-4"

[routing]
max_attempts = 10                   # 单次模型调用总尝试上限（默认 10：1 次初始 + 9 次重试）
```

> **提示**：如果你希望完全关闭自动分级和降级，回归纯粹单模型直连，只需在 `config.toml` 添加 `[plugins] disabled_plugins = ["model-routing"]`（支持热重载，立即生效）。切换模型会导致 provider 的 Prompt Cache 失效，高频档位建议固定同一模型。

---

## 4.5 `smart-switch`：配额与 9 家钱包余额主动监控

`smart-switch` 是默认启用的门控插件。当你在 `[[model_group.credentials]]` 中声明 `[quota]` 后，它会在后台周期性（默认 5 分钟）主动轮询厂商配额或钱包余额接口：

- **提前冷却**：检测到余额 `<= 0` 或窗口耗尽时，不等请求失败就提前将该凭据标记为 `QuotaExhausted` 冷却，池内备用凭据或 fallback 立即接管。
- **充值自动恢复**：检测到充值或窗口重置后自动解除冷却，恢复轮换。
- **HTTP 402 实时故障转移**：即使在请求期间遇到 HTTP 402 余额不足，也会立即触发冷却与降级链。
- **组耗尽告警**：当某个模型组全部凭据冷却时，触发 `GroupDrained` 告警并推送恢复重告警事件。

### 支持的 `check_via` 数据源

| 类别 | `check_via` 取值 | 配置说明 |
|---|---|---|
| **套餐时间窗口类** | `"kimi"`、`"zhipu"`、`"minimax"`、`"zenmux"` | 填写实际 `window_secs`（如 `18000` 表示 5 小时）与 `max_tokens` |
| **钱包余额类（9 家）** | `"deepseek"`、`"moonshot"`、`"siliconflow"`、`"stepfun"`、`"openrouter"`、`"novita"`、`"zhipu_balance"`、`"aihubmix"`、`"newapi"` | 填 `window_secs = 86400`、`max_tokens = 0`（判定走余额接口，TUI 提示将省略 `0/0 tokens` 分数而直接提示余额不足） |

```toml
[[model_group.credentials]]
label = "ds-wallet"
api_key = "sk-..."
[model_group.credentials.quota]
window_secs = 86400
max_tokens = 0
check_via = "deepseek"
```

查看当前路由与智能切换状态可执行 `/status`，其中 `routing:` 行会显示 `model-routing=on · smart-switch=on · coordinator=off`。

---

## 4.6 上下文窗口、自动压缩与缓存保温

### 上下文窗口配置

对私有部署或新发布的模型，可通过 `[model]` 与 `[context_windows]` 告知引擎准确的上下文上限（否则按内置表或 128K 兜底）：

```toml
[model]
context_window = 200000             # 活跃模型的默认窗口大小
reasoning_effort = "high"           # 会话初始思考强度（low/medium/high/max/ultra）

[context_windows]
"MiniMax-M3" = 1000000              # 按模型名精确或单向前缀匹配（大小写不敏感）
"qwen36-1m" = 1000000
```

### 自动压缩（Compaction）

当输入 token 达到上下文阈值时，引擎自动触发逐级压缩（先本地裁剪，必要时调用摘要模型重写，随后恢复活跃文件上下文，连续快速填满 3 次时触发 `compact_rapid_refill` 熔断）：

```toml
[compact]
trigger_ratio = 0.85                # 默认占上下文窗口 85% 触发（留 15% 给输出）
# trigger_tokens = 90000            # 可选：显式绝对 token 阈值（高于 trigger_ratio）
```

也可通过环境变量 `ZHUYE_AUTO_COMPACT_INPUT_TOKENS` 以最高优先级覆盖触发阈值，或在会话中随时输入 `/compact [focus]` 手动触发。

### Prompt Cache 保温（`[cache_warming]`，Opt-in）

如果你在交互期间需要阅读输出、手动跑测试，往往超过 provider 的缓存 TTL（如 5 分钟）导致下次输入重新冷缓存计费。开启 `[cache_warming]` 后，引擎会在期望收益为正时发送一条 `max_tokens=1` 的廉价重放请求刷新缓存 TTL：

```toml
[cache_warming]
enabled = true                      # 默认关闭（自发消费行为，必须显式开启）
min_expected_savings_usd = 0.05     # 期望节省低于该阈值时不保温
idle_probability = 0.15
ttl_secs = 300                      # 缓存 TTL 覆盖（缺省自动按断点推导）
min_context_tokens = 1024
refresh_margin_secs = 10
max_idle_window_secs = 1800         # 空闲最长保温 30 分钟
max_turn_window_secs = 3600         # 回合内最长保温 60 分钟
```

- **零污染保证**：保温请求不写入 rollout 会话文件、不计入会话预算、不触发 `CacheBreakDetector`。
- **代际自动失效**：执行 `/rewind`、`/compact`、切模型、改 `/effort` 或热重载配置后自动作废旧代际保温任务。

### 动态上下文与预算上限

- **动态上下文尾部更新（`[dynamic_context]`）**：设置 `[dynamic_context] enabled = true` 可把记忆和待办从稳定 system prompt 前缀移出，作为版本化尾部注入，提高前缀缓存命中率。
- **全局与任务树预算**：

```toml
[token_budget]
session_total_tokens = 500000       # 整会话 token 总上限
per_turn_input_tokens = 120000      # 单轮输入 token 上限

[task_budget]
total_tokens = 100000               # 单个根任务及其全部子代理共享的估算上限
deadline_seconds = 1800             # 根任务超时时间（秒）
subagent_dispatches = 8             # 整个任务树允许成功派发的子代理总数
final_answer_tokens = 8000          # 为最终答复预留的额度
```
