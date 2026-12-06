//! `/skills` overlay — Skills Hub 展示真实已扫描技能目录 + 内置技能状态。

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::tui_core::custom_terminal::Frame;

/// Skills Hub overlay 运行态。
#[derive(Debug, Clone, Default)]
pub struct SkillsHubState {
    pub skills: Vec<SkillEntry>,
    pub selected: usize,
}

/// 一个技能的显示条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillEntry {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    pub activated: bool,
    pub source: String,
}

impl SkillEntry {
    pub fn checkbox(&self) -> &'static str {
        if self.activated {
            "[*]"
        } else if self.enabled {
            "[x]"
        } else {
            "[ ]"
        }
    }
}

/// 扫描当前目录或使用 `SkillsCatalog` 构建真实技能列表：
/// 1. 优先收录已扫描 catalog（来自 `{workspace,.zhuye,.agents,~/.zhuye,~/.agents}` 及已启用插件/bundled_skills）；
/// 2. 对未在 catalog 中的内置技能以未启用 `[ ]` 展示，便于发现可用内置能力。
pub fn load_skills_from_catalog(catalog: Option<&zhuye_skills::SkillsCatalog>) -> Vec<SkillEntry> {
    let mut skills: Vec<SkillEntry> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Some(cat) = catalog {
        let mut names = cat.names();
        names.sort();
        for name in names {
            if let Some(meta) = cat.get(&name) {
                let source = meta
                    .plugin_id
                    .as_deref()
                    .map(|p| format!("plugin:{p}"))
                    .unwrap_or_else(|| meta.path.display().to_string());
                let desc = if meta.description.trim().is_empty() {
                    "(no description)".to_string()
                } else {
                    meta.description.clone()
                };
                skills.push(SkillEntry {
                    activated: cat.is_activated(&name),
                    name,
                    description: desc,
                    enabled: true,
                    source,
                });
                seen.insert(meta.name);
            }
        }
    }

    for meta in zhuye_skills::bundled_skills() {
        if seen.contains(&meta.name) {
            continue;
        }
        skills.push(SkillEntry {
            name: meta.name,
            description: meta.description,
            enabled: false,
            activated: false,
            source: "bundled (enable [active].bundled_skills = true)".to_string(),
        });
    }

    skills
}

/// 默认加载（未持有 `SkillsCatalog` 时扫一遍当前 cwd 默认目录 + 内置技能参考）。
pub fn load_skills() -> Vec<SkillEntry> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let dirs = zhuye_config::default_skill_dirs(&cwd);
    let refs: Vec<&std::path::Path> = dirs.iter().map(std::path::PathBuf::as_path).collect();
    let catalog = zhuye_skills::SkillsCatalog::new();
    catalog.scan(&refs);
    load_skills_from_catalog(Some(&catalog))
}

/// 使用共享 `SkillsCatalog` 填充 `SkillsHubState`。
pub fn populate_from_catalog(catalog: Option<&zhuye_skills::SkillsCatalog>) -> SkillsHubState {
    SkillsHubState {
        selected: 0,
        skills: load_skills_from_catalog(catalog),
    }
}

/// 填充 SkillsHubState。
pub fn populate() -> SkillsHubState {
    SkillsHubState {
        selected: 0,
        skills: load_skills(),
    }
}

/// 处理按键。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillsHubAction {
    Close,
    Reload,
    Inspect,
    Nop,
}

pub fn handle_key(state: &mut SkillsHubState, k: crossterm::event::KeyEvent) -> SkillsHubAction {
    use crossterm::event::{KeyCode, KeyModifiers};
    if k.kind == crossterm::event::KeyEventKind::Release {
        return SkillsHubAction::Nop;
    }
    if k.code == KeyCode::Esc
        || matches!(k.code, KeyCode::Char('q'))
        || (k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL))
    {
        return SkillsHubAction::Close;
    }
    let last = state.skills.len().saturating_sub(1);
    match k.code {
        KeyCode::Up | KeyCode::Char('k') => {
            state.selected = state.selected.saturating_sub(1);
            SkillsHubAction::Nop
        }
        KeyCode::Down | KeyCode::Char('j') => {
            state.selected = (state.selected + 1).min(last);
            SkillsHubAction::Nop
        }
        KeyCode::Char('r') => SkillsHubAction::Reload,
        KeyCode::Enter => SkillsHubAction::Inspect,
        _ => SkillsHubAction::Nop,
    }
}

/// 弹层标题常量（render 与 `--dump-slash-registry` 清单共用）。
pub const OVERLAY_TITLE: &str = " Skills Hub — installed skills ";

/// 渲染 Skills Hub overlay（居中覆盖层）。
pub fn draw(state: &SkillsHubState, frame: &mut Frame, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .title(Span::styled(
            OVERLAY_TITLE,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
        .border_style(Style::default().fg(Color::DarkGray));

    let modal_area = centered_rect(80, 60, area);
    frame.render_widget_ref(Clear, modal_area);

    let items: Vec<Line> = state
        .skills
        .iter()
        .enumerate()
        .map(|(i, skill)| {
            let is_selected = i == state.selected;
            let checkbox = skill.checkbox();
            let status_color = if skill.enabled {
                Color::Green
            } else {
                Color::Red
            };

            if is_selected {
                Line::from(vec![
                    Span::styled(
                        format!("▶ {} ", checkbox),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("{}: {}", skill.name, skill.description),
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                ])
            } else {
                Line::from(vec![
                    Span::styled(
                        format!("   {} ", checkbox),
                        Style::default().fg(status_color),
                    ),
                    Span::styled(
                        format!("{}: {}", skill.name, skill.description),
                        Style::default().fg(Color::White),
                    ),
                ])
            }
        })
        .collect();

    let hint = Line::from(Span::styled(
        format!(
            " {}/{} · j/k navigate · Enter details · r reload · Esc/q close ",
            if state.skills.is_empty() {
                0
            } else {
                state.selected + 1
            },
            state.skills.len()
        ),
        Style::default().fg(Color::DarkGray),
    ));

    let body: Vec<Line> = items
        .into_iter()
        .chain(std::iter::once(Line::from("")))
        .chain(std::iter::once(hint))
        .collect();

    let para = Paragraph::new(body).block(block);
    frame.render_widget_ref(para, modal_area);
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    use ratatui::layout::{Constraint, Direction, Layout};
    let popup = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(area);
    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup[1])[1]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyModifiers};

    #[test]
    fn load_skills_returns_catalog_and_bundled() {
        let catalog = zhuye_skills::SkillsCatalog::new();
        let skills = load_skills_from_catalog(Some(&catalog));
        assert!(!skills.is_empty());
        // 空 catalog 时仅展示未启用的内置参考列表，不应假装全部已启用。
        assert!(skills.iter().all(|s| !s.enabled));
    }

    #[test]
    fn handle_key_j_moves_down() {
        let mut state = SkillsHubState {
            skills: load_skills(),
            selected: 0,
        };
        handle_key(
            &mut state,
            crossterm::event::KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
        );
        assert_eq!(state.selected, 1);
    }

    #[test]
    fn handle_key_esc_closes() {
        let mut state = SkillsHubState::default();
        let act = handle_key(
            &mut state,
            crossterm::event::KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE),
        );
        assert!(matches!(act, SkillsHubAction::Close));
    }
}
