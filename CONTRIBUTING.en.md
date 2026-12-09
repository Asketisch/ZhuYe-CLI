# Contributing Guide

<p align="center">  <a href="CONTRIBUTING.md">中文</a> · <b>English</b>  </p>

Thanks for your interest in ZhuYe-CLI! This repository contains **only the
TUI presentation layer** (`crates/zhuye-cli`); the core engine is reused from
[ZhuYe](https://github.com/Asketisch/ZhuYe) via a git
submodule. Please read the architecture overview in the
[README](README.md) first.

## Development Environment

```bash
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
cargo build --release          # produces target/release/zhuye-cli
cargo test -p zhuye-cli      # TUI-side tests
```

Configuration lives in `~/.zhuye/config.toml` (provider / MCP / LSP / hooks /
permissions), or via the `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` environment
variables. For an offline experience use `ZHUYE_MODEL=mock/mock-1` (built-in
mock provider, zero network).

## Pre-Submit Checks

CI (ubuntu + macOS) runs the following; please pass them locally first:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
./tests/run_all.sh functional     # capability coverage layer (real binary + pty behavior assertions)
python3 tests/tools/coverage_audit.py --strict   # coverage audit
```

> **New features or behavior changes must be submitted together with their
> test scripts.** If you change externally visible TUI behavior (rendered
> text / key routing / overlays / slash commands / conversation turns /
> session persistence / CLI output), there must be a corresponding case in
> `tests/functional/`, asserting at the **behavior level** (visible screen
> text / persisted file contents / exit codes). "Exit code 0" or "does not
> crash" pseudo-assertions are not accepted. A new slash command also needs
> a new row in the `MATRIX` of `tests/functional/test_slash.py`, otherwise
> the coverage audit fails outright. The full checklist (change surface →
> test location) is in the "development process checklist" section of
> [AGENTS.md](AGENTS.md) (in Chinese).

The last two items gate the **functional surface** and complement the first
two **compile-surface** checks:

- `./tests/run_all.sh functional` launches a real `zhuye-cli` process and
  uses pty + screen snapshots to assert "what the user actually saw and what
  actually landed on disk", covering the runtime outcomes of all 87 slash
  commands. See [tests/README.md](tests/README.md) (in Chinese).
- `coverage_audit.py` parses the declared slash commands out of the Rust
  source and diffs them against the test matrix — **add a command without a
  test case and this fails immediately**. When changing slash commands, add
  a row to the `MATRIX` in `tests/functional/test_slash.py`.

> Prerequisites: `cargo build --release -p zhuye-cli` (the entry script
> builds it automatically if missing), Python 3 + `pytest` + `pyte`
> (`pip install pytest pyte`). Missing must-have dependencies such as
> pytest / pyte count as infrastructure errors, not as passing.

Note: clippy lint sets differ across rustc versions. If your toolchain is
newer than CI's, the bar is "no errors from `cargo check` + no new warnings".

## Code Conventions

- **Layering**: this crate only handles the presentation layer — event loop,
  layout, rendering, protocol-event adaptation (`tui/conversion.rs` is the
  single conversion boundary from protocol events to UI events). Engine
  capabilities are invoked through the submodule's library crates; engine
  logic is never re-implemented inside the TUI.
- **Wiring alignment**: capability assembly in bootstrap uses
  `zhuye-exec/src/bootstrap.rs` (headless) as its reference — before adding
  an engine capability to the TUI, check how it is wired there.
- **Comments**: explain "why", not "what". This project intentionally keeps
  a high comment density (recording pitfalls and design trade-offs), but
  only informative ones. **All code comments must be written in Chinese.**
- **Protocol evolution**: changes to the wire protocol (Submission / Op /
  EventMsg) belong to the ZhuYe repository; this repository only
  does consumer-side adaptation.
- **Slash commands**: all built-in slash command declarations, aliases,
  visibility, and statuses live in a single source of truth (`SLASH_REGISTRY`
  in `src/slash/registry.rs`), parsed by `crate::slash::parse_slash` and
  dispatched exhaustively in `tui/slash_exec.rs::execute_slash` — when
  changing commands, update `SLASH_REGISTRY`, `execute_slash`, the `MATRIX`
  in `tests/functional/test_slash.py`, and [tests/COVERAGE.md](tests/COVERAGE.md)
  §S (in Chinese).
- **Bilingual docs**: user-facing documents (README / docs/ / SECURITY /
  CODE_OF_CONDUCT / this file) are paired Chinese-English split files
  (`x.md` + `x.en.md`, with language switch bars linking to each other);
  after changing a Chinese version you **must sync the corresponding
  `.en.md`** — the English versions are outside CI gating but must be
  maintained together; long-term drift is not allowed. The AGENTS.md system
  and internal tests docs stay Chinese-only. (This rule's authoritative
  statement is in the Chinese version.)

## Submodule Workflow

The core engine (ZhuYe) is brought in via the git submodule
`zhuye-agent/`; this repository only does consumer-side adaptation. The
standard upgrade flow:

```bash
git submodule update --remote zhuye-agent   # pull the latest pointer
git -C zhuye-agent log --oneline <old-pointer>..HEAD   # read every change
cargo check -p zhuye-cli --all-targets       # verify the compile surface
cargo test -p zhuye-cli && cargo clippy -p zhuye-cli --all-targets -- -D warnings
git add zhuye-agent && git commit            # commit pointer and adaptation together
```

Key points:

- **Pointer changes must be committed together with the code adaptation** —
  moving the pointer without adapting the code leaves a repository that does
  not compile.
- After an upgrade, go through every new / changed public API: this
  repository directly depends on `zhuye-core`, `zhuye-protocol`,
  `zhuye-rollout`, `zhuye-telemetry`, `zhuye-config`, `zhuye-compact`, and
  others; API changes in these crates need corresponding consumption points
  here.
- **Prefer shared APIs**: when the submodule provides reading / aggregation
  capabilities (e.g. `zhuye_rollout::session_stats`), do not re-implement a
  copy of the aggregation logic here, or the two sides will drift.
- This repository's `AGENTS.md` records this project's architecture and
  constraints; the submodule-side notes live in `zhuye-agent/AGENTS.md`
  (both in Chinese).

### Wiring Log

> The table below is a pointer log kept in Chinese for precision — it is
> intentionally **not translated**. See [CONTRIBUTING.md](CONTRIBUTING.md)
> for the original.

| submodule pointer | wiring summary (kept in Chinese) |
| --- | --- |
| `5f45f0a` | v0.1.12 指针适配:根 Cargo.toml 镜像 `[workspace.lints]`(核心 crate 自 v0.1.9 起以 `[lints] workspace = true` 继承,跨 workspace 解析落到外层根清单,缺定义即 manifest 加载失败);补声明 zhuye-kms / zhuye-audit / zhuye-secrets / zhuye-fs / zhuye-git / zhuye-wasm / facade `zhuye`,移除已更名消亡的 `zhuye` 死路径;外部依赖版本对齐(pyo3 0.23→0.30、reqwest 补 gzip、新增 rusqlite / sha2 / aes-gcm / hkdf / wasmtime(-wasi) 30.0.1 / proptest);代码适配三处 —— `M4Deps` 新字段 `skill_dirs` / `bundled_skills`(TUI 与 exec 同口径:内置 skill 包默认关闭,`[active] bundled_skills = true` 显式开启),`PermissionRule.resource_glob`(TUI always-allow 不带资源上下文,填 `None`),`convert_event` 补 `SideChannelStarted/Finished/Status` + `ExtensionsRescanned` 分支(Notice 行透出,交互式频道视图留待后续) |
| `34238dd` | CI 修复批次:zhuye-sandbox 的 seatbelt 相关代码(`seatbelt_argv` / `seatbelt_profile` / 原子序号常量)补 `#[cfg(target_os = "macos")]` 门控,`seatbelt_argv` 另补非 macOS 占位实现(调用方按 status 运行时分派,占位实现运行时不可达),修复 Windows 编译失败(`std::os::unix` 不存在);macOS/Linux 行为不变,本仓库无消费点适配。该修复已以 `e7bbb4b` 并入 zhuye-agent main(烛夜更名后路径为 `crates/resources/zhuye-sandbox/`);本仓库指针暂留 `34238dd` —— 更名后结构本仓库尚不能消费,指针随外层更名适配一并前移,临时分支已删除 |
| `e4560bc` | 修复批次(D1–D7 收口):会话恢复回放换 submodule 共享 API —— `reader::replay` 升级后支持任意日期桶 + 轮转副本合并 + 文件名/内部 id 双入口,删除本仓库此前维护的全盘扫描 workaround(`resume.rs::collect_session_files`);`JsonlRolloutWriter` 恢复后续写原日期目录的原文件(会话不再被拆成两份);「会话不存在」仍显式报错(共享 API 返回空 Vec,包装层兜底) |
| `7912323` | **未接线 submodule 能力全量接线**(v1.5 / v1.7):`EventMsg::ToolCallArgsDelta` 流式工具参数(live 区渐进预览 + 参数摘要进调用行)、`EventMsg::Routing` 路由事件(failover / 冷却 / `SpecFallback` 跨模型降级)、`zhuye_rollout::search_sessions` 跨会话全文搜索(新增 `session search`)、`zhuye_config::resolve_model_spec` + `[model_discovery]`(`model = "free"` 运行时解析,配 `routing_policy_with` 传真实 spec)、`zhuye_llm::model_catalog` provider 模型清单 + 免费判定(`/model` 无参列出)、`zhuye_goal::GoalState` 权威读口(`/goal` 无参显示状态 + `--verify` / `--budget` 选项)、`zhuye_config::init_exporter` OTLP 分析遥测、`zhuye_config::ConfigWatcher` 配置热重载、`zhuye_mcp::curated_catalog` MCP 精选目录(`/mcp` overlay)、`zhuye_lsp::DiagnosticRegistry` 诊断(`/lsp`)、`AgentConfig::todos_slot` 待办清单(`/todo`)、`zhuye_sandbox::OsSandbox::status_line` 沙箱状态(`/status`)、`zhuye_stream::workspace_sync` 工作区克隆(新增 `workspace clone`)、`zhuye_discussion::cli::run` 多 agent 讨论(新增 `discussion run`)、`zhuye_integration::security_scan` 安全扫描(新增 `security audit`)、`zhuye_config::TuiNotificationsSection` 终端通知开关与通道(`[notifications.tui]` 真正生效);同时修 `[sandbox].os_level` 改 `Option<bool>` 带来的编译断点 |
| `d771c9e` | 动态 model 解析接线(`model = "free"` → 启动期经 `zhuye_config::resolve_model_spec` 从 provider 清单挑出真实 id,不再拿占位串 `provider/free` 去打请求)+ routing policy 改用 `routing_policy_with(已解析 spec)`(同步版 `routing_policy()` 会让占位串盖掉真实 id)。`SpecSlot.fallbacks` 跨模型降级链由引擎侧接通,TUI 沿用 `EventMsg::Routing` 兜底分支不新增 UI |
| `e4bc182` | 模型级 token 统计(`TokenCountEvent.model` → HUD / `/status` 按模型用量)、`zhuye_rollout::session_stats` / `all_model_usage` 接入 `session show` / 新增 `session stats`、`[telemetry].redact` / `max_bytes` / `record_tool_schemas` 真正生效、span 日志读取侧(新增 `traces spans`)、会话文件定位改走共享 API(文件名 thread id 与内部 `session_id` 可能不同) |
| `46dc156` | 提示词分层库接入 + `/prompt` 运行时管理 |
| `3cb791f` | `fetch_update` 弃用告警收口 + CI 编译修复 |
| `8564f66` | 安全边界与正确性收口(沙箱逃逸 / 路径穿越 / Plan mode) |
| `af0483b` | 持久 shell 状态 + `exec --image` 多模态 + `web_fetch` DNS rebinding 防护 |
| `bb2eaeb` | Linux CI 全绿(landlock 降级重试 + 环境自适应测试) |
| `d9b88de` | `/permissions` 弹窗修复 + MCP Prompts 工具接入 |
| `b625b5e` | `/rewind` 弹窗补齐 + clippy 门槛修复 |
| `ce57d48` | 核心审批设置用例改用无副作用 Prompt 探针,消除 Windows 无 OS 沙箱后端时的平台耦合;TUI 公开 API 与行为零变更,仅接线测试修复 |
| `e383206` | 核心文件任务存储的 Windows 文件锁修复:锁文件原以 `append(true)` 打开,Rust std 会刻意剔除 `FILE_WRITE_DATA`,句柄不带 `GENERIC_READ`,而 Windows 的 `LockFileEx` 要求句柄具备读权限 —— 加锁直接返回 `ACCESS_DENIED`(code 5),表现为文件任务后端在 Windows 上完全不可用。改为 `read + write` 打开后跨进程串行化恢复正常;TUI 公开 API 与行为零变更,仅接线上游 bug 修复 |
| `c728da8` | 上游补充:锁文件打开方式显式声明 `truncate(false)`(消除 `clippy::suspicious_open_options`,行为不变);本仓库无适配 |
| `9332aa9` | develop 分支接线(v0.1.8-39,**重叠功能全面改用 submodule**):①`/checkpoint` 的 git 实现收编 —— 删除本地 `git_checkpoint.rs`,改调 `zhuye_git::{create,list,rewind}`(前缀更名 `zhuye-checkpoint:`→`zhuye-checkpoint:`、`zhuye-cp/`→`zhuye-cp/`,见 COVERAGE.md D15);②分支 / PR 探测收编 —— 删除本地 `branch_summary.rs`(499 行),`zhuye_git::branch` 跑在 `CommandRunnerBridge` 上(本地 `WorkspaceCommandExecutor` app-server 传输边界保留,孤儿规则经借用型 newtype 桥接);③assistant git 指令解析收编 —— 删除本地 `git_action_directives.rs`,改用 `zhuye_git::parse_assistant_markdown`;④home 解析收编 —— 删除本地 `utils_home_dir.rs`,`find_zhuye_home()` 五处消费点改 `zhuye_config::data_dir()` 单一事实源(多 getpwuid 兜底);⑤原子写收编 —— 导出落盘 / 提示词历史 / 主题持久化 / sixel 缓存四处手写 temp+rename 改 `zhuye_fs::write_atomic`(失败保全 + symlink 穿透);⑥协议三事件接线 —— `SideChannelStarted/Finished` 以 Notice 进对话流,`SideChannelStatus` 查询应答丢弃;⑦根 `[workspace.dependencies]` 补 `zhuye-fs`/`zhuye-git` 镜像声明,删除已不存在的 `zhuye` crate 声明;新增 side-channel ×3 + 桥接 ×2 Rust 单测 |
| `411e282` | 核心 zhuye-git 命令超时 Windows 整树终止(Job Object,KILL_ON_JOB_CLOSE):孙进程不再逃逸,与 Unix `setpgid`+`kill(-pgid)` 对等;`timed_out_process_cannot_write_after_return` 的 Windows 恒红根因,本仓库无适配 |
| `cd4ad54` | 核心 zhuye-lsp / zhuye-mcp stdio 子进程 `env_clear` 后透传 Windows 运行时候选变量(SystemRoot/windir/ComSpec/PATHEXT 等):缺 SystemRoot 时 node.exe 等 CRT 程序在输出任何字节前崩溃,表现为连接 EOF/Cancelled 而非 spawn 错误;本仓库无适配 |
| `8e72bc4` | 核心 zhuye-shell 会话 kill Windows 整树终止(Job Object)+ env_clear 分支同补运行时变量;`zhuye exec`/常驻 shell 池在 Windows 上 kill 语义与 Unix 对齐;本仓库无适配 |
| `0cca4c6` | 核心 zhuye-telemetry / zhuye-audit 文件锁与追加句柄带读权限:Windows `LockFileEx` 要求 GENERIC_READ/GENERIC_WRITE,纯 append 句柄加锁直接 ACCESS_DENIED(code 5),`activity.rs` 5 个落盘单测的 Windows 恒红根因(此前被 zhuye-git 树杀卡死掩盖,从未跑到该二进制);与 `1c09f6a4→c728da8e` 的 zhuye-task 等三处同一口径的补漏;本仓库无适配 |
| `8abd4ed` | 核心 zhuye-tools safe_write 原子改名切到 FileRenameInformationEx(类 3 拒绝句柄根→Windows code 87,write/edit/plan_write 落盘恒红)+ plan_write 绝对路径按分量判定;本仓库无适配 |
| `770087c` | 指针 883a581 → 770087c:上游 `fix(ci)` 修 `zhuye-core/tests/single_turn.rs:1527` 的 redundant clone(本仓库 `cargo clippy --workspace --all-targets` 因 cargo 自动成员吸收把 submodule 测试目标纳入 lint 面而挂红)+ 覆盖计数刷新;区间内另含 56f8836(审批等待可被回合取消 / 审批落盘 / headless 自动应答)、9aa360f + ce57058(工具×模式×阻塞组合穷举修复与回归测试)、19321c5(Cargo.lock 补录)、4b5f384(docs i18n);协议层(`crates/protocol`)零变更,本仓库无代码适配 |
| `2fb502f` | 指针 770087c → 2fb502f:区间含四项引擎侧新增 —— ① `[[provider_group]]` 模型组(zhuye-config schema + builder,池名 = 组 id,热重载 / failover / `model = "free"` 清单发现自动兼容);② zhuye-llm models.dev 目录(`enrich_model_info` 内嵌快照,未知模型窗口 / 输出上限 / 思考档位自动填充,零接线收益);③ zhuye-skills skills.sh 目录发现(`fetch_index` / `search_entries`,本仓库暂未接线,留待 `/skills` picker 改造);④ zhuye-browser 新 crate(CDP 受控浏览器 + 8 个 browser_* 工具,经 `plugins/browser` 插件安装路径启用,不在本仓库依赖图,根 Cargo.toml 无需镜像)。本仓库代码适配四处:根 `[workspace.dependencies]` 补 `tar`/`flate2` 镜像声明(zhuye-skills 的 skills.sh tarball 解包以 `workspace = true` 继承,跨 workspace 解析落到本根清单,缺声明即 manifest 加载失败)+ `ZhuyeConfig::active_provider()` 返回类型由 `Option<&'static str>` 改 `Option<String>`(模型组 id 为动态值)→ `/model` 清单路径 `fetch_catalog` / `format_catalog` 调用点改传引用(tui/mod.rs)+ `config_reload::diff_sections` 补 `provider_group` 段比(此前改组配置后热重载 Notice 报「变更段: (无)」;引擎 exec 的 diff_sections 同样漏本段,submodule 只读,TUI 侧先行补上)+ `build_quota_tracker` 遍历 `[[provider_group]]` 显式枚举凭据的 quota 声明(provider 名 = 组 id;组级 api_key wrap 出的 default 凭据 quota 恒 None,无需处理);新增 config_reload ×1 + bootstrap_wiring ×3 Rust 单测;协议层(`crates/protocol`)零变更 |
| `8da90e5` | 指针 2fb502f → 8da90e5(v0.1.15-68):**配置模型 v2 大版本** —— `[[provider_group]]` 更名 `[[model_group]]` 并成为唯一接入单元(固定段 `[anthropic]` / `[openai]` / `[ollama]` 移除,v1 旧配置由 `load` 的迁移逻辑就地转成等价模型组,`[active].provider` → `[active].group`,`[subagent_providers]` → `[subagent_models]`,新增 `config_version` 字段);引擎 exec 的 diff_sections 自本版起已覆盖 `model_group`(2fb502f 行「TUI 先行补」的口径归位)。本仓库代码适配六处:① `build_quota_tracker` 改遍历 `cfg.model_group`(内置三段字段已不存在,组级 base_url 回退逻辑保留,`ProviderGroupSection` → `ModelGroupSection`);② `config_reload::diff_sections` 去 anthropic/openai/ollama 段比、`provider_group` → `model_group`、`subagent_providers` → `subagent_models`,并补 v2 新增段(ask_user_question / prompt_guard / subagents / postgres_session / sse_redis / bridge / voice / dap / acp),保持 TUI 补全版口径;③ bootstrap.rs + tui/mod.rs 共三处 `active_provider()` 改名 `active_group()`(签名不变 `Option<String>`),启动报错文案改「模型组」语汇;④ 根 `[workspace.dependencies]` 的 zhuye-kms 镜像路径跟移(abilities → integrations,上游 `6704a11` 归位);⑤ **门控型 bundled 插件接线**(上游 `7b4230c` 基建):工具注册从手工清单切到单一事实源 `zhuye_tools::register_builtin_tools_with_gates`(TUI 工具面由 17 → 27,补 BackgroundStatus / Worktree ×2 / RequestHumanInput / ToolSearch / NotebookEdit / Brief / GetContextRemaining / Checkpoint / Rewind;web_search / notebook_edit 按 `zhuye_plugin::bundled_tool_gates` 门控注册,`[plugins].disabled_plugins` 显式禁用 = 不进注册表),AskUserQuestion 上限改从 `[ask_user_question]` 段注入,verify-hooks 插件启用 = hooks 注入 `verification` / `test_runner`(build_engine 前),bootstrap_lsp 增 `lsp_plugin_disabled` 参数(`plugins.is_disabled("lsp")`,config 激活语义不变);⑥ 死文件 `cli/models.rs`(未在 cli/mod.rs 声明)同步 `active_group()` 防腐。功能用例:B10 / W10 断言口径改 v2 文案(错误含 `模型组` / `[[model_group]]`),新增 G5(门控默认态零变化)/ G6(`disabled_plugins` 注册门控行为级断言)×2;新增 config_reload ×1(subagent_models 段比)Rust 单测;协议层零变更 |
| `65c9e8e` | wasmtime 36.0.22 + xcb 1.7.1 安全升级(cargo audit 归零);本仓库无代码适配 |
| `c34c5a1f` | 指针 65c9e8e → c34c5a1f(v0.1.15-72 → -81;引擎 9 提交先落在 Desktop 侧本地克隆,远端 main/develop 暂仍在 65c9e8e,经本地路径互取):**v1.12 挂起交互 + 子代理会话血缘**。引擎侧:① `Event.seq` 会话扇出单调序号(additive,断线重连客户端做缺口检测用);② 协议新变体 `ContextComposition`(上下文组成六类估算,指纹去重)与 `InteractionResolved`(挂起交互任意路径了结通知);③ 挂起交互注册表(`ApprovalContext.pending`,`AgentThread::pending_interactions()` 查询面,plan 审批同表);④ 子代理落独立 JSONL(`SubAgentFactory::set_rollout_base` / `set_workspace`;`SessionMeta` 增 `parent_session_id`、`Fork` 增 `child_session_id`);⑤ zhuye-tools 新依赖 chrono(已在本根清单,无镜像补声明)。本仓库接线五处:`conversion.rs` 两新事件臂(seq 注释声明内嵌直连无缺口面、有意忽略)+ `adapter.rs` 新投影 `InteractionResolved`(五类挂起态按 id 精确清理 —— 审批 / plan 审批 / plan 进入确认 / 问答 / 询问;非 `Answered` 结局补 Notice 说明弹条去向)与 `ContextComposition`(纯数据面入 `context_usage.composition`,不刷屏)+ `/status` 两处实现(枚举通道 `SlashCommand::Status` 与 `SlashOutcome::ShowStatus`)经 `statusline::format_composition` 渲染组成分解 + `bootstrap_wiring::build_m5` 装配点补 `set_rollout_base(default_base())` / `set_workspace`(对齐 exec `bootstrap_m5`,开启子代理会话落盘与 workspace 继承)+ `session ls` 子会话 `↳` 血缘标注 / `session show` 补 `Parent:` 行。测试:conversion ×2 / adapter ×4 / statusline ×1 Rust 单测;功能用例 C11 / C12(血缘标注与 Parent 行)/ T10b(`/status` 组成分解)/ W14 扩展断言(子会话 JSONL 带 parent_session_id 与继承 workspace、父 Fork 回填 child_session_id) |
| `478deb6` | 指针 c34c5a1f → 478deb6(v0.1.16;引擎 4 提交):① `83875a8` **父上下文交接回归修复** —— 子线程落独立 rollout 后 submission_loop 历史装配走 replay 分支,首回合 replay 只有 SessionMeta,`preload_messages`(`context_tail` / pass_context_messages 父上下文交接)被整体丢弃 —— 修复为 rollout 无对话记录时用 preload 作种子历史;测试适配:子/孙会话落独立 JSONL 后 sessions 多文件,parallel / subagent_failure / nested 三文件按场景标记与 Fork 血缘定位父会话文件、resume 目标同步修正;② `e3e92e5` rust stable 1.100 起 `map_unwrap_or` 进默认告警组,四处机械改写(zhuye-tools approval/gate + plan_approval 的 now_ms / created_at_ms、zhuye-core model_call 上下文组成计量)—— 本仓 `-D warnings` clippy 面同样中招,子模块带入即愈;另上游清理 12 个零引用 workspace 依赖声明(上游根清单,本仓镜像面不受影响);③ `467607c` plan 草稿测试夹具写前兜底重建目录(macOS runner 实测 create_dir_all 成功后数微秒内 fs::write ENOENT,疑与并行 Drop 的 remove_dir_all 竞态相关);④ `478deb67` v0.1.16 版本 bump。本仓库代码适配:无(引擎侧自愈);子模块指针即本仓 release 内容)
| `e246299` | 指针 478deb6 → e246299(**main 历史改写后的强制前移**:478deb6 不在新 main 历史中,v0.1.16 的 4 提交以新 SHA 重放(86c35a9 等价),新 main = 86c35a9 + 24 提交,合入 develop 的 v1.x 能力面与 gated-bundled-plugins 分支)。引擎侧关键变化:① 协议新增 6 个 `EventMsg` 变体 —— 流锚点恢复 `StreamRecovery{Started,AnchorSelected,TailDiscarded,RetryStarted}`(additive 诊断族,不改 stream_error / agent_message_reset 语义)、`CacheWarming`(保温诊断推送,无对应 Op)、`McpElicitation`(server 请求宿主用户交互,回执 `Op::McpElicitationResponse`);② `TokenCountEvent` 增 `turn_total` 标记回合累计(与逐次快照一并累计会翻倍,协议文档明示);③ `PromptListEvent` 增 `groups` 两级目录分组(空 = 按 available 平铺退化);④ `zhuye_mcp::McpLifecycleEvent` 增 `Elicitation { event, respond }` 与 `ToolsChanged { server, tools }` 两变体(exec `bootstrap_m6` 有参考接线:waiter 表登记先于发事件 + 300s TTL fail-closed);⑤ S2 `/tasks` 反射路径不再经 `pollster::block_on`。本仓库接线六处:① `conversion.rs` 补 6 新事件臂(StreamRecovery×4 / CacheWarming → Notice 进度行;McpElicitation → Notice 说明已取消)+ `TokenCount` 臂增 `turn_total` 丢弃(HUD 最近一次调用与 /status 按模型·费用累计防翻倍)+ `PromptList` 臂附分组摘要;② `bootstrap_wiring.rs` MCP 转发 task 补双臂 —— `ToolsChanged` 按注册表现状差集反注册消失工具、新工具绑活连接重挂(提取纯函数 `removed_mcp_tools`),`Elicitation` 因本构建无交互面按 fail-closed 立即 cancel 回执(不登记 waiter 不等 TTL,事件仍转发保证可见性;已知限制见 COVERAGE.md D16);③ 移除零引用依赖 `pollster`(本仓 crate + 根声明);④ `[workspace.dependencies]` 无需补声明 —— 新增引擎成员(zhuye-eval / zhuye-computer-use / zhuye-browser / zhuye-shell / zhuye-git-tools / runtime/zhuye / runtime/zhuye-py)均不在本仓消费闭包,既有镜像清单解析通过;⑤ 测试:conversion ×6(McpElicitation form/link / CacheWarming executed·skipped / StreamRecovery 四事件族)+ bootstrap_wiring ×2(差集)+ mod.rs ×1(turn_total 丢弃)+ 既有 5 处构造字面量补新字段(PromptListEvent.groups ×2、TokenCountEvent.turn_total ×3);⑥ 文档同步:crate 篇契约 11、tui 篇契约 7、COVERAGE.md §1 矩阵行 + D16 |
| `e52bfda` | 指针 e246299 → e52bfda(v0.1.17;引擎 138 提交,含 main 强制前移后的能力面合流)。引擎侧关键变化:① `refactor(naming)` **全量更名 ZhuYe → Zhuye** —— 配置类型 `ZhuyeConfig` → `ZhuyeConfig`、`HooksConfig::from_zhuye_section` → `from_zhuye_section`(纯更名,签名未变);② 协议 `Op::Compact` 增 `instructions: Option<String>` 字段(v1.x `/compact <focus>` 附加指示,`None` = 普通压缩,wire 兼容);③ 协议新增 2 个 `EventMsg` 变体 —— `ToolExecutionUncertain`(恢复时发现结果未知的工具执行)与 `TaskBudgetSnapshot`(任务树预算快照);④ browser 后端改用 `agent-browser` **嵌套 submodule**(`third_party/agent-browser`,替换手写 CDP;JS 工具面,不入 cargo 依赖图);⑤ 修复类:rapid-refill 熔断失效与手动强制压缩静默失效、Seatbelt 放行 Mach IPC、subagent 支持续派已完成子代理、KMS/LSP/MCP/shell Windows 整批修复;⑥ 引擎侧重组(能力覆盖层测试分六子目录、zhuye-core misc.rs 拆分、model_discovery 归位、能力覆盖矩阵 401 → 432),本仓消费面不受影响。本仓库接线四处:① 全仓标识符随更名(`ZhuyeConfig` → `ZhuyeConfig` ×5 文件、`from_zhuye_section` ×1;bootstrap_wiring 两处 `&!`/`len on !` 系该类型解析失败的级联推断错误,随更名自愈,无独立适配);② `Op::Compact` 两处 emit(tui/mod.rs 枚举通道与 legacy `SlashOutcome::Compact` 路径)补 `instructions: None`(本构建 `/compact` 无参数解析,普通压缩语义不变,`<focus>` 附加指示留待后续);③ `conversion.rs` 补两新事件臂 —— `ToolExecutionUncertain` → Notice(与 StreamRecovery 同族,流恢复留痕)/ `TaskBudgetSnapshot` → 有意丢弃(回合级预算遥测,TUI 无消费面,token 用量走 TokenCount);④ `config_reload::diff_sections` 补 `cache_warming` 段比(引擎 exec 名单已有、本仓漏,改 `[cache_warming]` 后热重载 Notice 报「变更段: (无)」)。测试:conversion ×2 + config_reload ×1 Rust 单测;能力覆盖层(run_all functional)与覆盖自审全绿。嵌套 submodule 落地后消费需 `git submodule update --init --recursive`。文档同步:tui 篇契约 7、COVERAGE.md §1 诊断事件族行。跟进接线(submodule 更新审计二批):① `bootstrap_wiring::apply_feature_sections`(新纯函数 + 单测 ×3)把 `[tool_journal].strict` / `[turn_scheduling].serial` / `[task_budget].limits()` / `[dynamic_context].enabled` / `[provenance].mode` 五个区间新段映射进 `AgentConfig`,并补齐此前 TUI 一直未接的 `[cache_warming]` 保温调度器与 `[tool_results]` 结果预算(exec 同口径;此前 CacheWarming 事件投影是死接线 —— 调度器从未开启,事件恒不触发);② F01 prompt 注入 guard 挂 `tools.set_prompt_guard` + `cfg.prompt_guard/guard_stats`(env `ZHUYE_PROMPT_GUARD` > `[prompt_guard] enabled` > 默认开,与 exec 同口径;新增 crate 依赖 `zhuye-sanitize`,根清单原已镜像);③ `diff_sections` 补五新段 + 存量 `tool_results` 段比(单测 ×1);④ `/effort` 本地枚举补 XHigh / Max 两档(镜像五档早已在引擎,此前 `/effort xhigh|max` 被拒),单测扩展;⑤ 文档:crate 篇契约 12(特性段装配单点 + 新增段两处同步门)、COVERAGE.md §1 特性段装配行。未接线留观(exec 有、本仓无,改动面较深不随本批):`tool_defer_enabled`(MCP 按需加载,依赖插件门控 machinery)、`with_compact_main_prefix_slot`(compactor 前缀槽,需动 M4 构造签名)。 |
| `31aeaba` | 指针 e52bfda → 31aeaba(v0.1.17-55 → -67;引擎 12 提交,修复与测试基建批次)。引擎侧关键变化:① `ca7cc68` **safe_write 越界写改走强制审批** —— 写类工具(write/edit/delete_file/notebook_edit)经 `resolve_writable_path_with_approval` 接入:写根之外不再 `PathEscape` 硬拒,改走 `ApprovalGate::ask_tool_forced`(never-auto:压过回合策略/模式/分类器直通,权限规则与会话拒绝档仍生效;headless 无审批通道维持 PathEscape);工具错误 metadata 结构化(`error: {type, message}` + `kind` 向后兼容,新增 `ToolError::kind()`)—— 本仓只消费 `is_error` 布尔与文本,metadata 透明;② `686636a` rollout 增量回放(writer 内 `ReplayCache` + 字节偏移/行对齐指纹,cache 复用免全量重读)并收紧会话搜索边界(`search_sessions` 流式读 + `max_hits` 提前退出 + 大小写折叠偏移修复,公开签名不变)—— 本仓消费点(`resume.rs:33` 的 `reader::replay`、`cli/session.rs:452` 的 `search_sessions`、`list_sessions`)零适配,CJK 搜索正确性受益;`list_sessions` 改单次解析聚合标题/用量/消息数(公开结构不变);③ `gate.rs` 新增公开方法 `ask_tool_forced`(additive),`ask_tool_with_policy` 增 `pub(crate) forced` 参数(对外不可见);④ 其余:0f46449(BM25 搜索预算)、1e3ec91(shell 会话输出缓冲)、9af93b0(python/ts SDK 磁盘缓冲,本仓不消费)、dec0ada(品牌残留/fmt)、测试基建四提交(d45e2ab 共享脚本化假 LLM 网关 wire 级 + 5de8cf1 plan 会话 68 条 + 60d3295 网关能力 + 31aeaba/7a89764 网关 CI 门禁)。本仓库代码适配:**无**(公开 API 面全部增量式);行为验证:新增功能用例 W16(`tests/functional/test_flow.py` 越界写强制审批 —— `$HOME` 探针目标弹 `APPROVAL NEEDED` + `[y/n]`,批准后落盘工作区外,旧行为 PathEscape 硬拒不可能落盘),COVERAGE.md §1 W 组行 + §7 计数同步。验证:`make check` / `cargo test --workspace` / fmt / clippy `-D warnings` 全绿;功能覆盖层唯一失败面即 D17(banner 视口存量,新旧指针 A/B 同样失败,与本批无关);覆盖自审通过。文档同步:COVERAGE.md §6 新增 D17(resume 回填历史被 banner 点阵画挤出 34 行视口,`test_session.py` P3/P4/P8/P9 假红 —— 76667d4 提交信息已承认但未入册,本批补记) |
| `2eb2937` | 指针 31aeaba → 2eb2937(v0.1.17-67 → -77;**main force-push 重写**:31aeaba 等价重放为 9992df9 一线 + 6 个新功能/修复提交,共 18 提交)。引擎侧关键变化:① `3a7a493` **F19 Persona / 用户偏好接线** —— zhuye-memory 增 `persona.toml` 档案解析与 `PreferenceStore`(`$ZHUYE_HOME/preferences.json`,pending/active/rejected 状态机);zhuye-core `M4Deps` 增三字段 `persona_enabled` / `persona_paths`(工作区在前、用户级在后取第一个存在者)/ `preferences_path`(pre_loop 每 turn 注入,仅 active 参与;`AgentState` 每 turn 新建使缓存天然 turn 作用域);`AgentConfig` 增 `subagent_scope` 标记与 `PromptSnapshotSlot.mutable_memory` / `mutable_persona` 可变注入段新鲜度校验(内容变化 → 快照判失效 → 按新值重渲染一次);exec 新增 `tools/preference.rs` 工具(observe 走审批门记 pending / list 只读)与引擎 CLI `preference` 子命令(ls/accept/reject/forget,审批门用户侧);② `d9fc197` 子代理角色提示词与工具变体按模型智能切换(subagent 工厂 spawn 时按子代理实际模型解析 `subagent.explorer` 等 section,explorer 兜底 `system_prompt` 改**空串** —— 启动期焊死文案即失去按模型切换能力);③ `d5fc97f` Google AI(Gemini)线格式(`endpoint = "google"`,zhuye-llm `providers/google.rs` +1471,additive;本仓 ModelRegistry 消费点零适配);④ `2eb2937` **子代理越界写恒为硬拒** —— `ToolContext.subagent_scope` 置位时 sandbox 的 AskApproval 分支直接 PathEscape,堵住「父级 `tool = "write" allow` 权限规则把强制询问静默直通」的逃逸向量;主线程「越界写经审批」语义不变(W16 不受影响);⑤ 其余:CI 方案两提交(仅 develop/tag)、品牌门禁脚本解析收窄、测试基建三提交(gateway runner 补拷 / 计数 518→520 / CI 接入)。本仓库接线四处:① `build_m4` 补 `M4Deps` 三新字段(`persona_enabled = cfg.active.persona.unwrap_or(true)`、`persona_paths` 同 exec 口径、`preferences_path = $ZHUYE_HOME/preferences.json`);② 注册 `zhuye_exec::PreferenceTool`(crates/zhuye-cli **新增 zhuye-exec path 依赖** —— 该 crate 是工具唯一导出源,workspace 镜像声明原有);③ 新增 headless 子命令 `preference`(cli/preference.rs 照搬引擎 `runtime/zhuye-cli/src/commands/preference.rs`;没有它 pending 永远无法转 active,注入循环断链);④ `build_m5` explorer 兜底 `system_prompt` 改空串(与 exec bootstrap_m5 对齐)。协议层零变更(TUI 适配面不受影响);`PromptSnapshotSlot` 两新字段由引擎 resume 路径自填,本仓 resume.rs 不直接构造。测试:功能用例 ×6 —— T12 / T13(persona 注入与显式关闭,以 `/status` 组成计量 `system_prompt` token 做同沙箱基线对照:注入严格增大 / 关闭相等;system prompt 不上屏,echo 回显远超视口滚出,组成计量是屏上唯一稳定锚)、W17(preference 全链路:observe 走审批门 → pending 落盘且不注入 → `zhuye-cli preference accept` → 同会话下一 turn 注入;注入断言以 model-io trace 请求 `system` 为锚 —— `/status` 是历史行,旧面板拷贝会被 wait_text 误配不可二次读数;trace 异步刷写需轮询)、C13–C15(preference CLI:空库占位 / 未知 key no-op 不写盘 / reject-forget 状态机循环);cli_core.sh 补 preference 参数面 6 断言;COVERAGE.md §1 矩阵三行 + F19 装配行 + §2 明细 6 行 + §3 CLI 清单 14→15 + §4 接线面行 + §7 计数(227→233,cli_core 45→74)。文档同步:crate 篇契约 13(F19 四件同步门)、cli 篇契约 7 + 导航行、根导航表 headless 行、README / README.en CLI 章节、docs/architecture.md 双语分层表 |
| `9d7def3` | 指针 2eb2937 → 9d7def3(引擎 1 提交,**上游 Windows 用例门控**;同批附本仓 D17 修复,见下)。`fix(hooks)`:zhuye-hooks `shell.rs` 的 `matcher_does_not_skip_non_tool_events` 回归用例按 `cfg(unix)` 门控 —— 该用例以真 `sh` 往返(`printf ran >> marker`)断言非工具事件不被 matcher 跳过,Windows 无 `sh`(ShellHook spawn 恒败、marker 不存在)断言 NotFound panic,被本仓 Windows `cargo test --workspace` 判红(本仓 cargo 自动成员吸收 submodule 测试目标;引擎自有 CI 不跑 Windows 故上游未拦住)。与 `hook_subprocess_cannot_see_secret_env` 的宽断言不同,这条硬依赖 sh 语义,门控写法沿 `metadata.rs` `copy_xattrs_individually` 修复字条先例。本仓同批 D17 修复(`tui/mod.rs`):resume 场景(`prior_messages` 非空)收起 banner 点阵画 —— 恢复屏幕总高 34 行视口装不下回填历史,顶部用户消息滚出屏顶致 P3/P4/P8/P9 恒红;恢复屏幕属于历史,点阵画是首屏装饰,全新启动 banner 照常(B1/B2/B2a 不受影响)。P3/P4/P8/P9 转绿,功能覆盖层自 76667d4 起首次全绿 |
| `df4081d` | 指针 9d7def3 → df4081d(引擎 4 提交:修复与测试基建批次)。引擎侧:① `e5079d9` **MCP 工具注册表竞态** —— bootstrap_m6 启动期注册从并发 spawn 任务收拢进 internal_rx 串行循环(`Started` 与 `ToolsChanged` 共用 `sync_mcp_server_tools`,按 manager 权威快照对账并先于 McpServerStarted 发出),manager.rs 快照版本校验与写入合并单次写锁,消除「ToolsChanged 刚反注册旧工具、迟到的启动任务拿陈旧快照又插回」;② `df4081d` **配置监听虚假热重载** —— `ConfigWatcher::try_reload` 的 Debug 串哈希去重对含多键 HashMap 的配置半数概率误触发空 diff 重载,改结构相等比较(引擎侧,本仓经 ConfigWatcher 透明受益);exec `handle_reload` 仅在模型/端点/窗口覆盖相关段变化时才 `apply_to_registry` 重建连接池;③ `0b69d12` 回归修复 —— `ToolError` serde 内部标签枚举拒绝字符串 newtype 变体导致 ShellHook/WasmHook 在 PostToolUseFailure 序列化阶段静默失效(私有 `ToolErrorWire` 线格式代理,Rust 签名零破坏,本仓透明)、plugin `CommandRegistry::register_user_dirs` 多目录合并(此前 `~/.zhuye/commands` 空目录会整体覆盖工作区命令;本仓经 `bootstrap_plugins` 门面透明受益);④ `331a54e` 能力覆盖计数 520→522 + shell 钩子测试补 unix 门控。本仓库接线两处镜像 + 七处缺口补齐(对表 exec headless 审计):**镜像** ① `bootstrap_mcp` 启动注册收拢进串行循环(提取 `sync_mcp_server_tools`,复用本仓单测锚定的 `removed_mcp_tools` 求差集,spawn 任务只留 start_server);② `config_reload::handle_reload` 补 `registry_cfg_changed` 守卫(纯函数 + 单测:仅 `model_group`/`active`/`model`/`context_windows`/`model_discovery` 五段变化才重建池)。**缺口** ③ `MemoryTool` 注册(exec bootstrap_m4 有、本仓漏 —— 模型侧只有 `/memory` slash 的 UI 面,agent 自身读写不了记忆;随 `zhuye_memory::bootstrap_stack` 切换,兼容 `ZHUYE_MEMORY_BACKEND=sqlite`);④ compact **主前缀槽**(`CompactPrefixSlot` 经 build_m4 新参传入,摘要器 `with_main_prefix_provider` 复用主循环前缀命中主缓存,AgentConfig `with_compact_main_prefix_slot` 共享 —— e52bfda 行「未接线留观」清账);⑤ 压缩触发阈值窗口联动(`compactor_config_with_window`,每模型窗口 × `[compact].trigger_ratio`,替换一刀切旧默认);⑥ `[sandbox]` 段执行面(`with_sandbox_default/writable/network`,经 `OsSandbox::resolve`;此前只桥接 env 供 /status 展示,执行面是死配置);⑦ `[model].reasoning_effort` 初始思考强度(`with_initial_effort`)+ ⑧ `[routing.main.complexity]` effort→模型分级路由(`with_effort_model_routes`)—— 两者此前均为死配置;⑨ `tool_defer_enabled`(tool-defer 门控插件映射,默认关,此前显式启用是死配置);⑩ models.dev 目录后台刷新(`zhuye_llm::refresh_if_stale`,mock / `ZHUYE_MODELS_DEV_REFRESH=0` 跳过)。测试:config_reload ×1(`registry_rebuild_gated_on_model_related_sections_only`);`make check` / `cargo test --workspace`(153 二进制全绿)/ fmt / clippy `-D warnings` / 功能覆盖层全绿。文档:crate 篇契约 14(装配对表单点)、COVERAGE.md §4 接线面扩行 |
| `e8b04b3` | 指针 df4081d → e8b04b3(引擎 27 提交:**Model Routing Plugin v2 + Smart Switch 钱包配额 + 后台驱动/热重载全面对齐**)。① **Plugin v2 与模型路由迁移**:引入 `zhuye-model-routing` 依赖及根 `[workspace.dependencies]` 镜像,`bootstrap` / `config_reload` 切换至 `bootstrap_plugins_v2` / `reload_plugins_v2`,挂载 `ModelRoutingPlugin::from_zhuye_config`(接管复杂度/fallback/冷却与 `models.dev` 刷新,移除 `with_effort_model_routes` 与手动刷新)及 `register_user_commands`(`.zhuye/commands` + `$ZHUYE_HOME/commands`);`ChatComposer::set_plugin_commands` 补 `sync_popups()`,热重载经 `ConfigReloaded { plugin_commands }` 刷新弹窗命令;`/status` 增 `routing: model-routing=… · smart-switch=… · coordinator=…`。② **Smart Switch 9 类钱包配额与组耗尽告警**:`build_quota_tracker` 映射 DeepSeek / Moonshot / SiliconFlow / StepFun / OpenRouter / Novita / ZhipuBalance / AiHubMix / NewAPI 凭据并接 `SmartSwitchController`(门控于 `bundled_plugin_enabled("smart-switch")`)及 `tui/mod.rs` 后台轮询(`ZHUYE_SMART_SWITCH_POLL_SECS`);`views/routing_status.rs` 补 `GroupDrained` 格式化与 `update_drained_groups` 恢复重告警;`tui/conversion.rs` `QuotaExhausted` 在 `max_tokens == 0 && used_tokens == 0` 钱包模式改余额不足文案。③ **启动/参数/热重载与驱动对齐**:`TuiArgs` 增 `--full-auto`(别名 `--yolo`,与 `--plan-mode` 互斥 → `PermissionMode::Bubble`);`SlashCommand::Compact` 开启 `supports_inline_args`,经 `SlashOutcome::Compact { instructions }` 与 `submit_compact` 支持 `/compact <focus>`;`bootstrap` / `bootstrap_wiring` 对齐 `TaskManager::with_hook_engine`、`<workspace>/.zhuye/permissions.toml` `project_store`、`default_skill_dirs`(`.agents/skills`)、`data_path_or_relative`、`apply_active_tool_filter`(`tools`/`disabled_tools`)、`effective_context_window_overrides` + `zhuye_llm::set_context_window_overrides`、`factory.set_parent_config`、`ActivityLogger` `pump_events`、`AgentsMdHook`、`CrossSessionRecallHook`、`CronTool` + `spawn_cron_driver`、`wire_goal_queue_plugin`、`spawn_memory_consolidation_task`、`spawn_autopilot_driver`、`compactor_base.set_trigger_policy`、`apply_hook_toggles`;`config_reload.rs`(`ConfigReloadDeps` + `CancellationToken`)完整对齐 `zhuye-exec/src/reload.rs`(含 `mcp_manager.reload`、`apply_coordinator_from_config`、`set_token_budget` / `set_max_iterations` / `set_child_registry` / `enable_cache_warming`、async `resolve_model_spec` + `SessionConfigured` 等)。④ **CLI 与并发锁**:`cli/preference.rs` 改 `zhuye_memory::update_preferences` 跨进程文件锁;`cli/traces.rs` 与 `picker/traces_overlay.rs` 遵循 `[telemetry].dir`。测试:新增 Rust 单测 10 条 + 功能用例 8 条(B16 `--full-auto` / S9 `/compact <focus>` / S10 `/status` routing / W18 `AGENTS.md` / W19 `.zhuye/commands` / H8 402 钱包 failover / H9 `model-routing` 分级路由与禁用门控 / C16 `traces ls [telemetry].dir`)+ `cli_core.sh` 参数断言 |
| `d3a8be1` | 指针 e8b04b3 → d3a8be1(v0.1.19-4,**Background Watch 后台任务监控 + 执行面残留对账全收口**)。引擎侧:新增默认开启 bundled 插件 `background-watch`(`BackgroundWatchPlugin::with_policy`,暴露 `background_wait` / `background_kill` 工具与防轮询 hook、开启空闲自动唤醒 `bg-wake-*`)、协议 `EventMsg::BackgroundTaskUpdated(BackgroundTaskEvent)` 与 `Op::KillBackgroundTask { task_id }`。本仓库接线:① `conversion.rs` + `adapter.rs` + `events.rs` 补 `BackgroundTaskUpdated` 全状态映射与 `state.bg_tasks` upsert + Notice 行,并识别 `bg-wake-*` `TurnStarted` 不污染 `user_prompt_turns`;② `bootstrap.rs` 挂载 `BackgroundWatchPlugin::with_policy(thread.background_watch_policy())`,补齐 `with_approval_context(factory.approval_context())`、resume 恢复 `last_prompt_snapshot` + `recovered_tool_executions` + `unsettled_inputs` 启动告警;③ `bootstrap_wiring.rs` + `bootstrap.rs` 装配 `SideChannelDriver`(`build_side_channel_factory`,隔离工具并摘除 `recorder`)并打通 `/side <msg>` / `/btw <msg>`(`Op::StartSideChannel`)与 autopilot 旁路;④ `/ps` 列实时 `BackgroundTaskQueue` 快照、`/stop [id]` 与 `/clean` 派发 `Op::KillBackgroundTask`、`/tasks` overlay 增 `Background` 分区、`/status` 增 `background: watch=on/off · active=N`、`help_lines()` 同步。测试:Rust 单测(conversion ×2 / adapter ×2 / tasks_pager ×1 / tui ×1 / bootstrap_wiring ×1)+ 功能用例(S11 `/side` / T17 后台自动唤醒+`/ps`+`/tasks` / T18 `/stop` 强杀 / T19 `disabled_plugins=["background-watch"]` 禁用门控 / T20 `background_wait` 工具) |
| `b65a330` | 指针 d3a8be1 → b65a330(v0.1.19-7,**CI 门禁事故修复批次**;引擎侧 3 提交:`8025be9` 上游 develop 三处门禁修复 + `95307a8` Windows unused_mut 修复 + 合并提交)。**① Windows 编译面**:`zhuye-recovery` 的 `active_files.rs` 符号链接逃逸用例把 `#[cfg(unix)]` 门控打在 `msgs.push(...)` 语句上,Windows 侧该语句消失后 `let mut msgs` 再无写入点,`-D warnings` 把 unused_mut 升为硬错误 —— 本仓 `cargo test --workspace --all-targets` 在 Windows 上编译失败(本仓 cargo 自动成员吸收 submodule 测试目标;引擎自有 CI 的 Windows job 只跑 `-p zhuye-tools -p zhuye-config -p zhuye-core -p zhuye-rollout --lib`,不含 zhuye-recovery,故上游未拦住)。上游修法:门控从语句移到 **vec 元素**上,`mut` 整个去掉,两个平台都不再有未使用绑定。本仓无消费点适配。**② 本仓 Windows-only clippy**:`windows_sandbox_prompts.rs` 的 `AskForApproval::from(p.approval)` 命中 blanket `From<T> for T` 恒等实现,被判 useless_conversion —— 该文件是 `#[cfg(target_os = "windows")]`,故只在 Windows 编译面出现;改为直接取 `p.approval`(`AskForApproval` 是 Copy)。**③ macOS runner 标签**:见「CI 修复记录」小节。验证:本地交叉 `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu` 从 3 错误降到 0(需 mingw-w64:`brew install mingw-w64`);`cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets --locked -- -D warnings` / `cargo test --workspace --locked --all-targets` 全绿 |
| `611b20c` | Pointer b65a330 → 611b20c (**full capability parity & wiring batch**). **① Mirrors & bootstrap**: mirrored `zhuye-session`/`zhuye-secrets`/`zhuye-pipeline` in root `Cargo.toml` (`make check-mirror`: 85 synced); `bootstrap`/`bootstrap_wiring` delegate telemetry, sanitization, M4/coordinator setup, quota tracking, `apply_zhuye_config`, activity logger, and plan/edit hooks to `zhuye_session` while preserving TUI shared `FilePermissionStore`, `resolve_sandbox_baseline`, `build_tool_env`, `AgentsMdHook`, `CrossSessionRecallHook`, and `MemoryTool`/`PreferenceTool`; `config_reload` delegates to `old.diff(new).affects_model_registry()` / `section_names()`. **② Full 23-subcommand headless CLI**: wired `exec`, `serve`, `login`, `init`, `mcp`, `config`, `secrets`, `doctor`, `models`, `plugin` (+ `marketplace`), `skill`, `lsp`, `hooks`, `task` (+ `team`), `pipeline`, `update`, `version`, plus `discussion ls` and `workspace ls`. **③ TUI startup flags & slash/picker parity**: added `--agent`/`--prompt-profile`/`-i|--image`/`--plugin` while preserving `--plan-mode` conflicts and `-c`/`-r`/`--resume` mutual exclusion; wired `/memories`, `/agent`, `/debug-config` (`popup_visible: false`), `/title`, `/hooks [ls|enable|disable]`, `/skills reload`, `/side [ls|cancel]`, `/fork <name>`, `/rewind` (exact `to_turn_id`), and `skills_hub` backed by `SkillsCatalog` + `bundled_skills()`. **④ Interactive MCP elicitation & events**: `bootstrap_mcp` registers `factory.approval_context().mcp_elicitations` before emitting `EventMsg::McpElicitation` with `ZHUYE_MCP_ELICITATION_TTL_SECS` fail-closed `cancel` timer; interactive `Link`/`Form` UI dispatches `Op::McpElicitationResponse`; `PermissionBubble`/`CollabMessage` surface as Notices. **⑤ Tests & audit**: `coverage_audit.py --strict`, `cli_core.sh`, `cli_modules.sh`, `test_cli.py` (C17–C21), `test_boot.py` (B17–B18), `test_slash.py` (S12), and `test_plugin.py` (`plugins/plugin-demo` path fix restoring G1–G4) all green |
| `7157b5d2` | Pointer 611b20c → 7157b5d2 (v0.1.19-18, **engine architecture deepening + `experimental` feature gating batch**). Engine side: ① new `zhuye-session` shared assembly layer (`extensions` / `queue_driver` / `tools` — the five session tools now live here), `zhuye-exec` re-exports `CronTool`/`GoalTool`/`MemoryTool`/`PreferenceTool`/`QueueTool` from `zhuye_session`; ② `zhuye-core` gains three modules — `ledger` (single source of truth for session ledger & resume hydration), `prompt_cache` (request-scoped system-prompt prefix cache with atomic invalidation) and `reminder` (unified `<system-reminder>` envelope); `AgentConfig` gains `inheritable_policy()` for uniform subagent policy inheritance, `pre_hydrated` session projection and the session-scoped `loop_guard`; ③ `zhuye-exec` stdout writes are consolidated into a single `SessionEventBus` writer thread (activity audit is tee'd by the bus, no more double writes); ④ 17 crates gate their experimental capability modules behind `[features] experimental` (postgres session backend / SSE Redis / CoW sandbox / egress allowlist / Windows sandbox FFI / context governance / LLM approval reviewer / long-tail memory / hybrid retrieval / feature-flag registry / prompt mentions+rules / code_mode / task graph / dynamic pipeline flow / long-horizon autonomy / external agent orchestration / subagent governance / `RoleBinding`+`CapabilitySlots`). This repo adapts in five places: ① root `[workspace.dependencies]` adds `features = ["experimental"]` to 16 engine crates and `crates/zhuye-cli/Cargo.toml` gains the same feature (`default = ["experimental"]`) — **this is what guarantees “every submodule capability is usable inside the current project”**; ② `zhuye_stream::GoalProbe` / `GoalProbeSnapshot` / `GoalProbeStatus` / `with_goal_probe` were removed from the engine (multi-turn goal orchestration moved to the runtime-layer `zhuye_session::start_queue_driver`; `zhuye-stream` now only owns persistent FIFO + atomic claim/settle), so `bootstrap_wiring::wire_goal_queue_plugin` delegates to `zhuye_session::wire_goal_queue_plugin` (same contract as `zhuye-exec` / `ZhuyeBuilder`; the cross-layer 150 ms polling probe is gone); ③ `spawn_cron_driver` now delegates to `zhuye_session::wire_cron_scheduler` and `register_tui_m4_tools` delegates to `zhuye_session::register_session_m4_tools` (removing the duplicated assembly between TUI and engine), with the five session tools re-homed to `zhuye_session::*`; ④ `zhuye_core::config::PromptSnapshotSlot` gained `permission_mode` / `tools_fingerprint`; `bootstrap.rs::restore_prompt_snapshot_if_matching` fills them in and now uses the shared API `zhuye_core::ledger::extract_mutable_sections_from_system_json` to restore `mutable_memory` / `mutable_persona` (fixes the cross-restart prefix cache never hitting); ⑤ `cli/doctor.rs` follows the engine's `#[cfg(feature = "experimental")]` split for the postgres session backend. Dependency surface: `wasmtime` / `wasmtime-wasi` 36.0.22 → **36.0.24** (aligns with the engine's RustSec batch RUSTSEC-2026-0633/0634/0637/0638/0639/0640/0642/0646/0648), `url` 2.5.8 → 2.5.9; `make check-mirror` passes (85 mirrored entries + lints rules) |
| `e790f44c` | Pointer 7157b5d2 → e790f44c (v0.1.19-30, **sandbox `.git` protection + goal stop semantics + subagent approval source**; 12 engine commits). Engine: ① `[sandbox].protect_git` is tri-state (`None` protects `.git` but a `FullAccess` turn may write it, `Some(true)` always read-only, `Some(false)` allows workspace `.git` writes while `.agents`/`.aws`/`.zhuye` stay hard-denied); ② an unset goal `token_budget` no longer falls back to `DEFAULT_TOKEN_BUDGET`, with `GoalStopReason::{BudgetLimited,RepeatedBlocker,NoProgress}`, `NO_PROGRESS_THRESHOLD`, and an explicit `ErrorEvent` on stop; `[goal].max_turns` is applied via `apply_zhuye_config` → `with_goal_max_turns`; ③ `ApprovalRequestEvent` gains `source_role` / `source_session_id`, filled when a subagent forwards an approval; ④ subagents inherit the parent approval/sandbox policy and `Compactor` (`set_parent_config` was already wired); ⑤ dev/test profiles use `line-tables-only` plus package `debug=0`, and `make gc` matches Cargo 1.100. This repo: ① `resolve_sandbox_baseline` returns `protect_git` and treats any sandbox field (including `protect_git` alone) as configured, then the main session and `SideChannelSecurity` call `with_sandbox_protect_git` so a later `with_sandbox_default(None)` cannot wipe the shared-layer switch; ② the approval bar shows a source line and the notification summary is prefixed `子代理 <role>:`; ③ bare `/goal` prints 「不设上限」 and the no-progress counter; stop errors keep flowing through the existing `EventMsg::Error` projection. No new experimental modules, so the feature surface is unchanged. Tests: Rust units (sandbox baseline / side-channel `protect_git` / conversion source / approval-bar source / goal budget and stall) plus `build_tooling.sh` assertions 18→24 |
| `038b4e47` | Pointer e790f44c → 038b4e47 (v0.1.19-31, **upstream test lock**; 1 engine commit). `zhuye-tools`' `untrusted_force_sandbox_preserves_allow_git_write` was the only sandbox test in that file not holding `SANDBOX_ENV_LOCK`: under concurrent `cargo test`, other cases `unsafe`-mutate `ZHUYE_SANDBOX_OS_LEVEL` and can race this test's `sandbox-exec`, punching through the Seatbelt deny on `.agents` (macOS CI flake; passes alone). The test now holds the lock for the whole body and allows `clippy::await_holding_lock`. The diff is inside `mod tests` only — no public API, protocol, config, or experimental-module change. This repo: **no code adaptation** (the e790f44c `protect_git` / goal-stop / approval-source wiring still covers every consumer; the feature surface is unchanged, and “every submodule capability is usable in this project” stays guaranteed by the existing `experimental` mirror plus the `experimental_surface` gate). |
| `2e903947` | Pointer 038b4e47 → 2e903947 (v0.1.20; 15 engine commits, **Stage 2 default built-in plugin suite + OAuth credential pool + S1–S4 milestone batch**). Engine: ① OAuth credentials (`zhuye-secrets` encrypted payloads and `secret://` references, `zhuye-config` credential pool gains an OAuth resolver and cursor endpoint, `zhuye-llm` dynamic credential resolution + one-shot 401 refresh + vendor quota adapters, `CredentialConfig` gains `auth_mode` / `extra_headers`); ② S1–S4 milestones (plugin infrastructure consolidation, model-triplet cooldown / circuit breaker / free-pool compliance, SpillLocator isolated artifact locators / memory claim leases / skill candidate zone / TurnMeterSnapshot, sandbox egress allowlist / ApproveEdited re-validation / execution-engine readiness); ③ Stage 2 default plugin suite: `zhuye-session` adds `bundled_plugins` (arena / btw / deliverables / memory_curator / workflow_dag) and the `plugins.rs` **single source of truth** `default_runtime_plugins` (13 built-ins) + `thread_plugin_sinks` + `reload_runtime_plugins`; `PluginBootstrapOptions` gains `prompt_sections_sink` / `traffic_transforms_sink`; ④ protocol additions: `EventMsg::WorkspaceChanges` (turn-end workspace-change aggregation, emitted by the `deliverables` plugin) and `ReviewDecision::ApproveEdited { edited_args }`; ⑤ gate shrink: the `#[cfg(feature = "experimental")]` gates on `code_mode` (zhuye-tools), pipeline `durable`+`flow` (zhuye-pipeline) and several sandbox segments (zhuye-sandbox) are **removed** (promoted to stable); no new gates. This repo (8 compile-error-driven fixes + 1 alignment): ① the bootstrap.rs §9.5 plugin mount collapses from two hand-built plugins (ModelRouting + BackgroundWatch) to `zhuye_session::default_runtime_plugins` + `thread_plugin_sinks` (aligning with c4fee41b's Stage-2 mount semantics); ② `bootstrap.rs::restore_prompt_snapshot_if_matching` fills `frozen_sections_fingerprint: None` (disk-restore compatibility, same as `tools_fingerprint`); ③ `bootstrap_wiring.rs::apply_feature_sections` forwards the new `[tool_results].emit_locator`; ④ `tui/conversion.rs` adds a `WorkspaceChanges` → 「📦 回合交付物」 Notice projection (>8 files fold to a count, `★` marks presented deliverables, empty summaries dropped); ⑤ `tui/key_router.rs` approval labels gain the exhaustive `ApproveEdited` arm (the TUI has no arg-editing entry yet — desktop-only); ⑥ three test construction sites fill `CredentialConfig.auth_mode`/`extra_headers`, and the `config_reload.rs` test fills the two sink fields; ⑦ `experimental_surface.rs` adds `zhuye_stage2_default_plugin_suite_is_reachable` (25→26 assertions anchoring the Stage 2 stable surface). Dependency mirror: `make check-mirror` passed on the first run (86 entries — `zhuye-audit` / `sha2` etc. were already in place from earlier batches). Tests: Rust units (conversion `workspace_changes_*` ×2 + experimental_surface +1 + the adapter live-region cap + the bootstrap turn-meter gate) plus functional cases T21 (turn-end deliverables summary on screen in a real git workspace) and V10 (a long single-line reply does not push the user message row out of view); `cargo fmt` / `clippy -D warnings` / `make check` / the full functional suite all green. **Three TUI-side problems fixed alongside** (surfaced by the functional regressions after wiring the Stage 2 suite; the root causes are in the rendering layer and in plugin semantics, not in the engine contract): ① **scroll-region compatibility** (`term/viewport.rs`): ratatui's `scroll_region_up/down` emit `CSI S` / `CSI T`, and **pyte supports neither** (its CSI dispatch table has no `SU`/`SD`, and it has no scroll methods at all) → the same byte stream scrolls in a real terminal but is silently ignored under pyte, so the two screen states diverge: when the viewport grows, the following clear wipes the **user message row** that was just inserted into the scrollback (once 16 failing cases); replaced with an equivalent built from `CSI M` (DL) + `CSI L` (IL), which pyte supports with margins and real terminals support identically. ② **cap on the uncommitted live region** (`adapter.rs`, `MAX_UNCOMMITTED_LIVE_BYTES` = 256): streaming commits are newline-gated, so a long line without newlines stays in the live region; piling up mid-turn makes the live region grow abruptly → the viewport grows abruptly → the user message row is pushed away again; past the cap a soft newline is appended so stable lines commit in time (the soft newline is appended to `state.live` and the stream collector **in step**, otherwise the `committed_live_len` byte offset drifts and panics). ③ **`turn-meter` disabled by default** (`bootstrap.rs`, `tui_disabled_plugins`): the plugin injects a “current turn accounting” segment through the `DynamicReminder` slot, and the engine injects DynamicReminder segments as **a new User message** into the context — so the last user message of every iteration becomes a `<plugin-reminder>` instead of the user's input (semantic pollution for real providers; against the local mock server it simply echoes the reminder, turning the H4/H7 expectation `MOCK REPLY: <user input>` into `MOCK REPLY: <system-reminder>`); the accounting has no separate consumer in the TUI (`/status` already shows it), so it is not mounted by default (`tui_disabled_plugins` appends the disable entry); users who enable it explicitly via `[plugins].enabled_plugins` get no such entry (the disable list outranks the enable list) |

## CI Fix Log

### Pinning the macOS runner label to x64 (2026-12)

All four `ci.yml` jobs (clippy / test / functional-suite / nightly-quality)
previously used `macos-latest`. That label resolves to `macos-26-arm64`, and
the **arm64 pool gets saturated at peak**: in the 2026-12-03 run, three macOS
jobs queued for 15 minutes without ever getting a runner and were cancelled by
GitHub with "The job was not acquired by Runner of type hosted" — turning the
whole workflow red **while the code itself was fine** (every ubuntu gate in
that same run was green).

Measured in the same batch (a temporary probe workflow, all five labels at
once):

| Label | Arch | Queue | Result |
| --- | --- | --- | --- |
| `macos-26-intel` | x64 | 26s | ✅ |
| `macos-15-intel` | x64 | 43s | ✅ |
| `macos-latest` | arm64 | 35s | ✅ (got one by luck this time) |
| `macos-15` | arm64 | 732s | ⚠️ waited 12 minutes |
| `macos-26` | arm64 | — | ❌ still not acquired after 17 minutes |

Conclusion: the arm64 pool is the bottleneck; the x64 pool is fast and
reliable. This repository has **no architecture-specific code** on macOS (the
only `target_arch` branch lives in zhuye-agent's seccomp/BPF code, gated by
`#[cfg(target_os = "linux")]`, so it is not even compiled on macOS), which
makes x64 and arm64 behaviourally equivalent — hence the macOS jobs now pin an
x64 label.

Implementation: `ci.yml` gains one top-level anchor
`x-macos-runner: &macos-runner macos-15-intel`, and all four job matrices use
`runner: *macos-runner` — switching pools is a one-line change.

> **Note**: a `runs-on` array means "a runner matching **all** of the listed
> values" (GitHub's docs: "your workflow will execute on any runner that
> matches all of the specified `runs-on` values"), so you **cannot** list
> several labels to get a fallback. The pool has to be changed as a whole.
> Self-hosted runners behave the same way (label arrays match conjunctively).

### Verifying the Windows compile surface locally

The Windows compile surface can be cross-checked from macOS (requires
mingw-w64: `brew install mingw-w64`):

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo test  --workspace --all-targets --target x86_64-pc-windows-gnu --no-run
```

This catches lint problems inside `#[cfg(target_os = "windows")]` code
(`unused_mut` / `useless_conversion` and friends — warnings that only appear
on the Windows compile surface) before committing, instead of waiting for CI.

## Commits / PRs

- Commit messages use the concise `type: summary` style (feat / fix / docs /
  test / chore / refactor). Note that commit messages in this repository are
  written in Chinese (see the language policy in the README).
- PRs should describe motivation, changes, and how they were verified (which
  tests ran / manual smoke steps).
- PRs involving submodule pointer changes must call that out explicitly.

## Pre-Release Review

Before a release, run one full review pass covering the **compile surface +
behavior surface + full-link gateway + coverage audit**:

```bash
make release-check
```

It runs, in order:

1. `./tests/run_all.sh` — the Rust compile surface (`cargo test` /
   `clippy -D warnings` / `fmt` / `doc`) + the capability coverage layer
   (274 collected cases against the real binary over a pty, of which 4
   differential scenarios SKIP by default, + the CLI argument matrix);
2. `./tests/run_all.sh e2e-gateway` — the real HTTP/SSE full-link gateway gate
   (local fake provider, 8 groups / 20 scenarios, zero tokens);
3. `tests/tools/coverage_audit.py --strict` — confirms that every declared
   slash command has a behavior-level test case.

If any of these fails, you **should not release**. The functional coverage
matrix (including known product limitations, known defects, and an honest
list of uncovered items) is in [tests/COVERAGE.md](tests/COVERAGE.md) (in
Chinese).

> Releases are built with `./scripts/build.sh --dist`, which only builds and
> packages — it does **not** run tests. Review and packaging are two steps:
> first `make release-check`, then `make dist`. See
> [docs/release.md](docs/release.md) for the full pipeline.

## Reporting Issues

- When opening an issue, include: OS, terminal (iTerm/tmux/...), repro
  steps, and the relevant snippet of `~/.zhuye/logs/tui-<date>.log`
  (remember to redact secrets).
- For rendering issues attach a screenshot or a screen-text dump; for
  crashes attach the full panic.

## Code of Conduct

By participating in this project you agree to abide by the
[Code of Conduct](CODE_OF_CONDUCT.md).
