# Chapter 4: Models, Smart Routing, Quotas & Cache Optimization

<p align="center">  <a href="04-models-routing-and-quotas.md">中文</a> · <b>English</b>  </p>

> This chapter covers model integration via `[[model_group]]`, dynamic free-model discovery, multi-credential pools, `model-routing` v2 tier routing and fallbacks, `smart-switch` quota and wallet balance polling, context compaction, and prompt-cache warming.

---

## 4.1 Model Groups (`[[model_group]]`)

Since config v2, `[[model_group]]` is the single unit for model integration. Each group defines an endpoint wire format (`endpoint`), a credential pool name (`id`), and defaults. A model spec always takes the form `<group_id>/<model_name>`.

### Supported Endpoint Protocols

| `endpoint` | Target Providers / Gateways | Notes |
|---|---|---|
| `"openai"` | OpenAI official & compatible gateways (OpenRouter, DeepSeek, Kimi, Zhipu, SiliconFlow, vLLM, LM Studio, etc.) | Set `responses_api = true` for `/v1/responses`; `api_key = ""` omits auth header for keyless gateways |
| `"anthropic"` | Anthropic Claude & compatible proxies | Supports keyless local gateways when `base_url` is set |
| `"ollama"` | Local Ollama inference server | Supports `keep_alive_secs`, `num_ctx`, `num_gpu` |
| `"google"` | Google AI (Gemini `streamGenerateContent`) | Official endpoints use `x-goog-api-key`; custom `base_url` uses Bearer |

### Example Configuration

```toml
[active]
group = "anthropic"                 # Active model group ID
# credential = "primary"            # Optional: pin a specific credential label in the pool

[[model_group]]
id = "anthropic"                    # Required; cannot contain '/', '[', ']', or be "mock"
label = "Claude Official"
endpoint = "anthropic"
api_key = "sk-ant-..."
base_url = "https://api.anthropic.com"
model = "claude-sonnet-4-5"
temperature = 0.3
max_tokens = 8192
timeout_secs = 300                  # Connect + read-idle timeout (resets as bytes arrive)

[[model_group]]
id = "local-ollama"
endpoint = "ollama"
base_url = "http://127.0.0.1:11434"
model = "qwen3:32b"
keep_alive_secs = 600
num_ctx = 32768
num_gpu = 99
```

### Active Group Resolution Precedence

1. `ZHUYE_PROVIDER` env var
2. `ZHUYE_MODEL` matching `mock` or `mock/...`
3. `[active].group` in `config.toml`
4. `ZHUYE_MODEL` prefix (only stripped when it matches a declared group `id`)
5. First group with valid credentials

> **Automatic v1 → v2 Migration**: Legacy `[anthropic]`, `[openai]`, `[ollama]`, and `[subagent_providers]` sections are migrated automatically upon load and written back exclusively in v2 format.

---

## 4.2 Dynamic Free Model Discovery (`model = "free"`)

For gateways whose free model catalogs change frequently, set `model = "free"` on a model group to query `/models` and select an available free model at runtime:

```toml
[[model_group]]
id = "kilo"
endpoint = "openai"
api_key = ""
base_url = "https://api.kilo.ai/api/gateway"
model = "free"

[model_discovery]
enabled = true                                  # If false, model="free" fails explicitly
timeout_secs = 20
prefer = "code"                                 # Soft preference for model IDs containing this substring
always_free = ["union-alpha", "big-pickle"]     # Override exact free whitelist
free_id_patterns = ["-free", ":free", "/free"]  # Override substring patterns
```

Additionally, `model-routing` refreshes the `models.dev` capability catalog in the background on a 24-hour TTL (skipped for `mock` or when `ZHUYE_MODELS_DEV_REFRESH=0`).

---

## 4.3 Multi-Credential Pools & Pinning

Define multiple API keys inside a model group with `[[model_group.credentials]]` for weighted round-robin and automatic failover:

```toml
[[model_group]]
id = "deepseek"
endpoint = "openai"
base_url = "https://api.deepseek.com/v1"
model = "deepseek-chat"

[[model_group.credentials]]
label = "key-main"
api_key = "sk-main-..."
weight = 3
cooldown_override_secs = 60

[[model_group.credentials]]
label = "key-backup"
api_key = "sk-backup-..."
weight = 1
```

- **Weighted Round-Robin**: Credentials rotate by `weight`; HTTP 429/402/5xx errors cool down the failing credential and seamlessly switch to another (`↻ 路由切换` notice).
- **Credential Pinning**: Setting `[active].credential = "key-main"` prefers `key-main` whenever healthy and uses other credentials only while it is cooling down.

---

## 4.4 `model-routing` v2: Tier Routing & Fallbacks

Enabled by default as a hot-reloadable in-process `RuntimePlugin`, `model-routing` provides:

1. **Heuristic `TierRouter`**: Automatically shifts between `cheap`, `standard`, and `flagship` based on prompt complexity, tool needs, and consecutive failures (with `hysteresis = 2` by default to protect prompt caches).
2. **Effort-to-Model Complexity Mapping (`complexity`)**: Maps `/effort` levels (`low`..`ultra`) to specific models.
3. **Cross-Model `fallbacks`**: Falls back through alternate model specs when the primary pool is exhausted (`↘ 模型降级` notice).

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
max_attempts = 10                   # Total attempts per model call (1 initial + 9 retries)
```

> **Note**: To disable all automatic model switching and run strictly against a single static model, add `disabled_plugins = ["model-routing"]` under `[plugins]`. Switching models invalidates provider prompt caches, so keep frequent tiers pinned to the same model when cache hit rate matters.

---

## 4.5 `smart-switch`: Quota & Wallet Balance Monitoring

Enabled by default, `smart-switch` periodically polls provider quota/balance endpoints (every 5 minutes by default) for credentials that declare `[quota]`:

- **Preemptive Cooldown**: Marks exhausted credentials (`balance <= 0` or window limit reached) as `QuotaExhausted` before requests fail.
- **Auto Recovery**: Clears cooldown automatically when balance is topped up or a window resets.
- **HTTP 402 Failover**: Immediately triggers cooldown and fallback switching on HTTP 402 balance errors.
- **Group Drained Alerts**: Emits `GroupDrained` alerts when all credentials in a group are cooling down.

Supported `check_via` sources:
- **Token Window Plans**: `"kimi"`, `"zhipu"`, `"minimax"`, `"zenmux"`.
- **Wallet Balance Providers (9)**: `"deepseek"`, `"moonshot"`, `"siliconflow"`, `"stepfun"`, `"openrouter"`, `"novita"`, `"zhipu_balance"`, `"aihubmix"`, `"newapi"` (use `window_secs = 86400`, `max_tokens = 0`).

```toml
[[model_group.credentials]]
label = "ds-wallet"
api_key = "sk-..."
[model_group.credentials.quota]
window_secs = 86400
max_tokens = 0
check_via = "deepseek"
```

Run `/status` to inspect `routing: model-routing=on · smart-switch=on · coordinator=off`.

---

## 4.6 Context Windows, Compaction & Cache Warming

### Context Window Overrides

```toml
[model]
context_window = 200000
reasoning_effort = "high"

[context_windows]
"MiniMax-M3" = 1000000
"qwen36-1m" = 1000000
```

### Automatic Compaction

```toml
[compact]
trigger_ratio = 0.85                # Default: 85% of model context window
# trigger_tokens = 90000            # Optional absolute token threshold override
```

`ZHUYE_AUTO_COMPACT_INPUT_TOKENS` overrides both settings. Compaction escalates from local pruning to LLM summarization, restores active files afterward, and includes a `compact_rapid_refill` circuit breaker (trips after 3 consecutive rapid refills).

### Prompt Cache Warming (`[cache_warming]`, Opt-in)

Keeps provider prompt caches alive across idle pauses via cheap `max_tokens=1` replay requests when expected savings are positive:

```toml
[cache_warming]
enabled = true                      # Disabled by default (opt-in)
min_expected_savings_usd = 0.05
idle_probability = 0.15
ttl_secs = 300
min_context_tokens = 1024
refresh_margin_secs = 10
max_idle_window_secs = 1800
max_turn_window_secs = 3600
```

- **Zero Pollution**: Warming calls never write to rollout files, session token budgets, or `CacheBreakDetector`.
- **Automatic Invalidation**: Automatically cancels on `/rewind`, `/compact`, model/effort changes, or config reloads.

### Dynamic Context & Task Budgets

- **Dynamic Context (`[dynamic_context]`)**: Set `enabled = true` to move memory and todo blocks out of the stable system prefix into versioned tail updates.
- **Session & Task Tree Budgets**:

```toml
[token_budget]
session_total_tokens = 500000
per_turn_input_tokens = 120000

[task_budget]
total_tokens = 100000
deadline_seconds = 1800
subagent_dispatches = 8
final_answer_tokens = 8000
```
