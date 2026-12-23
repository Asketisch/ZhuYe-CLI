//! ZhuYe-CLI 侧本地 HistoryCell 构造器(工具调用 / 思考行 / 回合分隔 / 启动 banner)。
//!
//! 这些是「老 TUI 样式」的薄封装:不 fork 上游单元,而是把手工排好的
//! `Line` 包进 `PlainHistoryCell`(已 `pub(crate)`)。老 TUI 的字形
//! (`✓ ✗ …`)+ 配色在这里复刻,适配新 TUI 的原生 scrollback 模型
//! (工具输出截断而非可折叠交互)。

use crate::ansi_escape::ansi_escape_line;
use crate::tui_core::history_cell::PlainHistoryCell;
use crate::tui_core::live_wrap::take_prefix_by_width;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// 工具输出最大展示行数(超出截断 + `… (+N more lines)` 提示)。
const MAX_OUTPUT_LINES: usize = 5;

/// 格式化耗时:毫秒级显示工具的轻量调用。
fn fmt_tool_elapsed(elapsed_ms: u64) -> String {
    if elapsed_ms < 1000 {
        format!("{elapsed_ms}ms")
    } else {
        let secs = elapsed_ms / 1000;
        crate::tui_core::status_indicator_widget::fmt_elapsed_compact(secs)
    }
}

/// 工具调用单元:`✓/✗ tool_name (Nms)` + 截断输出。
///
/// - 首行 `✓ name (Nms)` 绿色粗体 / `✗ name (Nms)` 红色(`error=true`)。
/// - 输出截断到前 [`MAX_OUTPUT_LINES`] 行,超出加 `… (+N more lines)` dim。
/// - 输出每行 `│   ` 暗灰前缀 + 白字;错误输出标红。
/// - F49:screen-reader 会话自动折叠为单行摘要(读屏器逐行念多行输出
///   是噪音),行为见 [`tool_call_cell_with`]。
pub fn tool_call_cell(
    name: &str,
    output: &str,
    error: bool,
    elapsed_ms: u64,
    args: Option<&str>,
) -> PlainHistoryCell {
    tool_call_cell_with(
        name,
        output,
        error,
        elapsed_ms,
        args,
        crate::term::terminal::screen_reader_enabled(),
    )
}

/// [`tool_call_cell`] 的可注入版本(供单测)。
///
/// `screen_reader=true` 时富输出折叠为**单行摘要**:只保留头部行
/// (`✓/✗ name (Nms) · args`)+ 一行 dim 摘要「output: N lines (folded for
/// screen reader)」,不再逐行展示 ANSI 着色的输出体。diff / 图片等富
/// 渲染同理由此收口成摘要行。
pub fn tool_call_cell_with(
    name: &str,
    output: &str,
    error: bool,
    elapsed_ms: u64,
    args: Option<&str>,
    screen_reader: bool,
) -> PlainHistoryCell {
    let glyph = if error { "✗" } else { "✓" };
    let head_color = if error { Color::Red } else { Color::Green };
    let mut header_spans = vec![
        Span::styled(
            format!("{glyph} {name}"),
            Style::default().fg(head_color).add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" ({})", fmt_tool_elapsed(elapsed_ms)),
            Style::default().fg(Color::DarkGray),
        ),
    ];
    // v1.5:参数摘要(path / command / 正文长度)—— 让用户一眼看到
    // 「这个工具到底动了哪个文件」。
    if let Some(a) = args.map(str::trim).filter(|a| !a.is_empty()) {
        header_spans.push(Span::styled(
            format!(" · {a}"),
            Style::default().fg(Color::DarkGray),
        ));
    }
    let header = Line::from(header_spans);

    let trimmed = output.trim();
    let mut lines = vec![header];
    // F49:screen-reader 会话 —— 富输出(diff / 图片元数据 / 多行工具结果)
    // 折叠为单行摘要,不逐行念。
    if screen_reader {
        if !trimmed.is_empty() {
            let total = trimmed.lines().count();
            lines.push(Line::from(Span::styled(
                format!("│   output: {total} line(s) (folded for screen reader)"),
                Style::default().fg(Color::DarkGray),
            )));
        }
        return PlainHistoryCell::new(lines);
    }
    if !trimmed.is_empty() {
        let body_color = if error { Color::LightRed } else { Color::White };
        let prefix_style = Style::default().fg(Color::DarkGray);
        let mut total = 0usize;
        // 单遍流式遍历:仅对前 MAX_OUTPUT_LINES 行做 ANSI 转义解析,其余行只计数不分配 Vec。
        for out_line in trimmed.lines() {
            if total < MAX_OUTPUT_LINES {
                let mut line = ansi_escape_line(out_line);
                for span in &mut line.spans {
                    span.style = span.style.fg(body_color);
                }
                line.spans.insert(0, Span::styled("│   ", prefix_style));
                lines.push(line);
            }
            total += 1;
        }
        if total > MAX_OUTPUT_LINES {
            let more = total - MAX_OUTPUT_LINES;
            lines.push(Line::from(Span::styled(
                format!("… (+{more} more lines)"),
                Style::default()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::DIM),
            )));
        }
    }
    PlainHistoryCell::new(lines)
}

/// 将思考文本直接渲染为 `Line<'static>` 列表（无需中间 `PlainHistoryCell` 包装与额外克隆）。
pub fn thinking_cell_lines(text: &str) -> Vec<Line<'static>> {
    let style = Style::default()
        .fg(Color::Magenta)
        .add_modifier(Modifier::ITALIC | Modifier::DIM);
    // 先对整段剥离控制序列，确保跨行 OSC 也能完整清除且不泄漏控制字节。
    let clean = crate::ansi_escape::strip_terminal_controls(text, true);
    let mut lines = Vec::new();
    for (i, line) in clean.lines().enumerate() {
        let prefix = if i == 0 { "… " } else { "  " };
        lines.push(Line::from(Span::styled(format!("{prefix}{line}"), style)));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled("…", style)));
    }
    lines
}

/// 思考行:`… {text}` 暗紫(Magenta)斜体 + DIM。对齐老 TUI `Thinking` 行。
pub fn thinking_cell(text: String) -> PlainHistoryCell {
    PlainHistoryCell::new(thinking_cell_lines(&text))
}

/// 把已渲染好的 `Line` 序列原样包成 `PlainHistoryCell`,用于 banner 这类
/// 渐变锚点必须固定的预渲染内容(走通用 cell 路径会被 marker 改写破坏)。
pub fn prebuilt_cell(lines: Vec<Line<'static>>) -> PlainHistoryCell {
    PlainHistoryCell::new(lines)
}

/// 启动 banner:雄鸡点阵画 + ZHUYE 块字形,logo 配色多段渐变 24-bit。
///
/// 点阵画为 logo(`zhuye-agent/res/clear-logo.png`)的盲文点阵重绘(双带
/// 半调,14 行 × 26 列),替代旧莫比乌斯环装饰;配色沿同一 logo 的主色取样
/// (奶油金 → 金 → 橙 → 红 → 深红)。逐字符双轴插值在多段调色板上生成
/// `Color::Rgb`,普通空格 / braille 空白不染色,空行保留(保持节奏)。
/// banner 在 `tui/mod.rs::run_async` 启动时 push 一条到 history,跟随原生
/// scrollback 自然滚出,并被 `Ctrl-T` transcript 收录。
pub fn banner_cell(version: &str) -> PlainHistoryCell {
    // 调色板:取样自 clear-logo.png 主色(圆环金辉 → 羽尾深红)。
    const PALETTE: [(u8, u8, u8); 6] = [
        (240, 216, 144), // #f0d890 奶油金
        (240, 192, 96),  // #f0c060 金
        (240, 144, 24),  // #f09018 橙
        (240, 120, 0),   // #f07800 深橙
        (192, 0, 0),     // #c00000 红
        (120, 0, 0),     // #780000 深红
    ];

    fn lerp(from: u8, to: u8, t: f32) -> u8 {
        let f = from as f32;
        let tt = to as f32;
        let v = f + (tt - f) * t.clamp(0.0, 1.0);
        v.round() as u8
    }

    // 多段渐变:t ∈ [0,1] 均分到相邻两档色标之间线性插值。
    fn palette_color(t: f32) -> (u8, u8, u8) {
        let scaled = t.clamp(0.0, 1.0) * (PALETTE.len() - 1) as f32;
        let i = (scaled as usize).min(PALETTE.len() - 2);
        let f = scaled - i as f32;
        let (a, b) = (PALETTE[i], PALETTE[i + 1]);
        (lerp(a.0, b.0, f), lerp(a.1, b.1, f), lerp(a.2, b.2, f))
    }

    // 雄鸡点阵画:由 clear-logo.png 按双带半调生成(金环/金羽高光 ≥ 阈值
    // 取实点,红羽身按亮度密度做 Bayer 抖动),14 行 × 26 列,120×30 窗口
    // 内 banner 可完整显示;+ ZHUYE 块字形区。逐字符双轴 t ∈ [0,1]。
    let lines: &[&str] = &[
        "⠀⠀⠀⠀⠀⠀⠀⢈⣌⣮⣾⣿⡷⡷⡷⡧⣦⣌⠈⠀⠀⠀⠀⠀⠀⠀",
        "⠀⠀⠀⠀⢀⣬⣿⡷⠳⠑⢁⠄⠀⠀⢀⠀⠀⠀⠑⡣⢄⠀⠀⠀⠀⠀",
        "⠀⠀⢀⣬⣿⠷⠁⠀⠀⠀⠡⢅⠥⢄⢄⣵⣿⣮⣎⢌⠐⡃⠀⠀⠀⠀",
        "⠀⣀⣿⠷⠁⠀⠀⢀⠀⠀⠀⠑⠣⠥⠳⢑⣝⣽⣿⣿⡆⠄⠁⠀⠀⠀",
        "⢀⣿⠷⢀⡬⡶⡷⡷⡷⣷⣧⢄⠀⠀⡬⢷⣿⣿⠿⣅⠀⠀⠀⠀⠀⠀",
        "⣰⠱⠀⢉⣬⣮⣿⣿⣿⣯⣿⢍⠅⠄⠁⣼⣿⣿⣏⠥⣵⠌⠀⠀⠀⠀",
        "⢵⢀⣾⣿⠷⢳⠕⠕⢅⣝⣽⣽⣿⣯⣷⣷⣿⣿⣿⣯⠈⠁⠀⠀⠀⠀",
        "⠰⣾⠓⢁⢤⣥⡭⠷⠑⢅⣭⣭⣿⣭⣿⣿⣿⣿⠷⣵⠇⠀⠀⠀⠀⠀",
        "⠰⠇⠀⣽⣿⠿⢅⠄⣥⣿⣿⣿⣿⣿⣿⢷⢷⣍⣭⣿⣷⣷⢷⠧⠢⠀",
        "⢀⣍⢌⣱⣿⠅⠱⢵⠷⣷⣷⣿⣿⣿⣿⣿⡷⣷⠷⢵⠥⠥⢁⢈⢈⠀",
        "⠀⠐⠱⣥⢵⡧⠅⠡⠅⠅⠁⠵⣷⣿⠷⠅⠁⢅⢁⢅⢵⣽⡿⠓⠑⠁",
        "⠀⠀⠀⠐⡳⣯⣯⣮⣯⣍⢭⢄⠵⢅⣥⢿⣿⣿⣽⣭⡿⠓⠀⠀⠀⠀",
        "⠀⠀⠀⠀⠀⠀⠑⠑⠑⠑⠱⣧⣯⡵⠳⠳⠳⠳⠑⠁⠀⠀⠀⠀⠀⠀",
        "⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠴⠁⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀⠀",
        "",
        "███████╗ ██╗  ██╗ ██╗   ██╗ ██╗   ██╗  ███████╗",
        "╚══███╔╝ ██║  ██║ ██║   ██║  ╚██╗ ██╔╝ ██╔════╝",
        "  ███╔╝  ███████║ ██║   ██║   ╚████╔╝  █████╗  ",
        " ███╔╝   ██╔══██║ ██║   ██║    ╚██╔╝   ██╔══╝  ",
        "███████╗ ██║  ██║ ╚██████╔╝    ██║     ███████╗",
        "╚══════╝ ╚═╝  ╚═╝  ╚═════╝     ╚═╝     ╚══════╝",
    ];
    let total_rows = lines.len();
    let max_w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(1);

    let mut out_lines: Vec<Line<'static>> = Vec::with_capacity(total_rows + 2);
    for (row, line) in lines.iter().enumerate() {
        if line.is_empty() {
            out_lines.push(Line::from(""));
            continue;
        }
        let mut spans: Vec<Span<'static>> = Vec::with_capacity(line.chars().count());
        for (col, ch) in line.chars().enumerate() {
            // 普通空格 / braille 空白不染色,保持节奏。
            if ch == ' ' || ch == '⠀' {
                spans.push(Span::raw(ch.to_string()));
                continue;
            }
            // 双轴 t ∈ [0, 1]:col/max_w 与 row/total_rows 各贡献一半。
            let t = ((col as f32 / max_w.max(1) as f32) + (row as f32 / total_rows.max(1) as f32))
                / 2.0;
            let (r, g, b) = palette_color(t);
            spans.push(Span::styled(
                ch.to_string(),
                Style::default().fg(Color::Rgb(r, g, b)),
            ));
        }
        out_lines.push(Line::from(spans));
    }
    // 尾部欢迎语:与老 TUI 同样保留提示句(身份信息已在 HUD 常驻)。
    out_lines.push(Line::from(Span::styled(
        format!("  ZhuYe-CLI v{version} — /help for commands"),
        Style::default().fg(Color::DarkGray),
    )));
    PlainHistoryCell::new(out_lines)
}

/// 回合分隔:`─ ─ ─`,有 "Worked for Nm" 时嵌入。
///
/// 不复用上游 `FinalMessageSeparator`(其 `new` 是 `pub(crate)` 但依赖
/// `RuntimeMetricsSummary`),这里手画,避免改上游可见性。
pub fn separator_cell(
    elapsed_secs: Option<u64>,
    had_work: bool,
    turn_cost: Option<f64>,
) -> PlainHistoryCell {
    let mut label_parts = Vec::new();
    if had_work {
        if let Some(secs) = elapsed_secs.filter(|s| *s > 60) {
            label_parts.push(format!(
                "Worked for {}",
                crate::tui_core::status_indicator_widget::fmt_elapsed_compact(secs)
            ));
        }
    }
    // 回合小结:provider 上报了本回合成本时附在分隔符上。
    if let Some(cost) = turn_cost.filter(|c| *c > 0.0) {
        label_parts.push(format!("${:.4}", cost));
    }
    // 宽度无关:取一个固定长度分隔;`take_prefix_by_width` 在 display_lines 时裁切。
    let rule = if label_parts.is_empty() {
        "─ ─ ─".to_string()
    } else {
        format!("─ {} ─", label_parts.join(" · "))
    };
    // 预留一个较宽的串;真正按宽度裁切在 HistoryCell::display_lines(width)。
    // 这里用宽度无关写法:交给上层 PlainHistoryCell 原样输出(单行)。
    let _ = take_prefix_by_width; // 保持引用以便后续按宽度裁切扩展
    PlainHistoryCell::new(vec![Line::from(Span::styled(
        rule,
        Style::default().fg(Color::DarkGray),
    ))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui_core::history_cell::HistoryCell;

    #[test]
    fn tool_call_ok_header_green_with_elapsed() {
        let cell = tool_call_cell("Bash", "done", false, 42, None);
        let lines = cell.display_lines(60);
        let rendered = line_to_plain(&lines[0]).to_string();
        assert!(rendered.contains("✓ Bash"), "ok header: {rendered}");
        assert!(rendered.contains("(42ms)"), "elapsed: {rendered}");
    }

    #[test]
    fn tool_call_error_header_red() {
        let cell = tool_call_cell("Glob", "nope", true, 5, None);
        let lines = cell.display_lines(60);
        let rendered = line_to_plain(&lines[0]).to_string();
        assert!(rendered.contains("✗ Glob"), "error header: {rendered}");
    }

    #[test]
    fn tool_call_truncates_long_output() {
        let output: String = (0..12).map(|i| format!("line{i}\n")).collect();
        let cell = tool_call_cell("Read", output.trim(), false, 10, None);
        let lines = cell.display_lines(60);
        // 表头 + 5 行主体 + 1 行截断提示
        assert_eq!(lines.len(), 1 + MAX_OUTPUT_LINES + 1);
        let last = line_to_plain(lines.last().unwrap()).to_string();
        assert!(last.contains("+7 more lines"), "truncation hint: {last}");
    }

    #[test]
    fn tool_call_strips_terminal_control_sequences_from_output() {
        let output = "before\x1b[2J\x1b]0;hidden title\x07\
                      \x1b]8;;https://evil.invalid\x07link\x1b]8;;\x07\x1b[2K after";
        let cell = tool_call_cell("echo", output, false, 1, None);
        let lines = cell.display_lines(120);
        let rendered = line_to_plain(&lines[1]);

        assert!(rendered.contains("beforelink after"), "{rendered}");
        assert!(!rendered.contains('\x1b'), "{rendered}");
        assert!(!rendered.contains("hidden title"), "{rendered}");
        assert!(!rendered.contains("evil.invalid"), "{rendered}");
    }

    #[test]
    fn thinking_cell_is_magenta_italic() {
        let cell = thinking_cell("hmm".into());
        let lines = cell.display_lines(60);
        assert_eq!(lines.len(), 1);
        let span = &lines[0].spans[0];
        assert!(span.content.starts_with("… hmm"));
    }

    #[test]
    fn separator_has_rule() {
        let cell = separator_cell(None, true, None);
        let lines = cell.display_lines(60);
        let s = line_to_plain(&lines[0]).to_string();
        assert!(s.contains("─"), "separator rule: {s}");
    }

    #[test]
    fn separator_with_elapsed_label() {
        let cell = separator_cell(Some(125), true, None);
        let lines = cell.display_lines(60);
        let s = line_to_plain(&lines[0]).to_string();
        assert!(s.contains("Worked for"), "elapsed label: {s}");
    }

    #[test]
    fn separator_with_turn_cost_label() {
        // 回合小结:provider 上报了本回合成本时附在分隔符上。
        let cell = separator_cell(None, true, Some(0.0125));
        let lines = cell.display_lines(60);
        let s = line_to_plain(&lines[0]).to_string();
        assert!(s.contains("$0.0125"), "turn cost label: {s}");
    }

    #[test]
    fn separator_omits_zero_turn_cost() {
        // 成本为 0(未计费模型 / 未上报)时不显示成本标签,避免误导。
        let cell = separator_cell(None, true, Some(0.0));
        let lines = cell.display_lines(60);
        let s = line_to_plain(&lines[0]).to_string();
        assert!(!s.contains('$'), "零成本不应显示成本标签: {s}");
    }

    #[test]
    fn banner_emits_dot_matrix_and_zhuye_wordmark() {
        let cell = banner_cell("0.4.0-test");
        let lines = cell.display_lines(80);
        // 期望布局:14 行雄鸡点阵 + 1 行空白 + 6 行 ZHUYE + 1 行欢迎语 = 22 行。
        assert_eq!(lines.len(), 22, "banner 行数应为 22, 实为 {}", lines.len());
        // 点阵区应含雄鸡特征密集字形(尾羽 ⣾ / 颈胸 ⣽)。
        let art: String = lines[..14]
            .iter()
            .map(|l| line_to_plain(l).to_string())
            .collect();
        assert!(art.contains('⣾'), "点阵应含雄鸡特征字形 ⣾: {art}");
        assert!(art.contains('⣽'), "点阵应含雄鸡特征字形 ⣽");
        // 第 16 行是 "██████╗ ███████╗███████╗..." ZHUYE 字形首行。
        let wordmark = line_to_plain(&lines[15]);
        assert!(wordmark.starts_with("██████"), "ZHUYE 字形首行: {wordmark}");
        assert!(
            wordmark.contains("███████╗"),
            "ZHUYE 字形包含块字: {wordmark}"
        );
        // 最后一行为欢迎语。
        let tail = line_to_plain(lines.last().unwrap());
        assert!(
            tail.contains("ZhuYe-CLI v0.4.0-test"),
            "欢迎语带版本号: {tail}"
        );
        assert!(
            tail.contains("/help for commands"),
            "欢迎语带 /help 提示: {tail}"
        );
    }

    #[test]
    fn banner_uses_logo_gold_to_crimson_gradient() {
        // 点阵 + 字形的渐变取样自 logo 配色:左上奶油金(#f0d890)→ 右下
        // 深红(#780000);旧蓝端(#3b82f6 族)不允许再出现在任何有色字符上。
        let cell = banner_cell("0.4.0-test");
        let lines = cell.display_lines(80);
        let mut styled: Vec<Color> = Vec::new();
        for line in &lines {
            for span in &line.spans {
                if matches!(span.style.fg, Some(Color::Rgb(..))) {
                    styled.push(span.style.fg.unwrap());
                }
            }
        }
        assert!(styled.len() > 100, "渐变字符数量异常: {}", styled.len());

        // 首个有色字符(点阵左上)应为金族:R 高、G 中高、B 保留金色蓝分量。
        let Color::Rgb(r0, g0, b0) = styled[0] else {
            panic!("首字符应为 Color::Rgb, 实为 {:?}", styled[0]);
        };
        assert!(r0 >= 200, "首字符 R 应为金族高值, 实为 {r0}");
        assert!(g0 >= 160, "首字符 G 应为金族中高值, 实为 {g0}");
        assert!(b0 >= 40, "首字符 B 应保留金色蓝分量, 实为 {b0}");

        // 末个有色字符(ZHUYE 右下)应为深红族:G/B 双低、R 保留红分量。
        let Color::Rgb(r1, g1, b1) = *styled.last().unwrap() else {
            panic!("末字符应为 Color::Rgb");
        };
        assert!(
            g1 <= 120 && b1 <= 60,
            "末字符应为深红族, 实为 ({r1},{g1},{b1})"
        );
        assert!(r1 > 60, "末字符 R 应保留红分量, 实为 {r1}");

        // 全图退蓝:logo 金红族恒有 B ≤ R,旧蓝端(#3b82f6)违反该不变量。
        for (i, c) in styled.iter().enumerate() {
            let Color::Rgb(r, _, b) = *c else {
                continue;
            };
            assert!(b <= r, "第 {i} 个有色字符出现蓝族分量 B>R: ({r},_,{b})");
        }
    }

    fn line_to_plain(line: &Line<'_>) -> String {
        line.spans
            .iter()
            .map(|s| s.content.clone().into_owned())
            .collect()
    }
}

#[cfg(test)]
mod screen_reader_cells_tests {
    use super::*;
    use crate::tui_core::history_cell::HistoryCell;

    fn plain(cell: &PlainHistoryCell) -> Vec<String> {
        cell.display_lines(80)
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.clone().into_owned())
                    .collect()
            })
            .collect()
    }

    /// F49:screen-reader 开启时工具富输出折叠为单行摘要。
    #[test]
    fn screen_reader_folds_tool_output_to_single_summary_line() {
        let output = "diff --git a/x.rs b/x.rs\n+++ b/x.rs\n@@ -1 +1 @@\n-a\n+b\nmore\nlines";
        let cell = tool_call_cell_with("Edit", output, false, 120, Some("x.rs"), true);
        let lines = plain(&cell);
        assert_eq!(lines.len(), 2, "header + single summary: {lines:?}");
        assert!(lines[0].contains("✓ Edit"), "header: {lines:?}");
        assert!(lines[0].contains("x.rs"), "args kept: {lines:?}");
        assert!(
            lines[1].contains("output: 7 line(s) (folded for screen reader)"),
            "summary line: {lines:?}"
        );
        // 富内容(行体 / diff 行)不再出现。
        assert!(!lines[1].contains("diff --git"));
        assert!(!lines[1].contains("+b"));
    }

    /// 空输出 → 只有头部行,不产生空摘要。
    #[test]
    fn screen_reader_empty_output_has_no_summary_line() {
        let cell = tool_call_cell_with("Glob", "", false, 5, None, true);
        assert_eq!(plain(&cell).len(), 1);
    }

    /// screen-reader 关闭 → 行为与原 tool_call_cell 一致(回归)。
    #[test]
    fn screen_reader_off_keeps_truncated_output() {
        let output = "l1\nl2\nl3";
        let folded = plain(&tool_call_cell_with("T", output, false, 1, None, true));
        let normal = plain(&tool_call_cell_with("T", output, false, 1, None, false));
        assert_eq!(normal.len(), 4, "header + 3 output lines: {normal:?}");
        assert_eq!(folded.len(), 2, "header + summary: {folded:?}");
    }

    #[test]
    fn thinking_cell_strips_ansi_and_multiline_osc() {
        let raw = "A\x1b[2J\x1b]0;THINK_TITLE\nLINE2\x07B\nC\x1b]8;;https://evil.invalid\x07D\x1b]8;;\x07";
        let rendered = thinking_cell_lines(raw);
        let joined: String = rendered
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect();
        assert!(joined.contains("AB"), "实际: {joined:?}");
        assert!(joined.contains("CD"), "实际: {joined:?}");
        assert!(!joined.contains('\x1b'), "泄漏 ESC: {joined:?}");
        assert!(!joined.contains("THINK_TITLE"), "泄漏标题: {joined:?}");
        assert!(!joined.contains("evil.invalid"), "泄漏 URL: {joined:?}");
    }
}
