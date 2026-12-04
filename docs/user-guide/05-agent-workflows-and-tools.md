# 第 5 章：核心工作流、内置工具与后台调度

<p align="center">  <b>中文</b> · <a href="05-agent-workflows-and-tools.en.md">English</a>  </p>

> 本章系统介绍 ZhuYe-CLI 为 Agent 装配的全部内置工具及其并发/截断规则，并详细演示五大核心终端工作流：**Plan Mode（只读规划与审批）**、**Goal Mode（自校验目标循环）**、**Side-Channel（`/side` 旁路对话）**、**Background Watch（异步后台任务监听与自动唤醒）**，以及 **定时与持久队列调度（`/loop`、`cron`、`goal-queue`、`autopilot`）**。

---

## 5.1 内置工具全览与执行模型

ZhuYe-CLI 随核心引擎统一装配 **25 个无条件内置工具 + 3 个门控插件工具**，外加运行时集成工具（Memory、Preference、Note、Skills、Cron、Task/Team、MCP、LSP 等）：

### 核心工具清单

| 类别 | 工具名 | 功能与关键约束 |
|---|---|---|
| **文件读写** | `read` | 读取文本文件（带行号），支持 `offset`/`limit` 行分页与 `byte_offset`/`byte_limit` 字节分页（每页上限 4096 字节，UTF-8 安全）；单次上限 2000 行 / 文件 32 MiB |
| | `write` | 原子写文件（temp+rename），返回 diff；受 `ReadBeforeEditHook` 约束，且越界写工作区外路径将触发人工审批 |
| | `edit` | 精确子串 `old_string` 替换并返回 diff；要求先读后写，且校验文件 `mtime` 防并发漂移覆盖 |
| | `delete_file` | 删除指定文件（不删目录） |
| | `notebook_edit` | Jupyter `.ipynb` 单元增删改查（门控插件 `notebook`，默认开启） |
| **代码检索与分析** | `glob` | 按路径子串匹配文件（尊重 `.gitignore`），按修改时间倒序排列，上限 1000 条 |
| | `grep` | 正则搜索，`rank="bm25"` 时按 BM25 相关性重排，默认上限 100 条 |
| | `ast` | 基于 Tree-sitter 的语法树结构分析 |
| **命令与后台进程** | `bash` | 在工作区执行 shell 命令（工作目录跨调用保持；兼容 `cmd`/`command`/`cmdline` 参数）；支持 `run_in_background = true` 后台运行；受 OS 沙箱与权限审批约束；每流捕获上限 100 KiB |
| | `background_status` | 查询后台工具调用状态 |
| | `background_wait` | 阻塞等待指定或全部后台任务完成（由默认开启的 `background-watch` 插件挂载，零轮询） |
| | `background_kill` | 主动终止指定后台任务（由 `background-watch` 插件挂载） |
| **网络检索** | `web_fetch` | 抓取 URL 并转为 Markdown（内置 SSRF 私网防护；body 上限 5 MiB，Markdown 上限 50000 字符） |
| | `web_search` | Brave Search 搜索（门控插件 `web-search`，默认开启；需配置 `[web_search].api_key` 或 `BRAVE_API_KEY`） |
| **交互与多模态** | `ask_user` | 底部自由文本提问，支持 `secret = true` 回答脱敏；按 `Esc` 取消 |
| | `ask_user_question` | 结构化 1–4 题 × 2–4 选项单选/多选面板（可用 `↑`/`↓`、空格、`1`-`9` 勾选，`Enter` 提交，`Esc` 取消） |
| | `request_human_input` | 跨进程持久化人工输入请求 |
| | `image_view` | 读取本地图片并以多模态内容块喂给模型 |
| | `brief` | 对长附件或上下文生成简明摘要块 |
| **上下文与元工具** | `tool_search` | 按关键词检索当前已注册工具 |
| | `get_context_remaining` | 返回当前累计 token、上下文窗口与剩余额度 |
| | `memory` / `preference` / `add_session_note` | 跨会话记忆、用户偏好观察与会话笔记（见第 7 章） |
| | `load_skill` / `read_skill_resource` | 渐进加载技能说明与资源文件（见第 7 章） |
| **Git 与快照** | `EnterWorktree` / `ExitWorktree` | 进入或退出临时隔离 Git worktree |
| | `checkpoint` / `rewind` | 创建带 `zhuye-cp/<sha8>` tag 的安全快照或回退（回退前自动打 `pre-rewind safety snapshot`） |
| **规划与调度** | `EnterPlanMode` / `ExitPlanMode` / `PlanWrite` | 只读规划模式控制面 |
| | `cron` | 在会话内创建与管理 5 字段 cron 定时任务 |
| | `deferred_call` | `tool-defer` 插件开启后用于按需展开调用延迟加载的 MCP 工具（默认关） |

### 并发执行与结果预算（`[tool_results]`）

- **并发屏障**：连续的只读/并发安全工具（如多个 `read`、`grep`、`glob`、`web_fetch`）会并发执行；非并发安全工具（`bash`、`write`、`edit`）作为同步屏障独占执行，最终结果按提交顺序归集。
- **超长工具结果溢出**：进入模型上下文的工具输出最多内联 12 KiB（可通过 `[tool_results]` 调整 `max_inline_bytes` 与 `preview_chars`）；超出部分自动写入 `<workspace>/.zhuye/spill/`，并在回执中附带路径提示供模型用 `read(byte_offset=..., byte_limit=...)` 分页读回。设置 `persist = false` 则改为保留首尾中间截断、不写溢出文件。

---

## 5.2 Plan Mode（先规划、审批后再执行）

针对复杂重构或影响面广的任务，Plan Mode 强制 Agent 先只读调研并输出方案草稿，经你确认后再修改代码。

### 完整工作流

1. **进入 Plan Mode（三条路径等价）**：
   - 启动时加 `--plan-mode`；
   - 运行中按 `Shift+Tab`（或空输入框按 `Tab`）切换到 `[plan]`，或执行 `/mode plan`；
   - 运行 `/plan <任务描述>`，或由 Agent 自主调用 `EnterPlanMode` 弹出居中确认框（按 `1` 同意进入，`3` 或 `Esc` 取消）。
2. **只读探索与草稿落盘**：
   - 进入后，HUD 显示 `[plan]`，输入框占位符变为 `describe the task or /exit-plan to leave plan mode`。
   - `PlanModeGate` 拦截一切写文件/修改类工具，仅放行只读工具（`read` / `grep` / `glob` / `echo`）与 Plan 控制工具（`PlanWrite` / `ExitPlanMode`）。
   - Agent 通过 `PlanWrite` 将结构化计划写入 `<workspace>/.zhuye/plan/<name>.md`，同步更新 `/tasks` 面板里的 Plan 步骤列表。
3. **审批并开始执行**：
   - Agent 调研完毕调用 `ExitPlanMode`（或你主动输入 `/exit-plan`）后，底部弹出内联审批栏：
     - 按 `1`：**Auto** —— 批准计划并退出 Plan Mode 自动执行；
     - 按 `2`：**Manual** —— 批准计划并以手动确认模式继续；
     - 按 `3` 或 `Esc`：**Revise** —— 打回计划，停留在 Plan Mode 让 Agent 继续修改。

---

## 5.3 Goal Mode（自校验长任务循环）

当你希望 Agent 持续推进直到某个大型任务**真正验收通过**，可以使用 Goal Mode：

### 用法

```text
/goal 完成鉴权模块迁移并修通全部单测 --verify cargo test -p auth --budget 120000
```

- **每轮自动验收**：每个 turn 结束时，核心引擎的独立校验器（可选在 `[goal].verification_model` 指定专用校验模型）会评估目标是否达成。
- **双重门禁**：若指定了 `--verify <cmd>`，必须满足「校验命令返回码 0」**且**「LLM 判定 `Met`」才会结束任务；否则自动续跑下一轮。
- **3-Strike 阻塞保护**：若连续 3 轮（`BLOCKED_THRESHOLD = 3`）判定为受阻（Blocked）或预算耗尽，系统自动停止空转并向你汇报阻塞原因。
- **查看与退出**：
  - 随时输入 `/goal`（无参数）查看当前进度、已用轮次、已消耗 token、连续受阻次数与最近一次判定。
  - 输入 `/goal clear` 立即清除目标模式。

还可以在 `~/.zhuye/config.toml` 配置全局目标默认值：

```toml
[goal]
max_turns = 20
verification_model = "openai/gpt-4o"
verify_timeout_seconds = 120
```

---

## 5.4 Side-Channel（`/side` / `/btw` 旁路对话）

主任务正在忙碌（或者你不想让一次临时提问污染主对话上下文和费用账本）时，可以使用旁路对话：

```text
/side 顺便解释一下 src/adapter.rs 里的 apply_event 是怎么处理流式事件的
# 或使用别名：
/btw Rust 2024 edition 的 let-else 语法限制是什么？
```

**旁路对话的特性**：
- 在独立隔离的线程上运行，**不写入主会话 rollout JSONL**，不影响主线程的对话历史。
- 复用主会话的安全边界（权限解析器、OS 沙箱与 `InheritedPlanGate`）。
- 旁路启动与完成时在主界面显示 `[旁路 agent 启动]` / `[旁路 agent 完成]` 通知。
- **注意**：如果启用了严格工具记录（`[tool_journal].strict = true`），由于旁路设计上不写主会话记录，旁路中的非只读工具会被拒绝执行。

---

## 5.5 Background Watch：异步后台任务与自动唤醒

当模型执行耗时命令（如启动构建、跑大型测试套件）并传入 `bash(..., run_in_background=true)` 时，内置默认开启的 `background-watch` 插件提供全事件驱动体验：

1. **零轮询等待**：工具挂起防轮询 hook，禁止模型反复 `sleep` 查询状态；需要阻塞汇总时模型可调用 `background_wait`。
2. **空闲自动唤醒**：如果主回合已经结束（处于空闲状态），后台命令完成或报错退出时，屏幕会打印包含 `将自动唤醒` 的 Notice，并**自动将退出码与输出注入新一轮模型调用**，让 Agent 主动为你分析结果。
3. **随时查看与强杀**：
   - `/ps` 查看全部后台任务 ID、状态与已运行耗时；
   - `/tasks` 在右栏 `Background` 分区实时查看；
   - `/stop`（或 `/clean`）终止全部后台任务，`/stop <task_id>` 终止指定任务；
   - 模型也可调用 `background_kill` 主动清理不再需要的进程。

可在 `config.toml` 中微调或关闭该插件：

```toml
[plugins.config.background-watch]
auto_wake_on_finish = true          # 后台任务结束时是否自动唤醒续跑
include_failed = true               # 非 0 退出码是否同样唤醒处理
default_wait_timeout_ms = 120000    # background_wait 默认超时（1000..600000）
kill_tool_enabled = true

# 如需完全关闭：
# [plugins]
# disabled_plugins = ["background-watch"]
```

---

## 5.6 定时与持久队列调度

### 1. `/loop` 本地定时触发

在 TUI 内周期性执行某个 Slash 命令或发送提示词：

```text
/loop 60 /status
/loop 120 检查后台测试是否全部通过
/loop stop
```

### 2. 内置 `cron` 工具

Agent 可在对话中调用内置 `cron` 工具创建 5 字段标准 Cron 作业（`min hour dom month dow`，支持 `*`、`,`、`-`、`/` 步长，如 `*/15 * * * *`、`0 9 * * 1-5`）。后台调度器默认每 30 秒 tick 一次（可通过 `ZHUYE_CRON_TICK_SECS` 在 `1..3600` 秒间调整）。

### 3. `goal-queue` 插件（FIFO 任务队列）

`goal-queue` 为门控型插件（默认关闭），在 `[plugins].enabled_plugins` 加入 `"goal-queue@inline"` 后：
- 注册 `goal` 工具与 `queue` 工具（`add`/`list`/`remove`/`clear`/`start`/`pause`/`status`）。
- 队列驱动会在前一条任务 `TurnComplete` 后自动出队下一条注入执行，队列状态持久化在 `~/.zhuye/queue/<session>.json`，重启后未完成任务自动重新排队。

### 4. Autopilot 常驻调度（Opt-in）

通过 `~/.zhuye/autopilot/config.json` 配置跨会话的定时自动驾驶任务（后台 driver 默认每 30 秒检查一次，可通过 `ZHUYE_AUTOPILOT_TICK_SECS` 调整）：

```json
{
  "enabled": true,
  "schedule": "0 * * * *",
  "taskTemplate": "检查最新 git log 并总结新增变更",
  "agent": null,
  "maxConcurrent": 1
}
```

运行历史自动记录在 `~/.zhuye/autopilot/history.json`（最多保留 100 条）。

---

## 5.7 串行回合、严格工具日志与崩溃恢复

为满足高可靠性场景，可在 `~/.zhuye/config.toml` 开启以下保护：

- **串行回合调度（`[turn_scheduling]`）**：默认允许同会话并发输入；设 `serial = true` 后，新提交的输入按到达顺序严格排队，等上一轮彻底结束后才构造下一轮历史。
- **严格工具执行日志（`[tool_journal]`）**：设 `strict = true` 后，所有非只读工具必须先成功写入会话记录才能执行，写入失败则拒绝执行。
- **崩溃与流恢复**：
  - **流锚点恢复**：遇到可重试的网络/SSE 断流或 5xx 时，若已有可见增量输出，会从安全锚点续传而非整段重来。
  - **输入守恒与未决恢复**：若上次会话因崩溃或强退留下未结算的用户输入或未决工具调用，下次 `--resume` 启动时会显式弹出提醒（告知未决输入数与 `ToolExecutionUncertain` 留痕），**绝不静默自动重放有副作用的操作**。
