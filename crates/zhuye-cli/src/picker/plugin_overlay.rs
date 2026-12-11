//! `/plugin` overlay — 显示真实已安装插件列表。
//!
//! 数据源:`zhuye_plugin::PluginManager::load(default_plugins_root())`
//! 读取 `installed_plugins.json`,enabled 标志来自 config
//! `[plugins].enabled_plugins`(TUI 当前不接 `[plugins]` 热重载,
//! config 的 enabled 集合与 bootstrap 挂载的运行时状态一致)。

use std::collections::HashSet;

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

fn scope_str(scope: zhuye_plugin::PluginScope) -> &'static str {
    match scope {
        zhuye_plugin::PluginScope::Managed => "managed",
        zhuye_plugin::PluginScope::User => "user",
        zhuye_plugin::PluginScope::Project => "project",
        zhuye_plugin::PluginScope::Local => "local",
    }
}

/// 弹层标题常量（render 与 `--dump-slash-registry` 清单共用）。
pub const OVERLAY_TITLE: &str = "Installed Plugins";

/// 生成插件 overlay 内容（仅传 `enabled_plugins` 的兼容入口，默认按 `Standard` profile 渲染）。
pub fn load_plugins(enabled_plugins: &[String]) -> Vec<Line<'static>> {
    load_plugins_with_profile(
        zhuye_protocol::PluginProfile::Standard,
        enabled_plugins,
        &[],
        None,
    )
}

/// 生成插件 overlay 内容（同时列出外部已装插件与内建 bundled 插件的 profile 生效态）。
pub fn load_plugins_with_profile(
    profile: zhuye_protocol::PluginProfile,
    enabled_plugins: &[String],
    disabled_plugins: &[String],
    runtime_caps: Option<&zhuye_protocol::PluginsConfiguredEvent>,
) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    lines.push(Line::from(Span::styled(
        OVERLAY_TITLE,
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(ratatui::style::Modifier::BOLD),
    )));
    lines.push(Line::from(""));

    let enabled_set: HashSet<String> = enabled_plugins
        .iter()
        .filter(|id| {
            !disabled_plugins
                .iter()
                .any(|d| d == *id || id.split('@').next() == Some(d.as_str()))
        })
        .cloned()
        .collect();

    let installed = zhuye_plugin::default_plugins_root()
        .and_then(|root| zhuye_plugin::PluginManager::load(root).ok())
        .map(|manager| manager.list_with_enabled(&enabled_set));

    match installed {
        None => {
            lines.push(Line::from(Span::styled(
                "  plugins root unavailable (HOME 未设置或目录不存在)",
                Style::default().fg(Color::DarkGray),
            )));
        }
        Some(ref installed) if installed.is_empty() => {
            lines.push(Line::from(Span::styled(
                "  No plugins installed.",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  安装:把插件目录放进 plugins root,并把插件 id 加入",
                Style::default().fg(Color::DarkGray),
            )));
            lines.push(Line::from(Span::styled(
                "  ~/.zhuye/config.toml 的 [plugins].enabled_plugins。",
                Style::default().fg(Color::DarkGray),
            )));
        }
        Some(installed) => {
            let enabled_count = installed.iter().filter(|(.., en)| *en).count();
            for (id, entry, is_enabled) in &installed {
                let status = if *is_enabled { "enabled" } else { "disabled" };
                let status_color = if *is_enabled {
                    Color::Green
                } else {
                    Color::Red
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        if *is_enabled { "● " } else { "○ " },
                        Style::default().fg(status_color),
                    ),
                    Span::styled(format!("{id} "), Style::default().fg(Color::Yellow)),
                    Span::styled(
                        format!("v{} ", entry.version),
                        Style::default().fg(Color::White),
                    ),
                    Span::styled(
                        format!("[{}] ", scope_str(entry.scope)),
                        Style::default().fg(Color::DarkGray),
                    ),
                    Span::styled(status.to_string(), Style::default().fg(status_color)),
                ]));
                lines.push(Line::from(Span::styled(
                    format!("    {}", entry.install_path.display()),
                    Style::default().fg(Color::DarkGray),
                )));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("  {} plugins ({enabled_count} enabled)", installed.len()),
                Style::default().fg(Color::DarkGray),
            )));
        }
    }

    // 追加内建 bundled 插件清单及 profile 状态（支持 plan-mode / goal-mode / smart-prompt 等开关可视）。
    lines.push(Line::from(""));
    let profile_str = runtime_caps
        .filter(|c| !c.profile.is_empty())
        .map_or_else(|| profile.as_str().to_string(), |c| c.profile.clone());
    lines.push(Line::from(Span::styled(
        format!("Builtin Bundled Plugins (profile={profile_str})"),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(ratatui::style::Modifier::BOLD),
    )));
    lines.push(Line::from(""));

    let mut active_bundled = 0usize;
    for &(name, default_on) in zhuye_plugin::BUNDLED_PLUGIN_DEFAULTS {
        let runtime_entry =
            runtime_caps.and_then(|c| c.bundled_plugins.iter().find(|b| b.name == name));
        let active = runtime_entry.map_or_else(
            || {
                zhuye_plugin::bundled_plugin_enabled_with_profile(
                    name,
                    profile,
                    enabled_plugins,
                    disabled_plugins,
                )
            },
            |b| b.enabled,
        );
        let explicitly_disabled = runtime_entry.map_or_else(
            || {
                disabled_plugins
                    .iter()
                    .any(|p| p.split('@').next() == Some(name))
            },
            |b| b.disabled_explicitly,
        );
        if active {
            active_bundled += 1;
        }
        let status = if active {
            "enabled"
        } else if explicitly_disabled {
            "disabled"
        } else {
            "off"
        };
        let status_color = if active {
            Color::Green
        } else {
            Color::DarkGray
        };
        let def_label = if default_on {
            "default:on"
        } else {
            "default:off"
        };
        lines.push(Line::from(vec![
            Span::styled(
                if active { "● " } else { "○ " },
                Style::default().fg(status_color),
            ),
            Span::styled(format!("{name:<20} "), Style::default().fg(Color::Yellow)),
            Span::styled(
                format!("[{def_label}] "),
                Style::default().fg(Color::DarkGray),
            ),
            Span::styled(status.to_string(), Style::default().fg(status_color)),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!(
            "  {} builtin plugins ({active_bundled} active) · 修改配置需重启 TUI · Esc to close",
            zhuye_plugin::BUNDLED_PLUGIN_DEFAULTS.len()
        ),
        Style::default().fg(Color::DarkGray),
    )));

    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_plugins_returns_header_lines() {
        let lines = load_plugins(&[]);
        assert!(!lines.is_empty());
        let first: String = lines[0].spans.iter().map(|s| s.content.clone()).collect();
        assert!(first.contains("Installed Plugins"));
        let joined: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect();
        assert!(joined.contains("Builtin Bundled Plugins"));
        assert!(joined.contains("plan-mode"));
    }

    #[test]
    fn load_plugins_with_unknown_enabled_ids_still_renders() {
        // enabled 列表里的未知 id 不应导致 panic / 渲染失败;
        // 空环境(HOME 指向临时目录)下走 root unavailable 或空列表分支。
        let lines = load_plugins(&["nonexistent:plugin".to_string()]);
        assert!(!lines.is_empty());
    }

    #[test]
    fn load_plugins_with_pure_profile_reflects_disabled_default_plugins() {
        let lines = load_plugins_with_profile(
            zhuye_protocol::PluginProfile::Pure,
            &["goal-mode".into()],
            &[],
            None,
        );
        let rendered: Vec<String> = lines
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(rendered.iter().any(|l| l.contains("profile=pure")));
        assert!(
            rendered
                .iter()
                .any(|l| l.contains("goal-mode") && l.contains("enabled"))
        );
        assert!(
            rendered
                .iter()
                .any(|l| l.contains("plan-mode") && l.contains("off"))
        );
    }
}
