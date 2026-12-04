# 第 7 章：提示词库、记忆系统、Skills 与个性化

<p align="center">  <b>中文</b> · <a href="07-prompts-memory-skills-and-persona.en.md">English</a>  </p>

> 本章讲解 ZhuYe-CLI 如何通过 `AGENTS.md`、3 层外置按模型匹配的提示词库、Persona 人格档案、Preference 偏好审批门、Markdown/SQLite 跨会话记忆与会话笔记，以及 Skills 渐进披露系统，打造高度定制化的专属 Agent。

---

## 7.1 `AGENTS.md` 项目规范注入

ZhuYe-CLI 默认开启 `AgentsMdHook`：在每个新会话的首轮对话时，自动读取工作区根目录的 `<workspace>/AGENTS.md` 与用户全局目录的 `~/.zhuye/AGENTS.md`（存在即加载），将其作为 `## Project Instructions` 注入模型上下文，使 Agent 默认遵守项目的代码规范、测试命令和目录约定。

如需在特定场景关闭自动注入，在 `~/.zhuye/config.toml` 配置：

```toml
[active]
agents_md = false                   # 缺省 / true 为默认开启
```

---

## 7.2 外置提示词库与 `/prompt` 热切换

所有系统提示词、内置工具描述与编排文案均已外置，支持**三级回退叠加**与**按模型动态匹配**：

### 目录与匹配链

```text
~/.zhuye/prompts/                   # 用户全局层
<workspace>/.zhuye/prompts/         # 工作区层（同名文件覆盖全局层）
├── default.md                      # 兜底层
├── claude.md / gpt.md / gemini.md  # 厂商层（11 家内置厂商层也可直接覆盖）
├── deepseek.md / kimi.md / qwen.md
├── grok.md / glm.md / minimax.md / step.md / mimo.md
└── claude-sonnet-4-5.md            # 精确模型层（model 段完全一致）
```

每次模型调用前按 **精确模型名 → 厂商/组层 → default** 逐级叠加；在文件内使用 `## <key>` 分节，**只需写出你想覆盖的 key**，其余自动回退内置默认：

```markdown
<!-- <workspace>/.zhuye/prompts/default.md -->
## system.main
你是一名专注 Rust 后端与终端工具的工程师，回答务必精炼并附带可验证命令。

## system.plan-mode
off                                 # 非编码场景可用 off/none/disabled/false 关闭 Plan 规则段

## runtime.active-mode
off
```

> **注意**：`## key` 下方正文留空无效（会被解析器丢弃），若需关闭某模式段，必须显式写入保留字 `off`（或 `none`、`disabled`、`false`）。

### 常用提示词 Key 一览

- 主 Agent：`system.main`、`system.facade-main`
- 模式段：`system.plan-mode`、`runtime.active-mode`
- 工具描述：`tool.<name>`（如 `tool.bash`、`tool.read`）
- 摘要压缩：`compact.full`、`compact.recent`、`compact.memory-extract`
- 编排与子代理：`coordinator.system`、`team.lead`、`goal.verifier`、`discussion.judge`、`discussion.participant`、`subagent.<role>`

### 在 TUI 中管理提示词

- `/prompt`：打开交互式选择器，可在 `ZhuYe 默认`、`智能选择`（按模型匹配 11×31 策展变体目录）、`跟随共享默认` 或任意具体方案间切换；按 `s` 保存为持久化默认。
- `/prompt list`：列出全部可用层与当前生效层。
- `/prompt reload`：修改 `.zhuye/prompts/*.md` 后立即重扫生效，下一轮请求即用新文案。
- `/prompt use <profile>` / `/prompt default` / `/prompt auto` / `/prompt save <sel>`：命令行快速切换或持久化。

---

## 7.3 Persona 人格档案与 Preference 偏好审批门

ZhuYe-CLI 提供两条互补的个性化通道，在 `pre_loop` 阶段组装进核心系统提示词（插入在 `## Plan Mode` 与 `## Agent Memory` 之前），并参与 prompt snapshot 新鲜度校验：

### 1. 显式 Persona 档案（`persona.toml`）

在 `<workspace>/.zhuye/persona.toml` 或 `~/.zhuye/persona.toml` 创建档案（**工作区文件优先于用户全局文件**）：

```toml
name = "烛夜"
voice = "简洁直接，优先给出结论与可复制命令"
principles = [
  "不编造未验证的文件路径或命令结果",
  "注释统一使用中文",
]
soul = "你了解本仓库是 Rust workspace 与 zhuye-agent submodule 的分层结构。"
```

该档案将被渲染为 `## Persona` 段落注入系统提示词。

### 2. 学习型用户偏好（`preference` 审批门）

当你在日常对话中流露长期习惯（如「以后回答都简短一点」「统一使用 `cargo nextest` 跑测试」），模型可通过内置 `preference` 工具调用 `observe` 记录一条偏好到 `~/.zhuye/preferences.json`。

**安全审批门设计（模型不可自我提权）**：
- 模型写入的偏好状态恒为 **`pending`**——在未经过你确认之前，**绝不会注入**到系统提示词中，避免一次偶然表达污染所有后续会话。
- 只有通过用户侧 CLI 命令 `zhuye-cli preference` 才能放行、拒绝或删除：

```bash
# 查看所有偏好及状态（pending / active / rejected）与观察次数
zhuye-cli preference ls

# 批准某条偏好（pending → active，同会话下一 turn 立即注入生效）
zhuye-cli preference accept test_runner

# 拒绝某条偏好（转为 rejected，后续模型不再重复学习该 key）
zhuye-cli preference reject verbose_style

# 彻底删除某条偏好（「忘掉这条」）
zhuye-cli preference forget test_runner
```

- 如果模型观察到某条 `active` 偏好的值发生了变化，系统会自动将其退回 `pending` 状态重新等待你确认。

### 全局开关

如需完全关闭 Persona 与用户偏好注入（不读 `persona.toml` 与 `preferences.json`）：

```toml
[active]
persona = false                     # 默认开启（文件不存在时零开销）
```

---

## 7.4 跨会话记忆（Markdown / SQLite）与会话笔记

### 跨会话记忆（`memory` 工具 + `CrossSessionRecallHook`）

模型可通过内置 `memory` 工具对三个作用域执行 `list` / `read` / `write` / `remove`：
- `project`：工作区级持久记忆
- `user`：用户全局持久记忆
- `session`：当前会话内存记忆（进程退出即释放）

支持两种存储后端（通过环境变量 `ZHUYE_MEMORY_BACKEND` 选择）：

| 后端 | `ZHUYE_MEMORY_BACKEND` | 存储与检索机制 | 说明 |
|---|---|---|---|
| **Markdown（默认）** | 不设置或 `markdown` | `MEMORY.md` 按 `## <key>` 分节存储 + BM25 本地相关性检索 | 人类可直接打开编辑；支持后台定时记忆整理（`ZHUYE_MEMORY_CONSOLIDATE_SECS`，默认 300 秒，设 `0` 关闭）与 compact 固化（`ZHUYE_MEMORY_CONSOLIDATION=session\|project\|user`） |
| **SQLite + FTS5** | `sqlite` | `memory.db` 条目版本库 + FTS5 中文全文检索 | 首次启用自动幂等导入既有内容；笔记带 workspace 归属过滤，避免跨项目召回串联；该模式下后台文件整理与 compact 固化自动禁用 |

### 会话笔记（`add_session_note`）

模型在长对话过程中调用 `add_session_note` 记下的临时要点（FIFO 最多 30 条）会持久化到 `~/.zhuye/session-notes/<thread_id>.jsonl`，在每轮 `pre_loop` 自动注入，恢复会话（`-c` / `--resume`）时自动衔接。

---

## 7.5 Skills 渐进披露系统

Skill 是可按需加载的专项能力包（例如代码审查指南、特定框架迁移手册），遵循三阶段渐进披露，避免把所有文档全量塞进上下文。

### 目录优先级

扫描以下目录中的 `<skill-name>/SKILL.md`（同名以靠前路径为准）：
1. `<workspace>/.zhuye/skills/`
2. `<workspace>/.agents/skills/`
3. `~/.zhuye/skills/`
4. `~/.agents/skills/`
5. 插件自带的 `skills/` 目录
6. 内置编码向技能包（默认关闭，需在 `config.toml` 设置 `[active] bundled_skills = true` 显式开启）

### 工作方式

1. 会话上下文只列出已发现技能的名称与简短描述，也可在输入框键入 `$` 快速补全提及某项技能（如 `$ratatui-tui`）。
2. 当任务需要时，模型自动调用 `load_skill` 激活技能正文，并通过 `read_skill_resource` 按需读取技能目录下的 `references/`、`scripts/` 或 `examples/` 附加文件。
3. 子代理同样继承父会话的 `SkillsCatalog`，并在其 `allowed_skills` 许可范围内调用 `load_skill`。
