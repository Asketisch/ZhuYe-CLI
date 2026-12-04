# 第 10 章：Headless CLI 子命令、会话管理与可观测性

<p align="center">  <b>中文</b> · <a href="10-headless-cli-sessions-and-telemetry.en.md">English</a>  </p>

> 当携带子命令运行 `zhuye-cli` 时，程序走 **Headless 路径**，执行完毕即退出，不进入 TUI。本章详解全部 6 大顶层子命令（共 18 个二级子命令）、会话 JSONL 持久化与跨天恢复机制，以及 Traces、Activity 审计、OTLP 分析遥测和 TUI 日志体系。

---

## 10.1 `session`：本地会话全生命周期管理

所有会话持久化在 `~/.zhuye/sessions/YYYY/MM/DD/<session_id>.jsonl`（支持轮转副本 `<id>.N.jsonl`），人可读名称保存在 `~/.zhuye/sessions/_names/<id>.name`。`<id>` 均支持完整 UUID 或唯一前缀（如前 8 位）。

### 全部 8 个二级子命令

| 命令 | 参数与旗标 | 用途说明 |
|---|---|---|
| `zhuye-cli session ls` | `[-n \| --limit N]`（默认 20）、`[--model SUBSTR]` | 列出本地会话（6 列：`session_id` / `model` / `started` / `msgs` / `tokens` / `cost`）；子代理会话以 `↳` 前缀标注 |
| `zhuye-cli session show <id>` | `<id>` | 显示会话元数据（Model、Started、子代理显示 `Parent:`）、累计 token/cost、按模型用量表及前 5 条消息正文预览 |
| `zhuye-cli session rm <id>` | `[-y \| --yes]` | 删除指定会话文件（加 `--yes` 跳过确认） |
| `zhuye-cli session fork <id>` | `[--branch NAME]` | 从父会话当前完整历史分叉出新子会话，并打印 `zhuye-cli --resume <child_id>` 恢复指引 |
| `zhuye-cli session rename <id> "<name>"` | `<id>`、`<name>` | 为会话设置人可读名称（原子写入 `_names/<id>.name`） |
| `zhuye-cli session export <id>` | `[-o \| --out FILE]` | 导出完整对话为人类可读 Markdown（带统计信息；省略 `--out` 打印到 stdout；`--out` 使用原子写无 `.tmp` 残留） |
| `zhuye-cli session stats` | `[--workspace PATH]` | 跨会话按模型汇总调用次数与 token 用量及 TOTAL 行，支持按工作区过滤 |
| `zhuye-cli session search <query>` | `[-n \| --limit N]`（默认 50）、`[--json]` | 跨会话大小写不敏感全文检索历史消息，支持 `--json` 按 JSON 行输出供脚本消费 |

### 实用示例

```bash
# 查找上周报错相关的会话并导出成 Markdown 归档
zhuye-cli session search "ConnectionReset" --limit 10
zhuye-cli session show a1b2c3d4
zhuye-cli session export a1b2c3d4 --out ./debug-session.md

# 按项目统计模型 token 消耗
zhuye-cli session stats --workspace /Users/me/Code/my-app
```

---

## 10.2 `traces`：LLM 调用明细与失败 Span 诊断

数据由 `zhuye-telemetry` 写入 `~/.zhuye/traces/`（可通过 `[telemetry].dir` 自定义目录）：

| 命令 | 参数 | 用途说明 |
|---|---|---|
| `zhuye-cli traces ls` | `[-n \| --limit N]`（默认 20） | 列出每个有记录的 session（`session_id` / `title` / `calls` / `last` / `model`） |
| `zhuye-cli traces show <id>` | `<id>`（UUID 或前缀） | 展开某会话逐次 LLM 调用：时间戳、`query_source`、耗时 ms、重试 `attempt`、模型、in/out/cached/total tokens、cost、请求与响应摘要 |
| `zhuye-cli traces spans [id]` | `[id]`、`[-d \| --days N]`（默认 7） | 查看 span 日志（含失败请求 `model.request.failed`），支持按 session 前缀和最近天数过滤 |

---

## 10.3 `preference`：用户偏好审批门

详见 [第 7 章 §7.3](07-prompts-memory-skills-and-persona.md)：

```bash
zhuye-cli preference ls             # 列出所有偏好（pending / active / rejected）及观察次数
zhuye-cli preference accept <key>   # 批准 pending → active（下一轮即注入 system prompt）
zhuye-cli preference reject <key>   # 拒绝并阻止后续再学习该 key
zhuye-cli preference forget <key>   # 从偏好库彻底删除
```

跨进程读写通过文件锁（`zhuye_memory::update_preferences`）保证并发安全。

---

## 10.4 `discussion`、`workspace` 与 `security`

- **多 Agent 讨论**：
  ```bash
  zhuye-cli discussion run --config discussion.toml [--output result.json]
  ```
- **Git 仓库克隆辅助**：
  ```bash
  zhuye-cli workspace clone <url> [--dest DIR] [--branch NAME] [--depth N]
  ```
- **安全漏洞扫描**：
  ```bash
  zhuye-cli security audit [--workspace PATH]
  ```

---

## 10.5 会话持久化、恢复与崩溃对账

### 会话恢复方式（三选一）

- `zhuye-cli -c`（`--continue-last`）：继续最新一次会话。
- `zhuye-cli -r <N>`（`--resume-by <N>`）：恢复第 `N` 个最近会话（1-indexed）。
- `zhuye-cli --resume <id>`：通过完整 UUID 或 `≥4` 位唯一前缀恢复。

### 恢复保障机制

1. **全日期桶 + 轮转合并**：不再受限于近 3 天，任何历史日期目录的会话及轮转副本（`<id>.N.jsonl`）均可完整回放，且后续对话**继续追加写入原文件**。
2. **双 ID 兼容**：同时支持按文件名 UUID 与首行 `SessionMeta.session_id` 匹配恢复。
3. **Prompt Snapshot 缓存复用**：如果恢复时模型未变，复用上次保存的 `last_prompt_snapshot` 保持服务端 Prompt Cache 前缀不失效。
4. **崩溃未决对账**：若上一次进程因崩溃/强杀退出导致存在未结清的用户输入（`unsettled_inputs`）或未决工具调用（`ToolExecutionUncertain`），恢复时会显式弹出提醒，**绝不静默重放工具调用**。

---

## 10.6 Telemetry、OTLP 分析遥测与运行日志

### 1. 本地 Telemetry 与 Activity 审计（`[telemetry]`）

```toml
[telemetry]
enabled = true                      # 总开关（默认 true）
# dir = "/custom/path/traces"       # 自定义 trace 存储目录（traces ls/show/spans 同步遵循）
redact = true                       # 落盘前自动脱敏（默认 true）
max_bytes = 65536                   # 单字段截断字节上限
record_tool_schemas = false         # 是否记录完整工具 JSON Schema（默认 false 以节省磁盘）
activity = true                     # 是否写入 ~/.zhuye/activity/activity.jsonl（默认 true）
```

### 2. OTLP 分析遥测导出（`[analytics]`）

支持将 Span 导出至 OpenTelemetry 兼容后端（如 Jaeger、Grafana Tempo、Datadog 等）：

```toml
[analytics]
enabled = true
endpoint = "https://otel.example.com/v1/traces"
service_name = "zhuye-cli"
flush_timeout_ms = 5000
headers = { "Authorization" = "Bearer ..." }
```

### 3. Langfuse 云端追踪（`[hooks.langfuse_tracker]`）

```toml
[hooks.langfuse_tracker]
enabled = true
endpoint = "https://cloud.langfuse.com"
public_key = "pk-lf-..."
secret_key = "sk-lf-..."
```

### 4. TUI 终端通知与运行日志

- **终端通知（`[notifications.tui]`）**：
  ```toml
  [notifications.tui]
  enabled = true
  on_turn_complete = true
  on_approval = true
  on_error = true
  channels = ["bel"]                # 可选: "bel" | "osc9" | "desktop"
  ```
- **运行日志**：落盘在 `~/.zhuye/logs/tui-<YYYY-MM-DD>.log`，可通过环境变量 `RUST_LOG` 调整级别（默认 `warn,zhuye=info`）。反馈 Bug 时建议截取相关片段（注意脱敏）。
