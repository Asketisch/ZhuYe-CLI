//! ZhuYe 侧历史渲染：走 ZhuYe `HistoryCell` 路径。
//!
//! 用 `UserHistoryCell` / `AgentMarkdownCell` / `PlainHistoryCell` 等生成
//! `display_lines`，再经 `insert_history_lines` 写入原生 scrollback，避免自制
//! 前缀与 live 区样式不一致导致的「双份」观感。

pub(crate) mod cells;
pub(crate) mod marker;
pub mod notify;
pub mod statusline;

use crate::adapter::UiHistoryItem;
use crate::tui_core::history_cell::{
    AgentMarkdownCell, HistoryCell, new_error_event, new_proposed_plan, new_user_prompt,
    new_warning_event,
};
use ratatui::text::Line;
use std::borrow::Cow;
use std::path::Path;

/// ZhuYe/GAIA 协议收口标记；仅用于 TUI 展示剥离，不改持久化原文。
const FINAL_ANSWER_MARKER: &str = "FINAL ANSWER:";

/// 仅剥离 `FINAL ANSWER:` 协议标记（无标记/单侧保留时零分配返回 `Cow::Borrowed`）。
fn strip_final_answer_marker(raw: &str) -> Cow<'_, str> {
    let Some(idx) = raw.rfind(FINAL_ANSWER_MARKER) else {
        return Cow::Borrowed(raw);
    };

    let before = raw[..idx].trim_end();
    let after = raw[idx + FINAL_ANSWER_MARKER.len()..].trim();

    if after.is_empty() {
        return Cow::Borrowed(before);
    }
    if before.is_empty() {
        return Cow::Borrowed(after);
    }

    // 解说已包含答案，或两者相同 → 只保留解说（去掉 marker 行）。
    if before == after || before.contains(after) {
        return Cow::Borrowed(before);
    }

    // 保留解说 + 答案正文，不显示 FINAL ANSWER: 字样。
    Cow::Owned(format!("{before}\n\n{after}"))
}

/// 剥离 `FINAL ANSWER:` 协议标记并清理终端控制序列（无标记且干净时零分配）。
pub fn sanitize_agent_display_cow(raw: &str) -> Cow<'_, str> {
    match strip_final_answer_marker(raw) {
        Cow::Borrowed(s) => crate::ansi_escape::strip_terminal_controls(s, true),
        Cow::Owned(s) => match crate::ansi_escape::strip_terminal_controls(&s, true) {
            Cow::Borrowed(_) => Cow::Owned(s),
            Cow::Owned(clean) => Cow::Owned(clean),
        },
    }
}

/// 剥离 `FINAL ANSWER:` 协议标记与终端控制序列，并在解说与答案相同时去重。
///
/// 模型常输出「解说 + FINAL ANSWER: 同文」，原样渲染会看起来像双份回复。
pub fn sanitize_agent_display_text(raw: &str) -> String {
    sanitize_agent_display_cow(raw).into_owned()
}

/// 将一条 `UiHistoryItem` 静态分发渲染为 `Line<'static>`（零 `Box<dyn HistoryCell>` 堆分配）。
pub fn history_item_to_lines(item: &UiHistoryItem, width: u16, cwd: &Path) -> Vec<Line<'static>> {
    // StreamedAgent / StreamedThinking 的行已在流式过程中（逐行 / 整段 flush）插入
    // scrollback，这里直接返回空，避免把整段再渲染一次造成「双份」
    // （仅 transcript / copy overlay 会取用其原文）。
    let raw_lines = match item {
        UiHistoryItem::StreamedAgent(_) | UiHistoryItem::StreamedThinking(_) => {
            return Vec::new();
        }
        UiHistoryItem::User(text) | UiHistoryItem::UserAnswer(text) => {
            new_user_prompt(text.clone(), Vec::new(), Vec::new(), Vec::new()).display_lines(width)
        }
        UiHistoryItem::Agent(text) => {
            let display = sanitize_agent_display_cow(text).into_owned();
            AgentMarkdownCell::new_with_inline_visualizations(display, cwd, None)
                .display_lines(width)
        }
        UiHistoryItem::Thinking(text) => return cells::thinking_cell_lines(text),
        UiHistoryItem::ToolCall {
            name,
            output,
            error,
            elapsed_ms,
            diff: _,
            args,
        } => {
            return cells::tool_call_cell(name, output, *error, *elapsed_ms, args.as_deref())
                .into_lines();
        }
        UiHistoryItem::Separator {
            elapsed_secs,
            had_work,
            turn_cost,
        } => {
            return cells::separator_cell(*elapsed_secs, *had_work, *turn_cost).into_lines();
        }
        UiHistoryItem::Plan(text) => {
            let clean = crate::ansi_escape::strip_terminal_controls(text, true).into_owned();
            new_proposed_plan(clean, cwd).display_lines(width)
        }
        UiHistoryItem::Error(text) => {
            let clean = crate::ansi_escape::strip_terminal_controls(text, true).into_owned();
            new_error_event(clean).display_lines(width)
        }
        UiHistoryItem::Notice(text) => {
            let clean = crate::ansi_escape::strip_terminal_controls(text, true).into_owned();
            new_warning_event(clean).display_lines(width)
        }
        // Banner 由 `tui/mod.rs::run_async` 在启动时 push,内容已预渲染好,
        // 此处仅原样送出(避免重复绘制破坏渐变锚点)。
        UiHistoryItem::Banner(lines) => return lines.clone(),
    };
    // 老 TUI 标记字形:把 ZhuYe 的 `› `/`• ` 改写成 `▶ `/`● `(彩色)。
    marker::apply_legacy_markers(item, raw_lines)
}

/// 全屏模式专用:与 [`history_item_to_lines`] 相同,但 `StreamedAgent` /
/// `StreamedThinking` 也渲染。
///
/// inline 模式靠流式逐行注入原生 scrollback,所以 `history_item_to_lines` 对这两
/// 个变体早返回空;全屏模式没有 scrollback 注入路径,历史须从 `state.history`
/// 一次性渲染,这两个变体必须输出完整内容。
pub fn fullscreen_item_to_lines(
    item: &UiHistoryItem,
    width: u16,
    cwd: &Path,
) -> Vec<Line<'static>> {
    match item {
        UiHistoryItem::StreamedAgent(text) => {
            let display = sanitize_agent_display_cow(text).into_owned();
            let lines = AgentMarkdownCell::new_with_inline_visualizations(display, cwd, None)
                .display_lines(width);
            marker::apply_legacy_markers(item, lines)
        }
        UiHistoryItem::StreamedThinking(text) => cells::thinking_cell_lines(text),
        _ => history_item_to_lines(item, width, cwd),
    }
}

/// 渲染单条历史（兼容旧 adapter 调用点）。
pub fn render_history_item(item: &UiHistoryItem, width: u16) -> Vec<Line<'static>> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    history_item_to_lines(item, width, &cwd)
}

#[cfg(test)]
mod sanitize_tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn sanitize_dedupes_identical_final_answer() {
        let raw = "你好！有什么我可以帮你的吗？😊\n\nFINAL ANSWER: 你好！有什么我可以帮你的吗？😊";
        let out = sanitize_agent_display_text(raw);
        assert_eq!(out, "你好！有什么我可以帮你的吗？😊");
        assert!(!out.contains("FINAL ANSWER"));
    }

    #[test]
    fn sanitize_keeps_commentary_and_distinct_answer() {
        let raw = "根据搜索结果，答案是 42。\n\nFINAL ANSWER: 42";
        let out = sanitize_agent_display_text(raw);
        assert!(!out.contains("FINAL ANSWER"));
        // before.contains(after) → 只用 before
        assert_eq!(out, "根据搜索结果，答案是 42。");
    }

    #[test]
    fn sanitize_keeps_both_when_answer_not_in_commentary() {
        let raw = "让我查一下。\n\nFINAL ANSWER: green, white";
        let out = sanitize_agent_display_text(raw);
        assert!(!out.contains("FINAL ANSWER"));
        assert!(out.contains("让我查一下"));
        assert!(out.contains("green, white"));
    }

    #[test]
    fn sanitize_only_final_answer_line() {
        let out = sanitize_agent_display_text("FINAL ANSWER: 42");
        assert_eq!(out, "42");
    }

    #[test]
    fn sanitize_passthrough_without_marker() {
        let raw = "普通回复，无标记";
        assert_eq!(sanitize_agent_display_text(raw), raw);
    }

    #[test]
    fn history_item_to_lines_banner_passes_through() {
        // banner 在 `tui/mod.rs` 启动期被 push 进 history,
        // `history_item_to_lines` 必须原样透传,不被 marker 改写。
        let cell = cells::banner_cell("0.4.0-test");
        let banner_lines = cell.display_lines(80);
        let item = UiHistoryItem::Banner(banner_lines.clone());
        let out = history_item_to_lines(&item, 80, Path::new("."));
        assert_eq!(
            out.len(),
            banner_lines.len(),
            "banner 应原样透传, 行数不变化"
        );
        // 透传内容应保留首字符渐变色(Color::Rgb),不被 marker 改写成纯文本。
        let first_span_fg = out[9].spans[0].style.fg;
        assert!(
            matches!(first_span_fg, Some(Color::Rgb(..))),
            "banner 渐变色应被透传, 实为 {first_span_fg:?}"
        );
    }

    #[test]
    fn sanitize_strips_csi_and_osc_sequences() {
        let raw = "前\x1b[2J\x1b]0;EVIL_TITLE\x07中\x1b]8;;https://evil.invalid\x07链接\x1b]8;;\x07\x1b[31m后\x1b[0m";
        let out = sanitize_agent_display_text(raw);
        assert_eq!(out, "前中链接后");
        assert!(!out.contains('\x1b'));
        assert!(!out.contains("EVIL_TITLE"));
        assert!(!out.contains("evil.invalid"));
    }

    #[test]
    fn sanitize_strips_controls_after_final_answer_dedupe() {
        let raw = "解说\x1b]0;T\x07正文\n\nFINAL ANSWER: 42\x1b[2K";
        let out = sanitize_agent_display_text(raw);
        assert_eq!(out, "解说正文\n\n42");
        assert!(!out.contains('\x1b'));
    }
}
