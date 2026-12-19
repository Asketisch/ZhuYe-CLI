# AGENTS.md

> 本文件是本仓库的 AI 助手说明(原 `CLAUDE.md`,2026-10 起改名)。
> submodule 侧的同名文件见 `zhuye-agent/AGENTS.md`,两者结构对标。

## 项目概览

ZhuYe-CLI — ZhuYe 的终端交互式客户端(ratatui + crossterm),面向终端 AI Agent 工作流。

- 单 crate workspace:仅 `crates/zhuye-cli`(lib `zhuye_cli` + thin binary `zhuye-cli`)
- 核心引擎(AgentThread / StateGraph / 工具 / 协议)由 `zhuye-agent/` **git submodule** 提供,
  本 crate 只负责表现层:事件循环、布局、渲染、协议事件适配
- Rust stable,edition 2024,MSRV 1.89(根 `Cargo.toml` `rust-version` 声明;`rust-toolchain.toml` 锁 stable)
- 用户数据目录:`~/.zhuye/`(config.toml / sessions/ / traces/);Plan 草稿写 `<workspace>/.zhuye/plan/`

## AGENTS.md 体系导航

本仓库的目录级契约按「渐进式披露」分层:根篇(本篇)恒在上下文只做导航与全局约定,
具体目录的本地契约在就近的分层篇里,用户向系统说明在 `docs/`(中英双语)。
**修改任何目录前,先读该目录(或其所在 crate 篇)的 AGENTS.md。**

| 想了解什么 | 读哪个 AGENTS.md |
|---|---|
| slash 命令注册表与唯一解析边界(`SlashCommandId` / `parse_slash` / 权威 JSON 导出;渲染看 `history_render`、执行看 `tui`、门禁看 `tests`) | [crates/zhuye-cli/src/slash/](crates/zhuye-cli/src/slash/AGENTS.md) |
| 历史行渲染 / statusline / cells / marker / notify | [crates/zhuye-cli/src/history_render/](crates/zhuye-cli/src/history_render/AGENTS.md) |
| 事件循环 / 按键路由 / UiState / 协议投影 / slash 执行分发 | [crates/zhuye-cli/src/tui/](crates/zhuye-cli/src/tui/AGENTS.md) |
| 呈现原语(vendored 上游 / 换行 / composer / 快照) | [crates/zhuye-cli/src/tui_core/](crates/zhuye-cli/src/tui_core/AGENTS.md) |
| headless 子命令(exec / serve / mcp-serve / eval / capabilities / plugin / skill / mcp / config / hooks / task / pipeline / session 等 26 组 / clap 路由) | [crates/zhuye-cli/src/cli/](crates/zhuye-cli/src/cli/AGENTS.md) |
| 构建面 / 依赖 / feature / bootstrap / 桩层 / picker | [crates/zhuye-cli/](crates/zhuye-cli/AGENTS.md) |
| 测试分层 / 组字母 / coverage-audit / CI 门禁 | [tests/](tests/AGENTS.md) |
| 构建 / 发版 / 安装脚本 / 本地全量顺序测试(`verify_all`) | [scripts/](scripts/AGENTS.md) |
| 架构与系统说明(用户向,中英双语) | [docs/architecture.md](docs/architecture.md) · [README 文档表](README.md)(外链) |
| 核心引擎(submodule,只读消费) | [zhuye-agent/AGENTS.md](zhuye-agent/AGENTS.md)(外链,展开见下方「submodule 侧索引」) |
| 贡献流程 / submodule 升级 | [CONTRIBUTING.md](CONTRIBUTING.md)(外链) |
| 错题沉淀 / 复盘水位线（返工教训与证据） | [LESSONS.md](LESSONS.md) |
| 第三方来源与许可证 | [NOTICE](NOTICE)(外链) |

**submodule 侧索引(只读)**:`zhuye-agent/` 内已落地同构的分层 AGENTS.md 体系
(6 层篇 + 8 crate 篇 + 4 顶层目录篇)。本仓库只读消费、**勿在其内修改**;
升级 submodule 指针时,按此表定位受影响的引擎契约篇再核对消费点:

| 想了解什么(引擎侧) | 读 `zhuye-agent/` 内哪篇 |
|---|---|
| 协议契约:Op / EventMsg / Item / Submission | [crates/protocol/](zhuye-agent/crates/protocol/AGENTS.md) · [protocol/](zhuye-agent/crates/protocol/protocol/AGENTS.md) |
| 能力原语:模型 / 工具 / hook | [crates/abilities/](zhuye-agent/crates/abilities/AGENTS.md) · [llm/](zhuye-agent/crates/abilities/llm/AGENTS.md) · [tools/](zhuye-agent/crates/abilities/tools/AGENTS.md) · [hooks/](zhuye-agent/crates/abilities/hooks/AGENTS.md) |
| 资源层:配置 / 权限 / 插件 / 持久化 | [crates/resources/](zhuye-agent/crates/resources/AGENTS.md) · [plugin/](zhuye-agent/crates/resources/plugin/AGENTS.md) |
| 多 agent 编排:子代理 / 讨论 / 任务 | [crates/orchestration/](zhuye-agent/crates/orchestration/AGENTS.md) |
| 外部集成:MCP / LSP / git | [crates/integrations/](zhuye-agent/crates/integrations/AGENTS.md) |
| 运行时与入口:AgentThread / StateGraph / headless / 引擎 CLI | [crates/runtime/](zhuye-agent/crates/runtime/AGENTS.md) · [core/](zhuye-agent/crates/runtime/core/AGENTS.md) · [exec/](zhuye-agent/crates/runtime/exec/AGENTS.md) · [cli/](zhuye-agent/crates/runtime/cli/AGENTS.md) |
| 共享 Docker 底座 / 引擎侧脚本 / 双 SDK / 测试分层 | [docker/](zhuye-agent/docker/AGENTS.md) · [scripts/](zhuye-agent/scripts/AGENTS.md) · [sdks/](zhuye-agent/sdks/AGENTS.md) · [tests/](zhuye-agent/tests/AGENTS.md) |

## 常用命令

```bash
make build                      # cargo build --release -p zhuye-cli
make run                        # 构建并启动 TUI
make run-fast                   # release-fast profile 构建并启动(无 LTO、仅自有 crate 增量;本地迭代)
make check / make check-fast C=zhuye-cli   # 类型检查(全 workspace / 单 crate)
make check-mirror               # 校验根 Cargo.toml 与 submodule 依赖/lints 镜像一致性
make test                       # cargo test --workspace
make test-fast                  # cargo nextest(需已安装 cargo-nextest)
make test-suite                 # ./tests/run_all.sh:全功能套件(能力覆盖层+编译面+覆盖自审)
make test-suite-fast            # ./tests/run_all.sh functional:只跑能力覆盖层(跳过 cargo 编译面)
make test-e2e-gateway           # ./tests/run_all.sh e2e-gateway:真实 HTTP/SSE 全链路网关门禁(零 token)
make test-suite-live            # ./tests/run_all.sh live:live 端到端(需真实 LLM,默认 SKIP)
make coverage-audit             # 覆盖自审:slash 命令 × 测试矩阵的差集核对(有缺口即失败)
make release-check              # 发版前全量审查(编译面 + 能力覆盖层 + 全链路网关 + 覆盖自审)
make verify-all                 # 本地全量顺序测试:除触发 GitHub Actions 之外的全链路(静态→宿主编译/功能/打包→Docker→Nightly→产物校验)
make verify-all ARGS="--dry-run"  # 预览阶段与命令;ARGS 还可传 --ci-only / --no-docker / --only <阶段> / --keep-going
make dist                       # ./scripts/build.sh --dist:构建+打包当前平台分发包到 dist/
make dist-dry                   # 预览 dist 打包命令
make install                    # 装到 /usr/local/bin(或 --local → ~/.local/bin)
make gc                         # 增量目录压到总量上限内(默认 2000MB,LRU)+ 清 llvm-cov/examples 与 >7 天过期构建单元
make gc DRY_RUN=1               # 只打印将删除的路径,不实际删除
make gc-release                 # 只清 release/release-fast 的构建单元(保最终二进制与 dev 热缓存)
make gc-deep                    # 深清理:再清 incremental/build/deps/.fingerprint(配合全局 sccache 可快速回填)

# 全功能测试套件(入口语义与分层单点见 tests/AGENTS.md;make test-suite* 为其封装)
./tests/run_all.sh              # 离线全量:能力覆盖层 + Rust 编译面 + 覆盖自审
./tests/run_all.sh functional|audit|e2e-gateway|live|live-e2e|live-full|live-practice

# 本地全量顺序测试(10 阶段,把 release_preflight / run_all.sh / build.sh --dist / docker_ci / Nightly
# 离线项串成一条链;不触发 GitHub Actions、不推 tag;日志写 target/verify-all/,失败给 --from 续跑命令)
./scripts/verify_all.sh [--list|--dry-run|--ci-only|--no-docker|--from <阶段>|--only <s1,s2>|--keep-going]

# 本地快速回路(可选):被测二进制改用 release-fast(无 LTO、仅自有 crate 增量);
# CI 与 make release-check 固定 release,发布门禁不受影响。
ZHUYE_TEST_PROFILE=release-fast ./tests/run_all.sh functional
# 编译面的日常内循环用 -p zhuye-cli:`--workspace` 会连带构建并运行 submodule 引擎 crate 的
# 全部测试目标(引擎 crate 被 Cargo 自动吸收为 workspace 成员),产物体积与耗时都高出一个量级。
# 禁止本地设 CARGO_INCREMENTAL=1:它会压过 profile,把增量打开到引擎 crate(增量目录
# 无界增长,且 sccache 对增量单元直接报错)。
```

## 架构

### 本 crate 内部分层(依赖方向自上而下)

| 模块 | 职责 |
|------|------|
| `crates/zhuye-cli/src/bin/main.rs` | thin binary:clap 路由。无子命令 → TUI;`exec`/`serve`/`mcp-serve`/`eval`/`capabilities`/`login`/`init`/`mcp`/`config`/`secrets`/`doctor`/`models`/`plugin`/`skill`/`lsp`/`hooks`/`task`/`pipeline`/`session`/`traces`/`workspace`/`discussion`/`security`/`preference`/`update`/`version` 等 26 个子命令 → headless 执行完退出 |
| `bootstrap.rs` | 加载 config、构建 ModelRegistry / provider / ToolRegistry / AgentThread,进入 TUI |
| `tui/` + `events.rs` + `adapter.rs` | **本地**事件循环、布局、`UiEvent`/`UiState` 状态机、协议事件适配边界 |
| `tui_core/` | 自包含呈现原语(自定义终端后端、流式历史插入、CJK 换行、composer 等) |
| `slash/` | Slash 命令单一事实源(`SLASH_REGISTRY` / `parse_slash` / 动态 `/help` / `--dump-slash-registry`) |
| `history_render/`(根 `history_render.rs` + 目录) | 历史行渲染、statusline、文本安全清理 |
| `views/`、`term/`、`utils/`、`crate_stubs/`、`compat/` | src 根平铺按功能归组:人读渲染/overlay 视图、终端基础设施、辅助函数、引擎桩、兼容垫片(旧路径经 lib.rs 垫片兼容;归组细节见 crate 篇) |
| `cli/`(session / traces / discussion / security / workspace / preference / config / doctor / hooks / init / login / lsp / mcp / models / pipeline / plugin / secrets / task / update + exec/serve/skill/version 入口路由) | headless 子命令实现(直连 zhuye-exec / zhuye-session / zhuye-plugin / zhuye-hooks / zhuye-task / zhuye-pipeline / zhuye-secrets / zhuye-mcp / zhuye-lsp / zhuye-skills / zhuye-rollout / zhuye-telemetry / zhuye-stream / zhuye-discussion / zhuye-integration / zhuye-memory) |

### 核心引擎(submodule,只读消费,勿改)

`zhuye-agent/crates/{protocol,abilities,resources,orchestration,integrations,runtime}/<name>` 六层（上游自 v0.1.24 起目录与包名去 `zhuye-` 前缀，lib 名仍为 `zhuye_*`，本仓根清单保留 `zhuye-* = { package = "...", ... }` 别名以保持消费侧 `use zhuye_*::` 稳定）。
本 crate 直接依赖的关键 crate:zhuye-core(AgentThread)、zhuye-exec(exec/serve/login)、zhuye-session(共享引导装配)、
zhuye-llm(ModelRegistry)、zhuye-tools(内置工具)、zhuye-config、zhuye-secrets、zhuye-plugin、zhuye-skills、zhuye-hooks、zhuye-mcp、zhuye-lsp、zhuye-task、zhuye-pipeline、zhuye-rollout、zhuye-telemetry、zhuye-subagent、zhuye-protocol。

## 关键约束(改代码前必读)

1. **Cargo 不支持嵌套 workspace**:核心 crate **不**列入本仓库 `workspace.members`,
   只用 `path` 依赖(`core = { path = "zhuye-agent/crates/runtime/core" }` 镜像声明与
   `zhuye-core = { package = "core", path = "zhuye-agent/crates/runtime/core" }` 兼容别名)。
   核心 crate 大量 `workspace = true` 继承依赖会解析到**本仓库**根 `[workspace.dependencies]`,
   因此该段必须**完整声明**核心引用的全部无前缀包名 + 兼容 `zhuye-*` 别名与外部依赖 ——
   升级 submodule 或新增核心 crate 依赖时,同步补声明,否则跨 workspace 解析失败。
   `make check-mirror` 会双向核对两套镜像;详见 [CONTRIBUTING.md](CONTRIBUTING.md) 的「submodule 工作流」小节。
2. **ratatui/crossterm 是 nornagon fork**(根 `Cargo.toml` `[patch.crates-io]` 固定 rev),
   依赖官方版没有的 unstable feature(`scrolling-regions`、`unstable-backend-writer`、
   `rendered-line-info`、`WidgetRef`、`event-stream`、`bracketed-paste`)。不要改回 crates.io 官方版。
3. **引擎实验性能力统一门控在 `[features] experimental`**:submodule 自 v0.1.19-18
   (`7157b5d2`)起把 17 个 crate 的实验性能力模块门控在同名 feature
   (postgres 会话后端 / SSE Redis / CoW 沙箱 / egress 白名单 / Windows 沙箱 FFI /
   上下文治理 / LLM 审批评审器 / 长尾记忆 / 混合检索 / 特征位注册表 / 提示词
   mentions+rules / code_mode / 任务图 / 流水线动态流 / 长程自治 / 外部 agent 编排 /
   子代理治理 / `RoleBinding`+`CapabilitySlots` 等)。
   本仓库要求「submodule 的所有功能都能在当前项目内使用」,故:
   - 根 `[workspace.dependencies]` 对对应引擎 crate 统一带 `features = ["experimental"]`;
   - `crates/zhuye-cli/Cargo.toml` 声明同名 feature 且 `default = ["experimental"]`;
   - `crates/zhuye-cli/tests/experimental_surface.rs` 是这条要求的**可执行断言**
     (逐条 `type_name::<…>()` + 纯函数行为断言,覆盖 17 crate / 26 个 experimental
     模块 + `ledger`/`prompt_cache`/`reminder` 三个新稳定模块;指针 `2e903947`
     起 `code_mode` / pipeline `durable`+`flow` / sandbox 段门控已随上游提升为
     稳定,断言保留不撤,并新增 Stage 2 默认内建插件套件消费面断言)。

   **引擎新增实验性模块时,同步在本仓镜像打开 feature 并在该测试文件补一行断言**,
   否则该能力在本仓不可用(且 `cargo check` 会因缺符号直接失败 —— 这是刻意的早期
   失败信号)。变异验证已实测:摘掉任一 crate 的 `features = ["experimental"]` 即
   `E0432` 编译失败。
4. **bootstrap 必须用 `current_thread` runtime**:fork 版 crossterm 的 `event::poll/read`
   绑定调用线程内部锁,多线程 runtime 下 poll 会因锁竞争恒 false。见 `bootstrap.rs` 注释。
5. `.cargo/config.toml` 设 `INSTA_WORKSPACE_ROOT=""` 是 insta 在嵌套 workspace 下的路径修复,勿删。
6. `tui_core/` 为本仓库自包含的呈现原语,行为以本仓库代码为准;第三方来源与
   许可证见 [NOTICE](NOTICE)。
7. 历史 vendored 不可达测试门控(`tui-upstream-tests`)已在 Phase 0 清理:`textarea` / `notifications` / `markdown` / `motion` 等活跃原语纯单测已并入默认 `cargo test`,其余不可达上游测试面已移除(不再保留长期坏掉的隐藏编译面)。
8. **Plan mode 写盘与插件门控**:PlanWrite 工具把 plan markdown 写到 `<workspace>/.zhuye/plan/<name>.md`,
   ExitPlanMode 读取;`PlanWriteTool` / `EnterPlanMode` / `ExitPlanMode` 三件套由内置插件
   `plan-mode` 门控提供(`bundled_plugin_enabled_with_profile`),统一经单一事实源
   `zhuye_tools::register_builtin_tools_with_gates` 注册;若传 `--plan-mode` 时 `plan-mode`
   被禁用或处于 `--plugin-profile pure` 未放行,启动期 fail-closed 拒启,本仓 `bootstrap.rs`
   勿手工内联追加工具注册(见 `crates/zhuye-cli/AGENTS.md` 约束 7/8)。
   CLI `--disable-plugin` 与 `--plugin-profile` 通过 `CliPluginOverrides` + `watcher_seed_config`
   在 `ConfigWatcher` 热重载期间持续保留,防止磁盘 `config.toml` 监听冲掉进程级覆盖。
9. **slash 命令单一事实源架构**:所有 slash 命令声明、别名、可见性与状态统一定义在
   `crates/zhuye-cli/src/slash/registry.rs` 的 `SLASH_REGISTRY`,由
   `crate::slash::parse_slash` 唯一解析,并经 `tui/slash_exec.rs::execute_slash`
   单一穷举匹配分发(`history_render::dispatch_slash` legacy 通道与双轨行为漂移已清除)。
   **新增或修改 slash 命令必须同步 `tests/functional/test_slash.py::MATRIX`**,
   `make coverage-audit` 会构建 release 二进制执行 `--dump-slash-registry` 并与
   `MATRIX` AST 做双向差集与语义一致性校验,存在缺口即失败(全量矩阵见
   [tests/COVERAGE.md](tests/COVERAGE.md) §S 组)。
10. **对话轮次落盘的 assistant 消息是最后一轮的回复**:引擎一次用户提交会
   多次调用模型(mock provider 每次调用消费脚本一行),流式中间态不入盘。

## 开发流程检查表(改任何代码前必读)

> 本节结构与 submodule `zhuye-agent/AGENTS.md` 的同名章节对标。
> **新功能或修改必须与测试脚本一起提交** —— 不接受「先合功能、后补测试」,
> 也不接受只有「退出码 0 / 不崩」这类伪断言。

**新功能**或 **bug 修复**提交前,必须逐条走完:

1. **能力覆盖脚本同步** —— 改了 TUI 对外可见行为(渲染文本、按键路由、弹层、
   slash 命令、对话轮次、会话落盘、CLI 输出)必须在 `tests/functional/` 补
   **行为级**用例(屏幕可见文本 / 落盘文件内容 / 进程退出码);内部纯逻辑
   (渲染辅助、CJK 换行、状态机)补 Rust 单测即可。断言口径与落点细则单点在
   [tests/AGENTS.md](tests/AGENTS.md):行为级断言只进 `functional/`,
   `tests/rust/*.sh` 只管 CLI 参数面。
2. **按改动面选测试落点** —— 改动面 × 组字母 × 用例文件的全表见
   [tests/AGENTS.md](tests/AGENTS.md)「组字母全表」;分层判据见
   [tests/README.md](tests/README.md),「能力 × 覆盖层」映射见
   [tests/COVERAGE.md](tests/COVERAGE.md)。
3. **slash 命令单一事实源 + 覆盖门禁** —— 新增 / 改名 / 改结局的 slash 命令
   (见上方约束 8):在 `crates/zhuye-cli/src/slash/` 注册后,`tests/functional/test_slash.py` 的 `MATRIX`
   必须同步行,写明结局类别(`wired` / `panel` / `placeholder` / `unrecognized` / `exit`)
   与期望屏幕文本;`make coverage-audit` 通过 `--dump-slash-registry` JSON ×
   `MATRIX` AST 做双向差集与类别一致性校验,漏补或错类直接失败。
4. **覆盖矩阵同步** —— `tests/COVERAGE.md` 随改动更新:新增能力补
   「能力 × 覆盖层」行,移除能力入「未覆盖项」并写明原因,缺陷记「已知缺陷」。
5. **AGENTS.md 分层索引同步** —— 修改或新增代码时,对应目录的 AGENTS.md
   (模块篇、crate 篇、根导航表)必须同步更新;契约 / 同步点 / 禁止事项
   变化即改对应篇,导航目标增删即改根表。按下表定位:

   | 代码改动 | 同步更新 |
   |---|---|
   | 新增 / 移除 src 模块目录 | crate 篇速览表 + 根导航表(有独立漂移契约的目录才建篇) |
   | slash 命令(注册 / 解析 / 分发结局) | `crates/zhuye-cli/src/slash/` + `crates/zhuye-cli/src/tui_core/` + `crates/zhuye-cli/src/tui/` + `tests/`(S 组) |
   | 事件循环 / 按键 / UiState / 协议投影 | `crates/zhuye-cli/src/tui/` |
   | 呈现原语 / 换行 / 快照 / vendored 边界 | `crates/zhuye-cli/src/tui_core/` |
   | headless 子命令 / 参数面 | `crates/zhuye-cli/src/cli/` |
   | 依赖 / feature / bootstrap 装配 / 桩层 / picker | `crates/zhuye-cli/` |
   | 错题沉淀 / 复盘水位线 | `LESSONS.md`(根目录,见其头部 reviewed-through 水位线) |
   | 测试分层 / 组结构 / 覆盖矩阵 / 套件入口 | `tests/` |
   | 脚本新增 / 移除 / 行为变更 | `scripts/` 速览表 |
   | 用户可见文档(README / docs/ / SECURITY 等中文版) | 同步更新对应 `.en.md`(不在 CI 门禁,必须同步) |
   | 升级 submodule 指针 / 引擎契约变化 | 按上方「submodule 侧索引」读对应篇核对消费点;本仓库适配面变化则同步 `crates/zhuye-cli/` 篇 |

   拿不准改哪篇时,至少更新 crate 篇与根导航表,确保索引不失真。
6. **验证** —— 按改动范围跑对应命令,全绿再提交;「验证矩阵」单点在
   [tests/AGENTS.md](tests/AGENTS.md)。
7. **注释与提交信息** —— 注释一律中文(见下方「约定」);commit 用
   `type(scope): 描述` conventional 风格(参考 git log)。

## 约定

- **强制:注释一律使用中文** —— 包括行注释(`//`)与块注释(`/* */`)、
  文档注释(`///`、`//!`,crate 模块文档、结构体/函数/字段文档),提交信息与
  PR 描述同样使用中文(参考 git log)。第三方/许可证声明保留原文;
  **用户可见文案(UI 文本、错误提示、日志)不在此限制内**,按现有代码风格。
- **用户可见文档中英双语**:README / docs/ / SECURITY / CONTRIBUTING /
  CODE_OF_CONDUCT 为分文件成对(`x.md` + `x.en.md`,顶部语言切换条互指;
  切换条位于 `<p align="center">` HTML 块内,链接须用 HTML `<a href>`、
  强调须用 `<b>` —— HTML 块内的 markdown 语法(`[text](url)` / `**bold**`)
  GitHub 不解析、会原样显示);改了中文版须同步更新对应 `.en.md` ——
  英文版不在 CI 门禁,但必须一起维护,不允许长期漂移(与 submodule 侧治理规则一致)。
- AGENTS.md 体系与 tests 内部文档保持纯中文,不做双语。

## Submodule 维护

- 升级:`git submodule update --remote zhuye-agent && git add zhuye-agent && git commit`
- 指针变更必须与代码适配一起提交;接线记录追加到 CONTRIBUTING.md「submodule 工作流」段。
- 完整流程(分支切换、联调)见 [CONTRIBUTING.md](CONTRIBUTING.md)。

## 第三方来源

ratatui/crossterm fork 等第三方来源与许可证统一见 [NOTICE](NOTICE)。
