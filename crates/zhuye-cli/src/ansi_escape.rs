//! 终端输出里的 ANSI 转义序列处理。
//!
//! `CommandOutput` 聚合的命令输出(`ls --color`、`git diff`、npm 等)普遍携带
//! CSI/OSC 序列。ratatui 按 unicode-width 渲染 cell,把 ESC 计 0 宽丢弃、
//! `[31m` 等参数字节按 1 列字面渲染,直接透传会导致列错位、花屏、颜色泄漏。
//! [`ansi_escape_line`] 把原始行解析成「文本 + 样式 Span」序列:
//! SGR(`ESC[…m`)映射为 ratatui Style,其余 CSI/OSC/控制序列剥离。
//!
//! 仅需处理「单行」:命令输出按 `\n` 切行后逐行进入本函数,因此 CUU/CUD
//! 等跨行光标移动序列没有意义,与 SGR 一样按剥离处理。

use ratatui::prelude::{Color, Line, Span, Style};
use std::borrow::Cow;

/// OSC 内容剥离上限(字符数):超过即放弃剥离按字面渲染,防止截断的超长
/// OSC(命令输出头尾保留场景)把省略标记等正文一并吞掉。
const MAX_OSC_CONTENT_CHARS: usize = 4096;

/// 判断字符是否属于需要剥离的控制字符（可选保留 `\n`，始终保留 `\t`）。
#[inline]
fn is_stripped_control(c: char, preserve_newlines: bool) -> bool {
    c == '\x1b' || (c.is_control() && c != '\t' && !(preserve_newlines && c == '\n'))
}

/// 快速检测文本是否不含 ESC 与待剥离控制字符（无则可零分配原样返回）。
#[inline]
fn needs_control_strip(text: &str, preserve_newlines: bool) -> bool {
    let bytes = text.as_bytes();
    if text.is_ascii() {
        bytes
            .iter()
            .any(|&b| b == 0x7f || (b < 0x20 && b != b'\t' && !(preserve_newlines && b == b'\n')))
    } else {
        bytes.contains(&0x1b)
            || text
                .chars()
                .any(|c| is_stripped_control(c, preserve_newlines))
    }
}

/// 消费从 ESC 之后的第一个字节开始的转义序列，返回 SGR 参数切片（仅限严格 CSI `m`）。
///
/// 返回 `None` 表示非 SGR 的 CSI、OSC、字符集选择、单字符转义或截断序列。
fn consume_escape_sequence<'a>(text: &'a str, pos: &mut usize) -> Option<&'a str> {
    let bytes = text.as_bytes();
    let next_ch = text[*pos..].chars().next()?;
    *pos += next_ch.len_utf8();

    match next_ch {
        '[' => {
            // CSI:参数字节 0x30–0x3F,中间字节 0x20–0x2F,终止字节 0x40–0x7E（均为单字节 ASCII）。
            let param_start = *pos;
            while *pos < bytes.len() && (0x30..=0x3f).contains(&bytes[*pos]) {
                *pos += 1;
            }
            let param_end = *pos;
            // 若参数后直接跟中间字节或乱序参数字节，消费直至终止符；仅严格到达 `'m'` 才解析 SGR。
            while *pos < bytes.len() && (0x20..=0x3f).contains(&bytes[*pos]) {
                *pos += 1;
            }
            let terminator = if *pos < bytes.len() && (0x40..=0x7e).contains(&bytes[*pos]) {
                let b = bytes[*pos];
                *pos += 1;
                b
            } else {
                0
            };
            (terminator == b'm').then_some(&text[param_start..param_end])
        }
        ']' => {
            // OSC:到 BEL(\x07)或 ST(ESC \)为止全部剥离；超长保护避免吞没后续正文。
            let mut terminated = false;
            let mut scanned = 0usize;
            while *pos < text.len() && scanned < MAX_OSC_CONTENT_CHARS {
                let Some(b) = text[*pos..].chars().next() else {
                    break;
                };
                *pos += b.len_utf8();
                scanned += 1;
                if b == '\x07' {
                    terminated = true;
                    break;
                }
                if b == '\x1b' && bytes.get(*pos) == Some(&b'\\') {
                    *pos += 1;
                    terminated = true;
                    break;
                }
            }
            if !terminated && scanned < MAX_OSC_CONTENT_CHARS {
                *pos = text.len(); // 截断的 OSC 吞掉剩余内容
            }
            None
        }
        '(' | ')' => {
            // 字符集选择(ESC ( B):再消费一个字符。
            if let Some(ch) = text[*pos..].chars().next() {
                *pos += ch.len_utf8();
            }
            None
        }
        _ => {
            // 其余单字符转义(ESC 7、ESC M、ESC P 截断…)剥离。
            None
        }
    }
}

/// 剥离全部终端控制序列（CSI 含 SGR、OSC、字符集/单字符 ESC 及 C0/C1 控制字符）。
///
/// 无控制字符时零分配返回 `Cow::Borrowed(text)`；保留 `\t`，并按 `preserve_newlines`
/// 决定是否保留 `\n`。
pub fn strip_terminal_controls(text: &str, preserve_newlines: bool) -> Cow<'_, str> {
    if !needs_control_strip(text, preserve_newlines) {
        return Cow::Borrowed(text);
    }

    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    while pos < text.len() {
        let run_start = pos;
        let mut hit_special = None;
        for (rel_idx, c) in text[pos..].char_indices() {
            if is_stripped_control(c, preserve_newlines) {
                hit_special = Some((pos + rel_idx, c));
                break;
            }
        }
        let Some((special_idx, special_char)) = hit_special else {
            out.push_str(&text[run_start..]);
            break;
        };
        if special_idx > run_start {
            out.push_str(&text[run_start..special_idx]);
        }
        pos = special_idx + special_char.len_utf8();

        if special_char == '\x1b' {
            let _ = consume_escape_sequence(text, &mut pos);
        }
    }
    Cow::Owned(out)
}

/// 把可能携带 ANSI 转义序列的一行原始文本解析为 ratatui Line。
///
/// - SGR 序列(`ESC[…m`)→ 对后续文本应用对应样式(前景/背景/加粗/斜体等)
/// - 其余 CSI(`ESC[…` 终字母)、OSC(`ESC]…BEL/ST`)、单字符转义、
///   C0 控制字符(`\r`、`\b` 等)→ 剥离
pub fn ansi_escape_line(text: &str) -> Line<'static> {
    // 快速路径：无控制字符与 ESC 时直接单段构造 Line，零逐字符状态机开销。
    if !needs_control_strip(text, false) {
        return Line::from(Span::raw(text.to_string()));
    }

    let mut spans: Vec<Span> = Vec::new();
    let mut plain = String::with_capacity(text.len().min(256));
    let mut style = Style::default();
    let mut pos = 0usize;

    while pos < text.len() {
        // 扫描连续可原样输出的区间（不含 ESC 与 C0/C1 控制字符）。
        let run_start = pos;
        let mut hit_special = None;
        for (rel_idx, c) in text[pos..].char_indices() {
            if is_stripped_control(c, false) {
                hit_special = Some((pos + rel_idx, c));
                break;
            }
        }
        let Some((special_idx, special_char)) = hit_special else {
            plain.push_str(&text[run_start..]);
            break;
        };
        if special_idx > run_start {
            plain.push_str(&text[run_start..special_idx]);
        }
        pos = special_idx + special_char.len_utf8();

        if special_char != '\x1b' {
            // C0/C1 控制字符(\r 回车覆盖、\b 退格等)无法在行模型里表达,剥离。
            continue;
        }

        // 遇到转义序列:先把已累积文本按当前样式落成 span,再消费序列
        // (否则序列前后的文本混在同一个 buffer 里,只能拿到最终样式)。
        if !plain.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut plain), style));
        }

        if let Some(params) = consume_escape_sequence(text, &mut pos) {
            let mut next_style = style;
            if apply_sgr_params(params, &mut next_style).is_some() {
                style = next_style;
            }
        }
    }

    if !plain.is_empty() {
        spans.push(Span::styled(plain, style));
    }

    if spans.is_empty() {
        Line::from(Vec::new())
    } else {
        Line::from(spans)
    }
}

/// 解析并将 CSI m 参数串原地应用到 `style`（零 Vec/String 堆分配）。空参数等价 `0`(reset)。
fn apply_sgr_params(params: &str, style: &mut Style) -> Option<()> {
    if params.is_empty() {
        *style = Style::default();
        return Some(());
    }
    let mut parts = params.split(';').peekable();
    while let Some(part) = parts.next() {
        match part {
            "38" | "48" => {
                let color = parse_extended_color(&mut parts)?;
                if part == "38" {
                    style.fg = Some(color);
                } else {
                    style.bg = Some(color);
                }
            }
            _ if part.starts_with("38:") || part.starts_with("48:") => {
                let color = parse_colon_extended_color(part)?;
                if part.starts_with("38:") {
                    style.fg = Some(color);
                } else {
                    style.bg = Some(color);
                }
            }
            _ => {
                let n: u16 = part.parse().ok()?;
                apply_simple_sgr_code(n, style);
            }
        }
    }
    Some(())
}

/// 解析分号形式扩展色彩的剩余参数(消费 `5;N` 或 `2;R;G;B`)。
fn parse_extended_color(
    parts: &mut std::iter::Peekable<std::str::Split<'_, char>>,
) -> Option<Color> {
    let mode = parts.next()?;
    if mode == "5" {
        let n: u8 = parts.next()?.parse().ok()?;
        Some(Color::Indexed(n))
    } else if mode == "2" {
        let r: u8 = parts.next()?.parse().ok()?;
        let g: u8 = parts.next()?.parse().ok()?;
        let b: u8 = parts.next()?.parse().ok()?;
        Some(Color::Rgb(r, g, b))
    } else {
        None
    }
}

/// 解析冒号形式的扩展色彩 token(`38:5:N` / `38:2:R:G:B` / `38:2::R:G:B`)，栈上滑动窗口零分配。
fn parse_colon_extended_color(token: &str) -> Option<Color> {
    let mut it = token.split(':');
    it.next()?; // "38" / "48"
    let mode = it.next()?;
    match mode {
        "5" => {
            let n: u8 = it.next()?.parse().ok()?;
            Some(Color::Indexed(n))
        }
        "2" => {
            let mut last3 = [0u8; 3];
            let mut count = 0usize;
            for seg in it {
                if seg.is_empty() {
                    continue; // 颜色空间 ID 留空的 `38:2::R:G:B` 形式
                }
                match seg.parse::<u8>() {
                    Ok(n) => {
                        if count < 3 {
                            last3[count] = n;
                        } else {
                            last3[0] = last3[1];
                            last3[1] = last3[2];
                            last3[2] = n;
                        }
                        count += 1;
                    }
                    Err(_) => break, // 非数字后缀(tolerance 位等)忽略
                }
            }
            // T.416 可能带颜色空间 ID 头:取最后 3 个分量作 RGB。
            if count < 3 {
                return None;
            }
            Some(Color::Rgb(last3[0], last3[1], last3[2]))
        }
        _ => None,
    }
}

/// 直接应用基础 SGR 代码(不含 38/48 扩展色彩)。
#[inline]
fn apply_simple_sgr_code(n: u16, style: &mut Style) {
    use ratatui::prelude::Modifier;
    match n {
        0 => *style = Style::default(),
        1 => style.add_modifier |= Modifier::BOLD,
        2 => style.add_modifier |= Modifier::DIM,
        3 => style.add_modifier |= Modifier::ITALIC,
        4 => style.add_modifier |= Modifier::UNDERLINED,
        7 => style.add_modifier |= Modifier::REVERSED,
        22 => style.add_modifier.remove(Modifier::BOLD),
        23 => style.add_modifier.remove(Modifier::ITALIC),
        24 => style.add_modifier.remove(Modifier::UNDERLINED),
        27 => style.add_modifier.remove(Modifier::REVERSED),
        30..=37 => style.fg = Some(Color::Indexed((n - 30) as u8)),
        39 => style.fg = None,
        40..=47 => style.bg = Some(Color::Indexed((n - 40) as u8)),
        49 => style.bg = None,
        90..=97 => style.fg = Some(Color::Indexed((n - 90 + 8) as u8)),
        100..=107 => style.bg = Some(Color::Indexed((n - 100 + 8) as u8)),
        // 未支持的代码(下划线变体 21/51-55 等):静默忽略。
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::prelude::Modifier;

    fn line_text(line: &Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.clone()).collect()
    }

    #[test]
    fn 纯文本原样返回() {
        let line = ansi_escape_line("hello 世界");
        assert_eq!(line_text(&line), "hello 世界");
        assert_eq!(line.spans.len(), 1);
    }

    #[test]
    fn sgr颜色映射为样式() {
        let line = ansi_escape_line("\x1b[31mred\x1b[0m plain");
        assert_eq!(line_text(&line), "red plain");
        assert_eq!(line.spans[0].style.fg, Some(Color::Indexed(1)));
        assert_eq!(line.spans[1].style.fg, None);
    }

    #[test]
    fn 加粗与下划线() {
        let line = ansi_escape_line("\x1b[1;4mbold under\x1b[22;24mnormal");
        assert!(line.spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert!(
            line.spans[0]
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
        assert!(!line.spans[1].style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn 非_sgr_csi与osc剥离() {
        let line = ansi_escape_line("a\x1b[2Kb\x1b]0;title\x07c\x1b]8;;url\x1b\\d");
        assert_eq!(line_text(&line), "abcd");
    }

    #[test]
    fn 回车退格等控制字符剥离() {
        let line = ansi_escape_line("50%\r  100%\u{8}");
        assert_eq!(line_text(&line), "50%  100%");
    }

    #[test]
    fn 色256() {
        let line = ansi_escape_line("\x1b[38;5;196mx\x1b[0m");
        assert_eq!(line.spans[0].style.fg, Some(Color::Indexed(196)));
    }

    #[test]
    fn rgb色() {
        let line = ansi_escape_line("\x1b[48;2;1;2;3mx\x1b[0m");
        assert_eq!(line.spans[0].style.bg, Some(Color::Rgb(1, 2, 3)));
    }

    #[test]
    fn 冒号形式扩展色() {
        // ITU-T T.416 冒号形式(kitty/vim 风格)。
        let line = ansi_escape_line("\x1b[38:5:196mx\x1b[0m");
        assert_eq!(line.spans[0].style.fg, Some(Color::Indexed(196)));
        let line = ansi_escape_line("\x1b[48:2:1:2:3mx\x1b[0m");
        assert_eq!(line.spans[0].style.bg, Some(Color::Rgb(1, 2, 3)));
        // 带颜色空间 ID 的留空形式。
        let line = ansi_escape_line("\x1b[38:2::10:20:30mx\x1b[0m");
        assert_eq!(line.spans[0].style.fg, Some(Color::Rgb(10, 20, 30)));
    }

    #[test]
    fn 截断序列不panic() {
        let line = ansi_escape_line("text \x1b[3");
        assert_eq!(line_text(&line), "text ");
        let line = ansi_escape_line("text \x1b");
        assert_eq!(line_text(&line), "text ");
        let line = ansi_escape_line("text \x1b]0;no-terminator");
        assert_eq!(line_text(&line), "text ");
    }

    #[test]
    fn 空行返回空行() {
        let line = ansi_escape_line("\x1b[31m\x1b[0m");
        assert!(line.spans.is_empty());
    }

    #[test]
    fn strip_controls_干净文本零分配并保留换行与制表() {
        let clean = "hello 世界\n\tworld";
        let out = strip_terminal_controls(clean, true);
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out, clean);
    }

    #[test]
    fn strip_controls_剥离sgr_csi_osc_与控制字符() {
        let raw = "a\x1b[31m红\x1b[0m\x1b[2Kb\x1b]0;TITLE\x07c\x1b]8;;https://evil\x1b\\d\x08\ne";
        let out = strip_terminal_controls(raw, true);
        assert_eq!(out, "a红bcd\ne");
        let single = strip_terminal_controls(raw, false);
        assert_eq!(single, "a红bcde");
    }

    // ── 属性测试(验证增强计划 P2):解析器鲁棒性与可见文本保持 ──

    use proptest::prelude::*;

    // 任意 Unicode 字符串(含 ESC / 控制字符 / 截断序列)解析不 panic。
    proptest! {
        #[test]
        fn 任意输入解析不panic(input in prop::collection::vec(any::<char>(), 0..200)
            .prop_map(|chars| chars.into_iter().collect::<String>()))
        {
            let _ = ansi_escape_line(&input);
        }

        // 结构化输入:终止完整的转义序列夹在纯文本块之间,
        // 可见文本(span 拼接)必须等于纯文本块拼接 —— 剥离不吞正文。
        #[test]
        fn 可见文本保持(
            chunks in prop::collection::vec(
                prop::string::string_regex("[\\x20-\\x7e\\p{Han}]{0,16}").unwrap(),
                1..8,
            ),
        )
        {
            // 固定的「终止完整」转义序列集:SGR / 非 SGR CSI / OSC(BEL 与 ST 结尾)/ 字符集选择。
            const ESCAPES: [&str; 8] = [
                "\x1b[31m", "\x1b[1;4m", "\x1b[0m", "\x1b[2K",
                "\x1b]0;title\x07", "\x1b]8;;url\x1b\\", "\x1b(B", "\x1b7",
            ];
            let mut input = String::new();
            let mut expected = String::new();
            for (index, plain) in chunks.iter().enumerate() {
                input.push_str(plain);
                expected.push_str(plain);
                input.push_str(ESCAPES[index % ESCAPES.len()]);
            }
            let line = ansi_escape_line(&input);
            let visible: String = line.spans.iter().map(|s| s.content.clone()).collect();
            prop_assert_eq!(visible, expected, "剥离吞掉了正文或泄漏了序列");
        }
    }
}
