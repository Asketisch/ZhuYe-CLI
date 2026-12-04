# ZhuYe-CLI 用户使用手册

<p align="center">  <b>中文</b> · <a href="README.en.md">English</a>  </p>

> 欢迎阅读 **ZhuYe-CLI（烛夜终端客户端）** 完整用户使用手册。本手册全面覆盖 ZhuYe-CLI 的全部功能、工作流、TUI 交互、Slash 命令、Headless CLI 子命令、模型路由与配额调度、内置工具与安全沙箱、插件 / MCP / LSP 集成以及配置与排障细节。

## 适用范围与设计定位

ZhuYe-CLI 是面向终端 AI Agent 工作流的交互式客户端，采用 **TUI 表现层 + 核心引擎（`zhuye-agent` submodule）** 分层架构：

- **交互式 TUI（默认入口）**：不带子命令直接运行 `zhuye-cli` 进入终端交互界面（基于 `ratatui` + `crossterm`），默认使用行内视口（Inline Viewport）保留终端原生滚动历史，也可切换为全屏备用屏模式（`--fullscreen`）。
- **Headless CLI（无头子命令）**：携带 `session`、`traces`、`preference`、`discussion`、`workspace`、`security` 子命令时直接执行并在完成后退出，不启动 TUI。
- **内置引擎能力**：文件操作、终端沙箱执行、Plan Mode、Goal Mode、多智能体与子代理编排、提示词外置库、跨会话记忆、Skills 渐进披露、Model Routing v2、Smart Switch 钱包配额轮询、MCP 与 LSP 客户端等全部内置就绪。

> **关于本文档的精确性说明**：本手册严格基于当前代码库实现编写。对于当前构建中尚未接入的占位命令（`placeholder`）、未识别命令（`unrecognized`）或需显式开启（`opt-in`）的特性，均会在对应章节如实标注，并提供可行的替代路径。

---

## 手册目录

| 章节 | 文件 | 核心内容 |
|---|---|---|
| 第 1 章 | [安装、构建与快速上手](01-installation-and-quickstart.md) | 系统前置要求、源码编译与安装、首次配置模型、启动参数全集、首屏界面导览 |
| 第 2 章 | [TUI 界面、编辑器与快捷键](02-tui-workspace-and-keyboard.md) | 行内/全屏视口、双行 HUD 状态栏、多行编辑、大段粘贴、`@`/`$` 补全、Vim 模式、外部编辑器、浮层面板、鼠标与主题/无障碍 |
| 第 3 章 | [Slash 命令全量百科](03-slash-commands.md) | 命令弹窗与双分发通道、全部已接线命令详述、面板命令、占位/未识别命令清单与替代方案、自定义 Slash 命令 |
| 第 4 章 | [模型接入、智能路由、配额与缓存优化](04-models-routing-and-quotas.md) | `[[model_group]]` 模型组、免费模型动态发现、多凭据池、`model-routing` v2 分级路由、`smart-switch` 钱包监控、上下文压缩与缓存保温 |
| 第 5 章 | [核心工作流、内置工具与后台调度](05-agent-workflows-and-tools.md) | 28 个核心内置工具详解、并发与溢出预算、Plan Mode、Goal Mode、`/side` 旁路对话、`background-watch`、`/loop`、`cron` 与 Autopilot |
| 第 6 章 | [多 Agent 协作、子代理与讨论编排](06-multi-agent-and-orchestration.md) | 自定义 Agent、子代理 `call_<role>`（同步/异步/续派/血缘）、独立子代理模型、Coordinator 工作树隔离、多 Agent 讨论（`discussion`） |
| 第 7 章 | [提示词库、记忆系统、Skills 与个性化](07-prompts-memory-skills-and-persona.md) | `AGENTS.md` 项目规范、3 层外置提示词库与 `/prompt`、Persona 人格档案与 Preference 审批门、Markdown/SQLite 跨会话记忆、Skills 渐进披露 |
| 第 8 章 | [权限管控、OS 沙箱、Hooks 与安全防护](08-permissions-sandbox-hooks-and-security.md) | 三层工具管控、工作模式轮换与 `[S]cope` 精确授权、`permissions.toml` 规则引擎、macOS Seatbelt / Linux Landlock+seccomp、注入守卫与脱敏、Hooks 与安全审计 |
| 第 9 章 | [插件生态、MCP 与 LSP 集成](09-plugins-mcp-and-lsp.md) | 13 个内置/门控插件清单与配置、外部插件与市场、MCP 客户端（stdio/HTTP/SSE + OAuth + 工具热同步）、LSP 诊断集成 |
| 第 10 章 | [Headless CLI、会话管理与可观测性](10-headless-cli-sessions-and-telemetry.md) | `session`/`traces`/`preference`/`discussion`/`workspace`/`security` 全子命令详解、会话落盘与跨天恢复、Traces/OTLP/Langfuse 与日志 |
| 第 11 章 | [全量配置速查、环境变量、热重载与排障](11-configuration-and-troubleshooting.md) | `~/.zhuye/config.toml` 全节模板、热重载生效范围表、环境变量大全、数据目录结构图、高频问题排查 |

---

## 极速速查（30 秒上手）

```bash
# 1. 克隆并构建
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
make build

# 2. 配置 API Key（或使用离线 mock 模式体验）
export ANTHROPIC_API_KEY="sk-ant-..."
# 或离线零网络体验：
# export ZHUYE_MODEL=mock/mock-1

# 3. 启动交互式 TUI
./target/release/zhuye-cli

# 4. 常用启动方式
zhuye-cli --cwd /path/to/project        # 指定工作目录
zhuye-cli -c                            # 继续最近一次会话
zhuye-cli --plan-mode                   # 以只读规划模式启动
zhuye-cli --full-auto                   # 完全托管模式（非高危自动放行）
zhuye-cli --fullscreen                  # 全屏备用屏模式

# 5. 常用 Headless 管理命令
zhuye-cli session ls                    # 列出历史会话
zhuye-cli session export <id> -o out.md # 导出会话为 Markdown
zhuye-cli traces ls                     # 查看本地 LLM 调用记录
zhuye-cli preference ls                 # 查看待确认的用户偏好
```

---

## 数据目录速览

ZhuYe-CLI 的用户级持久化数据默认保存在 `~/.zhuye/`（可通过 `ZHUYE_HOME` 环境变量整体重定向），工作区级配置保存在 `<workspace>/.zhuye/`：

```text
~/.zhuye/
├── config.toml              # 主配置（支持热重载）
├── permissions.toml         # 运行期持久化权限规则（always-allow）
├── preferences.json         # 学习到的用户偏好（pending / active / rejected）
├── persona.toml             # 全局人格档案（工作区同名文件优先）
├── AGENTS.md                # 全局指令文件（可选）
├── prompt_history.jsonl     # 输入历史（供 ↑/↓ 与 Ctrl+R 使用）
├── theme                    # 持久化主题 id（dark / light / no-color）
├── sessions/                # 会话 JSONL 与 _names/<id>.name
├── traces/                  # model-io-*.jsonl 与 span-log/
├── activity/                # activity.jsonl 审计日志
├── logs/                    # tui-YYYY-MM-DD.log 运行日志
├── session-notes/           # 会话笔记 JSONL
├── prompts/                 # 用户级提示词覆盖层（*.md）
├── commands/                # 用户级自定义 slash 命令（*.md）
├── agents/                  # 用户级主 Agent 定义（*.md）
├── subagents/               # 用户级子代理定义（*.md）
├── skills/                  # 用户级技能包（<name>/SKILL.md）
└── plugins/                 # 插件缓存与 installed_plugins.json

<workspace>/.zhuye/
├── plan/                    # Plan Mode 计划草稿（*.md）
├── prompts/                 # 工作区级提示词层（*.md）
├── commands/                # 工作区级自定义 slash 命令（*.md）
├── agents/                  # 工作区级主 Agent 定义（*.md）
├── subagents/               # 工作区级子代理定义（*.md）
├── skills/                  # 工作区级技能包（<name>/SKILL.md）
├── permissions.toml         # 工作区级权限规则（优先于用户级）
├── persona.toml             # 工作区级人格档案（优先于用户级）
└── spill/                   # 超长工具输出溢出文件（供 read 分页读回）
```
