# 第 6 章：多 Agent 协作、子代理与讨论编排

<p align="center">  <b>中文</b> · <a href="06-multi-agent-and-orchestration.en.md">English</a>  </p>

> 本章介绍如何在 ZhuYe-CLI 中自定义主 Agent、配置与使用子代理（`call_<role>` 同步/异步派发、会话续派与独立模型）、启用 Coordinator 协调器模式（含 Git Worktree Worker 隔离），以及通过 `zhuye-cli discussion run` 运行多角色讨论编排。

---

## 6.1 自定义主 Agent（`.zhuye/agents/*.md`）

你可以通过 Markdown 文件自定义主 Agent 的角色定位、工具权限与系统提示词，放置在：
- **工作区级**：`<workspace>/.zhuye/agents/<name>.md`
- **用户全局级**：`~/.zhuye/agents/<name>.md`

默认名为 `default`。若存在 `default.md`，其正文会覆盖内置默认系统提示词（`SystemPromptSource::Custom`）；否则由外置提示词库按当前模型自动解析 `system.main`。

在 `~/.zhuye/config.toml` 中还可以通过 `[active]` 对主 Agent 的工具可见性进行裁切：

```toml
[active]
tools = []                          # 非空时作为工具白名单（与 agent 定义求交集）
disallowed_tools = ["web_fetch"]    # 工具黑名单（与 agent 定义求并集）
```

---

## 6.2 子代理（Subagents：`call_<role>`）

子代理允许主 Agent 把局部调研、专项修复或验证工作委派给独立上下文的子会话，避免主上下文被海量检索过程撑爆。同一会话中最多可同时存在 **16 个在途子代理**。

### 子代理定义与优先级

引擎为每个子代理角色自动注册 `call_<role>` 工具并加入模型可见集。子代理定义的合并优先级从高到低为：

1. `config.toml` 中的 `[[subagents]]` 数组
2. `<workspace>/.zhuye/subagents/*.md`
3. `~/.zhuye/subagents/*.md`
4. **内置兜底 `explorer`**（仅当以上三者全为空时自动注册，工具白名单 `["bash", "read", "grep", "glob"]`）

#### 在 `config.toml` 中定义子代理

```toml
[[subagents]]
name = "Code Reviewer"
role = "reviewer"                   # 生成工具名：call_reviewer
model = "anthropic/claude-sonnet-4" # 可选：指定子代理模型（不填继承父模型）
system_prompt = ""                  # 留空时在 spawn 时按子代理实际模型从提示词库解析 subagent.reviewer
allowed_tools = ["read", "grep", "glob"]
allowed_skills = ["code-review"]
max_turns = 12
```

> **提示词智能切换**：当 `system_prompt` 留空时（包括默认 `explorer`），引擎会在每次 spawn 时根据子代理**实际使用的模型**动态加载 `subagent.<role>` 提示词；如果你显式写了 `system_prompt` 正文，则以你写的为准。

### 同步派发、异步派发与会话续派

- **同步模式（`mode="sync"`，默认）**：父 Agent 阻塞等待子代理完成并直接拿到返回结果。
- **异步模式（`mode="async"`）**：立即返回占位回执，子代理在后台运行；父 Agent 可先并行处理其他工作，待没有其他任务时自动挂起等待异步子代理完成并把结果注回同一回合。打断父回合会级联取消全部在途子代理。
- **会话续派**：主 Agent 可向同一个 `call_<role>` 传入已完成的 `session_id` 与新的 `prompt`，沿用该子会话的上下文与工作区继续推进（同一进程父工厂内最多保留 64 个历史子会话供续派）。

### 子代理专用模型池（`[subagent_models]`）

如果希望子代理全部走独立的 API 端点或便宜快速的模型池，而不与主模型共享池子，可配置 `[subagent_models]`（支持热重载）：

```toml
[subagent_models.openai]
api_key = "sk-..."
base_url = "https://api.openai.com/v1"
model = "gpt-4o-mini"
timeout_secs = 120

[subagent_models.ollama]
base_url = "http://127.0.0.1:11434"
model = "qwen3:8b"
keep_alive_secs = 300
```

（同样支持 `[subagent_models.anthropic]`；旧版 `[subagent_providers]` 段名读入时会自动迁移。）

### 子代理持久化与血缘追踪

ZhuYe-CLI 将子代理会话持久化到独立的 JSONL 文件，并在 `SessionMeta.parent_session_id` 中记录父会话 ID、继承父工作区：
- 在父会话的 JSONL 中会回填 `Fork` 血缘记录（含 `child_session_id`）。
- 运行 `zhuye-cli session ls` 时，子会话会以 `↳ <session_id>` 前缀标注。
- 运行 `zhuye-cli session show <id>` 时，会显示 `Parent: <parent_id>`。

### 在 TUI 中监控子代理

- `/tasks`（或 `/agents`）：在右栏 `Agents` 分区查看所有子代理状态（`○` 空闲、`◐` 运行中、`●` 已完成）。
- `/subagents`：在对话流中打印活跃子代理清单。
- `/split`：打开最近 **2 个活跃子代理** 的左右分屏快照视图（展示角色、运行状态、当前工具、迭代次数、token 与最近输出行；再输入 `/split` 刷新，`/split off` 或 `Esc` 关闭）。

---

## 6.3 Coordinator 协调器模式（`[coordinator]`）

Coordinator 模式面向需要多 Worker 并行拆解与独立 Git Worktree 隔离的复杂工程任务。

### 配置开启

```toml
[coordinator]
enabled = true
max_workers = 4                     # 最大并行 worker 数
# system_prompt_path = "/path/to/coordinator_prompt.md"  # 可选：自定义协调器提示词
```

开启后的行为：
- 自动将协调器系统提示词段注入主 Agent 上下文（`[coordinator].system_prompt_path` 优先，缺省从外置提示词库加载 `coordinator.system`）。
- 同步团队 spec 到 `SubAgentFactory`，并通过 `TaskManager` 与 `HookEngine` 联动管理任务生命周期。
- 每个 Worker 在独立的 Git Worktree 中工作（如果当前目录不在 Git 仓库中或无法创建 Worktree，派发会如实返回明确错误而不会静默退化破坏工作区）。
- 在 `/status` 输出的 `routing:` 行中可观测 `coordinator=on`。

---

## 6.4 多 Agent 讨论编排（`zhuye-cli discussion run`）

当你需要让多个不同立场的 AI 角色（例如架构师、安全审计员、性能工程师）围绕某个议题进行多轮辩论与收敛时，可以使用 headless 命令 `zhuye-cli discussion run`。

### 1. 编写 `discussion.toml`

```toml
[discussion]
mode = "concurrent"                 # 讨论模式
topic = "评估将单体认证服务拆分为独立微服务的收益与风险"
consensus_window = 1                # 收敛判定窗口
max_rounds = 10                     # 最大讨论轮数
mailbox_capacity = 64               # 消息总线容量

[[agents]]
role = "architect"
system_prompt = "你是一名系统架构师，关注扩展性、模块边界与演化成本。"
allowed_tools = ["read", "grep", "glob"]

[[agents]]
role = "security"
system_prompt = "你是一名安全专家，关注零信任、凭据传递、攻击面与审计。"
allowed_tools = ["read", "grep"]

[[agents]]
role = "sre"
system_prompt = "你是一名 SRE 工程师，关注部署复杂度、可观测性与故障域。"
allowed_tools = ["read"]
```

### 2. 运行讨论

```bash
# 直接在终端打印完整讨论记录（Transcript）与结果 JSON
zhuye-cli discussion run --config discussion.toml

# 将结果保存到指定文件
zhuye-cli discussion run -c discussion.toml -o result.json
```

> **离线/CI 友好**：如果运行环境中未配置任何可用 LLM provider，`discussion run` 会安全降级为 `run_noop`（跑通编排状态机、输出空记录），不会导致流水线挂死或崩溃。
