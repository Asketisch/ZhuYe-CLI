//! 稳定 TUI 的 inline 视口与全屏帧绘制。
//!
//! 与 [`super::layout::BottomStackLayout`] 和 [`super::overlay`] 协作，
//! 分别承担流式 live 区估算、底部锚定叠放与全屏 history 渲染。

use super::layout::BottomStackLayout;
use super::overlay;
use crate::events::UiState;
use crate::history_render;
use crate::tui_core::custom_terminal::Frame;
use crate::tui_core::history_cell::HistoryCell;
use crate::tui_core::markdown_render::render_markdown_text;
use crate::views::interaction_widgets;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

/// 计算 live 区要渲染的折行内容及总高度。
///
/// 流式已稳定行已在 `apply_event` 期间推入 scrollback，此处仅绘制：
/// - `live_thinking` 实时思考缓冲
/// - `stream.tail_display_lines` / `live[committed_live_len..]` 未提交正文
/// - `tool_args` 进行中工具参数渐进预览
/// - `tool_live` 正在运行工具的输出尾部
pub(crate) fn compute_live_region(state: &mut UiState, width: u16) -> (Vec<Line<'static>>, u16) {
    // 优先级 0：思考流（reasoning delta 缓冲）。
    if !state.live_thinking.is_empty() {
        let cell = crate::history_render::cells::thinking_cell(state.live_thinking.clone());
        let lines = cell.display_lines(width);
        let h = lines_height(&lines, width);
        return (lines, h);
    }

    // 流式进行中：显示尚未 commit 到 scrollback 的 tail。
    if let Some(stream) = state.stream.as_mut()
        && stream.has_live_tail()
    {
        let tail = stream.tail_display_lines(state.last_stream_width);
        if !tail.is_empty() {
            let h = lines_height(&tail, width);
            return (tail, h);
        }
    }

    // 一般路径：显示 `state.live` 中尚未提交进 scrollback 的部分。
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
            let h = lines_height(&live_text.lines, width);
            return (live_text.lines, h);
        }
    }

    // 工具参数流式预览（最多显示 3 个并行工具）。
    if !state.tool_args.is_empty() {
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines: Vec<Line<'static>> = Vec::new();
        for s in state.tool_args.iter().take(3) {
            if let Some(primary) =
                crate::views::tool_args::format_primary(&s.tool, &s.preview.primary)
            {
                lines.push(Line::from(Span::styled(primary, dim)));
            }
            if let Some(body) =
                crate::views::tool_args::format_body(s.preview.body_len, &s.preview.body_tail)
            {
                lines.push(Line::from(Span::styled(body, dim)));
            }
        }
        if !lines.is_empty() {
            let h = lines_height(&lines, width);
            return (lines, h);
        }
    }

    // 工具输出流式 tail（最多 10 行，转义终端控制序列）。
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

/// 按显示宽度折行估算总行数，与 `Paragraph::wrap` 保持一致。
pub(crate) fn lines_height(lines: &[Line<'_>], width: u16) -> u16 {
    let wrap_w = usize::from(width.max(1));
    let mut rows: u16 = 0;
    for line in lines {
        let w = line.width().max(1);
        let line_rows = w.div_ceil(wrap_w);
        rows = rows.saturating_add(u16::try_from(line_rows).unwrap_or(u16::MAX).max(1));
    }
    rows.max(if lines.is_empty() { 0 } else { 1 })
}

/// inline 视口渲染。
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    let area = frame.area();
    let width = area.width;
    let stack = BottomStackLayout::compute(state, width, screen_height, live_h);
    let status_h = stack.status_h;
    let layout = stack.split_inline(area);

    if !live_lines.is_empty() {
        frame.render_widget_ref(
            Paragraph::new(live_lines.to_vec()).wrap(Wrap { trim: false }),
            layout[0],
        );
    }

    if let Some(ref plan) = state.pending.plan_approval {
        frame.render_widget_ref(interaction_widgets::plan_approval_prompt(plan), layout[1]);
    }
    if let Some(ref pending) = state.pending.approval {
        frame.render_widget_ref(interaction_widgets::approval_block(pending), layout[2]);
    }
    if let Some(ref question) = state.pending.question {
        frame.render_widget_ref(interaction_widgets::question_block(question), layout[3]);
    }
    if let Some(ref ask) = state.pending.ask_user {
        frame.render_widget_ref(interaction_widgets::ask_user_block(ask), layout[4]);
    }
    if let Some(ref mcp) = state.pending.mcp_elicitation {
        frame.render_widget_ref(interaction_widgets::mcp_elicitation_block(mcp), layout[5]);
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
        if status_h >= 2
            && let Some(ref metrics) = state.metrics_line
        {
            hud_lines.push(metrics.clone());
        }
        frame.render_widget_ref(Paragraph::new(hud_lines), layout[7]);
    }

    overlay::render_centered_overlays(frame, state, area);
}

/// 全屏模式渲染：历史区占满顶部剩余空间，其余交互条/composer/HUD 贴底。
pub(crate) fn draw_fullscreen(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    let area = frame.area();
    let width = area.width;
    let stack = BottomStackLayout::compute(state, width, screen_height, live_h);
    let status_h = stack.status_h;
    let layout = stack.split_fullscreen(area);

    let mut all_lines: Vec<Line<'static>> = Vec::new();
    for item in &state.history {
        all_lines.extend(history_render::fullscreen_item_to_lines(
            item, width, &state.cwd,
        ));
    }
    let wrap_total = lines_height(&all_lines, width);
    let scroll_rows = wrap_total
        .saturating_sub(layout[0].height)
        .saturating_sub(state.history_scroll_offset.min(wrap_total));
    frame.render_widget_ref(
        Paragraph::new(all_lines)
            .scroll((scroll_rows, 0))
            .wrap(Wrap { trim: false }),
        layout[0],
    );

    if !live_lines.is_empty() {
        frame.render_widget_ref(
            Paragraph::new(live_lines.to_vec()).wrap(Wrap { trim: false }),
            layout[1],
        );
    }
    if let Some(ref plan) = state.pending.plan_approval {
        frame.render_widget_ref(interaction_widgets::plan_approval_prompt(plan), layout[2]);
    }
    if let Some(ref pending) = state.pending.approval {
        frame.render_widget_ref(interaction_widgets::approval_block(pending), layout[3]);
    }
    if let Some(ref question) = state.pending.question {
        frame.render_widget_ref(interaction_widgets::question_block(question), layout[4]);
    }
    if let Some(ref ask) = state.pending.ask_user {
        frame.render_widget_ref(interaction_widgets::ask_user_block(ask), layout[5]);
    }
    if let Some(ref mcp) = state.pending.mcp_elicitation {
        frame.render_widget_ref(interaction_widgets::mcp_elicitation_block(mcp), layout[6]);
    }
    let composer_area = layout[7];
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
        if status_h >= 2
            && let Some(ref metrics) = state.metrics_line
        {
            hud_lines.push(metrics.clone());
        }
        frame.render_widget_ref(Paragraph::new(hud_lines), layout[8]);
    }

    overlay::render_centered_overlays(frame, state, area);
}
