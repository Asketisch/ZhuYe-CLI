//! 稳定 TUI 的 inline 视口与全屏帧绘制。
//!
//! 与 [`super::layout::BottomStackLayout`] 和 [`super::overlay`] 协作，
//! 分别承担流式 live 区估算、底部锚定叠放与全屏 history 渲染。

use super::layout::BottomStackLayout;
use super::overlay;
use crate::events::UiState;
use crate::history_render;
use crate::tui_core::custom_terminal::Frame;
use crate::tui_core::markdown_render::render_markdown_text_with_width_and_cwd;
use crate::views::interaction_widgets;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

/// 向下对齐至有效 UTF-8 字符边界（兼容 MSRV 1.89）。
#[inline]
fn floor_char_boundary_compat(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 轻量 FNV-1a 64-bit 哈希，用于工具流尾部的缓存校验。
#[inline]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[inline]
fn line_visual_rows(line: &Line<'_>, width: u16) -> (usize, bool) {
    let wrap_w = usize::from(width.max(1));
    let w = line.width().max(1);
    (w.div_ceil(wrap_w), w > wrap_w)
}

/// 计算 live 区要渲染的折行内容及总高度。
///
/// 流式已稳定行已在 `apply_event` 期间推入 scrollback，此处仅绘制：
/// - `live_thinking` 实时思考缓冲
/// - `stream.tail_display_lines` / `live[committed_live_len..]` 未提交正文
/// - `tool_args` 进行中工具参数渐进预览
/// - `tool_live` 正在运行工具的输出尾部
pub(crate) fn compute_live_region(state: &mut UiState, width: u16) -> (Vec<Line<'static>>, u16) {
    // 优先级 0：思考流（reasoning delta 缓冲，直接按切片构行免去额外 String 克隆）。
    if !state.live_thinking.is_empty() {
        let lines = crate::history_render::cells::thinking_cell_lines(&state.live_thinking);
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
        let bound = floor_char_boundary_compat(&state.live, state.committed_live_len);
        let uncommitted_raw = &state.live[bound..];
        let display = history_render::sanitize_agent_display_cow(uncommitted_raw);
        let display = display.trim_end_matches('\n');
        if !display.is_empty() {
            let mut live_text =
                render_markdown_text_with_width_and_cwd(display, None, Some(&state.cwd));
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

    // 工具参数流式预览（按需刷新可见的最多 3 个并行工具，跳过不可见解析）。
    if !state.tool_args.is_empty() {
        let dim = Style::default().fg(Color::DarkGray);
        let mut lines: Vec<Line<'static>> = Vec::with_capacity(6);
        for s in state.tool_args.iter_mut().take(3) {
            s.ensure_preview_fresh();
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

    // 工具输出流式 tail（最多 10 行，转义终端控制序列，命中缓存免重复解析）。
    if let Some(tl) = &state.tool_live {
        let tail = tl.tail.trim_end_matches('\n');
        if !tail.is_empty() {
            let tail_hash = fnv1a_64(tail.as_bytes());
            let cache = &mut state.tool_live_cache;
            if cache.call_id == tl.call_id
                && cache.tail_len == tail.len()
                && cache.tail_hash == tail_hash
                && !cache.lines.is_empty()
            {
                let h = lines_height(&cache.lines, width);
                return (cache.lines.clone(), h);
            }

            let mut rev_tail: Vec<&str> = Vec::with_capacity(10);
            for line in tail.lines().rev().take(10) {
                rev_tail.push(line);
            }
            let dim = Style::default().fg(Color::DarkGray);
            let mut lines: Vec<Line<'static>> = Vec::with_capacity(rev_tail.len());
            for (idx, l) in rev_tail.iter().rev().enumerate() {
                let mut safe_line = crate::ansi_escape::ansi_escape_line(l);
                for span in &mut safe_line.spans {
                    span.style = span.style.fg(Color::DarkGray);
                }
                if idx == 0 {
                    safe_line
                        .spans
                        .insert(0, Span::styled(format!("⚒ {} ▷ ", tl.tool), dim));
                }
                lines.push(safe_line);
            }
            cache.call_id.clear();
            cache.call_id.push_str(&tl.call_id);
            cache.tail_len = tail.len();
            cache.tail_hash = tail_hash;
            cache.lines = lines.clone();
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

/// inline 视口渲染（消费 `live_lines` 所有权，避免每帧 `.to_vec()` 克隆）。
pub(crate) fn draw_with_stack(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    stack: &BottomStackLayout,
    live_lines: Vec<Line<'static>>,
) {
    let area = frame.area();
    let status_h = stack.status_h;
    let layout = stack.split_inline(area);

    if !live_lines.is_empty() {
        frame.render_widget_ref(
            Paragraph::new(live_lines).wrap(Wrap { trim: false }),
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

/// inline 视口渲染（兼容测试直接传切片签名）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    let stack = BottomStackLayout::compute(state, frame.area().width, screen_height, live_h);
    draw_with_stack(frame, state, &stack, live_lines.to_vec());
}

fn sync_fullscreen_cache(state: &mut UiState, width: u16) {
    let theme_revision = crate::tui_core::render::highlight::syntax_theme_revision();
    let screen_reader = crate::term::terminal::screen_reader_enabled();
    let epoch = state.history_epoch;
    let trimmed_total = state.history_trimmed_total;
    let cache = &mut state.fullscreen_cache;

    let mut rebuild = cache.width != width
        || cache.theme_revision != theme_revision
        || cache.screen_reader != screen_reader
        || cache.epoch != epoch
        || trimmed_total < cache.trimmed_total;

    if !rebuild && trimmed_total > cache.trimmed_total {
        let delta_trim = usize::try_from(trimmed_total - cache.trimmed_total).unwrap_or(usize::MAX);
        if delta_trim >= cache.item_line_counts.len() {
            rebuild = true;
        } else {
            let mut drop_lines = 0usize;
            for _ in 0..delta_trim {
                drop_lines += cache.item_line_counts.pop_front().unwrap_or(0);
            }
            let actual_drop = drop_lines.min(cache.lines.len());
            for line in cache.lines.drain(..actual_drop) {
                let (rows, overwide) = line_visual_rows(&line, width);
                cache.total_rows = cache.total_rows.saturating_sub(rows);
                if overwide {
                    cache.overwide_count = cache.overwide_count.saturating_sub(1);
                }
            }
            cache.trimmed_total = trimmed_total;
        }
    }

    if !rebuild && state.history.len() < cache.item_line_counts.len() {
        rebuild = true;
    }

    if rebuild {
        cache.width = width;
        cache.theme_revision = theme_revision;
        cache.screen_reader = screen_reader;
        cache.epoch = epoch;
        cache.trimmed_total = trimmed_total;
        cache.item_line_counts.clear();
        cache.lines.clear();
        cache.total_rows = 0;
        cache.overwide_count = 0;
    }

    let start_idx = cache.item_line_counts.len();
    for item in &state.history[start_idx..] {
        let rendered = history_render::fullscreen_item_to_lines(item, width, &state.cwd);
        cache.item_line_counts.push_back(rendered.len());
        for line in &rendered {
            let (rows, overwide) = line_visual_rows(line, width);
            cache.total_rows = cache.total_rows.saturating_add(rows);
            if overwide {
                cache.overwide_count = cache.overwide_count.saturating_add(1);
            }
        }
        cache.lines.extend(rendered);
    }
}

/// 全屏模式渲染（增量历史缓存 + 无超宽折行时仅克隆可见视口窗）。
pub(crate) fn draw_fullscreen_with_stack(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    stack: &BottomStackLayout,
    live_lines: Vec<Line<'static>>,
) {
    let area = frame.area();
    let width = area.width;
    let status_h = stack.status_h;
    let layout = stack.split_fullscreen(area);

    sync_fullscreen_cache(state, width);
    {
        let cache = &state.fullscreen_cache;
        let wrap_total = u16::try_from(cache.total_rows).unwrap_or(u16::MAX);
        let scroll_rows = wrap_total
            .saturating_sub(layout[0].height)
            .saturating_sub(state.history_scroll_offset.min(wrap_total));
        if cache.lines.is_empty() {
            frame.render_widget_ref(Paragraph::new(Vec::<Line<'static>>::new()), layout[0]);
        } else if cache.overwide_count == 0 {
            let start = usize::from(scroll_rows).min(cache.lines.len());
            let end = start
                .saturating_add(usize::from(layout[0].height))
                .min(cache.lines.len());
            frame.render_widget_ref(
                Paragraph::new(cache.lines[start..end].to_vec()).wrap(Wrap { trim: false }),
                layout[0],
            );
        } else {
            frame.render_widget_ref(
                Paragraph::new(cache.lines.clone())
                    .scroll((scroll_rows, 0))
                    .wrap(Wrap { trim: false }),
                layout[0],
            );
        }
    }

    if !live_lines.is_empty() {
        frame.render_widget_ref(
            Paragraph::new(live_lines).wrap(Wrap { trim: false }),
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

/// 全屏模式渲染（兼容测试直接传切片签名）。
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn draw_fullscreen(
    frame: &mut Frame<'_>,
    state: &mut UiState,
    screen_height: u16,
    live_lines: &[Line<'static>],
    live_h: u16,
) {
    let stack = BottomStackLayout::compute(state, frame.area().width, screen_height, live_h);
    draw_fullscreen_with_stack(frame, state, &stack, live_lines.to_vec());
}
