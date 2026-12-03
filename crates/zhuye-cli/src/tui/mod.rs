//! 稳定上游风格聊天事件循环，连接到 ZhuYeThread。
//!
//! 在**主屏幕**上镜像上游的「内联视口」渲染模型：
//!
//! - 已提交历史 → 通过 `insert_history_lines` 进入原生 scrollback
//! - 底部视口 → 流式 + 编辑器 + 状态栏（每帧差分重绘）
//! - 视口扩缩遵循上游 `Tui::draw`：`scroll_region_up` + `clear_for_viewport_change`

use crate::TuiArgs;
use crate::adapter::{self, UiEvent, UiEventKind, UiHistoryItem};
use crate::events::{LoopState, UiState};
use crate::history_render::{self, SlashOutcome};
use crate::terminal::{TerminalGuard, is_exit_key, poll_event};
use crate::transcript_pager::TranscriptPager;
use crate::tui_core::custom_terminal::Frame;
use crate::tui_core::history_cell::HistoryCell;
use crate::tui_core::insert_history::insert_history_lines;
use crate::tui_core::markdown_render::render_markdown_text;
use crate::tui_core::public_widgets::composer_input::ComposerAction;
use crate::tui_core::slash_command::SlashCommand;
use crate::tui_core::tui::FrameRequester;
#[cfg(test)]
use crate::viewport::live_region_height;
use crate::viewport::prepare_bottom_viewport;
use crossterm::SynchronizedUpdate;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};
use crossterm::terminal::size as term_size;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::env;
use std::io::stdout;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use tokio::sync::{broadcast, mpsc};
use zhuye_core::AgentThread;
use zhuye_protocol::{ContentBlock, Submission};

use crate::tui_core::bottom_pane::slash_commands::PluginCommandEntry;

pub async fn run_async(
    args: TuiArgs,
    thread: Arc<AgentThread>,
    runtime: crate::bootstrap::TuiRuntimeHandles,
) -> anyhow::Result<()> {
    // fullscreen 合并 --fullscreen 与 ZHUYE_CLI_FULLSCREEN 环境变量。
    let fullscreen = args.fullscreen
        || std::env::var("ZHUYE_CLI_FULLSCREEN")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
    // fullscreen 为 true 时直接进备用屏(alt-screen),整个屏幕是 ratatui buffer。
    let mut guard = match TerminalGuard::enter(fullscreen) {
        Ok(guard) => guard,
        Err(e) => {
            runtime.cancel.cancel();
            return Err(e);
        }
    };
    let mut state = UiState::default();
    // 启动时解析主题:NO_COLOR > ZHUYE_CLI_THEME > 上次 /theme 持久化 > 深色默认。
    state.palette = crate::theme::resolve_startup();

    // FrameRequester：与上游一致，供 composer 动画/ paste-burst 调度重绘。
    let (draw_tx, mut draw_rx) = broadcast::channel::<()>(16);
    let _frame_requester = FrameRequester::new(draw_tx);

    let (event_tx, mut event_rx) = mpsc::unbounded_channel::<UiEvent>();

    // 订阅线程级生命周期事件(SessionConfigured 带 context_window_size,
    // TokenCount 走 TurnHandle 但 SessionConfigured 只走这里)。
    // 转发到统一 event_tx,让 conversion + apply_event 处理。
    {
        let mut session_rx = thread.subscribe_session();
        let tx = event_tx.clone();
        let tasks = Arc::clone(&state.background_tasks);
        let mut s = tasks.lock().unwrap();
        s.spawn(async move {
            while let Some(protocol_event) = session_rx.recv().await {
                if let Some(ui_event) = conversion::convert_event(protocol_event) {
                    if tx.send(ui_event).is_err() {
                        break;
                    }
                }
            }
        });
    }

    // MCP / LSP 生命周期事件(bootstrap 期起的连接管理器 → protocol Event):
    // 走同一 conversion → event_tx 管道,让 /mcp 状态与 Notice 行进对话流。
    {
        let mut lifecycle_rx = runtime.lifecycle_rx;
        let tx = event_tx.clone();
        let tasks = Arc::clone(&state.background_tasks);
        let mut s = tasks.lock().unwrap();
        s.spawn(async move {
            while let Some(protocol_event) = lifecycle_rx.recv().await {
                if let Some(ui_event) = conversion::convert_event(protocol_event) {
                    if tx.send(ui_event).is_err() {
                        break;
                    }
                }
            }
        });
    }

    // v1.12 智能切换:smart-switch 门控编排器主动轮询(声明了 check_via 凭据时
    // 按周期查余额/套餐并在整组耗尽时发出 GroupDrained 告警)。
    if let Some(controller) = runtime.smart_switch.clone() {
        let lifecycle_tx = runtime.lifecycle_tx.clone();
        let cancel = runtime.cancel.clone();
        let tasks = Arc::clone(&state.background_tasks);
        let poll_secs = std::env::var("ZHUYE_SMART_SWITCH_POLL_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .map_or(zhuye_llm::SMART_SWITCH_POLL_SECS, |s: u64| s.clamp(1, 3600));
        let mut s = tasks.lock().unwrap();
        s.spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(poll_secs));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mut known_drained = std::collections::HashSet::new();
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = interval.tick() => {}
                }
                let results = controller.poll_once().await;
                tracing::debug!(polled = results.len(), "smart-switch: poll round done");
                for group in crate::routing_status::update_drained_groups(
                    &mut known_drained,
                    controller.drained_groups(),
                ) {
                    let ev = zhuye_protocol::Event::new(
                        zhuye_protocol::EVENT_ID_NONE,
                        zhuye_protocol::EventMsg::Routing(zhuye_protocol::RoutingEvent {
                            kind: zhuye_protocol::RoutingEventKind::GroupDrained,
                            role: "smart-switch".into(),
                            from_credential: Some(group),
                            to_credential: None,
                            reason: "all_credentials_drained".into(),
                            cooldown_until_ms: None,
                        }),
                    );
                    if lifecycle_tx.send(ev).await.is_err() {
                        break;
                    }
                }
            }
        });
    }

    // v1.x:配置热重载 —— 监听 `~/.zhuye/config.toml` 变更,全量对齐 headless
    // 同步模型/插件/路由/MCP/hooks/coordinator/预算/窗口覆盖,并更新命令弹窗快照。
    if let Some(path) = zhuye_config::default_config_path() {
        match zhuye_config::ConfigWatcher::spawn(path.clone(), runtime.config.clone()) {
            Ok(watcher) => {
                crate::config_reload::spawn_config_reload_task(
                    watcher,
                    runtime.registry.clone(),
                    thread.config().clone(),
                    path,
                    runtime.config.clone(),
                    event_tx.clone(),
                    crate::config_reload::ConfigReloadDeps {
                        factory: Some(runtime.factory.clone()),
                        mcp_manager: runtime.mcp_manager.clone(),
                        tools: runtime.tools.clone(),
                        plugin_runtime: Some(runtime.plugin_runtime.clone()),
                        hook_engine: Some(runtime.hook_engine.clone()),
                        lifecycle_tx: runtime.lifecycle_tx.clone(),
                        cancel: runtime.cancel.clone(),
                    },
                );
            }
            Err(e) => {
                tracing::warn!(error = %e, "config watcher 启动失败(改配置需重启 TUI 才生效)");
            }
        }
    }

    // 从 AgentConfig 直接读取模型名(启动期 SessionConfigured 还未发出,
    // 先写入 state.status_model 让第一帧状态栏就显示正确的模型)。
    // SessionConfigured 事件到达后会覆盖此值(保持一致)。
    let status_model = thread.config().current_model();
    let status_model = if status_model.is_empty() {
        env::var("ZHUYE_MODEL_DISPLAY")
            .or_else(|_| env::var("OPENAI_MODEL"))
            .or_else(|_| env::var("ANTHROPIC_MODEL"))
            .unwrap_or_else(|_| "zhuye".to_string())
    } else {
        status_model
    };
    state.status_model = Some(status_model.clone());
    // v1.x:启动期读当前 PermissionMode(--plan-mode 启动时为 Plan,否则默认 Auto),
    // 驱动 HUD mode 段与 composer 占位符。后续由 PermissionModeChanged 事件回流更新。
    state.permission_mode = thread.config().permission_mode();
    // v1.x fork 接线:从 AgentConfig 读当前 session 的 ThreadId,供 fork overlay
    // 作 fork_with_history 的 parent_id。bootstrap 期已 with_session_id 注入。
    state.session_id = thread.config().session_id;
    // M3:注入 /model 切换校验(registry + config)与 always-allow 持久化
    // 目标(文件权限存储)。运行时句柄在 bootstrap 装配,这里只借用。
    state.model_registry = Some(runtime.registry.clone());
    state.zhuye_config = Some(runtime.config.clone());
    state.persistent_permissions = runtime.persistent_permissions.clone();
    // v1.x:LSP 诊断注册表 —— `/lsp` 读它展示语言服务诊断状态。
    state.lsp_diagnostics = runtime.lsp_manager.as_ref().map(|m| m.diagnostics());
    // 插件 slash 命令展开句柄(SubmitAsUser / /loop 提交前消费)。
    state.plugin_runtime = runtime.plugin_runtime.clone();
    // 插件命令快照 → composer slash 弹窗补全 + 提交校验白名单。
    // 热重载 `[plugins]` / `[routing]` 后经 ConfigReloaded 实时刷新。
    let plugin_command_entries: Vec<PluginCommandEntry> = {
        let guard = runtime.plugin_runtime.lock().await;
        guard
            .as_ref()
            .map(|rt| rt.commands().list())
            .unwrap_or_default()
            .into_iter()
            .map(|cmd| PluginCommandEntry {
                name: cmd.name,
                description: cmd.description.unwrap_or_default(),
            })
            .collect()
    };
    state.composer.set_plugin_commands(plugin_command_entries);
    sync_plan_mode_visuals(&mut state);
    let status_cwd = env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| ".".to_string());
    // 启动期 best-effort 探测 git 分支(对齐老 TUI `current_git_branch`)。
    let status_git_branch = history_render::statusline::detect_git_branch();

    // 设置终端标题(OSC 0 `ESC]0;titleBEL`):在 iTerm/tmux/Kitty 上显示为标签页标题。
    // 格式: `ZhuYe-CLI · <model> · git:(<branch>)`，非 git 仓库时省略 branch 段。
    let initial_title = if let Some(ref branch) = status_git_branch {
        format!("ZhuYe-CLI · {} · git:({})", status_model, branch)
    } else {
        format!("ZhuYe-CLI · {}", status_model)
    };
    crate::terminal::set_terminal_title(&initial_title);
    // 记录已发出的标题,后续 model / permission mode 变化时只在真的变了才重发
    // (OSC 序列每次都要写裸 stdout,无脑重发是浪费)。
    let mut last_title = initial_title;

    // M2:resume 历史回填 —— 恢复的既往对话先于 banner 进 scrollback,
    // 让 `-c` / `--resume` 启动即有连续的视觉上下文。工具调用对只渲染
    // 轻量 Notice 行(完整对话正文在 User/Agent 项)。
    if !runtime.prior_messages.is_empty() {
        let mut restored = 0usize;
        for msg in &runtime.prior_messages {
            match msg {
                zhuye_llm::ChatMessage::User(um) => {
                    let text = um
                        .blocks
                        .iter()
                        .filter_map(|b| match b {
                            zhuye_llm::ContentBlock::Text { text } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.trim().is_empty() {
                        state.history.push(adapter::UiHistoryItem::User(text));
                        restored += 1;
                    }
                }
                zhuye_llm::ChatMessage::Assistant(am) => {
                    if let Some(t) = am.text.as_deref() {
                        if !t.trim().is_empty() {
                            state
                                .history
                                .push(adapter::UiHistoryItem::Agent(t.to_string()));
                            restored += 1;
                        }
                    }
                    for tc in &am.tool_calls {
                        state
                            .history
                            .push(adapter::UiHistoryItem::Notice(format!("⚒ {}", tc.name)));
                    }
                }
                zhuye_llm::ChatMessage::Tool(_) | zhuye_llm::ChatMessage::System(_) => {}
            }
        }
        let resumed_id = state
            .session_id
            .map(|t| t.to_string())
            .unwrap_or_else(|| "?".into());
        state.history.push(adapter::UiHistoryItem::Notice(format!(
            "↩ 已恢复历史会话 {resumed_id} · 回放 {restored} 条消息"
        )));
    }
    if runtime.unsettled_inputs > 0 {
        state.history.push(adapter::UiHistoryItem::Notice(format!(
            "⚠ 上次会话异常退出，有 {} 条输入未完成（未自动重放，如需继续请重新发送）",
            runtime.unsettled_inputs
        )));
    }

    // 启动 banner:雄鸡点阵画 + ZHUYE 块字形 + logo 配色多段渐变 24-bit,作为 history
    // 首条 push 进去,跟随原生 scrollback 自然滚出,被 Ctrl-T transcript 收录。
    // banner 的 lines 预渲染好,banner_cell 不在 `history_render.rs` 调用链中
    // 二次加工(避免被 marker 改写破坏渐变锚点 / 误裁切)。
    //
    // D17 修复:恢复场景(-c / --resume 有回填历史)收起点阵画 —— 恢复
    // 屏幕总高 = 回填历史 + 14 行点阵画 + banner + composer,34 行视口下
    // 顶部回填消息被挤出屏顶(回放数据链路完好,纯视口高度问题);点阵
    // 画是首屏装饰,恢复场景的屏幕属于历史。全新启动 prior_messages 为
    // 空,banner 照常(B1 / B2 / B2a 锚定)。
    if runtime.prior_messages.is_empty() {
        let banner_cell = history_render::cells::banner_cell(env!("CARGO_PKG_VERSION"));
        // 直接读出预渲染的 Line 序列:PlainHistoryCell 的 `lines` 字段是
        // `pub(super)`(在 tui_core::history_cell 模块内),通过其 HistoryCell trait
        // 的 `display_lines` 是 pub 调用点,等价地拿到内容。
        let banner_lines = banner_cell.display_lines(80);
        state.history.push(UiHistoryItem::Banner(banner_lines));
    }

    let mut history_tail: usize = 0;
    let mut is_first = true;
    // pending history 队列：对齐 ZhuYe flush_pending_history_lines 顺序。
    let mut pending_history_lines: Vec<Line<'static>> = Vec::new();
    // spinner 动画帧计数(每轮循环自增,驱动状态行 braille spinner)。
    let mut tick_frame: u32 = 0;
    // v1.x:`[notifications.tui]` 段 —— 通知开关与通道。段缺省 → 自动探测
    // + 全开(与内置默认一致)。
    state.notify_section = runtime
        .config
        .notifications
        .as_ref()
        .and_then(|n| n.tui.clone());
    // 终端通知后端(OSC9/BEL;通道由 `[notifications.tui].channels` 决定,
    // 缺省按终端探测自动选;失败静默)。
    let mut notifier = crate::tui_core::notifications::detect_backend(
        crate::history_render::notify::channel_method(state.notify_section.as_ref()),
    );

    // ── 终端输入:长驻阻塞读取任务 ─────────────────────────────────────
    // 旧实现每轮 select 前 spawn 一个 200ms poll 任务,select 命中 agent
    // 事件 / 重绘分支时旧 poll_rx 被 drop:旧任务此时已 `event::read()` 吃掉
    // 的按键会因 blocking_send 失败而**永久丢失**(agent 流式期间高频复现),
    // 且残留任务与新任务并发 poll/read 会触发 fork 版 crossterm 的内部锁
    // 竞争(poll 恒 false)。改为循环前 spawn 一个长驻任务 + 无界队列:
    // 事件永不丢;200ms 无输入时发 Tick 心跳,继续驱动 spinner 重绘;
    // poll Err(终端关闭 / SSH 断连)上报 TerminalDead 让主循环带错误退出,
    // TerminalGuard 正常恢复终端,不再静默吞错空转。
    enum InputTick {
        Event(Event),
        Tick,
        TerminalDead(String),
    }
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputTick>();
    {
        let tx = input_tx.clone();
        state
            .background_tasks
            .lock()
            .unwrap()
            .spawn_blocking(move || {
                loop {
                    match poll_event(Duration::from_millis(200)) {
                        Ok(Some(ev)) => {
                            if tx.send(InputTick::Event(ev)).is_err() {
                                break;
                            }
                        }
                        Ok(None) => {
                            if tx.send(InputTick::Tick).is_err() {
                                break;
                            }
                        }
                        Err(e) => {
                            let _ = tx.send(InputTick::TerminalDead(e.to_string()));
                            break;
                        }
                    }
                }
            });
    }

    loop {
        // ── 1. 排空代理事件 ─────────────────────────────────────────────
        // 预取终端尺寸：供 try_recv 循环内即时补齐 history_tail，让文字与
        // 工具调用按真实发生顺序交错（adapter 在 ToolStarted 边界 flush 流式
        // 文字；主循环必须在每个事件后立刻渲染对应 history 项，而非延迟到
        // 全部事件排空后才补齐——否则同一帧内文字永远排在工具之前）。
        let (width, height) = term_size().unwrap_or((80, 24));
        let wrap_width = width.max(2).saturating_sub(2);
        let mut notify_triggers = history_render::notify::NotifyTriggers::new();
        while let Ok(ui_event) = event_rx.try_recv() {
            notify_triggers.observe(&ui_event.kind);
            let extra = adapter::apply_event(&mut state, ui_event);
            pending_history_lines.extend(extra);
            // 即时补齐：本事件刚 push 进 state.history 的项（如 ToolCall）
            // 立刻渲染成行追加到 pending，与前后 AgentDelta 的流式行按真实
            // 时间顺序交错。
            while history_tail < state.history.len() {
                pending_history_lines.extend(history_render::history_item_to_lines(
                    &state.history[history_tail],
                    wrap_width,
                    &state.cwd,
                ));
                history_tail += 1;
            }
            // 钳内存:长会话下 history 原本无上限增长。history_tail 同步下调,
            // 否则游标会指错位。
            adapter::trim_history(&mut state.history, &mut history_tail);
        }
        // Plan 审批弹窗 / mode 段可能因事件改变 → 同步 composer 占位符。
        sync_plan_mode_visuals(&mut state);
        // 终端标题跟随 model / permission mode 变化(对齐 codex / claude code:
        // 切窗口时能从标签页看出当前在哪个模型、什么权限模式)。
        // 此前只在启动时设一次,之后再也不更新。
        {
            let title = terminal_title_for(
                &status_model,
                &status_cwd,
                status_git_branch.as_deref(),
                state.permission_mode,
            );
            if title != last_title {
                crate::terminal::set_terminal_title(&title);
                last_title = title;
            }
        }
        // 回合完成 / 需审批 / 出错 → 终端通知(写裸 stdout,与帧缓冲分离)。
        // 纯对话回合不通知(用户还在看屏幕);跑得够久的长回合例外。
        if let Some(msg) = notify_triggers.message_with(state.notify_section.as_ref()) {
            history_render::notify::notify(&mut notifier, &msg);
        } else if notify_triggers.long_turn_without_work(
            state
                .turn_started_at
                .map(|t| t.elapsed().as_secs())
                .unwrap_or(0),
        ) && crate::history_render::notify::allows(
            state.notify_section.as_ref(),
            crate::history_render::notify::NotifyTrigger::TurnComplete,
        ) {
            history_render::notify::notify(&mut notifier, "ZhuYe finished.");
        }

        if state.composer.is_in_paste_burst() {
            let _ = state.composer.flush_paste_burst_if_due();
        }

        // ── /loop 调度:到点则把 command 当作一次 user input 提交给 agent。 ──
        // 本地状态机:`/loop <secs> <cmd>` 设 next_fire,每帧比较 now;
        // 触发后把 next_fire 推后一个 interval,实现稳态循环。
        // slash 命令(如 `/status`)在此不走 composer,直接当文本提交 ——
        // 这样既能循环触发 slash 本地动作,也能循环发普通 prompt。
        if let Some(ls) = state.loop_state.as_mut() {
            if Instant::now() >= ls.next_fire {
                let command = ls.command.clone();
                let interval = ls.interval_secs;
                ls.next_fire = Instant::now() + Duration::from_secs(interval);
                state
                    .history
                    .push(adapter::UiHistoryItem::User(command.clone()));
                // fire-and-forget:同 emit_op / Review 路径,TUI 退出时 event_tx
                // drop 自然终止。
                let thread = Arc::clone(&thread);
                let tx = event_tx.clone();
                let plugin_runtime = state.plugin_runtime.clone();
                tokio::spawn(async move {
                    // 插件命令展开:与 SubmitAsUser 同语义,`/loop` 触发的
                    // slash 文本如果是插件命令,提交前同样替换为命令正文。
                    let sub = expand_plugin_submission(&plugin_runtime, command).await;
                    let mut handle = thread.submit(sub).await;
                    while let Some(protocol_event) = handle.next().await {
                        if let Some(ui_event) = conversion::convert_event(protocol_event) {
                            if tx.send(ui_event).is_err() {
                                break;
                            }
                        }
                    }
                });
            }
        }

        // ── 2. 同步流式宽度 + reflow 兜底 ──────────────────────────────────
        // width/wrap_width 已在阶段 1 预取；终端宽度变化时同步流式控制器，
        // 保持 stable 行行长一致。
        state.sync_stream_width(width);
        // Resize 后 reflow：推倒旧宽度 history，history_tail 重置为 0。
        if state.needs_terminal_reflow {
            history_tail = 0;
            pending_history_lines.clear();
        }
        // 无条件补齐：阶段 1 的逐事件补齐只覆盖「经 event_rx 到达、由
        // apply_event push」的 history 项；本循环捕获所有【非事件流】路径 push
        // 的项——slash 命令（/status /effort /goal 等）在阶段 6 handle_event 里
        // 直接 push 的 Notice、/loop 触发（上方）push 的 User 消息。reflow 时
        // history_tail 已重置为 0，本循环用新宽度重建全部 scrollback；否则仅
        // 追加本帧新出现的尾部项。history_tail 是单调游标（reflow 外只增），
        // 与阶段 1 共享同一游标，故不会重复渲染。
        while history_tail < state.history.len() {
            pending_history_lines.extend(history_render::history_item_to_lines(
                &state.history[history_tail],
                wrap_width,
                &state.cwd,
            ));
            history_tail += 1;
        }

        // ── 3. HUD(老 TUI 双行:identity + metrics;窄屏折叠) ────────────
        tick_frame = tick_frame.wrapping_add(1);
        // 优先用 SessionConfigured 提供的模型名,环境变量 fallback。
        let model_for_hud = state.status_model.as_deref().unwrap_or(&status_model);
        state.status_line = Some(history_render::statusline::render_identity_line(
            &state.palette,
            state.busy,
            tick_frame,
            model_for_hud,
            &status_cwd,
            status_git_branch.as_deref(),
            state.pending_approval.is_some(),
            &state.context_usage,
            state.vim_enabled,
            state.permission_mode,
            state.plan_enter_request.is_some(),
            crate::terminal::screen_reader_enabled(),
        ));
        state.metrics_line = Some(history_render::statusline::render_metrics_line(
            &state.palette,
            &state.history,
        ));

        // ── 4. 叠加层(会话记录 / diff / 任务 / 会话,备屏)──────────────
        if state.transcript.is_some()
            || state.diff_overlay.is_some()
            || state.tasks_overlay.is_some()
            || state.session_overlay.is_some()
        {
            let _ = guard.enter_alt_screen();
            guard.terminal().draw(|frame| {
                if let Some(ref pager) = state.transcript {
                    pager.draw(frame);
                } else if let Some(ref pager) = state.diff_overlay {
                    pager.draw(frame);
                } else if let Some(ref _pager) = state.tasks_overlay {
                    // tasks overlay 需要 state + width;画在闭包里。
                    if let Some(ref pager) = state.tasks_overlay {
                        pager.draw(frame, &state, width);
                    }
                } else if let Some(ref _pager) = state.session_overlay {
                    // session overlay 复用 TasksPager,session_entries 由其渲染。
                    if let Some(ref pager) = state.session_overlay {
                        pager.draw(frame, &state, width);
                    }
                }
            })?;
        } else {
            let _ = guard.leave_alt_screen();

            // ── 5. ZhuYe 顺序：先 shrink/贴底，再 flush history，再 draw ──
            // 长 live 时若先 insert，上方可写区极窄，正文会被拆进 scrollback；
            // shrink 的 clear/滚行再搅一次，出现「上半句 / 空行 / 下半句」观感。
            //
            // live 区内容：流式进行中优先显示「可变 tail」（已稳定行已逐行流进
            // scrollback），从而 live 区与滚屏不重复、不再堆整段文字；无 stream
            // 时回退到整段 live（兼容旧路径）。
            let (live_text_lines, live_h) = compute_live_region(&mut state, width);

            // 全屏模式(ZHUYE_CLI_FULLSCREEN / --fullscreen):整个屏幕是 ratatui
            // buffer,跳过 viewport 扩缩与 scrollback 插入,彻底避免 inline 模型
            // shrink 时向终端原生 scrollback 注入空行。历史一次渲染进全屏区。
            if fullscreen {
                // pending 只服务于 inline 的 scrollback 插入,全屏丢弃。
                pending_history_lines.clear();
                state.needs_terminal_reflow = false;
                guard.terminal().draw(|frame| {
                    draw_fullscreen(frame, &mut state, height, &live_text_lines, live_h)
                })?;
            } else {
                let composer_h = state.composer.desired_height(width);
                // 两种审批条高度不同:plan_approval_prompt 3 行(无边框),
                // approval_block 5 行(3 行内容 + 上下边框)。二者互斥,取其一。
                // v1.x:问题面板(ask_user_question)与自由文本询问条
                // (ask_user)额外各占一段(与审批条互斥场景少,直接叠加)。
                let approval_h: u16 = if state.pending_approval.is_some() {
                    5
                } else if state.plan_approval.is_some() {
                    3
                } else {
                    0
                };
                let question_h: u16 = state
                    .pending_question
                    .as_ref()
                    .map(adapter::question_panel_height)
                    .unwrap_or(0);
                let ask_user_h: u16 = if state.pending_ask_user.is_some() {
                    adapter::ask_user_bar_height()
                } else {
                    0
                };
                // HUD 行数(窄屏防御):>=12→2,8-11→1,<8→0。
                let status_h: u16 = history_render::statusline::hud_height(height);
                let desired = composer_h
                    .saturating_add(live_h)
                    .saturating_add(approval_h)
                    .saturating_add(question_h)
                    .saturating_add(ask_user_h)
                    .saturating_add(status_h)
                    .min(height)
                    .max(1);

                // sync_update 防闪烁。顺序：reflow? → prepare → insert_history → draw。
                let draw_result = stdout().sync_update(|_| -> std::io::Result<()> {
                    // Resize 后 reflow:把已按旧宽度折好的 scrollback 推倒,后续
                    // `prepare → insert_history → draw` 在空屏上用新宽度重建,确保
                    // viewport 与 scrollback 视觉宽度对齐(否则永久错位/重叠/重复)。
                    // 注:本闭包之外已完成 `history_tail = 0` + 清空
                    // `pending_history_lines`,让 pending 用新宽度从头生成。
                    if state.needs_terminal_reflow {
                        guard
                            .terminal()
                            .clear_scrollback_and_visible_screen_ansi()?;
                        // 屏已空,`set_viewport_area` 内的 width-change reset 已
                        // 让 buffer 与清屏后的实际终端状态一致。
                        state.needs_terminal_reflow = false;
                    }

                    prepare_bottom_viewport(guard.terminal(), width, height, desired)?;

                    if !pending_history_lines.is_empty() {
                        let lines = std::mem::take(&mut pending_history_lines);
                        insert_history_lines(guard.terminal(), lines)?;
                    }

                    guard
                        .terminal()
                        .draw(|frame| draw(frame, &mut state, height, &live_text_lines, live_h))?;
                    Ok(())
                })?;
                draw_result?;
            }
        }

        if is_first {
            is_first = false;
            continue;
        }

        // ── 6. 等待输入 / agent / frame 请求 ──────────────────────────────
        tokio::select! {
            maybe_tick = input_rx.recv() => {
                match maybe_tick {
                    Some(InputTick::Event(event)) => {
                        if handle_event(
                            event,
                            &mut state,
                            &mut guard,
                            &thread,
                            &event_tx,
                            &mut history_tail,
                            &_frame_requester,
                            fullscreen,
                        )? {
                            break;
                        }
                    }
                    // 心跳:本轮无输入,落回循环顶部重绘(驱动 spinner / 动画)。
                    Some(InputTick::Tick) => {}
                    // 终端失效:带错误退出,TerminalGuard Drop 恢复终端状态。
                    Some(InputTick::TerminalDead(msg)) => {
                        anyhow::bail!("终端输入流失效: {msg}");
                    }
                    // 发送端关闭只发生在退出路径;继续等 agent 事件直到退出。
                    None => {}
                }
            }
            Some(ui_event) = event_rx.recv() => {
                let mut triggers = history_render::notify::NotifyTriggers::new();
                triggers.observe(&ui_event.kind);
                let extra = adapter::apply_event(&mut state, ui_event);
                pending_history_lines.extend(extra);
                // 即时补齐 history_tail（与 try_recv 批量路径一致），确保
                // 单事件路径下文字与工具调用也按真实顺序交错。
                while history_tail < state.history.len() {
                    pending_history_lines.extend(history_render::history_item_to_lines(
                        &state.history[history_tail],
                        wrap_width,
                        &state.cwd,
                    ));
                    history_tail += 1;
                }
                sync_plan_mode_visuals(&mut state);
                if let Some(msg) = triggers.message_with(state.notify_section.as_ref()) {
                    history_render::notify::notify(&mut notifier, &msg);
                }
            }
            _ = draw_rx.recv() => {
                // FrameRequester 触发的重绘；下一轮循环会 draw。
            }
        }
    }
    // M2:/archive /delete 的落盘动作在主循环退出后执行 —— 此时 recorder
    // 已停止写 JSONL,文件可安全改名/删除。结果打回真实终端(scrollback 已交还)。
    if state.archive_session_on_exit {
        if let Some(tid) = state.session_id {
            let base = zhuye_rollout::path::default_base();
            let cur = zhuye_rollout::index::read_session_name(&base, tid)
                .ok()
                .flatten();
            let new_name = format!("[archived] {}", cur.as_deref().unwrap_or("session"));
            match zhuye_rollout::index::rename_session(&base, tid, &new_name) {
                Ok(()) => println!("archived session {tid} → \"{new_name}\""),
                Err(e) => eprintln!("archive failed: {e}"),
            }
        }
    }
    if state.delete_session_on_exit {
        if let Some(tid) = state.session_id {
            match delete_session_files(&tid) {
                Ok(n) => println!("deleted session {tid} ({n} files)"),
                Err(e) => eprintln!("delete failed: {e}"),
            }
        }
    }
    // TUI 退出时级联取消会话令牌:在飞子代理的 child_token 挂在它之下,
    // 关窗不留后台残任务;随后 abort 本地后台 pump 任务,防止事件丢失。
    runtime.cancel.cancel();
    state.background_tasks.lock().unwrap().abort_all();
    Ok(())
}

/// 如果循环应退出则返回 true。
fn handle_event(
    event: Event,
    state: &mut UiState,
    guard: &mut TerminalGuard,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    history_tail: &mut usize,
    frame_requester: &crate::tui_core::tui::FrameRequester,
    fullscreen: bool,
) -> anyhow::Result<bool> {
    // v1.x Tier 5: checkpoint rewind 确认 modal 独占键位(最高优先级)。
    if state.checkpoint_rewind_sha.is_some() {
        if let Event::Key(key) = &event {
            let is_cancel = matches!(
                key.code,
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc
            ) || (key.code == KeyCode::Char('c')
                && key.modifiers.contains(KeyModifiers::CONTROL));
            if is_cancel {
                state.checkpoint_rewind_sha = None;
                return Ok(false);
            }
            let confirm = matches!(
                key.code,
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter
            );
            if confirm {
                let sha = state.checkpoint_rewind_sha.take().unwrap();
                let short: String = sha.chars().take(8).collect();
                // 真实回退:`git reset --hard <sha>`,回退前先做一次安全快照提交
                // (zhuye_git::rewind 内部保证),用户反悔还能再回退回去。
                match zhuye_git::rewind(&state.cwd, &sha) {
                    Ok((target, safety)) => {
                        let tshort: String = target.sha.chars().take(8).collect();
                        let mut msg = format!("⏪ rewound to {tshort}");
                        if let Some(s) = safety {
                            let sshort: String = s.sha.chars().take(8).collect();
                            msg.push_str(&format!(
                                " · pre-rewind snapshot saved as {sshort} (listed in /checkpoint)"
                            ));
                        }
                        state.history.push(adapter::UiHistoryItem::Notice(msg));
                        refresh_checkpoint_overlay(state);
                    }
                    Err(e) => state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "⏪ rewind to {short} failed: {e}"
                    ))),
                }
            }
            return Ok(false);
        }
    }

    // F49:鼠标事件(仅在 mouse 开关开启时终端才会发 Event::Mouse ——
    // TerminalGuard 只在开关启用时 EnableMouseCapture)。滚轮/审批区点击
    // 统一转成合成 KeyEvent,复用现有键盘路径(overlay 翻页 / 全屏历史
    // 滚动 / 审批 y/n/a/s),不引入第二套滚动或审批逻辑。
    if let Event::Mouse(mouse) = &event {
        let viewport = guard.terminal().viewport_area;
        let screen = guard.terminal().last_known_screen_size;
        return match mouse_to_synthetic_key(mouse, state, viewport, (screen.width, screen.height)) {
            Some(synthetic) => handle_event(
                synthetic,
                state,
                guard,
                thread,
                event_tx,
                history_tail,
                frame_requester,
                fullscreen,
            ),
            None => Ok(false),
        };
    }

    // Overlay(transcript / diff / tasks / session)独占键位。
    let overlay_open = state.transcript.is_some()
        || state.diff_overlay.is_some()
        || state.tasks_overlay.is_some()
        || state.session_overlay.is_some();
    if overlay_open {
        match &event {
            Event::Key(key) if is_exit_key(*key) => return Ok(true),
            Event::Key(key)
                if (key.code == KeyCode::Char('t')
                    && key.modifiers.contains(KeyModifiers::CONTROL))
                    || key.code == KeyCode::Esc =>
            {
                state.transcript = None;
                state.diff_overlay = None;
                state.tasks_overlay = None;
                state.session_overlay = None;
                // F49:transcript 槽可能被 /split 快照占用,Esc 关闭即失效。
                state.split_view_active = false;
                guard.leave_alt_screen()?;
                return Ok(false);
            }
            Event::Key(key) => {
                overlay_scroll_key(state, key.code);
                return Ok(false);
            }
            _ => return Ok(false),
        }
    }

    match event {
        Event::Key(key) => {
            if let Some((selected, profiles)) = state.prompt_picker.as_mut() {
                if key.kind == crossterm::event::KeyEventKind::Release {
                    return Ok(false);
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => state.prompt_picker = None,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        state.prompt_picker = None;
                    }
                    KeyCode::Up | KeyCode::Char('k') => *selected = selected.saturating_sub(1),
                    KeyCode::Down | KeyCode::Char('j') => {
                        *selected = (*selected + 1).min(profiles.len() + 2)
                    }
                    KeyCode::Enter | KeyCode::Char('s') => {
                        let selection = match *selected {
                            0 => Some(zhuye_protocol::PromptSelection::Default),
                            1 => Some(zhuye_protocol::PromptSelection::Auto),
                            2 => None,
                            index => profiles.get(index - 3).map(|profile| {
                                zhuye_protocol::PromptSelection::Manual {
                                    profile: profile.clone(),
                                }
                            }),
                        };
                        let action = if key.code == KeyCode::Char('s') {
                            selection.map(|selection| zhuye_protocol::PromptAction::SaveDefault {
                                selection,
                            })
                        } else {
                            Some(zhuye_protocol::PromptAction::Select { selection })
                        };
                        if let Some(action) = action {
                            submit_prompt_action(thread, action);
                        }
                        state.prompt_picker = None;
                    }
                    _ => {}
                }
                return Ok(false);
            }
            // v1.x:Tab 在输入为空时也循环 permission mode(等价 Shift+Tab)。
            // 裸 Tab 不在 `resolve_global_key`(避免抢占 composer 的补全/缩进),
            // 这里在 fallthrough 前单独判定。
            if key.code == KeyCode::Tab
                && key.modifiers == KeyModifiers::NONE
                && state.composer.is_empty()
                && state.plan_approval.is_none()
                && state.pending_approval.is_none()
            {
                emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
                return Ok(false);
            }
            // 全局快捷键经 keymap 解析(单一事实来源);未命中 fallthrough 到 composer。
            //
            // v1.x 回归修复:任意 picker/checkpoint overlay 打开时**跳过**
            // `resolve_global_key`,否则 Ctrl+C 会被全局键映射为 `Exit`
            // 直接退出整个 TUI —— 各 picker 的 `handle_key`(在下方)里
            // `Ctrl+C → Close` / `Esc → Close` 分支永远不会被执行。
            // (此前的 overlay_open 守卫只覆盖 transcript/diff/tasks/session
            // 四个分页器,漏掉了 8 个 picker。/traces /plugin /mcp 复用
            // transcript pager,已被上面的 overlay_open 覆盖,无需重复。)
            let any_picker_open = state.checkpoint_overlay.is_some()
                || state.checkpoint_rewind_sha.is_some()
                || state.fork_rewind.is_some()
                || state.copy_history.is_some()
                || state.skills_hub.is_some()
                || state.image_picker.is_some()
                || state.keymap_picker.is_some()
                || state.statusline_picker.is_some()
                || state.theme_picker.is_some();
            // 全屏模式(ZHUYE_CLI_FULLSCREEN / --fullscreen):PageUp/PageDown 滚动
            // 历史区(null 掉终端原生 scrollback 滚动后,这是唯一翻历史的方式)。
            // 避开 picker/审批模态打开的场景,把键让给它们内部使用。
            if fullscreen
                && !any_picker_open
                && state.pending_approval.is_none()
                && state.plan_approval.is_none()
            {
                match key.code {
                    KeyCode::PageUp => {
                        state.history_scroll_offset =
                            state.history_scroll_offset.saturating_add(10);
                        return Ok(false);
                    }
                    KeyCode::PageDown => {
                        state.history_scroll_offset =
                            state.history_scroll_offset.saturating_sub(10);
                        return Ok(false);
                    }
                    _ => {}
                }
            }
            // v1.x:busy 回合中 Ctrl-C = 中断当前回合,而非直接退出 TUI
            // (对齐 codex / claude code:首次 Ctrl-C 打断进行中的回合)。
            // 空闲时 Ctrl-C 仍一次退出,行为不变。
            //
            // 例外:若中断请求已发出而回合仍未收尾,1.5s 内第二次 Ctrl-C 强制
            // 退出 —— 引擎卡死时用户必须有出路,不会被 busy 状态永久锁死。
            // picker 打开时仍走下方双击退出逻辑(不与回合中断叠加)。
            if !any_picker_open && is_exit_key(key) && state.busy {
                const QUIT_DOUBLE_PRESS_WINDOW: std::time::Duration =
                    std::time::Duration::from_millis(1500);
                let now = std::time::Instant::now();
                let second_press = state
                    .last_quit_press
                    .map(|t| now.duration_since(t) <= QUIT_DOUBLE_PRESS_WINDOW)
                    .unwrap_or(false);
                state.last_quit_press = Some(now);
                match crate::keymap::exit_key_action(state.busy, second_press) {
                    crate::keymap::ExitKeyAction::Quit => {
                        state.last_quit_press = None;
                        return Ok(true);
                    }
                    crate::keymap::ExitKeyAction::Interrupt => {
                        emit_op(
                            thread,
                            event_tx,
                            zhuye_protocol::Op::Interrupt { child_id: None },
                        );
                        state.history.push(adapter::UiHistoryItem::Notice(
                            "⏹ 已发送中断请求,正在停止当前回合… (再按 Ctrl-C 强制退出)".into(),
                        ));
                        return Ok(false);
                    }
                }
            }
            // picker 打开时 Ctrl+C 默认只关 picker(见下方各 picker handle_key),
            // 用户必须再按一次才能退出 —— 容易让人误以为「退不掉」。这里实现
            // 双击退出:picker 打开时若 1.5s 内第二次按 Ctrl+C,直接退出 TUI;
            // 否则记下时刻,放行让 picker 关闭它。(第一次按下即便关掉 picker,
            // 第二次按下若 picker 仍开着则退出;若已关,经 keymap 同样退出。)
            if any_picker_open && is_exit_key(key) {
                const QUIT_DOUBLE_PRESS_WINDOW: std::time::Duration =
                    std::time::Duration::from_millis(1500);
                let now = std::time::Instant::now();
                let second_press = state
                    .last_quit_press
                    .map(|t| now.duration_since(t) <= QUIT_DOUBLE_PRESS_WINDOW)
                    .unwrap_or(false);
                if second_press {
                    state.last_quit_press = None;
                    return Ok(true);
                }
                state.last_quit_press = Some(now);
            } else if !any_picker_open {
                // 没有 picker 打开时清除上一次记录,避免「关 picker 后慢吞吞按
                // Ctrl+C」被误判为双击退出(无 picker 时走 keymap 一次退出即可)。
                state.last_quit_press = None;
            }
            // Ctrl-D(EOF)只在 composer 为空时退出。有草稿时交给 composer
            // 自己处理(它的守卫会吞掉空输入上的 Ctrl-D),否则用户写了一半的
            // 提示词会被一次误触清空并直接退出。
            if !any_picker_open
                && !is_exit_key(key)
                && key.code == KeyCode::Char('d')
                && key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::SHIFT)
                && !state.composer.is_empty()
            {
                let _ = state.composer.input(key);
                return Ok(false);
            }
            if !any_picker_open
                && let Some(action) = crate::keymap::resolve_global_key(event.clone())
            {
                match action {
                    crate::keymap::KeyAction::Exit => return Ok(true),
                    crate::keymap::KeyAction::OpenTranscript => {
                        open_transcript(state);
                        return Ok(false);
                    }
                    crate::keymap::KeyAction::CycleMode => {
                        emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
                        return Ok(false);
                    }
                    // v1.x Tier 3:
                    crate::keymap::KeyAction::CopyLastReply => {
                        // 模态打开时让模态先吃键(approval 弹窗有自己的 y/n 逻辑)。
                        if state.pending_approval.is_none() && state.plan_approval.is_none() {
                            copy_last_reply(state);
                        }
                        return Ok(false);
                    }
                    crate::keymap::KeyAction::OpenExternalEditor => {
                        // 编辑器需要 suspend alt-screen + raw mode,模态打开时跳过避免悬挂。
                        if state.pending_approval.is_none() && state.plan_approval.is_none() {
                            open_external_editor(state, guard, frame_requester);
                        }
                        return Ok(false);
                    }
                    crate::keymap::KeyAction::ForceRedraw => {
                        force_redraw(frame_requester);
                        return Ok(false);
                    }
                    crate::keymap::KeyAction::OpenDiff
                    | crate::keymap::KeyAction::ToggleDiffView => {
                        if state.pending_approval.is_none() && state.plan_approval.is_none() {
                            open_diff_overlay(state);
                        }
                        return Ok(false);
                    }
                }
            }
            Ok(handle_key(
                key,
                state,
                guard,
                thread,
                event_tx,
                history_tail,
            )?)
        }
        Event::Paste(text) => {
            let text = text.replace('\r', "\n");
            state.composer.handle_paste(text);
            Ok(false)
        }
        Event::Resize(_, _) => {
            // 终端宽度/高度变化。Viewport buffer 已在 `set_viewport_area`
            // 单独修复里 reset,但已入 scrollback 的历史行按旧宽度折死,
            // 会与新宽度 viewport 重叠/错位/重复,且永远不自动恢复。
            // 标记 reflow:主循环下一帧先清屏 + scrollback,再用新宽度重新
            // 插入 `state.history`,让 scrollback 与 viewport 对齐。
            state.needs_terminal_reflow = true;
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn open_transcript(state: &mut UiState) {
    let width = term_size().map(|(w, _)| w).unwrap_or(80);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for item in &state.history {
        lines.extend(history_render::history_item_to_lines(
            item, width, &state.cwd,
        ));
    }
    if lines.is_empty() {
        lines.push(Line::from("(empty transcript)"));
    }
    state.transcript = Some(TranscriptPager::new(lines));
}

/// v1.x:把一个 `Op` 包装成 `Submission` 发给 agent thread,并在后台 drain 回流事件
/// 转成 `UiEvent` 推回 `event_tx`。复刻 `/compact` 的提交范式,消除重复。
///
/// `Op::EnterPlanMode` / `ExitPlanMode` / `PlanApproval` / `SetPermissionMode` /
/// `CyclePermissionMode` 都走这里;它们的 `EventMsg` 回流(PlanReady /
/// PermissionModeChanged …)由主循环的 drain + apply_event 处理。
///
/// 使用 `tokio::spawn` fire-and-forget 是安全的:当 TUI 退出时，`event_tx` channel
/// 被 drop，所有 spawned tasks 通过 `tx.send().is_err()` 自然退出。TUI 不等待
/// 这些任务完成，因为退出时不需要再处理任何事件。
fn emit_op(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    op: zhuye_protocol::Op,
) {
    let thread = Arc::clone(thread);
    let tx = event_tx.clone();
    tokio::spawn(async move {
        let sub = Submission::with_id(uuid::Uuid::new_v4().to_string(), op);
        let mut handle = thread.submit(sub).await;
        while let Some(protocol_event) = handle.next().await {
            if let Some(ui_event) = conversion::convert_event(protocol_event) {
                if tx.send(ui_event).is_err() {
                    break;
                }
            }
        }
    });
}

// ── F49:鼠标支持 ─────────────────────────────────────────────────────
//
// 设计:鼠标事件**不**引入第二套滚动/审批逻辑,全部转成合成 KeyEvent 走
// 既有键盘路径(handle_event 递归一次;合成键是 Key 事件,不会再进鼠标
// 分支,递归深度恒为 1)。
//
// 覆盖面(有意收窄,避免任意坐标点击的复杂度):
// - 滚轮 → PageUp/PageDown:overlay 内翻页、全屏模式滚历史;inline 主屏
//   无应用内滚动机制(PageUp/PageDown 本就无操作),原生 scrollback 滚轮
//   行为在启用捕获后由终端让渡给应用 —— 如需翻历史请用 Ctrl+T overlay
//   或 --fullscreen,这是启用鼠标的已知代价。
// - 左键点击 → 仅当命中审批条 `[Y]es / [N]o / [A]ll / [S]cope` 快捷键区
//   才注入对应按键;其余坐标一律忽略。

/// 鼠标事件 → 合成 KeyEvent(不命中任何受支持区域 → None,事件被忽略)。
fn mouse_to_synthetic_key(
    mouse: &MouseEvent,
    state: &UiState,
    viewport: Rect,
    screen: (u16, u16),
) -> Option<Event> {
    use crossterm::event::MouseEventKind;
    // checkpoint rewind 确认 modal 独占:鼠标不注入任何键(与键盘路径
    // 「modal 独占键位」的优先级一致)。
    if state.checkpoint_rewind_sha.is_some() {
        return None;
    }
    match mouse.kind {
        MouseEventKind::ScrollUp => Some(synthetic_key(KeyCode::PageUp)),
        MouseEventKind::ScrollDown => Some(synthetic_key(KeyCode::PageDown)),
        MouseEventKind::Up(MouseButton::Left) => {
            if viewport.is_empty() {
                return None;
            }
            let ch = approval_hint_hit(state, viewport, screen, mouse.column, mouse.row)?;
            Some(synthetic_key(KeyCode::Char(ch)))
        }
        _ => None,
    }
}

/// 构造无修饰符的合成 KeyEvent。
fn synthetic_key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

/// 审批 hint 行的快捷键命中区(字符偏移,与 `approval_hint` 渲染的文本一致)。
///
/// 返回 `(注入按键, 起始列, 结束列 exclusive)`,按 hint 行内字符序排列。
/// 文本由 `approval_scope::approval_hint` 拼接而来,此处只做 token 定位,
/// 保证渲染与命中永远同源。
fn approval_hint_targets(is_bash: bool) -> Vec<(char, usize, usize)> {
    let line = crate::approval_scope::approval_hint(is_bash);
    let text: String = line.spans.iter().map(|s| s.content.to_string()).collect();
    let locate = |needle: &str| -> Option<(usize, usize)> {
        let byte_start = text.find(needle)?;
        let start = text[..byte_start].chars().count();
        Some((start, start + needle.chars().count()))
    };
    let mut targets = Vec::new();
    if let Some(range) = locate("[Y]es") {
        targets.push(('y', range.0, range.1));
    }
    if let Some(range) = locate("[N]o") {
        targets.push(('n', range.0, range.1));
    }
    // `[A]ll`([A]lways 的前缀冲突安全:`[A]lways` 不含字面 `[A]ll`)。
    if is_bash {
        if let Some(range) = locate("[A]ll") {
            targets.push(('a', range.0, range.1));
        }
        if let Some(range) = locate("[S]cope") {
            targets.push(('s', range.0, range.1));
        }
    } else if let Some(range) = locate("[A]lways") {
        targets.push(('a', range.0, range.1));
    }
    targets
}

/// 审批条快捷键区命中测试:点击坐标 → 对应按键字符(y/n/a/s)。
///
/// 布局与 `draw` / `draw_fullscreen` 的底部锚定堆叠一致(自下而上:
/// status → composer → ask_user → question → approval);视口高度不足以
/// 完整容纳审批块时(期望高度被钳制的极小屏)保守放弃,防误点。
fn approval_hint_hit(
    state: &UiState,
    viewport: Rect,
    screen: (u16, u16),
    col: u16,
    row: u16,
) -> Option<char> {
    let pending = state.pending_approval.as_ref()?;
    let is_bash = crate::approval_scope::is_bash_approval(pending);
    let approval_h = adapter::approval_block_height(pending);
    let composer_h = state.composer.desired_height(viewport.width);
    let question_h = state
        .pending_question
        .as_ref()
        .map(adapter::question_panel_height)
        .unwrap_or(0);
    let ask_user_h = if state.pending_ask_user.is_some() {
        adapter::ask_user_bar_height()
    } else {
        0
    };
    let status_h = history_render::statusline::hud_height(screen.1);

    let below = status_h
        .saturating_add(composer_h)
        .saturating_add(ask_user_h)
        .saturating_add(question_h);
    // hint 是审批块(带边框)的最后一条内行:块底往上第 2 行。
    let hint_row = viewport.bottom().saturating_sub(below + 2);
    // 极小屏钳制防御:hint 行必须仍在视口内,且审批块没有被截断。
    if hint_row < viewport.y + 1 || (below + approval_h) > viewport.height {
        return None;
    }
    if row != hint_row {
        return None;
    }
    // hint 行渲染在边框内:内容从 viewport.x + 1 开始(Paragraph 无 wrap,
    // hint 文本是纯 ASCII,列号即字符偏移)。
    let inner_x = viewport.x + 1;
    let char_index = col.saturating_sub(inner_x) as usize;
    approval_hint_targets(is_bash)
        .into_iter()
        .find(|(_, start, end)| char_index >= *start && char_index < *end)
        .map(|(ch, _, _)| ch)
}

/// overlay(transcript / diff / tasks / session)打开时的翻页键映射。
///
/// transcript/diff 用 TranscriptPager(行级滚动);tasks/session 用
/// TasksPager(页级滚动)。返回 true 表示事件已被消费。
fn overlay_scroll_key(state: &mut UiState, code: KeyCode) -> bool {
    let page = 10usize;
    // transcript/diff 用 TranscriptPager;tasks 用 TasksPager。
    if let Some(ref mut pager) = state.transcript.as_mut().or(state.diff_overlay.as_mut()) {
        match code {
            KeyCode::Up | KeyCode::Char('k') => pager.scroll_up(1),
            KeyCode::Down | KeyCode::Char('j') => pager.scroll_down(1, page),
            KeyCode::PageUp => pager.page_up(page),
            KeyCode::PageDown | KeyCode::Char(' ') => pager.page_down(page),
            KeyCode::Home => pager.jump_top(),
            KeyCode::End => pager.jump_bottom(page),
            _ => {}
        }
        return true;
    }
    if let Some(ref mut pager) = state
        .tasks_overlay
        .as_mut()
        .or(state.session_overlay.as_mut())
    {
        match code {
            KeyCode::Up | KeyCode::Char('k') => pager.page_up(1),
            KeyCode::Down | KeyCode::Char('j') => pager.page_down(1, usize::MAX),
            KeyCode::PageUp => pager.page_up(page),
            KeyCode::PageDown | KeyCode::Char(' ') => pager.page_down(page, usize::MAX),
            KeyCode::Home => pager.jump_top(),
            KeyCode::End => pager.jump_bottom(usize::MAX),
            _ => {}
        }
        return true;
    }
    false
}

/// 插件 slash 命令展开(镜像 zhuye-exec serve 的 `expand_plugin_submission`):
/// 仅处理以 `/` 开头的文本 —— 命中已挂载插件命令时替换为命令 md 正文并
/// 标注 `source_command`;未命中任何命令原样提交;命中但命令文件不可读时
/// warn 后原样提交(交互式 TUI 不吞用户输入,与 serve 的降级语义一致)。
async fn expand_plugin_submission(
    plugin_runtime: &zhuye_plugin::runtime::SharedPluginRuntime,
    text: String,
) -> Submission {
    if !text.starts_with('/') {
        return Submission::user_input(text);
    }
    // 先快照命令注册表并尽快释放 runtime 锁 —— 展开期间的文件 IO 不占锁。
    let registry = {
        let guard = plugin_runtime.lock().await;
        match guard.as_ref() {
            Some(rt) => rt.commands(),
            None => return Submission::user_input(text),
        }
    };
    match zhuye_plugin::expand_user_input(&text, &registry) {
        None => Submission::user_input(text),
        Some(Ok(expanded)) => {
            tracing::info!(command = %expanded.name, "tui: plugin command expanded");
            Submission::user_input(expanded.body).with_source_command(expanded.name)
        }
        Some(Err(e)) => {
            tracing::warn!(error = %e, "tui: 插件命令展开失败,原样提交");
            Submission::user_input(text)
        }
    }
}

/// 构造终端标签页标题。
///
/// 格式:`ZhuYe · <model> · [<mode>] · git:(<branch>)`,mode 为 `Auto` 时省略。
/// 主循环每帧比对,只在真的变了才重发 OSC 序列。
fn terminal_title_for(
    model: &str,
    cwd: &str,
    git_branch: Option<&str>,
    permission_mode: zhuye_protocol::PermissionMode,
) -> String {
    let mut title = format!("ZhuYe · {model}");
    if permission_mode != zhuye_protocol::PermissionMode::Auto {
        title.push_str(&format!(" · [{permission_mode:?}]"));
    }
    if let Some(branch) = git_branch {
        title.push_str(&format!(" · git:({branch})"));
    } else if !cwd.is_empty() {
        // 非 git 仓库时用目录名,让多个标签页仍可区分。
        let name = std::path::Path::new(cwd)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| cwd.to_string());
        title.push_str(&format!(" · {name}"));
    }
    title
}

/// 同步 plan 模式的可见反馈:composer 占位符。
///
/// Plan 模式时占位符改为「describe the task or /exit-plan …」,其余模式还原默认。
/// 边框 / HUD mode 段分别由 composer 渲染层与 `render_identity_line` 处理,这里只管占位符。
/// 放在事件 drain 之后与启动期调用,保证 mode 切换即时反映。
fn sync_plan_mode_visuals(state: &mut UiState) {
    use zhuye_protocol::PermissionMode as Pm;
    let placeholder = match state.permission_mode {
        Pm::Plan => "describe the task or /exit-plan to leave plan mode",
        _ => "Send a message… (shift+enter for newline)",
    };
    state.composer.set_placeholder(placeholder.to_string());
}

// ── v1.x Tier 3: 全局热键动作实现 ────────────────────────────────────

/// v1.x Tier 3 (Ctrl+O):从 history 抽出最后一条 Agent 回复,推到剪贴板。
///
/// 失败(无 agent 回复 / 剪贴板不支持)时通过 Notice 告知用户,不静默吞错。
/// 剪贴板写入走 vendored `clipboard_copy::copy_to_clipboard`(OSC 52 + arboard
/// 优先链),与归档 TUI 行为一致。
fn copy_last_reply(state: &mut UiState) {
    // 必须走 `agent_replies_in_order`:正常(流式)路径下 agent 正文以
    // `StreamedAgent` 片段入 history,整段 `Agent` 只在 resume 回放时出现。
    // 只匹配 `Agent` 会让 Ctrl+O 在每次真实对话后都报「no agent reply yet」。
    let Some(text) = adapter::agent_replies_in_order(&state.history)
        .into_iter()
        .next_back()
    else {
        state
            .history
            .push(UiHistoryItem::Notice("Copy: no agent reply yet.".into()));
        return;
    };

    match crate::tui_core::clipboard_copy::copy_to_clipboard(&text) {
        Ok(lease) => {
            // Linux/X11 与部分 Wayland 后端需要持有 ClipboardLease 才能保留剪贴板
            // 内容直到用户粘贴;存到 state,覆盖并 drop 旧 lease。
            state.clipboard_lease = lease;
            let n_chars = text.chars().count();
            state.history.push(UiHistoryItem::Notice(format!(
                "Copied last reply ({} chars) to clipboard.",
                n_chars
            )));
        }
        Err(e) => {
            state
                .history
                .push(UiHistoryItem::Notice(format!("Copy failed: {e}")));
        }
    }
}

/// v1.x Tier 3 (Ctrl+G):打开外部编辑器(由 `$VISUAL` / `$EDITOR` 指定)
/// 加载当前 composer draft,保存退出后把内容回填到 composer。
///
/// 实现要点:
/// - **必须先 suspend alt-screen + raw mode**,否则 editor 启动后 TUI 输出会污染终端。
/// - 通过 `FrameRequester` 强制下一帧重绘,避免 ratatui 内部缓存与新文本不一致。
/// - 编辑器自身若失败(`$EDITOR` 未设、spawn 失败等),回填 draft 不变,推 Notice。
fn open_external_editor(
    state: &mut UiState,
    guard: &mut TerminalGuard,
    frame_requester: &FrameRequester,
) {
    // 抓取当前 composer 文本作为编辑器 seed:这样用户编辑的是「已有输入」,
    // 而不是从空 buffer 起步导致原内容丢失。
    let draft = state.composer.current_text();

    // 1. suspend terminal:真正离开 alt-screen（fullscreen 下
    //    `leave_alt_screen` 会短路，必须走 suspend 变体）+ 退出 raw mode。
    //    记下此前是否在备用屏，编辑器退出后据此决定要不要重进。
    let was_alt = guard.is_alt_screen();
    let _ = guard.suspend_alt_screen();
    let _ = crossterm::terminal::disable_raw_mode();

    // 2. run editor。失败时尝试恢复 terminal 再返回。
    let result = crate::tui_core::external_editor::run_editor(&draft);

    // 3. restore terminal:raw mode + (此前在备用屏时)重进 alt-screen,
    //    下一帧重绘。enter_alt_screen 内部会 clear()，保证编辑器残留像素清除。
    let _ = crossterm::terminal::enable_raw_mode();
    if was_alt {
        let _ = guard.enter_alt_screen();
    }
    frame_requester.schedule_frame();

    match result {
        Ok(edited) if edited == draft => {
            // 未修改,只刷帧。
        }
        Ok(edited) => {
            // 回填:把编辑后的内容塞回 composer buffer。
            state.composer.clear();
            if !edited.is_empty() {
                // 字符级逐个 insert 是 chat_composer 公开的稳定接口
                // (无 paste_burst 抖动)。Tier 3.1 简化:粘贴整个字符串。
                state.composer.handle_paste(edited);
            }
            state.history.push(UiHistoryItem::Notice(
                "External editor closed; content loaded into composer.".into(),
            ));
        }
        Err(e) => {
            state.history.push(UiHistoryItem::Notice(format!(
                "External editor failed: {e}"
            )));
        }
    }
}

/// v1.x Tier 3 (Ctrl+L):强制 redraw。
///
/// ratatui `Terminal` 不是 `Send`,不能在 `tokio::spawn` 内部 `clear()` +
/// `draw()`,所以走「调度下一帧」模式:返回 `Ok(false)` 后主循环下一轮
/// 自然 draw 一次。这是归档 TUI 的等价实现。
fn force_redraw(frame_requester: &FrameRequester) {
    frame_requester.schedule_frame();
}

// ── v1.x Tier 4: 新增 slash 命令辅助函数 ───────────────────────────────

/// v1.x `/copy [N]`：复制 history 中第 N 条 agent 回复（默认最后一条）到剪贴板。
/// N=0 或缺省 + 多条回复 → 打开 copy history overlay 让用户选择。
/// N=缺省 + 单条回复 → 直接复制最后一条。
/// N=给定值 → 直接复制第 N 条。失败时推 Notice,不静默。
fn copy_reply_n(n: Option<usize>, state: &mut UiState) {
    // 同 `copy_last_reply`:合并连续的 `StreamedAgent` 片段,否则流式路径下
    // 回复数恒为 0。
    let agent_replies: Vec<String> = adapter::agent_replies_in_order(&state.history);
    if agent_replies.is_empty() {
        state
            .history
            .push(UiHistoryItem::Notice("/copy: no agent reply yet.".into()));
        return;
    }

    // 无参数 + 多条回复 → 打开 overlay 让用户选
    if n.is_none() && agent_replies.len() > 1 {
        let overlay = crate::picker::copy_history::populate_from_history(&state.history).unwrap();
        state.copy_history = Some(overlay);
        state.history.push(adapter::UiHistoryItem::Notice(format!(
            "/copy: choose from {} replies (↑↓ · Enter copy · Esc cancel)",
            agent_replies.len()
        )));
        return;
    }

    // 单条 或 指定了 N → 直接复制
    let idx = n.unwrap_or(agent_replies.len()).saturating_sub(1);
    let Some(text) = agent_replies.get(idx) else {
        state.history.push(adapter::UiHistoryItem::Notice(format!(
            "/copy: only {} agent replies available; /copy {} out of range.",
            agent_replies.len(),
            idx + 1
        )));
        return;
    };
    match crate::tui_core::clipboard_copy::copy_to_clipboard(text) {
        Ok(lease) => {
            state.clipboard_lease = lease;
            state.history.push(adapter::UiHistoryItem::Notice(format!(
                "/copy: copied reply #{} ({} chars) to clipboard.",
                idx + 1,
                text.chars().count()
            )));
        }
        Err(e) => {
            state
                .history
                .push(UiHistoryItem::Notice(format!("/copy failed: {e}")));
        }
    }
}

/// v1.x `/version`：显示 TUI 版本 + git sha + rustc triple（best-effort）。
fn show_version(state: &mut UiState) {
    let version = env!("CARGO_PKG_VERSION");
    // git sha via -e 解析 `git rev-parse --short HEAD`（失败 → "unknown"）。
    let git_sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "--quiet", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let target = std::env::consts::ARCH;
    let os = std::env::consts::OS;
    let rustc = std::process::Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "rustc unavailable".to_string());
    let msg = format!(
        "/version: ZhuYe-CLI v{version}\n  git: {git_sha}\n  target: {target}-{os}\n  {rustc}"
    );
    state.history.push(UiHistoryItem::Notice(msg));
}

/// v1.x `/doctor`：环境自检（best-effort，failure 不视为致命）。
/// 检查项:git 可用、git 仓库、工作目录可写、zhuye-protocol Op::Compact 可用。
fn run_doctor(state: &mut UiState) {
    let mut lines: Vec<String> = vec!["/doctor: ZhuYe-CLI environment check".into()];

    // 1. git 可用
    let git_ok = std::process::Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    lines.push(format!(
        "  • git: {}",
        if git_ok { "OK" } else { "NOT FOUND" }
    ));

    // 2. git 仓库
    let in_repo = std::process::Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == "true")
        .unwrap_or(false);
    lines.push(format!(
        "  • git repo: {}",
        if in_repo { "yes" } else { "no" }
    ));

    // 3. cwd 可写
    let cwd = std::env::current_dir().ok();
    let cwd_writable = cwd
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| !m.permissions().readonly())
        .unwrap_or(false);
    lines.push(format!(
        "  • cwd writable: {}",
        if cwd_writable { "yes" } else { "no" }
    ));

    // 4. 协议版本（zhuye-protocol：Op::Compact 始终可用）
    lines.push("  • zhuye-protocol: Op::Compact available".into());

    // 5. 档位
    lines.push("  • plan mode: supported (--plan-mode, /plan, /exit-plan)".into());
    lines.push("  • permission mode: supported (/mode, Shift+Tab)".into());

    state.history.push(UiHistoryItem::Notice(lines.join("\n")));
}

/// v1.x `/history [N]`：显示最近 N 次提交记录（来自 input 历史）。
/// 注意:live loop 当前未持久化 user input 历史(TODO v2);这里回退到
/// 显示「当前会话的 User 行 + 长度统计」。
fn show_input_history(state: &mut UiState, n: usize) {
    let user_count = state
        .history
        .iter()
        .filter(|h| matches!(h, adapter::UiHistoryItem::User(_)))
        .count();
    let mut msg = format!(
        "/history: {} user messages in current session (showing last {}).",
        user_count, n
    );
    let user_lines: Vec<String> = {
        let mut all_user: Vec<String> = state
            .history
            .iter()
            .filter_map(|h| match h {
                adapter::UiHistoryItem::User(t) => Some(t.clone()),
                _ => None,
            })
            .collect();
        all_user.reverse();
        all_user.truncate(n);
        all_user.reverse();
        all_user
            .into_iter()
            .map(|t| {
                let snippet = if t.chars().count() > 60 {
                    let mut s: String = t.chars().take(57).collect();
                    s.push('…');
                    s
                } else {
                    t
                };
                format!("  • {snippet}")
            })
            .collect()
    };
    if !user_lines.is_empty() {
        msg.push('\n');
        msg.push_str(&user_lines.join("\n"));
    }
    state.history.push(UiHistoryItem::Notice(msg));
}

/// v1.x `/files`：`git ls-files` 前 50（best-effort，非 git 仓库 → 提示）。
fn show_git_files(state: &mut UiState) {
    let Ok(out) = std::process::Command::new("git")
        .args(["ls-files"])
        .output()
    else {
        state
            .history
            .push(UiHistoryItem::Notice("/files: git not available.".into()));
        return;
    };
    if !out.status.success() {
        state.history.push(UiHistoryItem::Notice(
            "/files: not inside a git work tree.".into(),
        ));
        return;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    let all: Vec<&str> = s.lines().collect();
    let n = all.len();
    let head = all.iter().take(50);
    let mut msg = format!("/files: {n} tracked files (showing first 50):");
    for f in head {
        msg.push('\n');
        msg.push_str("  • ");
        msg.push_str(f);
    }
    if n > 50 {
        msg.push_str(&format!("\n  … ({} more)", n - 50));
    }
    state.history.push(UiHistoryItem::Notice(msg));
}

/// v1.x `/branch [list|<name>|create <name>]`：git 分支只读 / 创建（不切换）。
/// 复杂操作（checkout、merge）不在 v1.4 范围。
fn show_branch(state: &mut UiState, arg: Option<&str>) {
    match arg {
        None | Some("list") | Some("ls") => {
            let Ok(out) = std::process::Command::new("git")
                .args(["branch", "--list", "--no-color"])
                .output()
            else {
                state
                    .history
                    .push(UiHistoryItem::Notice("/branch: git not available.".into()));
                return;
            };
            if !out.status.success() {
                state.history.push(UiHistoryItem::Notice(
                    "/branch: not inside a git work tree.".into(),
                ));
                return;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            let branches: Vec<&str> = s
                .lines()
                .filter(|l| !l.is_empty())
                .map(|l| l.trim_start_matches("* "))
                .collect();
            let current = std::process::Command::new("git")
                .args(["rev-parse", "--abbrev-ref", "--quiet", "HEAD"])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty() && s != "HEAD")
                .unwrap_or_else(|| "(detached)".to_string());
            let mut msg = format!("/branch: {} branches, current = {current}", branches.len());
            for b in branches.iter().take(20) {
                msg.push('\n');
                msg.push_str("  • ");
                msg.push_str(b);
            }
            if branches.len() > 20 {
                msg.push_str(&format!("\n  … ({} more)", branches.len() - 20));
            }
            state.history.push(UiHistoryItem::Notice(msg));
        }
        Some(name) if name.starts_with("create ") => {
            let new_branch = name.trim_start_matches("create ").trim();
            if new_branch.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/branch create: missing branch name.".into(),
                ));
                return;
            }
            // 不切换,只创建(等价 git branch <name>)。
            match std::process::Command::new("git")
                .args(["branch", new_branch])
                .output()
            {
                Ok(o) if o.status.success() => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/branch: created branch '{new_branch}' (not checked out)."
                    )));
                }
                Ok(o) => {
                    let err = String::from_utf8_lossy(&o.stderr);
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/branch create failed: {}",
                        err.trim()
                    )));
                }
                Err(_) => {
                    state.history.push(UiHistoryItem::Notice(
                        "/branch create: git not available.".into(),
                    ));
                }
            }
        }
        Some(name) => {
            // 给定名字 → 仅展示该分支的 HEAD commit（best-effort）。
            let Ok(out) = std::process::Command::new("git")
                .args(["log", "-1", "--oneline", name])
                .output()
            else {
                state
                    .history
                    .push(UiHistoryItem::Notice("/branch: git not available.".into()));
                return;
            };
            if !out.status.success() {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/branch: no branch '{name}'."
                )));
                return;
            }
            let s = String::from_utf8_lossy(&out.stdout);
            let first = s.lines().next().unwrap_or("(empty)");
            state
                .history
                .push(UiHistoryItem::Notice(format!("/branch: {name} → {first}")));
        }
    }
}

/// 列出 config.toml 中已注册的 MCP servers。
///
/// `/mcp` 命令的本地实现：直接扫描 `~/.zhuye/config.toml` 的 `[mcp_servers.XXX]`
/// 段，提取 server 名。不依赖外部 `zhuye_config` 的富类型，保证 zhuye-cli
/// 这一层可独立编译。连接状态与工具清单由后端 agent 运行时管理，故仅展示
/// 配置态并给出 `/debug-config` 指引。
fn format_configured_mcp_servers() -> String {
    let Some(home) = zhuye_config::data_dir() else {
        return "/mcp: 无法定位 ZhuYe 配置目录（ZHUYE_HOME / HOME 均未设置）".into();
    };
    let path = home.join("config.toml");
    let Ok(content) = std::fs::read_to_string(&path) else {
        return format!(
            "/mcp: 未找到配置文件 {}\n  示例配置: [mcp_servers.filesystem]\n  command = \"npx\"\n  args = [\"-y\", \"@modelcontextprotocol/server-filesystem\", \"$HOME\"]",
            path.display()
        );
    };
    // 扫描 [mcp_servers.XXX] 表头，提取 server 名（简单可靠，不触发完整 TOML 解析）。
    let mut servers: Vec<&str> = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("[mcp_servers.") {
            if let Some(name) = rest.strip_suffix(']') {
                servers.push(name);
            }
        }
    }
    if servers.is_empty() {
        return format!(
            "/mcp: 配置文件中未注册任何 MCP server\n  路径: {}\n  示例: 在 config.toml 添加 [mcp_servers.filesystem] 段\n  详见 /debug-config",
            path.display()
        );
    }
    let mut out = format!("/mcp: 已配置 {} 个 MCP server\n", servers.len());
    for s in &servers {
        out.push_str(&format!("  • {s}\n"));
    }
    out.push_str(&format!("\n  配置文件: {}", path.display()));
    out.push_str(
        "\n  提示: 连接状态与工具清单由后端 agent 运行时管理；用 /debug-config 查看完整配置层。",
    );
    out
}

/// `/compact [instructions]` 的共享提交通道。
fn submit_compact(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    instructions: Option<String>,
) {
    let cleaned = instructions
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let notice = match &cleaned {
        Some(focus) => {
            format!(
                "/compact: Context compaction requested (focus: {focus}). Next turn will compact."
            )
        }
        None => "/compact: Context compaction requested. Next turn will compact.".to_string(),
    };
    emit_op(
        thread,
        event_tx,
        zhuye_protocol::Op::Compact {
            instructions: cleaned,
        },
    );
    state.history.push(UiHistoryItem::Notice(notice));
}

/// `/status` 的共享渲染入口(枚举通道与 legacy `/loop` 通道共用)。
fn push_status_notice(
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    let model = state.status_model.clone().unwrap_or_else(|| {
        env::var("ZHUYE_MODEL_DISPLAY")
            .or_else(|_| env::var("OPENAI_MODEL"))
            .or_else(|_| env::var("ANTHROPIC_MODEL"))
            .unwrap_or_else(|_| "zhuye".to_string())
    });
    let cwd = env::current_dir()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
        .unwrap_or_else(|| ".".to_string());
    let branch =
        history_render::statusline::detect_git_branch().unwrap_or_else(|| "(none)".to_string());
    let vim = if state.vim_enabled { "ON" } else { "OFF" };
    let cost = state
        .context_usage
        .total_cost_usd
        .map(|c| format!("${:.4}", c))
        .unwrap_or_else(|| "N/A".to_string());
    let tokens = state
        .context_usage
        .last_input_tokens
        .map(|t| format!("{} tokens", t))
        .unwrap_or_else(|| "N/A".to_string());
    let context_window = state
        .context_usage
        .window_size
        .map(|w| format!("{} tokens", w))
        .unwrap_or_else(|| "N/A".to_string());
    let hit_model = state
        .context_usage
        .last_model
        .clone()
        .unwrap_or_else(|| "N/A".to_string());
    let sandbox = zhuye_sandbox::OsSandbox::from_env().status_line();
    let (routing_on, smart_switch_on, coord_on, bg_watch_on) =
        state
            .zhuye_config
            .as_ref()
            .map_or((true, true, false, true), |c| {
                let mr = zhuye_plugin::bundled_plugin_enabled(
                    "model-routing",
                    &c.plugins.enabled_plugins,
                    &c.plugins.disabled_plugins,
                );
                let ss = zhuye_plugin::bundled_plugin_enabled(
                    "smart-switch",
                    &c.plugins.enabled_plugins,
                    &c.plugins.disabled_plugins,
                );
                let co = zhuye_task::coordinator::CoordinatorConfig::from_env_or_config(
                    c.coordinator
                        .as_ref()
                        .unwrap_or(&zhuye_config::CoordinatorSection::default()),
                )
                .enabled;
                let bw = zhuye_plugin::bundled_plugin_enabled(
                    "background-watch",
                    &c.plugins.enabled_plugins,
                    &c.plugins.disabled_plugins,
                );
                (mr, ss, co, bw)
            });
    let flag = |b: bool| if b { "on" } else { "off" };
    let bg_active = state
        .bg_tasks
        .iter()
        .filter(|t| !t.status.is_terminal())
        .count();

    let status = format!(
        "/status:\n  model: {model}\n  hit model: {hit_model}\n  cwd: {cwd}\n  git: {branch}\n  mode: {}\n  vim: {vim}\n  cost: {cost}\n  tokens: {tokens}\n  context window: {context_window}\n  sandbox: {sandbox}\n  routing: model-routing={} · smart-switch={} · coordinator={}\n  background: watch={} · active={bg_active}\n  busy: {}",
        state.permission_mode.as_str(),
        flag(routing_on),
        flag(smart_switch_on),
        flag(coord_on),
        flag(bg_watch_on),
        state.busy,
    );
    state.history.push(UiHistoryItem::Notice(status));
    if !state.context_usage.per_model.is_empty() {
        let mut detail = String::from("per-model usage:");
        for m in &state.context_usage.per_model {
            detail.push_str(&format!(
                "\n  {} · {} call(s) · {} input token(s)",
                m.model, m.calls, m.input_tokens
            ));
        }
        state.history.push(UiHistoryItem::Notice(detail));
    }
    if let Some(comp) =
        history_render::statusline::format_composition(&state.context_usage.composition)
    {
        state.history.push(UiHistoryItem::Notice(comp));
    }
    emit_op(thread, event_tx, zhuye_protocol::Op::QueryGuardStats);
}

/// v1.x Tier 2：分发内嵌的 `SlashCommand`（无参数）到对应动作。
/// 镜像已归档的 `slash_dispatch.rs` 模式。
///
/// 有后端支持的命令发出 `Op`；本地 UI 命令（vim、diff、clear 等）
/// 直接操作 `UiState`；其他命令记录「尚未支持」通知。
/// 返回 `true` 表示应当退出 TUI（`/exit` / `/quit`）。此前该函数返回 `()`,
/// `SlashCommand::Exit`/`Quit` 分支只能推一条 "Exiting..." 通知却无法让
/// 调用方真正退出 —— 从命令弹窗选中 `/exit` 时 TUI 不会退出(文字提交
/// 路径走 `SlashOutcome::Exit` 能正确退出,但弹窗路径经此函数,漏了信号)。
fn dispatch_slash_command(
    cmd: SlashCommand,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    history_tail: &mut usize,
    guard: &mut TerminalGuard,
) -> bool {
    match cmd {
        SlashCommand::Compact => {
            submit_compact(state, thread, event_tx, None);
        }
        SlashCommand::Rewind => {
            // v1.5:popup 路径与文本路径(/rewind → SlashOutcome::OpenRewindSelect)
            // 同权 —— 打开 rewind 选择器,由用户挑要回退到的 prompt;
            // 确认后发送 `Op::Rewind { to_turn_id: None }`(引擎每轮从 rollout
            // 回放重建历史,writer 截断前写 `.bak` 备份,TurnRewound 事件
            // 回报丢弃数)。文件回滚(git checkpoint)由 agent 侧 `rewind`
            // 工具负责,两者可组合。
            open_rewind_select(state);
        }
        SlashCommand::Vim => {
            let now_enabled = state.composer.toggle_vim_enabled();
            state.vim_enabled = now_enabled;
            let msg = if now_enabled {
                "Vim mode enabled — composer now in NORMAL. Press i to enter INSERT."
            } else {
                "Vim mode disabled — composer back to standard editing."
            };
            state.history.push(UiHistoryItem::Notice(msg.into()));
        }
        SlashCommand::Diff => {
            open_diff_overlay(state);
        }
        SlashCommand::Clear => {
            // 两步确认：显示提示并等待 y/n。
            state.pending_clear_confirm = true;
            state.history.push(UiHistoryItem::Notice(
                "⚠ Clear scrollback? This will erase all conversation history. [Y]es / [N]o".into(),
            ));
        }
        SlashCommand::Exit | SlashCommand::Quit => {
            // 文字提交路径走 `SlashOutcome::Exit => Ok(true)`;命令弹窗路径
            // 经此函数,故返回 `true` 让调用方(handle_key)以 Ok(true) 退出 TUI。
            state
                .history
                .push(UiHistoryItem::Notice("/exit: Exiting...".into()));
            return true;
        }
        SlashCommand::Status => {
            push_status_notice(state, thread, event_tx);
        }
        SlashCommand::Goal => {
            // v1.5:无参 → 显示目标模式状态快照(权威读口 `goal_snapshot()`);
            // 带参 → 进入目标模式(见 dispatch_slash_command_with_args)。
            let text = match thread.goal_snapshot() {
                Some(gs) => crate::goal_state_view::format_goal_state(&gs),
                None => "/goal: 当前无活跃目标。用法:/goal <objective>".to_string(),
            };
            state.history.push(UiHistoryItem::Notice(text));
            return false;
        }
        SlashCommand::Loop => {
            state.history.push(UiHistoryItem::Notice(
                "/loop: usage: /loop <secs> <cmd>  (e.g. /loop 30 /status)  /loop stop to cancel"
                    .into(),
            ));
        }
        SlashCommand::Usage => {
            let input = state.context_usage.last_input_tokens.unwrap_or(0);
            let cached = state.context_usage.last_cached_tokens.unwrap_or(0);
            let window = state
                .context_usage
                .window_size
                .map(|w| format!(" / window: {} tokens", w))
                .unwrap_or_default();
            state.history.push(UiHistoryItem::Notice(format!(
                "/usage: input: {} tokens, cached: {} tokens{}",
                input, cached, window
            )));
        }
        // ── v1.x 补全:此前落到兜底「not yet supported from popup」的命令 ──
        // 这些命令 composer 无法解析为 SlashOutcome（仅注册了名字/描述），
        // 会归为 ComposerAction::Command 走本函数；原实现只给了误导性提示
        // （「try typing it directly」），但直接文本输入同样走本路径，
        // 因此这里是它们的唯一落地处，必须给出真实反馈而非误导。
        SlashCommand::MultiAgents => {
            // /subagents — 列出当前会话已注册的子 agent / 协作参与者。
            // 数据来自 UiState::agents（由后端 SubAgentStarted 等事件回流）。
            if state.agents.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/subagents: 当前无活跃子 agent。任务派发的子 agent 会出现在这里。".into(),
                ));
            } else {
                let mut lines = String::from("/subagents: 活跃子 agent 列表\n");
                for a in &state.agents {
                    lines.push_str(&format!("  • {} — {}\n", a.id, a.label));
                }
                state.history.push(UiHistoryItem::Notice(lines));
            }
        }
        SlashCommand::Mcp => {
            // /mcp — 列出 config.toml 中已注册的 MCP servers。
            // 不依赖外部 config 类型，直接扫描配置文件，保证本层可独立编译。
            state
                .history
                .push(UiHistoryItem::Notice(format_configured_mcp_servers()));
        }
        SlashCommand::Todo => {
            // /todo — agent 当前的待办清单(会话级槽,TodoWrite 写入)。
            state
                .history
                .push(UiHistoryItem::Notice(format_todo_checklist(thread)));
        }
        SlashCommand::Lsp => {
            // /lsp — 语言服务诊断状态(文档数 / 诊断条数)。
            // 数据来自 bootstrap 期连上的 LSP server 推送的
            // `publishDiagnostics` 缓存(`zhuye_lsp::DiagnosticRegistry`)。
            state
                .history
                .push(UiHistoryItem::Notice(format_lsp_diagnostics(state)));
        }
        SlashCommand::Plugins => {
            // /plugin — 打开插件 overlay(真实已装插件 + enabled 标志)。
            open_plugin_overlay(state);
        }
        SlashCommand::Side | SlashCommand::Btw => {
            // /side、/btw 需要带消息内容发起临时侧边对话。
            // 无参调用时给出用法指引（带参路径见 dispatch_slash_command_with_args）。
            state.history.push(UiHistoryItem::Notice(
                "/side: 用法 /side <message> — 在临时 fork 中发起侧边对话。请带上消息内容。".into(),
            ));
        }
        SlashCommand::Skills => {
            state.history.push(UiHistoryItem::Notice(
                "/skills: 技能管理未接入当前构建。可用 /debug-config 查看配置层。".into(),
            ));
        }
        SlashCommand::Hooks => {
            state.history.push(UiHistoryItem::Notice(
                "/hooks: 生命周期 hooks 浏览未接入当前构建。配置见 ~/.zhuye/config.toml [hooks]。"
                    .into(),
            ));
        }
        SlashCommand::Permissions => {
            // /permissions — 循环切换权限模式(三段:默认 Auto → Ask Prompt → Plan → Auto)。
            emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
        }
        SlashCommand::Prompt => open_prompt_picker(state, thread),
        SlashCommand::Ps => {
            // /ps — 合并 state.bg_tasks（保留已自动唤醒排空的终态记录）与
            // BackgroundTaskQueue 实时快照（活跃任务最新耗时）。
            let tasks = thread.background_tasks().snapshot();
            state.history.push(UiHistoryItem::Notice(format_ps_notice(
                &state.bg_tasks,
                &tasks,
            )));
        }
        SlashCommand::Stop => {
            // /stop 与别名 /clean — 终止当前仍在运行的全部后台任务。
            stop_background_tasks(thread, event_tx, state, None);
        }
        _ => {
            // 兜底：明确告知「未实现」，不再用「try typing it directly」误导
            // （直接输入与本路径同源，提示重试无意义）。用 command() 显示命令名，
            // 而非 description()（后者返回完整描述句，会让消息变成
            // 「/switch to Plan mode: ...」这种不可读形式）。
            state.history.push(UiHistoryItem::Notice(format!(
                "/{}: 此命令在当前构建中尚未接入分发",
                cmd.command()
            )));
        }
    }
    let _ = (guard, history_tail); // silence unused warns for future use
    false
}

/// v1.x Tier 2：分发带参数的供应商化 `SlashCommand`。
///
/// 处理需要尾随参数的命令（例如 `/plan <task>`、`/model <name>`）。
/// 未知组合记录一条提示并直接放行。
fn dispatch_slash_command_with_args(
    cmd: SlashCommand,
    args: String,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    history_tail: &mut usize,
) {
    let _ = history_tail; // silence unused warn for future use
    match cmd {
        SlashCommand::Compact => {
            submit_compact(state, thread, event_tx, Some(args));
        }
        SlashCommand::Plan => {
            let task = args.trim().to_string();
            if task.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/plan: usage: /plan <task description>  (e.g. /plan refactor auth module)"
                        .into(),
                ));
                return;
            }
            emit_op(thread, event_tx, zhuye_protocol::Op::EnterPlanMode { task });
        }
        SlashCommand::Goal => {
            let goal = args.trim().to_string();
            if goal.is_empty() || goal.eq_ignore_ascii_case("clear") {
                emit_op(thread, event_tx, zhuye_protocol::Op::ExitGoalMode);
                state
                    .history
                    .push(UiHistoryItem::Notice("/goal: Goal mode cleared.".into()));
                return;
            }
            // v1.x:`--verify <cmd>` / `--budget <n>` 透传给引擎的
            // GoalController(命令式校验 + token 预算上限)。
            let cmd = crate::goal_state_view::parse_goal_command(&goal);
            // 只给了选项、没给目标 —— 不进目标模式(否则 `--verify` 会被
            // 静默吞进目标文本,选项也失效)。
            let Some(cmd) = cmd else {
                state.history.push(UiHistoryItem::Notice(
                    crate::goal_state_view::GOAL_USAGE.to_string(),
                ));
                return;
            };
            let (objective, verify_command, token_budget) =
                (cmd.objective, cmd.verify_command, cmd.token_budget);
            let mut notice = String::from("/goal: Goal mode entered.");
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::EnterGoalMode {
                    goal: objective,
                    verify_command: verify_command.clone(),
                    token_budget,
                },
            );
            if let Some(cmd) = &verify_command {
                notice.push_str(&format!(" (verify: {cmd})"));
            }
            if let Some(b) = token_budget {
                notice.push_str(&format!(" (budget: {b} tokens)"));
            }
            state.history.push(UiHistoryItem::Notice(notice));
        }
        SlashCommand::Loop => {
            // `/loop <secs> <cmd>` 本地调度器(无 agent round-trip)。
            // 与文本提交路径(SlashOutcome::Loop)语义一致:解析参数 → 设置/替换/
            // 取消 state.loop_state,主循环每帧推进 next_fire。
            let trimmed = args.trim();
            if trimmed.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/loop: usage: /loop <secs> <cmd>  (e.g. /loop 30 /status)  \
                     /loop stop to cancel"
                        .into(),
                ));
                return;
            }
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or("").trim();
            let rest_after = parts.next().unwrap_or("").trim();
            if first.eq_ignore_ascii_case("stop") || first == "0" {
                if let Some(prev) = state.loop_state.take() {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/loop: stopped (was: {} every {}s)",
                        prev.command, prev.interval_secs
                    )));
                } else {
                    state.history.push(UiHistoryItem::Notice(
                        "/loop: no active loop to stop".into(),
                    ));
                }
                return;
            }
            let secs: u64 = match first.parse() {
                Ok(n) if n >= 1 => n,
                _ => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/loop: invalid interval '{first}'. Use /loop <secs> <cmd> \
                         (secs must be >= 1)"
                    )));
                    return;
                }
            };
            if rest_after.is_empty() {
                state.history.push(UiHistoryItem::Notice(
                    "/loop: missing command. Use /loop <secs> <cmd>".into(),
                ));
                return;
            }
            let next_fire = Instant::now() + Duration::from_secs(secs);
            if let Some(prev) = state.loop_state.replace(LoopState {
                interval_secs: secs,
                command: rest_after.to_string(),
                next_fire,
            }) {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/loop: replaced previous ({} every {}s) with new ({} every {}s)",
                    prev.command, prev.interval_secs, rest_after, secs
                )));
            } else {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/loop: started — running `{}` every {}s. /loop stop to cancel.",
                    rest_after, secs
                )));
            }
        }
        SlashCommand::Model => {
            let model = args.trim().to_string();
            if model.is_empty() {
                // v1.5:无参 → 列出 provider 的真实模型清单(此前只回一句
                // 「Missing model name」,用户根本看不到 provider 支持什么)。
                spawn_model_catalog_listing(state, event_tx);
                return;
            }
            // v1.5:带参 → 与 legacy 通道对齐成**真切换**(此前枚举通道只
            // 回显一句「display only」,两条通道行为不一致)。
            let outcome = match (state.model_registry.as_ref(), state.zhuye_config.as_ref()) {
                (Some(reg), Some(cfg)) => match resolve_model_switch(reg, cfg, &model) {
                    Some(spec) => {
                        thread.config().set_model(spec.clone());
                        state.status_model = Some(spec.clone());
                        format!("/model: switched to '{spec}' (effective next turn).")
                    }
                    None => {
                        format!("/model: '{model}' 不可用(provider 无匹配客户端);保持当前模型。")
                    }
                },
                _ => format!("/model: 未加载模型注册表 / 配置,无法切换到 '{model}'。"),
            };
            state.history.push(UiHistoryItem::Notice(outcome));
        }
        SlashCommand::Side | SlashCommand::Btw => {
            let msg = args.trim().to_string();
            if msg.is_empty() {
                state
                    .history
                    .push(UiHistoryItem::Notice("/side: 用法 /side <message>".into()));
            } else {
                // side-channel 已挂载：提交 `Op::StartSideChannel` 到旁路调度，
                // 不写入主对话 rollout；Started / Done / Cancelled / Error 与
                // 交互请求统一经 session 扇出回到主界面。
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::StartSideChannel {
                        agent: "default".to_string(),
                        prompt: msg,
                    },
                );
            }
        }
        SlashCommand::Stop => {
            let task_id = args.trim();
            let filter = if task_id.is_empty() {
                None
            } else {
                Some(task_id)
            };
            stop_background_tasks(thread, event_tx, state, filter);
        }
        SlashCommand::Prompt => {
            if let SlashOutcome::Prompt { action } =
                history_render::dispatch_slash(&format!("/prompt {args}"))
            {
                submit_prompt_action(thread, action.into_protocol());
            }
        }
        _ => {
            // 兜底（带参版）：明确告知未实现，用 command() 显示命令名。
            state.history.push(UiHistoryItem::Notice(format!(
                "/{}: 此命令（带参数）在当前构建中尚未接入分发",
                cmd.command()
            )));
        }
    }
}

/// 合并 `state.bg_tasks`（保留已排空终态历史）与 `BackgroundTaskQueue::snapshot()`
/// （实时活跃耗时），格式化为 `/ps` 的人读输出。
fn format_ps_notice(
    recorded: &[crate::events::BackgroundTaskView],
    live_queue: &[zhuye_core::background_tasks::BackgroundTask],
) -> String {
    let mut merged: Vec<crate::events::BackgroundTaskView> = recorded.to_vec();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64);
    for t in live_queue {
        let elapsed_ms = t
            .finished_at_ms
            .unwrap_or(now_ms)
            .saturating_sub(t.started_at_ms);
        let status = match t.status {
            zhuye_core::background_tasks::BackgroundTaskStatus::Pending => {
                crate::events::BgTaskStatus::Pending
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Running => {
                crate::events::BgTaskStatus::Running
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Completed => {
                crate::events::BgTaskStatus::Completed
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Failed => {
                crate::events::BgTaskStatus::Failed
            }
            zhuye_core::background_tasks::BackgroundTaskStatus::Killed => {
                crate::events::BgTaskStatus::Killed
            }
        };
        let view = crate::events::BackgroundTaskView {
            task_id: t.id.clone(),
            kind: t.kind.clone(),
            command: t.payload.clone(),
            status,
            exit_code: t.exit_code,
            elapsed_ms,
            output_preview: t.result.clone(),
            auto_wake: t.notify_on_finish,
        };
        if let Some(slot) = merged.iter_mut().find(|m| m.task_id == t.id) {
            *slot = view;
        } else {
            merged.push(view);
        }
    }
    if merged.is_empty() {
        return "/ps: no background tasks.".to_string();
    }
    let active = merged.iter().filter(|t| !t.status.is_terminal()).count();
    let mut lines = vec![format!(
        "/ps: background tasks ({} total, {active} active):",
        merged.len()
    )];
    for t in &merged {
        let exit = t
            .exit_code
            .map(|c| format!(" exit={c}"))
            .unwrap_or_default();
        let single_cmd: String = t.command.split_whitespace().collect::<Vec<_>>().join(" ");
        let cmd_preview: String = single_cmd.chars().take(60).collect();
        lines.push(format!(
            "  {} [{}] {}{exit} · {} · {}ms · {cmd_preview}",
            t.status.glyph(),
            t.task_id,
            t.status.label(),
            t.kind,
            t.elapsed_ms,
        ));
    }
    lines.join("\n")
}

/// 终止全部活跃后台任务或指定 `task_id`（`/stop`、`/clean`、`/stop <id>`）。
fn stop_background_tasks(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    state: &mut UiState,
    target_id: Option<&str>,
) {
    let tasks = thread.background_tasks().snapshot();
    if let Some(wanted) = target_id {
        match tasks.iter().find(|t| t.id == wanted) {
            None => match state.bg_tasks.iter().find(|t| t.task_id == wanted) {
                Some(recorded) if recorded.status.is_terminal() => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/stop: background task '{wanted}' already {}.",
                        recorded.status.label()
                    )));
                }
                _ => {
                    state.history.push(UiHistoryItem::Notice(format!(
                        "/stop: background task '{wanted}' not found."
                    )));
                }
            },
            Some(t) if t.status.is_terminal() => {
                state.history.push(UiHistoryItem::Notice(format!(
                    "/stop: background task '{wanted}' already {}.",
                    t.status.as_str()
                )));
            }
            Some(t) => {
                let tid = t.id.clone();
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::KillBackgroundTask {
                        task_id: tid.clone(),
                    },
                );
                state.history.push(UiHistoryItem::Notice(format!(
                    "/stop: stopping background task [{tid}] ({}).",
                    t.kind
                )));
            }
        }
        return;
    }

    let active_ids: Vec<String> = tasks
        .into_iter()
        .filter(|t| !t.status.is_terminal())
        .map(|t| t.id)
        .collect();
    if active_ids.is_empty() {
        state.history.push(UiHistoryItem::Notice(
            "/stop: no running background tasks.".into(),
        ));
        return;
    }
    for tid in &active_ids {
        emit_op(
            thread,
            event_tx,
            zhuye_protocol::Op::KillBackgroundTask {
                task_id: tid.clone(),
            },
        );
    }
    state.history.push(UiHistoryItem::Notice(format!(
        "/stop: stopping {} background task(s): {}",
        active_ids.len(),
        active_ids.join(", ")
    )));
}

/// 打开 diff 全屏 overlay:扫 history 收集所有 ToolCall 的 unified_diff,
/// 经 ZhuYe `create_diff_summary`(语法高亮 + +/- 着色)渲染成行,喂给 pager。
fn submit_prompt_action(thread: &Arc<AgentThread>, action: zhuye_protocol::PromptAction) {
    let thread = Arc::clone(thread);
    tokio::spawn(async move {
        let sub = Submission::with_id(
            uuid::Uuid::new_v4().to_string(),
            zhuye_protocol::Op::PromptCommand { action },
        );
        drop(thread.submit(sub).await);
    });
}

fn open_prompt_picker(state: &mut UiState, thread: &Arc<AgentThread>) {
    let profiles = thread
        .config()
        .prompt_library
        .read()
        .available_layers()
        .into_iter()
        .filter(|name| name != "default")
        .collect::<Vec<_>>();
    let selected = match thread.config().current_prompt_selection() {
        zhuye_protocol::PromptSelection::Default => 0,
        zhuye_protocol::PromptSelection::Auto => 1,
        zhuye_protocol::PromptSelection::Manual { profile } => profiles
            .iter()
            .position(|name| name == &profile)
            .map_or(0, |index| index + 3),
    };
    state.prompt_picker = Some((selected, profiles));
}

fn open_diff_overlay(state: &mut UiState) {
    // 钳到至少 8 列:diff 渲染自身还要减去边框/缩进,裸 width 在 resize 到
    // 极窄分屏时会让下游 `wrap_cols - 4` 下溢 panic。
    let width = term_size().map(|(w, _)| w as usize).unwrap_or(80).max(8);
    let mut changes: std::collections::HashMap<
        std::path::PathBuf,
        crate::tui_core::diff_model::FileChange,
    > = std::collections::HashMap::new();
    let mut idx = 0usize;
    for item in &state.history {
        if let adapter::UiHistoryItem::ToolCall {
            name: _,
            diff: Some(diff),
            args: None,
            ..
        } = item
        {
            let key = derive_diff_path(diff, idx);
            changes.insert(
                key,
                crate::tui_core::diff_model::FileChange::Update {
                    unified_diff: diff.clone(),
                    move_path: None,
                },
            );
            idx += 1;
        }
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if changes.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no diffs in this session)",
            Style::default().fg(Color::DarkGray),
        )));
    } else {
        lines.extend(crate::tui_core::diff_render::create_diff_summary(
            &changes, &state.cwd, width,
        ));
    }
    let mut pager = TranscriptPager::new(lines);
    pager.title = "Diff (Esc / Ctrl+T to close · /diff)".into();
    state.diff_overlay = Some(pager);
}

/// 从 unified_diff 文本里 best-effort 推导文件路径(做 changes map 的 key)。
/// 取不到就按序号生成稳定占位路径,避免多 diff 互相覆盖。
fn derive_diff_path(diff: &str, fallback_idx: usize) -> std::path::PathBuf {
    // unified diff 头形如 `diff --git a/foo b/foo` 或 `+++ b/foo`。
    for line in diff.lines().take(8) {
        if let Some(rest) = line.strip_prefix("+++ b/") {
            let p = rest.trim();
            if !p.is_empty() && p != "/dev/null" {
                return std::path::PathBuf::from(p);
            }
        }
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            // `diff --git a/foo b/foo` → 取 `foo`(首个空格前)。
            let p = rest.split_whitespace().next().unwrap_or(rest).trim();
            if !p.is_empty() {
                return std::path::PathBuf::from(p);
            }
        }
    }
    std::path::PathBuf::from(format!("diff-{fallback_idx}.txt"))
}

/// 打开 tasks/agent overlay(alt-screen 双栏:左 message_list + 右 task/agent)。
fn open_tasks_overlay(state: &mut UiState) {
    state.tasks_overlay = Some(crate::tasks_pager::TasksPager::default());
}

/// F49:打开 `/split` 快照分屏 —— 最近 2 个活跃子代理的最近输出,左右两栏
/// 渲染进 transcript pager(复用 [`TranscriptPager`],每行截断到半宽)。
///
/// 诚实标注:这是**快照分屏**(按下命令那一刻的数据),不是实时双流;
/// 再按一次 `/split` 重新快照,`/split off` 关闭。没有子代理活动时给出
/// 空态说明行(不伪造双栏)。
fn open_split_overlay(state: &mut UiState) {
    // 宽度减 2(与 wrap_width 同款余量),钳到至少 8 列防极窄分屏下溢。
    let width = term_size()
        .map(|(w, _)| w as usize)
        .unwrap_or(80)
        .saturating_sub(2)
        .max(8);
    let feeds = state.split_feeds.recent_active(2);
    let lines = crate::split_view::render_snapshot_lines(&feeds, width);
    let mut pager = TranscriptPager::new(lines);
    // 快照是短内容,从头读更自然(与 /plugin overlay 同款)。
    pager.scroll_offset = 0;
    state.transcript = Some(pager);
    state.split_view_active = true;
    state.history.push(adapter::UiHistoryItem::Notice(
        "/split: snapshot view opened (2 subagents max, /split off to close).".into(),
    ));
}

/// 打开 plugin overlay:展示真实已装插件(PluginManager 读盘),
/// enabled 标志来自 config `[plugins].enabled_plugins` 排除
/// `[plugins].disabled_plugins`(TUI 支持 `[plugins]` 热重载,与运行时挂载一致)。
fn open_plugin_overlay(state: &mut UiState) {
    let enabled: Vec<String> = state
        .zhuye_config
        .as_ref()
        .map(|c| {
            let disabled = &c.plugins.disabled_plugins;
            c.plugins
                .enabled_plugins
                .iter()
                .filter(|id| {
                    !disabled
                        .iter()
                        .any(|d| d == *id || id.split('@').next() == Some(d.as_str()))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let lines = crate::picker::plugin_overlay::load_plugins(&enabled);
    // TranscriptPager 默认初始滚到末行(适配长 transcript);插件列表是
    // 短内容,从头读更自然,显式归零。
    let mut pager = TranscriptPager::new(lines);
    pager.scroll_offset = 0;
    state.transcript = Some(pager);
}

/// v1.x Tier 4.5:打开 session overlay(alt-screen 双栏,复用 TasksPager 渲染)。
/// 左 message_list + 右 session list(/resume /fork /rename 入口)。
fn open_session_overlay(state: &mut UiState) {
    state.session_overlay = Some(crate::tasks_pager::TasksPager::default());
}

/// v1.x Tier 4.5:打开 image picker overlay(`/image` / `/image ls`)。
/// 扫描 cwd 下支持的图片文件,允许选中后 `@<path>` 回填 composer。
fn open_image_picker(state: &mut UiState) {
    let mut picker = crate::events::ImagePickerState::default();
    crate::picker::image_picker::scan_cwd(&mut picker);
    state.image_picker = Some(picker);
}

/// v1.x Tier 4.5:打开 keymap picker overlay(`/keymap`)。
fn open_keymap_picker(state: &mut UiState) {
    let mut picker = crate::events::KeymapPickerState::default();
    crate::picker::keymap_picker::fill_defaults(&mut picker);
    state.keymap_picker = Some(picker);
}

/// v1.x Tier 4.5:打开 statusline picker overlay(`/statusline`)。
fn open_statusline_picker(state: &mut UiState) {
    state.statusline_picker = Some(crate::events::StatuslinePickerState::default());
}

/// v1.x Tier 4.5:打开 theme picker overlay(`/theme picker`)。
fn open_theme_picker(state: &mut UiState) {
    state.theme_picker = Some(crate::events::ThemePickerState::default());
}

/// v1.x Tier 5:打开 checkpoint overlay(`/checkpoint`)。
fn open_checkpoint_overlay(state: &mut UiState) {
    // 从 git 读真实列表,不再开一个空 overlay。
    state.checkpoint_overlay =
        Some(crate::picker::checkpoint_overlay::CheckpointOverlayState::default());
    refresh_checkpoint_overlay(state);
}

/// 用 git 里的真实 checkpoint 刷新 overlay 列表。
fn refresh_checkpoint_overlay(state: &mut UiState) {
    match zhuye_git::list(&state.cwd, 50) {
        Ok(checkpoints) => {
            let entries: Vec<crate::picker::checkpoint_overlay::CheckpointEntry> = checkpoints
                .into_iter()
                .map(|c| crate::picker::checkpoint_overlay::CheckpointEntry {
                    sha: c.sha,
                    label: if c.subject.is_empty() {
                        None
                    } else {
                        Some(c.subject)
                    },
                    created_at: c.committed_at,
                })
                .collect();
            let n = entries.len();
            if let Some(o) = state.checkpoint_overlay.as_mut() {
                o.entries = entries;
                // 选中项可能越界(列表变短),钳回范围内。
                o.selected = o.selected.min(n.saturating_sub(1));
            }
            if n == 0 {
                state.history.push(adapter::UiHistoryItem::Notice(
                    "📸 no checkpoints yet — press `c` in /checkpoint to create one.".into(),
                ));
            }
        }
        Err(e) => state.history.push(adapter::UiHistoryItem::Notice(format!(
            "📸 cannot list checkpoints: {e}"
        ))),
    }
}

/// v1.x Tier 5:打开 fork select overlay(`/fork` 无参数时)。
fn open_fork_select(state: &mut UiState) {
    use crate::picker::fork_rewind::{ForkRewindMode, populate_from_history};
    let Some(overlay) = populate_from_history(&state.history, ForkRewindMode::Fork) else {
        state.history.push(adapter::UiHistoryItem::Notice(
            "/fork: no user prompts to fork from yet.".into(),
        ));
        return;
    };
    state.fork_rewind = Some(overlay);
}

/// v1.x Tier 5:打开 rewind select overlay(`/rewind`)。
fn open_rewind_select(state: &mut UiState) {
    use crate::picker::fork_rewind::{ForkRewindMode, populate_from_history};
    let Some(overlay) = populate_from_history(&state.history, ForkRewindMode::Rewind) else {
        state.history.push(adapter::UiHistoryItem::Notice(
            "/rewind: no user prompts to rewind to yet.".into(),
        ));
        return;
    };
    state.fork_rewind = Some(overlay);
}

/// 填充 `state.session_entries`:读 rollout 索引的真实会话列表
/// (`~/.zhuye/sessions/**` 按 session_id 去重,最新在前),名字优先
/// 用户 `/rename` 设置的 `.name` 文件,回退 `SessionMeta.title`。
/// 每次打开 overlay 都刷新(会话文件可能新增/删除)。失败静默(空列表)。
fn seed_session_entries(state: &mut UiState) {
    state.session_entries.clear();
    let base = zhuye_rollout::path::default_base();
    let sessions = match zhuye_rollout::index::list_sessions(&base) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "list_sessions 失败,session overlay 置空");
            return;
        }
    };
    let current = state.session_id.map(|t| t.to_string());
    let now = chrono::Utc::now();
    for s in sessions.iter().take(50) {
        let id = s.session_id.to_string();
        let name = zhuye_rollout::index::read_session_name(&base, s.session_id)
            .ok()
            .flatten()
            .or_else(|| s.title.clone())
            .unwrap_or_else(|| format!("Session {}", &id[..id.len().min(8)]));
        // 相对时间:"now" / "Nm ago" / "Nh ago" / "Nd ago" / 绝对日期。
        let elapsed = now.signed_duration_since(s.started_at);
        let last_active = if elapsed < chrono::Duration::minutes(1) {
            "now".to_string()
        } else if elapsed < chrono::Duration::hours(1) {
            format!("{}m ago", elapsed.num_minutes())
        } else if elapsed < chrono::Duration::hours(24) {
            format!("{}h ago", elapsed.num_hours())
        } else if elapsed < chrono::Duration::days(7) {
            format!("{}d ago", elapsed.num_days())
        } else {
            s.started_at.format("%Y-%m-%d").to_string()
        };
        state.session_entries.push(crate::events::SessionEntry {
            is_current: current.as_deref() == Some(id.as_str()),
            id,
            name,
            created_at: s.started_at.format("%Y-%m-%d %H:%M").to_string(),
            last_active,
        });
    }
}

/// M2:删除一个 session 的全部落盘文件 —— JSONL 主文件 + 轮转副本
/// (`<uuid>[.N].jsonl`)+ `<base>/_names/<uuid>.name`。
/// 仅在主循环退出后调用(recorder 已停写,无写竞争)。
fn delete_session_files(tid: &zhuye_protocol::ThreadId) -> anyhow::Result<usize> {
    let base = zhuye_rollout::path::default_base();
    let path = zhuye_rollout::index::find_session_path(&base, *tid)
        .ok_or_else(|| anyhow::anyhow!("session file not found for {tid}"))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let dir = path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("session file has no parent dir"))?;
    let mut removed = 0usize;
    for entry in std::fs::read_dir(dir)? {
        let p = entry?.path();
        let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let is_session_file = name == format!("{stem}.jsonl")
            || (name.starts_with(&stem) && name.ends_with(".jsonl"));
        if is_session_file {
            std::fs::remove_file(&p)?;
            removed += 1;
        }
    }
    let name_file = base.join("_names").join(format!("{tid}.name"));
    if name_file.exists() {
        std::fs::remove_file(&name_file)?;
        removed += 1;
    }
    Ok(removed)
}

/// `/todo` 命令的本地实现:展示 agent 当前的待办清单。
///
/// v1.x 接线:core 的 `tool_exec` 把 `TodoWrite` 的清单渲染成紧凑文本存进
/// 会话级槽(`AgentConfig::todos_slot`),`pre_loop` 再把它注入模型上下文。
/// TUI 此前看不到这份清单 —— 模型写完 todo,界面里一个字都没有。
fn format_todo_checklist(thread: &Arc<AgentThread>) -> String {
    let raw = thread.config().todos_slot.read().clone();
    match raw.as_deref().and_then(crate::todo_view::format_checklist) {
        Some(text) => text,
        None => "/todo: 当前没有待办清单(agent 尚未调用 TodoWrite)。".to_string(),
    }
}

/// `/lsp` 命令的本地实现:展示语言服务诊断状态。
///
/// v1.x 接线:`zhuye_lsp::DiagnosticRegistry` 缓存 server 推来的
/// `publishDiagnostics`。此前 TUI 把 LSP manager 直接丢弃,这份数据
/// 永远读不到 —— 用户只能看到「有 LSP server 起来了」,看不到类型错误。
fn format_lsp_diagnostics(state: &UiState) -> String {
    let Some(reg) = state.lsp_diagnostics.as_ref() else {
        return "/lsp: 未启动任何语言服务(LSP 未配置或未连接)。".to_string();
    };
    let docs = reg.document_count();
    let diags = reg.diagnostic_count();
    if docs == 0 {
        return format!(
            "/lsp: 语言服务已连接,但尚未收到诊断。\n  {}",
            reg.status_line()
        );
    }
    format!(
        "/lsp: {}\n  诊断文档: {docs} · 诊断条数: {diags}",
        reg.status_line()
    )
}

/// `/ide` 命令的本地实现:IDE/LSP 集成状态快照(诚实版,无开关)。
///
/// 引擎没有「运行时启停 LSP」的 Op —— server 由 `[lsp_servers]` 配置在
/// 启动期拉起,生命周期事件实时进对话流。这里只汇总当前快照 + 指引;
/// 诊断详情指向 `/lsp`,配置入口指向 `~/.zhuye/config.toml`。
fn format_ide_snapshot(state: &UiState) -> String {
    match state.lsp_diagnostics.as_ref() {
        Some(reg) => format!(
            "/ide: IDE integration status\n  servers: launched from [lsp_servers] config at startup (runtime start/stop is not supported by the engine)\n  lifecycle: started/failed events stream into this session as notices\n  diagnostics: {} docs, {} entries cached\n  tips: /lsp shows diagnostic details; edit [lsp_servers] in ~/.zhuye/config.toml and restart to change servers",
            reg.document_count(),
            reg.diagnostic_count()
        ),
        None => "/ide: no language server connected (LSP not configured or not started).\n  servers come from the [lsp_servers] section of ~/.zhuye/config.toml at startup;\n  runtime start/stop is not supported by the engine. /lsp shows diagnostics once a server is connected.".to_string(),
    }
}

/// `/personality <name>` → 提示词库层名(`.zhuye/prompts/<layer>.md` 的 stem)。
///
/// 归一化:trim + 小写 + 空白折叠为 `-`,让 `My Style` → `personality-my-style`
/// 这类输入能对上文件命名惯例。层内容仍以磁盘文件为准。
fn personality_layer_name(name: &str) -> String {
    let normalized = name
        .trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    format!("personality-{normalized}")
}

/// M3:`/model` 输入 → 完整 `<组id>/model` spec 并经 registry 校验。
/// 输入含 `/` 视为完整 spec;否则按活跃模型组 id 拼接(v2 起组 id 即
/// spec 前缀,上游 8da90e5 将 `active_provider()` 改名 `active_group()`)。
/// 校验失败 → None(保持当前模型)。
fn resolve_model_switch(
    registry: &zhuye_llm::ModelRegistry,
    cfg: &zhuye_config::ZhuyeConfig,
    input: &str,
) -> Option<String> {
    let spec = if input.contains('/') {
        input.to_string()
    } else {
        let provider = cfg.active_group()?;
        format!("{provider}/{input}")
    };
    // next_for 与引擎走同一 spec→credential 解析;拿得到客户端即视为可用。
    registry.next_for(&spec, &[]).map(|_| spec)
}

/// `/model`(无参)—— 后台拉取 provider 的真实模型清单,结果经事件回流。
///
/// v1.5 接线:submodule 的 `zhuye_config::fetch_catalog` 打 provider 的
/// `/models` 端点取清单,`zhuye_llm::model_catalog::FreeModelRules` 负责
/// 免费判定(显式标记 → 白名单 → id 模式三通道)。此前 TUI 没有任何真实
/// 模型清单,用户看不到 provider 实际支持哪些模型、哪些是免费的。
///
/// 拉清单是网络 IO —— 必须放后台任务,否则会卡住事件循环(渲染线程)。
fn spawn_model_catalog_listing(state: &UiState, event_tx: &mpsc::UnboundedSender<UiEvent>) {
    let (Some(reg), Some(cfg)) = (state.model_registry.clone(), state.zhuye_config.clone()) else {
        let _ = event_tx.send(UiEvent {
            kind: UiEventKind::Notice("/model: 未加载模型注册表 / 配置,无法列出模型清单。".into()),
        });
        return;
    };
    // 上游 8da90e5(v2 模型组唯一接入):`active_provider()` 改名
    // `active_group()`,返回 `Option<String>`(组 id 为动态值,非 'static),
    // `fetch_catalog` / `format_catalog` 收 `&str`。
    let provider = cfg.active_group().unwrap_or_default();
    let section = cfg.model_discovery.clone().unwrap_or_default();
    let timeout_secs = section
        .timeout_secs
        .unwrap_or(zhuye_config::DEFAULT_DISCOVERY_TIMEOUT_SECS);
    let rules = section.rules();
    let current = state.status_model.clone();
    let tx = event_tx.clone();
    tokio::spawn(async move {
        let text = match zhuye_config::fetch_catalog(reg.as_ref(), &provider, timeout_secs).await {
            Ok(catalog) => crate::model_list::format_catalog(
                &provider,
                &catalog.models,
                &rules,
                current.as_deref(),
            ),
            Err(e) => format!("/model: 无法获取 provider '{provider}' 的模型清单:{e}"),
        };
        let _ = tx.send(UiEvent {
            kind: UiEventKind::Notice(text),
        });
    });
}

/// v1.x:问题面板的按键处理结果。`None` = 仅更新面板内部状态(高亮/勾选);
/// `Answer` = 整组作答完成或取消,携带逐题答案(`cancelled=true` 时全部为空)。
enum QuestionPanelAction {
    None,
    Answer(Vec<zhuye_protocol::Answer>, bool),
}

/// v1.x:问题面板按键 → 动作。↑/↓ 移动高亮;空格 / 数字键 1-9 勾选
/// (单选覆盖、多选切换);Enter 提交当前题并前进(最后一题 → 提交全部,
/// 任一题未选则不前进);Esc 取消整组(回送空 Answer,协议语义 = 未回答)。
fn question_panel_key(key: KeyEvent, state: &mut UiState) -> QuestionPanelAction {
    let Some(q) = state.pending_question.as_mut() else {
        return QuestionPanelAction::None;
    };
    let Some(cur) = q.questions.get(q.current).cloned() else {
        return QuestionPanelAction::None;
    };
    // 勾选逻辑:单选覆盖为该下标,多选切换该下标。
    fn apply_select(selections: &mut [Vec<usize>], current: usize, idx: usize, multi: bool) {
        let sel = &mut selections[current];
        if multi {
            if let Some(p) = sel.iter().position(|&s| s == idx) {
                sel.remove(p);
            } else {
                sel.push(idx);
            }
        } else {
            sel.clear();
            sel.push(idx);
        }
    }
    match key.code {
        KeyCode::Esc => {
            let answers = vec![zhuye_protocol::Answer::default(); q.questions.len()];
            QuestionPanelAction::Answer(answers, true)
        }
        KeyCode::Up => {
            q.highlight = q.highlight.saturating_sub(1);
            QuestionPanelAction::None
        }
        KeyCode::Down => {
            if q.highlight + 1 < cur.options.len() {
                q.highlight += 1;
            }
            QuestionPanelAction::None
        }
        KeyCode::Char(' ') => {
            apply_select(&mut q.selections, q.current, q.highlight, cur.multi_select);
            QuestionPanelAction::None
        }
        KeyCode::Char(c @ '1'..='9') => {
            let idx = (c as u8 - b'1') as usize;
            if idx < cur.options.len() {
                apply_select(&mut q.selections, q.current, idx, cur.multi_select);
                q.highlight = idx;
            }
            QuestionPanelAction::None
        }
        KeyCode::Enter => {
            let sel = q.selections[q.current].clone();
            if sel.is_empty() {
                // 未作答不前进(单选必须选一,多选也要求 ≥1;取消走 Esc)。
                return QuestionPanelAction::None;
            }
            if q.current + 1 < q.questions.len() {
                q.current += 1;
                q.highlight = 0;
                QuestionPanelAction::None
            } else {
                let answers = q
                    .questions
                    .iter()
                    .zip(&q.selections)
                    .map(|(question, sel)| {
                        if question.multi_select {
                            zhuye_protocol::Answer::multi(sel.clone())
                        } else {
                            zhuye_protocol::Answer::single(sel[0])
                        }
                    })
                    .collect();
                QuestionPanelAction::Answer(answers, false)
            }
        }
        _ => QuestionPanelAction::None,
    }
}

fn handle_key(
    key: KeyEvent,
    state: &mut UiState,
    guard: &mut TerminalGuard,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    history_tail: &mut usize,
) -> anyhow::Result<bool> {
    // v1.x:结构化问题面板(ask_user_question)独占键位 —— agent 阻塞等待
    // 应答,任何按键都不应漏给 composer / 其他 overlay。
    if state.pending_question.is_some() {
        match question_panel_key(key, state) {
            QuestionPanelAction::None => return Ok(false),
            QuestionPanelAction::Answer(answers, cancelled) => {
                if let Some(q) = state.pending_question.take() {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::AskUserQuestionResponse {
                            id: q.request_id,
                            answers: zhuye_protocol::AskUserAnswer { answers },
                        },
                    );
                    let n = q.questions.len();
                    state
                        .history
                        .push(adapter::UiHistoryItem::Notice(if cancelled {
                            "问题面板已取消(全部题按未回答回送)。".into()
                        } else {
                            format!("已回答 {n} 个问题,agent 继续。")
                        }));
                }
                return Ok(false);
            }
        }
    }
    // v1.x:自由文本询问(ask_user)—— Esc 取消(回送空文本,协议语义 =
    // 用户未回答);composer 输入在 `ComposerAction::Submitted` 路径捕获为
    // 回答。此分支必须先于 busy-Esc 中断,否则 Esc 会被中断语义抢走。
    if state.pending_ask_user.is_some()
        && key.code == KeyCode::Esc
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        if let Some(pending) = state.pending_ask_user.take() {
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::AskUserInputResponse {
                    id: pending.request_id,
                    text: String::new(),
                },
            );
            state.history.push(adapter::UiHistoryItem::Notice(
                "已取消回答(空文本回送)。".into(),
            ));
        }
        return Ok(false);
    }
    // v1.x Plan mode 审批弹窗:1/2/3/Esc + 滚动键 优先拦截(plan_approval 打开时)。
    if let Some(plan) = state.plan_approval.clone() {
        let choice = match key.code {
            KeyCode::Char('1') => Some(zhuye_protocol::PlanApprovalChoice::AutoMode),
            KeyCode::Char('2') => Some(zhuye_protocol::PlanApprovalChoice::ManualApprove),
            KeyCode::Char('3') | KeyCode::Esc => Some(zhuye_protocol::PlanApprovalChoice::Revise),
            _ => None,
        };
        if let Some(choice) = choice {
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::PlanApproval {
                    id: plan.plan_id,
                    choice,
                },
            );
            // 乐观关闭弹窗;若 runtime reject(Revise),PlanRejected 事件会重新置位。
            // 对 AutoMode/ManualApprove,PlanApproved 事件会清空 plan_approval。
            // 为避免 Revise 时弹窗闪一下又开,这里仅在非 Revise 时乐观关闭。
            if !matches!(choice, zhuye_protocol::PlanApprovalChoice::Revise) {
                state.plan_approval = None;
            }
            return Ok(false);
        }
        // 注意:plan 正文已在 scrollback 中完整展示(ProposedPlanCell),
        // 不再需要弹窗内滚动 —— 用户可用终端原生滚动浏览 plan。
    }
    // v1.x Plan mode 进入确认条(plan_enter_request 打开时):1=进入(AutoMode),
    // 3/Esc=取消(Revise)。与 plan_approval 不同的是,这是「是否进入 plan 模式」
    // 的前置确认,core 的 spawn_plan_enter_waiter 阻塞在对应 plan_id 上。
    if let Some(req) = state.plan_enter_request.clone() {
        let choice = match key.code {
            KeyCode::Char('1') => Some(zhuye_protocol::PlanApprovalChoice::AutoMode),
            KeyCode::Char('3') | KeyCode::Esc => Some(zhuye_protocol::PlanApprovalChoice::Revise),
            _ => None,
        };
        if let Some(choice) = choice {
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::PlanApproval {
                    id: req.plan_id,
                    choice,
                },
            );
            // 乐观关闭;Revise 时 core 会留在当前模式,无需重开。
            state.plan_enter_request = None;
            if matches!(choice, zhuye_protocol::PlanApprovalChoice::AutoMode) {
                state
                    .history
                    .push(UiHistoryItem::Notice("✓ Entering plan mode…".into()));
            }
            return Ok(false);
        }
    }

    // 审批快捷键：有 pending 时 y/n/a 优先。
    // y → Approve / n → Deny / a → ApproveForSession，
    // 据 pending.kind 回送 Op::ToolApproval / Op::HookApproval 唤醒 ApprovalGate。
    if let Some(ref pending) = state.pending_approval.clone() {
        let decision = match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                Some(zhuye_protocol::ReviewDecision::Approve)
            }
            KeyCode::Char('n') | KeyCode::Char('N') => Some(zhuye_protocol::ReviewDecision::Deny {
                reason: "denied by user".to_string(),
            }),
            KeyCode::Char('a') | KeyCode::Char('A') => {
                Some(zhuye_protocol::ReviewDecision::ApproveForSession)
            }
            // bash 审批的收窄版 always-allow:只放行本次这条命令的同类,
            // 而不是整个 bash 工具。决策本身仍是 ApproveForSession(引擎侧
            // 语义不变),区别只在持久化的规则范围。
            KeyCode::Char('s') | KeyCode::Char('S')
                if crate::approval_scope::is_bash_approval(pending) =>
            {
                Some(zhuye_protocol::ReviewDecision::ApproveForSession)
            }
            _ => None,
        };
        // `[S]cope` 与 `[A]ll` 同发 ApproveForSession,但落盘范围不同。
        let scoped_allow = matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
            && crate::approval_scope::is_bash_approval(pending);
        if let Some(decision) = decision {
            // M3:decision 会 move 进 Op,是否 always-allow 先行判定。
            let always_allow =
                matches!(decision, zhuye_protocol::ReviewDecision::ApproveForSession);
            // Plan 审批走 Op::PlanApproval（由 plan_approval 弹窗处理），
            // 不应触达此分支；防御性只记 Notice。
            let label = match decision {
                zhuye_protocol::ReviewDecision::Approve => "Approved",
                zhuye_protocol::ReviewDecision::Deny { .. } => "Denied",
                zhuye_protocol::ReviewDecision::ApproveForSession => "Always allow",
                // F06:拒绝且本会话不再问。
                zhuye_protocol::ReviewDecision::RejectForSession { .. } => "Never ask again",
            };
            state.history.push(adapter::UiHistoryItem::Notice(format!(
                "{label}: {}",
                pending.summary
            )));
            match &pending.kind {
                zhuye_protocol::ApprovalKind::Tool { .. } => {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::ToolApproval {
                            id: pending.id.clone(),
                            decision,
                        },
                    );
                }
                zhuye_protocol::ApprovalKind::Hook { .. } => {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::HookApproval {
                            id: pending.id.clone(),
                            decision,
                        },
                    );
                }
                zhuye_protocol::ApprovalKind::Plan { .. } => {
                    // plan 审批由 plan_approval 弹窗处理；此处仅清空本地状态。
                }
            }
            // M3:always-allow 持久化 —— ApproveForSession 时把 Allow 规则
            // 写入文件权限存储(~/.zhuye/permissions.toml),重启后同类
            // 工具调用继续免审批。add 是 async trait 方法,挂后台任务执行。
            if always_allow {
                let tool_name = match &pending.kind {
                    zhuye_protocol::ApprovalKind::Tool { tool_name, .. } => Some(tool_name.clone()),
                    _ => None,
                };
                // 收窄范围:`[S]cope` 派生 shell_pattern,`[A]ll` 保持整工具放行。
                // 原实现对 bash 一律写 shell_pattern: None,落到 match_rule 的
                // 精确 tool 分支 = 放行**所有** bash 命令,而 UI 只显示一行
                // 80 字符 JSON 摘要,用户既不知道范围也没得选。
                let scope = if scoped_allow {
                    crate::approval_scope::derive_allow_scope(pending)
                } else {
                    crate::approval_scope::AllowScope::WholeTool
                };
                let shell_pattern = match &scope {
                    crate::approval_scope::AllowScope::ShellPattern(p) => Some(p.clone()),
                    crate::approval_scope::AllowScope::WholeTool => None,
                };
                if let (Some(store), Some(tool)) = (state.persistent_permissions.clone(), tool_name)
                {
                    state.background_tasks.lock().unwrap().spawn(async move {
                        if let Err(e) = store
                            .add(zhuye_permissions::PermissionRule {
                                tool: tool.clone(),
                                action: zhuye_permissions::PermissionAction::Allow,
                                tool_glob: None,
                                shell_pattern,
                                // v1.9:资源维度 glob —— TUI 的 always-allow
                                // 只按工具 / 命令收窄,不带资源上下文。
                                resource_glob: None,
                            })
                            .await
                        {
                            tracing::warn!(error = %e, tool = %tool, "always-allow 规则持久化失败");
                        }
                    });
                    // Notice 必须说清放行范围 —— 这是用户唯一能核对自己
                    // 到底授了什么权的地方。
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "always-allow: persisted to ~/.zhuye/permissions.toml — {}",
                        scope.describe()
                    )));
                }
            }
            state.pending_approval = None;
            return Ok(false);
        }
    }
    // /clear 二次确认:有 pending_clear_confirm 时 y/n 优先。
    if state.pending_clear_confirm {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                // 确认清除。
                state.pending_clear_confirm = false;
                state.history.clear();
                *history_tail = 0;
                guard
                    .terminal()
                    .clear_scrollback_and_visible_screen_ansi()?;
                state
                    .history
                    .push(adapter::UiHistoryItem::Notice("Scrollback cleared.".into()));
                return Ok(false);
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                // 取消清除。
                state.pending_clear_confirm = false;
                state
                    .history
                    .push(adapter::UiHistoryItem::Notice("Clear cancelled.".into()));
                return Ok(false);
            }
            _ => {}
        }
    }

    // /archive /delete 二次确认:y/n 优先(与 /clear 同款交互)。
    if state.pending_archive_confirm || state.pending_delete_confirm {
        let archive = state.pending_archive_confirm;
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') => {
                state.pending_archive_confirm = false;
                state.pending_delete_confirm = false;
                // 落盘动作延后到主循环退出(recorder 停写),这里置位并退出。
                if archive {
                    state.archive_session_on_exit = true;
                } else {
                    state.delete_session_on_exit = true;
                }
                return Ok(true);
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                state.pending_archive_confirm = false;
                state.pending_delete_confirm = false;
                state.history.push(adapter::UiHistoryItem::Notice(
                    if archive {
                        "Archive cancelled."
                    } else {
                        "Delete cancelled."
                    }
                    .into(),
                ));
                return Ok(false);
            }
            _ => return Ok(false),
        }
    }

    if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
        state.composer.force_flush_paste_burst();
    }

    // Esc 在「没有任何 picker/checkpoint/fork/copy overlay 打开」时才落入
    // composer(让 composer 用它 abort 候选/清空),否则会**抢先**消费掉 Esc,
    // 导致下方 8 个 picker 的 `handle_key`(Esc → Close)永远拿不到键 ——
    // 用户无法用 Esc 关闭任何 picker overlay。
    // plan/pending/clear-confirm 已在上面提前 return,不受影响。
    let no_picker_open = state.checkpoint_overlay.is_none()
        && state.fork_rewind.is_none()
        && state.copy_history.is_none()
        && state.skills_hub.is_none()
        && state.image_picker.is_none()
        && state.keymap_picker.is_none()
        && state.statusline_picker.is_none()
        && state.theme_picker.is_none();
    if no_picker_open
        && key.code == KeyCode::Esc
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        // v1.x:busy 回合中 Esc = 中断当前 turn(`Op::Interrupt`)。引擎取消
        // 回合级令牌(丢弃进行中的模型流 / bash / 审批等待)并以
        // `TurnAborted` 收尾 —— conversion.rs 已把它映射为 TurnCompleted,
        // spinner / HUD 的 busy 状态随之复位。空闲时 Esc 仍归 composer
        // (abort 候选 / 清空输入),行为不变。审批弹窗 / plan 审批的 Esc
        // 已在上方各自分支提前消费,不会落到这里。
        if state.busy {
            // 去抖:中断请求已在途时忽略后续 Esc(回合开始 / 收尾会复位标记),
            // 避免连按刷屏 + 重复打断请求。
            if !state.interrupt_requested {
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::Interrupt { child_id: None },
                );
                state.interrupt_requested = true;
                state.history.push(adapter::UiHistoryItem::Notice(
                    "⏹ 已发送中断请求,正在停止当前回合…".into(),
                ));
            }
            return Ok(false);
        }
        let _ = state.composer.input(key);
        return Ok(false);
    }

    // v1.x Tier 5: checkpoint overlay 独占键位。
    if state.checkpoint_overlay.is_some() {
        let action = if let Some(o) = state.checkpoint_overlay.as_mut() {
            crate::picker::checkpoint_overlay::handle_key(o, key)
        } else {
            crate::picker::checkpoint_overlay::CheckpointAction::Close
        };
        match action {
            crate::picker::checkpoint_overlay::CheckpointAction::Close => {
                state.checkpoint_overlay = None;
                return Ok(false);
            }
            crate::picker::checkpoint_overlay::CheckpointAction::Create => {
                // 真实落 git:`git add -A` + 带前缀的提交 + tag。
                match zhuye_git::create(&state.cwd, "") {
                    Ok(Some(cp)) => {
                        let short: String = cp.sha.chars().take(8).collect();
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "📸 checkpoint created: {short} ({})",
                            if cp.subject.is_empty() {
                                "no label".to_string()
                            } else {
                                cp.subject.clone()
                            }
                        )));
                        refresh_checkpoint_overlay(state);
                    }
                    Ok(None) => state.history.push(adapter::UiHistoryItem::Notice(
                        "📸 checkpoint: no changes to snapshot (working tree clean).".into(),
                    )),
                    Err(e) => state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "📸 checkpoint failed: {e}"
                    ))),
                }
                return Ok(false);
            }
            crate::picker::checkpoint_overlay::CheckpointAction::Rewind(sha) => {
                state.checkpoint_overlay = None;
                state.checkpoint_rewind_sha = Some(sha);
                return Ok(false);
            }
            crate::picker::checkpoint_overlay::CheckpointAction::Copy(sha) => {
                // 复制 sha 到剪贴板(终端支持 OSC52 时走 vendored clipboard_copy)。
                let short: String = sha.chars().take(8).collect();
                match crate::tui_core::clipboard_copy::copy_to_clipboard(&sha) {
                    Ok(lease) => {
                        state.clipboard_lease = lease;
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "📋 sha copied: {short} (full sha in clipboard)"
                        )));
                    }
                    Err(e) => state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "📋 sha copy failed ({e}): {short}"
                    ))),
                }
                return Ok(false);
            }
            crate::picker::checkpoint_overlay::CheckpointAction::Refresh => {
                refresh_checkpoint_overlay(state);
                return Ok(false);
            }
            crate::picker::checkpoint_overlay::CheckpointAction::Nop => {}
        }
    }

    // v1.x Tier 5: fork/rewind select overlay 独占键位。
    if state.fork_rewind.is_some() {
        let action = if let Some(o) = state.fork_rewind.as_mut() {
            crate::picker::fork_rewind::handle_key(o, key)
        } else {
            crate::picker::fork_rewind::ForkRewindAction::Close
        };
        match action {
            crate::picker::fork_rewind::ForkRewindAction::Close => {
                state.fork_rewind = None;
                return Ok(false);
            }
            crate::picker::fork_rewind::ForkRewindAction::Confirm => {
                // 根据模式(fork/rewind)执行不同动作。
                let overlay = state.fork_rewind.take().unwrap();
                let text = crate::picker::fork_rewind::get_selected_text(&overlay, &state.history);
                match overlay.mode {
                    crate::picker::fork_rewind::ForkRewindMode::Fork => {
                        // v1.x fork 接线:调 zhuye_rollout::index::fork_with_history
                        // 创建子会话(原样复制父 records 截至选中 turn),然后提示用
                        // --resume 切换。与 zhuye-cli session fork 语义一致,
                        // 不做进程内 thread 切换(避免重构 run_async)。
                        let parent_id = match state.session_id {
                            Some(id) => id,
                            None => {
                                state.history.push(adapter::UiHistoryItem::Error(
                                    "/fork: current session id unavailable (cannot fork).".into(),
                                ));
                                return Ok(false);
                            }
                        };
                        let up_to = crate::picker::fork_rewind::get_selected_turn_id(
                            &overlay,
                            &state.user_prompt_turns,
                        );
                        let base = zhuye_rollout::path::default_base();
                        match zhuye_rollout::index::fork_with_history(
                            &base,
                            parent_id,
                            "tui-fork",
                            up_to.as_ref(),
                        ) {
                            Ok(child_id) => {
                                let preview = text
                                    .map(|t| {
                                        let p: String = t.chars().take(50).collect();
                                        format!(" at prompt: {p}…")
                                    })
                                    .unwrap_or_default();
                                state.history.push(adapter::UiHistoryItem::Notice(format!(
                                    "/fork: forked{preview}\n  → {child_id}\n  Resume with: zhuye-cli --resume {child_id}"
                                )));
                            }
                            Err(e) => {
                                state.history.push(adapter::UiHistoryItem::Error(format!(
                                    "/fork: failed to fork session {parent_id}: {e}"
                                )));
                            }
                        }
                    }
                    crate::picker::fork_rewind::ForkRewindMode::Rewind => {
                        // rewind:回填 prompt 到 composer,发送 Op::Rewind。
                        if let Some(t) = text {
                            state.composer.clear();
                            state.composer.handle_paste(t);
                            emit_op(
                                thread,
                                event_tx,
                                zhuye_protocol::Op::Rewind { to_turn_id: None },
                            );
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/rewind: loaded prompt — edit and Enter to re-send.".into(),
                            ));
                        } else {
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/rewind: selected prompt not found.".into(),
                            ));
                        }
                    }
                }
                return Ok(false);
            }
            crate::picker::fork_rewind::ForkRewindAction::Nop => {}
        }
    }

    // v1.x Tier 5: copy history select overlay 独占键位。
    if state.copy_history.is_some() {
        let action = if let Some(o) = state.copy_history.as_mut() {
            crate::picker::copy_history::handle_key(o, key)
        } else {
            crate::picker::copy_history::CopyHistoryAction::Close
        };
        match action {
            crate::picker::copy_history::CopyHistoryAction::Close => {
                state.copy_history = None;
                return Ok(false);
            }
            crate::picker::copy_history::CopyHistoryAction::Copy => {
                let overlay = state.copy_history.take().unwrap();
                let text = overlay
                    .entries
                    .get(overlay.selected)
                    .cloned()
                    .unwrap_or_default();
                let selected_n = overlay.selected + 1;
                let total = overlay.entries.len();
                match crate::tui_core::clipboard_copy::copy_to_clipboard(&text) {
                    Ok(lease) => {
                        state.clipboard_lease = lease;
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/copy: copied reply {selected_n}/{total} ({} chars) to clipboard.",
                            text.chars().count()
                        )));
                    }
                    Err(e) => {
                        state
                            .history
                            .push(adapter::UiHistoryItem::Notice(format!("/copy failed: {e}")));
                    }
                }
                return Ok(false);
            }
            crate::picker::copy_history::CopyHistoryAction::Nop => {}
        }
    }

    // v1.x Tier 5: skills hub overlay 独占键位。
    if state.skills_hub.is_some() {
        let action = if let Some(o) = state.skills_hub.as_mut() {
            crate::picker::skills_hub::handle_key(o, key)
        } else {
            crate::picker::skills_hub::SkillsHubAction::Close
        };
        match action {
            crate::picker::skills_hub::SkillsHubAction::Close => {
                state.skills_hub = None;
                return Ok(false);
            }
            crate::picker::skills_hub::SkillsHubAction::Nop => {}
        }
    }

    // v1.x Tier 4.5: image picker overlay 独占键位。
    if state.image_picker.is_some() {
        let action = if let Some(o) = state.image_picker.as_mut() {
            crate::picker::image_picker::handle_key(o, key)
        } else {
            crate::picker::image_picker::ImagePickerAction::Close
        };
        match action {
            crate::picker::image_picker::ImagePickerAction::Close => {
                state.image_picker = None;
                return Ok(false);
            }
            crate::picker::image_picker::ImagePickerAction::Attach(path) => {
                state.image_picker = None;
                // 走 composer 的真实图片附件路径(与用户直接粘贴图片同一条路),
                // 提交时经 Submission::user_input_items 进模型上下文。
                // 此前这里只是往 composer 插一段 `@<path>` 文本 —— 模型看到的
                // 是字面量路径而不是图片,附件等于被静默丢掉。
                if state.composer.attach_image_path(path.clone()) {
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "🖼  attached: {} (submitted with your next message)",
                        path.display()
                    )));
                } else {
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "🖼  cannot attach {}: not a readable image file",
                        path.display()
                    )));
                }
                return Ok(false);
            }
            crate::picker::image_picker::ImagePickerAction::Nop => {}
        }
    }

    // v1.x Tier 4.5: keymap picker overlay 独占键位(只展示,rebind 未实现)。
    if state.keymap_picker.is_some() {
        let action = if let Some(o) = state.keymap_picker.as_mut() {
            crate::picker::keymap_picker::handle_key(o, key)
        } else {
            crate::picker::keymap_picker::KeymapPickerAction::Close
        };
        match action {
            crate::picker::keymap_picker::KeymapPickerAction::Close => {
                state.keymap_picker = None;
                return Ok(false);
            }
            crate::picker::keymap_picker::KeymapPickerAction::Nop => {}
        }
    }

    // v1.x Tier 4.5: statusline picker overlay 独占键位(Tab 切段 / Enter toggle)。
    if state.statusline_picker.is_some() {
        let action = if let Some(o) = state.statusline_picker.as_mut() {
            crate::picker::statusline_picker::handle_key(o, key)
        } else {
            crate::picker::statusline_picker::StatuslinePickerAction::Close
        };
        match action {
            crate::picker::statusline_picker::StatuslinePickerAction::Close => {
                state.statusline_picker = None;
                return Ok(false);
            }
            crate::picker::statusline_picker::StatuslinePickerAction::Nop => {}
        }
    }

    // v1.x Tier 4.5: theme picker overlay 独占键位(Enter 应用当前选择)。
    if state.theme_picker.is_some() {
        let action = if let Some(o) = state.theme_picker.as_mut() {
            crate::picker::theme_picker::handle_key(o, key)
        } else {
            crate::picker::theme_picker::ThemePickerAction::Close
        };
        match action {
            crate::picker::theme_picker::ThemePickerAction::Close => {
                state.theme_picker = None;
                return Ok(false);
            }
            crate::picker::theme_picker::ThemePickerAction::Apply => {
                let theme_id = state
                    .theme_picker
                    .as_ref()
                    .and_then(|p| p.themes.get(p.selected))
                    .map(|t| t.id.clone());
                state.theme_picker = None;
                if let Some(id) = theme_id {
                    // 真正切换:调色板落到 state,下一帧的 statusline / metrics
                    // 就用新角色重绘。此前这里只打印 "display only"。
                    state.palette = crate::theme::resolve(&id);
                    // 持久化,重启后仍是这个主题。写失败只 warn —— 不影响本次切换。
                    if let Err(e) = crate::theme::persist(&id) {
                        tracing::warn!(error = %e, theme = %id, "主题持久化失败");
                    }
                    let note = if crate::theme::no_color_env() {
                        format!(
                            "/theme: '{id}' selected, but NO_COLOR is set — rendering without color."
                        )
                    } else {
                        format!("/theme: switched to '{id}'.")
                    };
                    state.history.push(adapter::UiHistoryItem::Notice(note));
                    // HUD 两行由主循环每帧重算(见 run_async 的 status_line /
                    // metrics_line 赋值),所以改 palette 即下一帧生效,无需手动刷新。
                }
                return Ok(false);
            }
            crate::picker::theme_picker::ThemePickerAction::Nop => {}
        }
    }

    match state.composer.input(key) {
        ComposerAction::Submitted(text) => {
            // v1.x:ask_user 等待中 → 本条提交是回答,不再作为普通 user
            // input(空文本 = 取消,协议语义;正常不会发生 —— 空提交不触发
            // Submitted)。
            if let Some(pending) = state.pending_ask_user.take() {
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::AskUserInputResponse {
                        id: pending.request_id,
                        text: text.clone(),
                    },
                );
                state
                    .history
                    .push(adapter::UiHistoryItem::User(format!("(回答) {text}")));
                return Ok(false);
            }
            if text.is_empty() {
                return Ok(false);
            }
            // 多模态提交:composer 里有图片附件时走 user_input_items,
            // 否则图片只是 composer 里的占位符,永远不会进模型上下文。
            let images = state.composer.attached_image_paths();
            if !images.is_empty() && !text.starts_with('/') {
                let mut items = vec![zhuye_protocol::UserInputItem::Text { text: text.clone() }];
                for p in &images {
                    items.push(zhuye_protocol::UserInputItem::LocalImage { path: p.clone() });
                }
                let names: Vec<String> = images
                    .iter()
                    .map(|p| {
                        p.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| p.display().to_string())
                    })
                    .collect();
                state.history.push(adapter::UiHistoryItem::User(format!(
                    "{text}  [🖼 {}]",
                    names.join(", ")
                )));
                let thread = Arc::clone(thread);
                let tx = event_tx.clone();
                tokio::spawn(async move {
                    let sub = zhuye_protocol::Submission::user_input_items(items);
                    let mut handle = thread.submit(sub).await;
                    while let Some(protocol_event) = handle.next().await {
                        if let Some(ui_event) = conversion::convert_event(protocol_event) {
                            if tx.send(ui_event).is_err() {
                                break;
                            }
                        }
                    }
                });
                return Ok(false);
            }
            match history_render::dispatch_slash(&text) {
                SlashOutcome::Exit => return Ok(true),
                SlashOutcome::Help => {
                    let lines: Vec<Line<'static>> = history_render::help_lines();
                    state.transcript = Some(TranscriptPager::new(lines));
                    return Ok(false);
                }
                SlashOutcome::ConfirmClear => {
                    // 二次确认:显示确认提示,等待 y/n 输入。
                    state.pending_clear_confirm = true;
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "⚠ Clear scrollback? This will erase all conversation history. [Y]es / [N]o".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Clear => {
                    // 真正执行清除(由 y 键触发)。
                    state.history.clear();
                    *history_tail = 0;
                    guard
                        .terminal()
                        .clear_scrollback_and_visible_screen_ansi()?;
                    state
                        .history
                        .push(adapter::UiHistoryItem::Notice("Scrollback cleared.".into()));
                    return Ok(false);
                }
                SlashOutcome::OpenDiff => {
                    open_diff_overlay(state);
                    return Ok(false);
                }
                SlashOutcome::OpenTasks => {
                    open_tasks_overlay(state);
                    return Ok(false);
                }
                SlashOutcome::ToggleSplit { on } => {
                    // F49:并行分屏视图。**快照分屏**(按需刷新,非实时双流):
                    // 每次开启都取当前 split_feeds 注册表重新快照。
                    if on == Some(false) {
                        if state.split_view_active {
                            state.transcript = None;
                            state.split_view_active = false;
                            guard.leave_alt_screen()?;
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/split: split view closed.".into(),
                            ));
                        } else {
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/split: no split view open.".into(),
                            ));
                        }
                        return Ok(false);
                    }
                    open_split_overlay(state);
                    return Ok(false);
                }
                SlashOutcome::ToggleVim { .. } => {
                    // 真正翻转:由 ComposerInput.toggle_vim_enabled() 完成,
                    // 并把新状态写回 state.vim_enabled(状态行回显用)。
                    let now_enabled = state.composer.toggle_vim_enabled();
                    state.vim_enabled = now_enabled;
                    let msg = if now_enabled {
                        "Vim mode enabled — composer now in NORMAL. Press i to enter INSERT."
                    } else {
                        "Vim mode disabled — composer back to standard editing."
                    };
                    state
                        .history
                        .push(adapter::UiHistoryItem::Notice(msg.into()));
                    return Ok(false);
                }
                SlashOutcome::Retry => {
                    // 重发上一条用户提示词。引擎有自己的重试(流式错误带
                    // "will retry"),但硬失败(配额耗尽 / 认证失效 / 5xx 终结)
                    // 之后用户此前没有任何重试入口 —— 只能把提示词重新敲一遍。
                    let Some(last) = state.history.iter().rev().find_map(|item| match item {
                        adapter::UiHistoryItem::User(t) => Some(t.clone()),
                        _ => None,
                    }) else {
                        state.history.push(adapter::UiHistoryItem::Notice(
                            "/retry: no previous user prompt to retry.".into(),
                        ));
                        return Ok(false);
                    };
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "↻ retrying last prompt…".into(),
                    ));
                    state
                        .history
                        .push(adapter::UiHistoryItem::User(last.clone()));
                    let thread = Arc::clone(thread);
                    let tx = event_tx.clone();
                    let plugin_runtime = state.plugin_runtime.clone();
                    tokio::spawn(async move {
                        let sub = expand_plugin_submission(&plugin_runtime, last).await;
                        let mut handle = thread.submit(sub).await;
                        while let Some(protocol_event) = handle.next().await {
                            if let Some(ui_event) = conversion::convert_event(protocol_event) {
                                if tx.send(ui_event).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                    return Ok(false);
                }
                SlashOutcome::Compact { instructions } => {
                    submit_compact(state, thread, event_tx, instructions);
                    return Ok(false);
                }
                SlashOutcome::ListModels => {
                    // v1.5:`/model` 无参 → 列出 provider 的真实模型清单。
                    // 拉清单是网络 IO,放后台任务,结果经事件回流成 Notice。
                    spawn_model_catalog_listing(state, event_tx);
                    return Ok(false);
                }
                SlashOutcome::ShowCost => {
                    // /cost 显示本次会话累计调用成本。
                    if let Some(cost) = state.context_usage.total_cost_usd {
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/cost: Session cost — ${:.4} USD",
                            cost
                        )));
                    } else {
                        state.history.push(adapter::UiHistoryItem::Notice(
                            "/cost: No cost data available for this session.".into(),
                        ));
                    }
                    return Ok(false);
                }
                SlashOutcome::ShowUsage => {
                    // /usage 显示 token 用量信息。
                    let input = state.context_usage.last_input_tokens.unwrap_or(0);
                    let cached = state.context_usage.last_cached_tokens.unwrap_or(0);
                    let window = state
                        .context_usage
                        .window_size
                        .map(|w| format!(" / window: {} tokens", w))
                        .unwrap_or_default();
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "/usage: input: {} tokens, cached: {} tokens{}",
                        input, cached, window
                    )));
                    return Ok(false);
                }
                SlashOutcome::Handled { notice } => {
                    if let Some(n) = notice {
                        state.history.push(adapter::UiHistoryItem::Notice(n));
                    }
                    return Ok(false);
                }
                SlashOutcome::SetModel { model } => {
                    // M3:真切换 —— 解析/校验 spec 后 thread.config().set_model()
                    // (引擎共享 Arc<RwLock>,下一轮 model_call 即生效)。
                    // 校验失败仅提示,保持当前模型。
                    let outcome = match (state.model_registry.as_ref(), state.zhuye_config.as_ref())
                    {
                        (Some(reg), Some(cfg)) => match resolve_model_switch(reg, cfg, &model) {
                            Some(spec) => {
                                thread.config().set_model(spec.clone());
                                state.status_model = Some(spec.clone());
                                format!("/model: switched to '{spec}' (effective next turn).")
                            }
                            None => format!(
                                "/model: '{model}' not available in model registry — keeping current model."
                            ),
                        },
                        _ => "/model: runtime handles unavailable (cannot switch).".to_string(),
                    };
                    state.history.push(adapter::UiHistoryItem::Notice(outcome));
                    return Ok(false);
                }
                SlashOutcome::EnterPlan { task } => {
                    // v1.x:/plan <task> → Op::EnterPlanMode。
                    emit_op(thread, event_tx, zhuye_protocol::Op::EnterPlanMode { task });
                    return Ok(false);
                }
                SlashOutcome::ExitPlan => {
                    // v1.x:/exit-plan → Op::ExitPlanMode。
                    emit_op(thread, event_tx, zhuye_protocol::Op::ExitPlanMode);
                    return Ok(false);
                }
                SlashOutcome::SetMode { mode } => {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::SetPermissionMode { mode },
                    );
                    return Ok(false);
                }
                SlashOutcome::CycleMode => {
                    emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
                    return Ok(false);
                }
                SlashOutcome::Prompt { action } => {
                    if matches!(action, history_render::PromptSlashAction::Picker) {
                        open_prompt_picker(state, thread);
                        return Ok(false);
                    }
                    // v1.6.1:/prompt → Op::PromptCommand(submission_loop 单点
                    // 处理,不开 turn)。应答事件 PromptList/PromptSwitched 由
                    // 引擎经 per-submission 通道 + 会话扇出双路发送,而 TUI 的
                    // 会话泵(subscribe_session)已在消费 —— 因此 per-submission
                    // handle 必须立即 drop,否则同一条 Notice 会重复入列
                    // (emit_op 的排空路径与本路径二选一,这里选会话泵)。
                    use zhuye_protocol::{Op, Submission};
                    let thread = Arc::clone(thread);
                    tokio::spawn(async move {
                        let sub = Submission::with_id(
                            uuid::Uuid::new_v4().to_string(),
                            Op::PromptCommand {
                                action: action.into_protocol(),
                            },
                        );
                        drop(thread.submit(sub).await);
                    });
                    return Ok(false);
                }
                SlashOutcome::ShowStatus => {
                    push_status_notice(state, thread, event_tx);
                    return Ok(false);
                }
                // ── v1.x Tier 4: 新增 slash 命令派发 ───────────────────
                SlashOutcome::SetEffort { effort } => {
                    let mirror = effort.to_mirror();
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::SetEffort { effort: mirror },
                    );
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "/effort: reasoning effort set to {}.",
                        effort.as_str()
                    )));
                    return Ok(false);
                }
                SlashOutcome::ShowTodo => {
                    // v1.x:`/todo` → agent 当前的待办清单。
                    state
                        .history
                        .push(adapter::UiHistoryItem::Notice(format_todo_checklist(
                            thread,
                        )));
                    return Ok(false);
                }
                SlashOutcome::ShowLsp => {
                    // v1.x:`/lsp` → 语言服务诊断状态。
                    state
                        .history
                        .push(adapter::UiHistoryItem::Notice(format_lsp_diagnostics(
                            state,
                        )));
                    return Ok(false);
                }
                SlashOutcome::ShowGoal => {
                    // v1.5:`/goal` 无参 → 目标状态快照(权威读口)。
                    // 此前只回一句 usage,用户看不到「跑到第几轮 / 判定是什么 /
                    // 累计多少 token / 被什么卡住」。
                    let text = match thread.goal_snapshot() {
                        Some(gs) => crate::goal_state_view::format_goal_state(&gs),
                        None => "/goal: 当前无活跃目标。用法:/goal <objective>".to_string(),
                    };
                    state.history.push(adapter::UiHistoryItem::Notice(text));
                    return Ok(false);
                }
                SlashOutcome::EnterGoal {
                    goal,
                    verify_command,
                    token_budget,
                } => {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::EnterGoalMode {
                            goal,
                            verify_command,
                            token_budget,
                        },
                    );
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/goal: Goal mode entered.".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::ExitGoal => {
                    emit_op(thread, event_tx, zhuye_protocol::Op::ExitGoalMode);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/goal: Goal mode cleared.".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Loop {
                    interval_secs,
                    command,
                } => {
                    // 本地调度:不向 agent 发请求,只是把 loop 状态塞到 state,
                    // 由 tui/mod.rs 的事件循环每 tick 推进。
                    if interval_secs == 0 {
                        if let Some(prev) = state.loop_state.take() {
                            state.history.push(adapter::UiHistoryItem::Notice(format!(
                                "/loop: stopped (was: {} every {}s)",
                                prev.command, prev.interval_secs
                            )));
                        } else {
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/loop: no active loop to stop".into(),
                            ));
                        }
                    } else if let Some(prev) = state.loop_state.replace(LoopState {
                        interval_secs,
                        command: command.clone(),
                        next_fire: std::time::Instant::now()
                            + std::time::Duration::from_secs(interval_secs),
                    }) {
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/loop: replaced previous ({} every {}s) with new ({} every {}s)",
                            prev.command, prev.interval_secs, command, interval_secs
                        )));
                    } else {
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/loop: started — running `{}` every {}s. /loop stop to cancel.",
                            command, interval_secs
                        )));
                    }
                    return Ok(false);
                }
                SlashOutcome::Review { instructions } => {
                    let prompt = instructions.unwrap_or_else(|| {
                        "Please review my current changes and find issues.".to_string()
                    });
                    state
                        .history
                        .push(adapter::UiHistoryItem::User(prompt.clone()));
                    // fire-and-forget (同 emit_op): TUI 退出时 event_tx 被 drop，
                    // 任务通过 tx.send().is_err() 自然退出。
                    let thread = Arc::clone(thread);
                    let tx = event_tx.clone();
                    tokio::spawn(async move {
                        let sub = Submission::user_input(prompt);
                        let mut handle = thread.submit(sub).await;
                        while let Some(protocol_event) = handle.next().await {
                            if let Some(ui_event) = conversion::convert_event(protocol_event) {
                                if tx.send(ui_event).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                    return Ok(false);
                }
                SlashOutcome::Init => {
                    let prompt = "Create an AGENTS.md file with project instructions for ZhuYe.";
                    state
                        .history
                        .push(adapter::UiHistoryItem::User(prompt.to_string()));
                    let thread = Arc::clone(thread);
                    let tx = event_tx.clone();
                    tokio::spawn(async move {
                        let sub = Submission::user_input(prompt.to_string());
                        let mut handle = thread.submit(sub).await;
                        while let Some(protocol_event) = handle.next().await {
                            if let Some(ui_event) = conversion::convert_event(protocol_event) {
                                if tx.send(ui_event).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                    return Ok(false);
                }
                SlashOutcome::NewSession => {
                    // v1.x Tier 4.5:打开 session_overlay(alt-screen,复用 TasksPager 渲染)。
                    // 真实 new 流程走 Ops.SessionConfigured → 状态清理;这里只打开 picker。
                    open_session_overlay(state);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/new: Open session overlay (use Ctrl+C to cancel).".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Archive => {
                    // M2:归档当前会话 —— rollout 现有格式无独立归档存储,以
                    // `[archived] ` 前缀重命名实现(可逆、诚实)。y/n 确认后
                    // 主循环退出时执行(recorder 已停写才动文件)。
                    state.pending_archive_confirm = true;
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "Archive current session? Renames it with '[archived]' prefix, then exits. (y/n)"
                            .into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Delete => {
                    // M2:删除当前会话全部落盘文件(JSONL + 轮转副本 + 名字
                    // 文件),不可逆。y/n 确认后主循环退出时执行。
                    state.pending_delete_confirm = true;
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "Permanently delete current session files and exit? This cannot be undone. (y/n)"
                            .into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Resume { id } => {
                    // M2:session overlay 列真实会话(rollout 索引)。进程内
                    // 热切换线程暂不支持,恢复走启动参数(--resume <id> / -c),
                    // CLI 参数已接线,闭环成立。
                    seed_session_entries(state);
                    if let Some(target_id) = id.as_deref() {
                        // 选中和给定 id 匹配的 session(若有)。
                        if state.session_entries.iter().any(|s| s.id == target_id) {
                            state.history.push(adapter::UiHistoryItem::Notice(format!(
                                "↩ To resume '{target_id}': exit and run `zhuye-cli --resume {target_id}` (or `-c` for the latest session)."
                            )));
                        } else {
                            state.history.push(adapter::UiHistoryItem::Notice(format!(
                                "/resume: session '{target_id}' not found in rollout index (overlay opened)."
                            )));
                        }
                    } else {
                        state.history.push(adapter::UiHistoryItem::Notice(
                            "/resume: listing sessions. Pick one, then exit and `zhuye-cli --resume <id>`."
                                .into(),
                        ));
                    }
                    open_session_overlay(state);
                    return Ok(false);
                }
                SlashOutcome::Fork { name } => {
                    // v1.x Tier 5: `/fork`(无参数) → fork select overlay(从历史选 fork 点)
                    // `/fork <name>` → session overlay(保留旧行为)
                    if let Some(n) = name {
                        seed_session_entries(state);
                        open_session_overlay(state);
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/fork: Open session overlay. Fork as '{n}' (apply pending)."
                        )));
                    } else {
                        open_fork_select(state);
                    }
                    return Ok(false);
                }
                SlashOutcome::Rename { name } => {
                    // v1.x fork 接线:`/rename <name>` 接通 zhuye_rollout rename_session,
                    // 直接重命名当前 session(不再 apply pending)。无 name 时打开 overlay。
                    if let Some(n) = name {
                        match state.session_id {
                            Some(tid) => {
                                let base = zhuye_rollout::path::default_base();
                                match zhuye_rollout::index::rename_session(&base, tid, &n) {
                                    Ok(()) => state.history.push(adapter::UiHistoryItem::Notice(
                                        format!("/rename: renamed current session → '{n}'."),
                                    )),
                                    Err(e) => state.history.push(adapter::UiHistoryItem::Error(
                                        format!("/rename: failed: {e}"),
                                    )),
                                }
                            }
                            None => state.history.push(adapter::UiHistoryItem::Error(
                                "/rename: current session id unavailable.".into(),
                            )),
                        }
                        return Ok(false);
                    }
                    seed_session_entries(state);
                    open_session_overlay(state);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/rename: Open session overlay.".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Mention { path } => {
                    let text = match path {
                        Some(p) => format!("@{p} "),
                        None => "@".to_string(),
                    };
                    state.composer.handle_paste(text);
                    return Ok(false);
                }
                SlashOutcome::Copy { n } => {
                    copy_reply_n(n, state);
                    return Ok(false);
                }
                SlashOutcome::ToggleRaw { on } => {
                    let now = on.unwrap_or(!state.raw_output);
                    state.raw_output = now;
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "Raw output mode: {}",
                        if now { "ON" } else { "OFF" }
                    )));
                    return Ok(false);
                }
                SlashOutcome::ToggleThink => {
                    let now = !state.show_thinking;
                    state.show_thinking = now;
                    state.history.push(adapter::UiHistoryItem::Notice(format!(
                        "Thinking blocks: {}",
                        if now { "shown" } else { "hidden" }
                    )));
                    return Ok(false);
                }
                SlashOutcome::Theme { arg } => {
                    // v1.x Tier 4.5:`/theme` 或 `/theme picker` → 打开 theme picker overlay。
                    // `/theme ls` → 列出主题;`/theme <name>` → 打开 picker 并高亮该主题。
                    match arg.as_deref() {
                        None | Some("picker") => {
                            open_theme_picker(state);
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/theme: Open theme picker (Esc to close).".into(),
                            ));
                        }
                        Some("ls") => {
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/theme: Available themes: dark, light, no-color (open picker for selection)."
                                    .into(),
                            ));
                            open_theme_picker(state);
                        }
                        Some(name) => {
                            open_theme_picker(state);
                            // 把 picker.selected 对齐到匹配的主题。
                            if let Some(picker) = state.theme_picker.as_mut() {
                                if let Some(idx) = picker.themes.iter().position(|t| t.id == name) {
                                    picker.selected = idx;
                                }
                            }
                            state.history.push(adapter::UiHistoryItem::Notice(format!(
                                "/theme: Highlighted '{name}' in picker."
                            )));
                        }
                    }
                    return Ok(false);
                }
                SlashOutcome::OpenImagePicker { arg } => {
                    // v1.x Tier 4.5:`/image` 打开 picker;`/image ls` 列出 cwd 下的图片。
                    open_image_picker(state);
                    if let Some(a) = arg {
                        state.history.push(adapter::UiHistoryItem::Notice(format!(
                            "/image: Picker opened (arg: {a})."
                        )));
                    } else {
                        state.history.push(adapter::UiHistoryItem::Notice(
                            "/image: Picker opened (Esc to close, ↑↓ to navigate, Enter to attach)."
                                .into(),
                        ));
                    }
                    return Ok(false);
                }
                SlashOutcome::OpenKeymapPicker { arg: _ } => {
                    // v1.x Tier 4.5:`/keymap` 打开 keymap picker overlay。
                    open_keymap_picker(state);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/keymap: Picker opened (Esc to close).".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::OpenStatuslinePicker { arg: _ } => {
                    // v1.x Tier 4.5:`/statusline` 打开 statusline picker overlay。
                    open_statusline_picker(state);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/statusline: Picker opened (Esc to close, Tab section, Enter toggle)."
                            .into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::OpenCheckpoint => {
                    // v1.x `/checkpoint` 打开 checkpoint overlay。
                    open_checkpoint_overlay(state);
                    state.history.push(adapter::UiHistoryItem::Notice(
                        "/checkpoint: Overlay opened (Esc/q to close, c create, r rewind).".into(),
                    ));
                    return Ok(false);
                }
                SlashOutcome::Personality { arg } => {
                    // F49:/personality 接通引擎 prompt 层(Op::PromptCommand)。
                    // - 无参 → List:引擎回 PromptList(可用层 + 当前模型生效层),
                    //   经会话泵/conversion 渲染成 Notice(与 /prompt list 同款)。
                    // - 带参 → Switch { layer: "personality-<name>" }:映射到
                    //   `.zhuye/prompts/personality-<name>.md` 层文件名。
                    //   应答事件经 per-submission 通道 + 会话扇出双路发送,这里
                    //   与 SlashOutcome::Prompt 一致立即 drop handle,交给会话泵
                    //   渲染,避免同一条 Notice 重复入列。
                    //
                    // 诚实边界:引擎当前把 Switch 的 layer 槽位当全量重扫用
                    // (聚焦切换是预留槽位,尚未实现),应答 PromptSwitched 会
                    // 回显 action 名并带最新生效层。真正聚焦还需引擎侧支持,
                    // 此处如实提示,不伪造"已切换"。
                    use zhuye_protocol::{Op, Submission};
                    let action = match arg.as_deref() {
                        None => zhuye_protocol::PromptAction::List,
                        Some(name) => zhuye_protocol::PromptAction::Switch {
                            layer: Some(personality_layer_name(name)),
                        },
                    };
                    let thread = Arc::clone(thread);
                    tokio::spawn(async move {
                        let sub = Submission::with_id(
                            uuid::Uuid::new_v4().to_string(),
                            Op::PromptCommand { action },
                        );
                        drop(thread.submit(sub).await);
                    });
                    let msg = match arg.as_deref() {
                        None => "/personality: querying prompt layers — available + active layers follow as a notice.".to_string(),
                        Some(name) => format!(
                            "/personality: requested layer '{}' — engine rescanned the prompt library; the layer focuses only once the engine honors the switch slot (see /prompt list for available + active layers).",
                            personality_layer_name(name)
                        ),
                    };
                    state.history.push(adapter::UiHistoryItem::Notice(msg));
                    return Ok(false);
                }
                SlashOutcome::ShowVersion => {
                    show_version(state);
                    return Ok(false);
                }
                SlashOutcome::RunDoctor => {
                    run_doctor(state);
                    return Ok(false);
                }
                SlashOutcome::ShowHistory { n } => {
                    show_input_history(state, n.unwrap_or(10));
                    return Ok(false);
                }
                SlashOutcome::ShowFiles => {
                    show_git_files(state);
                    return Ok(false);
                }
                SlashOutcome::Branch { arg } => {
                    show_branch(state, arg.as_deref());
                    return Ok(false);
                }
                SlashOutcome::Skills { arg } => {
                    match arg.as_deref() {
                        None | Some("ls") | Some("hub") => {
                            state.skills_hub = Some(crate::picker::skills_hub::populate());
                            state.history.push(adapter::UiHistoryItem::Notice(
                                "/skills: Open skills hub (j/k navigate, Esc close).".into(),
                            ));
                        }
                        Some(other) => {
                            state.history.push(adapter::UiHistoryItem::Notice(format!(
                                "/skills: subcommand '{other}' not supported (try /skills ls)."
                            )));
                        }
                    }
                    return Ok(false);
                }
                SlashOutcome::ToggleIde => {
                    // F49:/ide → IDE/LSP 集成状态快照(诚实版)。
                    //
                    // 引擎侧没有「运行时启停 LSP」的 Op:server 由 `[lsp_servers]`
                    // 配置在启动期拉起,生命周期事件(lsp_server_started/failed)
                    // 经 conversion 实时进对话流,诊断缓存在
                    // state.lsp_diagnostics(DiagnosticRegistry)。因此本命令只
                    // 显示快照 + 指引,不伪造开关 —— 切换只能改配置后重启。
                    let snapshot = format_ide_snapshot(state);
                    state.history.push(adapter::UiHistoryItem::Notice(snapshot));
                    return Ok(false);
                }
                SlashOutcome::OpenRewindSelect => {
                    // v1.x `/rewind` 打开 rewind select overlay。
                    open_rewind_select(state);
                    return Ok(false);
                }
                SlashOutcome::OpenTraces => {
                    let lines = crate::picker::traces_overlay::load_recent_traces();
                    state.transcript = Some(TranscriptPager::new(lines));
                    return Ok(false);
                }
                SlashOutcome::OpenPlugin => {
                    open_plugin_overlay(state);
                    return Ok(false);
                }
                SlashOutcome::OpenMcp => {
                    // 从真实连接态快照渲染,不再显示硬编码的假服务器列表。
                    let lines = crate::picker::mcp_overlay::load_mcp_status(&state.mcp_servers);
                    state.transcript = Some(TranscriptPager::new(lines));
                    return Ok(false);
                }
                SlashOutcome::SubmitAsUser(text) => {
                    state
                        .history
                        .push(adapter::UiHistoryItem::User(text.clone()));
                    let thread = Arc::clone(thread);
                    let tx = event_tx.clone();
                    let plugin_runtime = state.plugin_runtime.clone();
                    tokio::spawn(async move {
                        // 插件命令展开(对齐 headless serve 的提交语义):
                        // scrollback 已显示用户敲的原文,提交前替换为展开正文。
                        let sub = expand_plugin_submission(&plugin_runtime, text).await;
                        let mut handle = thread.submit(sub).await;
                        while let Some(protocol_event) = handle.next().await {
                            if let Some(ui_event) = conversion::convert_event(protocol_event) {
                                if tx.send(ui_event).is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
            }
            Ok(false)
        }
        // v1.x Tier 2: composer 弹出的 slash 命令（用户在 / 弹窗选中或输入后按 Enter）。
        // 不经过文本提交路径,直接映射到 emit_op / 本地动作。
        ComposerAction::Command(cmd) => {
            let should_exit =
                dispatch_slash_command(cmd, state, thread, event_tx, history_tail, guard);
            Ok(should_exit)
        }
        ComposerAction::CommandWithArgs(cmd, args) => {
            dispatch_slash_command_with_args(cmd, args, state, thread, event_tx, history_tail);
            Ok(false)
        }
        ComposerAction::None => Ok(false),
    }
}

/// 计算 live 区要渲染的行与高度。
///
/// 流式接线后，**已换行结束的行**会逐条流进 scrollback（见 `apply_event` 的
/// `drain_committed_to_lines`），live 区只显示**尚未提交**的部分：
///
/// - `state.live` 中最后一个 `\n` 之后的「正在输入的未完成行」。
/// - 若流式控制器因表格 holdback 仍保留若干稳定行（`has_live_tail()`），也一并
///   经 `tail_display_lines` 显示，避免进行中的表格被吞掉。
///
/// 这样 live 区与 scrollback 内容不重复，且始终能看到正在打字的当前行；回合结束
/// （`TurnCompleted` 把剩余全部提交）后 live 自然清空。
///
/// 返回 `(lines, height)`：`lines` 为最终要绘制的行（已含 `○ ` 流式标记），`height`
/// 是按当前宽度折行后的行数（供视口布局）。
fn compute_live_region(state: &mut UiState, width: u16) -> (Vec<Line<'static>>, u16) {
    // reasoning 流式：live 区实时显示累积中的思考（与 agent 文字流式对称）。
    // 思考期间通常还没有 agent 文字，所以优先级最高。整段落定时由 adapter 的
    // flush_thinking 写进 scrollback，live 区随之清空。
    if !state.live_thinking.is_empty() {
        let cell = crate::history_render::cells::thinking_cell(state.live_thinking.clone());
        let lines = cell.display_lines(width);
        let h = lines_height(&lines, width);
        return (lines, h);
    }

    // 表格 holdback 的稳定行（罕见）：优先用引擎 tail。
    if let Some(stream) = state.stream.as_mut()
        && stream.has_live_tail()
    {
        let tail = stream.tail_display_lines(state.last_stream_width);
        if !tail.is_empty() {
            // tail 已含 `• ` 前缀，直接返回（不再加 `○ `）。
            let h = lines_height(&tail, width);
            return (tail, h);
        }
    }

    // 一般路径：显示 `state.live` 中尚未提交进 scrollback 的部分。
    // `committed_live_len` 由 adapter 在每次 drain 后推进（已换行的前缀已流进滚屏）。
    // 先对原文切片（committed_live_len 按 live 原文计），再 sanitize，保证下标口径一致。
    // 直接赋值 `state.live`（无流式增量）的场景下 committed_live_len==0，整段都显示。
    if !state.live.is_empty() {
        let bound = state.committed_live_len.min(state.live.len());
        let uncommitted_raw = &state.live[bound..];
        let display = history_render::sanitize_agent_display_text(uncommitted_raw);
        let display = display.trim_end_matches('\n');
        if !display.is_empty() {
            let mut live_text = render_markdown_text(display);
            let streaming_marker =
                Line::from(Span::styled("○ ", Style::default().fg(Color::DarkGray)));
            if let Some(first) = live_text.lines.first_mut() {
                let mut spans = Vec::with_capacity(first.spans.len() + 1);
                spans.push(streaming_marker.spans[0].clone());
                spans.append(&mut first.spans);
                first.spans = spans;
            } else {
                live_text.lines.push(streaming_marker);
            }
            let h = lines_height(&live_text.lines.to_vec(), width);
            return (live_text.lines, h);
        }
    }

    // v1.5:工具参数流式预览 —— 模型仍在生成 tool_use 参数时,live 区
    // 渐进显示「正在对什么动手 / 正文写到哪」。此前这段是黑盒等待
    // (`ToolCallBegin` 的 args 恒为 null),用户只能干等。
    // 最多显示 3 个并行工具,首行带工具名标记,dim 样式(与工具输出 tail 同款)。
    if !state.tool_args.is_empty() {
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines: Vec<Line<'static>> = Vec::new();
        for s in state.tool_args.iter().take(3) {
            if let Some(primary) = crate::tool_args::format_primary(&s.tool, &s.preview.primary) {
                lines.push(Line::from(Span::styled(primary, dim)));
            }
            if let Some(body) =
                crate::tool_args::format_body(s.preview.body_len, &s.preview.body_tail)
            {
                lines.push(Line::from(Span::styled(body, dim)));
            }
        }
        if !lines.is_empty() {
            let h = lines_height(&lines, width);
            return (lines, h);
        }
    }

    // M4:工具输出流式 tail —— agent 文字无未提交内容时,live 区显示
    // 正在运行工具的输出尾部(bash / web_fetch 长输出逐段上屏,而非
    // 结束后一次性出现)。最多 10 行,dim 样式,首行带工具名标记。
    if let Some(tl) = &state.tool_live {
        let tail = tl.tail.trim_end_matches('\n');
        if !tail.is_empty() {
            let owned: Vec<&str> = tail.lines().collect();
            let skip = owned.len().saturating_sub(10);
            let dim = Style::default().fg(Color::DarkGray);
            let mut lines: Vec<Line<'static>> = Vec::with_capacity(owned.len() - skip);
            for (i, l) in owned.iter().enumerate().skip(skip) {
                let mut safe_line = crate::ansi_escape::ansi_escape_line(l);
                for span in &mut safe_line.spans {
                    span.style = span.style.fg(Color::DarkGray);
                }
                if i == skip {
                    let mut spans = vec![Span::styled(format!("⚒ {} ▷ ", tl.tool), dim)];
                    spans.extend(safe_line.spans);
                    lines.push(Line::from(spans));
                } else {
                    lines.push(safe_line);
                }
            }
            let h = lines_height(&lines, width);
            return (lines, h);
        }
    }

    (Vec::new(), 0)
}

/// 按 `width` 折行估算一组行占用的屏幕行数（与 `live_region_height` 同口径）。
fn lines_height(lines: &[Line<'_>], width: u16) -> u16 {
    let wrap_w = usize::from(width.max(1));
    let mut rows: u16 = 0;
    for line in lines {
        let w = line.width().max(1);
        let line_rows = w.div_ceil(wrap_w);
        rows = rows.saturating_add(u16::try_from(line_rows).unwrap_or(u16::MAX).max(1));
    }
    rows.max(if lines.is_empty() { 0 } else { 1 })
}

fn draw(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    // live_h 由调用方按行宽折行后算好传入；draw 不再二次按逻辑行数算，
    // 避免 live 折行后占用的 viewport 空间与 layout 分配的口径不一致，
    // 导致 live 区底部留白、composer 被推离底部。
    let area = frame.area();
    let width = area.width;

    let composer_h = state.composer.desired_height(width);
    // 两种审批条高度:approval_block 带边框需 5 行(3 行内容 + 上下边框),
    // plan_approval_prompt 无边框 3 行。二者互斥(plan 审批时 pending 为 None)。
    // 高度随内容变:Edit / Write 审批带 diff 预览,硬编码 5 会把预览裁掉。
    let approval_h: u16 = state
        .pending_approval
        .as_ref()
        .map(adapter::approval_block_height)
        .unwrap_or(0);
    let plan_approval_h: u16 = if state.plan_approval.is_some() {
        3 // plan_approval_prompt: 标题 + 来源 + 按键 = 3 行(无边框)
    } else {
        0
    };
    // v1.x:问题面板(ask_user_question,带边框,高度随当前题选项数)与
    // 自由文本询问条(ask_user,无边框 2 行)。
    let question_h: u16 = state
        .pending_question
        .as_ref()
        .map(adapter::question_panel_height)
        .unwrap_or(0);
    let ask_user_h: u16 = if state.pending_ask_user.is_some() {
        adapter::ask_user_bar_height()
    } else {
        0
    };
    // HUD 行数(窄屏防御):按「屏幕总高度」判定,不是视口高度
    // (视口高度 = desired,通常很小,用它判定会让 hud_height 永远返回 0)。
    let status_h: u16 = history_render::statusline::hud_height(screen_height);

    // 布局顺序:live 流式区 → 审批提示区 → 问题面板区 → ask_user 条 →
    // composer → HUD。提示条紧贴 composer 上方,既不会被 scrollback 淹没,
    // 也不遮挡正文。
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(live_h),
            Constraint::Length(plan_approval_h),
            Constraint::Length(approval_h),
            Constraint::Length(question_h),
            Constraint::Length(ask_user_h),
            Constraint::Length(composer_h),
            Constraint::Length(status_h),
        ])
        .split(area);

    if !live_lines.is_empty() {
        // live 区内容由调用方预渲染:流式 tail 已含 `• ` 前缀(来自
        // StreamingAgentTailCell);整段 live 回退路径在此加 `○ ` 流式标记。
        let owned: Vec<Line<'static>> = live_lines.to_vec();
        // 启用 wrap：live_h 已按折行后行数分配空间，若不 wrap 长行会被截断，
        // 填不满 layout[0]；wrap 让长行在分配高度内真正折行填充。
        frame.render_widget_ref(
            Paragraph::new(owned).wrap(ratatui::widgets::Wrap { trim: false }),
            layout[0],
        );
    }

    // plan 审批提示优先,其次工具审批(二者不会同时出现,plan 审批时
    // pending_approval 必为 None)。问题面板 / ask_user 条独占其后两段。
    if let Some(ref plan) = state.plan_approval {
        frame.render_widget_ref(adapter::plan_approval_prompt(plan), layout[1]);
    }
    if let Some(ref pending) = state.pending_approval {
        frame.render_widget_ref(adapter::approval_block(pending), layout[2]);
    }
    if let Some(ref question) = state.pending_question {
        frame.render_widget_ref(adapter::question_block(question), layout[3]);
    }
    if let Some(ref ask) = state.pending_ask_user {
        frame.render_widget_ref(adapter::ask_user_block(ask), layout[4]);
    }

    // Composer：不再手工铺 Black 底；ChatComposer 用 user_message_style()。
    let composer_area = layout[5];
    state.composer.render_ref(composer_area, frame.buffer_mut());
    if let Some((x, y)) = state.composer.cursor_pos(composer_area) {
        frame.set_cursor_position((x, y));
    }

    // HUD:status_h==0 不画(窄屏);>=1 画 identity,>=2 追加 metrics(同一 2 行区)。
    if status_h >= 1 {
        let mut hud_lines: Vec<Line<'static>> = Vec::with_capacity(status_h as usize);
        if let Some(ref status) = state.status_line {
            hud_lines.push(status.clone());
        } else {
            hud_lines.push(Line::from(""));
        }
        if status_h >= 2 {
            if let Some(ref metrics) = state.metrics_line {
                hud_lines.push(metrics.clone());
            }
        }
        frame.render_widget_ref(Paragraph::new(hud_lines), layout[6]);
    }

    // 居中 overlay(plan 弹窗 + picker 覆盖层)由 draw / draw_fullscreen 共用。
    render_centered_overlays(frame, state, area);
}

/// 渲染居中 overlay(plan_enter_request 弹窗 + 全部 picker 覆盖层)。
///
/// 与面积相关(base 上居中),draw 与 draw_fullscreen 共用,避免两份 picker
/// 渲染逻辑重复。
fn render_centered_overlays(frame: &mut Frame<'_>, state: &mut UiState, area: Rect) {
    if let Some((selected, profiles)) = &state.prompt_picker {
        use ratatui::widgets::{Block, Borders, Clear};
        let popup = centered_rect(60, 70, area);
        let visible = usize::from(popup.height.saturating_sub(2));
        let first = (selected + 1).saturating_sub(visible);
        let labels = ["ZhuYe 默认", "智能选择", "跟随共享默认"]
            .into_iter()
            .chain(profiles.iter().map(String::as_str));
        let lines: Vec<Line<'_>> = labels
            .enumerate()
            .skip(first)
            .take(visible)
            .map(|(index, label)| {
                let marker = if index == *selected { "› " } else { "  " };
                Line::from(format!("{marker}{label}"))
            })
            .collect();
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" 提示词 · ↑/↓ 选择 · Enter 应用 · s 保存默认 · Esc 关闭 ");
        frame.render_widget_ref(Clear, popup);
        frame.render_widget_ref(Paragraph::new(lines).block(block), popup);
    }
    // v1.x Plan mode:plan_enter_request(进入 plan 模式前的权限请求)保留居中弹窗。
    // plan_approval 已改为内联提示条,不再使用模态弹窗。
    if let Some(ref req) = state.plan_enter_request {
        let modal = plan_enter_request_block(req);
        let modal_area = centered_rect(70, 55, area);
        frame.render_widget_ref(ratatui::widgets::Clear, modal_area);
        frame.render_widget_ref(modal, modal_area);
    }

    // v1.x Tier 4.5:picker overlays(都复用 plan_approval_block 的居中布局模式)。
    if state.image_picker.is_some() {
        crate::picker::image_picker::draw(frame, state, area);
    }
    if state.keymap_picker.is_some() {
        crate::picker::keymap_picker::draw(frame, state, area);
    }
    if state.statusline_picker.is_some() {
        crate::picker::statusline_picker::draw(frame, state, area);
    }
    if state.theme_picker.is_some() {
        crate::picker::theme_picker::draw(frame, state, area);
    }
    // v1.x Tier 5: checkpoint overlay 居中覆盖层。
    if let Some(overlay) = state.checkpoint_overlay.as_ref() {
        crate::picker::checkpoint_overlay::draw(overlay, frame, area);
    }
    // checkpoint rewind 确认 modal(红色警告,优先级最高)。
    if let Some(ref sha) = state.checkpoint_rewind_sha {
        crate::picker::checkpoint_overlay::draw_confirm(sha, frame, area);
    }

    // v1.x Tier 5: fork/rewind select overlay 居中覆盖层。
    if let Some(ref overlay) = state.fork_rewind {
        crate::picker::fork_rewind::draw(overlay, &state.history, frame, area);
    }

    // v1.x Tier 5: copy history overlay 居中覆盖层。
    if let Some(ref overlay) = state.copy_history {
        crate::picker::copy_history::draw(overlay, frame, area);
    }

    // v1.x Tier 5: skills hub overlay 居中覆盖层。
    if let Some(ref overlay) = state.skills_hub {
        crate::picker::skills_hub::draw(overlay, frame, area);
    }
}

/// 全屏模式渲染：整个屏幕是 ratatui buffer，history 区铺满、live/审批/composer/
/// status 贴底。
///
/// 与 `draw`（底部 inline viewport）不同，历史不从原生 scrollback 读取，而是从
/// `state.history` 一次性渲染进全屏区，滚动由 `history_scroll_offset` 控制。全屏
/// 模式无 scrollback 注入路径，因此 `StreamedAgent`/`StreamedThinking` 也在此渲染。
fn draw_fullscreen(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    let area = frame.area();
    let width = area.width;

    let composer_h = state.composer.desired_height(width);
    // 两种审批条高度：approval_block 带边框需 5 行，plan_approval_prompt 无边框 3 行。
    let approval_h: u16 = state
        .pending_approval
        .as_ref()
        .map(adapter::approval_block_height)
        .unwrap_or(0);
    let plan_approval_h: u16 = if state.plan_approval.is_some() { 3 } else { 0 };
    // 与 `draw` 对齐:问题面板 / ask_user 条在全屏模式同样必须占位渲染,
    // 否则 `--fullscreen` 下引擎阻塞在 AskUserQuestion 时用户看到的是空白,
    // 而键位仍被面板接管 —— 表现为「界面卡死但按键有反应」。
    let question_h: u16 = state
        .pending_question
        .as_ref()
        .map(adapter::question_panel_height)
        .unwrap_or(0);
    let ask_user_h: u16 = if state.pending_ask_user.is_some() {
        adapter::ask_user_bar_height()
    } else {
        0
    };
    let status_h: u16 = history_render::statusline::hud_height(screen_height);

    // 历史区吃掉所有剩余空间（Min(0)），其余区域贴底，与 draw 的底部锚定一致。
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(live_h),
            Constraint::Length(plan_approval_h),
            Constraint::Length(approval_h),
            Constraint::Length(question_h),
            Constraint::Length(ask_user_h),
            Constraint::Length(composer_h),
            Constraint::Length(status_h),
        ])
        .split(area);

    // history 区：全屏模式没有 scrollback 注入路径，Streamed 变体也完整渲染，
    // 与 inline 模式（history_item_to_lines 对流式变体早返回空）不同。
    let mut all_lines: Vec<Line<'static>> = Vec::new();
    for item in &state.history {
        all_lines.extend(history_render::fullscreen_item_to_lines(
            item, width, &state.cwd,
        ));
    }
    // 滚动：history_scroll_offset 表示距底部的行数（0 = 贴底，新消息可见）。
    // Paragraph.scroll 的 y 作用于折行后行，故总行数用折行估算（与 lines_height 同口径）。
    let wrap_total = lines_height(&all_lines, width);
    let scroll_rows = wrap_total
        .saturating_sub(layout[0].height)
        .saturating_sub(state.history_scroll_offset.min(wrap_total));
    frame.render_widget_ref(
        Paragraph::new(all_lines)
            .scroll((scroll_rows, 0))
            .wrap(ratatui::widgets::Wrap { trim: false }),
        layout[0],
    );

    // ── 下方与 draw 相同的 live / 审批 / composer / HUD 渲染 ──
    if !live_lines.is_empty() {
        let owned: Vec<Line<'static>> = live_lines.to_vec();
        frame.render_widget_ref(
            Paragraph::new(owned).wrap(ratatui::widgets::Wrap { trim: false }),
            layout[1],
        );
    }
    if let Some(ref plan) = state.plan_approval {
        frame.render_widget_ref(adapter::plan_approval_prompt(plan), layout[2]);
    }
    if let Some(ref pending) = state.pending_approval {
        frame.render_widget_ref(adapter::approval_block(pending), layout[3]);
    }
    if let Some(ref question) = state.pending_question {
        frame.render_widget_ref(adapter::question_block(question), layout[4]);
    }
    if let Some(ref ask) = state.pending_ask_user {
        frame.render_widget_ref(adapter::ask_user_block(ask), layout[5]);
    }
    let composer_area = layout[6];
    state.composer.render_ref(composer_area, frame.buffer_mut());
    if let Some((x, y)) = state.composer.cursor_pos(composer_area) {
        frame.set_cursor_position((x, y));
    }
    if status_h >= 1 {
        let mut hud_lines: Vec<Line<'static>> = Vec::with_capacity(status_h as usize);
        if let Some(ref status) = state.status_line {
            hud_lines.push(status.clone());
        } else {
            hud_lines.push(Line::from(""));
        }
        if status_h >= 2 {
            if let Some(ref metrics) = state.metrics_line {
                hud_lines.push(metrics.clone());
            }
        }
        frame.render_widget_ref(Paragraph::new(hud_lines), layout[7]);
    }

    // 居中 overlay 与 draw 共用。
    render_centered_overlays(frame, state, area);
}

/// v1.x Plan mode：进入 plan 模式前的确认弹窗 widget。
///
/// 标题 `Enter Plan Mode`；body 解释 Plan mode 行为（只读 + bash Safe + 写入
/// `.zhuye/plan/`）+ Task 摘要；底部两段键位 `[1]` 进入 / `[3]/[Esc]` 取消。
///
/// 设计要点：
/// - 与 plan_approval_block 互斥：plan_approval 优先。
/// - 弹窗尺寸 70%×55%（比 plan_approval 略小,因为内容是固定文案）。
fn plan_enter_request_block(
    req: &crate::events::PlanEnterRequestState,
) -> ratatui::widgets::Paragraph<'static> {
    use ratatui::style::Modifier;
    use ratatui::widgets::{Block, Borders};

    let title = Line::from(Span::styled(
        " Enter Plan Mode ",
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let intro = Line::from(vec![Span::styled(
        "The agent wants to plan before making any code changes.",
        Style::default().fg(Color::White),
    )]);
    let task_line = Line::from(vec![
        Span::styled(" Task: ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            req.task.clone(),
            Style::default()
                .fg(Color::White)
                .add_modifier(Modifier::BOLD),
        ),
    ]);

    let mut rules = vec![Line::from(Span::styled(
        "In Plan mode the agent can:",
        Style::default().fg(Color::DarkGray),
    ))];
    rules.push(Line::from(vec![
        Span::styled("  - ", Style::default().fg(Color::Green)),
        Span::styled(
            "run read / grep / glob / listing (read-only tools)",
            Style::default().fg(Color::White),
        ),
    ]));
    rules.push(Line::from(vec![
        Span::styled("  - ", Style::default().fg(Color::Green)),
        Span::styled(
            "run safe shell commands (ls, git status, cargo check ...)",
            Style::default().fg(Color::White),
        ),
    ]));
    rules.push(Line::from(vec![
        Span::styled("  - ", Style::default().fg(Color::Green)),
        Span::styled(
            "write to .zhuye/plan/ for the plan file",
            Style::default().fg(Color::White),
        ),
    ]));
    rules.push(Line::from(""));
    rules.push(Line::from(Span::styled(
        "Editing tools and risky shell commands are blocked.",
        Style::default().fg(Color::DarkGray),
    )));
    rules.push(Line::from(Span::styled(
        "After approving the plan you choose how to implement it.",
        Style::default().fg(Color::DarkGray),
    )));

    let enter = Line::from(vec![
        Span::styled(
            " [1] Enter plan mode ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            "(switch to Plan mode, agent continues planning)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    let cancel = Line::from(vec![
        Span::styled(" [3] / [Esc] Cancel ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            "(stay in current mode, no plan)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let mut all = vec![
        title,
        Line::from(""),
        intro,
        Line::from(""),
        task_line,
        Line::from(""),
    ];
    all.extend(rules);
    all.push(Line::from(""));
    all.push(enter);
    all.push(cancel);

    Paragraph::new(all)
        .block(block)
        .wrap(ratatui::widgets::Wrap { trim: false })
}

/// v1.x Plan mode：进入 plan 模式弹窗底部 hint 行数。
const fn plan_enter_footer_rows() -> u16 {
    // 标题(1) + 空白(1) + 简介(1) + 空白(1) + 任务(1) + 空白(1) +
    // rules(8) + blank(1) + enter(1) + cancel(1) = 17。
    17
}

/// 居中矩形(ratatui 官方 helper):`percent_x`/`percent_y` 为 0-100 占比。
fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let pop_w = area.width.saturating_mul(percent_x) / 100;
    let pop_h = area.height.saturating_mul(percent_y) / 100;
    // 至少给弹窗留够最小尺寸,避免窄屏下挤成 0。
    let pop_w = pop_w.max(40).min(area.width);
    let pop_h = pop_h.max(8).min(area.height);
    let x = area.x + (area.width.saturating_sub(pop_w)) / 2;
    let y = area.y + (area.height.saturating_sub(pop_h)) / 2;
    Rect::new(x, y, pop_w, pop_h)
}

// ── 事件转换与内容格式化（外移子模块） ──
mod conversion;

#[cfg(test)]
mod draw_tests {
    use super::*;
    use crate::tui_core::custom_terminal::Terminal as ZhuyeTerminal;
    use crate::tui_core::test_backend::VT100Backend;
    use crate::viewport::prepare_bottom_viewport;
    use zhuye_protocol::EventMsg;

    #[test]
    fn draw_does_not_panic() {
        let backend = VT100Backend::new(40, 6);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 40, 6));
        let mut state = UiState::default();
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
    }

    #[test]
    fn draw_renders_status_line() {
        // 用 ≥8 行的屏:hud_height(10)=1,identity 行正常渲染。
        let backend = VT100Backend::new(40, 10);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 40, 10));
        let mut state = UiState::default();
        state.status_line = Some(Line::from("model/cwd"));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains("model/cwd"),
            "status line not rendered: {text}"
        );
    }

    #[test]
    fn draw_hud_hidden_on_narrow_screen() {
        // 窄屏(<8 行)防御:HUD 不渲染,避免挤压 composer。
        let backend = VT100Backend::new(40, 6);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 40, 6));
        let mut state = UiState::default();
        state.status_line = Some(Line::from("model/cwd"));
        state.metrics_line = Some(Line::from("metrics"));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            !text.contains("model/cwd"),
            "HUD should be hidden on narrow screen (<8): {text}"
        );
        assert!(
            !text.contains("metrics"),
            "metrics line should be hidden on narrow screen: {text}"
        );
    }

    #[test]
    fn draw_renders_both_hud_lines_on_tall_screen() {
        // ≥12 行:双行 HUD(identity + metrics)。
        let backend = VT100Backend::new(50, 14);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 50, 14));
        let mut state = UiState::default();
        state.status_line = Some(Line::from("identity"));
        state.metrics_line = Some(Line::from("metrics-here"));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("identity"), "identity line: {text}");
        assert!(text.contains("metrics-here"), "metrics line: {text}");
    }

    #[test]
    fn draw_hud_uses_screen_height_not_viewport_height() {
        // 回归:主循环里 frame.area() 是视口(= desired,很小),不是屏幕高度。
        // hud_height 必须按「屏幕高度」判定,否则视口小 → hud_height=0 → HUD 永不显示。
        // 这里模拟:屏幕 80x24(够高),但视口只有 5 行(composer+status)。
        let backend = VT100Backend::new(80, 24);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        // 视口锚在屏底,只占 5 行 —— frame.area().height 会是 5(<8)。
        terminal.set_viewport_area(Rect::new(0, 24 - 5, 80, 5));
        let mut state = UiState::default();
        state.status_line = Some(Line::from("identity-line"));
        let screen_height: u16 = 24;
        terminal
            .draw(|frame| draw(frame, &mut state, screen_height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains("identity-line"),
            "HUD must render even when viewport is small (screen=24): {text}"
        );
    }

    #[test]
    fn draw_renders_live_region_multiline() {
        let backend = VT100Backend::new(60, 12);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 60, 12));
        let mut state = UiState::default();
        state.live = "line1\nline2\nline3".to_string();
        let (live_lines, live_h) = compute_live_region(&mut state, 60);
        assert!(live_lines.len() >= 3, "live lines should be >= 3");
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &live_lines, live_h))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("line1"), "live region not rendered: {text}");
    }

    #[test]
    fn tool_live_preview_strips_terminal_control_sequences() {
        let mut state = UiState::default();
        state.tool_live = Some(crate::events::ToolLiveStream {
            call_id: "call-w15".into(),
            tool: "echo".into(),
            tail: "before\x1b[2J\x1b]0;hidden\x07\x1b]8;;https://evil.invalid\x07link\x1b]8;;\x07 after".into(),
        });
        let (lines, _) = compute_live_region(&mut state, 100);
        let rendered = lines
            .iter()
            .flat_map(|line| line.spans.iter())
            .map(|span| span.content.as_ref())
            .collect::<String>();

        assert!(rendered.contains("beforelink after"), "{rendered}");
        assert!(!rendered.contains('\x1b'), "{rendered}");
        assert!(!rendered.contains("hidden"), "{rendered}");
        assert!(!rendered.contains("evil.invalid"), "{rendered}");
    }

    #[test]
    fn draw_marks_live_region_with_streaming_glyph() {
        // 老 TUI 样式:live 区前置 `○ `(流式),与 history 的 `● `(完整)区分。
        let backend = VT100Backend::new(60, 12);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 60, 12));
        let mut state = UiState::default();
        state.live = "streaming reply".to_string();
        let (live_lines, live_h) = compute_live_region(&mut state, 60);
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &live_lines, live_h))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains("○ "),
            "live region should start with streaming glyph ○: {text}"
        );
        assert!(text.contains("streaming reply"), "live content: {text}");
    }

    #[test]
    fn draw_fullscreen_renders_history_and_composer() {
        // 全屏模式:历史 + composer 一次性渲染进全屏 buffer,不依赖原生 scrollback,且
        // 内容少于屏幕时不产生 scrollback 空行(它们分散在屏幕剩余区域,而非插入终端历史)。
        let backend = VT100Backend::new(60, 20);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 60, 20));
        let mut state = UiState::default();
        state
            .history
            .push(adapter::UiHistoryItem::User("hello".into()));
        state
            .history
            .push(adapter::UiHistoryItem::Agent("hi there 你好".into()));
        terminal
            .draw(|frame| draw_fullscreen(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("hello"), "user history: {text}");
        assert!(text.contains("hi there"), "agent history: {text}");
    }

    #[test]
    fn draw_fullscreen_renders_question_and_ask_user_panels() {
        // 回归:draw_fullscreen 的 layout 曾漏掉 question_h / ask_user_h 两段,
        // 于是 --fullscreen 下引擎阻塞在 AskUserQuestion 时用户看到的是空白,
        // 而键位仍被面板接管 —— 表现为「界面卡死但按键有反应」。
        let backend = VT100Backend::new(80, 30);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 80, 30));
        let mut state = UiState::default();
        state.pending_question = Some(crate::events::QuestionPromptState::new(
            "req-1".into(),
            vec![panel_question(false)],
        ));
        state.pending_ask_user = Some(crate::events::AskUserPendingState {
            request_id: "req-1".into(),
            prompt: "which branch should I target?".into(),
            secret: false,
        });
        terminal
            .draw(|frame| draw_fullscreen(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains("which branch should I target?"),
            "ask_user 条必须在全屏模式渲染: {text}"
        );
        assert!(
            text.contains("Use which approach?"),
            "question 面板题干必须在全屏模式渲染: {text}"
        );
        assert!(
            text.contains("Thorough"),
            "question 面板选项必须在全屏模式渲染: {text}"
        );
    }

    #[test]
    fn legacy_markers_rewrite_history_prefixes() {
        // 历史 user/agent 经 history_item_to_lines 应得到老字形 ▶ / ●。
        let cwd = std::path::Path::new(".");
        let user = history_render::history_item_to_lines(
            &adapter::UiHistoryItem::User("hello".into()),
            60,
            cwd,
        );
        let user_text: String = user
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(user_text.contains("▶ "), "user marker ▶: {user_text}");

        let agent = history_render::history_item_to_lines(
            &adapter::UiHistoryItem::Agent("world".into()),
            60,
            cwd,
        );
        let agent_text: String = agent
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(agent_text.contains("● "), "agent marker ●: {agent_text}");
    }

    #[test]
    fn tool_call_history_item_renders_glyph_and_elapsed() {
        let cwd = std::path::Path::new(".");
        let lines = history_render::history_item_to_lines(
            &adapter::UiHistoryItem::ToolCall {
                name: "Bash".into(),
                output: "done".into(),
                error: false,
                elapsed_ms: 9,
                diff: None,
                args: None,
            },
            60,
            cwd,
        );
        let text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(text.contains("✓ Bash"), "ok glyph: {text}");
        assert!(text.contains("(9ms)"), "elapsed: {text}");
    }

    /// 回归:文字与工具调用应按发生顺序交错进入 scrollback，而非割裂成两块。
    ///
    /// 旧行为:`AgentDelta` 只堆 live 区，工具即时落 history，最终文字作为一条
    /// trailing Agent 排在所有 tool 之后 → 屏上「上半工具 / 下半文字」。
    /// 新行为:每条 delta 让出的已稳定行立即 drain 成行（这里收集进 extra），
    /// 工具 begin 前再 flush 一次；history 顺序为 [Agent-text1, ToolCall, Agent-text2]。
    #[test]
    fn apply_event_interleaves_text_and_tools_chronologically() {
        use crate::adapter::{UiEvent, UiEventKind};

        let mut state = UiState::default();
        // 触发 TurnStarted，建立流式控制器。
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::TurnStarted {
                    turn_id: zhuye_protocol::TurnId::default(),
                    is_background_wake: false,
                },
            },
        );

        // text1：两行完整（含换行）→ 第二条 delta 让出稳定行。
        let mut committed_text1 = Vec::new();
        committed_text1.extend(adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::AgentDelta("text1-line1\n".into()),
            },
        ));
        committed_text1.extend(adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::AgentDelta("text1-line2\n".into()),
            },
        ));
        let text1_str: String = committed_text1
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(
            text1_str.contains("text1-line1"),
            "text1 第一行应作为已稳定行流进 scrollback: {text1_str}"
        );

        // toolA begin：边界 flush 把 text1 收尾，然后记名。
        let flush_at_tool = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::ToolStarted {
                    call_id: "call-a".into(),
                    name: "Bash".into(),
                    args: None,
                },
            },
        );
        // tool begin 不应再把 text1 重复（已在 delta 路径 drain）；允许为空。
        let _ = flush_at_tool;

        // toolA end：落一条 ToolCall 到 history。
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::ToolCompleted {
                    call_id: "call-a".into(),
                    output: "ok".into(),
                    error: false,
                    elapsed_ms: 5,
                    diff: None,
                },
            },
        );

        // text2：再一段文字。
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::AgentDelta("text2\n".into()),
            },
        );

        // TurnCompleted：把剩余（text2）落 scrollback。
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::TurnCompleted,
            },
        );

        // 断言 history 末尾顺序：ToolCall 必须排在 TurnCompleted 推入的内容之前，
        // 且不应出现「所有文字排在所有 tool 之后」的退化。这里 history 里 ToolCall
        // 应位于 Separator 之前；text 文本以 Agent 形式存在（供 transcript）。
        let tool_idx = state.history.iter().position(
            |h| matches!(h, adapter::UiHistoryItem::ToolCall { name, .. } if name == "Bash"),
        );
        assert!(tool_idx.is_some(), "应有一条 Bash ToolCall");
        let sep_idx = state
            .history
            .iter()
            .position(|h| matches!(h, adapter::UiHistoryItem::Separator { .. }));
        assert!(
            sep_idx.is_some() && sep_idx.unwrap() > tool_idx.unwrap(),
            "Separator 应在 ToolCall 之后（回合结束标记）"
        );
        // 关键回归：live 区在回合结束后应已清空，不再持有整段文字。
        assert!(
            state.live.is_empty(),
            "回合结束后 live 应清空，文字已全部流进 scrollback"
        );
        // 关键回归：history 里的文本片段按时间顺序排在 tool 之前 / 之间 / 之后，
        // 且都以 StreamedAgent 形式存在（**不**是 Agent —— 否则会与已流式滚屏内容双份）。
        let stream_idxs: Vec<usize> = state
            .history
            .iter()
            .enumerate()
            .filter_map(|(i, h)| matches!(h, adapter::UiHistoryItem::StreamedAgent(_)).then_some(i))
            .collect();
        let agent_idxs: Vec<usize> = state
            .history
            .iter()
            .enumerate()
            .filter_map(|(i, h)| matches!(h, adapter::UiHistoryItem::Agent(_)).then_some(i))
            .collect();
        assert!(
            stream_idxs.len() >= 2,
            "应有 ≥2 段 StreamedAgent（tool 前后各一段）: {stream_idxs:?}"
        );
        assert!(
            agent_idxs.is_empty(),
            "流式回合不应再走 Agent 变体（避免与滚屏双份）: {agent_idxs:?}"
        );
        // 第一段 StreamedAgent 必须在 tool 之前，第二段必须在 tool 之后。
        assert!(
            stream_idxs[0] < tool_idx.unwrap(),
            "tool 前的文字片段应排在 tool 之前: {stream_idxs:?}"
        );
        assert!(
            stream_idxs[1] > tool_idx.unwrap(),
            "tool 后的文字片段应排在 tool 之后: {stream_idxs:?}"
        );
    }

    #[test]
    fn viewport_shrink_clears_stale_live_pixels() {
        // 模拟 live 消失后视口收缩：若不 clear，旧 live 会留在 scrollback 上方形成双份。
        let width: u16 = 40;
        let height: u16 = 10;
        let backend = VT100Backend::new(width, height);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();

        // 大视口（含 live）
        let big = Rect::new(0, height - 5, width, 5);
        terminal.set_viewport_area(big);
        let mut state = UiState::default();
        state.live = "FINAL ANSWER: hello".into();
        state.status_line = Some(Line::from("status"));
        let (live_lines, live_h) = compute_live_region(&mut state, width);
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &live_lines, live_h))
            .unwrap();

        // 先 shrink（贴底），再插 history（对齐生产帧顺序 / ZhuYe）。
        state.live.clear();
        state
            .history
            .push(adapter::UiHistoryItem::Agent("FINAL ANSWER: hello".into()));
        let lines = history_render::history_item_to_lines(
            &state.history[0],
            width.saturating_sub(2),
            &state.cwd,
        );
        prepare_bottom_viewport(&mut terminal, width, height, 3).unwrap();
        insert_history_lines(&mut terminal, lines).unwrap();
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();

        let text = terminal.backend().vt100().screen().contents();
        // sanitize 后不应再出现 FINAL ANSWER 字样。
        assert!(
            !text.contains("FINAL ANSWER"),
            "FINAL ANSWER marker must be stripped: {text}"
        );
        let count = text.matches("hello").count();
        assert!(
            count >= 1,
            "agent reply body must appear after viewport shrink: {text}"
        );
    }

    #[test]
    fn turn_complete_does_not_leave_large_blank_gap_between_turns() {
        // user → 高 live → TurnComplete 插入短 agent → 下一轮 user，中间不应有大片空行。
        use crate::adapter::UiHistoryItem;

        let width: u16 = 48;
        let height: u16 = 20;
        let backend = VT100Backend::new(width, height);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();

        // 底部小视口起步，插入 user。
        prepare_bottom_viewport(&mut terminal, width, height, 4).unwrap();
        let mut state = UiState::default();
        state.history.push(UiHistoryItem::User("第一问".into()));
        let user_lines = history_render::history_item_to_lines(
            &state.history[0],
            width.saturating_sub(2),
            &state.cwd,
        );
        insert_history_lines(&mut terminal, user_lines).unwrap();

        // 模拟流式：抬高 live 视口。
        state.live = "line1\nline2\nline3\nline4\nline5\nFINAL ANSWER: 短答".into();
        let live_h = live_region_height(
            &history_render::sanitize_agent_display_text(&state.live),
            width,
        );
        let tall = 4u16.saturating_add(live_h).min(height);
        prepare_bottom_viewport(&mut terminal, width, height, tall).unwrap();
        let (live_lines, live_h) = compute_live_region(&mut state, width);
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &live_lines, live_h))
            .unwrap();

        // TurnComplete：清 live → 先 shrink 贴底 → 再插 agent。
        state.live.clear();
        state
            .history
            .push(UiHistoryItem::Agent("短答\n\nFINAL ANSWER: 短答".into()));
        let agent_lines = history_render::history_item_to_lines(
            &state.history[1],
            width.saturating_sub(2),
            &state.cwd,
        );
        prepare_bottom_viewport(&mut terminal, width, height, 4).unwrap();
        insert_history_lines(&mut terminal, agent_lines).unwrap();

        // 第二轮 user。
        state.history.push(UiHistoryItem::User("第二问".into()));
        let user2 = history_render::history_item_to_lines(
            &state.history[2],
            width.saturating_sub(2),
            &state.cwd,
        );
        insert_history_lines(&mut terminal, user2).unwrap();
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();

        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("第一问"), "missing first user: {text}");
        assert!(text.contains("第二问"), "missing second user: {text}");
        assert!(!text.contains("FINAL ANSWER"), "marker leaked: {text}");
        assert_eq!(
            terminal.viewport_area.bottom(),
            height,
            "viewport must stay bottom-anchored"
        );

        // 统计「第一问」到「第二问」之间的连续空行。
        // HistoryCell 自身常在消息后留 1 行间距；允许 ≤2。大片空隙（原先 ~8+）不可接受。
        let max_blank_run = max_blank_run_between(&text, "第一问", "第二问");
        assert!(
            max_blank_run <= 2,
            "too many blank lines between turns ({max_blank_run}): {text}"
        );
    }

    #[test]
    fn long_agent_reply_does_not_split_with_large_blank_gap() {
        // 高 live → TurnComplete 中等正文：屏上「比如」与后续列表之间不应有大片空行。
        use crate::adapter::UiHistoryItem;

        let width: u16 = 48;
        let height: u16 = 24;
        let backend = VT100Backend::new(width, height);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();

        prepare_bottom_viewport(&mut terminal, width, height, 4).unwrap();
        let mut state = UiState::default();
        state
            .history
            .push(UiHistoryItem::User("你能为我做什么".into()));
        let user_lines = history_render::history_item_to_lines(
            &state.history[0],
            width.saturating_sub(2),
            &state.cwd,
        );
        insert_history_lines(&mut terminal, user_lines).unwrap();

        // 模拟高 live（接近占满屏）。
        let live = "引言一行\n二行\n三行\n四行\n五行\n六行\n七行\n八行\n九行\n十行";
        state.live = live.into();
        let live_h = live_region_height(live, width);
        let tall = 4u16.saturating_add(live_h).min(height);
        prepare_bottom_viewport(&mut terminal, width, height, tall).unwrap();
        let (live_lines, live_h) = compute_live_region(&mut state, width);
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &live_lines, live_h))
            .unwrap();

        let agent = "现在，你想让我帮你做什么？ 可以直接描述你的需求，比如：\n\n- \"帮我理解这个项目的架构\"\n- \"为 xx 功能写一个测试\"";
        state.live.clear();
        state.history.push(UiHistoryItem::Agent(agent.into()));
        let agent_lines = history_render::history_item_to_lines(
            &state.history[1],
            width.saturating_sub(2),
            &state.cwd,
        );
        prepare_bottom_viewport(&mut terminal, width, height, 4).unwrap();
        insert_history_lines(&mut terminal, agent_lines).unwrap();
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();

        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("比如"), "missing lead-in: {text}");
        assert!(
            text.contains("帮我理解") || text.contains("架构"),
            "missing list body: {text}"
        );
        let max_blank_run = max_blank_run_between(&text, "比如", "帮我理解");
        // 列表前允许 markdown 空行；大片空洞（先 insert 再 shrink 时常见 8+）不可接受。
        assert!(
            max_blank_run <= 3,
            "agent reply split by blank gap ({max_blank_run}): {text}"
        );
        assert_eq!(terminal.viewport_area.bottom(), height);
    }

    /// 返回 `from` 与 `to` 子串之间最长的连续空行数；找不到则返回 0。
    fn max_blank_run_between(text: &str, from: &str, to: &str) -> usize {
        let Some(start) = text.find(from) else {
            return 0;
        };
        let after_from = start + from.len();
        let Some(rel_end) = text[after_from..].find(to) else {
            return 0;
        };
        let between = &text[after_from..after_from + rel_end];
        let mut max_run = 0usize;
        let mut run = 0usize;
        for line in between.lines() {
            if line.trim().is_empty() {
                run += 1;
                max_run = max_run.max(run);
            } else {
                run = 0;
            }
        }
        max_run
    }

    #[test]
    fn composer_typed_text_has_visible_fg() {
        use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
        let backend = VT100Backend::new(48, 8);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 48, 8));
        let mut state = UiState::default();
        // 禁用 paste-burst，逐字插入。
        state.composer =
            crate::tui_core::public_widgets::composer_input::ComposerInput::new_with_config(
                "Send a message…".into(),
                true,
            );
        for ch in "你好".chars() {
            let key = KeyEvent {
                code: KeyCode::Char(ch),
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            };
            let _ = state.composer.input(key);
        }
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains('你') || text.contains("你好"),
            "typed CJK must be visible in composer buffer: {text}"
        );
    }

    #[test]
    fn render_pipeline_pushes_history_and_keeps_viewport() {
        use crate::adapter::UiHistoryItem;

        let width: u16 = 48;
        let height: u16 = 12;
        let backend = VT100Backend::new(width, height);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        let composer_h = 3u16;
        let viewport_h = composer_h + 1;
        let viewport_y = height - viewport_h;
        terminal.set_viewport_area(Rect::new(0, viewport_y, width, viewport_h));

        let mut state = UiState::default();
        state.history.push(UiHistoryItem::User("你好".to_string()));
        state
            .history
            .push(UiHistoryItem::Agent("你好！很高兴见到你。".to_string()));

        let wrap_width = width.saturating_sub(2);
        let mut pending: Vec<Line<'static>> = Vec::new();
        for item in &state.history {
            pending.extend(history_render::history_item_to_lines(
                item, wrap_width, &state.cwd,
            ));
        }
        insert_history_lines(&mut terminal, pending).expect("insert history");

        state.status_line = Some(Line::from("zhuye test"));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();

        let text = terminal.backend().vt100().screen().contents();
        assert!(
            text.contains("你好"),
            "user message should be in scrollback: {text}"
        );
        assert!(
            text.contains("很高兴见到你") || text.contains("高兴"),
            "agent reply should be in scrollback: {text}"
        );
    }

    #[test]
    fn event_mapping_turn_started() {
        let tid = zhuye_protocol::TurnId::default();
        let ev = zhuye_protocol::Event::new(
            "id-1",
            EventMsg::TurnStarted(zhuye_protocol::TurnStartedEvent {
                turn_id: tid,
                user_message_id: None,
            }),
        );
        let ui = conversion::convert_event(ev).unwrap();
        assert!(matches!(
            ui.kind,
            UiEventKind::TurnStarted {
                turn_id,
                is_background_wake: false
            } if turn_id == tid
        ));
    }

    #[test]
    fn event_mapping_agent_delta() {
        let ev = zhuye_protocol::Event::new(
            "id-1",
            EventMsg::AgentMessageDelta(zhuye_protocol::AgentMessageDelta {
                delta: "hello".into(),
            }),
        );
        let ui = conversion::convert_event(ev).unwrap();
        assert_eq!(ui.kind, UiEventKind::AgentDelta("hello".into()));
    }

    #[test]
    fn session_configured_sets_context_window() {
        // SessionConfigured(走 subscribe_session)携带 context_window_size。
        let ev = zhuye_protocol::Event::new(
            "id-sc",
            EventMsg::SessionConfigured(zhuye_protocol::SessionConfiguredEvent::new(
                "zhuye".to_string(),
                "openai".to_string(),
            )),
        );
        let ui = conversion::convert_event(ev).unwrap();
        assert!(matches!(
            ui.kind,
            UiEventKind::ContextWindowConfigured {
                window_size: _,
                model: _
            }
        ));
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(
            state.context_usage.window_size, None,
            "default new() → None"
        );
    }

    #[test]
    fn session_configured_with_window_sets_state() {
        let mut sc = zhuye_protocol::SessionConfiguredEvent::new("m".to_string(), "p".to_string());
        sc.context_window_size = Some(128_000);
        let ev = zhuye_protocol::Event::new("id-sc2", EventMsg::SessionConfigured(sc));
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(state.context_usage.window_size, Some(128_000));
    }

    #[test]
    fn session_configured_sets_status_model() {
        // SessionConfigured 携带的 model 名应写入 state.status_model,
        // 供状态栏 /status 显示(覆盖启动期从 config 读的初值)。
        let ev = zhuye_protocol::Event::new(
            "id-sc-model",
            EventMsg::SessionConfigured(zhuye_protocol::SessionConfiguredEvent::new(
                "minimax/minimax-m3".to_string(),
                "minimax".to_string(),
            )),
        );
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        state.status_model = Some("old-model".into()); // 模拟启动期的初值
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(
            state.status_model.as_deref(),
            Some("minimax/minimax-m3"),
            "SessionConfigured 应覆盖 status_model"
        );
    }

    #[test]
    fn token_count_sets_usage() {
        let tc = zhuye_protocol::TokenCountEvent {
            input_tokens: 5000,
            output_tokens: 200,
            cached_tokens: 1000,
            cache_write_tokens: 0,
            total_tokens: 5200,
            cost_usd: None,
            provider: None,
            credential_label: None,
            // v1.x:模型级 token 统计字段(本次调用命中的模型 spec)。
            model: None,
            // v1.x:单次调用快照(非回合累计)。
            turn_total: false,
        };
        let ev = zhuye_protocol::Event::new("id-tc", EventMsg::TokenCount(tc));
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(state.context_usage.last_input_tokens, Some(5000));
        assert_eq!(state.context_usage.last_cached_tokens, Some(1000));
    }

    #[test]
    fn token_count_turn_total_is_dropped() {
        // v1.x:回合收尾补发的累计 TokenCount(provider/model 均 None)与
        // 逐次快照一并累计会翻倍(协议字段文档明示)—— TUI 无回合累计
        // 视图,投影层整条忽略,状态不得被累计值污染。
        let tc = zhuye_protocol::TokenCountEvent {
            input_tokens: 9999,
            output_tokens: 999,
            cached_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 10998,
            cost_usd: Some(0.5),
            provider: None,
            credential_label: None,
            model: None,
            turn_total: true,
        };
        let ev = zhuye_protocol::Event::new("id-tc-total", EventMsg::TokenCount(tc));
        assert!(
            conversion::convert_event(ev).is_none(),
            "turn_total 事件应被投影层丢弃"
        );
    }

    #[test]
    fn token_count_records_model_level_usage() {
        // v1.x:TokenCount 带 model 字段 → 状态里记录实际命中的模型,
        // 并按模型累计调用次数与 input token。
        let tc = zhuye_protocol::TokenCountEvent {
            input_tokens: 1000,
            output_tokens: 100,
            cached_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 1100,
            cost_usd: None,
            provider: Some("openai".into()),
            credential_label: None,
            model: Some("openai/gpt-4o".into()),
            turn_total: false,
        };
        let ev = zhuye_protocol::Event::new("id-tc-model", EventMsg::TokenCount(tc));
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(
            state.context_usage.last_model.as_deref(),
            Some("openai/gpt-4o")
        );
        assert_eq!(state.context_usage.per_model.len(), 1);
        assert_eq!(state.context_usage.per_model[0].model, "openai/gpt-4o");
        assert_eq!(state.context_usage.per_model[0].calls, 1);
        assert_eq!(state.context_usage.per_model[0].input_tokens, 1000);
    }

    #[test]
    fn token_count_without_model_leaves_per_model_empty() {
        // 旧事件无 model 字段 → 不进 per-model 表(但总量照常更新)。
        let tc = zhuye_protocol::TokenCountEvent {
            input_tokens: 200,
            output_tokens: 20,
            cached_tokens: 0,
            cache_write_tokens: 0,
            total_tokens: 220,
            cost_usd: None,
            provider: None,
            credential_label: None,
            model: None,
            turn_total: false,
        };
        let ev = zhuye_protocol::Event::new("id-tc-nomodel", EventMsg::TokenCount(tc));
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(state.context_usage.last_input_tokens, Some(200));
        assert!(state.context_usage.last_model.is_none());
        assert!(state.context_usage.per_model.is_empty());
    }

    #[test]
    fn context_bar_renders_with_window_and_usage() {
        // 端到端:window + usage 都齐 → identity 行应包含 Context 进度条。
        let usage = history_render::statusline::ContextUsage {
            window_size: Some(100_000),
            last_input_tokens: Some(45_000),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..history_render::statusline::ContextUsage::default()
        };
        let line = history_render::statusline::render_identity_line(
            &crate::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &usage,
            false,
            zhuye_protocol::PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("Context"), "context bar shown: {s}");
        assert!(s.contains("45%"), "45% usage: {s}");
    }

    #[test]
    fn slash_clear_and_help() {
        assert_eq!(
            history_render::dispatch_slash("/clear"),
            SlashOutcome::ConfirmClear
        );
        assert_eq!(history_render::dispatch_slash("/help"), SlashOutcome::Help);
        assert_eq!(history_render::dispatch_slash("/exit"), SlashOutcome::Exit);
    }

    #[test]
    fn slash_diff_opens_overlay() {
        assert_eq!(
            history_render::dispatch_slash("/diff"),
            SlashOutcome::OpenDiff
        );
    }

    #[test]
    fn slash_tasks_opens_overlay() {
        assert_eq!(
            history_render::dispatch_slash("/tasks"),
            SlashOutcome::OpenTasks
        );
        assert_eq!(
            history_render::dispatch_slash("/agents"),
            SlashOutcome::OpenTasks
        );
    }

    #[test]
    fn plan_step_event_updates_state() {
        let ev = zhuye_protocol::Event::new(
            "id-ps",
            zhuye_protocol::event_msg::EventMsg::PlanStep(zhuye_protocol::PlanStepEvent {
                plan_id: Default::default(),
                index: 0,
                total: 2,
                status: zhuye_protocol::PlanStepStatus::Done,
                title: Some("step one".into()),
            }),
        );
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(state.plan_steps.len(), 1);
        assert_eq!(state.plan_steps[0].title, "step one");
        assert_eq!(
            state.plan_steps[0].status,
            crate::events::PlanStepStatus::Done
        );
    }

    #[test]
    fn collab_started_adds_agents() {
        let ev = zhuye_protocol::Event::new(
            "id-cs",
            zhuye_protocol::event_msg::EventMsg::CollabStarted(
                zhuye_protocol::CollabStartedEvent {
                    id: "team1".into(),
                    participants: vec!["alice".into(), "bob".into()],
                    mode: "discuss".into(),
                },
            ),
        );
        let ui = conversion::convert_event(ev).unwrap();
        let mut state = UiState::default();
        let _ = adapter::apply_event(&mut state, ui);
        assert_eq!(state.agents.len(), 2, "two participants → two agents");
        assert!(
            state
                .agents
                .iter()
                .all(|a| a.status == crate::events::AgentStatus::Running),
            "collab started → Running"
        );
    }

    #[test]
    fn collab_finished_marks_agents_done() {
        let mut state = UiState::default();
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::CollabStarted {
                    id: "t1".into(),
                    participants: vec!["a".into()],
                },
            },
        );
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::CollabFinished {
                    id: "t1".into(),
                    outcome: "consensus".into(),
                    rounds: 2,
                },
            },
        );
        assert!(
            state
                .agents
                .iter()
                .all(|a| a.status == crate::events::AgentStatus::Done),
            "collab finished → Done"
        );
    }

    #[test]
    fn derive_diff_path_from_plus_plus_b() {
        let diff = "--- a/foo/bar.txt\n+++ b/foo/bar.txt\n@@ -1 +1 @@\n-old\n+new";
        let p = derive_diff_path(diff, 0);
        assert_eq!(p, std::path::PathBuf::from("foo/bar.txt"));
    }

    #[test]
    fn derive_diff_path_from_diff_git_header() {
        let diff = "diff --git a/src/lib.rs b/src/lib.rs\nindex abc..def 100644\n--- a/src/lib.rs\n+++ b/src/lib.rs\n";
        let p = derive_diff_path(diff, 0);
        assert_eq!(p, std::path::PathBuf::from("src/lib.rs"));
    }

    #[test]
    fn derive_diff_path_fallback_on_no_header() {
        let diff = "@@ -1 +1 @@\n-a\n+b";
        let p = derive_diff_path(diff, 3);
        assert_eq!(p, std::path::PathBuf::from("diff-3.txt"));
    }

    #[test]
    fn open_diff_overlay_collects_diffs_from_history() {
        let mut state = UiState::default();
        state.history.push(adapter::UiHistoryItem::ToolCall {
            name: "Edit".into(),
            output: "edited".into(),
            error: false,
            elapsed_ms: 1,
            diff: Some("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b".into()),
            args: None,
        });
        state
            .history
            .push(adapter::UiHistoryItem::Agent("done".into()));
        open_diff_overlay(&mut state);
        let pager = state.diff_overlay.expect("diff overlay opened");
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(!s.is_empty(), "diff overlay 应有内容");
    }

    #[test]
    fn open_diff_overlay_empty_when_no_diffs() {
        let mut state = UiState::default();
        state
            .history
            .push(adapter::UiHistoryItem::Agent("hi".into()));
        open_diff_overlay(&mut state);
        let pager = state.diff_overlay.expect("diff overlay opened");
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(s.contains("no diffs"), "无 diff 时显示占位: {s}");
    }

    #[test]
    fn apply_event_signature_returns_flush_lines() {
        let mut state = UiState::default();
        let lines = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::Notice("hi".into()),
            },
        );
        assert!(lines.is_empty());
        assert_eq!(state.history.len(), 1);
    }

    #[test]
    fn tool_call_enters_history_with_name_from_begin() {
        // begin 携带 tool_name,end 只带 call_id:end 落定时用 begin 的名字补全。
        let mut state = UiState::default();
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::ToolStarted {
                    call_id: "c1".into(),
                    name: "Bash".into(),
                    args: None,
                },
            },
        );
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::ToolCompleted {
                    call_id: "c1".into(),
                    output: "ok".into(),
                    error: false,
                    elapsed_ms: 7,
                    diff: None,
                },
            },
        );
        assert_eq!(state.history.len(), 1, "exactly one tool-call item");
        match &state.history[0] {
            adapter::UiHistoryItem::ToolCall {
                name, elapsed_ms, ..
            } => {
                assert_eq!(name, "Bash", "name resolved from begin event");
                assert_eq!(*elapsed_ms, 7);
            }
            other => panic!("expected ToolCall, got {other:?}"),
        }
    }

    // ── v1.x Plan mode 回归测试 ──────────────────────────────────────────

    #[test]
    fn plan_ready_opens_approval_and_pushes_plan_to_history() {
        // PlanReady{plan_id, markdown} → history 含 Plan + plan_approval 打开。
        let mut state = UiState::default();
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanReady {
                    plan_id: "pid-1".into(),
                    markdown: "# Plan\n1. step one".into(),
                    path: None,
                },
            },
        );
        assert!(state.plan_approval.is_some(), "plan_approval 应打开");
        let pa = state.plan_approval.as_ref().unwrap();
        assert_eq!(pa.plan_id, "pid-1");
        assert!(
            pa.task.contains("Plan"),
            "task 取 markdown 首行: {}",
            pa.task
        );
        // markdown 同时进对话流(让用户看到完整计划)。
        assert!(
            state
                .history
                .iter()
                .any(|h| matches!(h, adapter::UiHistoryItem::Plan(_))),
            "history 应含 Plan item"
        );
    }

    #[test]
    fn plan_approved_clears_approval_and_notices() {
        let mut state = UiState::default();
        state.plan_approval = Some(crate::events::PlanApprovalState::new(
            "pid-2".into(),
            "t".into(),
            "m".into(),
            None,
        ));
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanApproved {
                    plan_id: "pid-2".into(),
                },
            },
        );
        assert!(state.plan_approval.is_none(), "approve 后弹窗应关闭");
        assert!(
            state
                .history
                .iter()
                .any(|h| matches!(h, adapter::UiHistoryItem::Notice(n) if n.contains("approved"))),
            "应有 approved Notice"
        );
    }

    #[test]
    fn plan_rejected_clears_approval_with_reason() {
        let mut state = UiState::default();
        state.plan_approval = Some(crate::events::PlanApprovalState::new(
            "pid-3".into(),
            "t".into(),
            "m".into(),
            None,
        ));
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanRejected {
                    plan_id: "pid-3".into(),
                    reason: Some("needs more tests".into()),
                },
            },
        );
        assert!(state.plan_approval.is_none(), "reject 后弹窗应关闭");
        let notice_text: String = state
            .history
            .iter()
            .filter_map(|h| match h {
                adapter::UiHistoryItem::Notice(n) => Some(n.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" | ");
        assert!(
            notice_text.contains("needs more tests"),
            "reject reason 应入流: {notice_text}"
        );
    }

    #[test]
    fn permission_mode_changed_updates_state() {
        // PermissionModeChanged{from,to} → state.permission_mode = to。
        let mut state = UiState::default();
        assert_eq!(state.permission_mode, zhuye_protocol::PermissionMode::Auto);
        let _ = adapter::apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PermissionModeChanged {
                    from: zhuye_protocol::PermissionMode::Auto,
                    to: zhuye_protocol::PermissionMode::Plan,
                },
            },
        );
        assert_eq!(state.permission_mode, zhuye_protocol::PermissionMode::Plan);
    }

    #[test]
    fn draw_renders_plan_approval_prompt() {
        // plan_approval 打开时,composer 上方应出现审批提示条(task 摘要 + 按键)。
        let backend = VT100Backend::new(80, 30);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 80, 30));
        let mut state = UiState::default();
        state.plan_approval = Some(crate::events::PlanApprovalState::new(
            "p1".into(),
            "refactor auth".into(),
            "## steps\n1. a\n2. b".into(),
            None,
        ));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("PLAN APPROVAL"), "标题应可见: {text}");
        assert!(text.contains("refactor auth"), "task 摘要: {text}");
        // 按键提示应可见。
        assert!(text.contains("[1] Auto"), "approve 选项: {text}");
        assert!(text.contains("[2] Manual"), "manual 选项: {text}");
        assert!(text.contains("[3]/[Esc] Revise"), "revise 选项: {text}");
    }

    #[test]
    fn draw_hides_plan_approval_when_none() {
        // 无 plan_approval 时不画审批提示条(屏上无 PLAN APPROVAL)。
        let backend = VT100Backend::new(60, 16);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 60, 16));
        let mut state = UiState::default();
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(
            !text.contains("PLAN APPROVAL"),
            "无 plan 时不应显示审批提示条: {text}"
        );
    }

    #[test]
    fn draw_renders_plan_enter_request_modal() {
        // plan_enter_request 打开时(无 plan_approval),应渲染 Enter Plan Mode 弹窗。
        // 屏高 40 让 70%×55% 弹窗(约 56×22)能完整容下 16 行内容 + 2 行边框。
        let backend = VT100Backend::new(100, 40);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 100, 40));
        let mut state = UiState::default();
        state.plan_enter_request = Some(crate::events::PlanEnterRequestState {
            plan_id: "preq-1".into(),
            task: "add login flow".into(),
        });
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        assert!(text.contains("Enter Plan Mode"), "标题应可见: {text}");
        assert!(text.contains("add login flow"), "task 摘要: {text}");
        assert!(text.contains("read / grep / glob"), "规则说明: {text}");
        assert!(text.contains("[1] Enter plan mode"), "进入键位提示: {text}");
        assert!(text.contains("[3] / [Esc] Cancel"), "取消键位提示: {text}");
    }

    #[test]
    fn draw_plan_approval_prompt_is_three_lines() {
        // 审批提示条约 3 行:标题 / 来源 / 按键。viewport 高度应至少容纳。
        let markdown = (1..=100)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let backend = VT100Backend::new(80, 30);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 80, 30));
        let mut state = UiState::default();
        state.plan_approval = Some(crate::events::PlanApprovalState::new(
            "p1".into(),
            "big plan".into(),
            markdown,
            None,
        ));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
        let text = terminal.backend().vt100().screen().contents();
        // 长 plan 不参与提示条渲染(正文在 scrollback),提示条仍显示任务摘要和按键。
        assert!(text.contains("PLAN APPROVAL: big plan"), "标题可见: {text}");
        assert!(text.contains("[1] Auto"), "按键可见: {text}");
    }

    #[test]
    fn centered_rect_respects_bounds() {
        // 弹窗几何:居中 + 最小尺寸钳制,不溢出 area。
        let area = Rect::new(0, 0, 80, 24);
        let r = centered_rect(80, 60, area);
        assert_eq!(r.width, 64, "80% of 80");
        assert_eq!(r.height, 14, "60% of 24 ≈ 14");
        assert!(r.x > 0 && r.y > 0, "应居中(非贴左上角)");

        // 窄屏:钳到最小尺寸但不超出。
        let narrow = Rect::new(0, 0, 30, 6);
        let r2 = centered_rect(80, 60, narrow);
        assert!(r2.width <= narrow.width);
        assert!(r2.height <= narrow.height);
    }

    #[test]
    fn sync_plan_mode_visuals_sets_placeholder() {
        // plan 模式 → 占位符含 /exit-plan;auto → 默认占位符。
        let mut state = UiState::default();
        state.permission_mode = zhuye_protocol::PermissionMode::Plan;
        sync_plan_mode_visuals(&mut state);
        // 占位符无法直接读取(ComposerInput 无 getter),但 draw 不应 panic,
        // 且状态切换后 composer 仍能正常渲染。这里用 draw 不 panic 间接验证。
        let backend = VT100Backend::new(40, 8);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(Rect::new(0, 0, 40, 8));
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();

        state.permission_mode = zhuye_protocol::PermissionMode::Auto;
        sync_plan_mode_visuals(&mut state);
        terminal
            .draw(|frame| draw(frame, &mut state, frame.area().height, &[], 0))
            .unwrap();
    }

    // ── v1.x:结构化问题面板按键逻辑 ─────────────────────────────────

    use crate::events::QuestionPromptState;
    use zhuye_protocol::{Question, QuestionOption};

    fn panel_question(multi: bool) -> Question {
        Question::new(
            "Approach",
            "Use which approach?",
            vec![
                QuestionOption {
                    label: "Fast".into(),
                    description: "quick but rough".into(),
                    preview: None,
                },
                QuestionOption {
                    label: "Thorough".into(),
                    description: "slow but solid".into(),
                    preview: None,
                },
                QuestionOption {
                    label: "Hybrid".into(),
                    description: "mixed".into(),
                    preview: None,
                },
            ],
            multi,
        )
        .unwrap()
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn question_panel_single_select_flow() {
        let mut state = UiState::default();
        state.pending_question = Some(QuestionPromptState::new(
            "req-1".into(),
            vec![panel_question(false)],
        ));
        // 未选时 Enter 不前进。
        assert!(matches!(
            question_panel_key(key(KeyCode::Enter), &mut state),
            QuestionPanelAction::None
        ));
        // 数字键 2 勾选第二项。
        assert!(matches!(
            question_panel_key(key(KeyCode::Char('2')), &mut state),
            QuestionPanelAction::None
        ));
        assert_eq!(
            state.pending_question.as_ref().unwrap().selections[0],
            vec![1]
        );
        // Enter 提交(仅一题 → 直接 Answer)。
        match question_panel_key(key(KeyCode::Enter), &mut state) {
            QuestionPanelAction::Answer(answers, cancelled) => {
                assert!(!cancelled);
                assert_eq!(answers.len(), 1);
                assert_eq!(answers[0].selected, vec![1]);
                assert!(answers[0].custom.is_none());
            }
            QuestionPanelAction::None => panic!("Enter 应提交答案"),
        }
    }

    #[test]
    fn question_panel_multi_select_and_navigation() {
        let mut state = UiState::default();
        state.pending_question = Some(QuestionPromptState::new(
            "req-2".into(),
            vec![panel_question(true)],
        ));
        // 空格切换高亮项(默认高亮 0)。
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        // ↓ 到 1 再空格。
        question_panel_key(key(KeyCode::Down), &mut state);
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        assert_eq!(
            state.pending_question.as_ref().unwrap().selections[0],
            vec![0, 1]
        );
        // 再次空格取消高亮项。
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        assert_eq!(
            state.pending_question.as_ref().unwrap().selections[0],
            vec![0]
        );
        // Enter 提交多选。
        match question_panel_key(key(KeyCode::Enter), &mut state) {
            QuestionPanelAction::Answer(answers, false) => {
                assert_eq!(answers[0].selected, vec![0]);
            }
            _ => panic!("多选 Enter 应提交"),
        }
    }

    #[test]
    fn question_panel_multi_question_advances_then_submits_all() {
        let mut state = UiState::default();
        state.pending_question = Some(QuestionPromptState::new(
            "req-3".into(),
            vec![panel_question(false), panel_question(false)],
        ));
        question_panel_key(key(KeyCode::Char('1')), &mut state);
        // 第一题 Enter → 前进到第二题(不提交)。
        assert!(matches!(
            question_panel_key(key(KeyCode::Enter), &mut state),
            QuestionPanelAction::None
        ));
        assert_eq!(state.pending_question.as_ref().unwrap().current, 1);
        // 第二题作答后 Enter → 全部提交,两题答案齐备。
        question_panel_key(key(KeyCode::Char('3')), &mut state);
        match question_panel_key(key(KeyCode::Enter), &mut state) {
            QuestionPanelAction::Answer(answers, false) => {
                assert_eq!(answers.len(), 2);
                assert_eq!(answers[0].selected, vec![0]);
                assert_eq!(answers[1].selected, vec![2]);
            }
            _ => panic!("最后一题 Enter 应提交全部"),
        }
    }

    #[test]
    fn question_panel_esc_cancels_with_empty_answers() {
        let mut state = UiState::default();
        state.pending_question = Some(QuestionPromptState::new(
            "req-4".into(),
            vec![panel_question(false), panel_question(false)],
        ));
        question_panel_key(key(KeyCode::Char('1')), &mut state);
        match question_panel_key(key(KeyCode::Esc), &mut state) {
            QuestionPanelAction::Answer(answers, true) => {
                assert_eq!(answers.len(), 2, "取消时按题数回送空 Answer");
                assert!(answers.iter().all(|a| a.selected.is_empty()));
            }
            _ => panic!("Esc 应取消整组"),
        }
    }

    #[test]
    fn question_panel_ignores_out_of_range_digits() {
        let mut state = UiState::default();
        state.pending_question = Some(QuestionPromptState::new(
            "req-5".into(),
            vec![panel_question(false)],
        ));
        // 选项只有 3 个:按 9 不应选中也不应 panic。
        assert!(matches!(
            question_panel_key(key(KeyCode::Char('9')), &mut state),
            QuestionPanelAction::None
        ));
        assert!(state.pending_question.as_ref().unwrap().selections[0].is_empty());
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;
    use crate::events::PendingApproval;

    fn mouse(kind: crossterm::event::MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    fn bash_approval() -> PendingApproval {
        PendingApproval {
            id: "ap-1".into(),
            summary: "bash: rm -rf /".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "bash".into(),
                args: serde_json::json!({ "command": "rm -rf /" }),
            },
        }
    }

    fn plain_approval() -> PendingApproval {
        PendingApproval {
            id: "ap-2".into(),
            summary: "web_fetch https://example.com".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "web_fetch".into(),
                args: serde_json::json!({ "url": "https://example.com" }),
            },
        }
    }

    /// 审批 hint 行在视口中的绝对行号(与 draw 的底部锚定堆叠一致)。
    fn hint_row_for(state: &UiState, viewport: Rect, screen: (u16, u16)) -> u16 {
        let status_h = history_render::statusline::hud_height(screen.1);
        let composer_h = state.composer.desired_height(viewport.width);
        let question_h = state
            .pending_question
            .as_ref()
            .map(adapter::question_panel_height)
            .unwrap_or(0);
        let ask_user_h = if state.pending_ask_user.is_some() {
            adapter::ask_user_bar_height()
        } else {
            0
        };
        viewport
            .bottom()
            .saturating_sub(status_h + composer_h + ask_user_h + question_h + 2)
    }

    #[test]
    fn mouse_scroll_translates_to_paging_keys() {
        // 滚轮 → PageUp/PageDown:overlay 翻页与全屏历史滚动共用这一转换。
        let state = UiState::default();
        let viewport = Rect::new(0, 0, 80, 24);
        let up = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollUp, 0, 0),
            &state,
            viewport,
            (80, 24),
        );
        assert!(
            matches!(&up, Some(Event::Key(k)) if k.code == KeyCode::PageUp),
            "ScrollUp → PageUp, 实为 {up:?}"
        );
        let down = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollDown, 0, 0),
            &state,
            viewport,
            (80, 24),
        );
        assert!(
            matches!(&down, Some(Event::Key(k)) if k.code == KeyCode::PageDown),
            "ScrollDown → PageDown, 实为 {down:?}"
        );
        // 移动/拖拽等其余鼠标事件一律忽略(不做任意坐标点击)。
        assert!(
            mouse_to_synthetic_key(
                &mouse(crossterm::event::MouseEventKind::Moved, 5, 5),
                &state,
                viewport,
                (80, 24)
            )
            .is_none()
        );
        assert!(
            mouse_to_synthetic_key(
                &mouse(
                    crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left),
                    5,
                    5
                ),
                &state,
                viewport,
                (80, 24)
            )
            .is_none()
        );
    }

    #[test]
    fn mouse_wheel_scrolls_transcript_overlay() {
        // 鼠标事件 → 滚动结果(端到端:合成键 + overlay 翻页映射)。
        let lines: Vec<Line<'static>> = (0..60).map(|i| Line::from(format!("line {i}"))).collect();
        let mut state = UiState::default();
        state.transcript = Some(TranscriptPager::new(lines));
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);

        let bottom = state.transcript.as_ref().unwrap().scroll_offset;
        // 滚轮上 → PageUp → pager 上翻 10 行。
        let ev = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollUp, 0, 0),
            &state,
            viewport,
            screen,
        )
        .expect("ScrollUp 必须转成合成键");
        let Event::Key(k) = ev else {
            panic!("应为 Key 事件");
        };
        assert!(overlay_scroll_key(&mut state, k.code));
        let after_up = state.transcript.as_ref().unwrap().scroll_offset;
        assert_eq!(after_up, bottom.saturating_sub(10), "滚轮上翻 10 行");

        // 滚轮下 → PageDown → pager 下翻(page_down 钳到可视窗口上限,
        // 不会越过 len-page)。
        let ev = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollDown, 0, 0),
            &state,
            viewport,
            screen,
        )
        .expect("ScrollDown 必须转成合成键");
        let Event::Key(k) = ev else {
            panic!("应为 Key 事件");
        };
        assert!(overlay_scroll_key(&mut state, k.code));
        assert!(
            state.transcript.as_ref().unwrap().scroll_offset > after_up,
            "滚轮下翻应回滚(offset {after_up} → {})",
            state.transcript.as_ref().unwrap().scroll_offset
        );
        // 底部锚点记录仍在(未消耗)。
        assert_eq!(bottom, 59);
    }

    #[test]
    fn mouse_ignored_while_rewind_confirm_modal_open() {
        // checkpoint rewind 确认 modal 独占:滚轮也不注入键。
        let mut state = UiState::default();
        state.checkpoint_rewind_sha = Some("deadbeef".into());
        assert!(
            mouse_to_synthetic_key(
                &mouse(crossterm::event::MouseEventKind::ScrollUp, 0, 0),
                &state,
                Rect::new(0, 0, 80, 24),
                (80, 24)
            )
            .is_none()
        );
    }

    #[test]
    fn approval_hint_targets_cover_yes_no_and_always() {
        // 非 bash 审批: [Y]es / [N]o / [A]lways allow。
        // 渲染文本为 " [Y]es /  [N]o /  [A]lways allow "。
        let targets = approval_hint_targets(false);
        assert_eq!(
            targets,
            vec![('y', 1, 6), ('n', 10, 14), ('a', 18, 26)],
            "实际 {targets:?}"
        );
    }

    #[test]
    fn approval_hint_targets_cover_bash_all_and_scope() {
        // bash 审批: [Y]es / [N]o / [A]ll / [S]cope (this cmd only)。
        let targets = approval_hint_targets(true);
        assert_eq!(
            targets,
            vec![('y', 1, 6), ('n', 10, 14), ('a', 18, 23), ('s', 27, 34)],
            "实际 {targets:?}"
        );
    }

    #[test]
    fn approval_hint_hit_clicks_yes_no_always() {
        let mut state = UiState::default();
        state.pending_approval = Some(plain_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = hint_row_for(&state, viewport, screen);

        // [Y]es 的 '[' 在 hint 行内偏移 1(内容从 viewport.x+1 起渲染)。
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 2, hint_row),
            Some('y'),
            "点 [Y]es → 注入 y"
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 11, hint_row),
            Some('n'),
            "点 [N]o → 注入 n"
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 19, hint_row),
            Some('a'),
            "点 [A]lways → 注入 a"
        );
        // 非 bash 审批没有 [S]cope。
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 28, hint_row),
            None
        );
        // hint 行之外(内容区 / 边框)不命中。
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 2, hint_row - 1),
            None
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 0, hint_row),
            None
        );
    }

    #[test]
    fn approval_hint_hit_bash_scope_column() {
        let mut state = UiState::default();
        state.pending_approval = Some(bash_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = hint_row_for(&state, viewport, screen);
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 28, hint_row),
            Some('s')
        );
    }

    #[test]
    fn mouse_click_on_approval_injects_key_event() {
        let mut state = UiState::default();
        state.pending_approval = Some(plain_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = hint_row_for(&state, viewport, screen);

        let ev = mouse_to_synthetic_key(
            &mouse(
                crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
                2,
                hint_row,
            ),
            &state,
            viewport,
            screen,
        )
        .expect("命中 [Y]es 必须产出合成键");
        let Event::Key(k) = ev else {
            panic!("应为 Key 事件");
        };
        assert_eq!(k.code, KeyCode::Char('y'));
        assert_eq!(k.modifiers, KeyModifiers::NONE, "合成键无修饰符");

        // 没有审批时点击任何位置都忽略。
        let mut empty = UiState::default();
        empty.pending_approval = None;
        assert!(
            mouse_to_synthetic_key(
                &mouse(
                    crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left),
                    2,
                    hint_row
                ),
                &empty,
                viewport,
                screen
            )
            .is_none()
        );
    }

    #[test]
    fn approval_hint_hit_skips_when_viewport_too_small() {
        // 极小屏:审批块放不下(期望高度被钳制)时保守放弃,防误点。
        let mut state = UiState::default();
        state.pending_approval = Some(plain_approval());
        let screen = (80u16, 10u16);
        let viewport = Rect::new(0, 0, 80, 3);
        let composer_h = state.composer.desired_height(viewport.width);
        let hint_row = viewport
            .bottom()
            .saturating_sub(history_render::statusline::hud_height(screen.1) + composer_h + 2);
        // hint_row 落在视口顶部边框之内 → 直接放弃(布局已失真)。
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 2, hint_row),
            None
        );
    }

    #[test]
    fn personality_layer_name_normalizes_input() {
        assert_eq!(personality_layer_name("concise"), "personality-concise");
        assert_eq!(personality_layer_name("  Concise "), "personality-concise");
        assert_eq!(personality_layer_name("My Style"), "personality-my-style");
        assert_eq!(
            personality_layer_name("Terminal  Professional"),
            "personality-terminal-professional"
        );
    }

    #[test]
    fn ide_snapshot_without_lsp_mentions_config_and_no_fake_toggle() {
        // 诚实原则:引擎没有运行时启停 LSP 的 Op,/ide 不得伪造开关。
        let state = UiState::default();
        let text = format_ide_snapshot(&state);
        assert!(text.contains("not supported"), "{text}");
        assert!(text.contains("[lsp_servers]"), "{text}");
        assert!(text.contains("/lsp"), "{text}");
    }

    #[test]
    fn ide_snapshot_with_registry_shows_diagnostics() {
        let mut state = UiState::default();
        state.lsp_diagnostics = Some(std::sync::Arc::new(zhuye_lsp::DiagnosticRegistry::new()));
        let text = format_ide_snapshot(&state);
        assert!(text.contains("0 docs, 0 entries cached"), "{text}");
        assert!(text.contains("not supported"), "{text}");
    }
}

#[cfg(test)]
mod split_overlay_tests {
    use super::*;

    /// F49:open_split_overlay 用最近 2 个子代理的快照填充 transcript 槽,
    /// 并标记 split_view_active;空注册表 → 诚实空态行,不伪造双栏。
    #[test]
    fn open_split_overlay_renders_snapshot_from_split_feeds() {
        let mut state = UiState::default();
        state
            .split_feeds
            .push_progress("c1", "explorer", "reading src/lib.rs");
        state
            .split_feeds
            .push_progress("c1", "explorer", "found the bug");
        state
            .split_feeds
            .push_progress("c2", "tester", "cargo test ✓");
        state.split_feeds.apply_status(&[
            adapter::SubagentView {
                id: "c1".into(),
                role: "explorer".into(),
                running: true,
                current_tool: Some("Read".into()),
                iteration: 2,
                total_tokens: 100,
            },
            adapter::SubagentView {
                id: "c2".into(),
                role: "tester".into(),
                running: true,
                current_tool: None,
                iteration: 1,
                total_tokens: 50,
            },
        ]);
        open_split_overlay(&mut state);
        assert!(state.split_view_active, "split flag set");
        let pager = state.transcript.expect("transcript holds split snapshot");
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(s.contains("SNAPSHOT"), "诚实标注快照: {s}");
        assert!(s.contains("[explorer]"), "左栏 role: {s}");
        assert!(s.contains("[tester]"), "右栏 role: {s}");
        assert!(s.contains("found the bug"), "左栏最近输出: {s}");
        assert!(s.contains("cargo test ✓"), "右栏最近输出: {s}");
    }

    #[test]
    fn open_split_overlay_without_subagents_shows_empty_state() {
        let mut state = UiState::default();
        open_split_overlay(&mut state);
        assert!(state.split_view_active);
        let pager = state.transcript.expect("split transcript opened");
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(
            s.contains("no subagent activity"),
            "空态说明(不伪造双栏): {s}"
        );
    }

    /// 快照只取最近 2 个子代理(即使注册表里有 3 个)。
    #[test]
    fn open_split_overlay_takes_only_last_two_active_feeds() {
        let mut state = UiState::default();
        for (id, line) in [("c1", "one"), ("c2", "two"), ("c3", "three")] {
            state
                .split_feeds
                .push_progress(id, format!("role-{id}").as_str(), line);
        }
        open_split_overlay(&mut state);
        let pager = state.transcript.expect("split transcript opened");
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(s.contains("three"), "最新 feed 可见: {s}");
        assert!(!s.contains("[role-c1]"), "只取最近 2 个: {s}");
    }

    #[test]
    fn format_ps_notice_merges_recorded_and_live_tasks() {
        // 空队列给出简洁提示；已排空终态记录（bg_tasks）与队列活跃任务应合并去重展示。
        assert_eq!(format_ps_notice(&[], &[]), "/ps: no background tasks.");

        let recorded = vec![
            crate::events::BackgroundTaskView {
                task_id: "bg-1".into(),
                kind: "bash".into(),
                command: "sleep 10".into(),
                status: crate::events::BgTaskStatus::Running,
                exit_code: None,
                elapsed_ms: 5,
                output_preview: None,
                auto_wake: false,
            },
            crate::events::BackgroundTaskView {
                task_id: "bg-2".into(),
                kind: "bash".into(),
                command: "echo done".into(),
                status: crate::events::BgTaskStatus::Completed,
                exit_code: Some(0),
                elapsed_ms: 250,
                output_preview: Some("done".into()),
                auto_wake: true,
            },
        ];
        let live = vec![zhuye_core::background_tasks::BackgroundTask {
            id: "bg-1".into(),
            kind: "bash".into(),
            payload: "sleep 10".into(),
            status: zhuye_core::background_tasks::BackgroundTaskStatus::Running,
            result: None,
            exit_code: None,
            started_at_ms: 1000,
            finished_at_ms: Some(1400),
            notify_on_finish: true,
            delivered: false,
        }];
        let out = format_ps_notice(&recorded, &live);
        assert!(out.contains("2 total, 1 active"), "计数摘要: {out}");
        assert!(out.contains("[bg-1] running"), "活跃任务: {out}");
        assert!(out.contains("400ms"), "队列实时耗时应覆盖旧投影: {out}");
        assert!(
            out.contains("[bg-2] completed exit=0"),
            "已排空终态保留: {out}"
        );
    }
}
