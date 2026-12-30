# Changelog

本项目遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，
版本号遵循 [Semantic Versioning](https://semver.org/lang/zh-CN/)。

## [Unreleased]

(无)

## [0.1.8] — 2026-12-30

### submodule 接线（v0.1.33 → v0.1.34）

- `zhuye-agent` 指针从 `cf32c7a0` 推进至 `4a37d21c`（`v0.1.34`，31 个提交）：吸收 Wave 1–3 安全/沙箱/并发/权限/评测加固、策划器文字体系与容量守卫及正向恢复追踪、403/408/429 重试与关机 FD 泄漏修复、`TurnCompleteEvent.has_pending_continuation` 与 Goal 超预算收口、会话级隔离覆盖与讨论参数透传；`llm`/`memory`/`skills` 改为 `workspace = true` 继承 `flate2`/`sanitize`（根镜像 88 项零增删，`Cargo.lock` +2 行；上游仍锁 `wasmtime` / `wasmtime-wasi =36.0.24`，继续保留 `TEMPORARY_SECURITY_OVERRIDES`）。
- 消费侧接线：`bootstrap.rs` 中 `M4BootstrapOptions` 补齐 `isolate_skills: false`（对齐上游 `exec`/`facade`/`desktop-host` 口径），`restore_prompt_snapshot_if_matching` 改委托 `zhuye_core::ledger::restore_prompt_snapshot_slot`；`bootstrap_wiring.rs` 测试夹具与 `tui/conversion.rs` 适配 `TurnCompleteEvent.has_pending_continuation`（TUI 活动主循环无自动出队队列，有意忽略）；`cli/mcp.rs` PKCE 单测 `authorization_url` 改用本地回环地址（对齐上游 `c4c07bc4` fail-closed DNS 校验）；`experimental_surface.rs` 增 `zhuye_v034_contract_surface_is_reachable`（30 → 31 项）。

### CI 与发布槽位收敛

- `.github/workflows/ci.yml` 由 10/12 个 job 收敛为 4 个单机槽位（`preflight` / `ci-ubuntu` / `ci-macos` / `ci-windows`）：`ci-ubuntu` 切至 `ubuntu-22.04`（对齐 glibc 2.35 + `lld`），`ci-macos` 保持 `macos-15-intel`（避开托管 arm64 池 15m 排队取消，超时 110m），单机顺序跑 debug 测试 → 清理 `target/debug` → `--locked` release → `functional`/`conpty.py` + `coverage_audit` + `e2e-gateway`（`schedule` 错峰至 UTC 20:40 并同机续跑 nightly 质量门禁）；新增 `paths-ignore` 与 tag 取消保护。
- `.github/workflows/release.yml` 由 4 个构建槽位收敛为 3 个：合并 `macos-arm64` + `macos-x86_64` 为单条 `macos-dual`（`macos-15-intel` 原生构建 `x86_64-apple-darwin` 后交叉编译 `aarch64-apple-darwin`，归档名归一化为 `arm64-apple-darwin.tar.gz`），新增 `concurrency`、`ARTIFACT_RETENTION_DAYS`（tag 30 天 / 演练 3 天）、`PYTHONUTF8=1` 与 `--locked`；全仓缓存统一收敛为 3 份共享 `release-cli`（`Linux-x64` / `Darwin-x64` / `Windows_NT-x64`）。
- `scripts/build.sh` 新增 `--locked`、`ZHUYE_CARGO_SUBCMD`、glibc 后缀归一化、macOS arm64 归档名归一化与按目标三元组派发打包格式/后缀；`tests/release.py` 收紧 `_host_archive` 精确架构匹配并新增 Mach-O / ELF64 / PE 二进制魔数校验；`tests/test_release_gate.py` 新增槽位收敛与交叉打包守卫单测。
- `.github/workflows/audit.yml` 补齐 `paths-ignore`、`concurrency` 及 `[audit:level]` 摘要输出；`.cargo/audit.toml` 按既有原则临时豁免 2026-12-29 新编号且无修复版的 `RUSTSEC-2026-0733`（`eventsource-stream@0.2.3`，D34）；`ci-macos` 精确排除上游 `v0.1.34` 硬编码 `/tmp` 的 `coordinator_smoke::scratchpad_path_matches_documented_format` 断言（D35）。

## [0.1.7] — 2026-12-26

### submodule 接线（v0.1.30+ → v0.1.33）

- `zhuye-agent` 指针从 `9b4379ba` 推进至 `cf32c7a0`（`v0.1.33`，13 个提交）：吸收多轮安全与可靠性审查修复、`UntrustedGate` 测试修复、可靠广播 / `load_default_strict` / `InteractionKind::McpElicitation` 交互快照契约、`SessionTurnListener` 回合基线监听（`deliverables` 仅上报回合内增量变更）、全零远端费率占位修复与 `plugin` `test-loopback` 特性隔离；`core`/`hooks`/`secrets` 直宣 `rustix = "1.1"`、`skills` 增 `uuid`（根镜像 88 项零增删，`Cargo.lock` +4 行，上游仍锁 `wasmtime` / `wasmtime-wasi =36.0.24` 保留 `TEMPORARY_SECURITY_OVERRIDES`）。
- 消费侧接线：`adapter.rs` 补齐 `InteractionKind::McpElicitation { server }` 穷尽分支；`bootstrap_wiring.rs` / `bootstrap.rs` 将侧通道全部 9 个安全治理与预算字段透传给 `zhuye_session::SideChannelSecurity`、`bootstrap_mcp` 挂载 `pending_interactions`（委托 `bootstrap_mcp_with_pending`），并将审计日志与插件启动切换为 fail-closed 入口 `try_open_session_audit_log` / `try_bootstrap_plugins_v2`；`experimental_surface.rs` 增 `zhuye_v033_contract_surface_is_reachable`（29 → 30 项）；`tests/functional/test_turn.py` T21 适配回合基线契约。

### CI 与发布提速

- `Cargo.toml` `[profile.release]` `codegen-units` 由 `1` 调至 `16`（保留 `lto = "thin"` / `panic = "abort"` / `strip = "symbols"`），加速 CI 与四平台发布编译并降低链接峰值内存。
- `.github/workflows/ci.yml` 收敛 `clippy`/`test` 共用 `ci-debug`、`functional-suite`/`nightly-quality` 共用 `ci-release` 单写者缓存（仅 `main` push 写入，`cache-all-crates: false` + 旧代自动清理）；`release.yml` 收敛 `release-cli` 缓存并在 `main` 自动清理旧代；`audit.yml` 移除冗余 `rust-cache` 并改用 `taiki-e/install-action@v2` 安装 `cargo-audit@0.22`。
- Linux job 启用 `lld` 链接器（`ci.yml` 保留 `-D warnings`，`release.yml` 不加 `-D warnings`），并为全部 workflow job 补齐显式 `timeout-minutes`；`ci.yml` 继续保留 `macos-15-intel` 避开 arm64 池排队拥堵。

## [0.1.6] — 2026-12-24

### submodule 接线（v0.1.29 → v0.1.30+）

- `zhuye-agent` 指针从 `a4fee05c` 推进至 `9b4379ba`（上游 `main` HEAD，`v0.1.30` 后 7 个提交；升级分支原锁定的 `7fac8566` 因上游历史重整已不被任何远端分支包含，按发版门禁改指主线等价提交）：吸收 `fix(routing)`（误判钱包耗尽、重复轮询 `GroupDrained`、钉住凭据覆写与钱包级冷却粒度）等 v0.1.30 段提交，并顺带新增吸收 `91574866`（Stop 否决归属日志、`hooks ls` 事件描述）与 `9b4379ba`（zhuye-review 安全审查修复与回归守卫：hooks 引擎决策链、MCP 传输、插件完整性/运行时、URL 安全、权限 `command_semantics` 等）；`permissions` 与引擎 `cli` 新增 workspace 内 `sandbox` 依赖（根清单已声明），`EventMsg` 与 `[features] experimental` 零变更；唯一必需接线为本仓 `cli/plugin` 测试夹具 `InstallationEntry` 初始化补 `dir_checksum_sha256: None`（引擎插件完整性新字段的本地安装语义）；上游仍锁 `wasmtime` / `wasmtime-wasi =36.0.24`，继续保留 `TEMPORARY_SECURITY_OVERRIDES`。

### 性能与安全

- 基于四份审查报告落地安全硬化与架构收口（`fix/audit-hardening-and-docs`）：抽出 `strip_terminal_controls` 统一接入 `history_render` / `thinking_cell_lines` / `markdown_render`（含 `writer.rs`）与 `sanitize_user_text`（保留流式偏移与安全超链接）；CLI 安全硬化（`resolve_scoped_path` 词法规范化 + 最近存在祖先 canonicalize 防 `..` 穿越、`mcp show` 默认脱敏 `headers` / `env` / `oauth.token` / `client_secret` 并支持 `--reveal`、`login` 写配置 fail-closed `chmod 0600`、`secrets delete` stdin 有界读取）；架构边界收口（移除无生产调用的 `apply_feature_sections`、`diff_sections` 降级 `cfg(test)` 并补与 `ZhuyeConfig::diff().section_names()` 的对等断言、`parse_goal_command` 迁入 `slash/parser.rs` 解除对 `views` 的依赖、`slash_exec` 尾部 `unreachable!` 改 `Notice` 兜底）；`audit.yml` 补齐 `develop` 触发分支，同步双语 README / COVERAGE / AGENTS / NOTICE 等文档。

### 依赖与 CI

- 适配并合并 Dependabot 依赖升级：`pulldown-cmark 0.13.6`（PR #25，适配 `writer.rs` 事件/标签模式匹配，与 `zhuye-agent` 统一版本）、`rand 0.10.2`（PR #23，适配 `rng()` / `RngExt` 并退休 `compat/random_range_compat` 垫片）。
- 合并 Dependabot 依赖升级：`unicode-width 0.2.1`（PR #27）、`two-face 0.5.3 + bat 0.27.0`（PR #28）、`unicode-segmentation 1.14.0`（PR #29）、`uuid 1.29.3`（PR #30）。
- `.github/dependabot.yml` 补充忽略受只读子模块镜像约束的 `opentelemetry` 与 `quick-xml`（对应关闭 PR #24 / #26，随 `zhuye-agent` 指针升级一并同步）。

## [0.1.5] — 2026-12-21

### submodule 接线（v0.1.20 → v0.1.29）

- `zhuye-agent` 指针从 `df4081d` 推进至 `a4fee05c`（`v0.1.29`）：完成 `ZhuYe-Plugins` 仓外迁移适配（`cli/plugin/release.rs` 委托 `zhuye_plugin::release::install_from_release` 与浮动 `catalog` 索引直装）、`PluginProfile::{Standard, Pure}` 与内建插件门控、`PluginsConfiguredEvent.ui_hints` 结构化快照、MCP 断连/资源变更生命周期同步、SQLite/Hybrid 无损会话回放（`rollout.db`）、`PolicyEngine` / `RiskAwareYoloClassifier`、10 个新 `EventMsg` 变体、`experimental` 全能力面与 `v0.1.29` 插件开放 API / WASM `@0.3.0` / `plan-mode` 重复审批竞态修复接线。
- headless CLI 扩至 26 组：补齐 `mcp-serve` / `mcp serve` / `mcp auth`、`eval`、`capabilities`、`plugin install-release`、`skill lock|verify-lock`、`security audit-verify` 等子命令，并落地 slash 命令单一事实源（`SLASH_REGISTRY` + `--dump-slash-registry`）。
- 依赖镜像同步：根 `Cargo.toml` 完成无前缀包名镜像 + `zhuye-*` 兼容别名双层声明及 `scripts/check_workspace_mirror.py` 双向校验（同步 `eval` / `quick-xml` / `zeroize` / `reqwest 0.13` / `thiserror 2` 等，移除 `zhuye-kms` / `once_cell` / `schemars`）。

### 性能与安全

- 全链路渲染与运行时性能优化：切换纯 Rust 正则引擎并启用 Release Fat LTO；新增 64KiB 同步帧缓冲、原子读屏缓存与手写 ANSI panic 恢复钩子；实施脏标记事件循环、16ms 合批、多级渲染缓存、流式工具参数解码与分页增量缓存、配置合并读取与分词器并发预热。
- 安全加固：修复 `wasmtime` / `wasmtime-wasi` 至 `=36.0.25`（修复 `RUSTSEC-2026-0691` / `0693`，暂经 `check_workspace_mirror.py` `TEMPORARY_SECURITY_OVERRIDES` 精确豁免，待上游同步后移除）；修复 `serde_json 1.0.157`、`serde 1.0.230`、`pin-project-lite 0.2.19` 等漏洞/yanked 告警；加固插件下载、IPC 边界、有界 I/O 与 Git 参数注入防护，以及 `tool_args.rs::collapse_ws` ANSI/OSC 序列剥离。

### 依赖与 CI

- 合并 Dependabot 依赖更新：`globset 0.4.22`（含 `regex-automata 0.4.18`）、`rankfns 0.1.7`、`futures 0.3.34`、`ignore 0.4.32`、`webbrowser 1.2.8`；`.github/dependabot.yml` 豁免镜像族 `opentelemetry-otlp`。
- 落地两段式严谨发版门禁（`create_tag.sh --prepare` / `--status` / `--tag` + `check_release_ready.py` + `git_pre_push_tag_gate.sh`）、跨平台 Docker 检验（`docker_ci.sh`）、远端演练派发（`ci_dispatch.sh`）与零参数工作台（`workflow.sh`）。
- CI 稳定性修复：macOS runner 钉到 `macos-15-intel`；`test` job 切换 `cargo nextest --profile ci` 并预构建 `mock_mcp_server`；沙箱工具链 hermetic（防 rustup 自动安装挂起）；修复 Windows ConPTY 非阻塞读屏、平台中立 `screen_lines.py` 与 `pyte` 宽字符补位格覆写崩溃；修复 `ESC ESC` 批次合并、T17/T19 落屏顺序竞态与 T3 `plan_completion` 视口溢出。

### 构建

- 新增 `./scripts/verify_all.sh`(`make verify-all`):本地全量顺序测试,把
  `release_preflight` / `tests/run_all.sh` / `build.sh --dist` + `tests/release.py` /
  `docker_ci.sh` / Nightly 离线项(性能 / 长稳 / 版本差分)串成 10 个阶段(静态 →
  宿主编译 → 功能 → 打包 → Docker 跨平台 → 可选 `cargo audit` → Nightly → 归档校验),
  逐阶段门禁、日志落盘 `target/verify-all/`、末尾汇总表与 `--from` 断点续跑;
  **不触发 GitHub Actions、不推 tag**。`scripts/workflow.sh` 新增 `--all` 透传与
  菜单 `[0]`;新增守卫单测 `tests/test_verify_scripts.py`(不触发远端的文本断言、
  workflow ↔ 本地链路 Twin Guard、阶段失败路径与工作区零污染守卫),接入
  `release_preflight.sh --fast` 与 CI `runner-tests`。
- 增量编译改为「只对 `zhuye-cli` 具名打开」的反向开关:根 `dev` / `test` /
  `release-fast` profile 保持 `incremental = false`,`[profile.*.package.zhuye-cli]`
  显式打开。引擎 crate 被 Cargo 自动吸收为 workspace 成员、`package."*"` 不匹配
  成员,根上开增量再用通配符排除行不通。**A/B 实测**:全开增量为 2.4 GB / 83 个
  单元且第一次改码 `check` 花 32.9 秒(425 次 sccache miss);本方案稳态 1.6 GB /
  14 个单元。
- 改码重编实测(两类改动点 × 3 次取中位数):`cargo check` 6.9 → 2.7 秒(61%↑,
  深层改动 8.3 → 2.7 秒 / 67%↑)、`cargo build` 11.8 → 5.7 秒(52%↑)、
  `cargo test --no-run` 15.1 → 7.2 秒(52%↑)、`cargo clippy --all-targets`
  9.8 → 5.1 秒(48%↑)。
- `make gc` 的增量清理由「全删」改为**总量上限 LRU**:按单元目录修改时间从新到旧
  累加体积,超过 `GC_INC_MAX_MB`(默认 2000 MB)才淘汰最旧单元,活跃增量保留,
  下次改码仍是增量。新增 `make gc DRY_RUN=1`(只打印待删路径)与
  `make gc-release`(只清 release / release-fast 构建单元,保留最终二进制与 dev
  热缓存)。
- 能力覆盖层被测二进制的构建 profile 由 `ZHUYE_TEST_PROFILE` 选择(默认 `release`
  发布同款 fat-LTO,可选 `release-fast` 无 LTO 快构建);入口导出 `ZHUYE_CLI_BIN`
  使 Python 层与各子脚本取到同一路径,`make coverage-audit` 跟随该变量,
  `make release-check` 与 CI 固定 release。新增 `make run-fast`。
- CI workflow(`ci.yml` / `release.yml`)显式 `CARGO_INCREMENTAL=0`,压过包级增量,
  单次构建的 build 目录与 rust-cache 不因此膨胀。
- 顺带记录(本次不改):`target/debug/` 跑完 check / build / test / clippy 全套后的
  稳态约 7.9 GB(`build/` 下 2043 个单元目录),主要来自 `--workspace --all-targets`
  连带构建并运行引擎 crate 的全部测试目标(自动成员吸收)。日常内循环建议
  `cargo test -p zhuye-cli`;改门禁口径需单独决策。

### 文档

- 根 `AGENTS.md` 常用命令与禁止事项、`crates/zhuye-cli/AGENTS.md` 契约 15、
  `docs/architecture.md` / `docs/development.md` / `CONTRIBUTING.md` 及对应
  `.en.md` 同步增量范围、`make gc` 三目标与快速回路。
- `tests/AGENTS.md` 新增构建配置验证矩阵行与 profile 开关说明;
  `tests/COVERAGE.md` / `tests/README.md` 的构建工具面由 24 断言更新为 58 断言;
  `README.md` / `README.en.md` 补 `make run-fast` 与 `ZHUYE_TEST_PROFILE`。

## [0.1.4] — 2026-12-01

### 变更

- 启动 banner 的 braille 装饰区从莫比乌斯环换为 logo(`zhuye-agent/res/clear-logo.png`)
  的雄鸡点阵重绘(自原图双带半调生成,14 行 × 26 列,120×30 窗口内 banner
  可完整显示),配色同步改为 logo 主色多段
  渐变(奶油金 `#f0d890` → 金 `#f0c060` → 橙 `#f09018` → 深橙 `#f07800` →
  红 `#c00000` → 深红 `#780000`),替代旧蓝→红双轴渐变;ZHUYE 块字形区与
  欢迎语保持不变。banner 单测(行数 / 点阵字形 / 金→深红渐变断言)与
  `test_boot.py` B2a 用例、`tests/COVERAGE.md` §B 已同步。

### submodule 接线:引擎修复批次(9d7def3 → df4081d)

引擎 4 提交(MCP 工具注册竞态收拢、配置监听虚假热重载消除、ToolError 线格式
代理与 commands_registry 多目录合并、计数同步与门控补齐)经引擎门面透明受益;
本仓镜像适配两处 —— bootstrap_mcp 启动注册收拢进 internal_rx 串行循环(消除
「启动任务拿陈旧快照把已反注册工具插回」)、config_reload 补
registry_cfg_changed 守卫(仅模型相关五段变化才重建 ModelRegistry 池,消除
虚假热重载通知)。

全量接线审计补齐七处此前「配置写了但引擎没吃到」的缺口:`memory` 工具注册
(此前只有 /memory UI 面)、compact 主前缀槽、压缩阈值窗口联动、`[sandbox]`
执行面(writable / network,此前死配置)、`[model].reasoning_effort` 初始思考
强度、`[routing.main.complexity]` effort→模型分级路由、`tool_defer_enabled`
映射 + models.dev 目录后台刷新。

### 测试基建:双轨真实 HTTP/SSE 全链路套件(8 组 20 场景)

- `tests/live/cli_e2e.sh` 升级为双轨套件:网关轨(`ZHUYE_E2E_GATEWAY=1`)经本地
  假 provider 走 100% 真实 Provider + reqwest HTTP/SSE wire,零 token、零外网、
  100% 确定性;真模型轨(`ZHUYE_LIVE=1`)对接真实端点。覆盖 plan 全生命周期、
  交互审批、会话回放 / rewind、压缩与路由降级、目标与循环、子代理血缘、
  persona、插件与 headless CLI 全链路等 8 组 20 场景。
- 网关轨纳入 CI 门禁:`functional suite` job 在 macOS / Linux 跑
  `./tests/run_all.sh e2e-gateway`;新增 `make test-e2e-gateway`,并纳入
  `make release-check` 发版前审查。
- 修复 e2e 驱动 `TuiDriver.turn()` 回合收尾判定在慢机上的单帧快拍误判(ubuntu
  门禁首跑假红):屏上有待决弹窗不判收尾 + 收尾候选静置二次确认,U9a–U9c
  离线回归锚定;失败细节改打 stderr 不再被吞。

### 构建

- CI 增加 develop 分支检查(push / PR 触发面与 main 对齐)。

## [0.1.3] - 2026-11-22

### 构建

- `make gc` 的清理面从 `target/debug/incremental` 扩至整个产物根:
  `target/*/incremental` 与 `target/<triple>/<profile>/incremental`,覆盖
  `release-fast` profile(唯一开 `incremental = true` 的 profile,实测一次构建
  产生 1.3 GB 增量目录)与交叉编译(`--target=<triple>`)两类此前漏掉的布局。
- 新增 `make gc-deep`:在 `gc` 之外再清 `deps` / `.fingerprint` / `examples`
  (会触发接近冷构建,仅磁盘告警时使用)。日常 `gc` 不再删 `.fingerprint` ——
  删它会让 cargo 把所有依赖判为「从未构建」(`DirtyReason::FreshBuild`)而全量
  重编,代价远大于它占的体积。
- 清理面走 `$(TARGET_DIR)`:默认 `target/`,跟随 `CARGO_TARGET_DIR`,亦可
  `make gc TARGET_DIR=<路径>` 覆盖。
- 新增 `tests/rust/build_tooling.sh`(18 条断言):在临时产物根上跑真实 `make`,
  断言到「哪些目录被清、哪些被保留」;已挂进 `tests/rust/run.sh` 与
  `tests/functional/run.sh`(CI 门禁入口)。

### 文档

- 修复成对文档顶部语言切换条在 GitHub 上的渲染:切换条位于 `<p align="center">`
  HTML 块内,块内 markdown 语法(`[text](url)` / `**bold**`)不被解析、原样显示;
  统一改为 HTML `<a>` / `<b>` 标签(README 双语 + 8 对文档,共 18 个文件)。

## [0.1.2] — 2026-11-18

### submodule 接线:三段工作模式 + 独立审批策略

`zhuye-agent` 指针升级到 `12398067`(ZhuYe develop):

- **三段工作模式**:`/permissions` 与 Shift+Tab 轮换改为
  默认(auto,自动批准文件编辑)→ Ask(prompt,每工具询问)→
  Plan(只读规划)→ 默认;accept_edits / bubble / bypass / deny
  旧档弃用(`/mode <name>` 直达仍兼容)。
- **独立审批策略**:回合级 `approval_policy` 与工作模式分离 ——
  跟随模式(auto,默认)/ 请求批准 / 帮我批准 / 完全访问四档。
- **安全修复**:Ask 与 Deny 模式压过只读 bash 自动放行
  (此前 `printf` 类纯读命令在询问/禁止模式下静默执行)。
- M5a SQLite 条目版本库 + FTS5 中文检索;F24 Windows Job Object
  沙箱;Windows 侧编译债清零(可见性 / 导入 / lint)。

### TUI 功能

- F01 注入防护接线:`/status` 安全段 + guard_stats 事件。
- F49:鼠标支持(默认关)、`/personality`、`/ide` 接通,
  kitty 键盘协议检测,`/split` 分屏快照(最近 2 个子代理)。

### 依赖升级

libc 0.2.191、dirs 7.0.0、strum 0.28.0、two-face 0.5.2+bat-0.26.1。

### 工具与测试

- `scripts/create_tag.sh` 一站式发版脚本(bump / CHANGELOG 转正 /
  tag / 推送一体)。
- `/split` 进 slash 矩阵覆盖;registry 裸 `python` 改 `python3`;
  Windows 侧 `cargo test` 编译债清零后纳入下游 CI 覆盖。

## [0.1.1] — 2026-11-15

### submodule 接线:引擎 v1.11 + Claude Code 插件

`zhuye-agent` 指针从 v0.1.13 起步跟进到 `72d7d972`(引擎 v0.1.14):
Claude Code 格式插件可启用(JSON 清单 / `mcpServers` 别名 / 能力快照)、
v1.11 十二项差距落地、CI 稳定性批次(Windows spill 断言、resume 隔离、
Rust 1.100 Clippy 适配、TaskOutput block=true 只认非空内容)。

### boot 用例环境隔离

`test_boot` / pty 沙箱补环境隔离(`ZHUYE_MODEL` 以删除语义下发),
无 provider 冒烟用例不再被统一 runner 注入的 mock 模型污染。

## [0.1.0] — 初始公开版本

### submodule 修复批次接线

submodule 指针更新到 `e4560bc`(D1–D7 缺陷收口批次)后,把会话恢复链路
的引擎侧修复接到 TUI:

- **恢复回放换共享 API**:`reader::replay` 升级后支持任意日期桶、轮转副本
  合并、文件名 thread id / 内部 session id 双入口 —— 删除本仓库此前因
  共享实现只扫近 3 天而维护的全盘扫描 workaround(`resume.rs` 的
  `collect_session_files`),消费点回归共享实现(见 CONTRIBUTING「submodule
  工作流」的消费点原则)。共享 API 对定位不到的会话返回空 Vec,包装层
  保留「会话不存在 → 显式报错」,`--resume` 不存在的 id 仍快速失败。
- **恢复后续写原文件**(引擎 `JsonlRolloutWriter` 修复):恢复旧日期会话后
  新轮次续写原日期目录的原文件,此前会落到当天桶的新文件、同一会话被
  拆成两份。
- 行为级守护:P8(旧日期恢复 + 续写原文件)、P9(双 id 恢复)进
  `tests/functional/test_session.py`;`resume.rs` 单测锁定「不存在报错」
  与「跨日期桶 + 轮转副本全量回放」两个包装层语义。

### submodule 能力接线(v1.5 / v1.7 批次)

submodule 指针更新到 `7912323`(归并远端 7 周演进)后,本仓库把此前**未接线**
的引擎能力逐条接到界面上,顺带修掉两处升级带来的编译断点。

**编译面修复**

- `[sandbox].os_level` 由 `bool` 改为 `Option<bool>`(区分「用户未表态」与
  「显式关闭」)—— TUI 按 `zhuye-exec` 的同款语义桥接环境变量。
- `EventMsg` 新增 `ToolCallArgsDelta` 变体,TUI 的事件转换 match 补齐分支。

**新接线的引擎能力**

- **工具参数流式预览**(`EventMsg::ToolCallArgsDelta`):模型生成 write / edit
  等长参数工具时,live 区渐进显示「正在对什么动手」;工具完成后,参数摘要
  (`✓ glob (12ms) · *.rs`)留在历史行 —— 此前 `ToolCallBegin.args` 恒为
  `null`,界面完全看不到工具动了哪个文件。整包形态 provider(Ollama 等)用
  `ToolCallBegin.args` 兜底。
- **路由事件可见化**(`EventMsg::Routing`):credential failover / 进冷却 /
  全部失败 / `SpecFallback` 跨模型降级都会在对话流留一行
  (`↻ 路由切换 · main: …` / `↘ 模型降级 · …`)。协议侧文档本就要求
  「TUI 收到后画一行 status」,此前整条被丢弃 —— 配了 `[routing] fallbacks`
  却零提示。
- **跨会话全文搜索**:新增 `zhuye-tui session search <query>`
  (`zhuye_rollout::search_sessions`)。
- **模型清单发现**:`model = "free"` 这类运行时才知道的 model 值现在在启动期
  解析成真实 id(`zhuye_config::resolve_model_spec`),并用
  `routing_policy_with` 把真实 spec 喂给 routing —— 此前会把字面量
  `"free"` 当模型名发给 provider。`/model` 无参列出 provider 的真实模型
  清单(`zhuye_config::fetch_catalog` + `zhuye_llm::model_catalog` 的
  免费判定三通道),带参则是**真切换**(枚举通道此前只回显「display only」)。
- **目标模式状态读口**:`/goal` 无参显示 `AgentThread::goal_snapshot()` 的
  权威状态(跑到第几轮 / LM 判定 / 累计 token / 3-strike 阻塞计数);
  `/goal <目标> --verify <cmd> --budget <n>` 打通命令式校验与 token 预算
  (此前硬编码 `None`)。
- **配置热重载**:监听 `~/.zhuye/config.toml` 变更,重建 provider client、
  必要时切 model,并在对话流提示变更了哪些段(此前改配置必须重启 TUI)。
- **分析遥测**:`[analytics]` 段启动 OTLP/HTTP exporter(此前是死配置)。
- **语言服务诊断**:`/lsp` 显示 `zhuye_lsp::DiagnosticRegistry` 的诊断统计
  (此前 LSP manager 被直接丢弃,诊断数据永远读不到)。
- **Agent 待办清单**:`/todo` 显示 `TodoWrite` 写入的清单(引擎侧早已回灌
  模型上下文,界面却一个字都没有)。
- **MCP 精选目录**:`/mcp` overlay 展示 `zhuye_mcp::curated_catalog` 与安装
  片段(此前只有「已连接」的服务器,没有「有哪些可选 / 怎么装」)。
- **OS 级沙箱状态**:`/status` 增加 `sandbox:` 段(`zhuye_sandbox::OsSandbox`)。
- **终端通知开关**:`[notifications.tui]` 的 `enabled` / `on_turn_complete` /
  `on_approval` / `on_error` / `channels` 真正生效(此前全是死配置)。
- **工作区克隆**:新增 `zhuye-tui workspace clone <url>`
  (`zhuye_stream::workspace_sync`,与 `zhuye workspace clone` 对称)。
- **多 agent 讨论**:新增 `zhuye-tui discussion run --config <toml>`
  (`zhuye_discussion::cli::run` —— 讨论编排的 CLI 逻辑在库 crate 里,
  是可复用入口)。
- **安全扫描**:新增 `zhuye-tui security audit`
  (`zhuye_integration::security_scan`;cargo-audit 不可用时如实降级)。

**其它**

- `zhuye-tui session search` / `workspace clone` / `discussion run` / `security audit`
  补进 CLI 参数矩阵;`/lsp` / `/todo` / `/goal`(无参)/ `/model`(无参)补进 slash
  全量矩阵(86 条命令,覆盖自审 0 缺口)。
- 修 `test_resume_with_invalid_id_fails_fast` 的断言口径(实现侧早已改成
  中文错误文案,断言仍锚在英文措辞上,是一处先前遗留的红门禁)。

### 全功能测试套件(`tests/`)

对标 submodule `zhuye-agent/tests/` 的严格测试标准,新建统一测试入口
`tests/`,用于**发布阶段审查与测试全部功能**。全程离线
(`ZHUYE_MODEL=mock/mock-1`,零网络、零 API key)+ 隔离 HOME。

- **能力覆盖层**(`tests/functional/`):真二进制 + pty(pyte 屏幕快照)驱动的
  行为级断言 —— 断言「用户真的看到了什么、真的落了什么盘」,不是「退出码 0」。
  - `test_boot.py`:启动、banner / HUD / composer 占位符锚点、终端标题、
    Ctrl+C / Ctrl+D 退出、resize、缺 provider 的快速失败。
  - `test_slash.py`:**84 条 slash 命令的全量数据驱动矩阵**,逐条锁定运行时
    结局(真行为 / 「尚未接入分发」占位 / 未被识别而静默吞掉 / 打开弹层 /
    退出 TUI)。
  - `test_overlay.py`:可达弹层(transcript / diff / tasks / plugin)与
    **9 条未接线弹层的反向门禁**(防「静默接线」漂移)。
  - `test_turn.py`:对话轮次、流式落屏、工具调用行、HUD 统计、回合分隔线、
    Esc 中断。
  - `test_session.py`:会话落盘、prompt 历史、`-c` / `--resume` 恢复、
    会话名文件、Plan mode 写盘。
  - `test_cli.py`:headless CLI 的**语义**断言(列结构、预览条数、统计口径、
    原子导出)。
  - `test_plugin.py`:插件启动通知、slash 命令注入、`/plugin` overlay。
  - `test_pty_helpers.py`:测试设施自身的单元测试(隔离是否真隔离、按键映射
    是否覆盖、mock 脚本是否合法)。
- **覆盖自审**(`tests/tools/coverage_audit.py`):从 Rust 源码解析
  `SlashCommand` 枚举 + legacy 通道白名单 + 实现臂,与测试矩阵做**机械差集**
  —— 新增 slash 命令却忘了加用例,CI 直接红。另有
  `tests/tools/probe_slash_commands.py` 探针,随时重跑刷新运行时真值表。
- **CLI 参数面**(`tests/rust/cli_core.sh`、`cli_modules.sh`):顶层与
  `session` / `traces` 子命令的参数矩阵与输出契约(100+ 断言)。
- **Rust 编译面**(`tests/rust/workspace_tests.sh`):`cargo test` / `clippy
  -D warnings` / `fmt` / `doc` 收拢到一处。
- **CI 门禁**:新增 `functional-suite` job(ubuntu + macOS),与既有的
  fmt / clippy / test 分工 —— 后者守编译面,前者守行为面。
- **覆盖矩阵**(`tests/COVERAGE.md`):能力 × 覆盖层映射、已知产品限制、
  已知缺陷清单、未覆盖项的诚实清单。

### 缺陷修复

- **`session show` 对真实会话的消息预览恒为空**:`preview_message_body`
  只认 `content` 为字符串 / `{text}` 对象,认不出 v1.2 起的 **ContentBlock
  数组**形态 —— 而那正是引擎的实际落盘形态,导致所有真实会话的预览都是
  空行。改为按数组顺序拼接文本块,并补 4 条单测覆盖三种历史形态。
  (同款缺陷在 submodule `zhuye-cli` 亦存在,未同步修复。)

### submodule 接线（zhuye-agent 3cb791f → 46dc156）

- **提示词分层库进 TUI（v1.6）**：`build_m4` 对齐 headless `bootstrap_m4` ——
  启动期 `init_library`（home 在前、workspace 在后，另兼容旧版
  `~/.zhuye/prompts.md` 降级为 default 层并打 deprecation 日志），默认 agent
  不再携带本地硬编码 `DEFAULT_SYSTEM_PROMPT` 副本（exec 侧已删除），改标
  `SystemPromptSource::BuiltinDefault`，由 pre_loop 按当前模型 spec 从提示词库
  解析 `system.main`（default → 厂商 → 精确模型名三级回退）。TUI 会话由此获得
  9 厂商层（claude / gpt / gemini / kimi / qwen / grok / glm / minimax）与用户
  目录层（`.zhuye/prompts/*.md`）的按模型命中。
- **`/prompt` 运行时管理（v1.6.1）**：`/prompt [list|reload|<layer>]` 解析语义
  与 headless `expand_prompt_slash` 一致（关键字大小写不敏感，层名透传保留
  原样），发 `Op::PromptCommand`（不开 turn）；应答 `PromptList` /
  `PromptSwitched` 经会话泵回流为 Notice（可用层 + 当前模型生效层 / 重扫确认）。
  `M4Deps.prompt_dirs` 记录启动目录序供 reload 重扫。per-submission handle
  立即 drop —— 引擎双路发送（per-submission + 会话扇出），TUI 只消费会话泵，
  避免 Notice 重复入列。`/prompt` 已登记进 SlashCommand 枚举（弹窗可发现、
  支持内联参数、任务进行中可用）与 `/help`。

### 能力补齐（对标 codex / claude code / pi 审计后）

- **prompt 历史召回**：Up / Ctrl+P / Ctrl+N / Ctrl+R 此前全是死键 —— vendored
  `ChatComposerHistory` 跑在未接线的 `AppEvent` 往返上（对面是 vendored `App`），
  Ctrl+R 更糟：会真的开一个搜索会话然后永远出不来匹配。新增自包含
  `prompt_history.rs`：JSONL 落盘（temp + rename 原子写，崩溃不会丢全部历史）、
  Up 召回 / Down 越过最新一条还原草稿、跳过空与超长与连续重复、上限 500 条；
  多行草稿时方向键仍归 composer 移动光标；Ctrl+R 反向搜索（大小写不敏感子串、
  重复按找更旧匹配、Enter 接受、Esc 还原草稿）。
- **审批 always-allow 可收窄**：`[A]lways allow` 对 bash 原先写
  `shell_pattern: None` = 放行**所有** shell 命令，而 UI 只显示一行 80 字符
  JSON 摘要。新增 `[S]cope` 键按实际命令派生 `shell_pattern`
  （`git push origin main` → `git push *`，复合命令取第一段），命令解析用
  submodule 新加的 `resolve_bash_command`（按 cmd → command → cmdline 解析别名）。
  Notice 现在明确说出放行范围。
- **审批弹窗补 diff 预览**：Edit / Write 审批显示目标路径 + 最多 3 行 `-` /
  3 行 `+`（按字符截断，CJK 不会 panic）；审批块高度改为按内容动态计算。
- **`/checkpoint` 接 git**：此前每个按钮都是占位通知（"git auto-commit not yet
  wired" / "git reset --hard not yet wired" / "(placeholder)"）。新增
  `git_checkpoint.rs`：create = `git add -A` + 带前缀提交 + tag；list 走
  `for-each-ref refs/tags/zhuye-cp/*`（**必须打 tag**：rewind 会先做安全快照
  再 `reset --hard`，那之后安全快照已不在分支历史上，只有 tag 还指着它）；
  rewind 只接受本模块创建的 checkpoint 且**回退前先做安全快照提交**，脏树时
  未提交的工作不会被一次性烧掉。
- **图片附件真正进模型上下文**：`/image` picker 此前只往 composer 插一段
  `@<path>` 文本，而 `Submission::user_input_items` 从未被 TUI 调用 —— 附件
  等于被静默丢掉。改为走 composer 的真实图片附件路径，提交时构建
  `Text` + `LocalImage` items。
- **`/theme` 真正生效**：此前选完只打印 "display only — palette apply not yet
  wired"。新增语义调色板 `theme::Palette`（brand / dim / warn / danger / ok /
  info / plan），statusline 与 metrics 行改引角色而非硬编码颜色；`no-color`
  主题真正剥掉全部颜色，`light` 避开在白底上不可见的 `DarkGray`；选择持久化到
  `<zhuye home>/theme`（原子写），启动优先级
  `NO_COLOR` > `ZHUYE_TUI_THEME` > 持久化 > 深色默认。

### 修复（对标 codex / claude code 审计后的 TUI 层缺陷）

- **Ctrl-C 不再在回合进行中直接退出 TUI**：此前 Ctrl-C 无条件映射 `Exit`，
  长回合中误触即丢失整个会话。改为对齐 codex / claude code —— busy 时首次
  Ctrl-C 发 `Op::Interrupt` 打断当前回合，空闲时才一次退出；中断请求已发出而
  回合仍未收尾时，1.5s 内第二次 Ctrl-C 放行退出，保证引擎卡死时用户有出路。
  判定逻辑收敛到 `keymap::exit_key_action` 纯函数。
- **`/copy` 与 Ctrl+O 修复**：`adapter::agent_replies_in_order` 早已写好却零调用方，
  而 `copy_last_reply` / `copy_reply_n` / copy-history overlay 都只匹配整段
  `UiHistoryItem::Agent` —— 正常流式路径下 agent 正文全部以 `StreamedAgent`
  片段入 history，导致每次真实对话后 Ctrl+O 与 `/copy` 都报「no agent reply
  yet」。三处统一改走该辅助函数（合并连续流式片段为一条回复）。
- **`/mcp` overlay 不再显示假数据**：此前硬编码一份
  `[("node_repl", "Node.js REPL environment", "connected", 3)]` 虚构清单。改为
  由 `McpServerStarted` / `McpServerFailed` 生命周期事件 upsert 出
  `state.mcp_servers` 连接态快照，overlay 只读快照；没连上就如实显示
  「No MCP servers connected」，连接成功时展开协议事件本就携带的 `tool_names`。
- **全屏模式补绘 ask_user / question 面板**：`draw_fullscreen` 的 layout 漏了
  `question_h` / `ask_user_h` 两段，`--fullscreen` 下引擎阻塞在
  `AskUserQuestion` / `AskUser` 时用户看到的是空白，而键位仍被面板接管 ——
  表现为「界面卡死但按键有反应」。与 inline `draw` 对齐补齐。
- **自动压缩与配额耗尽不再静默**：`ContextCompacted` / `QuotaExhausted` 此前
  整条 `return None` 丢弃，用户看到的是「上下文突然变短」「模型突然不记得
  前面的话」「回合莫名停住」，界面上没有任何解释。改为 Notice，携带压缩策略 /
  移除消息数 / token 前后对比，以及配额 provider / credential / 用量 / 窗口
  重置时间。
- **`/diff` 窄终端下溢 panic**：`diff_render::render_change` 的 `wrap_cols - 4`
  在终端宽度 ≤ 4 时下溢（dev/test profile 开了 overflow-checks）。钳到
  `saturating_sub(4).max(1)`，调用侧 `open_diff_overlay` 的 width 也钳到 ≥ 8。
- `cargo fmt` 收口：`question_panel_key` 内 `apply_select` 签名单行化。

### 正确性收口（潜在 panic / 非原子写 / 无上限增长）

- `/diff` 之外的三处算术缺陷：pager 底栏百分比 `width - pct_w - 1` 在分隔条
  窄于百分比文本时下溢（debug panic / release 回绕成越界 x），装不下就整个不画；
  sixel 缓存 `frame.height()` 为 0 时除零 panic，补零维度守卫；`/usage` 图表
  `value * 4` / 周累加在 overflow-checks 下 panic、release 下回绕成负数让高用量
  渲染成低等级，统一改 `saturating_*`。
- 三处非原子写改 temp + rename：CLI `session export`（崩溃会把用户指定的导出
  路径截断成不完整 markdown）、pets sixel 缓存（`path.exists()` 快路径不校验
  内容，损坏条目会被当有效缓存复用）、prompt 历史与主题持久化。
- `state.history` 此前无上限增长（每个 `StreamedAgent` 片段、每条 `Notice`
  永久留在内存）。钳到 5000 条并同步下调 `history_tail` 游标 —— 它按 history
  下标寻址，不同步会让 scrollback 重复或漏渲染。完整内容本就在 rollout JSONL 里。

### 交互细节收口

- **Ctrl+D 不再吞草稿**：此前 Ctrl-D 在 composer 有内容时也直接退出，写了一半的
  提示词一次误触就丢。改为只在 composer 为空时退出，有草稿时交给 composer
  自己处理。
- **终端标题跟随状态**：此前只在启动时设一次，之后 model 切换 / 权限模式变化
  都不更新。改为每帧比对，变了才重发 OSC 序列（无脑重发是浪费）；非 git 仓库
  时用目录名，多个标签页仍可区分。
- **通知不再每轮都响**：此前每个 `TurnCompleted` 都发 "ZhuYe finished." ——
  用户刚敲完回车盯着屏幕时这是纯噪音。改为只在干了实事（工具调用 / 子代理）
  或回合跑超过 30 秒时才通知，对齐 claude code。
- **`/retry` 重试入口**：引擎对流式错误自带重试，但硬失败（配额耗尽 / 认证失效 /
  5xx 终结）之后用户此前没有任何重试手段，只能把提示词重新敲一遍。新增
  `/retry` 重发上一条用户提示词（走同一条插件命令展开路径）。

### 能力接线（对齐 headless zhuye-exec，引擎能力在 TUI 内真正可用）

- M4 完整装配：agent 定义（`.zhuye/agents/`）、技能系统（扫描 + 内置技能包 +
  `load_skill` / `read_skill_resource` 工具）、分层记忆（会话内存 + 项目/用户文件）、
  session notes（JSONL 落盘 + `add_session_note` 工具）、post-compact 文件恢复、
  子代理调用登记表、LLM 摘要压缩（`LlmSummarizer`，Role::Compact 路由，可选
  记忆固化）、prompt 构建器与 coordinator 模式注入。
- `[sanitize]` 脱敏器与 `[hooks]` hook engine（含自定义 shell hooks）注入
  AgentThread —— 此前两段配置在 TUI 内是死信。
- 子代理能力补齐：`[subagent_providers]` 独立 child registry、父技能共享、
  `call_<role>` 工具补入模型 always-on 可见集、`SubagentRuntimeRegistry` +
  会话取消令牌级联（退出 TUI 不留下飞子代理）。
- MCP：`[mcp_servers]` 连接管理器接线，外部工具注册进工具表，生命周期事件
  （started/failed）以 Notice 行进对话流；注册 MCP 资源读取工具。
- LSP：`[lsp_servers]` 连接管理器 + `lsp` 工具接线。
- telemetry：`[telemetry]` 本地 trace sink + `[langfuse]` 云端并行投递。
- 真实分词器：启用 zhuye-compact `tokenizer` feature（tiktoken），压缩触发
  阈值与上下文估算不再走 len/3.5 启发式。

### 会话恢复闭环

- `--resume <id>` / `-c` / `-r N` 启动参数真实消费：rollout 索引定位 → replay →
  历史预载注入引擎 + scrollback 回填渲染。
- `/resume` overlay 列出真实历史会话（rollout 索引，名字优先 `/rename` 落盘值）。
- `/archive` 落地：`[archived] ` 前缀重命名（可逆，rollout 暂无独立归档存储），
  y/n 确认后退出时执行；`/delete` 落地：删除当前会话全部落盘文件（JSONL +
  轮转副本 + 名字文件，不可逆），y/n 确认后退出时执行。

### 交互补全

- `/model` 真正切换模型（`AgentConfig::set_model`，registry 校验，下一回合生效）。
- 审批弹窗选 always-allow（a）时，Allow 规则持久化到 `~/.zhuye/permissions.toml`，
  重启后同类工具调用继续免审批。
- v1.4 子代理状态快照（`SubagentStatus`）接入 `/tasks` 面板实时刷新。

### 体验

- v1.4 `ToolCallOutputDelta`：长时工具（bash / web_fetch）输出逐段实时上屏
  （live 区 tail，最多 10 行）；`ZHUYE_TUI_TOOL_STREAM=0` 可关闭。

### 测试

- 重建 `test/` 离线测试套件（原脚本丢失）：`harness.py`（pty + pyte + TERM/CPR
  自动应答）、`run_all.py`（7 阶段入口）、unit / cli help / binary smoke /
  mock E2E / resume E2E（`-c` 回填断言）。

### 工程

- CI 增加 Windows 测试 job（发布产物已含 Windows 包）。


- TUI 表现层（ratatui / crossterm fork）：流式 markdown 渲染、60+ slash 命令、
  审批弹窗、Plan mode 闭环、fork/rewind/checkpoint、会话/任务/技能/主题面板、
  通知、IDE 上下文 IPC、双模式（inline / alt-screen）。
- 核心引擎由 [zhuye-agent](https://github.com/Asketisch/ZhuYe) 子模块
  提供（协议 v1.5：子代理可观测双通道、request_human_input 持久化、可插拔
  tokenizer 等）。
- 开源基建：LICENSE / NOTICE / CI / release / audit workflows。
