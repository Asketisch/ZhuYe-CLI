# ZhuYe-CLI

<p align="center">“折烛夜一花，倾与二君子尝。”<br><sub>——《纂异记·嵩岳嫁女》</sub></p>

<p align="center">
  <b>中文</b> · <a href="README.en.md">English</a>
</p>

[![CI](https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml/badge.svg)](https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.89%20%7C%20edition%202024-orange.svg)](Cargo.toml)

> 注意:本仓库所有代码注释、commit message、PR 描述仍**强制使用中文**(详见 [CONTRIBUTING.md](CONTRIBUTING.md))。

<p align="center"><img src="res/main.jpg" alt="烛夜官方 logo" width="1024"></p>

ZhuYe 的终端交互式客户端,面向终端 AI Agent 工作流,基于 [ratatui](https://github.com/ratatui-org/ratatui)。

本仓库**只包含 TUI 表现层**(`zhuye-cli` crate),agent 核心引擎(AgentThread / StateGraph / 工具 / 协议等)由 [ZhuYe](https://github.com/Asketisch/ZhuYe) 提供,通过 **git submodule** 复用。

## 家族项目

| 项目 | 简述 | 开源地址 |
|---|---|---|
| ZhuYe | AI agent 运行时框架 | https://github.com/Asketisch/ZhuYe |
| ZhuYe-Desktop | 跨平台的桌面端 ZhuYe Harness | https://github.com/Asketisch/ZhuYe-Desktop |

## 仓库关系

```
ZhuYe (核心引擎,submodule 提供方)
  └─ crates/{protocol,abilities,resources,orchestration,integrations,runtime}
  └─ zhuye-core (AgentThread + StateGraph)

ZhuYe-CLI (本仓库)  ──submodule──► ZhuYe
  └─ crates/zhuye-cli (ratatui 交互界面 + 事件循环)
  └─ zhuye-cli 二进制 (终端入口)
```

## 快速开始

```bash
# 1. 克隆(带 submodule)
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI

# 2. 构建
make build

# 3. 配置 LLM provider(二选一)
#    方式一:环境变量(组 id 为 anthropic / openai 时 env 兜底)
export ANTHROPIC_API_KEY=sk-ant-...
#    方式二:~/.zhuye/config.toml 声明 [[model_group]](v2 唯一接入单元,
#    旧格式 [anthropic]/[openai] 读入时自动迁移;详见 docs/configuration.md)

# 4. 运行
make run
# 或直接:
./target/release/zhuye-cli
```

Rust 版本由 `rust-toolchain.toml` 锁定(stable,edition 2024;MSRV 1.89 见根 `Cargo.toml` `rust-version`)。

## TUI 启动参数

无子命令默认启动 TUI。常用参数(完整列表见 `zhuye-cli --help`):

```bash
zhuye-cli [--cwd PATH] [--prompt TEXT] [--agent NAME] [--prompt-profile NAME]
            [-i PATH]... [--plugin PATH]... [-c] [-r N] [--resume ID]
            [--plan-mode | --full-auto] [--fullscreen] [--auto-root]
            [--ephemeral-tasks] [--ephemeral-teams]

# 示例
zhuye-cli --prompt "帮我重构这个模块"      # 直接带 prompt 启动
zhuye-cli --agent reviewer --prompt "审查当前分支"  # 指定 agent 档案与首轮任务
zhuye-cli --prompt-profile concise        # 启用会话 prompt-profile 层
zhuye-cli -i ./diagram.png --prompt "分析图" # 附加图片启动(或预先挂载到输入栏)
zhuye-cli --plugin ./my-plugin            # 额外加载本地插件目录
zhuye-cli --resume sess_abc123            # 恢复指定 session
zhuye-cli -c                              # 继续上一次会话
zhuye-cli -r 2                            # 恢复最近第 2 个 session
zhuye-cli --plan-mode                     # 以 Plan mode 启动
zhuye-cli --full-auto                     # 完全托管模式(Bubble,非高危自动放行;别名 --yolo)
zhuye-cli --fullscreen                    # 全屏模式(备用屏;也可用 ZHUYE_CLI_FULLSCREEN=1)
zhuye-cli --cwd /path/to/project          # 指定工作目录
```

## TUI 内 slash 命令

输入 `/` 弹出命令列表。常用命令:

| 命令 | 说明 |
|------|------|
| `/model` | 切换模型与推理强度 |
| `/status` / `/usage` | 查看会话配置 / token 用量 |
| `/plan` | 进入 Plan mode(先出 plan 草稿,审批后执行) |
| `/goal` | 设置/查看长任务目标 |
| `/loop <secs> <cmd>` | 按间隔重复执行命令(`/loop stop` 取消) |
| `/fork [name]` | 打开 fork/rewind 选择器或按指定名称 fork 会话 |
| `/rename <name>` | 重命名当前 session |
| `/resume` / `/archive` / `/delete` | 恢复 / 归档 / 删除会话 |
| `/compact [focus]` | 压缩上下文(可附聚焦指示,如 `/compact focus on auth`) |
| `/review` | 审查当前变更 |
| `/mcp` / `/skills [reload]` / `/plugins` / `/hooks` | 管理扩展能力(`/hooks ls\|enable\|disable <name>`) |
| `/memories` / `/agent` / `/side` | 检查记忆作用域、agent 档案与旁路对话(`/side ls\|cancel`) |
| `/title [name\|reset]` / `/debug-config` | 设置终端标题 / 查看脱敏运行时配置与状态 |
| `/theme` / `/keymap` / `/vim` | 外观与按键 |
| `/quit` | 退出 |

## CLI 子命令

带子命令走 headless 路径,执行完即退出,不进 TUI。现已对齐引擎全部 23 组子命令:

- **会话与自动化引擎**:`exec`(非交互单次/流式执行)、`serve`(HTTP API 服务)、`login`(API Key/端点配置与校验)、`init`(初始化工作区 `AGENTS.md`)、`update`(自更新)、`version`
- **模型、配置与安全**:`models`、`config`(`show`/`get`/`set`/`unset`/`edit`/`doctor`)、`secrets`(`set`/`list`/`delete`)、`doctor`(含 `--dump-config`)、`security`(`audit`)、`preference`(`ls`/`accept`/`reject`/`forget`)
- **扩展与集成**:`plugin`(含 `marketplace`)、`skill`、`mcp`、`lsp`、`hooks`(`ls`/`disable`/`enable`)、`workspace`(`clone`/`ls`)
- **编排与遥测**:`task`(含 `team`)、`pipeline`(`run`/`team`)、`discussion`(`run`/`ls`)、`session`、`traces`

### `session`(本地 session 管理)

```bash
# 列本地 session(支持 --limit/-n、--model 子串过滤)
zhuye-cli session ls -n 20
zhuye-cli session ls --model anthropic

# 看某 session 元数据 + 前 5 条消息预览 + 累计 tokens/cost
zhuye-cli session show <id-or-prefix>

# 删除 session(--yes 跳过确认)
zhuye-cli session rm <id> --yes

# fork 父会话截至当前的完整历史到新子会话
zhuye-cli session fork <id> --branch my-branch
# fork 后打印 child id,提示:
#   Resume with: zhuye-cli --resume <child_id> "..."

# 给会话设置人可读名(写到 ~/.zhuye/sessions/_names/<id>.name)
zhuye-cli session rename <id> "my session name"

# 导出为 markdown(无 --out 打印 stdout)
zhuye-cli session export <id>
zhuye-cli session export <id> --out session.md
```

`<id>` 支持完整 UUID 或前 8 字符前缀(唯一命中)。

### `traces`(本地 LLM 调用记录)

```bash
# 列 traces(每个 session 一行:session_id / title / calls / last / model)
zhuye-cli traces ls -n 20

# 看某 session 的逐条 LLM 调用详情(model / latency / usage / request+response 摘要)
zhuye-cli traces show <id-or-prefix>
```

数据来自 `~/.zhuye/traces/model-io-sess_<session_id>.jsonl`(由 zhuye-telemetry 写入)。

### `preference`(用户偏好审批门)

模型在会话中经 `preference` 工具观察到的用户偏好(如「喜欢简短回答」)
默认 **pending:不注入、不生效**。本命令是唯一的确认入口 —— 模型不能
自我确认。确认后的 active 偏好注入后续会话的 system prompt。

```bash
# 列全部偏好与状态(pending 待确认 / active 生效 / rejected 已拒绝)
zhuye-cli preference ls

# 确认(pending → active,下一轮对话生效)
zhuye-cli preference accept <key>

# 拒绝(该 key 不再被学习)
zhuye-cli preference reject <key>

# 删除(「忘掉这条」)
zhuye-cli preference forget <key>
```

状态持久化在 `~/.zhuye/preferences.json`(与 TUI 的 preference 工具、
注入侧三方共用同一份文件)。人格档案另行手写 `<workspace>/.zhuye/persona.toml`
或 `~/.zhuye/persona.toml`(工作区优先),`[active].persona = false`
可整体关闭注入。

## 构建、测试与发布

```bash
make build          # release 构建(LTO)
make test           # cargo test --workspace
make test-fast      # nextest 加速(需 cargo-nextest)
make test-suite     # 全功能测试套件(能力覆盖层 + Rust 编译面 + 覆盖自审)
make test-suite-fast # 只跑能力覆盖层(跳过 cargo 编译面)
make test-e2e-gateway # 真实 HTTP/SSE 全链路网关门禁(本地假 provider,8 组 20 场景,零 token)
make coverage-audit # 覆盖自审:slash 命令 × 测试矩阵的差集核对(有缺口即失败)
make check-fast C=zhuye-cli   # 单 crate 快速类型检查
make dist           # 构建 + 打包当前平台分发包(tar.gz/zip)到 dist/
make install        # 安装到 /usr/local/bin(或 ~/.local/bin,见 scripts/install.sh)
make help           # 全部 target
```

- `./scripts/build.sh --fast` 用 `release-fast` profile(无 LTO,增量编译快)。
- `tests/` 目录集中存放全部测试脚本(分层说明见 `tests/README.md`,功能覆盖矩阵见 `tests/COVERAGE.md`):`./tests/run_all.sh` 一键跑离线全量(能力覆盖层 + Rust 编译面 + 覆盖自审),`./tests/run_all.sh e2e-gateway` 以本地多方言 HTTP/SSE 网关跑通 8 组 20 个全链路场景(零 token),`./tests/run_all.sh live` 是本地 live 端到端脚本(真实 LLM + 真实工具),手动回归 Plan mode / 子代理 / `/goal` / `/loop` 等完整链路。
- 能力覆盖层用 **真二进制 + pty** 驱动,断言「用户真的看到了什么、真的落了什么盘」;`tests/tools/coverage_audit.py` 会机械核对「声明的 slash 命令」与「已测的命令」——新增命令忘了加用例,CI 直接红。
- CI(`.github/workflows/release.yml`)仅在 `v*` tag 时于 macOS/Linux/Windows 并行构建分发包,需递归 checkout submodule。

## 升级核心

ZhuYe 是 submodule。升级核心到最新:

```bash
git submodule update --remote zhuye-agent
git add zhuye-agent
git commit -m "chore: bump zhuye-agent submodule"
```

本地联调核心改动:在 ZhuYe 仓库改代码 → `git push` → 本仓库 `git submodule update --remote`。完整流程(含分支切换、指针记录)见 [CONTRIBUTING.md](CONTRIBUTING.md) 的「submodule 工作流」小节。

## 文档

| 文档 | 内容 |
|------|------|
| [docs/architecture.md](docs/architecture.md) | 架构详解:表现层分层、事件循环与 UiState、协议投影、submodule 引擎关系 |
| [docs/slash-commands.md](docs/slash-commands.md) | slash 命令全量参考(含运行时结局)与 TUI 常用按键 |
| [docs/configuration.md](docs/configuration.md) | 配置参考:`~/.zhuye/` 数据目录、config.toml、启动参数、环境变量 |
| [docs/development.md](docs/development.md) | 开发指南:构建、测试分层、验证矩阵 |
| [docs/release.md](docs/release.md) | 发版流程:发版前审查、CHANGELOG 约定、打包与安装 |
| [CONTRIBUTING.md](CONTRIBUTING.md) | 贡献指南(中文注释规范、submodule 工作流、PR 要求) |
| [AGENTS.md](AGENTS.md) | AI 助手项目说明(强制中文注释规范 + 测试脚本强制要求的原文) |
| [CHANGELOG.md](CHANGELOG.md) | 变更日志 |

## 社区与安全

- [CONTRIBUTING.md](CONTRIBUTING.md) — 如何贡献代码
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — 行为准则
- [SECURITY.md](SECURITY.md) — 漏洞披露策略
- [GitHub Discussions](https://github.com/Asketisch/ZhuYe-CLI/discussions) — 提问与讨论
- [GitHub Issues](https://github.com/Asketisch/ZhuYe-CLI/issues) — Bug 报告与功能请求

## 致谢 / 第三方归属

本项目基于以下开源工作构建(完整归因见 [NOTICE](NOTICE)):

- [ZhuYe](https://github.com/Asketisch/ZhuYe) — 核心引擎(Apache-2.0),通过 git submodule 引入
- [nornagon/ratatui](https://github.com/nornagon/ratatui) 与 [nornagon/crossterm](https://github.com/nornagon/crossterm) — 暴露 unstable features 的 fork(MIT)
