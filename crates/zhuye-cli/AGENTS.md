# AGENTS.md — zhuye-cli crate

> **何时读我**:改本 crate 的构建面(Cargo / feature / patch)、src 根文件群(bootstrap /
> adapter / events 等)、`utils/`、`term/`、`views/`、`crate_stubs/`、桩层或
> `picker/`,或新增 / 移除 src 模块目录前,先读本篇。

## 模块概述

本 crate 是 ZhuYe 的 TUI 表现层(lib `zhuye_cli` + thin binary `zhuye-cli`),引擎
(AgentThread / StateGraph / 工具 / 协议)全部经 path 依赖来自 `zhuye-agent/` submodule。
src/ 约 489 个 `.rs`、17.2 万行,其中 `tui_core/` 约占 72.5% —— 真正的"层"在 src 模块
目录,不在 `crates/*`。全局约定见根 [AGENTS.md](../../AGENTS.md),验证矩阵
单点在 [tests/AGENTS.md](../../tests/AGENTS.md)。

## src 模块速览(改哪个目录读哪篇)

| 目录 / 文件群 | 职责一句话 | 进它读哪篇 |
|---|---|---|
| `src/slash/`(`mod.rs` / `registry.rs` / `parser.rs`) | Slash 命令单一事实源注册表、`parse_slash` 解析器与 `--dump-slash-registry` 导出 | [src/slash/AGENTS.md](src/slash/AGENTS.md) |
| `src/tui/`(`mod.rs` / `key_router.rs` / `overlay.rs` / `render.rs` / `slash_exec.rs` / `conversion.rs` / `layout.rs` / `submission.rs`) | 事件循环入口、五层按键路由、互斥本地浮层、视口绘制与几何(`BottomStackLayout`)、提交流泵与单一 `execute_slash` 分发 | [src/tui/AGENTS.md](src/tui/AGENTS.md) |
| `src/events.rs` + `src/adapter.rs` | UiEvent / UiState 状态机、协议事件投影(契约与事件循环内聚,归 tui 篇) | [src/tui/AGENTS.md](src/tui/AGENTS.md) |
| `src/tui_core/` | vendored 上游呈现原语(占 src 约 72.5%) | [src/tui_core/AGENTS.md](src/tui_core/AGENTS.md) |
| `src/history_render.rs` + `src/history_render/` | 历史行渲染、statusline、文本安全清理 | [src/history_render/AGENTS.md](src/history_render/AGENTS.md) |
| `src/cli/` + `src/bin/main.rs` | headless 子命令与 clap 路由 | [src/cli/AGENTS.md](src/cli/AGENTS.md) |
| `src/picker/` | overlay 选择器(checkpoint / copy-history / fork-rewind / image / keymap / mcp / plugin / skills-hub / statusline / theme / traces,共 11 个) | 本篇 §picker |
| 桩层:`protocol_compat/`、`app_server_protocol/`、`config_compat/`、`app_server_client.rs`、`crate_stubs/` | 上游 crate 类型与本地桩的声明面,供 tui_core 消费 | 本篇 §桩层 |
| `src/utils/` | 通用辅助函数族(原 src 根 `utils_*.rs` 12 个) | 本篇 |
| `src/term/` | 终端基础设施(terminal / terminal_probe / viewport / keymap / theme) | 本篇 |
| `src/views/` | 人读渲染与交互/overlay 视图(todo_view / goal_state_view / split_view / routing_status / model_list / tasks_pager / transcript_pager / tool_args / approval_scope / interaction_widgets) | 本篇 |
| 其余 src 根文件(`bootstrap.rs`、`bootstrap_wiring.rs`、`adapter.rs`、`events.rs`、`config_reload.rs`、`logging.rs`、`resume.rs`、`install_context.rs`、`shell_command.rs`、`ansi_escape.rs`、`prompt_history.rs`) | 装配与入口、事件边界、启动恢复 | 本篇与 [src/tui/AGENTS.md](src/tui/AGENTS.md) |

## 本地契约 / 同步点

1. **根 `[workspace.dependencies]` 必须完整声明**:嵌套 workspace 下核心 crate 的
   `workspace = true` 继承会解析到本仓库根清单(根篇关键约束 1)。升级 submodule 或
   核心 crate 新增依赖时同步补声明,缺一条即 manifest 加载失败。
   同理,核心 crate 的 `version.workspace = true` 也继承**本仓库**根
   `[workspace.package].version`(实测 `cargo tree -p zhuye-core` 恒为父仓库版本,
   与引擎自己的版本号无关):上游 bump 引擎版本对本仓构建图**不可见** —— 不触发
   重编,`Cargo.lock` 里 zhuye-* 的版本只跟随本仓发版、不跟随上游,属预期行为,
   不要为此手改 lock。
2. **`[patch.crates-io]` 固定 nornagon fork rev**(根 `Cargo.toml` `[patch.crates-io]`,crossterm
   `87db8bfa…` / ratatui `9b2ad12…`):fork 暴露官方版没有的 unstable features,
   `tui_core/custom_terminal.rs` 与 `insert_history.rs` 深度依赖,不得改回 crates.io 官方版。
3. **feature 面**(`Cargo.toml` `[features]`):`default = ["experimental"]` + `experimental = []`。
   `experimental` 与引擎侧同名 feature 对齐 —— 引擎自 v0.1.19-18(`7157b5d2`)起把
   17 个 crate 的实验性能力模块门控在同名 feature,本仓默认开启以满足
   「submodule 的所有功能都能在当前项目内使用」(根篇关键约束 3)。
   引擎新增实验性模块时,同步在本仓与根镜像打开 feature,并在
   `tests/experimental_surface.rs` 补一行可达性断言(该文件是「全功能可用」这条
   硬要求的可执行门禁;变异验证:摘掉任一 crate 的 experimental 即 `E0432` 编译失败)。
   另:`tui-upstream-tests` 门控测试因缺失 `test_support`/149 份快照及死桩失配已裁撤,
   `textarea` / `notifications` / `markdown` / `motion` 等活跃原语单测已迁入默认 `cargo test`。
4. **`.cargo/config.toml` 的 `INSTA_WORKSPACE_ROOT` 修复勿删**:insta 在嵌套 workspace
   下会误算 snapshot 路径(产生双层 `zhuye-agent/zhuye-agent/...`);快照资产分布见 tui_core 篇。
   - **纯 Rust 依赖与发布优化**:`syntect` (`default-fancy`) 与 `two-face` (`syntect-default-fancy`) 均采用纯 Rust `fancy-regex` 后端，不引入 C `onig`/`onig_sys`；全局静态初始化统一使用 `std::sync::LazyLock`（无 `lazy_static`），派生宏统一走 `strum = "0.28"`；根 `[profile.release]` 开启 `lto = "thin"` + `panic = "abort"` + `strip = "symbols"`（终端状态依赖 `term/terminal.rs` 全局 panic hook 在进程终止前主动复位）。
   - **冷启动热路径**(`bootstrap.rs::run`):`config.toml` 单次读盘解析带告警回退，避免重复 I/O 与 TOML 解析；`tiktoken` BPE 分词器预热通过 `tokio::task::spawn_blocking` 在后台线程池并发初始化，不阻塞进入 TUI 首帧。
5. **TUI 主循环必须 `current_thread` runtime**(`bootstrap.rs::run`):fork 版 crossterm
   的 `event::poll/read` 锁绑定调用线程,多线程下 poll 恒 false。唯一例外:`discussion`
   子命令必须多线程 `Runtime::new()`(跨 task 等待,current_thread 死锁,例外细节见
   cli 篇)。新增入口时按此选 runtime,不要把 TUI 路径改成多线程。
6. **`unsafe` 边界**:`bootstrap.rs::run` 中的 `maybe_bridge_sandbox_os_level` 仅在构造 `tokio` runtime 之前的纯单线程启动期调用一次(SAFETY 论证在注释内),不得在异步/多线程期复制 `unsafe set_var` 写法;其余 unsafe 集中在 tui_core(见该篇)。
6. **PlanWrite 三件套与 `plan-mode` 插件门控**:EnterPlanMode / ExitPlanMode / PlanWrite
   统一经单一事实源 `zhuye_session::default_tool_registry_with_options`（内部走
   `zhuye_tools::register_builtin_tools_with_gates` 并支持 `max_questions` / `max_options`）
   按 `plan-mode` 内置插件开关与 `PluginProfile` 门控注册(`--plan-mode` 开启时若 `plan-mode` 禁用则 fail-closed 拒启)
   —— **勿在本仓 bootstrap 手工内联追加工具注册**,新增装配需求对齐 headless
   `zhuye-agent/crates/runtime/exec/src/headless.rs` 参照物(`bootstrap_wiring.rs` 头注释)。
8. **门控型 bundled 插件装配**(上游 `8da90e5` 基建,`2b723bc2` 扩至 `PluginProfile`, `09f58993` 补全 `--plugin` 热重载保活):
   门控判定单一事实源是 `zhuye_plugin::bundled_plugin_enabled_with_profile`(默认表
   `BUNDLED_PLUGIN_DEFAULTS`,预设 `PluginProfile::{Standard, Pure}`);
   `TuiArgs` 支持 `--plugin` / `--disable-plugin` 与 `--plugin-profile`(`--profile`),并通过
   `CliPluginOverrides` + `watcher_seed_config` 在热重载期间持续生效;
   bootstrap.rs 三处接线 —— 工具注册经 `bundled_tool_gates_with_profile`、
   verify-hooks 插件启用 = `enable_hook_names` 注入 `verification` / `test_runner`
   (build_engine 前)、bootstrap_lsp 的 `lsp_disabled` 参数
   (`plugins.is_disabled("lsp") || (profile == Pure && !enabled.any("lsp"))`)。改插件装配时同步。
9. **导出 / 落盘统一走 `zhuye_fs::write_atomic`**,不要手写 temp+rename。
10. **v1.12 子代理装配点**(`bootstrap_wiring::build_m5`):引擎 `c34c5a1`
    起要求装配点传 `factory.set_rollout_base(zhuye_rollout::path::default_base())`
    与 `factory.set_workspace(workspace)` —— 子代理落**独立 JSONL**
    (`SessionMeta.parent_session_id` 指回父会话)且 workspace 继承父
    (否则子会话落「未归属」组)。升级 submodule 时若 `SubAgentFactory`
    增删装配点,同步本仓 `build_m5` 与 exec `bootstrap_m5` 对齐;
    读取侧血缘标注见 [cli 篇](src/cli/AGENTS.md) 契约 6。
11. **MCP 生命周期事件托管**(`bootstrap_wiring::bootstrap_mcp`,指针 `09f58993` 收口):
    直接委托 `zhuye_mcp::McpConnectionManager::with_runtime_sync` 构造内置串行同步 actor
    (传 `tools`、`elicitation_waiters = factory.approval_context().mcp_elicitations`、`host_event_tx`
    与 `on_tools_synced` 缓存失效回调),即使 `[mcp_servers]` 启动为空也始终返回活管理器供
    热重载动态增删 server。统一接管 `Started`/`Failed`/`Stopped`/`ToolsChanged`/`ResourcesChanged`
    /`Disconnected`(清理断开句柄与工具并转发失败)/ `Elicitation`(登记 waiter + TTL fail-closed
    `cancel`);TUI 经 `adapter` / `conversion` / `views/interaction_widgets` / `key_router`
    渲染 `Link` 与 `Form` 并提交 `Op::McpElicitationResponse`。
12. **v1.x 特性段装配单点(`zhuye_session::apply_zhuye_config`,SSOT)**:
    配置段 → `AgentConfig` 的映射已收口至引擎 `crates/runtime/session/src/config_map.rs`
    —— 涵盖 `[tool_journal].strict` / `[turn_scheduling].serial` / `[task_budget].limits()` /
    `[dynamic_context].enabled` / `[provenance].mode` / `[cache_warming]` / `[tool_results]`
    (含 `emit_locator`)。热重载 Notice 变更段名单以 `ZhuyeConfig::diff().section_names()`
    为唯一生产源(本地 `bootstrap_wiring::apply_feature_sections` 已移除,
    `config_reload::diff_sections` 仅留作 `#[cfg(test)]` 对等断言镜像)。
    F01 prompt 注入 guard 经 `resolve_prompt_guard_enabled`(env `ZHUYE_PROMPT_GUARD` >
    `[prompt_guard] enabled` > 默认开)挂 `tools.set_prompt_guard` +
    `cfg.prompt_guard/guard_stats`,依赖 `zhuye-sanitize`(根清单已镜像)。
13. **F19 Persona / 偏好接线**(指针 2eb2937 起,`bootstrap_wiring::build_m4`):
    四件同源,改任一处必须四件同步 —— ① `M4Deps` 三新字段
    (`persona_enabled = [active].persona.unwrap_or(true)`、`persona_paths`
    工作区在前用户级在后取第一个存在者、`preferences_path =
    $ZHUYE_HOME/preferences.json`);② `zhuye_exec::PreferenceTool` 注册
    (observe 过审批门记 pending,与注入侧读同一份文件;**依赖本 crate 对
    zhuye-exec 的 path 依赖**,该 crate 是工具唯一导出源);③ 审批门用户侧
    headless 子命令 `preference`([cli 篇](src/cli/AGENTS.md)),没有它
    pending 永远无法转 active,注入循环断链;④ `build_m5` explorer 兜底
    `system_prompt` 为**空串**(v1.13 起工厂按子代理实际模型在 spawn 时
    解析 `subagent.explorer`,启动期焊死文案即失去按模型切换能力)。
    引擎侧语义(状态机 / 注入渲染 / 审批)在 zhuye-memory + zhuye-core,
    本仓只做装配,不本地复刻。
14. **装配对表单点**(指针 df4081d 批建账,e8b04b3 批扩齐,升级 submodule 时逐项核对):
    - `build_m4` 装配面 = runtime 工具(load_skill / read_skill_resource /
      memory via `bootstrap_stack` + `MemoryTool::with_editor(...).with_session`
      经 `zhuye_exec` 导出 / preference / note)、`zhuye_config::default_skill_dirs(workspace)`
      (含 `.agents/skills`)、`data_path_or_relative` 解析用户代理/子代理目录、
      `apply_active_tool_filter` (`[active].tools` / `disabled_tools` 白/黑名单)、
      `Sqlite` memory consolidation 门控与 `compactor_base.set_trigger_policy`；
    - `bootstrap.rs` 的 AgentConfig / thread / 后台驱动面 = sandbox 三件
      (`[sandbox]` → `OsSandbox::resolve`)、`with_initial_effort` + `initial_mode`
      (`--plan-mode` → `Plan`, `--full-auto` / `--yolo` → `Bubble`, 默认 `Auto`)、
      `with_context_window_overrides(effective_context_window_overrides(&model))` +
      `zhuye_llm::set_context_window_overrides`、compact 主前缀槽、
      `TaskManager::with_hook_engine`、`<workspace>/.zhuye/permissions.toml` `project_store`、
      `factory.set_parent_config`、**Plugin v2** (`zhuye_model_routing::ModelRoutingPlugin`
      经 `bootstrap_plugins_v2` 挂载,接管 effort 路由 / fallback / 冷却与 `models.dev` 刷新)、
      **Smart Switch** (`SmartSwitchController` 映射 9 类钱包 `QuotaSource` + 后台轮询与 `GroupDrained`
      恢复重告警)、`register_user_commands` (`.zhuye/commands` + `$ZHUYE_HOME/commands`)、
      `AgentsMdHook` (`[active].agents_md`) + `CrossSessionRecallHook` (带 sqlite workspace 过滤)、
      `ActivityLogger` `pump_events`、`CronTool` + `spawn_cron_driver`、`wire_goal_queue_plugin`
      (`goal-queue` bundled 插件工具)、`spawn_memory_consolidation_task`、`spawn_autopilot_driver`;
    - `bootstrap_mcp` 的注册只在 internal_rx 串行循环(`sync_mcp_server_tools`,
      Started / ToolsChanged 共用,引擎 e5079d9 竞态口径);
    - `config_reload::handle_reload`(`ConfigReloadDeps` + `CancellationToken`)已收口委托
      `zhuye_exec::handle_reload`(经拦截通道过滤窄版 `ConfigReloaded`、为 `SessionConfigured`
      回填 `context_window_size`、`zhuye_llm::set_context_window_overrides`、刷新
      `user_commands`/`plugin_commands` 并按全量 40 段 diff 推唯一 TUI `ConfigReloaded`),
      保持 `section_names()` 驱动与 `#[cfg(test)] diff_sections` 对等校验。
    - `bootstrap.rs::assemble_runtime` 抽离为无 PTY 可集成测装配边界，配合 7 个纯 helper
      (`resolve_workspace` / `resolve_initial_permission_mode` / `build_hook_engine` /
      `build_tool_registry` / `build_tool_env` / `resolve_sandbox_baseline` /
      `restore_prompt_snapshot_if_matching`) 与单份 fallback MCP 管理器构造。
    - **指针 `d3a8be1` 补齐**:`BackgroundWatchPlugin::with_policy(thread.background_watch_policy())`
      (`background-watch` 默认开启 bundled 插件,注册 `background_wait`/`background_kill`、防轮询 hook 与空闲自动唤醒)、
      `with_approval_context(factory.approval_context())`(父子会话共享审批上下文)、
      resume 路径恢复 `last_prompt_snapshot` + `recovered_tool_executions` + 展示 `unsettled_inputs` 提醒、
      `build_side_channel_factory` + `SideChannelDriver`(复用主会话权限/sandbox/`InheritedPlanGate` 且摘除主 rollout `recorder = None`,支撑 `/side`、`/btw` 与 autopilot 旁路);
    - **指针 `611b20c` 全能力同步**:`Cargo.toml` 镜像补 `zhuye-session`/`zhuye-secrets`/`zhuye-pipeline`;
      `bootstrap` / `bootstrap_wiring` 将遥测、脱敏、M4/coordinator 装配、配额跟踪、`apply_zhuye_config`、活动日志与 plan/edit hook 收口委托 `zhuye_session`,保留 TUI 共享 `FilePermissionStore`、`resolve_sandbox_baseline`、`build_tool_env`、`AgentsMdHook`、`CrossSessionRecallHook`、`MemoryTool`/`PreferenceTool`;
      `TuiArgs` 补齐 `--agent`/`--prompt-profile`/`-i|--image`/`--plugin` 并保留 `--plan-mode` 与 `--full-auto`/`--fullscreen`、`-c`/`-r`/`--resume` 互斥;
      `config_reload` 收口使用 `old.diff(new).affects_model_registry()` 与 `section_names()`。
    - **指针 `7157b5d2` 引擎架构深化 + experimental 门控**:① 根镜像与本 crate feature 面统一开启
      引擎 `experimental`(17 个 crate 的实验性能力模块),保证「submodule 的所有功能都能在当前项目内使用」;
      ② 目标多轮编排收敛到 runtime 层 `zhuye_session::start_queue_driver`(引擎删除 `zhuye_stream::GoalProbe*`),
      `wire_goal_queue_plugin` 改委托 `zhuye_session::wire_goal_queue_plugin`;
      ③ `spawn_cron_driver` → `zhuye_session::wire_cron_scheduler`、`register_tui_m4_tools` →
      `zhuye_session::register_session_m4_tools`(装配单一事实源),五件会话工具改用 `zhuye_session::*`;
      ④ `PromptSnapshotSlot` 补 `permission_mode`/`tools_fingerprint`,并用共享 API
      `zhuye_core::ledger::extract_mutable_sections_from_system_json` 还原 `mutable_memory`/`mutable_persona`;
      ⑤ `cli/doctor.rs` 的 postgres 后端随引擎改 `#[cfg(feature = "experimental")]` 双分支。
      依赖面 `wasmtime`/`wasmtime-wasi` 36.0.22 → 36.0.24(对齐引擎 RustSec 批次)。
    - **指针 `e790f44c` 沙箱 git 保护 + Goal 停机 + 审批来源**:`resolve_sandbox_baseline`
      把 `[sandbox].protect_git` 三态一并返回,并在任一沙箱字段(含仅 `protect_git`)
      表态时解析 os 沙箱开关,再 `with_sandbox_protect_git` 写进主会话与
      `SideChannelSecurity`(否则 `with_sandbox_default(None)` 会盖掉
      `apply_zhuye_config` 刚打开的开关)。`[goal].max_turns`、无预算不截断、
      停滞熔断与子代理策略继承走 `apply_zhuye_config` / `set_parent_config`,
      Goal 停机错误沿既有 `EventMsg::Error` 投影。审批弹窗与通知摘要展示
      `ApprovalRequestEvent.source_role` / `source_session_id`;`/goal` 无参展示
      「不设上限」与无进展计数。本批无新增 experimental 模块,feature 面不扩。
    - **指针 `038b4e47`**:上游仅给 `untrusted_force_sandbox_preserves_allow_git_write`
      补 `SANDBOX_ENV_LOCK`(macOS CI flaky,改动全在 `mod tests`)。公开面零变化,
      沿用 `e790f44c` 接线,无新装配点。
    - **指针 `2e903947`(v0.1.20)Stage 2 默认插件套件**:bootstrap.rs 9.5 段的
      插件挂载从手工硬编码(`ModelRoutingPlugin` + `BackgroundWatchPlugin` 两件)
      收口到引擎单一事实源 `zhuye_session::default_runtime_plugins`
      (13 件内置:ModelRouting / PrivacyMasking / Deliverables / Btw / Arena /
      SpillLocator / MemoryCurator / TurnMeter / HarnessProfile / CodeMode /
      WorkflowDag / BackgroundWatch),sink 绑定
      `zhuye_session::thread_plugin_sinks(&thread)` → `PluginBootstrapOptions`
      的 `prompt_sections_sink` / `traffic_transforms_sink`;
      `[tool_results]` 段透传新字段 `emit_locator`(S3 SpillLocator 溢出定位);
      `PromptSnapshotSlot` 补 `frozen_sections_fingerprint`(磁盘恢复置 `None`
      兼容,与 `tools_fingerprint` 同口径);`CredentialConfig` additive 新字段
      `auth_mode` / `extra_headers`(TUI 侧暂不消费,serde 缺省即可);
      协议 additive 变体 `EventMsg::WorkspaceChanges`(conversion 投影「📦 回合交付物」
      Notice,T 组 T21 锚定)与 `ReviewDecision::ApproveEdited`(key_router 审批标签
      穷尽分支,TUI 暂无参数编辑入口)。本批引擎**移除**部分 experimental 门控
      (`code_mode` / pipeline `durable`+`flow` / sandbox 段提升为稳定),feature 面不扩,
      `experimental_surface.rs` 补 `zhuye_stage2_default_plugin_suite_is_reachable`
      断言新稳定消费面。
    - **指针 `2e903947` 连带修复三处 TUI 侧问题**(接 Stage 2 套件后暴露,
      均由功能层回归暴露,根因与修法如下):
      ① **滚动区兼容实现**(`term/viewport.rs`):ratatui 的 `scroll_region_up/down`
      发的是 `CSI S` / `CSI T`,而 **pyte 完全不支持这两个序列**(其 CSI 分派表
      无 `SU`/`SD`,也没有任何 scroll 方法)—— 同一串字节在真实终端会滚、在 pyte
      里被静默忽略,屏幕状态从此分叉:视口增高时本仓先上滚腾空间,pyte 下这一步
      消失,后续清屏就把刚插入 scrollback 的**用户消息行**清掉(功能层表现为
      「用户消息没上屏」,一度 16 例回归)。改用 `CSI M`(DL)+ `CSI L`(IL)组合
      实现等效滚动语义 —— pyte 支持且遵守 margins,真实终端同样支持,两边一致。
      ② **live 区未提交上限**(`adapter.rs` `MAX_UNCOMMITTED_LIVE_BYTES`):
      流式提交以换行为边界,不含换行的长行会一直留在 live 区;回合中途堆积让
      live 区高度突增 → 视口突增 → 同样把用户消息行卷走。超限时补一个软换行
      让稳定行及时提交(`state.live` 与流收集器**同步**补,否则
      `committed_live_len` 与 `state.live` 字节偏移错位 → 切片 panic)。
      ③ **`turn-meter` 默认禁用**(`bootstrap.rs` `tui_disabled_plugins`):该插件
      按 `DynamicReminder` 槽注入「当前回合计量」段;指针 62ddd352(v0.1.21)起
      引擎把它改为**请求级**尾部注入(`AgentState::pending_plugin_reminder`,
      不写历史 / rollout,修掉此前逐迭代持久化撑爆上下文的根因),但提醒仍占据
      请求尾部 user 槽位 —— 每轮迭代的最后一条 user message 依然是
      `<plugin-reminder>` 提醒段而非用户输入(对真实 provider 是语义污染;
      本地 mock 网关已按上游契约跳过 `<system-reminder>` user 消息,
      `mock_anthropic_server.py`,行为锚点 H10)。该计量信息 TUI 侧无独立消费面
      (`/status` 已展示),故本仓默认不挂载(`tui_disabled_plugins` 追加禁用项);
      用户经 `[plugins].enabled_plugins` 显式启用时不再追加禁用项(禁用清单
      优先级高于启用清单,不追加才尊重显式意图)。
    - **指针 `e10ad34e`(v0.1.23)插件分发平台化 + 裸名 Release 下载**:引擎 25 提交
      = 17 提交能力批次(至 `62ddd352` / v0.1.21:`zhuye-plugin` 归档直装与多架构
      二进制探测、插件托管 MCP 环境透传、privacy-masking `safe_markers`、
      `DynamicReminder` 请求级注入、hooks Windows 直执行、新增独立插件 crate
      `zhuye-memory-distill`)+ 8 提交尾段(版本 bump / CI `docs-gate` 拆分 /
      release workflow `paths-ignore` / 文档徽章,**零 `.rs` 变更**)。
      `zhuye-config` 与 `zhuye-exec/src` 全区间零变更 → 无新增装配点,
      `apply_feature_sections` / `diff_sections` 不动;protocol 零变更、
      experimental 门控零增删(feature 面不扩);`default_runtime_plugins` 仍 13 件
      (`PrivacyMaskingPlugin::with_sanitize_marker` 是 SSOT 内部变化,自动流到 TUI)。
      本仓新增 `cli/plugin/release.rs`(裸名按平台从 Release 下载;**校验和载体**
      见 [cli 篇](src/cli/AGENTS.md):主 Release 聚合 `SHA256SUMS.txt` 优先、
      独立插件 Release sidecar 回退、皆无 fail-closed —— 接线审计对真实 Release
      核对才发现主发布没有逐资产 sidecar,只认 sidecar 的实现对线上恒 404,
      mock 自洽把缺口遮住了)。**凡消费上游发布产物的接线**(Release 资产命名 /
      校验载体 / catalog 平台矩阵),升级指针时都应对真实 Release 核对一次。
    - **指针 `b8b12892`(新增 `code-search` 插件)**:引擎 2 提交,既有 crate 零 `.rs` 变更 ——
      协议 / experimental 门控 / `zhuye-config` / `zhuye-exec/src` 全零变更,`default_runtime_plugins`
      仍 13 件,无新增装配点(本节不扩)。新增 `crates/integrations/code-search`
      (原名 `zhuye-code-search`;Remote `coidx-http-server` / Local 代理本机 `coidx-mcp-server` / Degraded 三态)与
      `plugins/code-search`,后者当时在 catalog 里是 **`kind = "binary-local"`**(与 `browser` 同类,
      只出 `zhuye-agent/scripts/build_code_search_plugin.sh`,不产出 Release 资产)。本仓三处:
      ① **不进依赖图** —— 按上游该 crate 的禁止事项(与 `zhuye-browser` / `zhuye-memory-distill`
      同类),根 `[workspace.dependencies]` 不镜像,`cargo metadata` 已验证不在构建图;
      ② **裸名安装拒绝口径** —— `cli/plugin/release.rs` 只放行 `kind == "binary-release"`,
      判定只看 `kind`、不猜目录名(误判会把 `binary-local` 打成「平台缺失」这种误导性错误);
      ③ **目录安装口径** —— 经引擎 `install_local`。
      *(注:自仓外迁移至 `Asketisch/ZhuYe-Plugins` 后,`plugins-index.json` 中 `code-search` 现已转为
      `kind = "binary-release"` / `hosts = ["cli", "desktop"]`;现行 C24/C25 分别锚定 `hosts` 过滤与
      `zhuye-agent/tests/fixtures/plugins/mock-binary-plugin`。)*
      **留观不接**:插件 `ui_hints`(`extension_center` 槽,`code-search` 是上游第一个带它的插件)
      —— 本仓 `crates/` 对 `ui_hints` / `extension_center` 零引用,TUI 无扩展中心面板可挂,
      应由该视图的批次同批接线(记入 tests/COVERAGE.md §8)。`commands` / `skills` /
      `mcp_servers` 三槽走既有 `bootstrap_plugins_v2` 通道,不受影响。
    - **指针 `2b723bc2`(post-v0.1.24 架构收敛批次)**:引擎侧 ① 全部 39 个 workspace crate 目录与包名
      去掉 `zhuye-` 前缀(lib 保留 `zhuye_*`);根 `Cargo.toml` 采用「无前缀包路径镜像(含 16 个
      `experimental` feature)+ `zhuye-* = { package = "...", ... }` 兼容别名」双层声明,
      `scripts/check_workspace_mirror.py` 双向校验,`scripts/create_tag.sh` 锁文件检查改按成员列表判定;
      ② 引入 `PluginProfile::{Standard, Pure}` 与 `plan-mode` / `goal-mode` / `smart-prompt` 插件化
      (`default_runtime_plugins` 按 `zhuye_session::plugins` 单一事实源装配,含 `smart-prompt` 与 `plan-mode`),
      协议新增 `EventMsg::{PluginsConfigured, PluginState}`,工具层移除 `[tool_defer]` 静态门控(归插件管理);
      ③ 旁路构造收口:`bootstrap_wiring::build_side_channel_factory` 委托 `zhuye_session::build_side_channel_factory`
      (`session_side_channel_post_m4_hook(true)` + 外层保留 `prompt_guard`/`guard_stats` 设置),自动获得旁路挂载的 `plan-mode`/`smart-prompt`;
      ④ `[goal]` config 段移除,`wire_goal_queue_plugin` 改用 `EffectiveProfile` 驱动;
      ⑤ `bootstrap.rs` / `tui/mod.rs` / `config_reload.rs` 新增 `CliPluginOverrides` + `watcher_seed_config`,
      使 `--disable-plugin` 与 `--plugin-profile` 在 `ConfigWatcher` 首次磁盘活动与后续配置重载期间持续保活。
      `experimental_surface.rs` 扩至 27 项断言锚定新增 `PluginProfile` / `PluginsConfigured` / `PluginState` 消费面。
    - **指针 `09f58993`(v0.1.25 / `origin/main` 收敛批次)**:① 根 `Cargo.toml` 同步上游 `reqwest` 0.13(`rustls`/`query`/`form`)、`thiserror` 2、`opentelemetry-http` 与 `opentelemetry-otlp`,移出冗余 `once_cell`/`schemars`(`make check-mirror` 86 项同步);② `bootstrap_mcp` 委托 `McpConnectionManager::with_runtime_sync` 且空配置亦建活管理器;`bootstrap.rs` `build_tool_registry` 走 `default_tool_registry_with_options`(`max_options`)、上下文钩子委托 `register_context_injection_hooks`、插件会话委托 `wire_plugin_runtime_session`(`CommandsRescanner` + 回合生命周期守卫)、`CliPluginOverrides` 补齐 `--plugin` 保活;`config_reload` + `tui/mod.rs` 接 `handle_reload_with_lsp` 与 `lsp_manager`;③ `ui_hints` 扩展到 `ExtensionCenter`/`ComposerMenu`/`TelemetryTab` 三槽(TUI 尚无消费面板,延续 COVERAGE §8 **留观不接**);`experimental_surface.rs` 扩至 28 项断言。
    - **指针 `1f081e46`(v0.1.26 + 4 提交,工程/发布与容器底座批次)**:上游仅改 `Cargo.toml` 版本 bump(`0.1.25 → 0.1.26`)/`Cargo.lock`/`sdks/`/`docker/`/`scripts/`/`.github/` 与 `test_serve.py`,**crates/ 与 plugins/ 源码零变更**,外部依赖与 experimental 门控零变更;发版门禁与 `docker/` 调用脚手架已于前序 `8e208c5`/`63211fa` 接入,本批无需代码或依赖接线。
    - **指针 `0193235b`(v0.1.28,`ZhuYe-Plugins` 仓外迁移 + Pillars 1-B/2/5 全面接线)**:① **依赖镜像**:根 `Cargo.toml` 镜像新增 `eval` / `zhuye-eval` 与 `quick-xml = "0.41"`,移除已迁出的 `zhuye-kms`(`make check-mirror` 88 项同步);`crates/zhuye-cli/Cargo.toml` 增 `zhuye-eval` 与 `zhuye-audit`;② **仓外插件迁移**:`zhuye-agent/plugins/` 与独立插件 crate 已迁至 `Asketisch/ZhuYe-Plugins`,`cli/plugin/release.rs` 改薄封装委托 `zhuye_plugin::release`(`install_from_release` / `DEFAULT_PLUGIN_REPO` / 浮动 `catalog` Release + `plugins-index.json` + `hosts` 检查 + `SHA256SUMS.txt` 重复摘要与 manifest 名回滚校验 + `ZHUYE_GITHUB_TOKEN`),新增 `plugin install-release` 子命令,测试夹具路径切至 `zhuye-agent/tests/fixtures/plugins/`;③ **运行时与装配收口**:`bootstrap_wiring` 的 `bootstrap_mcp`/`bootstrap_lsp`/`spawn_memory_consolidation_task` 委托 `zhuye_session::*`,`SideChannelSecurity` 补 `async_yolo_classifier`;`bootstrap.rs` 开启 `bootstrap_m4(..., rollout_enabled: true)`(按 `[rollout]` 选 `Hybrid`/`Sqlite`/`Jsonl`,无损库 `rollout.db` 优先回放且 `resolve_resume_target` 改 `resolve_session_index_any`)、接 `audit_log`、`[permissions]` `PolicyEngine` + `RiskAwareYoloClassifier`、不覆写 `apply_zhuye_config` 解析的 `[web_search]` `tool_env`,并向 `register_context_injection_hooks` 传插件名单接通 `notes-recall` 门控;`config_reload::diff_sections` 补 `secrets` / `rollout`(41 段);④ **协议与 CLI 齐备**:`conversion.rs` 补 10 个新 `EventMsg` 变体(`HookStarted`/`HookFinished` 仅非 `allow` 提示、`SteerQueued`/`SteerDrained`、`SessionTitleUpdated`、`SessionForked`、`PendingInteractions`/`ToolExecutionCancel`/`HookInvocationRequest` 忽略、`Custom` 提示);新增 `mcp-serve`/`mcp serve`、`eval`、`capabilities`、`skill lock|verify-lock`、`security audit-verify` 与 `plugin install-release`;`experimental_surface.rs` 扩至 29 项断言。
    - **指针 `a4fee05c`(v0.1.29,插件开放 API / WASM `@0.3.0` / `plan-mode` 竞态修复)**:上游仅 bump `Cargo.toml` 版本(`0.1.28 → 0.1.29`),**外部依赖版本与 `[features] experimental` 门控零变更**,`zhuye-exec/src/{bootstrap,headless,reload}.rs` 与 `EventMsg` 零变更;`[plugins.wasm]`、`plugin_data_dir`/`project_data_dir`、`nested_executor`、`spill_registry` 及插件贡献 `skills`/`subagents` 已通过 `zhuye_session` 单一事实源与 `config_reload.rs`(`plugins` 段)自动生效,`a4fee05c` `plan-mode` 重复审批竞态与跨恢复方向修复在引擎内生效,**本仓无需必需代码接线**。**留观 / 可选新增**:① `Op` 新增 7 个 `serve-local` SDK 控制面变体 + `RemoteCommandSpec`(TUI 不发送;`capabilities` 经 `OP_WIRE_NAMES` 自动导出);② `PluginUiSlot` 由 3 槽扩至 8 槽(新增 `SidebarPanel`/`StatusBar`/`CommandPalette`/`ToolResultCard`/`SettingsPanel`,延续 COVERAGE §8 **留观不接**);③ 上游 `runtime/cli` 新增 `plugin validate` / `plugin new` 可选脚手架子命令(尚未镜像至 `cli/plugin/`)。
    - **指针 `7fac8566`(v0.1.30,路由正确性与结构化输出修复批次)**:吸收 `6fa825c6 fix(routing)` 与 `3a0cfe0a fix(structured-output)` 等 8 个上游提交;`crates/abilities/llm/Cargo.toml` 新增 `regex = { workspace = true }`(根清单已声明),`EventMsg` / `zhuye-exec/src/{bootstrap,headless,reload}.rs` / `experimental` 门控零变更,**本仓无需必需代码接线**;上游仍锁 `wasmtime = "=36.0.24"`,继续保留 `TEMPORARY_SECURITY_OVERRIDES`。
    - **指针 `9b4379ba`(上游 `main` HEAD,v0.1.30 后 7 提交,安全审查与 hooks 修复批次)**:原 `7fac8566` 因上游历史重整不被任何远端分支包含(发版门禁要求指针可达且上游 CI / docs-gate 在锁定 SHA 上有成功记录),改指主线等价提交并吸收 `91574866`(Stop 否决归属日志、`hooks ls` 事件描述)与 `9b4379ba`(zhuye-review 安全审查修复与回归守卫:hooks 引擎决策链、MCP 传输、插件完整性/运行时、URL 安全、权限 `command_semantics`);`permissions` 与引擎 `cli` 新增 workspace 内 `sandbox` 依赖(根清单已声明),`EventMsg` / `zhuye-exec/src/{bootstrap,headless,reload}.rs` / `experimental` 门控零变更;**唯一必需接线**为 `cli/plugin` 测试夹具 `InstallationEntry` 初始化补 `dir_checksum_sha256: None`(引擎插件完整性新字段,本地安装语义,启用时核对在引擎内 fail-closed)。上游仍锁 `wasmtime = "=36.0.24"`,继续保留 `TEMPORARY_SECURITY_OVERRIDES`。
    - **指针 `cf32c7a0`(`v0.1.33`,安全可靠性审查 + 回合基线监听 + fail-closed 启动批次)**:① `adapter.rs` 补 `InteractionKind::McpElicitation { server }` 穷尽分支;② `bootstrap_wiring.rs` `SideChannelSecurity` 补齐 6 个治理/预算字段 + `Default`,向 `zhuye_session::SideChannelSecurity` 透传全部 9 个字段,`bootstrap_mcp` 扩展 `pending_interactions` 并委托 `zhuye_session::bootstrap_mcp_with_pending`;③ `bootstrap.rs` 审计日志与插件启动切至 fail-closed 入口 `try_open_session_audit_log` / `try_bootstrap_plugins_v2`;④ `experimental_surface.rs` 增 `zhuye_v033_contract_surface_is_reachable`(29 → 30 项)。`core`/`hooks`/`secrets` 直宣 `rustix = "1.1"`、`skills` 增 `uuid = { workspace = true }`(根镜像 88 项零增删),`deliverables` 新增 `SessionTurnListener` 回合基线采集(T21 同步更新),上游仍锁 `wasmtime = "=36.0.24"` 保留 `TEMPORARY_SECURITY_OVERRIDES`。
    - **指针 `4a37d21c`(`v0.1.34`,会话隔离覆盖 + 续跑信号 + 策划器/安全加固 + 三槽位交叉发版批次)**:① `bootstrap.rs` 的 `M4BootstrapOptions` 补齐 `isolate_skills: false`(对齐上游 `exec`/`facade`/`desktop-host` 口径),`restore_prompt_snapshot_if_matching` 改委托共享入口 `zhuye_core::ledger::restore_prompt_snapshot_slot`;② `bootstrap_wiring.rs` 测试夹具 `TurnCompleteEvent` 补 `has_pending_continuation: false`,`tui/conversion.rs` 注释说明 TUI 活动主循环无自动出队队列故有意忽略该字段;③ `cli/mcp.rs` PKCE 单测 `authorization_url` 改用本地回环地址(对齐上游 `c4c07bc4` fail-closed DNS 校验);④ `experimental_surface.rs` 增 `zhuye_v034_contract_surface_is_reachable`(30 → 31 项),锚定 `restore_prompt_snapshot_slot` / `guard_memory_review_batch` / `detect_unexpected_script_drift` / `PositiveRecoveryTracker` / `RegressionGate` / `EarlyStopper` / `render_section_deltas` / `wire_participant_tools` / `TerminationPolicy` / `is_banned_prefix_suggestion` / `is_dangerous_spawn_env_key` / `is_blocked_ip`。`llm`/`memory`/`skills` 改为 `workspace = true` 引用 `flate2`/`sanitize`(根镜像 88 项零增删,`Cargo.lock` +2 行),`sandbox` 新增 Windows FFI 特征;上游仍锁 `wasmtime = "=36.0.24"` 保留 `TEMPORARY_SECURITY_OVERRIDES`。
    升级引擎后对照 `zhuye-exec/src/{bootstrap.rs,headless.rs,reload.rs}` 逐项差集,
    **新增装配点必须在同批接线或在本节与 COVERAGE §8 记录留观原因**(当前 `ui_hints` 八槽留观)。
15. **增量编译范围:只对 `zhuye-cli` 具名打开**(根 `Cargo.toml` 的
    `[profile.dev.package.zhuye-cli]` / `[profile.test.package.zhuye-cli]` /
    `[profile.release-fast.package.zhuye-cli]`):根 profile 保持 `incremental = false`，
    引擎 crate 虽经 path 依赖引入,却被 Cargo 自动吸收为 workspace 成员,
    `package."*"` 不匹配成员 —— 用通配符排除行不通,只能反向开关。
    改块 profile 后引擎 crate 与外部依赖不产生 `incremental/` 目录、继续被全局
    sccache 命中;Cargo.toml 契约与真实产物的运行时核对由
    `tests/rust/build_tooling.sh` 断言。**禁止本地设 `CARGO_INCREMENTAL=1`**
    (压过 profile 把增量开到全部 crate,目录无界且 sccache 报错);CI 反向显式
    `CARGO_INCREMENTAL=0`。增量目录的磁盘上限由 `make gc` 的 `GC_INC_MAX_MB`
    (默认 2000MB、LRU)兜底;功能测试入口的 profile 由 `ZHUYE_TEST_PROFILE`
    选择(默认 release,发布门禁固定 release)。

## 桩层

`protocol_compat`(约 1.6K 行)/ `app_server_protocol`(约 2.9K)/ `config_compat`
(约 1.3K)/ `app_server_client.rs` 是给 `tui_core/` vendored 代码用的本地类型桩,
**覆盖范围由 tui_core 内的 `crate::<桩层>` 引用驱动**(`protocol_compat/mod.rs`)。
restructure 批 2/3 起,现保留活跃的 `zhuye_*` 引擎桩 11 个归入 `crate_stubs/`
(connectors / core_plugins / features / feedback / file_search / git_utils /
login / message_history / models_manager / otel / plugin);原 `compat/`
(`random_range_compat`) 垫片已随 `rand` 升至 `0.10`（原生 `RngExt`）退休清理:

- tui_core 引用为大头(抽样约:protocol_compat 280 处 / app_server_protocol 189 /
  config_compat 72),增删引用时桩层类型随之增删,桩层不追求与上游一一对应;
- 不要把桩层升级成"真实现":引擎能力一律走 submodule 公开 API;
- 桩层类型改动只影响 tui_core 编译面,跑 `make check` 即可暴露;
- **旧路径垫片清零(W6 已完成)**:`utils_*`、`crate_stubs`、`random_range_compat`
  与早先的 `views/` / `term/` 等全部遗留 `lib.rs` 再导出垫片均已迁移至规范路径
  (`crate::utils::*` / `crate::crate_stubs::*`)并从 `lib.rs` 移除,
  crate 根不再保留临时垫片再导出。

## picker/

overlay 选择器(checkpoint / copy-history / fork-rewind / image / keymap / mcp /
plugin / skills-hub / statusline / theme / traces,共 11 个),由 `tui/overlay.rs` 与
`tui/render.rs` 叠加调用,依赖 `tui_core` + `adapter` / `events`。各 picker 模块须在
`picker/mod.rs` 的 `PICKER_MANIFEST` 登记唯一常量 `OVERLAY_TITLE`,供
`zhuye-cli --dump-slash-registry` 导出并由 `tests/tools/coverage_audit.py` 机械核对
([tests/AGENTS.md](../../tests/AGENTS.md))。

## 禁止事项

- 不要把核心 crate 列入 `workspace.members`,也不要删根清单里的 zhuye-* 镜像声明。
- 不要在 TUI 路径引入多线程 runtime;不要绕过 SAFETY 注释新增 `unsafe` 环境变量写。
- 不要在桩层复刻引擎逻辑;不要让 `src/cli/` 依赖 `tui_core`(headless 不碰渲染层)。
- 不要新增 src 模块目录而不入速览表(有独立漂移契约的才建篇;只作路由归组的
  以本篇一行承载即可);导航目标增删同步本篇速览表与根导航表。

## 深入阅读

- 根 [AGENTS.md](../../AGENTS.md)(全局约定)· [tests/AGENTS.md](../../tests/AGENTS.md)(验证矩阵)· [CONTRIBUTING.md](../../CONTRIBUTING.md)(submodule 工作流)
- [NOTICE](../../NOTICE)(fork 与 vendored 来源的许可证归属)
