//! `/tasks` overlay:alt-screen 双栏视图。
//!
//! inline-viewport + 原生 scrollback 模型下无法做主屏常驻侧栏(终端 scrollback
//! 是整宽字符网格,TUI 无像素所有权)。故任务/agent 面板做成 alt-screen overlay
//! (镜像 `/diff`/`/transcript`):左 message_list(从 history 渲染),右 task/agent
//! 面板(plan checkbox + agent 列表)。Esc / Ctrl+T 关闭。
//!
//! overlay 模式下 ratatui 拿到全屏 buffer,可自由 `Layout::Horizontal` 分栏,
//! 零渲染障碍、不触碰 viewport/scrollback 核心管道。

use std::collections::VecDeque;
use std::path::Path;

use crate::adapter::UiHistoryItem;
use crate::events::{AgentEntry, BackgroundTaskView, BgTaskStatus, PlanStep, SessionEntry};
use crate::tui_core::custom_terminal::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

/// `TasksPager` 右栏的显式展示模式与窄只读切片（解耦对整个 `UiState` 的依赖）。
pub enum TasksPaneData<'a> {
    Tasks {
        plan_steps: &'a [PlanStep],
        agents: &'a [AgentEntry],
        bg_tasks: &'a [BackgroundTaskView],
    },
    Sessions {
        entries: &'a [SessionEntry],
    },
}

#[derive(Debug, Default)]
struct TasksTranscriptCache {
    width: u16,
    theme_revision: u64,
    screen_reader: bool,
    epoch: u64,
    trimmed_total: u64,
    item_line_counts: VecDeque<usize>,
    lines: Vec<Line<'static>>,
}

#[derive(Debug, Default)]
pub struct TasksPager {
    pub scroll_offset: usize,
    transcript_cache: TasksTranscriptCache,
}

impl TasksPager {
    pub fn page_up(&mut self, page: usize) {
        self.scroll_offset = self.scroll_offset.saturating_sub(page);
    }
    pub fn page_down(&mut self, page: usize, max: usize) {
        self.scroll_offset = self.scroll_offset.saturating_add(page).min(max);
    }
    pub fn jump_top(&mut self) {
        self.scroll_offset = 0;
    }
    pub fn jump_bottom(&mut self, max: usize) {
        self.scroll_offset = max;
    }

    /// 渲染双栏:左 message_list,右 task/agent 或 session 面板。
    pub fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        history: &[UiHistoryItem],
        cwd: &Path,
        history_stamp: (u64, u64),
        pane: TasksPaneData<'_>,
        width: u16,
    ) {
        let area = frame.area();
        if area.height < 3 {
            return;
        }
        let title = match pane {
            TasksPaneData::Sessions { .. } => {
                "Sessions (Esc / Ctrl+T to close · /resume /fork /rename)"
            }
            TasksPaneData::Tasks { .. } => "Tasks & Agents (Esc / Ctrl+T to close · /tasks)",
        };
        let title_area = Rect::new(area.x, area.y, area.width, 1);
        frame.render_widget_ref(
            Paragraph::new(Line::from(Span::styled(
                title,
                Style::default().fg(Color::Cyan),
            ))),
            title_area,
        );
        let body = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );

        // 宽屏才分栏;窄屏只画右栏(task/agent 是本 overlay 的主体)。
        let show_left = area.width >= 60;
        let split = if show_left {
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(60), Constraint::Percentage(40)])
                .split(body)
        } else {
            // 只用右半(整宽)。
            Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Percentage(100)])
                .split(body)
        };

        if show_left {
            self.draw_message_list(frame, split[0], history, cwd, history_stamp, width);
            self.draw_side_panel(frame, split[1], pane);
        } else {
            self.draw_side_panel(frame, split[0], pane);
        }
    }

    fn sync_transcript_cache(
        &mut self,
        history: &[UiHistoryItem],
        cwd: &Path,
        history_stamp: (u64, u64),
        width: u16,
    ) {
        let (epoch, trimmed_total) = history_stamp;
        let theme_revision = crate::tui_core::render::highlight::syntax_theme_revision();
        let screen_reader = crate::term::terminal::screen_reader_enabled();
        let cache = &mut self.transcript_cache;

        let mut rebuild = cache.width != width
            || cache.theme_revision != theme_revision
            || cache.screen_reader != screen_reader
            || cache.epoch != epoch
            || trimmed_total < cache.trimmed_total;

        if !rebuild && trimmed_total > cache.trimmed_total {
            let delta_trim =
                usize::try_from(trimmed_total - cache.trimmed_total).unwrap_or(usize::MAX);
            if delta_trim >= cache.item_line_counts.len() {
                rebuild = true;
            } else {
                let mut drop_lines = 0usize;
                for _ in 0..delta_trim {
                    drop_lines += cache.item_line_counts.pop_front().unwrap_or(0);
                }
                cache.lines.drain(..drop_lines.min(cache.lines.len()));
                cache.trimmed_total = trimmed_total;
            }
        }

        if !rebuild && history.len() < cache.item_line_counts.len() {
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
        }

        let start_idx = cache.item_line_counts.len();
        for item in &history[start_idx..] {
            let rendered = crate::history_render::history_item_to_lines(item, width, cwd);
            cache.item_line_counts.push_back(rendered.len());
            cache.lines.extend(rendered);
        }
    }

    fn draw_message_list(
        &mut self,
        frame: &mut Frame<'_>,
        area: Rect,
        history: &[UiHistoryItem],
        cwd: &Path,
        history_stamp: (u64, u64),
        width: u16,
    ) {
        self.sync_transcript_cache(history, cwd, history_stamp, width);
        let lines = &self.transcript_cache.lines;
        let slice = if lines.is_empty() {
            vec![Line::from(Span::styled(
                "(empty transcript)",
                Style::default().fg(Color::DarkGray),
            ))]
        } else {
            let page_h = area.height as usize;
            let max = lines.len().saturating_sub(page_h);
            let start = self.scroll_offset.min(max);
            let end = start.saturating_add(page_h).min(lines.len());
            lines[start..end].to_vec()
        };
        frame.render_widget_ref(
            Paragraph::new(slice).wrap(Wrap { trim: false }).block(
                Block::default().borders(Borders::TOP).title(Span::styled(
                    "Transcript",
                    Style::default().fg(Color::DarkGray),
                )),
            ),
            area,
        );
    }

    fn draw_side_panel(&self, frame: &mut Frame<'_>, area: Rect, pane: TasksPaneData<'_>) {
        let (plan_steps, agents, bg_tasks) = match pane {
            TasksPaneData::Sessions { entries } => {
                self.draw_session_panel(frame, area, entries);
                return;
            }
            TasksPaneData::Tasks {
                plan_steps,
                agents,
                bg_tasks,
            } => (plan_steps, agents, bg_tasks),
        };
        let mut lines: Vec<Line<'static>> = Vec::new();

        // 计划步骤。
        lines.push(Line::from(Span::styled(
            "Plan",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        if plan_steps.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no plan steps)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for s in plan_steps {
                lines.push(plan_step_line(s));
            }
        }

        lines.push(Line::from(""));
        // Agents。
        lines.push(Line::from(Span::styled(
            "Agents",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        if agents.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no agents)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for a in agents {
                lines.push(agent_line(a));
            }
        }

        lines.push(Line::from(""));
        // Background tasks (`background-watch`).
        lines.push(Line::from(Span::styled(
            "Background",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        if bg_tasks.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no background tasks)",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for t in bg_tasks {
                lines.push(bg_task_line(t));
            }
        }

        frame.render_widget_ref(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default()
                    .borders(Borders::TOP)
                    .title(Span::styled("Tasks", Style::default().fg(Color::DarkGray))),
            ),
            area,
        );
    }

    /// v1.x Tier 4.5:Sessions 模式右栏:列出 session + 操作 hint。
    fn draw_session_panel(&self, frame: &mut Frame<'_>, area: Rect, entries: &[SessionEntry]) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        lines.push(Line::from(Span::styled(
            "Sessions",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )));
        if entries.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (no saved sessions)",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  /new         start new session",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                "  /archive     archive current",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                "  /delete      delete current",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                "  /fork [n]    fork current",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                "  /rename [n]  rename current",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for s in entries {
                let mark = s.checkbox();
                let color = if s.is_current {
                    Color::Yellow
                } else {
                    Color::White
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{mark} "),
                        Style::default().fg(if s.is_current {
                            Color::Green
                        } else {
                            Color::DarkGray
                        }),
                    ),
                    Span::styled(
                        s.name.clone(),
                        Style::default().fg(color).add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("  ({})", s.last_active),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("    id: {}", s.id),
                    Style::default().fg(Color::DarkGray),
                )));
            }
        }
        frame.render_widget_ref(
            Paragraph::new(lines).wrap(Wrap { trim: false }).block(
                Block::default().borders(Borders::TOP).title(Span::styled(
                    "Session",
                    Style::default().fg(Color::DarkGray),
                )),
            ),
            area,
        );
    }
}

fn plan_step_line(s: &PlanStep) -> Line<'static> {
    let (color, glyph) = match s.status {
        crate::events::PlanStepStatus::Done => (Color::Green, s.status.checkbox()),
        crate::events::PlanStepStatus::Skipped => (Color::DarkGray, s.status.checkbox()),
        crate::events::PlanStepStatus::InProgress => (Color::Yellow, s.status.checkbox()),
        crate::events::PlanStepStatus::Pending => (Color::White, s.status.checkbox()),
    };
    Line::from(vec![
        Span::styled(format!("{glyph} "), Style::default().fg(color)),
        Span::raw(s.title.clone()),
    ])
}

fn agent_line(a: &AgentEntry) -> Line<'static> {
    let color = match a.status {
        crate::events::AgentStatus::Running => Color::Yellow,
        crate::events::AgentStatus::Done => Color::Green,
        crate::events::AgentStatus::Idle => Color::DarkGray,
    };
    Line::from(vec![
        Span::styled(format!("{} ", a.status.glyph()), Style::default().fg(color)),
        Span::raw(a.label.clone()),
    ])
}

fn bg_task_line(t: &BackgroundTaskView) -> Line<'static> {
    let color = match t.status {
        BgTaskStatus::Running => Color::Yellow,
        BgTaskStatus::Completed => Color::Green,
        BgTaskStatus::Failed => Color::Red,
        BgTaskStatus::Killed | BgTaskStatus::Pending => Color::DarkGray,
    };
    let exit_part = t
        .exit_code
        .map(|c| format!(" exit={c}"))
        .unwrap_or_default();
    let single_cmd: String = t.command.split_whitespace().collect::<Vec<_>>().join(" ");
    let cmd_preview: String = single_cmd.chars().take(32).collect();
    Line::from(vec![
        Span::styled(format!("{} ", t.status.glyph()), Style::default().fg(color)),
        Span::raw(format!(
            "{} [{} · {}ms{}] {}",
            t.task_id,
            t.status.label(),
            t.elapsed_ms,
            exit_part,
            cmd_preview
        )),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkbox_glyphs() {
        use crate::events::PlanStepStatus::*;
        assert_eq!(Pending.checkbox(), "[ ]");
        assert_eq!(InProgress.checkbox(), "[~]");
        assert_eq!(Done.checkbox(), "[x]");
        assert_eq!(Skipped.checkbox(), "[-]");
    }

    #[test]
    fn agent_glyphs() {
        use crate::events::AgentStatus::*;
        assert_eq!(Idle.glyph(), "○");
        assert_eq!(Running.glyph(), "◐");
        assert_eq!(Done.glyph(), "●");
    }

    #[test]
    fn plan_step_line_shows_title() {
        let s = PlanStep {
            index: 0,
            status: crate::events::PlanStepStatus::Done,
            title: "write tests".into(),
        };
        let l = plan_step_line(&s);
        let text: String = l.spans.iter().map(|s| s.content.clone()).collect();
        assert!(text.contains("[x]"), "checkbox: {text}");
        assert!(text.contains("write tests"), "title: {text}");
    }

    #[test]
    fn bg_task_line_shows_status_and_command() {
        let task = BackgroundTaskView {
            task_id: "bg-1".into(),
            kind: "bash".into(),
            command: "sleep 1 && echo hi".into(),
            status: BgTaskStatus::Running,
            exit_code: None,
            elapsed_ms: 42,
            output_preview: None,
            auto_wake: true,
        };
        let l = bg_task_line(&task);
        let text: String = l.spans.iter().map(|s| s.content.clone()).collect();
        assert!(text.contains("◐"), "glyph: {text}");
        assert!(text.contains("bg-1"), "id: {text}");
        assert!(text.contains("running"), "status: {text}");
        assert!(text.contains("sleep 1 && echo hi"), "cmd: {text}");
    }

    #[test]
    fn page_down_saturates_instead_of_overflowing() {
        let mut pager = TasksPager {
            scroll_offset: usize::MAX - 3,
            ..Default::default()
        };
        pager.page_down(10, 50);
        assert_eq!(pager.scroll_offset, 50);
    }

    #[test]
    fn transcript_cache_supports_incremental_append_and_front_trim() {
        let mut pager = TasksPager::default();
        let cwd = Path::new(".");
        let mut history = vec![
            UiHistoryItem::Notice("first".into()),
            UiHistoryItem::Notice("second".into()),
        ];
        pager.sync_transcript_cache(&history, cwd, (0, 0), 80);
        let first_len = pager.transcript_cache.lines.len();
        assert_eq!(pager.transcript_cache.item_line_counts.len(), 2);

        // 追加 1 条与前端裁剪 1 条同时发生：仅新增第 3 条并从头部弹出第 1 条对应行数。
        let dropped_expected = pager.transcript_cache.item_line_counts[0];
        history.remove(0);
        history.push(UiHistoryItem::Notice("third".into()));
        pager.sync_transcript_cache(&history, cwd, (0, 1), 80);
        assert_eq!(pager.transcript_cache.item_line_counts.len(), 2);
        assert_eq!(pager.transcript_cache.trimmed_total, 1);
        assert!(
            pager.transcript_cache.lines.len() >= first_len - dropped_expected,
            "前端弹出与尾部追加后缓存行数应同步更新"
        );
    }
}
