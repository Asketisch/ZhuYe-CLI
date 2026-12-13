//! 键盘、鼠标、粘贴与终端尺寸事件分层路由。
//!
//! 严格按以下五层优先级自上而下分发，每层显式决定是否消费事件，防止穿透：
//! 1. `LocalOverlay`（alt-screen 分页器 / 居中 picker / rewind 确认框，任意 `Nop` 一律吞键）；
//! 2. 全局快捷键（保留 `Ctrl+T` 在 `pending` 挂起时打开 transcript 的合法并存能力）；
//! 3. `PendingInteractions`（结构化问答 / ask_user / plan 审批 / plan 进入 / 工具审批）；
//! 4. `LocalConfirm`（clear / archive / delete 的 `y/n` 二次确认）；
//! 5. `ComposerInput` 文本编辑与提交。

use super::layout::BottomStackLayout;
use super::overlay;
use super::slash_exec;
use super::submission::{
    emit_op, spawn_submission, spawn_user_text_submission, submit_prompt_action,
};
use crate::adapter::{UiEvent, UiHistoryItem};
use crate::events::{LocalConfirm, LocalOverlay, UiState};
use crate::term::keymap::{self, ExitKeyAction, KeyAction};
use crate::term::terminal::{TerminalGuard, is_exit_key};
use crate::tui_core::public_widgets::composer_input::ComposerAction;
use crate::tui_core::tui::FrameRequester;
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
};
use ratatui::layout::Rect;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use zhuye_core::AgentThread;

const QUIT_DOUBLE_PRESS_WINDOW: Duration = Duration::from_millis(1500);

/// 键盘路由对终端后端的最小抽象，使 `handle_event` / `handle_key` 能在无真实 TTY 下直接单测。
pub(crate) trait TerminalOps {
    fn viewport_and_screen(&self) -> (Rect, (u16, u16));
    fn leave_alt_screen(&mut self) -> std::io::Result<()>;
    fn clear_scrollback_and_visible_screen(&mut self) -> anyhow::Result<()>;
    fn run_external_editor(&mut self, draft: &str) -> anyhow::Result<String>;
}

impl TerminalOps for TerminalGuard {
    fn viewport_and_screen(&self) -> (Rect, (u16, u16)) {
        // `ZhuyeTerminal` 需要 &mut 引用无实质副作用；这里读公共字段仅需 &mut，
        // 故将 viewport_area/screen_size 直接从内部读取（见 TerminalGuard getter）。
        (self.viewport_area(), self.last_screen_size())
    }

    fn leave_alt_screen(&mut self) -> std::io::Result<()> {
        TerminalGuard::leave_alt_screen(self)
    }

    fn clear_scrollback_and_visible_screen(&mut self) -> anyhow::Result<()> {
        self.terminal().clear_scrollback_and_visible_screen_ansi()?;
        Ok(())
    }

    fn run_external_editor(&mut self, draft: &str) -> anyhow::Result<String> {
        let was_alt = self.is_alt_screen();
        let _ = self.suspend_alt_screen();
        let _ = crossterm::terminal::disable_raw_mode();

        let result =
            crate::tui_core::external_editor::run_editor(draft).map_err(|e| anyhow::anyhow!("{e}"));

        let _ = crossterm::terminal::enable_raw_mode();
        if was_alt {
            let _ = self.enter_alt_screen();
        }
        result
    }
}

/// 顶层终端事件路由；返回 `Ok(true)` 表示应退出事件循环。
pub(crate) fn handle_event<T: TerminalOps>(
    event: Event,
    state: &mut UiState,
    guard: &mut T,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    frame_requester: &FrameRequester,
    fullscreen: bool,
) -> anyhow::Result<bool> {
    if let Event::Mouse(mouse) = &event {
        let (viewport, screen) = guard.viewport_and_screen();
        return match mouse_to_synthetic_key(mouse, state, viewport, screen) {
            Some(synthetic) => handle_event(
                synthetic,
                state,
                guard,
                thread,
                event_tx,
                frame_requester,
                fullscreen,
            ),
            None => Ok(false),
        };
    }

    if let Event::Resize(_, _) = &event {
        state.needs_terminal_reflow = true;
        return Ok(false);
    }

    if let Event::Paste(text) = &event {
        let text = text.replace('\r', "\n");
        if state.overlay.is_none() {
            state.composer.handle_paste(text);
            flush_composer_notices(state);
        }
        return Ok(false);
    }

    let Event::Key(key) = event else {
        return Ok(false);
    };

    // ── 第 1 层：LocalOverlay（alt-screen 分页器 与 居中 picker）独占消费 ──
    if let Some(ref overlay_ref) = state.overlay {
        if overlay_ref.is_alt_screen() {
            if is_exit_key(key) {
                return Ok(true);
            }
            if (key.code == KeyCode::Char('t') && key.modifiers.contains(KeyModifiers::CONTROL))
                || key.code == KeyCode::Esc
            {
                state.overlay = None;
                guard.leave_alt_screen()?;
                return Ok(false);
            }
            overlay::overlay_scroll_key(state, key.code);
            return Ok(false);
        }

        // Centered picker / modal：Release 直接吞掉；首次 Ctrl+C 关闭 picker 并记时，
        // 1.5s 内再次 Ctrl+C 直接退出；其余任何按键（含 Nop）一律不向下泄漏到 composer。
        if key.kind == KeyEventKind::Release {
            return Ok(false);
        }
        if is_exit_key(key) {
            let now = Instant::now();
            let second_press = state
                .last_quit_press
                .map(|t| now.duration_since(t) <= QUIT_DOUBLE_PRESS_WINDOW)
                .unwrap_or(false);
            if second_press {
                state.last_quit_press = None;
                return Ok(true);
            }
            state.last_quit_press = Some(now);
        }
        handle_centered_overlay_key(key, state, thread, event_tx);
        return Ok(false);
    }
    state.last_quit_press = None;

    // ── 第 2 层：全局快捷键（保留 pending 挂起期间 Ctrl+T 查上下文能力）──
    if fullscreen && !state.pending.has_blocking_approval_bar() && state.pending.question.is_none()
    {
        match key.code {
            KeyCode::PageUp => {
                state.history_scroll_offset = state.history_scroll_offset.saturating_add(10);
                return Ok(false);
            }
            KeyCode::PageDown => {
                state.history_scroll_offset = state.history_scroll_offset.saturating_sub(10);
                return Ok(false);
            }
            _ => {}
        }
    }

    if is_exit_key(key) && state.busy {
        let now = Instant::now();
        let second_press = state
            .last_quit_press
            .map(|t| now.duration_since(t) <= QUIT_DOUBLE_PRESS_WINDOW)
            .unwrap_or(false);
        state.last_quit_press = Some(now);
        match keymap::exit_key_action(state.busy, second_press) {
            ExitKeyAction::Quit => {
                state.last_quit_press = None;
                return Ok(true);
            }
            ExitKeyAction::Interrupt => {
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::Interrupt { child_id: None },
                );
                state.history.push(UiHistoryItem::Notice(
                    "⏹ 已发送中断请求,正在停止当前回合… (再按 Ctrl-C 强制退出)".into(),
                ));
                return Ok(false);
            }
        }
    }

    if !is_exit_key(key)
        && key.code == KeyCode::Char('d')
        && key.modifiers.contains(KeyModifiers::CONTROL)
        && !key.modifiers.contains(KeyModifiers::SHIFT)
        && !state.composer.is_empty()
    {
        let _ = state.composer.input(key);
        flush_composer_notices(state);
        return Ok(false);
    }

    if let Some(action) = keymap::resolve_global_key(Event::Key(key)) {
        match action {
            KeyAction::Exit => return Ok(true),
            KeyAction::OpenTranscript => {
                overlay::open_transcript(state);
                return Ok(false);
            }
            KeyAction::CycleMode => {
                emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
                return Ok(false);
            }
            KeyAction::CopyLastReply => {
                if !state.pending.has_blocking_approval_bar() {
                    copy_last_reply(state);
                }
                return Ok(false);
            }
            KeyAction::OpenExternalEditor => {
                if !state.pending.has_blocking_approval_bar() {
                    open_external_editor(state, guard, frame_requester);
                }
                return Ok(false);
            }
            KeyAction::ForceRedraw => {
                frame_requester.schedule_frame();
                return Ok(false);
            }
            KeyAction::OpenDiff | KeyAction::ToggleDiffView => {
                if !state.pending.has_blocking_approval_bar() {
                    overlay::open_diff_overlay(state);
                }
                return Ok(false);
            }
        }
    }

    // 裸 Tab 在无 pending/overlay 遮挡且 composer 为空时循环权限模式（已在 LocalOverlay 之后，不劫持 statusline_picker Tab）。
    if key.code == KeyCode::Tab
        && key.modifiers == KeyModifiers::NONE
        && state.composer.is_empty()
        && !state.pending.has_blocking_approval_bar()
        && state.pending.question.is_none()
        && state.pending.ask_user.is_none()
        && state.pending.plan_enter_request.is_none()
    {
        emit_op(thread, event_tx, zhuye_protocol::Op::CyclePermissionMode);
        return Ok(false);
    }

    handle_key(key, state, guard, thread, event_tx)
}

/// 第 1b 层：分发居中 picker / confirm modal 按键；调用方保证随后 `return Ok(false)`（彻底杜绝 Nop 漏键）。
fn handle_centered_overlay_key(
    key: KeyEvent,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    match state.overlay.as_mut() {
        Some(LocalOverlay::CheckpointRewindConfirm { .. }) => {
            let is_cancel = matches!(
                key.code,
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc
            ) || (key.code == KeyCode::Char('c')
                && key.modifiers.contains(KeyModifiers::CONTROL));
            if is_cancel {
                state.overlay = None;
                return;
            }
            let confirm = matches!(
                key.code,
                KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter
            );
            if confirm {
                let Some(LocalOverlay::CheckpointRewindConfirm { sha }) = state.overlay.take()
                else {
                    return;
                };
                let short: String = sha.chars().take(8).collect();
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
                        state.history.push(UiHistoryItem::Notice(msg));
                    }
                    Err(e) => state.history.push(UiHistoryItem::Notice(format!(
                        "⏪ rewind to {short} failed: {e}"
                    ))),
                }
            }
        }
        Some(LocalOverlay::PromptPicker { selected, profiles }) => match key.code {
            KeyCode::Esc | KeyCode::Char('q') => state.overlay = None,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.overlay = None;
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
                    selection
                        .map(|selection| zhuye_protocol::PromptAction::SaveDefault { selection })
                } else {
                    Some(zhuye_protocol::PromptAction::Select { selection })
                };
                if let Some(action) = action {
                    submit_prompt_action(thread, action);
                }
                state.overlay = None;
            }
            _ => {}
        },
        Some(LocalOverlay::Checkpoint(o)) => {
            use crate::picker::checkpoint_overlay::{CheckpointAction, handle_key as cp_key};
            match cp_key(o, key) {
                CheckpointAction::Close => state.overlay = None,
                CheckpointAction::Create => match zhuye_git::create(&state.cwd, "") {
                    Ok(Some(cp)) => {
                        let short: String = cp.sha.chars().take(8).collect();
                        state.history.push(UiHistoryItem::Notice(format!(
                            "📸 checkpoint created: {short} ({})",
                            if cp.subject.is_empty() {
                                "no label".to_string()
                            } else {
                                cp.subject.clone()
                            }
                        )));
                        overlay::refresh_checkpoint_overlay(state);
                    }
                    Ok(None) => state.history.push(UiHistoryItem::Notice(
                        "📸 checkpoint: no changes to snapshot (working tree clean).".into(),
                    )),
                    Err(e) => state
                        .history
                        .push(UiHistoryItem::Notice(format!("📸 checkpoint failed: {e}"))),
                },
                CheckpointAction::Rewind(sha) => {
                    state.overlay = Some(LocalOverlay::CheckpointRewindConfirm { sha });
                }
                CheckpointAction::Copy(sha) => {
                    let short: String = sha.chars().take(8).collect();
                    match crate::tui_core::clipboard_copy::copy_to_clipboard(&sha) {
                        Ok(lease) => {
                            state.clipboard_lease = lease;
                            state.history.push(UiHistoryItem::Notice(format!(
                                "📋 sha copied: {short} (full sha in clipboard)"
                            )));
                        }
                        Err(e) => state.history.push(UiHistoryItem::Notice(format!(
                            "📋 sha copy failed ({e}): {short}"
                        ))),
                    }
                }
                CheckpointAction::Refresh => overlay::refresh_checkpoint_overlay(state),
                CheckpointAction::Nop => {}
            }
        }
        Some(LocalOverlay::ForkRewind(o)) => {
            use crate::picker::fork_rewind::{
                ForkRewindAction, ForkRewindMode, get_selected_text, get_selected_turn_id,
                handle_key as fr_key,
            };
            match fr_key(o, key) {
                ForkRewindAction::Close => state.overlay = None,
                ForkRewindAction::Confirm => {
                    let Some(LocalOverlay::ForkRewind(overlay)) = state.overlay.take() else {
                        return;
                    };
                    let text = get_selected_text(&overlay, &state.history);
                    match overlay.mode {
                        ForkRewindMode::Fork => {
                            let Some(parent_id) = state.session_id else {
                                state.history.push(UiHistoryItem::Error(
                                    "/fork: current session id unavailable (cannot fork).".into(),
                                ));
                                return;
                            };
                            let up_to = get_selected_turn_id(&overlay, &state.user_prompt_turns);
                            let branch = overlay
                                .fork_branch_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .unwrap_or("tui-fork");
                            let base = zhuye_rollout::path::default_base();
                            match zhuye_rollout::index::fork_with_history(
                                &base,
                                parent_id,
                                branch,
                                up_to.as_ref(),
                            ) {
                                Ok(child_id) => {
                                    let preview = text
                                        .map(|t| {
                                            let p: String = t.chars().take(50).collect();
                                            format!(" at prompt: {p}…")
                                        })
                                        .unwrap_or_default();
                                    state.history.push(UiHistoryItem::Notice(format!(
                                        "/fork: forked ({branch}){preview}\n  → {child_id}\n  Resume with: zhuye-cli --resume {child_id}"
                                    )));
                                }
                                Err(e) => state.history.push(UiHistoryItem::Error(format!(
                                    "/fork: failed to fork session {parent_id}: {e}"
                                ))),
                            }
                        }
                        ForkRewindMode::Rewind => {
                            if let Some(t) = text {
                                let target_turn =
                                    get_selected_turn_id(&overlay, &state.user_prompt_turns)
                                        .map(|id| id.to_string());
                                state.composer.clear();
                                state.composer.handle_paste(t);
                                emit_op(
                                    thread,
                                    event_tx,
                                    zhuye_protocol::Op::Rewind {
                                        to_turn_id: target_turn,
                                    },
                                );
                                state.history.push(UiHistoryItem::Notice(
                                    "/rewind: loaded prompt — edit and Enter to re-send.".into(),
                                ));
                            } else {
                                state.history.push(UiHistoryItem::Notice(
                                    "/rewind: selected prompt not found.".into(),
                                ));
                            }
                        }
                    }
                }
                ForkRewindAction::Nop => {}
            }
        }
        Some(LocalOverlay::CopyHistory(o)) => {
            use crate::picker::copy_history::{CopyHistoryAction, handle_key as ch_key};
            match ch_key(o, key) {
                CopyHistoryAction::Close => state.overlay = None,
                CopyHistoryAction::Copy => {
                    let Some(LocalOverlay::CopyHistory(overlay)) = state.overlay.take() else {
                        return;
                    };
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
                            state.history.push(UiHistoryItem::Notice(format!(
                                "/copy: copied reply {selected_n}/{total} ({} chars) to clipboard.",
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
                CopyHistoryAction::Nop => {}
            }
        }
        Some(LocalOverlay::SkillsHub(o)) => {
            use crate::picker::skills_hub::{SkillsHubAction, handle_key as sh_key};
            match sh_key(o, key) {
                SkillsHubAction::Close => state.overlay = None,
                SkillsHubAction::Reload => {
                    slash_exec::rescan_skills_and_extensions(state, thread, event_tx);
                    if let Some(LocalOverlay::SkillsHub(hub)) = state.overlay.as_mut() {
                        *hub = crate::picker::skills_hub::populate_from_catalog(
                            state.skills_catalog.as_deref(),
                        );
                    }
                }
                SkillsHubAction::Inspect => {
                    if let Some(skill) = o.skills.get(o.selected).cloned() {
                        state.history.push(UiHistoryItem::Notice(format!(
                            "/skills: {} {} · {}\n  source: {}",
                            skill.checkbox(),
                            skill.name,
                            skill.description,
                            skill.source
                        )));
                    }
                }
                SkillsHubAction::Nop => {}
            }
        }
        Some(LocalOverlay::ImagePicker(o)) => {
            use crate::picker::image_picker::{ImagePickerAction, handle_key as ip_key};
            match ip_key(o, key) {
                ImagePickerAction::Close => state.overlay = None,
                ImagePickerAction::Attach(path) => {
                    state.overlay = None;
                    if state.composer.attach_image_path(path.clone()) {
                        state.history.push(UiHistoryItem::Notice(format!(
                            "🖼  attached: {} (submitted with your next message)",
                            path.display()
                        )));
                    } else {
                        state.history.push(UiHistoryItem::Notice(format!(
                            "🖼  cannot attach {}: not a readable image file",
                            path.display()
                        )));
                    }
                }
                ImagePickerAction::Nop => {}
            }
        }
        Some(LocalOverlay::KeymapPicker(o)) => {
            use crate::picker::keymap_picker::{KeymapPickerAction, handle_key as kp_key};
            match kp_key(o, key) {
                KeymapPickerAction::Close => state.overlay = None,
                KeymapPickerAction::Nop => {}
            }
        }
        Some(LocalOverlay::StatuslinePicker(o)) => {
            use crate::picker::statusline_picker::{StatuslinePickerAction, handle_key as sp_key};
            match sp_key(o, key) {
                StatuslinePickerAction::Close => state.overlay = None,
                StatuslinePickerAction::Nop => {}
            }
        }
        Some(LocalOverlay::ThemePicker(o)) => {
            use crate::picker::theme_picker::{ThemePickerAction, handle_key as tp_key};
            match tp_key(o, key) {
                ThemePickerAction::Close => state.overlay = None,
                ThemePickerAction::Apply => {
                    let theme_id = o.themes.get(o.selected).map(|t| t.id.clone());
                    state.overlay = None;
                    if let Some(id) = theme_id {
                        state.palette = crate::term::theme::resolve(&id);
                        if let Err(e) = crate::term::theme::persist(&id) {
                            tracing::warn!(error = %e, theme = %id, "主题持久化失败");
                        }
                        let note = if crate::term::theme::no_color_env() {
                            format!(
                                "/theme: '{id}' selected, but NO_COLOR is set — rendering without color."
                            )
                        } else {
                            format!("/theme: switched to '{id}'.")
                        };
                        state.history.push(UiHistoryItem::Notice(note));
                    }
                }
                ThemePickerAction::Nop => {}
            }
        }
        _ => {}
    }
}

/// 第 3-5 层：`PendingInteractions`、`LocalConfirm`、busy `Esc` 中断与 `ComposerInput` 文本提交。
pub(crate) fn handle_key<T: TerminalOps>(
    key: KeyEvent,
    state: &mut UiState,
    guard: &mut T,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) -> anyhow::Result<bool> {
    // ── 第 3 层：PendingInteractions（引擎阻塞交互）──
    if state.pending.question.is_some() {
        match question_panel_key(key, state) {
            QuestionPanelAction::None => return Ok(false),
            QuestionPanelAction::Answer(answers, cancelled) => {
                if let Some(q) = state.pending.question.take() {
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::AskUserQuestionResponse {
                            id: q.request_id,
                            answers: zhuye_protocol::AskUserAnswer { answers },
                        },
                    );
                    let n = q.questions.len();
                    state.history.push(UiHistoryItem::Notice(if cancelled {
                        "问题面板已取消(全部题按未回答回送)。".into()
                    } else {
                        format!("已回答 {n} 个问题,agent 继续。")
                    }));
                }
                return Ok(false);
            }
        }
    }

    if state.pending.ask_user.is_some()
        && key.code == KeyCode::Esc
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        if let Some(pending) = state.pending.ask_user.take() {
            emit_op(
                thread,
                event_tx,
                zhuye_protocol::Op::AskUserInputResponse {
                    id: pending.request_id,
                    text: String::new(),
                },
            );
            state
                .history
                .push(UiHistoryItem::Notice("已取消回答(空文本回送)。".into()));
        }
        return Ok(false);
    }

    if let Some(handled) = handle_mcp_elicitation_key(key, state, thread, event_tx) {
        return Ok(handled);
    }

    if let Some(plan) = state.pending.plan_approval.clone() {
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
            // 含 Revise 在内全部乐观关闭：避免后端已取消但未发 InteractionResolved 时死锁弹窗。
            state.pending.plan_approval = None;
            return Ok(false);
        }
    }

    if let Some(req) = state.pending.plan_enter_request.clone() {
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
            state.pending.plan_enter_request = None;
            if matches!(choice, zhuye_protocol::PlanApprovalChoice::AutoMode) {
                state
                    .history
                    .push(UiHistoryItem::Notice("✓ Entering plan mode…".into()));
            }
            return Ok(false);
        }
    }

    if let Some(pending) = state.pending.approval.clone() {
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
            KeyCode::Char('s') | KeyCode::Char('S')
                if crate::views::approval_scope::is_bash_approval(&pending) =>
            {
                Some(zhuye_protocol::ReviewDecision::ApproveForSession)
            }
            _ => None,
        };
        let scoped_allow = matches!(key.code, KeyCode::Char('s') | KeyCode::Char('S'))
            && crate::views::approval_scope::is_bash_approval(&pending);
        if let Some(decision) = decision {
            let always_allow =
                matches!(decision, zhuye_protocol::ReviewDecision::ApproveForSession);
            let label = match decision {
                zhuye_protocol::ReviewDecision::Approve => "Approved",
                // S4 修订后批准:TUI 审批弹条暂无参数编辑入口(桌面端专用),
                // 该决策按构造不会从本通道产生;分支仅为穷尽匹配 + 兜底文案。
                zhuye_protocol::ReviewDecision::ApproveEdited { .. } => "Approved (edited)",
                zhuye_protocol::ReviewDecision::Deny { .. } => "Denied",
                zhuye_protocol::ReviewDecision::ApproveForSession => "Always allow",
                zhuye_protocol::ReviewDecision::RejectForSession { .. } => "Never ask again",
            };
            state.history.push(UiHistoryItem::Notice(format!(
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
                zhuye_protocol::ApprovalKind::Plan { .. } => {}
            }
            if always_allow {
                let tool_name = match &pending.kind {
                    zhuye_protocol::ApprovalKind::Tool { tool_name, .. } => Some(tool_name.clone()),
                    _ => None,
                };
                let scope = if scoped_allow {
                    crate::views::approval_scope::derive_allow_scope(&pending)
                } else {
                    crate::views::approval_scope::AllowScope::WholeTool
                };
                let shell_pattern = match &scope {
                    crate::views::approval_scope::AllowScope::ShellPattern(p) => Some(p.clone()),
                    crate::views::approval_scope::AllowScope::WholeTool => None,
                };
                if let (Some(store), Some(tool)) = (state.persistent_permissions.clone(), tool_name)
                {
                    state.background_tasks.lock().spawn(async move {
                        if let Err(e) = store
                            .add(zhuye_permissions::PermissionRule {
                                tool: tool.clone(),
                                action: zhuye_permissions::PermissionAction::Allow,
                                tool_glob: None,
                                shell_pattern,
                                resource_glob: None,
                            })
                            .await
                        {
                            tracing::warn!(error = %e, tool = %tool, "always-allow 规则持久化失败");
                        }
                    });
                    state.history.push(UiHistoryItem::Notice(format!(
                        "always-allow: persisted to ~/.zhuye/permissions.toml — {}",
                        scope.describe()
                    )));
                }
            }
            state.pending.approval = None;
            return Ok(false);
        }
    }

    // ── 第 4 层：LocalConfirm（clear / archive / delete 二次确认）──
    if let Some(confirm) = state.confirm {
        match confirm {
            LocalConfirm::Clear => match key.code {
                KeyCode::Char('y') | KeyCode::Char('Y') => {
                    state.confirm = None;
                    state.history.clear();
                    state.history_tail = 0;
                    state.history_epoch = state.history_epoch.wrapping_add(1);
                    guard.clear_scrollback_and_visible_screen()?;
                    state
                        .history
                        .push(UiHistoryItem::Notice("Scrollback cleared.".into()));
                    return Ok(false);
                }
                KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                    state.confirm = None;
                    state
                        .history
                        .push(UiHistoryItem::Notice("Clear cancelled.".into()));
                    return Ok(false);
                }
                _ => return Ok(false),
            },
            LocalConfirm::Archive | LocalConfirm::Delete => {
                let archive = confirm == LocalConfirm::Archive;
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => {
                        state.confirm = None;
                        if archive {
                            state.archive_session_on_exit = true;
                        } else {
                            state.delete_session_on_exit = true;
                        }
                        return Ok(true);
                    }
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        state.confirm = None;
                        state.history.push(UiHistoryItem::Notice(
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
        }
    }

    if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
        state.composer.force_flush_paste_burst();
        flush_composer_notices(state);
    }

    // ── 第 5 层：busy Esc 中断 与 ComposerInput 输入提交 ──
    if key.code == KeyCode::Esc
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        if state.busy {
            if !state.interrupt_requested {
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::Interrupt { child_id: None },
                );
                state.interrupt_requested = true;
                state.history.push(UiHistoryItem::Notice(
                    "⏹ 已发送中断请求,正在停止当前回合…".into(),
                ));
            }
            return Ok(false);
        }
        let _ = state.composer.input(key);
        flush_composer_notices(state);
        return Ok(false);
    }

    let action = state.composer.input(key);
    flush_composer_notices(state);
    match action {
        ComposerAction::Submitted(text) => {
            if let Some(pending) = state.pending.ask_user.take() {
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
                    .push(UiHistoryItem::UserAnswer(format!("(回答) {text}")));
                return Ok(false);
            }
            if let Some(mut pending) = state.pending.mcp_elicitation.take() {
                submit_mcp_elicitation_field(&mut pending, &text, state, thread, event_tx);
                return Ok(false);
            }
            let images = state.composer.attached_image_paths();
            if text.is_empty() && images.is_empty() {
                return Ok(false);
            }
            if !images.is_empty() && !text.starts_with('/') {
                let mut items = Vec::with_capacity(images.len() + 1);
                if !text.trim().is_empty() {
                    items.push(zhuye_protocol::UserInputItem::Text { text: text.clone() });
                }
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
                let label = if text.trim().is_empty() {
                    format!("[🖼 {}]", names.join(", "))
                } else {
                    format!("{text}  [🖼 {}]", names.join(", "))
                };
                state.history.push(UiHistoryItem::User(label));
                spawn_submission(
                    thread,
                    event_tx,
                    zhuye_protocol::Submission::user_input_items(items),
                );
                return Ok(false);
            }
            // 普通用户输入（含行首空格绕过的 `" /clear"` 与插件 `/ns:cmd`）：绝不再二次解析为内置命令。
            state.history.push(UiHistoryItem::User(text.clone()));
            spawn_user_text_submission(thread, event_tx, &state.plugin_runtime, text);
            Ok(false)
        }
        ComposerAction::Slash(parsed) => {
            slash_exec::execute_slash(parsed, state, guard, thread, event_tx)
        }
        ComposerAction::None => Ok(false),
    }
}

/// D2 修复：将 composer 内部 `InsertHistoryCell` 队列转发到 `UiState::history`。
pub(crate) fn flush_composer_notices(state: &mut UiState) {
    for msg in state.composer.take_notices() {
        state.history.push(UiHistoryItem::Notice(msg));
    }
}

/// 第 3 层：处理 MCP Elicitation 的热键（Link / 空 Form / Boolean 字段 / Esc 取消）。
/// 返回 `Some(false)` 表示按键已消费，返回 `None` 表示交由 `composer` 采集文本/数字/枚举。
fn handle_mcp_elicitation_key(
    key: KeyEvent,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) -> Option<bool> {
    use zhuye_protocol::{McpElicitationFieldKind as Fk, McpElicitationKind as Ek};

    let pending = state.pending.mcp_elicitation.as_ref()?;
    let request_id = pending.request_id.clone();
    let server = pending.server.clone();

    if key.code == KeyCode::Esc
        && !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
    {
        state.pending.mcp_elicitation = None;
        emit_op(
            thread,
            event_tx,
            zhuye_protocol::Op::McpElicitationResponse(zhuye_protocol::McpElicitationResponse {
                id: request_id,
                action: "cancel".into(),
                content: None,
            }),
        );
        state.history.push(UiHistoryItem::Notice(format!(
            "🔌 MCP「{server}」交互已取消。"
        )));
        return Some(false);
    }

    match &pending.kind {
        Ek::Link { .. } => {
            let act = match key.code {
                KeyCode::Char('y' | 'Y' | 'a' | 'A') | KeyCode::Enter => Some("accept"),
                KeyCode::Char('d' | 'D') => Some("decline"),
                KeyCode::Char('c' | 'C') => Some("cancel"),
                _ => None,
            };
            if let Some(action) = act {
                state.pending.mcp_elicitation = None;
                emit_op(
                    thread,
                    event_tx,
                    zhuye_protocol::Op::McpElicitationResponse(
                        zhuye_protocol::McpElicitationResponse {
                            id: request_id,
                            action: action.into(),
                            content: None,
                        },
                    ),
                );
                state.history.push(UiHistoryItem::Notice(format!(
                    "🔌 MCP「{server}」链接交互已回执: {action}."
                )));
            }
            Some(false)
        }
        Ek::Form { fields } => match fields.get(pending.current_field) {
            None => {
                let act = match key.code {
                    KeyCode::Char('y' | 'Y' | 'a' | 'A') | KeyCode::Enter => Some("accept"),
                    KeyCode::Char('d' | 'D') => Some("decline"),
                    KeyCode::Char('c' | 'C') => Some("cancel"),
                    _ => None,
                };
                if let Some(action) = act {
                    let taken = state.pending.mcp_elicitation.take()?;
                    let content = if action == "accept" {
                        Some(serde_json::Value::Object(taken.answers))
                    } else {
                        None
                    };
                    emit_op(
                        thread,
                        event_tx,
                        zhuye_protocol::Op::McpElicitationResponse(
                            zhuye_protocol::McpElicitationResponse {
                                id: request_id,
                                action: action.into(),
                                content,
                            },
                        ),
                    );
                    state.history.push(UiHistoryItem::Notice(format!(
                        "🔌 MCP「{server}」表单交互已回执: {action}."
                    )));
                }
                Some(false)
            }
            Some(field) if matches!(field.kind, Fk::Boolean) => {
                let val_opt = match key.code {
                    KeyCode::Char('y' | 'Y' | 't' | 'T' | '1') => Some(Some(true)),
                    KeyCode::Char('n' | 'N' | 'f' | 'F' | '0') => Some(Some(false)),
                    KeyCode::Enter if !field.required => Some(None),
                    _ => None,
                };
                if let Some(val) = val_opt {
                    let mut taken = state.pending.mcp_elicitation.take()?;
                    let field_name = match &taken.kind {
                        Ek::Form { fields } => fields[taken.current_field].name.clone(),
                        Ek::Link { .. } => return Some(false),
                    };
                    if let Some(b) = val {
                        taken
                            .answers
                            .insert(field_name.clone(), serde_json::Value::Bool(b));
                        state
                            .history
                            .push(UiHistoryItem::UserAnswer(format!("({field_name}) {b}")));
                    }
                    advance_mcp_elicitation_form(taken, state, thread, event_tx);
                }
                Some(false)
            }
            Some(_) => None,
        },
    }
}

/// 将当前 `Form` 文本/数字/枚举输入校验写入 `answers`，并在全字段收集完毕后回送 `accept`。
fn submit_mcp_elicitation_field(
    pending: &mut crate::events::McpElicitationPendingState,
    raw: &str,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    use zhuye_protocol::{McpElicitationFieldKind as Fk, McpElicitationKind as Ek};

    let field = match &pending.kind {
        Ek::Form { fields } => match fields.get(pending.current_field) {
            Some(f) => f.clone(),
            None => {
                finish_mcp_elicitation_accept(pending.clone(), state, thread, event_tx);
                return;
            }
        },
        Ek::Link { .. } => return,
    };

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        if field.required {
            state.history.push(UiHistoryItem::Notice(format!(
                "🔌 MCP「{}」字段 '{}' 为必填项，请输入内容（Esc 取消）。",
                pending.server, field.name
            )));
            state.pending.mcp_elicitation = Some(pending.clone());
            return;
        }
        advance_mcp_elicitation_form(pending.clone(), state, thread, event_tx);
        return;
    }

    let parsed_val: Result<serde_json::Value, String> = match &field.kind {
        Fk::Text { .. } => Ok(serde_json::Value::String(raw.to_string())),
        Fk::Number { integer: true } => trimmed
            .parse::<i64>()
            .map(|n| serde_json::Value::Number(n.into()))
            .map_err(|_| format!("字段 '{}' 需要整数。", field.name)),
        Fk::Number { integer: false } => trimmed
            .parse::<f64>()
            .ok()
            .filter(|f| f.is_finite())
            .and_then(serde_json::Number::from_f64)
            .map(serde_json::Value::Number)
            .ok_or_else(|| format!("字段 '{}' 需要有效数值。", field.name)),
        Fk::Boolean => match trimmed.to_ascii_lowercase().as_str() {
            "true" | "y" | "yes" | "1" => Ok(serde_json::Value::Bool(true)),
            "false" | "n" | "no" | "0" => Ok(serde_json::Value::Bool(false)),
            _ => Err(format!("字段 '{}' 需要 true/false（y/n）。", field.name)),
        },
        Fk::Enum { options, multi } => {
            let resolve_one = |tok: &str| -> Option<String> {
                if let Ok(idx) = tok.parse::<usize>()
                    && idx >= 1
                    && idx <= options.len()
                {
                    return options.get(idx - 1).cloned();
                }
                options.iter().find(|o| o.as_str() == tok).cloned()
            };
            if *multi {
                let mut chosen = Vec::new();
                for part in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                    match resolve_one(part) {
                        Some(o) => chosen.push(serde_json::Value::String(o)),
                        None => {
                            state.history.push(UiHistoryItem::Notice(format!(
                                "🔌 MCP 选项无效 '{part}'，请输入 1..{} 或选项名。",
                                options.len()
                            )));
                            state.pending.mcp_elicitation = Some(pending.clone());
                            return;
                        }
                    }
                }
                Ok(serde_json::Value::Array(chosen))
            } else {
                resolve_one(trimmed)
                    .map(serde_json::Value::String)
                    .ok_or_else(|| {
                        format!(
                            "选项无效 '{trimmed}'，请输入 1..{} 或精确选项名。",
                            options.len()
                        )
                    })
            }
        }
    };

    match parsed_val {
        Ok(val) => {
            let is_secret = matches!(field.kind, Fk::Text { secret: true });
            let preview = if is_secret {
                "<敏感值已隐藏>".to_string()
            } else {
                val.to_string()
            };
            pending.answers.insert(field.name.clone(), val);
            state.history.push(UiHistoryItem::UserAnswer(format!(
                "({}) {preview}",
                field.name
            )));
            advance_mcp_elicitation_form(pending.clone(), state, thread, event_tx);
        }
        Err(msg) => {
            state
                .history
                .push(UiHistoryItem::Notice(format!("🔌 MCP: {msg}（Esc 取消）")));
            state.pending.mcp_elicitation = Some(pending.clone());
        }
    }
}

fn advance_mcp_elicitation_form(
    mut pending: crate::events::McpElicitationPendingState,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    let total = match &pending.kind {
        zhuye_protocol::McpElicitationKind::Form { fields } => fields.len(),
        zhuye_protocol::McpElicitationKind::Link { .. } => 0,
    };
    pending.current_field += 1;
    if pending.current_field >= total {
        finish_mcp_elicitation_accept(pending, state, thread, event_tx);
    } else {
        state.pending.mcp_elicitation = Some(pending);
    }
}

fn finish_mcp_elicitation_accept(
    pending: crate::events::McpElicitationPendingState,
    state: &mut UiState,
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
) {
    let server = pending.server;
    emit_op(
        thread,
        event_tx,
        zhuye_protocol::Op::McpElicitationResponse(zhuye_protocol::McpElicitationResponse {
            id: pending.request_id,
            action: "accept".into(),
            content: Some(serde_json::Value::Object(pending.answers)),
        }),
    );
    state.history.push(UiHistoryItem::Notice(format!(
        "🔌 MCP「{server}」表单已提交。"
    )));
}

/// 鼠标事件转合成键盘事件。
pub(crate) fn mouse_to_synthetic_key(
    mouse: &MouseEvent,
    state: &UiState,
    viewport: Rect,
    screen: (u16, u16),
) -> Option<Event> {
    use crossterm::event::MouseEventKind;
    if state
        .overlay
        .as_ref()
        .is_some_and(LocalOverlay::is_rewind_confirm)
    {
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

fn synthetic_key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

pub(crate) fn approval_hint_targets(is_bash: bool) -> Vec<(char, usize, usize)> {
    let line = crate::views::approval_scope::approval_hint(is_bash);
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

pub(crate) fn approval_hint_hit(
    state: &UiState,
    viewport: Rect,
    screen: (u16, u16),
    col: u16,
    row: u16,
) -> Option<char> {
    let pending = state.pending.approval.as_ref()?;
    let is_bash = crate::views::approval_scope::is_bash_approval(pending);
    let stack = BottomStackLayout::compute(state, viewport.width, screen.1, 0);
    let hint_row = stack.approval_hint_row(viewport)?;
    if row != hint_row {
        return None;
    }
    let inner_x = viewport.x + 1;
    let char_index = col.saturating_sub(inner_x) as usize;
    approval_hint_targets(is_bash)
        .into_iter()
        .find(|(_, start, end)| char_index >= *start && char_index < *end)
        .map(|(ch, _, _)| ch)
}

/// 结构化问题面板按键动作。
pub(crate) enum QuestionPanelAction {
    None,
    Answer(Vec<zhuye_protocol::Answer>, bool),
}

pub(crate) fn question_panel_key(key: KeyEvent, state: &mut UiState) -> QuestionPanelAction {
    let Some(q) = state.pending.question.as_mut() else {
        return QuestionPanelAction::None;
    };
    let Some(cur) = q.questions.get(q.current).cloned() else {
        return QuestionPanelAction::None;
    };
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

fn copy_last_reply(state: &mut UiState) {
    let Some(text) = crate::adapter::agent_replies_in_order(&state.history)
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

fn open_external_editor<T: TerminalOps>(
    state: &mut UiState,
    guard: &mut T,
    frame_requester: &FrameRequester,
) {
    let draft = state.composer.current_text();
    let result = guard.run_external_editor(&draft);
    frame_requester.schedule_frame();

    match result {
        Ok(edited) if edited == draft => {}
        Ok(edited) => {
            state.composer.clear();
            if !edited.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{
        ImagePickerState, KeymapPickerState, PendingApproval, PlanApprovalState,
        StatuslinePickerState, StatuslineSection, ThemePickerState,
    };
    use crate::picker::{checkpoint_overlay, copy_history, fork_rewind, skills_hub};
    use crate::views::transcript_pager::TranscriptPager;
    use ratatui::text::Line;

    #[derive(Default)]
    struct MockTerminal {
        viewport: Rect,
        screen: (u16, u16),
        leave_alt_calls: usize,
        clear_calls: usize,
    }

    impl TerminalOps for MockTerminal {
        fn viewport_and_screen(&self) -> (Rect, (u16, u16)) {
            (self.viewport, self.screen)
        }
        fn leave_alt_screen(&mut self) -> std::io::Result<()> {
            self.leave_alt_calls += 1;
            Ok(())
        }
        fn clear_scrollback_and_visible_screen(&mut self) -> anyhow::Result<()> {
            self.clear_calls += 1;
            Ok(())
        }
        fn run_external_editor(&mut self, draft: &str) -> anyhow::Result<String> {
            Ok(draft.to_string())
        }
    }

    fn test_thread(dir: &std::path::Path) -> Arc<AgentThread> {
        let cfg = zhuye_core::AgentConfig::new("mock/mock-1", dir.to_path_buf());
        Arc::new(AgentThread::new(
            cfg,
            Arc::new(zhuye_llm::ModelRegistry::new()),
            Arc::new(zhuye_tools::ToolRegistry::new()),
            None,
            None,
        ))
    }

    fn key_ev(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent::new(code, modifiers))
    }

    fn plain_key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[tokio::test]
    async fn eight_centered_pickers_swallow_nop_keys_without_composer_leak() {
        // 回归 D5：全部 8 个居中 picker 在 j/k/Enter 等 Nop 动作时不得泄漏进 composer。
        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, _rx) = mpsc::unbounded_channel();
        let (draw_tx, _draw_rx) = tokio::sync::broadcast::channel::<()>(16);
        let requester = FrameRequester::new(draw_tx);

        let cases: Vec<LocalOverlay> = vec![
            LocalOverlay::Checkpoint(checkpoint_overlay::CheckpointOverlayState::default()),
            LocalOverlay::ForkRewind(fork_rewind::ForkRewindState {
                user_prompt_indices: vec![0],
                selected: 0,
                mode: fork_rewind::ForkRewindMode::Fork,
                fork_branch_name: None,
            }),
            LocalOverlay::CopyHistory(copy_history::CopyHistoryState::default()),
            LocalOverlay::SkillsHub(skills_hub::populate()),
            LocalOverlay::ImagePicker(ImagePickerState::default()),
            LocalOverlay::KeymapPicker(KeymapPickerState::default()),
            LocalOverlay::StatuslinePicker(StatuslinePickerState::default()),
            LocalOverlay::ThemePicker(ThemePickerState::default()),
        ];

        for overlay in cases {
            let name = format!("{overlay:?}");
            let mut state = UiState::default();
            state.overlay = Some(overlay);
            let mut guard = MockTerminal::default();

            for code in [KeyCode::Char('j'), KeyCode::Char('k'), KeyCode::Char('x')] {
                let quit = handle_event(
                    key_ev(code, KeyModifiers::NONE),
                    &mut state,
                    &mut guard,
                    &thread,
                    &tx,
                    &requester,
                    false,
                )
                .unwrap();
                assert!(!quit, "{name}: {code:?} 不得退出");
                assert!(
                    state.composer.current_text().is_empty(),
                    "{name}: 按 {code:?} 不得泄漏字符进 composer（实得 {:?}）",
                    state.composer.current_text()
                );
            }
        }
    }

    #[tokio::test]
    async fn statusline_picker_tab_switches_section_without_hijack() {
        // 回归 T4：裸 Tab 在 statusline_picker 打开时必须切段而非触发 CyclePermissionMode。
        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (draw_tx, _draw_rx) = tokio::sync::broadcast::channel::<()>(16);
        let requester = FrameRequester::new(draw_tx);

        let mut state = UiState::default();
        state.overlay = Some(LocalOverlay::StatuslinePicker(
            StatuslinePickerState::default(),
        ));
        let mut guard = MockTerminal::default();

        handle_event(
            key_ev(KeyCode::Tab, KeyModifiers::NONE),
            &mut state,
            &mut guard,
            &thread,
            &tx,
            &requester,
            false,
        )
        .unwrap();

        match state.overlay.as_ref() {
            Some(LocalOverlay::StatuslinePicker(p)) => {
                assert_eq!(p.selected_section, StatuslineSection::Metrics);
            }
            other => panic!("期望 StatuslinePicker 保持打开，实际 {other:?}"),
        }
        assert!(
            rx.try_recv().is_err(),
            "statusline_picker 消费 Tab 时不得发送后台 CyclePermissionMode"
        );
    }

    #[tokio::test]
    async fn ctrl_t_coexists_with_pending_approval_and_esc_restores() {
        // 验证双层正交模型：pending.approval 挂起时可按 Ctrl+T 进 transcript，期间 y 不误批，Esc 返回仍保留审批条。
        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, _rx) = mpsc::unbounded_channel();
        let (draw_tx, _draw_rx) = tokio::sync::broadcast::channel::<()>(16);
        let requester = FrameRequester::new(draw_tx);

        let mut state = UiState::default();
        state.history.push(UiHistoryItem::User("hello".into()));
        state.pending.approval = Some(PendingApproval {
            id: "ap-coexist".into(),
            summary: "bash".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "bash".into(),
                args: serde_json::json!({}),
            },
            source_role: None,
            source_session_id: None,
        });
        let mut guard = MockTerminal::default();

        handle_event(
            key_ev(KeyCode::Char('t'), KeyModifiers::CONTROL),
            &mut state,
            &mut guard,
            &thread,
            &tx,
            &requester,
            false,
        )
        .unwrap();
        assert!(matches!(state.overlay, Some(LocalOverlay::Transcript(_))));
        assert!(state.pending.approval.is_some());

        // transcript 打开时按 'y' 不得误批底层 pending.approval。
        handle_event(
            key_ev(KeyCode::Char('y'), KeyModifiers::NONE),
            &mut state,
            &mut guard,
            &thread,
            &tx,
            &requester,
            false,
        )
        .unwrap();
        assert!(state.pending.approval.is_some(), "浮层期间 y 不得误触审批");

        // Esc 关闭 alt-screen transcript 后，pending.approval 仍完好等待用户决策。
        handle_event(
            key_ev(KeyCode::Esc, KeyModifiers::NONE),
            &mut state,
            &mut guard,
            &thread,
            &tx,
            &requester,
            false,
        )
        .unwrap();
        assert!(state.overlay.is_none());
        assert_eq!(guard.leave_alt_calls, 1);
        assert!(state.pending.approval.is_some());
    }

    #[tokio::test]
    async fn plan_approval_revise_optimistically_clears_bar() {
        // 回归 T2：按 3 或 Esc 选择 Revise 时也必须乐观清理 plan_approval，防孤儿死锁。
        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, _rx) = mpsc::unbounded_channel();

        for code in [KeyCode::Char('3'), KeyCode::Esc] {
            let mut state = UiState::default();
            state.pending.plan_approval = Some(PlanApprovalState::new(
                "p-revise".into(),
                "task".into(),
                "# plan".into(),
                None,
            ));
            let mut guard = MockTerminal::default();
            handle_key(plain_key(code), &mut state, &mut guard, &thread, &tx).unwrap();
            assert!(
                state.pending.plan_approval.is_none(),
                "{code:?} 选择 Revise 后必须乐观清 plan_approval"
            );
        }
    }

    #[tokio::test]
    async fn ask_user_submission_pushes_user_answer_preserving_fork_alignment() {
        // 回归 T2：ask_user 回答写 UserAnswer 而非 User，不破坏 fork_rewind ↔ user_prompt_turns 计数。
        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, _rx) = mpsc::unbounded_channel();
        let mut guard = MockTerminal::default();

        let mut state = UiState::default();
        state
            .history
            .push(UiHistoryItem::User("real prompt".into()));
        state.pending.ask_user = Some(crate::events::AskUserPendingState {
            request_id: "ask-1".into(),
            prompt: "branch?".into(),
            secret: false,
        });
        state.composer.handle_paste("main".into());

        handle_key(
            plain_key(KeyCode::Enter),
            &mut state,
            &mut guard,
            &thread,
            &tx,
        )
        .unwrap();

        assert!(state.pending.ask_user.is_none());
        let user_count = state
            .history
            .iter()
            .filter(|h| matches!(h, UiHistoryItem::User(_)))
            .count();
        assert_eq!(user_count, 1, "ask_user 回答不得增加 User 条目");
        assert!(
            state
                .history
                .iter()
                .any(|h| matches!(h, UiHistoryItem::UserAnswer(s) if s == "(回答) main")),
            "必须写入 UserAnswer((回答) main)"
        );
    }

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
            source_role: None,
            source_session_id: None,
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
            source_role: None,
            source_session_id: None,
        }
    }

    #[test]
    fn mouse_scroll_translates_to_paging_keys() {
        let state = UiState::default();
        let viewport = Rect::new(0, 0, 80, 24);
        let up = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollUp, 0, 0),
            &state,
            viewport,
            (80, 24),
        );
        assert!(matches!(&up, Some(Event::Key(k)) if k.code == KeyCode::PageUp));
        let down = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollDown, 0, 0),
            &state,
            viewport,
            (80, 24),
        );
        assert!(matches!(&down, Some(Event::Key(k)) if k.code == KeyCode::PageDown));
        assert!(
            mouse_to_synthetic_key(
                &mouse(crossterm::event::MouseEventKind::Moved, 5, 5),
                &state,
                viewport,
                (80, 24)
            )
            .is_none()
        );
    }

    #[test]
    fn mouse_wheel_scrolls_transcript_overlay() {
        let lines: Vec<Line<'static>> = (0..60).map(|i| Line::from(format!("line {i}"))).collect();
        let mut state = UiState::default();
        state.overlay = Some(LocalOverlay::Transcript(TranscriptPager::new(lines)));
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);

        let bottom = state
            .overlay
            .as_mut()
            .unwrap()
            .transcript_pager_mut()
            .unwrap()
            .scroll_offset;
        let ev = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollUp, 0, 0),
            &state,
            viewport,
            screen,
        )
        .unwrap();
        let Event::Key(k) = ev else {
            panic!("应为 Key 事件");
        };
        assert!(overlay::overlay_scroll_key(&mut state, k.code));
        let after_up = state
            .overlay
            .as_mut()
            .unwrap()
            .transcript_pager_mut()
            .unwrap()
            .scroll_offset;
        assert_eq!(after_up, bottom.saturating_sub(10));

        let ev = mouse_to_synthetic_key(
            &mouse(crossterm::event::MouseEventKind::ScrollDown, 0, 0),
            &state,
            viewport,
            screen,
        )
        .unwrap();
        let Event::Key(k) = ev else {
            panic!("应为 Key 事件");
        };
        assert!(overlay::overlay_scroll_key(&mut state, k.code));
        let after_down = state
            .overlay
            .as_mut()
            .unwrap()
            .transcript_pager_mut()
            .unwrap()
            .scroll_offset;
        assert!(after_down > after_up);
        assert_eq!(bottom, 59);
    }

    #[test]
    fn mouse_ignored_while_rewind_confirm_modal_open() {
        let mut state = UiState::default();
        state.overlay = Some(LocalOverlay::CheckpointRewindConfirm {
            sha: "deadbeef".into(),
        });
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
        let targets = approval_hint_targets(false);
        assert_eq!(targets, vec![('y', 1, 6), ('n', 10, 14), ('a', 18, 26)]);
    }

    #[test]
    fn approval_hint_targets_cover_bash_all_and_scope() {
        let targets = approval_hint_targets(true);
        assert_eq!(
            targets,
            vec![('y', 1, 6), ('n', 10, 14), ('a', 18, 23), ('s', 27, 34)],
            "实际 {targets:?}"
        );
    }

    #[test]
    fn mouse_click_on_approval_injects_key_event() {
        let mut state = UiState::default();
        state.pending.approval = Some(plain_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = BottomStackLayout::compute(&state, viewport.width, screen.1, 0)
            .approval_hint_row(viewport)
            .expect("hint row visible");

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

        let mut empty = UiState::default();
        empty.pending.approval = None;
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
        let mut state = UiState::default();
        state.pending.approval = Some(plain_approval());
        let screen = (80u16, 10u16);
        let viewport = Rect::new(0, 0, 80, 3);
        let composer_h = state.composer.desired_height(viewport.width);
        let hint_row = viewport.bottom().saturating_sub(
            crate::history_render::statusline::hud_height(screen.1) + composer_h + 2,
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 2, hint_row),
            None
        );
    }

    #[test]
    fn approval_hint_hit_clicks_yes_no_always() {
        let mut state = UiState::default();
        state.pending.approval = Some(plain_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = BottomStackLayout::compute(&state, viewport.width, screen.1, 0)
            .approval_hint_row(viewport)
            .expect("hint row visible");

        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 2, hint_row),
            Some('y')
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 11, hint_row),
            Some('n')
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 19, hint_row),
            Some('a')
        );
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 28, hint_row),
            None
        );
    }

    #[test]
    fn approval_hint_hit_bash_scope_column() {
        let mut state = UiState::default();
        state.pending.approval = Some(bash_approval());
        let viewport = Rect::new(0, 0, 80, 24);
        let screen = (80u16, 24u16);
        let hint_row = BottomStackLayout::compute(&state, viewport.width, screen.1, 0)
            .approval_hint_row(viewport)
            .expect("hint row visible");
        assert_eq!(
            approval_hint_hit(&state, viewport, screen, 28, hint_row),
            Some('s')
        );
    }

    #[tokio::test]
    async fn mcp_elicitation_link_and_form_unlock_waiters() {
        use zhuye_protocol::{McpElicitationField, McpElicitationFieldKind, McpElicitationKind};

        let dir = tempfile::tempdir().unwrap();
        let thread = test_thread(dir.path());
        let (tx, _rx) = mpsc::unbounded_channel();

        // 1. Link accept 路径：按下 'y' 后 Op::McpElicitationResponse 解锁 waiter。
        let (waiter_tx, waiter_rx) = tokio::sync::oneshot::channel();
        thread
            .config()
            .approval_context
            .mcp_elicitations
            .lock()
            .insert("el-link".into(), waiter_tx);

        let mut state = UiState::default();
        state.pending.mcp_elicitation = Some(crate::events::McpElicitationPendingState {
            request_id: "el-link".into(),
            server: "oauth".into(),
            message: "login".into(),
            kind: McpElicitationKind::Link {
                url: "https://example.com".into(),
            },
            current_field: 0,
            answers: serde_json::Map::new(),
        });

        let mut guard = MockTerminal::default();
        handle_key(
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
            &mut state,
            &mut guard,
            &thread,
            &tx,
        )
        .unwrap();
        assert!(state.pending.mcp_elicitation.is_none());
        let resp = tokio::time::timeout(std::time::Duration::from_secs(2), waiter_rx)
            .await
            .expect("waiter 应及时收到应答")
            .unwrap();
        assert_eq!(resp.id, "el-link");
        assert_eq!(resp.action, "accept");

        // 2. Form 逐字段收集（Text secret + Number integer + Boolean + Enum）并屏蔽 secret 回显。
        let (f_tx, f_rx) = tokio::sync::oneshot::channel();
        thread
            .config()
            .approval_context
            .mcp_elicitations
            .lock()
            .insert("el-form".into(), f_tx);
        state.pending.mcp_elicitation = Some(crate::events::McpElicitationPendingState {
            request_id: "el-form".into(),
            server: "github".into(),
            message: "auth".into(),
            kind: McpElicitationKind::Form {
                fields: vec![
                    McpElicitationField {
                        name: "token".into(),
                        title: None,
                        description: None,
                        required: true,
                        kind: McpElicitationFieldKind::Text { secret: true },
                    },
                    McpElicitationField {
                        name: "ttl".into(),
                        title: None,
                        description: None,
                        required: true,
                        kind: McpElicitationFieldKind::Number { integer: true },
                    },
                    McpElicitationField {
                        name: "remember".into(),
                        title: None,
                        description: None,
                        required: true,
                        kind: McpElicitationFieldKind::Boolean,
                    },
                    McpElicitationField {
                        name: "scope".into(),
                        title: None,
                        description: None,
                        required: true,
                        kind: McpElicitationFieldKind::Enum {
                            options: vec!["repo".into(), "read:org".into()],
                            multi: false,
                        },
                    },
                ],
            },
            current_field: 0,
            answers: serde_json::Map::new(),
        });

        let mut p = state.pending.mcp_elicitation.take().unwrap();
        submit_mcp_elicitation_field(&mut p, "super-secret-ghp", &mut state, &thread, &tx);
        assert!(state.pending.mcp_elicitation.is_some());
        assert!(!state.history.iter().any(|h| matches!(
            h,
            UiHistoryItem::UserAnswer(s) if s.contains("super-secret-ghp")
        )));

        let mut p = state.pending.mcp_elicitation.take().unwrap();
        submit_mcp_elicitation_field(&mut p, "60", &mut state, &thread, &tx);
        assert_eq!(
            state
                .pending
                .mcp_elicitation
                .as_ref()
                .unwrap()
                .current_field,
            2
        );

        handle_key(
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::NONE),
            &mut state,
            &mut guard,
            &thread,
            &tx,
        )
        .unwrap();
        assert_eq!(
            state
                .pending
                .mcp_elicitation
                .as_ref()
                .unwrap()
                .current_field,
            3
        );

        let mut p = state.pending.mcp_elicitation.take().unwrap();
        submit_mcp_elicitation_field(&mut p, "2", &mut state, &thread, &tx);
        assert!(state.pending.mcp_elicitation.is_none());

        let form_resp = tokio::time::timeout(std::time::Duration::from_secs(2), f_rx)
            .await
            .expect("form waiter 应及时解锁")
            .unwrap();
        assert_eq!(form_resp.action, "accept");
        let obj = form_resp.content.expect("form 应携带 JSON 对象");
        assert_eq!(obj["token"], "super-secret-ghp");
        assert_eq!(obj["ttl"], 60);
        assert_eq!(obj["remember"], true);
        assert_eq!(obj["scope"], "read:org");
    }
}
