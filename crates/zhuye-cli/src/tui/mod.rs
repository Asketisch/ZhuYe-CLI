//! 稳定上游风格聊天事件循环，连接到 ZhuYeThread。
//!
//! 在**主屏幕**上镜像上游的「内联视口」渲染模型：
//!
//! - 已提交历史 → 通过 `insert_history_lines` 进入原生 scrollback
//! - 底部视口 → 流式 + 编辑器 + 状态栏（每帧差分重绘）
//! - 视口扩缩遵循上游 `Tui::draw`：`scroll_region_up` + `clear_for_viewport_change`

mod conversion;
mod key_router;
mod layout;
mod overlay;
mod render;
mod slash_exec;
mod submission;

use crate::TuiArgs;
use crate::adapter::{self, UiEvent, UiEventKind, UiHistoryItem};
use crate::events::{LocalOverlay, UiState};
use crate::history_render;
use crate::term::terminal::{TerminalGuard, poll_event};
#[cfg(test)]
use crate::term::viewport::live_region_height;
use crate::term::viewport::prepare_bottom_viewport;
use crate::tui_core::history_cell::HistoryCell;
use crate::tui_core::insert_history::insert_history_lines;
use crate::tui_core::tui::FrameRequester;
use crossterm::event::Event;
use crossterm::terminal::size as term_size;
use layout::BottomStackLayout;
use ratatui::text::Line;
use std::env;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;
use std::time::Instant;
use submission::{spawn_submission, spawn_user_text_submission};
use tokio::sync::{broadcast, mpsc};
use zhuye_core::AgentThread;
use zhuye_protocol::ContentBlock;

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
    state.palette = crate::term::theme::resolve_startup();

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
        let mut s = tasks.lock();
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
        let mut s = tasks.lock();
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
        let mut s = tasks.lock();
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
                for group in crate::views::routing_status::update_drained_groups(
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
        match zhuye_config::ConfigWatcher::spawn(path.clone(), runtime.watcher_seed_config.clone())
        {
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
                        lsp_manager: runtime.lsp_manager.clone(),
                        tools: runtime.tools.clone(),
                        plugin_runtime: Some(runtime.plugin_runtime.clone()),
                        hook_engine: Some(runtime.hook_engine.clone()),
                        lifecycle_tx: runtime.lifecycle_tx.clone(),
                        plugin_overrides: runtime.plugin_overrides.clone(),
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
    state.plugin_capabilities = Some(thread.plugin_capabilities());
    state.persistent_permissions = runtime.persistent_permissions.clone();
    // v1.x:LSP 诊断注册表 —— `/lsp` 读它展示语言服务诊断状态。
    state.lsp_diagnostics = runtime.lsp_manager.as_ref().map(|m| m.diagnostics());
    // 引擎运行时共享句柄：agent 定义名、skills 目录、memory store 与 hook 引擎。
    state.agent_name = runtime.agent_name.clone();
    state.skills_catalog = Some(runtime.skills_catalog.clone());
    state.memory_store = Some(runtime.memory_store.clone());
    state.hook_engine = Some(runtime.hook_engine.clone());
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
    crate::term::terminal::set_terminal_title(&initial_title);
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

    // 启动期 `--prompt` 与 `--image` 接入：
    // - 给出 `--prompt` 时：若同时附带 `--image` 则一并拼为多模态首轮提交，
    //   否则走插件命令展开 + 纯文本首轮提交；
    // - 仅给 `--image` 无 `--prompt` 时：把图片预挂载到 composer，用户补完文本回车即可发送。
    let initial_prompt = args
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(prompt_text) = initial_prompt {
        if runtime.initial_images.is_empty() {
            state
                .history
                .push(adapter::UiHistoryItem::User(prompt_text.clone()));
            spawn_user_text_submission(&thread, &event_tx, &state.plugin_runtime, prompt_text);
        } else {
            let mut items = vec![zhuye_protocol::UserInputItem::Text {
                text: prompt_text.clone(),
            }];
            let mut names = Vec::with_capacity(runtime.initial_images.len());
            for p in &runtime.initial_images {
                items.push(zhuye_protocol::UserInputItem::LocalImage { path: p.clone() });
                names.push(
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| p.display().to_string()),
                );
            }
            state.history.push(adapter::UiHistoryItem::User(format!(
                "{prompt_text}  [🖼 {}]",
                names.join(", ")
            )));
            spawn_submission(
                &thread,
                &event_tx,
                zhuye_protocol::Submission::user_input_items(items),
            );
        }
    } else if !runtime.initial_images.is_empty() {
        for p in &runtime.initial_images {
            let _ = state.composer.attach_image_path(p.clone());
        }
        key_router::flush_composer_notices(&mut state);
    }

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
        state.background_tasks.lock().spawn_blocking(move || {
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

    const FRAME_COALESCE_INTERVAL: Duration = Duration::from_millis(16);
    let mut dirty = true;
    let mut last_draw_at = Instant::now() - FRAME_COALESCE_INTERVAL;
    let mut coalesce_deadline: Option<tokio::time::Instant> = None;
    let mut last_title_key: Option<(String, zhuye_protocol::PermissionMode, Option<String>)> = None;
    let (mut width, mut height) = term_size().unwrap_or((80, 24));
    let mut input_closed = false;

    'main: loop {
        // ── 1. 排空代理事件（若有事件到达才查询终端尺寸）─────────────────
        let mut notify_triggers = history_render::notify::NotifyTriggers::new();
        if let Ok(first_ev) = event_rx.try_recv() {
            (width, height) = term_size().unwrap_or((width, height));
            let wrap_width = width.max(2).saturating_sub(2);
            apply_single_ui_event(
                &mut state,
                first_ev,
                wrap_width,
                &mut pending_history_lines,
                &mut notify_triggers,
            );
            dirty = true;
            while let Ok(ui_event) = event_rx.try_recv() {
                apply_single_ui_event(
                    &mut state,
                    ui_event,
                    wrap_width,
                    &mut pending_history_lines,
                    &mut notify_triggers,
                );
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

        if flush_paste_burst_state(&mut state) {
            dirty = true;
        }

        // ── /loop 调度:到点则把 command 当作一次 user input 提交给 agent。 ──
        if let Some(ls) = state.loop_state.as_mut()
            && Instant::now() >= ls.next_fire
        {
            let command = ls.command.clone();
            let interval = ls.interval_secs;
            ls.next_fire = Instant::now() + Duration::from_secs(interval);
            state
                .history
                .push(adapter::UiHistoryItem::User(command.clone()));
            spawn_user_text_submission(&thread, &event_tx, &state.plugin_runtime, command);
            dirty = true;
        }

        if dirty || state.needs_terminal_reflow || state.history_tail < state.history.len() {
            (width, height) = term_size().unwrap_or((width, height));
            let wrap_width = width.max(2).saturating_sub(2);

            // Plan 审批弹窗 / mode 段可能因事件改变 → 同步 composer 占位符（带去重）。
            sync_plan_mode_visuals(&mut state);
            // 终端标题仅在关键要素变更时才重算并按需写入 OSC。
            {
                let active_model = state.status_model.as_deref().unwrap_or(&status_model);
                let title_unchanged = last_title_key.as_ref().is_some_and(|(m, pm, ct)| {
                    m == active_model && *pm == state.permission_mode && *ct == state.custom_title
                });
                if !title_unchanged {
                    let title = terminal_title_for(
                        active_model,
                        &status_cwd,
                        status_git_branch.as_deref(),
                        state.permission_mode,
                        state.custom_title.as_deref(),
                    );
                    if title != last_title {
                        crate::term::terminal::set_terminal_title(&title);
                        last_title = title;
                    }
                    last_title_key = Some((
                        active_model.to_string(),
                        state.permission_mode,
                        state.custom_title.clone(),
                    ));
                }
            }

            // ── 2. 同步流式宽度 + reflow 兜底 ─────────────────────────────
            state.sync_stream_width(width);
            if state.needs_terminal_reflow {
                state.history_tail = 0;
                pending_history_lines.clear();
            }
            while state.history_tail < state.history.len() {
                pending_history_lines.extend(history_render::history_item_to_lines(
                    &state.history[state.history_tail],
                    wrap_width,
                    &state.cwd,
                ));
                state.history_tail += 1;
            }

            // ── 3. HUD(identity + 增量缓存 metrics) ───────────────────────
            tick_frame = tick_frame.wrapping_add(1);
            let model_for_hud = state.status_model.as_deref().unwrap_or(&status_model);
            state.status_line = Some(history_render::statusline::render_identity_line(
                &state.palette,
                state.busy,
                tick_frame,
                model_for_hud,
                &status_cwd,
                status_git_branch.as_deref(),
                state.pending.approval.is_some(),
                &state.context_usage,
                state.vim_enabled,
                state.permission_mode,
                state.pending.plan_enter_request.is_some(),
                crate::term::terminal::screen_reader_enabled(),
            ));
            refresh_metrics_line_cached(&mut state);

            // ── 4/5. 同步帧绘制（alt-screen overlay / fullscreen / inline）─
            let screen_size = ratatui::layout::Size::new(width, height);
            if state
                .overlay
                .as_ref()
                .is_some_and(LocalOverlay::is_alt_screen)
            {
                let _ = guard.enter_alt_screen();
                guard.sync_frame(|terminal| {
                    terminal.draw_with_screen_size(screen_size, |frame| {
                        overlay::render_alt_screen_overlay(frame, &mut state, width)
                    })
                })?;
            } else {
                let _ = guard.leave_alt_screen();
                let (live_text_lines, live_h) = render::compute_live_region(&mut state, width);
                let stack = BottomStackLayout::compute(&state, width, height, live_h);

                if fullscreen {
                    pending_history_lines.clear();
                    state.needs_terminal_reflow = false;
                    guard.sync_frame(|terminal| {
                        terminal.draw_with_screen_size(screen_size, |frame| {
                            render::draw_fullscreen_with_stack(
                                frame,
                                &mut state,
                                &stack,
                                live_text_lines,
                            )
                        })
                    })?;
                } else {
                    let desired = stack.inline_viewport_height(height);
                    guard.sync_frame(|terminal| {
                        if state.needs_terminal_reflow {
                            terminal.clear_scrollback_and_visible_screen_ansi()?;
                            state.needs_terminal_reflow = false;
                        }
                        terminal.set_known_screen_size(screen_size);
                        prepare_bottom_viewport(terminal, width, height, desired)?;

                        if !pending_history_lines.is_empty() {
                            let lines = std::mem::take(&mut pending_history_lines);
                            insert_history_lines(terminal, lines)?;
                        }

                        terminal.draw_with_screen_size(screen_size, |frame| {
                            render::draw_with_stack(frame, &mut state, &stack, live_text_lines)
                        })?;
                        Ok(())
                    })?;
                }
            }

            dirty = false;
            coalesce_deadline = None;
            last_draw_at = Instant::now();
        }

        if is_first {
            is_first = false;
            continue;
        }

        // ── 6. 脏标志驱动等待：空闲不重绘；流式增量最多合并 16ms ──────────
        let paste_delay =
            crate::tui_core::public_widgets::composer_input::ComposerInput::recommended_flush_delay(
            );
        let mut paste_deadline = state
            .composer
            .is_in_paste_burst()
            .then(|| tokio::time::Instant::from_std(Instant::now() + paste_delay));

        while !dirty {
            let next_deadline = match (coalesce_deadline, paste_deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            tokio::select! {
                maybe_tick = input_rx.recv(), if !input_closed => {
                    match maybe_tick {
                        Some(InputTick::Event(event)) => {
                            if key_router::handle_event(
                                event,
                                &mut state,
                                &mut guard,
                                &thread,
                                &event_tx,
                                &_frame_requester,
                                fullscreen,
                            )? {
                                break 'main;
                            }
                            for _ in 0..63 {
                                match input_rx.try_recv() {
                                    Ok(InputTick::Event(next_ev)) => {
                                        if key_router::handle_event(
                                            next_ev,
                                            &mut state,
                                            &mut guard,
                                            &thread,
                                            &event_tx,
                                            &_frame_requester,
                                            fullscreen,
                                        )? {
                                            break 'main;
                                        }
                                    }
                                    Ok(InputTick::Tick) => {}
                                    Ok(InputTick::TerminalDead(msg)) => {
                                        anyhow::bail!("终端输入流失效: {msg}");
                                    }
                                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                                        input_closed = true;
                                        break;
                                    }
                                }
                            }
                            dirty = true;
                            coalesce_deadline = None;
                        }
                        // 心跳:在活跃 spinner / 到点 / 粘贴突发刷新落盘时触发重绘。
                        Some(InputTick::Tick) => {
                            if state.busy && !crate::term::terminal::screen_reader_enabled() {
                                dirty = true;
                            }
                            if flush_paste_burst_state(&mut state) {
                                dirty = true;
                                paste_deadline = None;
                            }
                            if let Some(ls) = state.loop_state.as_ref()
                                && Instant::now() >= ls.next_fire
                            {
                                dirty = true;
                            }
                        }
                        // 终端失效:带错误退出,TerminalGuard Drop 恢复终端状态。
                        Some(InputTick::TerminalDead(msg)) => {
                            anyhow::bail!("终端输入流失效: {msg}");
                        }
                        None => {
                            input_closed = true;
                        }
                    }
                }
                Some(ui_event) = event_rx.recv() => {
                    (width, height) = term_size().unwrap_or((width, height));
                    let wrap_width = width.max(2).saturating_sub(2);
                    let mut triggers = history_render::notify::NotifyTriggers::new();
                    let mut all_delta = is_coalesceable_delta(&ui_event.kind);
                    apply_single_ui_event(
                        &mut state,
                        ui_event,
                        wrap_width,
                        &mut pending_history_lines,
                        &mut triggers,
                    );
                    for _ in 0..255 {
                        let Ok(next_ev) = event_rx.try_recv() else {
                            break;
                        };
                        all_delta &= is_coalesceable_delta(&next_ev.kind);
                        apply_single_ui_event(
                            &mut state,
                            next_ev,
                            wrap_width,
                            &mut pending_history_lines,
                            &mut triggers,
                        );
                    }
                    if let Some(msg) = triggers.message_with(state.notify_section.as_ref()) {
                        history_render::notify::notify(&mut notifier, &msg);
                    }
                    if all_delta
                        && state.overlay.is_none()
                        && !state.needs_terminal_reflow
                        && last_draw_at.elapsed() < FRAME_COALESCE_INTERVAL
                    {
                        coalesce_deadline.get_or_insert_with(|| {
                            tokio::time::Instant::from_std(last_draw_at + FRAME_COALESCE_INTERVAL)
                        });
                    } else {
                        dirty = true;
                        coalesce_deadline = None;
                    }
                }
                _ = draw_rx.recv() => {
                    dirty = true;
                    coalesce_deadline = None;
                }
                _ = async {
                    match next_deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending().await,
                    }
                } => {
                    if coalesce_deadline.is_some_and(|d| next_deadline == Some(d)) {
                        coalesce_deadline = None;
                        dirty = true;
                    }
                    if paste_deadline.is_some_and(|d| next_deadline == Some(d)) {
                        paste_deadline = None;
                        if flush_paste_burst_state(&mut state) {
                            dirty = true;
                        } else if state.composer.is_in_paste_burst() {
                            paste_deadline = Some(tokio::time::Instant::from_std(
                                Instant::now() + paste_delay,
                            ));
                        }
                    }
                }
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
    state.background_tasks.lock().abort_all();
    Ok(())
}

#[inline]
fn flush_paste_burst_state(state: &mut UiState) -> bool {
    if !state.composer.is_in_paste_burst() {
        return false;
    }
    let flushed = state.composer.flush_paste_burst_if_due();
    let mut has_notice = false;
    for msg in state.composer.take_notices() {
        state.history.push(adapter::UiHistoryItem::Notice(msg));
        has_notice = true;
    }
    flushed || has_notice
}

#[inline]
fn is_coalesceable_delta(kind: &UiEventKind) -> bool {
    matches!(
        kind,
        UiEventKind::AgentDelta(_)
            | UiEventKind::Thinking(_)
            | UiEventKind::ToolOutputDelta { .. }
            | UiEventKind::ToolArgsDelta { .. }
    )
}

fn apply_single_ui_event(
    state: &mut UiState,
    ui_event: UiEvent,
    wrap_width: u16,
    pending_history_lines: &mut Vec<Line<'static>>,
    notify_triggers: &mut history_render::notify::NotifyTriggers,
) {
    notify_triggers.observe(&ui_event.kind);
    let extra = adapter::apply_event(state, ui_event);
    pending_history_lines.extend(extra);
    // 即时补齐：本事件刚 push 进 state.history 的项（如 ToolCall）立刻渲染成行追加到
    // pending，与前后 AgentDelta 的流式行按真实时间顺序交错。
    while state.history_tail < state.history.len() {
        pending_history_lines.extend(history_render::history_item_to_lines(
            &state.history[state.history_tail],
            wrap_width,
            &state.cwd,
        ));
        state.history_tail += 1;
    }
    let trimmed = adapter::trim_history_with_count(&mut state.history, &mut state.history_tail);
    if trimmed > 0 {
        state.history_trimmed_total = state.history_trimmed_total.saturating_add(trimmed as u64);
    }
}

fn refresh_metrics_line_cached(state: &mut UiState) {
    let len = state.history.len();
    let cache = &state.metrics_cache;
    if cache.palette == Some(state.palette)
        && cache.epoch == state.history_epoch
        && cache.trimmed_total == state.history_trimmed_total
        && state.metrics_line.is_some()
        && cache.scanned_len <= len
    {
        let has_new_tool = state.history[cache.scanned_len..]
            .iter()
            .any(|item| matches!(item, UiHistoryItem::ToolCall { .. }));
        state.metrics_cache.scanned_len = len;
        if !has_new_tool {
            return;
        }
    }
    state.metrics_line = Some(history_render::statusline::render_metrics_line(
        &state.palette,
        &state.history,
    ));
    state.metrics_cache.palette = Some(state.palette);
    state.metrics_cache.scanned_len = len;
    state.metrics_cache.epoch = state.history_epoch;
    state.metrics_cache.trimmed_total = state.history_trimmed_total;
}

/// 构造终端标签页标题。
///
/// 格式:`[<custom_title> · ]ZhuYe · <model> · [<mode>] · git:(<branch>)`,mode 为 `Auto` 时省略。
/// 主循环每帧比对,只在真的变了才重发 OSC 序列。
pub(crate) fn terminal_title_for(
    model: &str,
    cwd: &str,
    git_branch: Option<&str>,
    permission_mode: zhuye_protocol::PermissionMode,
    custom_title: Option<&str>,
) -> String {
    let mut title = String::with_capacity(64);
    if let Some(custom) = custom_title.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = write!(title, "{custom} · ZhuYe · {model}");
    } else {
        let _ = write!(title, "ZhuYe · {model}");
    }
    if permission_mode != zhuye_protocol::PermissionMode::Auto {
        let _ = write!(title, " · [{permission_mode:?}]");
    }
    if let Some(branch) = git_branch {
        let _ = write!(title, " · git:({branch})");
    } else if !cwd.is_empty() {
        // 非 git 仓库时用目录名,让多个标签页仍可区分。
        if let Some(name) = std::path::Path::new(cwd).file_name() {
            let _ = write!(title, " · {}", name.to_string_lossy());
        } else {
            let _ = write!(title, " · {cwd}");
        }
    }
    title
}

/// 同步 plan 模式的可见反馈:composer 占位符（权限模式未变化时跳过重设）。
fn sync_plan_mode_visuals(state: &mut UiState) {
    if state.last_placeholder_mode == Some(state.permission_mode) {
        return;
    }
    use zhuye_protocol::PermissionMode as Pm;
    let placeholder = match state.permission_mode {
        Pm::Plan => "describe the task or /exit-plan to leave plan mode",
        _ => "Send a message… (shift+enter for newline)",
    };
    state.composer.set_placeholder(placeholder.to_string());
    state.last_placeholder_mode = Some(state.permission_mode);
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

// ── 事件转换与内容格式化（外移子模块） ──

#[cfg(test)]
mod draw_tests {
    use super::*;
    use crate::term::viewport::prepare_bottom_viewport;
    use crate::tui_core::custom_terminal::Terminal as ZhuyeTerminal;
    use crate::tui_core::test_backend::VT100Backend;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use key_router::{QuestionPanelAction, question_panel_key};
    use overlay::{centered_rect, derive_diff_path, open_diff_overlay};
    use ratatui::layout::Rect;
    use render::{compute_live_region, draw, draw_fullscreen};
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
        state.pending.question = Some(crate::events::QuestionPromptState::new(
            "req-1".into(),
            vec![panel_question(false)],
        ));
        state.pending.ask_user = Some(crate::events::AskUserPendingState {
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
            &crate::term::theme::Palette::DARK,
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
        use crate::slash::{SlashCommandId, SlashParseResult, parse_slash};
        assert!(matches!(
            parse_slash("/clear"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Clear
        ));
        assert!(matches!(
            parse_slash("/help"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Help
        ));
        assert!(matches!(
            parse_slash("/exit"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Exit
        ));
    }

    #[test]
    fn slash_diff_opens_overlay() {
        use crate::slash::{SlashCommandId, SlashParseResult, parse_slash};
        assert!(matches!(
            parse_slash("/diff"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Diff
        ));
    }

    #[test]
    fn slash_tasks_opens_overlay() {
        use crate::slash::{SlashCommandId, SlashParseResult, parse_slash};
        assert!(matches!(
            parse_slash("/tasks"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Tasks
        ));
        assert!(matches!(
            parse_slash("/agents"),
            SlashParseResult::Command(c) if c.id == SlashCommandId::Tasks
        ));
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
        let Some(crate::events::LocalOverlay::Diff(pager)) = state.overlay else {
            panic!("diff overlay opened");
        };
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
        let Some(crate::events::LocalOverlay::Diff(pager)) = state.overlay else {
            panic!("diff overlay opened");
        };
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
        assert!(
            state.pending.plan_approval.is_some(),
            "plan_approval 应打开"
        );
        let pa = state.pending.plan_approval.as_ref().unwrap();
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
        state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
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
        assert!(
            state.pending.plan_approval.is_none(),
            "approve 后弹窗应关闭"
        );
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
        state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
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
        assert!(state.pending.plan_approval.is_none(), "reject 后弹窗应关闭");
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
        state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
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
        state.pending.plan_enter_request = Some(crate::events::PlanEnterRequestState {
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
        state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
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
        state.pending.question = Some(QuestionPromptState::new(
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
            state.pending.question.as_ref().unwrap().selections[0],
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
        state.pending.question = Some(QuestionPromptState::new(
            "req-2".into(),
            vec![panel_question(true)],
        ));
        // 空格切换高亮项(默认高亮 0)。
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        // ↓ 到 1 再空格。
        question_panel_key(key(KeyCode::Down), &mut state);
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        assert_eq!(
            state.pending.question.as_ref().unwrap().selections[0],
            vec![0, 1]
        );
        // 再次空格取消高亮项。
        question_panel_key(key(KeyCode::Char(' ')), &mut state);
        assert_eq!(
            state.pending.question.as_ref().unwrap().selections[0],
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
        state.pending.question = Some(QuestionPromptState::new(
            "req-3".into(),
            vec![panel_question(false), panel_question(false)],
        ));
        question_panel_key(key(KeyCode::Char('1')), &mut state);
        // 第一题 Enter → 前进到第二题(不提交)。
        assert!(matches!(
            question_panel_key(key(KeyCode::Enter), &mut state),
            QuestionPanelAction::None
        ));
        assert_eq!(state.pending.question.as_ref().unwrap().current, 1);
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
        state.pending.question = Some(QuestionPromptState::new(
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
        state.pending.question = Some(QuestionPromptState::new(
            "req-5".into(),
            vec![panel_question(false)],
        ));
        // 选项只有 3 个:按 9 不应选中也不应 panic。
        assert!(matches!(
            question_panel_key(key(KeyCode::Char('9')), &mut state),
            QuestionPanelAction::None
        ));
        assert!(state.pending.question.as_ref().unwrap().selections[0].is_empty());
    }
}
