# 第 3 章：Slash 命令全量百科

<p align="center">  <b>中文</b> · <a href="03-slash-commands.en.md">English</a>  </p>

> 本章提供 ZhuYe-CLI 中全部 Slash 命令的完整使用参考，包括命令补全弹窗机制、双分发通道与前缀行为、每一条已接线命令的参数与示例、当前未接入的命令列表及替代方案，以及如何编写自定义 Slash 命令。

---

## 3.1 命令弹窗与输入规则

在空输入框或行首输入 `/` 时，底部会弹出交互式命令列表：

- **展示顺序**：内置命令按常用度预设顺序排列（不按字母序），常用命令（如 `/model`、`/permissions`、`/vim`）靠前。
- **实时过滤**：继续输入字符（如 `/stat`）会按前缀实时过滤候选命令和描述。
- **不误判普通路径**：包含 `/` 的普通文本（如 `/a/b` 或路径名）不会当作命令拦截，直接作为普通消息发给模型。
- **行首空格行为**：
  - 在未知命令前加空格（如 `" /not-a-cmd"`），会跳过未知命令拦截，直接作为普通文本发送给模型。
  - 在**已知 legacy 命令**前加空格（如 `" /clear"`），因解析入口做了 `trim()`，仍会被当作命令执行。

### 五类运行时结局

当前构建中的每条 Slash 命令，在提交后都有五种明确结局之一：

1. **`wired`**：已完全接线，执行真实功能并输出反馈。
2. **`panel`**：打开全屏或居中浮层面板。
3. **`exit`**：退出 TUI（退出码 `0`）。
4. **`placeholder`**：命令被识别，但当前 TUI 构建未接入分发逻辑，显示 `⚠ /<cmd>: 此命令在当前构建中尚未接入分发`。
5. **`unrecognized`**：命令未在可见列表或白名单中放行，提交后静默保留在输入框内且无提示。

---

## 3.2 已接线命令（Wired）与面板命令（Panel）详解

### 模型与推理控制

#### `/model [spec]`
- **无参数 `/model`**：在后台向当前活跃模型组请求 `/models` 端点，列出该 provider 支持的真实模型清单，并依据 `[model_discovery]` 规则标注 `免费` / `免费?`（若使用 `mock` 等无清单端点的 provider，会如实给出报错）。
- **带参数 `/model <spec>`**：实时切换后续回合使用的模型（下一 turn 生效）。
  - 传入完整 spec（含 `/`）：如 `/model anthropic/claude-sonnet-4`。
  - 仅传模型名（不含 `/`）：自动拼接当前活跃模型组 id，如 `/model gpt-4o`。
  - 切换前会经过 `ModelRegistry` 校验，不可用时保持原模型并给出提示。

#### `/effort <low|medium|high|xhigh|max|ultra>`
- 运行时动态调整模型的思考/推理强度（`Op::SetEffort`）。
- 实际请求发送前会按模型族能力自动钳制（如 `qwen` 最高 `high`，`deepseek` 最高 `max`，`OpenAI` 可达 `ultra`）。
- 若配置了 `[routing.main.complexity]` 或 `[plugins.config.model-routing.complexity]`，调整 `/effort` 还会触发分级路由切换到对应档位的模型。

---

### 会话信息、用量与上下文管理

#### `/status`
输出当前会话的完整运行状态快照，包含：
- `model`（配置模型）与 `hit model`（实际命中模型）
- `cwd` 与 `git` 分支
- `mode`（当前权限模式）与 `vim` 开关状态
- `cost`（累计费用）、`tokens`（最近输入 token）、`context window`（窗口大小）
- `sandbox`（OS 级沙箱策略状态行）
- `routing`：`model-routing=on/off · smart-switch=on/off · coordinator=on/off`
- `background`：`watch=on/off · active=<N>`（后台监控插件与活跃后台任务数）
- `busy`（当前是否处于回合运行中）
- `per-model usage`（按模型细分的调用次数与累计 input tokens）
- `context composition`（首轮对话后显示六类上下文估算分解：`system_prompt` / `memory` / `skills` / `tool_schemas` / `mcp_tools` / `messages`）
- Prompt Injection Guard 统计（通过 `Op::QueryGuardStats` 查询）。

#### `/usage`
快速查看最近一次请求的输入 token、命中缓存 token（`cached`）以及上下文窗口上限。

#### `/cost`
显示本次会话累计估算费用（USD）。

#### `/compact [focus]`
主动请求压缩对话上下文，避免撞到上下文窗口上限：
- 无参数 `/compact`：按标准摘要策略压缩历史。
- 带聚焦指示 `/compact focus on auth refactor`：将聚焦指示传入 `Op::Compact { instructions }`，引导摘要模型重点保留指定主题信息。

#### `/rewind`
回退对话历史到某个历史 user prompt：
- 从当前会话已提交的用户提示词列表打开选择器。
- 选中确认后，把该条 prompt 回填进输入框以便重新编辑发送，同时向引擎发送 `Op::Rewind`，对会话 JSONL 先写 `.bak` 备份再截断。
- **提示**：若需要同步回滚磁盘代码文件，请配合让 agent 调用内置 `rewind` 工具（基于 git checkpoint）。

#### `/clear`
清除屏幕和滚动历史并重新开始视觉上下文。为防误操作，会触发两步二次确认：`Clear scrollback? ... [Y]es / [N]o`，按 `y` 确认清屏，按 `n` 取消。

#### `/rm-session`
永久删除当前会话的 JSONL 主文件、轮转副本与 `_names/<id>.name` 文件并退出 TUI。会弹出二次确认，按 `y` 后在安全退出时删除。

#### `/exit` / `/quit`
退出 TUI，进程返回退出码 `0`。

---

### 工作流与权限模式

#### `/plan <task description>`
以给定任务描述进入只读 **Plan Mode**（发送 `Op::EnterPlanMode`）：
- 进入后写文件类工具被 `PlanModeGate` 拦截，agent 只读调研并使用 `PlanWrite` 将方案写入 `<workspace>/.zhuye/plan/<name>.md`。
- 方案完成后通过 `ExitPlanMode` 请求你审批。

#### `/exit-plan`（别名 `/exitplan`）
主动请求退出 Plan Mode，弹出底部审批条：
- `[1] Auto`：批准计划并退出 Plan Mode 自动执行。
- `[2] Manual`：批准计划但以手动审批方式继续。
- `[3] / [Esc] Revise`：拒绝并留在 Plan Mode 修订计划。

#### `/mode [cycle|auto|prompt|plan|...]`
查看或切换当前工作/权限模式（legacy 通道直达）：
- `/mode` 或 `/mode cycle`：在三段默认工作模式间循环（`Auto` → `Prompt` → `Plan` → `Auto`）。
- `/mode auto` / `/mode prompt` / `/mode plan`：直接切换到指定模式。
- 已弃用模式名（`accept_edits`、`bubble`、`deny`、`bypass`）仍可通过 `/mode <name>` 直达，但不再参与默认循环。

#### `/permissions`
等价于 `Shift+Tab`，在 `Auto` → `Prompt`（Ask）→ `Plan` → `Auto` 三段工作模式间循环切换。

#### `/goal <objective> [--verify <cmd>] [--budget <tokens>]` / `/goal` / `/goal clear`
长任务自校验目标模式控制入口：
- `/goal <目标文本>`：进入目标模式，每轮结束由独立校验器评估是否达成。
- `--verify <cmd>`：附加命令式校验（例如 `--verify cargo test`），仅当校验命令通过且 LLM 判定达成时才收口。支持 `--verify=<cmd>` 写法。
- `--budget <tokens>`：设置目标模式累计 token 预算上限。
- `/goal`（无参数）：查看当前目标状态快照（状态、目标、轮数、累计 token、校验命令、预算、连续阻塞次数及最近判定结果）。
- `/goal clear`：退出并清除当前目标模式。

#### `/loop <secs> <cmd>` / `/loop stop`
TUI 本地定时调度器（不自动建后台进程，由事件循环按时间间隔自动触发命令或 prompt）：
- `/loop 30 /status`：每 30 秒自动执行一次 `/status`。
- `/loop 60 检查构建是否完成`：每 60 秒向模型发送一次消息（间隔必须 `>= 1` 秒）。
- `/loop stop` 或 `/loop 0`：停止当前循环。
- **使用注意**：由于忙碌回合期间输入框提交会被忽略，停止高频 `/loop` 时请等待回合短暂空闲（spinner 消失）后再提交 `/loop stop`。

#### `/side <message>`（别名 `/btw <message>`）
发起一条隔离的**旁路对话**（Side-Channel）：
- 在临时分支线程中并行回答你的问题，**不污染主对话上下文，也不写入主会话 rollout JSONL**。
- 继承主会话的权限模式、OS 沙箱与 `InheritedPlanGate` 约束（但因侧通道无主 rollout，若开启 `[tool_journal].strict = true` 则会拒绝非只读工具）。
- 启动与完成时会在主界面输出 `[旁路 agent 启动/完成]` Notice。

---

### 后台任务与子代理查看

#### `/ps`
合并展示当前会话的后台任务队列与已记录终态历史（状态符号、任务 ID、状态标签、任务类型与耗时毫秒数）。

#### `/stop [task_id]`（别名 `/clean`）
终止后台任务：
- `/stop` 或 `/clean`：向所有运行中的后台任务发送 `Op::KillBackgroundTask`。
- `/stop <task_id>`：仅终止指定 ID 的后台任务。

#### `/tasks`（别名 `/agents`）
打开双栏 `Tasks & Agents` 浮层面板，查看 Plan 步骤清单、子代理状态和 `Background` 后台任务列表（`Esc` / `Ctrl+T` 关闭）。

#### `/subagents`
在对话流内以 Notice 形式列出当前会话活跃的子代理 ID 与标签。

#### `/split [on|off]`
打开或关闭子代理快照分屏视图（`on` / 无参打开最近 2 个活跃子代理的左右双栏输出快照，`off` 或 `Esc` 关闭）。

#### `/todo`
查看 Agent 通过 `TodoWrite` 写入的当前会话待办清单（`✅` 完成、`🔄` 进行中、`⬜` 待办）。

---

### 审查、提示词、扩展与编辑辅助

#### `/diff`
打开全屏 Diff 面板，展示当前会话里所有写文件工具调用产生的语法高亮 Unified Diff（`Esc` / `Ctrl+T` 关闭）。

#### `/help`（别名 `/?`）
打开 Transcript 浮层并展示所有命令与快捷键说明。

#### `/prompt [subcommand]`
管理多模型外置提示词库（`~/.zhuye/prompts/` 与 `<workspace>/.zhuye/prompts/`）：
- `/prompt`（无参）：打开交互式提示词选择器（`ZhuYe 默认`、`智能选择`、`跟随共享默认`及各自定义层，按 `s` 保存默认）。
- `/prompt list`：在对话流列出全部可用层与当前生效层。
- `/prompt reload`（或 `rescan`）：修改磁盘 `.md` 提示词文件后立即重新扫描生效，无需重启。
- `/prompt default` / `/prompt auto` / `/prompt follow`：切换选择策略。
- `/prompt use <profile>` / `/prompt <layer>`：固定使用指定方案/层。
- `/prompt save <default|auto|profile>`：将选择持久化保存。

#### `/mcp`
扫描 `~/.zhuye/config.toml` 中已配置的 `[mcp_servers.<name>]` 并列出服务名称与配置路径提示。

#### `/lsp`
查看当前语言服务器连接与诊断缓存状态（连接状态、已诊断文档数、诊断条目数）。

#### `/plugin`（别名 `/plugins`）
打开 `Installed Plugins` 全屏面板，查看所有已安装插件的版本、scope、启用状态与路径。

#### `/vim`
切换 Composer 的 Vim 编辑模式（开启时 HUD 显示 `[NORMAL]`）。

#### `/ref`
切换引用搜索模式。

#### `/skills` 与 `/hooks`
这两条命令已接线，但当前 TUI 构建暂未内置图形管理浮层，执行后会给出明确指引：
- `/skills` 提示使用 `/debug-config` 查看配置，技能本身通过目录扫描（`.zhuye/skills` / `.agents/skills`）和模型 `load_skill` 工具自动生效。
- `/hooks` 提示前往 `~/.zhuye/config.toml` 的 `[hooks]` 段进行配置。

---

## 3.3 占位与未识别命令状态总表

为了避免困惑，以下如实列出当前 TUI 构建中已识别但尚未接入分发（`placeholder`）以及未被识别（`unrecognized`）的命令，并给出可用的替代操作：

### 占位命令（30 条，提示 `尚未接入分发`）

| 命令 | 替代使用方式 |
|---|---|
| `/rename <name>`、`/fork`、`/archive`、`/delete`、`/resume` | 使用 Headless CLI：`zhuye-cli session rename / fork / rm` 或启动参数 `--resume <id>` / `-c` / `-r N` |
| `/new` | 按 `Ctrl+C` 退出后重新运行 `zhuye-cli` 开启全新会话 |
| `/copy` | 使用快捷键 `Ctrl+O` 复制最后一条 Agent 回复 |
| `/review` | 直接输入自然语言，如「请帮我审查当前 git 变更」 |
| `/init` | 直接让 Agent 创建 `AGENTS.md`，或使用核心 `zhuye init` |
| `/theme` | 使用环境变量 `ZHUYE_CLI_THEME=dark\|light\|no-color` 或 `NO_COLOR=1` |
| `/memories` | 直接让 Agent 调用 `memory` 工具，或通过 `ZHUYE_MEMORY_BACKEND=sqlite` / `MEMORY.md` 管理 |
| `/personality` | 编辑 `<workspace>/.zhuye/persona.toml` 或 `~/.zhuye/persona.toml`，并用 `zhuye-cli preference` 管理偏好 |
| `/ide`、`/keymap`、`/experimental`、`/approve`、`/import`、`/agent`、`/raw`、`/mention`、`/debug-config`、`/title`、`/statusline`、`/pets` (`/pet`)、`/app`、`/logout`、`/feedback`、`/debug-m-drop`、`/debug-m-update` | 部分能力通过环境变量、配置文件或快捷键替代（如 `@` 替代 `/mention`，`~/.zhuye/config.toml` 替代 `/debug-config`） |

### 未识别命令（17 条，提交被静默留在框内）

以下命令在当前版本的输入校验层未放行（属于 feature 门控隐藏或历史遗留分支）：

- 沙箱与调试类：`/setup-default-sandbox`、`/sandbox-add-read-dir`、`/apps`、`/rollout`、`/test-approval`
- 未接线 legacy 路径：`/version`、`/doctor`、`/history`、`/files`、`/branch`、`/image`（`/img`）、`/checkpoint`、`/traces`、`/think`（`/thinking`）、`/retry`
  - 替代方案：`zhuye-cli --version`、`zhuye-cli traces ls/show/spans`、`↑`/`Ctrl+R`（历史）、`@`（文件）、`/effort`（思考强度）、让模型调用 `checkpoint` / `rewind` / `image_view` 工具。

---

## 3.4 自定义 Slash 命令（免插件）

除了内置命令和插件命令，你还可以直接在工作区或用户目录放置 Markdown 模板，零代码创建自己的 Slash 命令：

### 目录约定

- **工作区级**：`<workspace>/.zhuye/commands/<name>.md`
- **用户全局级**：`~/.zhuye/commands/<name>.md`

文件名为 `<name>.md` 时，在 TUI 中即可通过 `/<name> [参数]` 调用（支持多级子目录，如 `commands/git/pr.md`）。

### 模板格式与参数占位符

```markdown
---
description: 按规范审查指定文件并给出改进建议
---
请重点审查文件 $1，关注安全性与性能问题。完整附加要求如下：
$ARGUMENTS
```

- **Frontmatter `description`**：会展示在 `/` 命令补全弹窗的描述列。
- **参数变量**：
  - `$ARGUMENTS`：命令名之后的全部原始参数文本。
  - `$1` ~ `$9`：按空白切分的第 1 到第 9 个位置参数。
- **热加载**：在会话运行中编辑 `[plugins]` 或重新加载插件配置时，会自动重扫这两个目录并刷新命令弹窗列表。
