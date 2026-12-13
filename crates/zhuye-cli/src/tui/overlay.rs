//! 本地互斥浮层（[`LocalOverlay`]）的打开器、翻页滚动与渲染。
//!
//! 将 alt-screen 分页器（transcript / split / diff / tasks / sessions）与
//! 居中覆盖选择器统一收口于此，由 [`crate::events::LocalOverlay`] 单枚举
//! 强制互斥，消除 Z-order 与多槽并发状态错位。

use crate::adapter::UiHistoryItem;
use crate::events::{
    ImagePickerState, KeymapPickerState, LocalOverlay, SessionEntry, StatuslinePickerState,
    ThemePickerState, UiState,
};
use crate::tui_core::custom_terminal::Frame;
use crate::views::interaction_widgets;
use crate::views::tasks_pager::{TasksPager, TasksPaneData};
use crate::views::transcript_pager::TranscriptPager;
use crossterm::event::KeyCode;
use crossterm::terminal::size as term_size;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::sync::Arc;
use zhuye_core::AgentThread;

/// 打开 `Ctrl+T` 全文 transcript alt-screen 浮层。
pub(crate) fn open_transcript(state: &mut UiState) {
    let width = term_size().map(|(w, _)| w).unwrap_or(80);
    let mut lines: Vec<Line<'static>> = Vec::new();
    for item in &state.history {
        lines.extend(crate::history_render::history_item_to_lines(
            item, width, &state.cwd,
        ));
    }
    if lines.is_empty() {
        lines.push(Line::from("(empty transcript)"));
    }
    state.overlay = Some(LocalOverlay::Transcript(TranscriptPager::new(lines)));
}

/// 打开 `/diff` alt-screen 浮层：从 history 收集全部 `ToolCall` 的 unified_diff 并渲染。
pub(crate) fn open_diff_overlay(state: &mut UiState) {
    // 钳到至少 8 列:diff 渲染自身还要减去边框/缩进,裸 width 在极窄分屏会下溢 panic。
    let width = term_size().map(|(w, _)| w as usize).unwrap_or(80).max(8);
    let mut changes: std::collections::HashMap<
        std::path::PathBuf,
        crate::tui_core::diff_model::FileChange,
    > = std::collections::HashMap::new();
    let mut idx = 0usize;
    for item in &state.history {
        if let UiHistoryItem::ToolCall {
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
    state.overlay = Some(LocalOverlay::Diff(pager));
}

/// 从 unified_diff 文本中推导文件路径作为 `changes` 映射 key。
pub(crate) fn derive_diff_path(diff: &str, fallback_idx: usize) -> std::path::PathBuf {
    for line in diff.lines().take(8) {
        if let Some(rest) = line.strip_prefix("+++ b/") {
            let p = rest.trim();
            if !p.is_empty() && p != "/dev/null" {
                return std::path::PathBuf::from(p);
            }
        }
        if let Some(rest) = line.strip_prefix("diff --git a/") {
            let p = rest.split_whitespace().next().unwrap_or(rest).trim();
            if !p.is_empty() {
                return std::path::PathBuf::from(p);
            }
        }
    }
    std::path::PathBuf::from(format!("diff-{fallback_idx}.txt"))
}

/// 打开 `/tasks` alt-screen 双栏浮层。
pub(crate) fn open_tasks_overlay(state: &mut UiState) {
    state.overlay = Some(LocalOverlay::Tasks(TasksPager::default()));
}

/// 打开 `/split` 快照分屏（最近 2 个活跃子代理）。
pub(crate) fn open_split_overlay(state: &mut UiState) {
    let width = term_size()
        .map(|(w, _)| w as usize)
        .unwrap_or(80)
        .saturating_sub(2)
        .max(8);
    let feeds = state.split_feeds.recent_active(2);
    let lines = crate::views::split_view::render_snapshot_lines(&feeds, width);
    let mut pager = TranscriptPager::new(lines);
    pager.scroll_offset = 0;
    state.overlay = Some(LocalOverlay::Split(pager));
    state.history.push(UiHistoryItem::Notice(
        "/split: snapshot view opened (2 subagents max, /split off to close).".into(),
    ));
}

/// 打开 `/plugin` alt-screen 浮层（同时展示外部已装插件与内建 bundled 插件状态）。
pub(crate) fn open_plugin_overlay(state: &mut UiState) {
    let (profile, enabled, disabled): (zhuye_protocol::PluginProfile, Vec<String>, Vec<String>) =
        state.zhuye_config.as_ref().map_or_else(
            || {
                (
                    zhuye_protocol::PluginProfile::default(),
                    Vec::new(),
                    Vec::new(),
                )
            },
            |c| {
                let effective_profile = state
                    .plugin_capabilities
                    .as_ref()
                    .filter(|caps| !caps.profile.is_empty())
                    .and_then(|caps| caps.profile.parse::<zhuye_protocol::PluginProfile>().ok())
                    .unwrap_or(c.plugins.profile);
                (
                    effective_profile,
                    c.plugins.enabled_plugins.clone(),
                    c.plugins.disabled_plugins.clone(),
                )
            },
        );
    let lines = crate::picker::plugin_overlay::load_plugins_with_profile(
        profile,
        &enabled,
        &disabled,
        state.plugin_capabilities.as_ref(),
    );
    let mut pager = TranscriptPager::new(lines);
    pager.scroll_offset = 0;
    state.overlay = Some(LocalOverlay::Transcript(pager));
}

/// 读取 rollout 索引构造会话列表快照。
pub(crate) fn load_session_entries(
    current_id: Option<zhuye_protocol::ThreadId>,
) -> Vec<SessionEntry> {
    let mut entries = Vec::new();
    let base = zhuye_rollout::path::default_base();
    let sessions = match zhuye_rollout::index::list_sessions(&base) {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!(error = %e, "list_sessions 失败,session overlay 置空");
            return entries;
        }
    };
    let current = current_id.map(|t| t.to_string());
    let now = chrono::Utc::now();
    for s in sessions.iter().take(50) {
        let id = s.session_id.to_string();
        let name = zhuye_rollout::index::read_session_name(&base, s.session_id)
            .ok()
            .flatten()
            .or_else(|| s.title.clone())
            .unwrap_or_else(|| format!("Session {}", &id[..id.len().min(8)]));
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
        entries.push(SessionEntry {
            is_current: current.as_deref() == Some(id.as_str()),
            id,
            name,
            created_at: s.started_at.format("%Y-%m-%d %H:%M").to_string(),
            last_active,
        });
    }
    entries
}

/// 打开 sessions alt-screen 双栏浮层。
pub(crate) fn open_session_overlay(state: &mut UiState, entries: Vec<SessionEntry>) {
    state.overlay = Some(LocalOverlay::Sessions {
        pager: TasksPager::default(),
        entries,
    });
}

/// 打开 `/prompt` 提示词选择器（经 `smart-prompt` 插件扩展快照读取）。
pub(crate) fn open_prompt_picker(state: &mut UiState, thread: &Arc<AgentThread>) {
    let Some(snap) = thread
        .plugin_snapshot_provider("smart-prompt")
        .and_then(|p| p.snapshot_any())
        .and_then(|any| {
            any.downcast_ref::<zhuye_plugin::native::ActivePromptPolicySnapshot>()
                .cloned()
        })
    else {
        state.history.push(UiHistoryItem::Notice(
            "/prompt: smart-prompt 插件已禁用（disabled_plugins 或 pure profile），无法切换提示词预设。"
                .into(),
        ));
        return;
    };
    let profiles = snap
        .library
        .available_layers()
        .into_iter()
        .filter(|name| name != "default")
        .collect::<Vec<_>>();
    let selected = match snap.selection {
        zhuye_protocol::PromptSelection::Default => 0,
        zhuye_protocol::PromptSelection::Auto => 1,
        zhuye_protocol::PromptSelection::Manual { profile } => profiles
            .iter()
            .position(|name| name == &profile)
            .map_or(0, |index| index + 3),
    };
    state.overlay = Some(LocalOverlay::PromptPicker { selected, profiles });
}

/// 打开 `/image` 图片选择器。
pub(crate) fn open_image_picker(state: &mut UiState) {
    let mut picker = ImagePickerState::default();
    crate::picker::image_picker::scan_cwd(&mut picker);
    state.overlay = Some(LocalOverlay::ImagePicker(picker));
}

/// 打开 `/keymap` 快捷键只读预览选择器。
pub(crate) fn open_keymap_picker(state: &mut UiState) {
    let mut picker = KeymapPickerState::default();
    crate::picker::keymap_picker::fill_defaults(&mut picker);
    state.overlay = Some(LocalOverlay::KeymapPicker(picker));
}

/// 打开 `/statusline` 状态栏配置选择器。
pub(crate) fn open_statusline_picker(state: &mut UiState) {
    state.overlay = Some(LocalOverlay::StatuslinePicker(
        StatuslinePickerState::default(),
    ));
}

/// 打开 `/theme` 调色板选择器（可选初始高亮目标主题名）。
pub(crate) fn open_theme_picker(state: &mut UiState, highlight_name: Option<&str>) {
    let mut picker = ThemePickerState::default();
    if let Some(name) = highlight_name {
        if let Some(idx) = picker.themes.iter().position(|t| t.id == name) {
            picker.selected = idx;
        }
    }
    state.overlay = Some(LocalOverlay::ThemePicker(picker));
}

/// 打开 `/skills` 技能中心选择器（优先读取共享 `SkillsCatalog` + 内置参考技能）。
pub(crate) fn open_skills_hub(state: &mut UiState) {
    state.overlay = Some(LocalOverlay::SkillsHub(
        crate::picker::skills_hub::populate_from_catalog(state.skills_catalog.as_deref()),
    ));
}

/// 打开 `/checkpoint` git 快照浮层并刷新列表。
pub(crate) fn open_checkpoint_overlay(state: &mut UiState) {
    state.overlay = Some(LocalOverlay::Checkpoint(
        crate::picker::checkpoint_overlay::CheckpointOverlayState::default(),
    ));
    refresh_checkpoint_overlay(state);
}

/// 从 git 刷新当前 checkpoint 列表。
pub(crate) fn refresh_checkpoint_overlay(state: &mut UiState) {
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
            if let Some(LocalOverlay::Checkpoint(o)) = state.overlay.as_mut() {
                o.entries = entries;
                o.selected = o.selected.min(n.saturating_sub(1));
            }
            if n == 0 {
                state.history.push(UiHistoryItem::Notice(
                    "📸 no checkpoints yet — press `c` in /checkpoint to create one.".into(),
                ));
            }
        }
        Err(e) => state.history.push(UiHistoryItem::Notice(format!(
            "📸 cannot list checkpoints: {e}"
        ))),
    }
}

/// 打开 `/fork` user prompt 选择浮层。
pub(crate) fn open_fork_select(state: &mut UiState) {
    let _ = open_fork_select_with_name(state, None);
}

/// 打开 `/fork` user prompt 选择浮层，并附带可选目标分支名；若暂无用户消息则返回 `false`。
pub(crate) fn open_fork_select_with_name(state: &mut UiState, branch_name: Option<String>) -> bool {
    use crate::picker::fork_rewind::{ForkRewindMode, populate_from_history};
    let Some(mut overlay) = populate_from_history(&state.history, ForkRewindMode::Fork) else {
        state.history.push(UiHistoryItem::Notice(
            "/fork: no user prompts to fork from yet.".into(),
        ));
        return false;
    };
    overlay.fork_branch_name = branch_name;
    state.overlay = Some(LocalOverlay::ForkRewind(overlay));
    true
}

/// 打开 `/rewind` user prompt 选择浮层。
pub(crate) fn open_rewind_select(state: &mut UiState) {
    use crate::picker::fork_rewind::{ForkRewindMode, populate_from_history};
    let Some(overlay) = populate_from_history(&state.history, ForkRewindMode::Rewind) else {
        state.history.push(UiHistoryItem::Notice(
            "/rewind: no user prompts to rewind to yet.".into(),
        ));
        return;
    };
    state.overlay = Some(LocalOverlay::ForkRewind(overlay));
}

/// alt-screen 浮层翻页键处理；消费时返回 `true`。
pub(crate) fn overlay_scroll_key(state: &mut UiState, code: KeyCode) -> bool {
    let page = 10usize;
    let Some(overlay) = state.overlay.as_mut() else {
        return false;
    };
    if let Some(pager) = overlay.transcript_pager_mut() {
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
    if let Some(pager) = overlay.tasks_pager_mut() {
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

/// 绘制全屏 alt-screen 浮层。
pub(crate) fn render_alt_screen_overlay(frame: &mut Frame<'_>, state: &mut UiState, width: u16) {
    let history_stamp = (state.history_epoch, state.history_trimmed_total);
    let Some(ref mut overlay) = state.overlay else {
        return;
    };
    match overlay {
        LocalOverlay::Transcript(pager)
        | LocalOverlay::Split(pager)
        | LocalOverlay::Diff(pager) => pager.draw(frame),
        LocalOverlay::Tasks(pager) => pager.draw(
            frame,
            &state.history,
            &state.cwd,
            history_stamp,
            TasksPaneData::Tasks {
                plan_steps: &state.plan_steps,
                agents: &state.agents,
                bg_tasks: &state.bg_tasks,
            },
            width,
        ),
        LocalOverlay::Sessions { pager, entries } => pager.draw(
            frame,
            &state.history,
            &state.cwd,
            history_stamp,
            TasksPaneData::Sessions { entries },
            width,
        ),
        _ => {}
    }
}

/// 绘制居中覆盖层（引擎 `plan_enter_request` 弹窗 + 互斥 `LocalOverlay` 选择器）。
pub(crate) fn render_centered_overlays(frame: &mut Frame<'_>, state: &UiState, area: Rect) {
    if let Some(ref req) = state.pending.plan_enter_request {
        let modal = interaction_widgets::plan_enter_request_block(req);
        let modal_area = centered_rect(70, 55, area);
        frame.render_widget_ref(Clear, modal_area);
        frame.render_widget_ref(modal, modal_area);
    }

    let Some(ref overlay) = state.overlay else {
        return;
    };
    match overlay {
        LocalOverlay::PromptPicker { selected, profiles } => {
            let popup = centered_rect(60, 70, area);
            let visible = usize::from(popup.height.saturating_sub(2));
            let first = (*selected + 1).saturating_sub(visible);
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
        LocalOverlay::ImagePicker(picker) => {
            crate::picker::image_picker::draw(picker, frame, area);
        }
        LocalOverlay::KeymapPicker(picker) => {
            crate::picker::keymap_picker::draw(picker, frame, area);
        }
        LocalOverlay::StatuslinePicker(picker) => {
            crate::picker::statusline_picker::draw(picker, frame, area);
        }
        LocalOverlay::ThemePicker(picker) => {
            crate::picker::theme_picker::draw(picker, frame, area);
        }
        LocalOverlay::Checkpoint(o) => {
            crate::picker::checkpoint_overlay::draw(o, frame, area);
        }
        LocalOverlay::CheckpointRewindConfirm { sha } => {
            crate::picker::checkpoint_overlay::draw_confirm(sha, frame, area);
        }
        LocalOverlay::ForkRewind(o) => {
            crate::picker::fork_rewind::draw(o, &state.history, frame, area);
        }
        LocalOverlay::CopyHistory(o) => {
            crate::picker::copy_history::draw(o, frame, area);
        }
        LocalOverlay::SkillsHub(o) => {
            crate::picker::skills_hub::draw(o, frame, area);
        }
        LocalOverlay::Transcript(_)
        | LocalOverlay::Split(_)
        | LocalOverlay::Diff(_)
        | LocalOverlay::Tasks(_)
        | LocalOverlay::Sessions { .. } => {}
    }
}

/// 居中矩形：`percent_x`/`percent_y` 为 0-100 占比，并做窄屏下限钳制。
pub(crate) fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let pop_w = area.width.saturating_mul(percent_x) / 100;
    let pop_h = area.height.saturating_mul(percent_y) / 100;
    let pop_w = pop_w.max(40).min(area.width);
    let pop_h = pop_h.max(10).min(area.height);
    let x = area.x + (area.width.saturating_sub(pop_w)) / 2;
    let y = area.y + (area.height.saturating_sub(pop_h)) / 2;
    Rect::new(x, y, pop_w, pop_h)
}

#[cfg(test)]
mod split_overlay_tests {
    use super::*;
    use crate::adapter::SubagentView;

    /// F49：open_split_overlay 用最近 2 个子代理快照填充 `LocalOverlay::Split`；
    /// 空注册表显示诚实空态行，不伪造双栏。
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
            SubagentView {
                id: "c1".into(),
                role: "explorer".into(),
                running: true,
                current_tool: Some("Read".into()),
                iteration: 2,
                total_tokens: 100,
            },
            SubagentView {
                id: "c2".into(),
                role: "tester".into(),
                running: true,
                current_tool: None,
                iteration: 1,
                total_tokens: 50,
            },
        ]);
        open_split_overlay(&mut state);
        let Some(LocalOverlay::Split(pager)) = state.overlay else {
            panic!("预期 LocalOverlay::Split");
        };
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
        let Some(LocalOverlay::Split(pager)) = state.overlay else {
            panic!("预期 LocalOverlay::Split");
        };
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
        let Some(LocalOverlay::Split(pager)) = state.overlay else {
            panic!("预期 LocalOverlay::Split");
        };
        let s: String = pager
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.clone())
            .collect();
        assert!(s.contains("three"), "最新 feed 可见: {s}");
        assert!(!s.contains("[role-c1]"), "只取最近 2 个: {s}");
    }

    #[tokio::test]
    async fn open_prompt_picker_handles_disabled_smart_prompt_plugin() {
        let reg = Arc::new(zhuye_llm::ModelRegistry::new());
        let tools = Arc::new(zhuye_tools::ToolRegistry::default());
        let thread = Arc::new(zhuye_core::AgentThread::new(
            zhuye_core::AgentConfig::new("mock/mock-1", std::path::PathBuf::from(".")),
            reg,
            tools,
            None,
            None,
        ));
        let mut state = UiState::default();
        open_prompt_picker(&mut state, &thread);
        assert!(
            state.overlay.is_none(),
            "未挂载 smart-prompt 时不应打开空选择器"
        );
        assert!(
            matches!(
                state.history.last(),
                Some(UiHistoryItem::Notice(msg)) if msg.contains("smart-prompt")
            ),
            "应推送明确插件禁用提示"
        );
    }
}
