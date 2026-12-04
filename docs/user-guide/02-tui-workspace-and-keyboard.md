# 第 2 章：TUI 界面、输入编辑器与快捷键大全

<p align="center">  <b>中文</b> · <a href="02-tui-workspace-and-keyboard.en.md">English</a>  </p>

> 本章详解 ZhuYe-CLI 的两种终端视口模式、双行 HUD 指示器、Composer 输入编辑器高级能力（多行输入、`@`/`$` 补全、粘贴占位、历史搜索、Vim 模式、外部编辑器）、各类全屏/居中浮层操作，以及主题与无障碍支持。

---

## 2.1 视口模式：行内视口 vs 全屏备用屏

ZhuYe-CLI 提供两种界面渲染模型，按个人阅读习惯选择：

| 特性 | 行内视口（Inline Viewport，默认） | 全屏模式（`--fullscreen` / `ZHUYE_CLI_FULLSCREEN=1`） |
|---|---|---|
| **终端屏幕** | 停留在终端主屏，不切换备用屏 | 启动即进入终端备用屏（`ESC[?1049h`），退出时还原主屏（`ESC[?1049l`） |
| **历史查看方式** | 定稿行通过转义序列推入终端**原生 Scrollback**，直接用终端自带的鼠标滚轮、触控板或滚动条回看 | 历史由应用内部全屏缓存渲染，使用 `PageUp` / `PageDown`（每次翻 10 行）滚动查看 |
| **窗口大小调整（Resize）** | 检测到终端尺寸变化后自动清空旧视口并用新宽度重新折行重排（Reflow） | 随备用屏自动按新尺寸重绘 |
| **适用场景** | 喜欢用系统终端原生复制选区、原生搜索（如 iTerm2/Alacritty Cmd+F）与滚动条 | 希望保留终端启动前原有命令输出不被刷屏、或在 `tmux`/SSH 下固定全屏交互 |

> **小技巧**：无论处于哪种模式，按下 `Ctrl+T` 或输入 `/help` 都可以在全屏分页器中滚动浏览当前完整对话记录；按下 `Ctrl+L` 可强制整屏重绘。

---

## 2.2 双行 HUD 状态栏详解

位于输入框正下方的双行 HUD 实时汇总会话状态：

### 第 1 行：Identity 行

典型渲染形态：

```text
⠹ openai/gpt-4o → anthropic/claude-sonnet-4 · my-repo git:(main) · Context ████░░░░░░ 42% · $0.0124  [NORMAL]  [plan]  Ctrl+C to quit
```

各字段含义如下：

| 元素 | 说明 |
|---|---|
| `⠹` / `运行中` | 忙碌动画 spinner；开启读屏模式（`ZHUYE_SCREEN_READER=1`）时替换为静态文本 `运行中` |
| `model` / `model → hit_model` | 当前配置的模型；当 Smart Switch / Model Routing / Fallback 实际命中了另一个模型时，以警示色追加 `→ 实际模型`（超长截断至 24 字符） |
| `cwd git:(branch)` | 当前工作区目录名与 Git 分支名（非 Git 仓库则省略分支段） |
| `Context ████░░ 42%` | 上下文窗口占用条：`<70%` 正常色、`≥70%` 警示色、`≥85%` 危险色（提醒及时 `/compact`）；读屏模式下显示纯文本 `Context 42%` |
| `$0.0124` | 本次会话已产生费用的累计估算（USD，由引擎回执提供） |
| `[y/n]` / `Enter plan? [1]yes/[3]no` | 有待决工具审批或 Plan 进入请求时显示，提醒按键响应 |
| `[NORMAL]` | 仅在开启 `/vim` 模式时显示 |
| `[prompt]` / `[plan]` / `[bubble]` 等 | 当前权限模式角标；默认 `Auto` 模式下省略以保持简洁 |
| `Ctrl+C to quit` | 退出提示（审批挂起时自动隐藏以免分散注意力） |

### 第 2 行：Metrics 行

显示当前会话中执行过的工具调用统计（最多展示 8 种不同工具，例如 `✓ Glob ×2 │ ✓ Bash ×1 │ ✗ Write ×1`），无工具调用时显示 `no tool calls yet`。

---

## 2.3 Composer 输入编辑器

Composer 是底部文本输入核心，具备完整的命令行编辑、自动补全与历史管理能力。

### 多行输入与粘贴

- **换行**：
  - `Alt+Enter`（在所有终端及 PTY 环境下通用）。
  - `Shift+Enter`（需终端支持 Kitty 键盘协议，如 Kitty、WezTerm、iTerm2 开启 CSI u 等）。
- **大段粘贴占位符**：
  - 启用了终端 Bracketed Paste（`?2004h`），直接粘贴多行代码或长文本不会误触提交。
  - 当粘贴内容较大时，编辑器会以原子占位符 `[Pasted Content N chars]` 插入缓冲区（多次同长度粘贴附加 `#2`、`#3` 后缀），提交时自动展开为完整文本并保证多字节 CJK/Emoji 不截断。
  - 若需要粘贴超长复杂文本或在熟悉的编辑器里撰写 prompt，推荐使用 `Ctrl+G` 打开外部编辑器。

### `@` 文件引用与 `$` 技能/插件引用

- **输入 `@`**：触发工作区文件搜索补全（如 `@src/main.rs`），帮助你快速把准确的文件路径插进提示词；注意邮箱地址或路径中间的 `@`（如 `user@domain`）不会被误识别为补全触发器。
- **输入 `$`**：触发技能（Skills）或插件命令的 `$name` 引用补全；常见环境变量写法（如 `$HOME`、`{ZHUYE_HOME}`）会自动避让，不弹出补全弹窗。
- **按 `Esc` 关闭补全弹窗**：记录当前被取消的 token，继续在周边微调不会反复弹出打扰。

### 图片附件

可通过多模态路径随消息一起发送本地图片：

- 编辑器支持附加本地图片路径（由底层 `UserInputItem::LocalImage` 提交给支持多模态的 LLM）。
- 在编辑器内，远程图片或附件行会以 `[Image #N]` 形式展示在输入框上方。

> **注意**：当前 TUI 构建中 `/image`（`/img`）命令和 `image_picker` 浮层处于未接线状态，但若模型需要查看工作区内的图片文件，可直接让模型调用内置 `image_view` 工具读取。

### 输入历史与增量搜索

- **持久化跨会话历史**：每次提交的输入都会持久化保存到 `~/.zhuye/prompt_history.jsonl`，重启 TUI 依然可查。
- **`↑` / `↓`**：逐条浏览历史记录（在多行文本中仅当光标处于边界行时触发历史翻页，保证多行内部光标正常上下移动）。
- **`Ctrl+R`（反向增量搜索）**：
  - 按 `Ctrl+R` 后页脚进入历史搜索输入模式。
  - 键入关键词即在编辑区实时预览最近一条匹配记录。
  - 重复按 `Ctrl+R` / `↑` 向前查找更早匹配，按 `Ctrl+S` / `↓` 向后查找较新匹配。
  - 按 `Enter` 接受当前预览为可编辑草稿；按 `Esc` 或 `Ctrl+C` 放弃搜索并精确恢复搜索前正在写的草稿。

### 常用行编辑与 Kill Buffer

- `Ctrl+A` / `Home`：光标移至行首。
- `Ctrl+E` / `End`：光标移至行尾。
- `Ctrl+K`：删除光标至行尾内容并存入 Kill Buffer。
- `Ctrl+U`：删除光标至行首内容并存入 Kill Buffer。
- `Ctrl+W` / `Alt+Backspace`：向前删除一个单词。
- `Ctrl+Y`：从 Kill Buffer 粘贴（Yank）最近删除的文本（**跨提交/斜杠命令保留**，你可以先 `Ctrl+K` 暂存草稿、跑完 `/status` 再 `Ctrl+Y` 找回）。

### Vim 编辑模式（`/vim`）

执行 `/vim` 开启 Vim 模式后，状态栏显示 `[NORMAL]`：

- 默认处于 `NORMAL` 模式，支持标准 Vim 移动与编辑（`h`/`j`/`k`/`l`、`w`/`b`/`e`、`0`/`$`、`x` 删除字符、`dd` 等操作符）。
- 在边界行按 `j`/`k` 可衔接上下翻阅输入历史；多行文本内部正常上下移动光标。
- 按 `i`、`a`、`A`、`I`、`o`、`O` 进入 `INSERT` 模式，按 `Esc` 返回 `NORMAL` 模式。
- 再次执行 `/vim` 可关闭并切回标准编辑模式。

### 外部编辑器（`Ctrl+G`）

按下 `Ctrl+G` 时，ZhuYe-CLI 会读取 `$VISUAL` 或 `$EDITOR` 环境变量启动外部编辑器（如 `vim`、`nvim`、`code --wait`、`nano`）：

1. 自动暂挂 Raw Mode 与备用屏（全屏模式下亦能干净退出备用屏，不污染终端）。
2. 将当前输入框草稿载入临时文件供你编辑。
3. 保存并关闭编辑器后，自动恢复 TUI 屏幕并将修改后的内容回填进 Composer，提示 `External editor closed; content loaded into composer.`。

---

## 2.4 全局快捷键全表

以下为无全屏浮层遮挡时的全局按键路由表：

| 快捷键 | 行为说明 | 备注 |
|---|---|---|
| `Enter` | 提交当前消息或执行 slash 命令 | **注意**：若当前正处于忙碌回合（Busy），按 `Enter` 提交会被忽略且草稿保留（见第 11 章已知行为） |
| `Alt+Enter` / `Shift+Enter` | 输入框内换行 | `Shift+Enter` 需终端支持 Kitty 键盘协议 |
| `Tab`（输入框为空时） | 轮换工作模式（Auto → Prompt → Plan → Auto） | 输入框非空时 `Tab` 留给自动补全/缩进 |
| `Shift+Tab` | 无条件轮换工作模式（Auto → Prompt → Plan → Auto） | 无论输入框是否为空均生效 |
| `Ctrl+T` | 打开/关闭 **Transcript（完整对话回放）** 浮层 | — |
| `Ctrl+O` | 复制最后一条 Agent 回复到系统剪贴板 | 通过 OSC 52 与系统剪贴板后端写入，并提示复制字符数 |
| `Ctrl+G` | 打开外部编辑器（`$VISUAL` / `$EDITOR`）编辑当前草稿 | 退出编辑器后回填输入框 |
| `Ctrl+L` | 强制整屏重绘 | 终端显示花屏或外部日志冲刷后使用 |
| `Ctrl+R` | 打开反向增量历史搜索 | `Enter` 确认，`Esc` 还原原草稿 |
| `Esc`（空闲时） | 关闭弹窗/取消补全；在 Vim 模式下切回 `NORMAL` | — |
| `Esc`（回合忙碌时） | 发送回合中断请求（`Op::Interrupt`） | 带去抖保护，连按只发一次中断提示 |
| `Ctrl+C`（空闲时） | 立即退出 TUI（退出码 `0`） | 若有浮层/选择器打开，1.5 秒内双击 `Ctrl+C` 退出 |
| `Ctrl+C`（回合忙碌时） | **首次按下**：中断当前回合；**1.5 秒内再次按下**：强制退出 TUI | 防止长回合误触丢失会话，同时避免引擎卡死无法退出 |
| `Ctrl+D` | 当输入框为空时退出 TUI（类 shell EOF）；输入框有内容时作为删除操作交由 Composer 处理 | — |
| `Ctrl+Shift+D` | **已知终端限制**：大多数终端将 `Ctrl+Shift+D` 与 `Ctrl+D` 同等发送为字节 `0x04`，会被识别为 `Ctrl+D`。请使用 `/diff` 打开 Diff 面板 | — |

---

## 2.5 浮层与分页器（Overlays & Pagers）

当以下浮层打开时，键盘焦点由浮层独占，按 `Esc` 或 `Ctrl+T` 关闭（Prompt Picker 支持 `Esc`/`q`/`Ctrl+C`）：

### 可用浮层一览

| 入口命令 / 按键 | 浮层标题 | 功能说明 |
|---|---|---|
| `Ctrl+T` 或 `/help` / `/?` | `Transcript (Esc / Ctrl+T to close)` | 全屏滚动查看当前会话完整对话记录，`/help` 同时渲染命令与快捷键帮助 |
| `/diff` | `Diff (Esc / Ctrl+T to close · /diff)` | 聚合展示本会话中所有写/编辑工具产生的 Unified Diff（含语法高亮与 +/- 着色） |
| `/tasks` 或 `/agents` | `Tasks & Agents (Esc / Ctrl+T to close · /tasks)` | 宽屏（≥60 列）双栏视图：左栏对话 Transcript，右栏分为 **Plan（计划步骤复选框）**、**Agents（子代理状态 `○/◐/●`）**、**Background（后台任务与退出码）** 三个分区 |
| `/plugin` 或 `/plugins` | `Installed Plugins` | 列出 `~/.zhuye/plugins/` 下真实已安装的插件、版本号、安装作用域（`[user]`/`[local]`/`[managed]`）、启用状态与安装路径 |
| `/split` | `Subagent split view (SNAPSHOT ...)` | 展示最近 **2 个活跃子代理** 的左右双栏输出快照（按需快照，再次执行 `/split` 刷新，`/split off` 或 `Esc` 关闭） |
| `/prompt` | `提示词 · ↑/↓ 选择 · Enter 应用 · s 保存默认 · Esc 关闭` | 在 `ZhuYe 默认`、`智能选择（auto）`、`跟随共享默认` 及所有可用提示词层之间切换；按 `s` 可保存为持久化默认 |

### 浮层内滚动快捷键

在 `Transcript`、`Diff`、`Tasks`、`Plugin`、`Split` 等分页器内部：

- `↑` / `k`：向上滚动 1 行
- `↓` / `j`：向下滚动 1 行
- `PageUp`：向上翻 1 页（10 行）
- `PageDown` / `Space`：向下翻 1 页（10 行）
- `Home` / `End`：跳至顶部 / 底部
- `Esc` / `Ctrl+T`：关闭浮层返回主界面

---

## 2.6 鼠标支持（Opt-in）

ZhuYe-CLI 默认**关闭**鼠标捕获，以保证你在行内视口模式下可以使用终端原生的滚轮回看和文本选中复制。

如需开启 TUI 内鼠标支持，可设置环境变量：

```bash
export ZHUYE_TUI_MOUSE=1
```

开启后的鼠标行为有意保持克制与精准：

- **滚轮上下滚动**：在浮层分页器中或 `--fullscreen` 模式下自动转为翻页滚动（`PageUp` / `PageDown`）。
- **左键点击审批栏**：当出现 `[Y]es / [N]o / [A]ll / [S]cope` 审批条时，可直接点击对应按钮完成授权或拒绝。
- **注意事项**：在默认的 Inline 模式下启用鼠标捕获后，终端会把滚轮交给应用而不是原生 Scrollback，此时请用 `Ctrl+T` 打开 Transcript 浮层或改用 `--fullscreen` 翻看历史。

---

## 2.7 主题、色彩与读屏无障碍

### 主题切换与优先级

ZhuYe-CLI 内置三套语义调色板：`dark`（默认深色）、`light`（浅色白底适配，避免 `DarkGray` 不可见）、`no-color`（剥离全部前后景色）。

启动时的主题解析优先级从高到低为：

1. `NO_COLOR` 环境变量（遵循 [no-color.org](https://no-color.org/) 规范，只要存在即剥除所有颜色，无论值为何）
2. `ZHUYE_CLI_THEME` 环境变量（取值 `dark` / `light` / `no-color`）
3. 上次持久化保存的主题文件 `~/.zhuye/theme`
4. 默认 `dark` 主题

> **说明**：启动期间 TUI 会尝试自动探测终端默认前景色与背景色；如果某些老旧终端对探测序列响应异常，可通过 `ZHUYE_CLI_COLOR_PROBE=0` 关闭启动色彩探测。

### 读屏无障碍模式（Screen Reader）

针对屏幕阅读器用户，设置以下环境变量开启读屏友好输出：

```bash
export ZHUYE_SCREEN_READER=1
```

开启后：
- 禁用 Braille 点阵旋转动画，忙碌时改为静态文本 `运行中`。
- 上下文进度条中的块状字符 `█░░` 替换为纯文本 `Context 42%`，避免读屏器朗读一串无意义符号。
- 全面支持 CJK 宽字符、ZWJ 组合 Emoji 与混合 URL 的精确折行渲染。
