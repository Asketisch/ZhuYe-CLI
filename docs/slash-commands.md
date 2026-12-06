# Slash 命令与按键参考

<p align="center">  <b>中文</b> · <a href="slash-commands.en.md">English</a>  </p>

> TUI 内全部 slash 命令的运行时结局参考,以及常用按键。结局口径与
> `tests/functional/test_slash.py` 的 `MATRIX` 一致 —— 该矩阵是单一事实源,
> 本文是它的用户视角投影,新增 / 改动命令时两边同步。架构背景见
> [architecture.md](architecture.md);配置见 [configuration.md](configuration.md)。

## 1. 命令结局分类

输入 `/` 弹出命令列表。每条命令在当前构建中都有明确的运行时结局:

| 类别 | 含义 |
|---|---|
| `wired` | 已接线,有真实行为(切换模型、开目标模式、压缩上下文等) |
| `panel` | 打开面板 / 浮层(diff、任务、transcript 回放、选择器等) |
| `placeholder` | 命令被识别,但当前构建未接入分发,显示占位提示 |
| `unrecognized` | 命令未被识别,提交被静默吞掉(输入留在框里,见下方说明) |
| `exit` | 退出 TUI |

> `SLASH_REGISTRY`(`src/slash/registry.rs`)是全仓单一事实源:所有命令经 `crate::slash::parse_slash`
> 唯一解析并在 `tui/slash_exec.rs::execute_slash` 穷举分发。`unrecognized`
> 表示该命令在当前构建受门控或未开放解析,提交不会被执行。

## 2. 已接线命令(wired,共 43 组)

| 命令 | 行为 |
|------|------|
| `/model [spec]` | 切换模型与推理强度;无参列出 provider 真实模型清单 |
| `/vim` | 切换 Vim 输入模式 |
| `/status` | 当前会话配置、路由、后台监控与 token 用量(按模型统计) |
| `/usage` | 用量统计 |
| `/cost` | 费用统计 |
| `/effort <level>` | 设置推理强度(`low`/`medium`/`high`/…) |
| `/compact [focus]` | 请求压缩上下文,防止撞上下文上限(可附聚焦指示,如 `/compact focus on auth`) |
| `/goal <text>` | 进入目标模式;无参显示目标状态快照 |
| `/loop <secs> <cmd>` | 按间隔重复执行某条命令(本地调度,`/loop stop` 取消) |
| `/side [ls\|cancel <id>\|@<agent> <msg>\|<msg>]` | 发起旁路对话,或列出/取消运行中的 side-channel |
| `/btw <message>` | 侧边对话的别名 |
| `/agent [<name> [<prompt>]]` | 列出工作区/用户级 agent 档案,或通过 side-channel 唤起指定 agent |
| `/memories [project\|user\|session\|topics\|prefs]` | 查看各作用域记忆条目、话题与待审/生效用户偏好 |
| `/hooks [ls\|enable\|disable <name>]` | 查看已挂载生命周期 hook 并动态启停(持久化到设置) |
| `/title [title\|reset]` | 查看、设置自定义终端窗口标题/会话名,或恢复默认标题 |
| `/rewind` | 回退至指定历史 user turn(精确传 `to_turn_id`,rollout 先写 `.bak` 备份) |
| `/clear` | 清屏并确认开新对话 |
| `/delete` / `/rm-session` | 永久删除当前会话文件(带确认) |
| `/archive` | 归档当前会话 |
| `/rename <name>` | 重命名当前会话 |
| `/plan <goal>` | 发起 Plan mode 请求(先出 plan 草稿,审批后执行) |
| `/mode <mode>` | 切换工作模式(`auto`/`plan`/`prompt`/`bubble`) |
| `/permissions` | 轮换或查看权限模式 |
| `/exit-plan` / `/exitplan` | 退出 Plan mode(选择执行方式) |
| `/mention` / `/ref [path]` | 提及文件或切换引用模式 |
| `/copy` | 复制最后一条回复为 markdown |
| `/raw` | 切换原始滚动模式(便于终端选区复制) |
| `/init` | 在工作区创建 `AGENTS.md` |
| `/review` | 审查当前变更 |
| `/ide` | 切换/检查 IDE 上下文关联 |
| `/lsp` | 语言服务诊断状态(文档数 / 诊断条数 / server 名) |
| `/todo` | 查看 agent 当前待办清单 |
| `/ps` | 查看实时后台任务队列 |
| `/stop [id]` / `/clean` | 强杀指定或全部后台任务 |
| `/subagents` | 查看子代理 |
| `/personality` | 切换/查看人格档案设置 |
| `/retry` | 重发最近一条用户提示 |
| `/think` / `/thinking` | 切换思考块展示 |
| `/version` | 显示版本与 Git SHA |
| `/doctor` | 运行环境自检 |
| `/history` | 显示最近 user 提示历史 |
| `/files` | 列出工作区 Git 跟踪文件 |
| `/branch` | 列出或新建 Git 分支 |

## 3. 面板 / 浮层命令(panel,共 18 组)

| 命令 | 打开的面板 |
|------|------|
| `/diff` | git diff 面板(含未跟踪文件;Esc / Ctrl+T 关闭) |
| `/mcp` | MCP server 状态与精选目录选择器 |
| `/plugin` / `/plugins` | 已安装插件面板 |
| `/skills [reload]` | 实时 `SkillsCatalog` + 内置技能面板(`/skills reload` 立即重扫并通知引擎) |
| `/fork [name]` | 从历史 user prompt 处 fork 新子会话(支持直传新分支名) |
| `/new` | 新对话确认/启动面板 |
| `/resume` | 恢复已保存会话选择器 |
| `/help` / `?` | 命令参考与快捷键列表 |
| `/tasks` / `/agents` | 任务与后台队列、子代理面板 |
| `/split` | 子代理分屏快照视图 |
| `/prompt` | 会话提示词层选择(列出可用层 / 当前生效层) |
| `/debug-config` | 查看脱敏后的生效配置与实时运行状态(`popup_visible: false`,直输可用) |
| `/keymap` | 按键映射面板 |
| `/statusline` | 状态栏项配置选择器 |
| `/theme` | 语法高亮主题选择器 |
| `/image` / `/img` | 图片选择器浮层 |
| `/checkpoint` | 检查点快照选择器 |
| `/traces` | 最近 LLM trace span 浮层 |

## 4. 占位命令(placeholder,共 9 组)

以下命令被识别,但当前构建未接入分发,提交后显示「尚未接入分发」占位提示:

| 命令 | 预期用途 |
|------|------|
| `/experimental` | 实验特性开关 |
| `/approve` | 审批设置 |
| `/import` | 从外部 agent 导入配置与历史 |
| `/app` | 在 Desktop 应用中继续本会话 |
| `/pets` / `/pet` | 终端宠物 |
| `/logout` | 登出 |
| `/feedback` | 发送日志给维护者 |
| `/debug-m-drop` / `/debug-m-update` | 记忆调试 |

## 5. 未识别 / 门控隐藏命令(unrecognized,共 5 组)

以下命令在当前默认构建受平台/实验门控或未开放解析,提交不会被触发:
`/setup-default-sandbox`、`/sandbox-add-read-dir`、`/apps`、`/rollout`、`/test-approval`。

## 6. 退出命令

| 命令 | 行为 |
|------|------|
| `/exit` / `/quit` | 退出 TUI(进程退出码 0) |

## 7. 常用按键

以下按键行为由测试锁定(`tests/functional/test_keys.py`):

| 按键 | 行为 |
|------|------|
| `Enter` | 提交当前输入 |
| `Alt+Enter` | 换行(多行输入) |
| `Shift+Tab` | 轮换权限模式 |
| `Ctrl+O` | 复制最后一条回复 |
| `Ctrl+G` | 外部编辑器编辑输入(全屏模式自动离开 / 重进备用屏) |
| `Ctrl+R` | 搜索输入历史 |
| `↑` | 翻回上一条输入历史 |
| `Ctrl+A` | 光标到行首 |
| `Esc` | 关闭弹层 / 面板 / 选择器 |
| `Ctrl+T` | 关闭面板(diff / transcript / tasks 等) |
| 大段粘贴 | 分块粘贴保持连贯(bracketed-paste) |

Vim 模式(`/vim` 启用)下支持 normal 状态的 Vim 编辑键。
