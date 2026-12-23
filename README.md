# ZhuYe-CLI

<p align="center"><img src="res/main.jpg" alt="烛夜官方 logo" width="1024"></p>

<p align="center">“折烛夜一花，倾与二君子尝。”<br><sub>——《纂异记·嵩岳嫁女》</sub></p>

<p align="center">
  <b>中文</b> · <a href="README.en.md">English</a>
</p>

<p align="center">
  <a href="https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml"><img src="https://github.com/Asketisch/ZhuYe-CLI/actions/workflows/ci.yml/badge.svg" alt="CI 状态"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-blue?style=flat-square" alt="许可证：Apache-2.0"></a>
  <a href="#系统与架构支持"><img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-2ea44f?style=flat-square" alt="支持平台"></a>
  <a href="#系统与架构支持"><img src="https://img.shields.io/badge/arch-x86_64%20%7C%20arm64-2ea44f?style=flat-square" alt="支持架构"></a>
  <a href="https://github.com/Asketisch/ZhuYe-CLI/releases/latest"><img src="https://img.shields.io/github/downloads/Asketisch/ZhuYe-CLI/total?style=flat-square&label=release%20downloads" alt="Release 总下载量"></a>
  <a href="https://github.com/Asketisch/ZhuYe-CLI/stargazers"><img src="https://img.shields.io/github/stars/Asketisch/ZhuYe-CLI?style=flat-square&label=stars" alt="GitHub Stars"></a>
</p>

> 注意:本仓库所有代码注释、commit message、PR 描述仍**强制使用中文**(详见 [CONTRIBUTING.md](CONTRIBUTING.md))。

ZhuYe 的终端交互式客户端,面向终端 AI Agent 工作流,基于 [ratatui](https://github.com/ratatui-org/ratatui)。

本仓库**只包含 TUI 表现层**(`zhuye-cli` crate),agent 核心引擎(AgentThread / StateGraph / 工具 / 协议等)由 [ZhuYe](https://github.com/Asketisch/ZhuYe) 提供,通过 **git submodule** 复用。

## 核心能力

| 能力 | 能做什么 | 更多细节 |
|---|---|---|
| **终端原生的交互界面** | 基于 ratatui 的 TUI:流式回复与工具调用实时上屏,CJK 宽字符折行、markdown 渲染、主题与按键方案、全屏备用屏;引擎事件经唯一转换边界归约为 UI 状态 | [架构详解](docs/architecture.md) |
| **slash 命令与选择器** | `/` 唤起命令列表:模型与推理强度切换、Plan mode、目标与定时循环、会话 fork / rewind、上下文压缩、变更审查,以及 MCP / skills / plugins / hooks 管理面板 | [Slash 命令与按键](docs/slash-commands.md) |
| **TUI 与 headless 双形态** | 无子命令进 TUI;`exec` / `serve` / `mcp-serve` / `eval` / `capabilities` / `session` / `traces` / `plugin` / `mcp` 等 26 组子命令走 headless,执行完即退出,可直接进脚本与 CI | 见下文「CLI 子命令」 |
| **会话可恢复、可追溯** | 会话全程以 JSONL 落盘;`-c` / `-r N` / `--resume` 续跑,`/fork` 与 `/rewind` 分叉回溯,`session` / `traces` 子命令离线检索、导出与审计 | [配置参考](docs/configuration.md) |
| **扩展能力随引擎同步** | 插件(含预编译独立插件一键安装)、技能、MCP、LSP、Hooks 共用同一套配置与子命令;引擎新能力随 submodule 升级可用,experimental 特性全量开启 | 见下文「预编译插件」 |
| **行为级测试门禁** | 真二进制 + pty 的能力覆盖层断言「用户看到了什么、落了什么盘」;slash 命令 × 测试矩阵机械差集,新增命令漏测即 CI 失败 | [覆盖矩阵](tests/COVERAGE.md) |

## 家族项目

| 项目 | 简述 | 开源地址 |
|---|---|---|
| ZhuYe | AI agent 运行时框架 | https://github.com/Asketisch/ZhuYe |
| ZhuYe-Desktop | 跨平台的桌面端 ZhuYe Harness | https://github.com/Asketisch/ZhuYe-Desktop |
| ZhuYe-Plugins | 独立二进制插件与 WASM 示例仓库（浮动 `catalog` 索引发版） | https://github.com/Asketisch/ZhuYe-Plugins |

## 系统与架构支持

| 平台 | 预编译包([Releases](https://github.com/Asketisch/ZhuYe-CLI/releases)) | 系统沙箱 |
|---|---|---|
| **macOS** Apple Silicon (`arm64`) | `zhuye-cli-<version>-arm64-apple-darwin.tar.gz` | **Seatbelt** 沙箱完整支持 |
| **macOS** Intel (`x86_64`) | `zhuye-cli-<version>-x86_64-apple-darwin.tar.gz` | **Seatbelt** 沙箱完整支持 |
| **Linux** `x86_64` | `zhuye-cli-<version>-x86_64-unknown-linux-gnu.tar.gz`(glibc ≥ 2.34) | **Landlock ABI v3** 沙箱(需内核 ≥ 6.2 且启用 Landlock LSM) |
| **Windows** `x86_64` | `zhuye-cli-<version>-x86_64-pc-windows-msvc.zip` | 原生运行;**bash OS 文件/网络沙箱暂未接入**;CI `test (windows)` 当前为 experimental（见 `tests/COVERAGE.md` D33） |

预编译包随 `v*` tag 由 CI 在上述四个目标上并行构建,包内含二进制、`LICENSE` 与 `README.txt`;解压后把二进制放入 `PATH`:

```bash
tar xzf zhuye-cli-<version>-<triple>.tar.gz          # Windows 解压 .zip
install -m 0755 zhuye-cli-<version>-<triple>/zhuye-cli /usr/local/bin/zhuye-cli
zhuye-cli --help
```

- **其它系统与架构**(如 Linux `arm64`、Windows `arm64`):可使用 **Rust 1.89+**(edition 2024)从源码构建(`make build`),或用 `./scripts/build.sh --dist --target=<triple>` 交叉编译打包。
- **沙箱**由 ZhuYe 引擎提供,开关与配置见 [配置参考](docs/configuration.md)。

## 预编译插件

自 ZhuYe v0.1.28 起,所有独立二进制插件已统一迁移至 [ZhuYe-Plugins](https://github.com/Asketisch/ZhuYe-Plugins) 仓库,按 `<plugin>-v<version>` 独立发版并通过浮动 `catalog` Release(`plugins-index.json`)对外索引。本 CLI 可按本机平台自动查索引、选包、校验并安装:

```bash
zhuye-cli plugin install kms             # 裸名 = 从 ZhuYe-Plugins catalog 索引定位、校验 SHA256SUMS.txt 后直装
zhuye-cli plugin install-release shell   # 等价显式子命令;支持 --repo / --tag / --triple / --api-base / --scope
zhuye-cli plugin enable kms@inline       # 启用(写入 ~/.zhuye/config.toml),随 TUI 启动加载
```

| 插件 | 说明 | 发布方式 |
|---|---|---|
| **kms** | 本地 Markdown 知识库(多 wiki 分页、grep 检索、dream 洞见固化) | ZhuYe-Plugins 独立 Release |
| **shell** | 常驻交互式 shell 会话池(后台启动、增量读输出、stdin 写入、kill) | ZhuYe-Plugins 独立 Release |
| **git-tools** | git 工作流工具集(分支 / PR / diff 探测、checkpoint 快照与 Stop 自动存档) | ZhuYe-Plugins 独立 Release |
| **computer-use** | 屏幕截取与键鼠控制(xcap + enigo;macOS 需授予屏幕录制与辅助功能权限) | ZhuYe-Plugins 独立 Release |
| **memory-distill** | 端侧 GGUF 小模型记忆沉淀与两阶段语义整理(推荐 LFM2.5-350M-GGUF) | ZhuYe-Plugins 独立 Release |
| **code-search** / **browser** | 代码索引检索与浏览器控制扩展 | ZhuYe-Plugins(按索引 `hosts` / 平台矩阵) |

- 安装前强制校验同批发布的 `SHA256SUMS.txt`(缺清单 / 重复摘要 / 不一致一律拒绝)并交叉核对归档内 manifest `name`(不符即回滚);可设 `ZHUYE_GITHUB_TOKEN` 缓解匿名限流,用 `ZHUYE_PLUGIN_REPO` 或 `--repo` 覆写仓库,用 `ZHUYE_PLUGIN_API_BASE` 或 `--api-base` 覆写 API 根。
- 也可手动下载 `.tar.gz` 后执行 `zhuye-cli plugin install <archive>.tar.gz` 直装;Windows `.zip` 需先解压再安装目录。
- 插件目录与发布矩阵以 [ZhuYe-Plugins](https://github.com/Asketisch/ZhuYe-Plugins) 为准。

## 仓库关系

```
ZhuYe (核心引擎,submodule 提供方)
  └─ crates/{protocol,abilities,resources,orchestration,integrations,runtime}
  └─ core (zhuye_core, AgentThread + StateGraph)

ZhuYe-CLI (本仓库)  ──submodule──► ZhuYe
  └─ crates/zhuye-cli (ratatui 交互界面 + 事件循环)
  └─ zhuye-cli 二进制 (终端入口)
```

## 快速开始

> 环境要求:从源码构建需要 **Rust 1.89+**(edition 2024;`rust-toolchain.toml` 锁定 stable,MSRV 见根 `Cargo.toml` `rust-version`)。想直接使用可下载预编译包,见 [系统与架构支持](#系统与架构支持)。

### 1. 一分钟离线体验

不联网、不耗费额度,用内置的 mock provider 把 TUI 跑起来:

```bash
# 1. 克隆(带 submodule)
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI

# 2. 构建
make build

# 3. 在空目录里用 mock 模型启动(不读任何 API Key,回复为固定文案)
CLI="$PWD/target/release/zhuye-cli"
mkdir -p /tmp/zhuye-demo && cd /tmp/zhuye-demo
ZHUYE_MODEL=mock/mock-1 "$CLI"
```

> **为什么要换到空目录**:回合收尾前,默认启用的 verification Stop hook 会执行项目的验证命令 —— 在代码仓库里可能很重(本仓库即 `cargo test`)。headless 形态同理,它同样离线可用,事件以 JSONL 流输出到 `stdout`、日志输出到 `stderr`:
>
> ```bash
> ZHUYE_MODEL=mock/mock-1 "$CLI" exec "hello"
> ```

### 2. 配置 LLM provider(二选一)

```bash
#    方式一:环境变量(组 id 为 anthropic / openai 时 env 兜底)
export ANTHROPIC_API_KEY=sk-ant-...
#    方式二:~/.zhuye/config.toml 声明 [[model_group]](v2 唯一接入单元,
#    旧格式 [anthropic]/[openai] 读入时自动迁移;详见 docs/configuration.md)
```

### 3. 运行

```bash
make run
# 或直接:
./target/release/zhuye-cli
```

`make install`(或 `./scripts/install.sh --local`)可把二进制装进 `PATH`。

## TUI 启动参数

无子命令默认启动 TUI。常用参数(完整列表见 `zhuye-cli --help`):

```bash
zhuye-cli [--cwd PATH] [--prompt TEXT] [--agent NAME] [--prompt-profile NAME]
            [-i PATH]... [--plugin PATH]... [--disable-plugin ID]...
            [--plugin-profile standard|pure] [-c] [-r N] [--resume ID]
            [--plan-mode | --full-auto] [--fullscreen] [--auto-root]
            [--ephemeral-tasks] [--ephemeral-teams]

# 示例
zhuye-cli --prompt "帮我重构这个模块"      # 直接带 prompt 启动
zhuye-cli --agent reviewer --prompt "审查当前分支"  # 指定 agent 档案与首轮任务
zhuye-cli --prompt-profile concise        # 启用会话 prompt-profile 层
zhuye-cli -i ./diagram.png --prompt "分析图" # 附加图片启动(或预先挂载到输入栏)
zhuye-cli --plugin ./my-plugin            # 额外加载本地插件目录
zhuye-cli --disable-plugin plan-mode      # 按 id 禁用内置插件(可多次传递)
zhuye-cli --plugin-profile pure           # 纯净预设(只启用基座必需插件与显式放行项;别名 --profile)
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

带子命令走 headless 路径,执行完即退出,不进 TUI。现已对齐引擎全部 26 组子命令:

- **会话与自动化引擎**:`exec`(非交互单次/流式执行)、`serve`(HTTP API 服务)、`mcp-serve`(stdio 自暴露只读 MCP Server)、`eval`(离线评测:`score`/`scenario`/`vcr-check`)、`capabilities`(协议线格式能力清单)、`login`(API Key/端点配置与校验)、`init`(初始化工作区 `AGENTS.md`)、`update`(自更新)、`version`
- **模型、配置与安全**:`models`、`config`(`show`/`get`/`set`/`unset`/`edit`/`doctor`)、`secrets`(`set`/`list`/`delete`)、`doctor`(含 `--dump-config`)、`security`(`audit`/`audit-verify`)、`preference`(`ls`/`accept`/`reject`/`forget`)
- **扩展与集成**:`plugin`(含 `install-release` / `show` / `--scope project` / `marketplace`)、`skill`(`install`/`lock`/`verify-lock`)、`mcp`(含 `auth`/`serve`)、`lsp`、`hooks`(`ls`/`disable`/`enable`)、`workspace`(`clone`/`ls`)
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
make run-fast       # release-fast 构建并启动(无 LTO、仅自有 crate 增量)
make test           # cargo test --workspace
make test-fast      # nextest 加速(需 cargo-nextest)
make test-suite     # 全功能测试套件(能力覆盖层 + Rust 编译面 + 覆盖自审)
make test-suite-fast # 只跑能力覆盖层(跳过 cargo 编译面)
make test-e2e-gateway # 真实 HTTP/SSE 全链路网关门禁(本地假 provider,8 组 21 场景,零 token)
make coverage-audit # 覆盖自审:slash 命令 × 测试矩阵的差集核对(有缺口即失败)
make verify-all     # 本地全量顺序测试(不触发 GitHub Actions;参数经 ARGS 透传,如 ARGS="--dry-run")
make check-fast C=zhuye-cli   # 单 crate 快速类型检查
make dist           # 构建 + 打包当前平台分发包(tar.gz/zip)到 dist/
make install        # 安装到 /usr/local/bin(或 ~/.local/bin,见 scripts/install.sh)
make help           # 全部 target
```

**测试入口**(`tests/` 目录集中存放全部测试脚本,分层说明见 [tests/README.md](tests/README.md)):

| 脚本 | 测什么 | 是否调用真实模型 | 说明与输出 |
|---|---|---|---|
| `./tests/run_all.sh`(或分项 `functional` / `rust` / `audit`) | 能力覆盖层 + Rust 编译面 + 覆盖自审 | 否(`mock/mock-1`,零费用) | CI 必过门禁 |
| `./tests/run_all.sh e2e-gateway` | 真实 HTTP/SSE 全链路:8 组 21 个场景 | 否(本地假 provider,零 token) | 同为 CI 门禁 |
| `./tests/run_all.sh live` | 真实模型下的完整链路(Plan mode / 子代理 / `/goal` / `/loop`) | 是(需配凭据与配额) | 手动回归;未设 `ZHUYE_LIVE=1` 时跳过、不发请求 |

- `./scripts/build.sh --fast` 用 `release-fast` profile(无 LTO,增量只给 `zhuye-cli`)。
- 本地快速回路:`ZHUYE_TEST_PROFILE=release-fast ./tests/run_all.sh functional`;
  默认与 `make release-check` 固定 release(发布同款 fat-LTO 产物)。
- `./scripts/verify_all.sh`(= `make verify-all`)把上述入口连同 CI 同口径编译面、本机打包与产物审查、
  Docker 跨平台检验、Nightly 离线项(性能 / 长稳 / 版本差分)串成 10 个阶段的顺序链,
  **不触发 GitHub Actions、不推 tag**;`--list` 看阶段,`--dry-run` 预览,`--ci-only` 只对齐 CI,
  `--no-docker` 跳过容器阶段,失败给出 `--from` 续跑命令,日志写 `target/verify-all/`。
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

| 分类 | 文档 | 内容 |
|---|---|---|
| 架构 | [docs/architecture.md](docs/architecture.md) | 架构详解:表现层分层、事件循环与 UiState、协议投影、submodule 引擎关系 |
| 用法 | [docs/slash-commands.md](docs/slash-commands.md) | slash 命令全量参考(含运行时结局)与 TUI 常用按键 |
| 用法 | [docs/configuration.md](docs/configuration.md) | 配置参考:`~/.zhuye/` 数据目录、config.toml、启动参数、环境变量 |
| 引擎 | [ZhuYe 文档](https://github.com/Asketisch/ZhuYe/tree/main/docs) | 引擎侧参考:CLI、SDK、配置、插件、工具与 Hooks(模型路由、记忆、沙箱等能力细节) |
| 研发 | [docs/development.md](docs/development.md) | 开发指南:构建、测试分层、验证矩阵 |
| 研发 | [docs/release.md](docs/release.md) | 发版流程:发版前审查、CHANGELOG 约定、打包与安装 |
| 研发 | [tests/COVERAGE.md](tests/COVERAGE.md) | 功能覆盖矩阵:能力 × 覆盖层映射 |
| 贡献 | [CONTRIBUTING.md](CONTRIBUTING.md) | 贡献指南(中文注释规范、submodule 工作流、PR 要求) |
| 贡献 | [AGENTS.md](AGENTS.md) | AI 助手项目说明(强制中文注释规范 + 测试脚本强制要求的原文) |
| 记录 | [CHANGELOG.md](CHANGELOG.md) | 变更日志 |

## 社区与安全

- [CONTRIBUTING.md](CONTRIBUTING.md) — 如何贡献代码
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) — 行为准则
- [SECURITY.md](SECURITY.md) — 漏洞披露策略
- [GitHub Issues](https://github.com/Asketisch/ZhuYe-CLI/issues) — Bug 报告与功能请求

## 致谢 / 第三方归属

本项目基于以下开源工作构建(完整归因见 [NOTICE](NOTICE)):

- [ZhuYe](https://github.com/Asketisch/ZhuYe) — 核心引擎(Apache-2.0),通过 git submodule 引入
- [nornagon/ratatui](https://github.com/nornagon/ratatui) 与 [nornagon/crossterm](https://github.com/nornagon/crossterm) — 暴露 unstable features 的 fork(MIT)

## 许可

本项目采用 [Apache-2.0](LICENSE) 协议。仓库地址:<https://github.com/Asketisch/ZhuYe-CLI>。
