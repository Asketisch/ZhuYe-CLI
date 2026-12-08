//! 交互确认与审批相关的底部条 / 居中弹窗 widget 构建器与高度计算。
//!
//! 从 `adapter.rs` 与 `tui/mod.rs` 统一归拢至 `views/`，使 `adapter.rs` 回归纯状态
//! 归约器、交互布局公式与 widget 渲染同源。

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::events::{
    AskUserPendingState, McpElicitationPendingState, PendingApproval, PlanApprovalState,
    PlanEnterRequestState, QuestionPromptState,
};

/// 据审批 `kind` 生成内容行预览文本（用于 `approval_block` 的第二行）。
///
/// - 工具 → `Tool: {name}({args 简写})`
/// - 钩子 → `Hook: {name}: {decision_preview}`
/// - 计划 → `Plan: {summary}`
/// `args` 可能是任意 JSON,这里用 `truncate_json_preview` 截断到 80 字符避免撑爆边框。
fn approval_content_preview(pending: &PendingApproval) -> String {
    match &pending.kind {
        zhuye_protocol::ApprovalKind::Tool { tool_name, args } => {
            let args_preview = truncate_json_preview(args, 80);
            if args_preview.is_empty() {
                format!("Tool: {tool_name}")
            } else {
                format!("Tool: {tool_name}({args_preview})")
            }
        }
        zhuye_protocol::ApprovalKind::Hook {
            hook_name,
            decision_preview,
        } => format!("Hook: {hook_name}: {decision_preview}"),
        zhuye_protocol::ApprovalKind::Plan { summary, .. } => {
            format!("Plan: {summary}")
        }
    }
}

/// 把任意 JSON 值压成一行短预览:对象/数组取紧凑序列化,标量取 to_string,
/// 超过 `max` 个**字符**则截断加 `…`。按字符(非字节)切,避免在 UTF-8 边界 panic。
fn truncate_json_preview(v: &serde_json::Value, max: usize) -> String {
    let s = match v {
        serde_json::Value::String(s) => s.clone(),
        _ => serde_json::to_string(v).unwrap_or_default(),
    };
    if s.chars().count() <= max {
        s
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

/// 审批模态块（带边框:标题行 + 内容行 + 可选 diff 预览 + 按键提示）。
///
/// 对齐老 TUI `widgets/approval_modal.rs` 的视觉风格:`⚠ APPROVAL NEEDED`
/// 黄底粗体标题,白字内容,灰字按键提示(`[Y]es/[N]o/[A]lways`)。
/// 用 `Block` 包裹,与周围内容区明显分离。
pub fn approval_block(pending: &PendingApproval) -> Paragraph<'static> {
    let title = Line::from(Span::styled(
        " ⚠ APPROVAL NEEDED ",
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let content = Line::from(Span::styled(
        format!("  {}", approval_content_preview(pending)),
        Style::default().fg(Color::White),
    ));

    // bash 审批额外给出 `[S]cope`(只放行本次这类命令),避免用户按 `a`
    // 时在不知情的情况下放行所有 shell 命令。
    let hint = crate::views::approval_scope::approval_hint(
        crate::views::approval_scope::is_bash_approval(pending),
    );

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let mut lines = vec![title, content];
    if let Some(source) = approval_source_label(pending) {
        lines.insert(
            1,
            Line::from(Span::styled(
                format!("  来源: {source}"),
                Style::default().fg(Color::Cyan),
            )),
        );
    }
    // Edit / Write 审批补 diff 预览:原实现只有一行 80 字符 JSON 摘要,
    // 用户看不到自己即将批准什么改动。
    lines.extend(approval_diff_preview(pending));
    lines.push(hint);
    Paragraph::new(lines).block(block)
}

/// Edit / Write 审批的 diff 预览行(最多 6 行 +/- 摘要)。
///
/// 从工具参数里取 `old_string` / `new_string`(edit)或 `content`(write),
/// 渲染成紧凑的 `+/-` 预览。取不到就返回空 —— 不编造内容。
fn approval_diff_preview(pending: &PendingApproval) -> Vec<Line<'static>> {
    let zhuye_protocol::ApprovalKind::Tool { tool_name, args } = &pending.kind else {
        return Vec::new();
    };
    let name = tool_name.to_ascii_lowercase();
    if name != "edit" && name != "write" && name != "multiedit" {
        return Vec::new();
    }
    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unknown path)");

    let mut lines = vec![Line::from(Span::styled(
        format!("  {}", path),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ))];

    // edit: old_string → new_string;write: 整份 content。
    let (old, new): (&str, &str) = if name == "write" {
        (
            "",
            args.get("content").and_then(|v| v.as_str()).unwrap_or(""),
        )
    } else {
        (
            args.get("old_string")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            args.get("new_string")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        )
    };

    let mut shown = 0usize;
    for l in old.lines().take(3) {
        lines.push(Line::from(Span::styled(
            format!("  - {}", truncate_line(l, 60)),
            Style::default().fg(Color::Red),
        )));
        shown += 1;
    }
    for l in new.lines().take(3) {
        lines.push(Line::from(Span::styled(
            format!("  + {}", truncate_line(l, 60)),
            Style::default().fg(Color::Green),
        )));
        shown += 1;
    }
    if shown == 0 {
        // 参数里没有可取的内容(例如 edit 只给了行号范围)。
        lines.push(Line::from(Span::styled(
            "  (no inline preview available)",
            Style::default().fg(Color::DarkGray),
        )));
    }
    lines
}

/// 按字符截断到 `max`(非字节),避免 CJK 内容在字节边界 panic。
pub(crate) fn truncate_line(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

/// 审批弹窗高度(带边框)。
///
/// 不能再硬编码 5:Edit / Write 审批带 diff 预览,行数随参数内容变化
/// (路径行 + 最多 3 行 `-` + 最多 3 行 `+`)。高度算少了 ratatui 会把
/// 预览行裁掉,用户还是看不到自己批准什么。
pub fn approval_block_height(pending: &PendingApproval) -> u16 {
    // 标题 + 内容 + 按键提示 = 3 行,加边框 2 行。
    let mut rows = 3u16 + 2;
    if approval_source_label(pending).is_some() {
        rows += 1;
    }
    rows += approval_diff_preview(pending).len() as u16;
    rows
}

/// 子代理发起的审批来源行。主线程（两者皆无）不占行。
fn approval_source_label(pending: &PendingApproval) -> Option<String> {
    let short_id = |id: &str| -> String { id.chars().take(8).collect() };
    match (&pending.source_role, &pending.source_session_id) {
        (None, None) => None,
        (Some(role), None) => Some(format!("子代理 {role}")),
        (None, Some(id)) => Some(format!("子会话 {}", short_id(id))),
        (Some(role), Some(id)) => Some(format!("子代理 {role} · {}", short_id(id))),
    }
}

/// v1.x:问题面板高度(带边框) = 标题 + 题干 + 选项数 + 按键提示 + 边框 2。
pub fn question_panel_height(q: &QuestionPromptState) -> u16 {
    let Some(cur) = q.questions.get(q.current) else {
        return 4; // 不应发生(协议保证 ≥1 题);防御式给最小高度
    };
    cur.options.len() as u16 + 5
}

/// v1.x:结构化问题面板(带边框,渲染在 composer 上方)。
///
/// 标题 `❓ QUESTION n/m` 青色;题干白字;选项列表逐行渲染
/// `[ ]/[x] label — description`(高亮行反白标记 `>`);底部按键提示。
pub fn question_block(q: &QuestionPromptState) -> Paragraph<'static> {
    let Some(cur) = q.questions.get(q.current) else {
        return Paragraph::new("");
    };
    let multi_tag = if cur.multi_select { "多选" } else { "单选" };
    let title = Line::from(Span::styled(
        format!(
            " ❓ QUESTION {}/{} · {} · {} ",
            q.current + 1,
            q.questions.len(),
            cur.header,
            multi_tag
        ),
        Style::default()
            .fg(Color::Cyan)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let mut lines = vec![
        title,
        Line::from(Span::styled(
            format!("  {}", cur.question),
            Style::default().fg(Color::White),
        )),
    ];
    for (i, opt) in cur.options.iter().enumerate() {
        let checked = q.selections[q.current].contains(&i);
        let marker = if checked { "[x]" } else { "[ ]" };
        let style = if i == q.highlight {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if checked {
            Style::default().fg(Color::Green)
        } else {
            Style::default().fg(Color::White)
        };
        let desc = if opt.description.is_empty() {
            String::new()
        } else {
            format!(" — {}", opt.description)
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {label}", label = opt.label), style),
            Span::styled(desc, Style::default().fg(Color::DarkGray)),
        ]));
    }
    lines.push(Line::from(Span::styled(
        " ↑/↓ 移动 · 空格/数字勾选 · Enter 确认 · Esc 取消 ",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    Paragraph::new(lines).block(block)
}

/// v1.x:自由文本询问提示条高度(无边框 2 行)。
pub fn ask_user_bar_height() -> u16 {
    2
}

/// v1.x:自由文本询问提示条(无边框 2 行,渲染在 composer 上方)。
/// composer 的下一条提交即回答;Esc 取消。
pub fn ask_user_block(a: &AskUserPendingState) -> Paragraph<'static> {
    let title = Line::from(Span::styled(
        " ❓ AGENT 等待你的回答 ",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ));
    let shown = if a.secret {
        "<敏感信息,输入将以普通回显提交>".to_string()
    } else {
        a.prompt.clone()
    };
    let hint = Line::from(vec![
        Span::styled(format!(" {shown} "), Style::default().fg(Color::White)),
        Span::styled(
            "(回车=回答 · Esc=取消)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    Paragraph::new(vec![title, hint])
}

/// 构建 MCP Elicitation 交互条的内部行序列，保证高度计算与渲染同源。
fn mcp_elicitation_lines(m: &McpElicitationPendingState) -> Vec<Line<'static>> {
    use zhuye_protocol::{McpElicitationFieldKind as Fk, McpElicitationKind as Ek};

    let mut lines = vec![Line::from(vec![
        Span::styled(
            format!(" 🔌 MCP [{}] ", m.server),
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(m.message.clone(), Style::default().fg(Color::White)),
    ])];

    match &m.kind {
        Ek::Link { url } => {
            lines.push(Line::from(Span::styled(
                format!(" 🔗 {url}"),
                Style::default().fg(Color::Yellow),
            )));
            lines.push(Line::from(Span::styled(
                " [y/Enter] 接受已完成 · [d] 拒绝 · [Esc/c] 取消 ",
                Style::default().fg(Color::DarkGray),
            )));
        }
        Ek::Form { fields } => {
            if let Some(field) = fields.get(m.current_field) {
                let label = field.title.as_deref().unwrap_or(&field.name);
                let req = if field.required { " *" } else { " (可选)" };
                let desc = field
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(|d| format!(" — {d}"))
                    .unwrap_or_default();
                let type_tag = match &field.kind {
                    Fk::Text { secret: true } => "秘密文本",
                    Fk::Text { secret: false } => "文本",
                    Fk::Number { integer: true } => "整数",
                    Fk::Number { integer: false } => "数字",
                    Fk::Boolean => "布尔(y/n)",
                    Fk::Enum { multi: true, .. } => "多选(逗号分隔编号或名称)",
                    Fk::Enum { multi: false, .. } => "单选(输入编号或名称)",
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!(
                            " 字段 {}/{} [{type_tag}]: {label}{req}",
                            m.current_field + 1,
                            fields.len()
                        ),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(desc, Style::default().fg(Color::DarkGray)),
                ]));
                if let Fk::Enum { options, .. } = &field.kind {
                    let opts: Vec<String> = options
                        .iter()
                        .enumerate()
                        .take(8)
                        .map(|(i, o)| format!("[{}] {o}", i + 1))
                        .collect();
                    let suffix = if options.len() > 8 { " …" } else { "" };
                    lines.push(Line::from(Span::styled(
                        format!(" 选项: {}{suffix}", opts.join("  ")),
                        Style::default().fg(Color::Yellow),
                    )));
                }
                let hint = match &field.kind {
                    Fk::Boolean if !field.required => {
                        " [y] 是(true) · [n] 否(false) · [Enter] 跳过 · [Esc] 取消 ".to_string()
                    }
                    Fk::Boolean => " [y] 是(true) · [n] 否(false) · [Esc] 取消 ".to_string(),
                    _ if !field.required => {
                        " 在下方输入框填写后回车（留空回车跳过）· [Esc] 取消 ".to_string()
                    }
                    _ => " 在下方输入框填写后回车提交 · [Esc] 取消 ".to_string(),
                };
                lines.push(Line::from(Span::styled(
                    hint,
                    Style::default().fg(Color::DarkGray),
                )));
            } else {
                lines.push(Line::from(Span::styled(
                    " [y/Enter] 确认提交 · [d] 拒绝 · [Esc/c] 取消 ",
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
    }
    lines
}

/// MCP Elicitation 面板所需行高（含上下边框 2 行）。
pub fn mcp_elicitation_block_height(m: &McpElicitationPendingState) -> u16 {
    (mcp_elicitation_lines(m).len() as u16).saturating_add(2)
}

/// 渲染 MCP Elicitation 交互面板（渲染在 ask_user 与 composer 之间）。
pub fn mcp_elicitation_block(m: &McpElicitationPendingState) -> Paragraph<'static> {
    let lines = mcp_elicitation_lines(m);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    Paragraph::new(lines)
        .wrap(Wrap { trim: false })
        .block(block)
}

/// Plan 审批提示条块（3 行,无边框,渲染在 composer 正上方）。
///
/// plan 展示后,在底部内联提示用户确认:plan 正文已在 scrollback 里完整
/// 展示(`ProposedPlanCell`),这里只用一行标题 + 一行按键说明,不占用
/// 屏宽,避免模态弹窗遮挡正文。
pub fn plan_approval_prompt(plan: &PlanApprovalState) -> Paragraph<'static> {
    let title = Line::from(Span::styled(
        format!(" ⚠ PLAN APPROVAL: {} ", plan.task),
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let source = match plan.path.as_ref() {
        Some(p) => format!(" Plan written to {}", p.display()),
        None => " Plan stored in memory".to_string(),
    };
    let source_line = Line::from(Span::styled(source, Style::default().fg(Color::DarkGray)));

    let hint = Line::from(vec![
        Span::styled(
            " [1] Auto ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("/ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            " [2] Manual ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("/ ", Style::default().fg(Color::DarkGray)),
        Span::styled(" [3]/[Esc] Revise ", Style::default().fg(Color::DarkGray)),
    ]);

    Paragraph::new(vec![title, source_line, hint])
}

/// v1.x Plan mode：进入 plan 模式前的确认弹窗 widget。
///
/// 标题 `Enter Plan Mode`；body 解释 Plan mode 行为（只读 + bash Safe + 写入
/// `.zhuye/plan/`）+ Task 摘要；底部两段键位 `[1]` 进入 / `[3]/[Esc]` 取消。
pub fn plan_enter_request_block(req: &PlanEnterRequestState) -> Paragraph<'static> {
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

    let rules = vec![
        Line::from(Span::styled(
            "In Plan mode the agent can:",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(vec![
            Span::styled("  - ", Style::default().fg(Color::Green)),
            Span::styled(
                "run read / grep / glob / listing (read-only tools)",
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(vec![
            Span::styled("  - ", Style::default().fg(Color::Green)),
            Span::styled(
                "run safe shell commands (ls, git status, cargo check ...)",
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(vec![
            Span::styled("  - ", Style::default().fg(Color::Green)),
            Span::styled(
                "write to .zhuye/plan/ for the plan file",
                Style::default().fg(Color::White),
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "Editing tools and risky shell commands are blocked.",
            Style::default().fg(Color::DarkGray),
        )),
        Line::from(Span::styled(
            "After approving the plan you choose how to implement it.",
            Style::default().fg(Color::DarkGray),
        )),
    ];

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

    Paragraph::new(all).block(block).wrap(Wrap { trim: false })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::widgets::Widget;

    fn approval_block_text(pending: &PendingApproval) -> String {
        let area = Rect::new(0, 0, 100, 30);
        let mut buf = Buffer::empty(area);
        approval_block(pending).render(area, &mut buf);
        (0..area.height)
            .flat_map(|y| (0..area.width).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol().to_string())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn approval_block_shows_diff_preview_for_edit() {
        let pending = PendingApproval {
            id: "e1".into(),
            summary: "Edit: src/main.rs".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "edit".into(),
                args: serde_json::json!({
                    "path": "src/main.rs",
                    "old_string": "let x = 1;",
                    "new_string": "let x = compute();",
                }),
            },
            source_role: None,
            source_session_id: None,
        };
        let text = approval_block_text(&pending);
        assert!(text.contains("src/main.rs"), "应显示目标路径: {text}");
        assert!(text.contains("- let x = 1;"), "应显示删除行: {text}");
        assert!(
            text.contains("+ let x = compute();"),
            "应显示新增行: {text}"
        );
        assert!(
            approval_block_height(&pending) >= 3 + 2 + 3,
            "高度应含 路径 + 1 删 + 1 增: {}",
            approval_block_height(&pending)
        );
    }

    #[test]
    fn approval_block_diff_preview_handles_cjk_without_panic() {
        let long_cjk = "中文".repeat(100);
        let pending = PendingApproval {
            id: "e2".into(),
            summary: "Write: 说明.md".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "write".into(),
                args: serde_json::json!({
                    "path": "说明.md",
                    "content": long_cjk,
                }),
            },
            source_role: None,
            source_session_id: None,
        };
        let text = approval_block_text(&pending);
        assert!(text.contains("说"), "路径应渲染: {text}");
        assert!(text.contains('+'), "应有新增行标记: {text}");
        let long = "中文".repeat(100);
        let out = truncate_line(&long, 10);
        assert!(
            out.chars().count() <= 11,
            "应按字符截断: {}",
            out.chars().count()
        );
        assert!(out.ends_with('…'), "{out}");
    }

    #[test]
    fn approval_block_non_edit_tool_has_no_diff_preview() {
        let pending = PendingApproval {
            id: "r1".into(),
            summary: "Read: foo.txt".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "read".into(),
                args: serde_json::json!({ "path": "foo.txt" }),
            },
            source_role: None,
            source_session_id: None,
        };
        assert!(approval_diff_preview(&pending).is_empty());
        assert_eq!(approval_block_height(&pending), 5, "无预览时保持原 5 行");
    }

    #[test]
    fn approval_block_shows_subagent_source() {
        let pending = PendingApproval {
            id: "r2".into(),
            summary: "子代理 explorer: bash".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "bash".into(),
                args: serde_json::json!({ "cmd": "ls" }),
            },
            source_role: Some("explorer".into()),
            source_session_id: Some("abcdef0123456789".into()),
        };
        let text = approval_block_text(&pending);
        // 渲染缓冲按单元格拼接,CJK 双宽会在字形后插入占位空格,断言前先折叠空白。
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains("来源:子代理explorer·abcdef01"),
            "{compact}"
        );
        assert_eq!(approval_block_height(&pending), 6, "来源行应多占一行");
    }
}
