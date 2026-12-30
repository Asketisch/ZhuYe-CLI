# AGENTS.md — tui/(事件循环与执行分发)

> **何时读我**:改事件循环、按键路由、UiState 状态机、协议事件投影或 slash 命令执行
> 分发前,先读本篇。本篇契约域 = `tui/` + src 根的 `events.rs` / `adapter.rs` +
> `term/terminal.rs`(三者与事件循环内聚,故归本篇;terminal 已归入 src/term/)。

## 模块概述

`tui/` 已按职责拆分为:`mod.rs`(事件循环主干)、`key_router.rs`(五层按键/鼠标路由)、
`overlay.rs`(`LocalOverlay` 打开与 alt-screen/居中绘制)、`render.rs`(`live` 计算与 inline/全屏帧绘制)、
`slash_exec.rs`(消费 `crate::slash::ParsedSlashCommand` 的单一穷举执行器)、`conversion.rs`(协议事件转换)、
`layout.rs`(底部视口几何)与 `submission.rs`(`AgentThread` 提交流泵);交互弹窗 widget 位于 `views/interaction_widgets.rs`。
依赖方向严格单向:`tui` → `slash` / `tui_core` / `adapter` / `events` / `history_render` / `views` / `term`,
**任何模块不得反向引用 `crate::tui`**。

## 核心文件导航

| 文件 | 职责 |
|---|---|
| `tui/mod.rs` | 脏标志驱动与 16ms 流式合批的 `run_async` 主循环、`terminal_title_for`、`sync_plan_mode_visuals`、`delete_session_files` |
| `tui/key_router.rs` | `handle_event` / `handle_key` 五层路由、`TerminalOps` 抽象、鼠标点击/滚轮合成键、问题面板键位 |
| `tui/overlay.rs` | `LocalOverlay` 打开器、翻页滚动 `overlay_scroll_key`、`render_alt_screen_overlay(&mut UiState)`、`render_centered_overlays` |
| `tui/render.rs` | `compute_live_region`、`draw_with_stack` / `draw_fullscreen_with_stack`（增量渲染缓存）、`lines_height` |
| `tui/slash_exec.rs` | 单一穷举 `execute_slash` 与本地命令执行辅助(消费 `ParsedSlashCommand`) |
| `tui/conversion.rs` | 协议事件 → UI 事件的转换与内容格式化(唯一转换边界) |
| `tui/layout.rs` | `BottomStackLayout`:draw / resize / mouse hit-test 共用的底部视口叠放高度与锚定几何单一事实源(含 `mcp_elicitation_h`) |
| `tui/submission.rs` | `spawn_submission` / `spawn_user_text_submission` / `emit_op` / `submit_prompt_action`:向 `AgentThread` 提交与流式事件回泵的统一边界 |
| `events.rs` | `UiState`（含 `PendingInteractions`、`LocalOverlay`、`LocalConfirm`、`history_tail`、`MetricsLineCache` / `FullscreenRenderCache` / `ToolLiveRenderCache`）、`LoopState` |
| `adapter.rs` | `UiEventKind`（含独立 `TurnAborted`）、`UiEvent`、`UiHistoryItem`（含 `UserAnswer`）、状态归约器 `apply_event` |
| `views/interaction_widgets.rs` | 审批/问答/计划请求/MCP elicitation 交互弹窗高度计算与 ratatui 渲染 |
| `term/terminal.rs` | `TerminalGuard`（64KiB `BufWriter<Stdout>` + `sync_frame` 单次刷屏 + 全覆盖 panic 终端恢复 hook + `screen_reader` 原子缓存）/ `poll_event` / `is_exit_key` |

## 本地契约 / 同步点

1. **单一 slash 通道穷举分发(`slash_exec.rs::execute_slash`)**:
   - 解析阶段完全由 [src/slash/](../slash/AGENTS.md) 承担(`key_router.rs` 不再对纯文本提交复解析 slash,
     保证 Q2b 行首空格语义与 D2 `Unrecognized command` 提示经 `flush_composer_notices` 统一落盘/Notice);
   - 未接线命令(`CommandStatus::Unimplemented`)统一输出「/<name>: 此命令在当前构建中尚未接入分发」
     (带参含「（带参数）」);`/skills [reload]`、`/hooks [ls|enable|disable]`、
     `/memories [project|user|session|topics|prefs]`、`/agent [<name> [<prompt>]]`、
     `/debug-config`、`/title [title|reset]`、`/fork [name]`、`/rewind`(精确传 `to_turn_id`)、
     `/side [ls|cancel <id>|@<agent> <msg>|<msg>]`、`/btw <msg>`、`/ps`、`/stop [id]`、`/clean`、
     `/compact [instructions]` 与 `/status` 均在 `execute_slash` 同一 `match parsed.id` 内处理;
   - **placeholder 兜底文案与 wired 输出是 S 组断言锚点,改动须同步 `crate::slash::SLASH_REGISTRY` 状态、`tests/functional/test_slash.py` 的 MATRIX 与 `tests/COVERAGE.md` §S 组**。
2. **双层状态与路由不变量（`UiState` / `key_router.rs`）**:
   - `pending: PendingInteractions`（层 C：5 类引擎挂起态：`approval` / `question` / `plan_approval` / `plan_enter_request` / `mcp_elicitation`）与 `overlay: Option<LocalOverlay>`
     （层 A+B：互斥本地浮层）正交并存，允许审批期间按 `Ctrl+T` 查上下文后再决策；
   - `key_router::handle_event` 先于裸 `Tab` 处理 `LocalOverlay`，且全部居中 picker 任意
     `Nop` 动作统一 `return Ok(false)` 吞键，防止穿透 `composer` 或劫持 `statusline_picker`；
   - `PendingInteractions` 按边界分类清理：`clear_turn_scoped` 仅在非 `bg-wake` 回合清
     `approval`/`question`/`ask_user`；`clear_on_turn_aborted` 清全部五类（含 `plan_approval`、
     `plan_enter_request` 与 `mcp_elicitation`，因上游 `PlanApprovalGate::cancel` 不发 `InteractionResolved`）；
     `clear_on_mode_change` 同步清 `plan_enter_request` 与 `plan_approval`；
   - `ask_user` 回答记 `UiHistoryItem::UserAnswer`，与 `UiHistoryItem::User`（与
     `user_prompt_turns` 等长配对）严格区分；
   - `committed_live_len` / `segment_start` 与已提交历史尾指针 `history_tail` 是轮次边界契约
     (live 区按 tool 边界切片成 `StreamedAgent`),勿随手重置。
3. **`background_tasks: Arc<parking_lot::Mutex<JoinSet<()>>>`** 在主循环 spawn / abort,abort 时机与
   轮次中断语义绑定 —— 改动必须跑 W 组(中断 / 容错)用例；非阻塞型内部状态锁统一使用 `parking_lot::Mutex`/`RwLock`（零中毒恐慌）。
   另：`run_async` 采用脏标志驱动（空闲心跳 tick 不重绘）与 16ms 流式合批窗口，经 `TerminalGuard::sync_frame` 与 `draw_with_screen_size` 合并整帧 ANSI 为单次 `write()` 系统调用；全覆盖 panic hook 在 `panic = "abort"` 下仍会通过原样原子状态复位 raw mode、备屏、鼠标追踪与光标。
   **panic 恢复序列必须手写 ANSI，不得走 `crossterm::queue!`**：crossterm 在 Windows 上对
   `LeaveAlternateScreen` / `DisableMouseCapture` / `Show` 走 WinAPI 分支，其中
   `DisableMouseCapture` 先读回「原始控制台模式」——该值只在 `EnableMouseCapture`
   被调用过时才初始化；恢复路径常发生在「鼠标捕获从未启用」场景，crossterm 直接
   返回 `Initial console modes not set`，`?` 向上传播后**整条恢复序列写不出去**
   （终端停在 raw mode / 备屏残态）。故 `write_panic_restore_sequences` 直接写
   ANSI 字节（备屏 `?1049l` / 鼠标 `?1006l ?1015l ?1003l ?1002l ?1000l` /
   粘贴 `?2004l` / 光标 `?25h` / 滚动区 `?r`），语义是「尽力复位」：
   任一条失败都不中断其余复位动作。改这里必须同步 `term/terminal.rs` 的
   `screen_reader_flag_tests` 回归单测（COVERAGE.md D24）。
4. **已清除 legacy 双通道**:原 `history_render::dispatch_slash` 白名单通道已并入 `crate::slash` 与 `execute_slash`;主 TUI 与插件 `$ARGUMENTS` 展开共走 composer 解析结果。
5. **embed 模式**另有一条内嵌分发 `tui_core/chatwidget/slash_dispatch.rs`,
   契约归 [tui_core 篇](../tui_core/AGENTS.md)。
6. **v1.12 挂起交互的权威事实在引擎**:`InteractionResolved`(conversion 投影
   → `apply_event`)调 `PendingInteractions::resolve_by_id` 按 id 无条件清理全部挂起态
   (含 `mcp_elicitation`,plan 的 request_id 即 plan_id);TTL 过期 / 取消 / 中断 / 通道关闭若不经过
   `InteractionResolved` 则由 `TurnAborted` 的 `clear_on_turn_aborted()` 与 `Revise`
   乐观清理兜底,`UiState` 新增挂起态字段时必须同步 `PendingInteractions` 清理方法
   (适配 `adapter.rs` / `key_router.rs` 单测 + W 组行为);非 `Answered` 结局补
   Notice 说明弹条去向(`InteractionKind::McpElicitation { server }` 自 `cf32c7a0` / `v0.1.33` 起映射为 `MCP 交互(<server>)`)。`Event.seq`(会话扇出单调序号)面向断线重连客户端,TUI 内嵌直连
   无缺口面,有意忽略(`conversion.rs` 头注释)。
7. **引擎 additive 事件族的承接口径**(指针 e246299 起,611b20c 扩齐):`EventMsg`
   新增变体属 additive(协议注释「客户端须容忍未知 type」),但 `convert_event`
   的 match **无通配臂** —— 引擎每加变体本仓必须显式补臂,否则 E0004 编译失败
   (有意的接线门:防新事件静默丢失)。当前承接:诊断推送族(`StreamRecovery*`
   4 臂 / `CacheWarming`)→ Notice 进度行;`McpElicitation` → 经
   `UiEventKind::McpElicitationRequested` 填充 `state.pending.mcp_elicitation`
   交互表单/Link 并在 `key_router` 提交 `Op::McpElicitationResponse`(TTL 超时走宿主
   fail-closed `cancel` 并伴随 Notice);`PermissionBubble` 与 `CollabMessage` → Notice 留痕;
   `ToolExecutionUncertain`(恢复时结果未知的工具执行)→ Notice 留痕;
   `TaskBudgetSnapshot`(回合级预算遥测)→ 有意丢弃(TUI 无消费面);
   `RoutingEventKind::GroupDrained` → 经 `views/routing_status::format_routing_event`
   与 `update_drained_groups` 对齐恢复重告警;`QuotaExhausted` 在 `max_tokens == 0 && used_tokens == 0`
   的钱包/余额模式下省略 `0/0 tokens` 分数改为余额不足文案;`ConfigReloaded` 携带
   `plugin_commands` 同步刷新 `composer.set_plugin_commands`;
   `BackgroundTaskUpdated` upsert `state.bg_tasks` 并推送进度/终态 Notice(`Pending` 静默),
   同时 `TurnStarted` 通过 `event.id.starts_with("bg-wake-")` 标出后台自动唤醒回合以免污染
   `state.user_prompt_turns`;`WorkspaceChanges`(v0.1.20 `deliverables` 内建插件回合收尾
   工作区变更 + 显式交付物聚合)→ 「📦 回合交付物」Notice(文件 > 8 个折叠计数、
   `★` 标注 `presented_files`、空摘要丢弃),T 组 T21 以真实 git 工作区锚定上屏;
   `PluginsConfigured`(2b723bc2 起)静默更新 `state.plugin_capabilities`(不制造启动噪音;自 `09f58993` 起附带 `ui_hints` 结构快照)、
   `PluginState` 更新状态并发出 `🔌 插件状态` Notice;
   **指针 `0193235b`(v0.1.28)新增 10 臂**:`HookStarted` 与 `HookFinished(outcome == "allow")` 静默(其余 `HookFinished` 留痕 Notice)、`SteerQueued`/`SteerDrained`、`SessionTitleUpdated`、`SessionForked`、`Custom` → Notice,`PendingInteractions`/`ToolExecutionCancel`/`HookInvocationRequest` 有意忽略。
   **指针 `4a37d21c`(v0.1.34)**:`TurnCompleteEvent.has_pending_continuation` 面向带客户端待发队列的宿主延后出队,TUI 活动主循环无自动出队队列,在 `conversion.rs` 中有意忽略。
   各臂均有 conversion / routing_status / adapter 单测锚定(Notice 臂锚文案关键字,丢弃臂断言 None)。
8. **插件控制面与热重载隔离**(2b723bc2 起、`09f58993` 扩齐):`open_prompt_picker` 通过
   `thread.plugin_snapshot_provider("smart-prompt")` 消费 `ActivePromptPolicySnapshot`
   (`smart-prompt` 禁用时弹温和 Notice 而非报错或静默);`/plugin` overlay 通过
   `load_plugins_with_profile` 同时列出 `Installed Plugins` 与 `Builtin Bundled Plugins`
   及生效 profile;`/status` 展示 `plugins: profile=...`;`/goal` 在 `goal-mode`
   未激活时抑制乐观成功提示;`tui/mod.rs` 把 `runtime.watcher_seed_config` 传给
   `ConfigWatcher::spawn` 并把 `runtime.plugin_overrides` 与 `runtime.lsp_manager` 传给
   `spawn_config_reload_task`(`handle_reload_with_lsp`),防止 `~/.zhuye/` 运行时写盘触发虚假重载
   冲掉 CLI `--plugin` / `--disable-plugin` / `--plugin-profile`。

## 禁止事项

- 不新增 `use crate::tui`(tui_core / adapter / events / history_render 内禁止反向依赖)。
- 协议转换只走 `conversion.rs`,不在 `handle_key` / `draw` 里散写转换逻辑。
- 不绕过 `UiState` 另起全局可变状态;不直接操作 `live` 切片绕开流式字段契约。

## 注意事项

- `term/terminal.rs` 的 Sixel 透传是**诚实降级**(TODO,返回 `None`),不要假装修好了。
- `picker/` 由本模块 `draw` 叠加调用,选择器契约见 [crate 篇](../../AGENTS.md) §picker。

## 深入阅读

- [tui_core 篇](../tui_core/AGENTS.md) · [crate 篇](../../AGENTS.md) · [tests/COVERAGE.md](../../../../tests/COVERAGE.md) §S / §T / §K 组
