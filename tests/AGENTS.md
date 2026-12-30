# AGENTS.md — tests/(测试分层与覆盖门禁)

> **何时读我**:新增 / 修改任何测试、动 `COVERAGE.md` 结构、被 `make coverage-audit`
> 卡住,或想确认「这个改动该补什么测试」之前,先读本篇。

## 目录职责

多语言测试体系:能力覆盖层(真二进制 + pty 行为断言)、Rust 参数面、覆盖自审、
live 端到端四类。分层判据与用例规模的正式说明见 [tests/README.md](README.md),
能力 × 覆盖层映射见 [tests/COVERAGE.md](COVERAGE.md)。

## 入口(`tests/run_all.sh`)

| 入口 | 语义 | 落点 |
|---|---|---|
| `functional`(默认之一) | 能力覆盖层 + CLI 参数面:真二进制 + pty 行为断言(pytest)与参数矩阵脚本 | `functional/run.sh`(pytest + 直调 `rust/cli_core.sh` / `cli_modules.sh` / `build_tooling.sh`,不含 cargo 编译面) |
| `rust`(默认之一) | cargo test / clippy / fmt / doc 四件套 + CLI 参数矩阵 | `rust/run.sh` |
| `audit`(默认之一) | 覆盖自审:slash 命令 × 矩阵差集 | `tools/coverage_audit.py --strict` |
| `e2e-gateway` | 真实 HTTP/SSE 全链路网关门禁(本地假 provider,8 组 21 场景,零 token,进 CI) | `e2e_gateway/run.sh` → `live/cli_e2e.sh` |
| `live` | 真实 LLM 端到端(走 `live/run.sh`;若含 `cli_e2e.toml` 或设 `ZHUYE_LIVE_WITH_E2E=1` 串联 `cli_e2e.sh`,默认 SKIP) | `live/run.sh` (+ `live/cli_e2e.sh`) |
| `live-e2e` / `live-full` / `live-practice` | 场景化全链路真模型演练 / 全功能实战 / 免费模型横向对比 | `live/cli_e2e.sh` / `live/run.sh` / `live/practice.py` |

无参 = 前三默认入口;入口先 `ensure_release_binary` 保证二进制与源码对齐;离线套件
`ZHUYE_MODEL=mock/mock-1` 或本地 `TuiScriptedGateway` + 隔离 HOME(mktemp),不依赖外网与 API key。

`ensure_release_binary` 的构建 profile 由 `ZHUYE_TEST_PROFILE` 决定(默认 `release`,
发布同款 fat-LTO 产物;可选 `release-fast`,无 LTO、仅 `zhuye-cli` 开增量),
并把定位到的 `ZHUYE_CLI_BIN` 导出给下游 Python / 子脚本,避免入口构建的和被测的
是两份二进制。`make release-check` 显式钉死 `release`,CI 也固定 `release`。

## 验证矩阵(按改动范围选跑;根篇检查表步骤 6 的单点)

| 改动范围 | 必跑命令 |
|---|---|
| 任何改动 | `cargo fmt --all -- --check` + `cargo clippy --workspace --all-targets -- -D warnings` |
| Rust 代码 / crate | `cargo test --workspace` |
| TUI 行为(渲染 / 按键 / 弹层 / 轮次 / 落盘 / CLI 语义) | `./tests/run_all.sh functional` |
| slash 命令 | `./tests/run_all.sh functional` + `make coverage-audit` |
| CLI 子命令参数面 | `./tests/run_all.sh rust` |
| 构建配置(profile / Makefile 清理目标 / 测试入口的二进制 profile) | `./tests/run_all.sh rust`(内含 `build_tooling.sh` 的文件系统断言与 profile 桩测试)+ `make check-mirror` |
| 仅文档 / 注释 | 无需跑测试,自查链接与命令是否仍有效 |
| 发版前 | `make release-check` |
| 发版前全链路(CI 同口径编译面 + 打包审查 + Docker 跨平台 + Nightly 离线项;不触发 GitHub Actions) | `./scripts/verify_all.sh`(= `make verify-all`;先 `--list` / `--dry-run` 预览,`--ci-only` 只对齐 CI,`--no-docker` 跳过容器阶段) |

缺 pytest / pyte 时能力覆盖层判基础设施错误,首次运行需
`pip install pytest pyte`(Node 不需要)。

### CI 编译面用 nextest(带失败重试)

CI 的 `test` job 用 `cargo nextest run --profile ci --workspace --locked --all-targets`
(不用 `cargo test`),配置见根 `.config/nextest.toml` 的 `[profile.ci]`:

- **每用例独立进程** —— 消除同二进制内用例间的状态污染;
- **`retries = 2` + `final-status = "pass"`** —— 失败重试两次(共最多 3 次尝试),
  重试通过即视为通过。这是 submodule 侧**纯时序敏感** flaky 用例的兜底手段
  (submodule 是只读消费边界,不能在其内改;已知案例见 COVERAGE.md 的
  D12 / D13 / D19 / D23)。**恒定失败的用例三次全红仍判红**,重试只兜时序抖动,
  不掩盖真实缺陷;
- nextest 不跑 doctest,CI 另有一条 `cargo test --workspace --locked --doc`。
- CI workflow 显式设 `CARGO_INCREMENTAL=0`(压过 Cargo.toml 里给 `zhuye-cli`
  打开的包级增量):单次构建用不到增量,构建目录与 rust-cache 都不因此膨胀。

本地复现 CI 口径用 `cargo nextest run --profile ci`(需已安装 cargo-nextest,
`make test-fast` 亦基于 nextest)。

### 哑 pty 夹具的按键契约:裸 ESC 会被 crossterm 吞掉

`tests/functional/tui_pty.py` 的 `KEY_SEQS["esc"]` 用 **`ESC ESC`** 而不是
裸 `ESC` —— 这是**硬契约**,改动前先读 [tests/COVERAGE.md](COVERAGE.md) 的 D26。

原因:crossterm(`event/sys/unix/parse.rs`)的 ESC 分支里,`buffer[0] == ESC`
且 `buffer.len() >= 2` 时会把 `buffer[1]` 按 **`Alt+<key>`** 解析 —— **ESC
本身被吞**,后继字节的首字符也变成 Alt+字符。哑 pty 下「按 Esc」与「后续
输入」是否会落在**同一次 read** 取决于 app 当时的调度:CI 负载高时二者合并
成一次 read,竞态必现(本地快机几乎撞不上)。后果是浮层关不掉、紧随其后的
提示词被浮层吞掉、回合永不开始(e2e 门禁报「提示词未被提交」)。

`ESC ESC` 是终端的**字面 Escape 约定**:crossterm 遇 `buffer[1] == ESC`
直接产出**单个** `KeyCode::Esc`,既不吞 ESC 也不改写后继字节 —— 竞态从根上
消失,且 busy 态仍只算**一次** Esc(不破坏「双击退出」契约)。

新增/修改按键序列时,回归钉在两处:
- **设施层**:`test_pty_helpers.py` U13 / U14(断言字节序列本身);
- **行为层**:`test_overlay.py` O6b(一次 write 发出 `ESC ESC` + 文本,断言
  浮层确实关闭且文本完整回显)。

## 组字母全表(`functional/`)

| 组 | 文件 | 面 |
|---|---|---|
| B | `test_boot.py` | 启动 / 渲染锚点 / 退出生命周期 / 全屏 |
| S | `test_slash.py` | slash 全量矩阵(MATRIX 单一事实源) |
| O | `test_overlay.py` | 弹层 / 浮层 / 选择器 + 反向门禁 |
| T | `test_turn.py` | 对话轮次 / 流式 / 工具调用 / 回合边界 |
| P | `test_session.py` | 会话持久化 / 恢复 / fork / plan 落盘 |
| C | `test_cli.py` | headless CLI 语义(subprocess + json) |
| K | `test_keys.py` | 键盘交互(权限循环 / 历史召回 / vim) |
| V | `test_render.py` | 渲染与视觉(宽字符 / 折行 / markdown / resize) |
| W | `test_flow.py` | 审批 / AskUser / loop / 恢复边界 / 信号 |
| G | `test_plugin.py` | 插件面(slash 注入 / plugin overlay 内建清单 / 门控插件 `disabled_plugins` 与 `PluginProfile`) |
| H | `test_http_mock.py` | 真实 HTTP 链路(进程内 mock Anthropic SSE) |
| U | `test_pty_helpers.py` | 测试设施自检(含 U3b/U3c 沙箱工具链 hermetic 回归、U10–U12 `lib.sh` scratchpad 清扫助手的真跑 bash 行为级用例) |
| D | `test_differential.py` | TUI 版本差分(需 `ZHUYE_DIFF_BASELINE/CANDIDATE`,经 `run_differential.sh` 显式启用) |
| L / F | `live/test_workflow_live.py`、`live/test_full_feature_live.py` | live 层(不在默认套件) |
| — | `live/cli_e2e.sh` + `live/cli_e2e_scenarios/` + `e2e_gateway/run.sh` | 双轨全链路端到端演练(8 组 21 场景:网关轨 `ZHUYE_E2E_GATEWAY=1` 经 `e2e-gateway` 进 CI 门禁;真模型轨 `ZHUYE_LIVE=1` 本地/夜间演练) |

公共设施:`tui_pty.py`(pty 会话)、`conftest.py`、`mock_anthropic_server.py`、
`assert_differential_report.py`。根级还有测试调度器 `runner.py`(本仓 PLAN 注册表接口,
`list` / `run --suite pr/smoke`,注册表 `test_registry.py`)与专项
`performance.py` / `soak.py` / `release.py` / `conpty.py` / `verification/`,以及调度器与
发版脚本的守卫单测 `test_runner.py` / `test_release_gate.py` / `test_verify_scripts.py`
(unittest,由 `scripts/release_preflight.sh --fast` 与 CI `preflight` job 运行;不依赖
submodule 与 Rust 工具链)。`lib.sh` 另提供 **coordinator scratchpad 清扫**(U10–U12):引擎
`[coordinator]` 便笺目录 `/tmp/zhuye-<pid>` 只建不删(根因在引擎
`ensure_scratchpad` 无对称清理),双轨套件(`cli_e2e.sh`)进套件前收快照、
收尾只删「快照之后新增 + 属主进程已退出 + 归当前用户 + 纯数字 pid」的孤儿
目录(存活 / 存量 / 非 pid 命名一律不碰;快照不可读时不删任何东西),并把
「清完无残留」折成一条 tcase 进门禁。

### 沙箱的工具链 hermetic(硬约束)

`Sandbox.env()` 隔离 `HOME`,但**必须**让已装 toolchain 对子进程可见:
`RUSTUP_HOME` / `CARGO_HOME` 指回宿主真实路径(仅当目录确实存在),并设
`RUSTUP_AUTO_INSTALL=0` 兜底。

原因(2026-12-12 macOS CI 事故,§COVERAGE D21):`HOME` 被隔离后,rustup
代理(`cargo` binstub)在自己的 `RUSTUP_HOME`(默认 `$HOME/.rustup`)里
找不到已装 toolchain,于是**联网自动安装**;该下载在 macOS 15.8.3 runner
上**永久挂起**,`verification` Stop hook 的 `cargo test` 子进程永不退出,
把整个回合拖死 —— 表现为**所有**能力断言一起红,而根因在设施里。
U3b / U3c 钉死这条(变异验证:摘掉 `RUSTUP_AUTO_INSTALL` 即红)。

## 覆盖自审机制(`tools/coverage_audit.py`,全仓唯一落点)

- **双事实源机械核对(无源码正则)**:
  1. **Rust 运行态权威导出**:构建 release 二进制并运行
     `zhuye-cli --dump-slash-registry`(隐藏 CLI 参数,不出现在 `--help`),直接导出
     `commands`（`SlashCommandId` 主名、别名、`status`、`visibility`、`effectively_available`、
     `in_tui_core_enum`、`popup_visible`）与 `pickers`（`picker/PICKER_MANIFEST` 11 个
     `OVERLAY_TITLE`）JSON；
  2. **Python 测试矩阵 AST 提取**:经 `ast.parse` 读取 `tests/functional/test_slash.py::MATRIX`。
- **四项硬门禁(`--strict` 存在任何缺口或偏差即退出码 1)**:
  - **双向零差集**:`declared - tested == []`（无遗漏声明命令）且
    `tested - declared == []`（MATRIX 无残留死命令或拼写错）；
  - **名称/别名无碰撞**:注册表全部主名与别名唯一；
  - **语义类别零偏差**:MATRIX 的 `kind`（`wired` / `panel` / `placeholder` /
    `unrecognized` / `exit`）须与当前 OS 上 `effectively_available` + `status` 一致；
  - **Picker 清单完整**:`PICKER_MANIFEST` 与磁盘 `src/picker/*.rs`（排除 `mod.rs`）
    1:1 对应且标题非空、无源码语法残渣。
- `functional/test_coverage_audit.py` 是门禁**自身**的行为级用例(双向差集 /
  类别一致 / picker manifest / 规模稳定),随 `functional` 入口跑,不单设组字母。
- `make coverage-audit` 会先增量构建 `--release` 二进制再执行 `--strict` 审计。

## 本地契约 / 同步点

1. **行为级断言只写在 `functional/`**:`tests/rust/*.sh` 只管**命令行面**
   (`cli_core.sh` 顶层参数 / `cli_modules.sh` session+traces 参数 /
   `build_tooling.sh` 构建工具面),不重复写行为断言。
2. 新增 / 改名 / 改动状态的 slash 命令必须同步 `crate::slash::SLASH_REGISTRY` 与
   `tests/functional/test_slash.py::MATRIX`(结局类别 + 期望屏幕文本),否则 `make coverage-audit` 失败。
3. `COVERAGE.md` 随能力增删同步:新增能力补「能力 × 覆盖层」行,移除入
   「未覆盖项」,缺陷记「已知缺陷」;目录结构变更同步 `README.md` 的目录表。
4. CI 门禁:`.github/workflows/ci.yml` 的 `ci-ubuntu` / `ci-macos` 单机槽位顺序跑
   `clippy` / `nextest` / `doctest`、`./tests/run_all.sh functional`、`coverage_audit.py --strict` 与 `./tests/run_all.sh e2e-gateway`;
   `schedule` / `workflow_dispatch` 在同机续跑 nightly 质量门禁(含 TUI 差分) —— 改套件结构先看这两个 job 的调用面。`preflight` job 与
   `scripts/release_preflight.sh --fast` 跑同一组根级守卫单测(`tests.test_runner` /
   `tests.test_release_gate` / `tests.test_verify_scripts`),新增守卫模块必须两处同步 ——
   `tests/test_verify_scripts.py` 另以 Twin Guard 核对 workflow 引用的检查项都在本地链路
   (`verify_all.sh` / `release_preflight.sh` / `docker_ci.sh` / `functional/run_differential.sh`)中。
5. live 用例必须留在 `live/` 且真模型模式默认 SKIP,不得把需外网/额度的用例混进离线套件。
6. `live/cli_e2e.sh`(双轨场景化全链路套件):真模型轨(`ZHUYE_LIVE=1`)配置来自外部
   toml(`ZHUYE_E2E_TOML`,默认 `tests/live/cli_e2e.toml`,回退 `zhuye-agent/tests/live/cli_e2e.toml`),
   网关轨(`ZHUYE_E2E_GATEWAY=1`)通过 `tests/live/tui_gateway.py` 只读复用 submodule
   `ScriptedGateway` 走完整 HTTP/SSE wire 零 token 进 CI 门禁 `e2e-gateway`;
   场景注册表是 `live/cli_e2e_scenarios/__init__.py` 的 `SCENARIOS`（8 组 21 场景）,
   新增场景在注册表登记即被套件发现,非 `gateway_only` 场景须同时提供 `gateway_script`。
   `TuiDriver` 的回合收尾判定 = 「无 spinner + 消息数超基线」之外还有两重守卫:
   屏上有待决交互弹窗(plan / 审批 / 提问锚点)不判收尾、收尾候选静置二次确认
   —— assistant 消息按逐模型调用落盘,回合中段计数早已超基线,单帧快拍会与
   弹窗处理错帧(§6 D18);场景作者不要绕过 `turn()` / `wait_idle()` 自造收尾判定。
7. 动 `tests/lib.sh` 的 scratchpad 清扫助手(U10–U12)必须跑真 bash 的行为级
   用例逐分支验证并做变异核对(摘掉任一守卫须有测试变红);清扫属删除动作,
   安全取舍(快照差集 / 存活判定 / 归主判定 / 快照可读性)一个都不能少。
8. `test` job(cargo 编译面)在 `cargo test` 前**预构建** `mock_mcp_server`:
   `cargo build --locked --manifest-path zhuye-agent/Cargo.toml -p mcp
   --bin mock_mcp_server`。submodule 的 `mcp_integration` 用例按
   **submodule 自己的** workspace root 推算该二进制路径
   (`zhuye-agent/target/<profile>/mock_mcp_server`),而本仓构建产物落在外层
   `target/`,两边不一致;其自带兜底用的包名 `zhuye-mcp` 在 submodule 的
   crate 去前缀重构后已改名 `mcp`,构建必然失败 → 子进程 spawn 报
   NotFound → 用例恒红(§COVERAGE D22)。**命令必须单行写完且不含
   shell 专有语法**(Windows runner 默认 shell 是 PowerShell:`set -eu` 与
   行尾续行反斜杠都会让 job 直接失败)。

## 禁止事项

- 不在测试里依赖外网 / 真实 API key / 真实 `~/.zhuye`。
- 不用「退出码 0 / 不崩」充当能力断言(根篇检查表 1)。
- 不改 `run_all.sh` 四入口语义而不更新根 AGENTS.md 常用命令与 README。

## 深入阅读

- [tests/README.md](README.md)(分层判据)· [tests/COVERAGE.md](COVERAGE.md)(矩阵)· [tests/PLAN.md](PLAN.md)(实施计划与调度器接口)
