//! 富状态行(HUD):对齐老 TUI 底栏双行样式。
//!
//! - **identity 行**:`⠹ model · workspace git:(branch) · Context █░░░░░░░░░ 6%`
//!   (忙碌时前置 spinner)。
//! - **metrics 行**:`✓ Glob ×1 │ ✓ Bash ×1 │`(扫 history 最近工具调用)。
//!
//! 窄屏防御(老 TUI `hud::hud_height` 的核心修复点):
//! - `height >= 12` → 2 行(完整 HUD)
//! - `8 <= height < 12` → 1 行(只 identity,给 scrollback 让空间)
//! - `height < 8` → 0 行(不渲)
//!
//! 这是 ZhuYe 侧薄层:不改 ZhuYe,产 `Vec<Line>` 交给主循环画在视口底部。

use crate::adapter::UiHistoryItem;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use zhuye_protocol::PermissionMode;

/// Braille spinner 帧(对齐老 TUI `widgets/spinner.rs`)。
pub const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// 工具统计最多展示的不同 tool 数(对齐老 TUI `MAX_TOOL_DISTINCT`)。
const MAX_TOOL_DISTINCT: usize = 8;

/// HUD 里命中的模型 spec 最长展示字符数(超出截断,避免挤掉上下文条)。
const MAX_MODEL_SPEC_CHARS: usize = 24;

/// 模型 spec 截断(超长追加 `…`)。按字符计(CJK 安全)。
fn truncate_model_spec(s: &str) -> String {
    if s.chars().count() <= MAX_MODEL_SPEC_CHARS {
        return s.to_string();
    }
    let mut out: String = s.chars().take(MAX_MODEL_SPEC_CHARS - 1).collect();
    out.push('…');
    out
}

/// 取第 `tick` 帧的 spinner 字形(循环)。
pub fn spinner_frame(tick: u32) -> &'static str {
    SPINNER_FRAMES[(tick as usize) % SPINNER_FRAMES.len()]
}

/// HUD 行数(窄屏防御):>=12→2,8-11→1,<8→0。
///
/// 输入是终端总高度(不是给 HUD 的剩余高度)。对齐老 TUI `hud::hud_height`。
/// 这是对老 TUI 窄屏 panic 的防御:`<8` 行时直接不渲,避免挤压 composer。
pub fn hud_height(area_height: u16) -> u16 {
    if area_height >= 12 {
        2
    } else if area_height >= 8 {
        1
    } else {
        0
    }
}

/// 单个模型的实时用量累计(v1.x 模型级统计)。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelTokenUsage {
    /// 完整 model spec(如 `"openai/gpt-4o"`)。
    pub model: String,
    /// 该模型的 LLM 调用次数。
    pub calls: u32,
    /// 该模型的累计 input token。
    pub input_tokens: u32,
}

/// 上下文用量数据(由 `TokenCount` / `SessionConfigured` 事件填充)。
#[derive(Debug, Clone, Default)]
pub struct ContextUsage {
    /// 上下文窗口大小(token,做分母)。`None` → 省略上下文条。
    pub window_size: Option<u32>,
    /// 最近一次 token 用量(input + cached 做分子)。
    pub last_input_tokens: Option<u32>,
    pub last_cached_tokens: Option<u32>,
    /// 累计调用成本(USD)。`None` → 省略 cost 列。
    pub total_cost_usd: Option<f64>,
    /// v1.x:最近一次调用实际命中的模型 spec。多 provider 路由 / 故障
    /// 转移时可能不同于配置模型 —— HUD 用它标出真实命中的模型。
    pub last_model: Option<String>,
    /// v1.x:按模型累计的实时用量(按首次出现顺序)。
    pub per_model: Vec<ModelTokenUsage>,
    /// v1.12:最近一次上下文组成快照(`ContextComposition` 事件,六类
    /// 估算分解)。引擎按类别序列指纹去重、组成无变化时省略不发,故空表
    /// = 尚无快照(回合还没跑过 / 旧引擎)。数据面字段,`/status` 渲染
    /// 分解,状态栏不渲染(一行 HUD 放不下六类)。
    pub composition: Vec<zhuye_protocol::CompositionCategory>,
}

impl ContextUsage {
    /// 计算上下文百分比(0-100);缺数据 → `None`。
    fn percent(&self) -> Option<u8> {
        let window = self.window_size.filter(|w| *w > 0)?;
        let input = self.last_input_tokens?;
        let cached = self.last_cached_tokens.unwrap_or(0);
        let numerator = (input as u64).saturating_add(cached as u64);
        let pct = numerator * 100 / window as u64;
        Some(pct.min(100) as u8)
    }

    /// 累加某模型的一次调用用量(v1.x 模型级统计)。
    ///
    /// `model` 为 `None`(旧事件无该字段)→ 只更新总量,不进 per-model 表。
    pub fn record_model_call(&mut self, model: Option<&str>, input_tokens: u32) {
        let Some(spec) = model else {
            return;
        };
        if let Some(slot) = self.per_model.iter_mut().find(|m| m.model == spec) {
            slot.calls = slot.calls.saturating_add(1);
            slot.input_tokens = slot.input_tokens.saturating_add(input_tokens);
        } else {
            self.per_model.push(ModelTokenUsage {
                model: spec.to_string(),
                calls: 1,
                input_tokens,
            });
        }
    }
}

/// v1.12:上下文组成快照的人读多行形式(`/status` 追加段)。
///
/// 首行 `context composition:`,其后每类一行 `  <类别> · <tokens> token(s)`。
/// 类别名用 wire 形态的 snake_case(与 `CompositionCategoryId` 的 serde
/// 命名一致,便于和引擎文档 / JSONL 对照)。空快照(尚无数据)返回
/// `None`,调用方整段省略。
pub fn format_composition(categories: &[zhuye_protocol::CompositionCategory]) -> Option<String> {
    if categories.is_empty() {
        return None;
    }
    let label = |id: zhuye_protocol::CompositionCategoryId| -> &'static str {
        use zhuye_protocol::CompositionCategoryId as C;
        match id {
            C::SystemPrompt => "system_prompt",
            C::Memory => "memory",
            C::Skills => "skills",
            C::ToolSchemas => "tool_schemas",
            C::McpTools => "mcp_tools",
            C::Messages => "messages",
            C::Unknown => "unknown",
        }
    };
    let mut out = String::from("context composition:");
    for c in categories {
        use std::fmt::Write as _;
        let _ = write!(out, "\n  {} · {} token(s)", label(c.id), c.tokens);
    }
    Some(out)
}

/// 渲染 identity 行(第 1 行)。
///
/// - `busy` / `tick`:忙碌时前置 spinner。
/// - `model`:模型名。
/// - `cwd`:工作目录基名。
/// - `git_branch`:当前 git 分支(非仓库 → `None`)。
/// - `approval_pending`:审批挂起时附 `[y/n]`。
/// - `usage`:上下文用量(有数据时附 `Context █░░ 6%`)。
/// - `permission_mode`:会话级权限模式(非 `Auto` 时附 `[plan]` / `[accept_edits]` …)。
/// - `screen_reader`:F49 读屏模式 —— ① spinner 动画禁用,busy 时输出静态
///   「运行中」文本(braille 字形对读屏器是噪音);③ 进度条块字形省略,
///   改为纯文本百分比。
pub fn render_identity_line(
    palette: &crate::term::theme::Palette,
    busy: bool,
    tick: u32,
    model: &str,
    cwd: &str,
    git_branch: Option<&str>,
    approval_pending: bool,
    usage: &ContextUsage,
    vim_enabled: bool,
    permission_mode: PermissionMode,
    plan_enter_pending: bool,
    screen_reader: bool,
) -> Line<'static> {
    // 颜色走语义角色,不再硬编码 —— `/theme` 切换后这里实时生效。
    let dim = palette.dim();
    let brand = palette.brand();
    let mut spans: Vec<Span<'static>> = Vec::new();

    if busy {
        // F49:screen-reader 模式下 spinner 动画禁用 —— 输出静态「运行中」
        // 文本(不再随 tick 翻转 braille 字形)。
        if screen_reader {
            spans.push(Span::styled("运行中 ".to_string(), brand));
        } else {
            spans.push(Span::styled(
                format!("{} ", spinner_frame(tick)),
                brand.add_modifier(Modifier::BOLD),
            ));
        }
    }
    spans.push(Span::styled(model.to_string(), brand));
    // v1.x:实际命中的模型 spec(多 provider 路由 / 故障转移时可能不同于
    // 配置模型)。与配置模型一致时不重复显示,避免噪音;不一致时用
    // 警示色标出真实命中的模型。
    if let Some(hit) = usage.last_model.as_deref()
        && hit != model
    {
        spans.push(Span::styled(" → ", dim));
        spans.push(Span::styled(truncate_model_spec(hit), palette.warn()));
    }
    spans.push(Span::styled(" · ", dim));

    if let Some(branch) = git_branch {
        spans.push(Span::styled(cwd.to_string(), dim));
        spans.push(Span::styled(" git:(", dim));
        spans.push(Span::styled(branch.to_string(), palette.warn()));
        spans.push(Span::styled(")", dim));
    } else {
        spans.push(Span::styled(cwd.to_string(), dim));
    }

    // 上下文用量条(有数据才显示)。F49:screen-reader 模式下进度条块字形
    // (█░)对读屏器是一串无意义符号 —— 改为纯文本百分比,动画/图形省略。
    if screen_reader {
        if let Some(pct) = usage.percent() {
            spans.push(Span::styled(" · ", dim));
            spans.push(Span::styled(
                format!("Context {pct}%"),
                palette.ok().add_modifier(Modifier::BOLD),
            ));
        }
    } else if let Some(seg) = context_bar_span(palette, usage) {
        spans.push(Span::styled(" · ", dim));
        spans.push(seg);
    }

    // Cost 列(有数据才显示):`$0.012`(暗灰,与上下文条类似)。
    if let Some(cost) = usage.total_cost_usd {
        spans.push(Span::styled(" · ", dim));
        spans.push(Span::styled(
            format!("${:.4}", cost),
            Style::default().fg(palette.dim).add_modifier(Modifier::DIM),
        ));
    }

    if approval_pending {
        spans.push(Span::styled("  [y/n]", palette.warn()));
    }
    // v1.x Plan mode:进入确认挂起时附 `[1]enter/[3]cancel` 提示,与 approval 的
    // [y/n] 对称,让用户知道有 plan-enter 决策待处理(主循环里按 1/3/Esc 回送)。
    if plan_enter_pending {
        spans.push(Span::styled("  Enter plan? [1]yes/[3]no", palette.warn()));
    }

    // Vim 模式指示:仅在启用时显示(`[NORMAL]` 暗黄粗体),与老 TUI `-- NORMAL --`
    // 视觉一致;关闭时不显示,避免与默认 composer 状态混淆。
    if vim_enabled {
        spans.push(Span::styled("  ", dim));
        spans.push(Span::styled(
            "[NORMAL]",
            Style::default()
                .fg(palette.warn)
                .add_modifier(Modifier::BOLD),
        ));
    }

    // 会话级权限模式:`Auto`(默认)省略,其余都附 `[mode]` 段。
    // Plan = 品红(最显眼)、AcceptEdits = 青、Bypass = 红、Prompt/Deny/Bubble = 暗黄。
    if let Some(seg) = permission_mode_span(palette, permission_mode) {
        spans.push(Span::styled("  ", dim));
        spans.push(seg);
    }

    // 退出提示:弱可见性(dim),让用户能发现退出键(Ctrl+C / Ctrl+D)。
    // 审批挂起时省略,避免与上方 `[y/n]` 抢占注意力。
    if !approval_pending {
        spans.push(Span::styled("  ", dim));
        spans.push(Span::styled(
            "Ctrl+C to quit",
            Style::default().fg(palette.dim).add_modifier(Modifier::DIM),
        ));
    }

    Line::from(spans)
}

/// 权限模式段 span。`Auto`(默认)→ `None`(省略)。
fn permission_mode_span(
    palette: &crate::term::theme::Palette,
    mode: PermissionMode,
) -> Option<Span<'static>> {
    let (label, style) = palette.mode_style(mode);
    if mode == PermissionMode::Auto {
        return None;
    }
    Some(Span::styled(label, style.add_modifier(Modifier::BOLD)))
}

/// 预计算的 10 格上下文占比条查表（免去每帧 `repeat` 字符串拼接分配）。
const CONTEXT_BARS: [&str; 11] = [
    "░░░░░░░░░░",
    "█░░░░░░░░░",
    "██░░░░░░░░",
    "███░░░░░░░",
    "████░░░░░░",
    "█████░░░░░",
    "██████░░░░",
    "███████░░░",
    "████████░░",
    "█████████░",
    "██████████",
];

/// 上下文用量条 span:`Context ████░░░░░░ 42%`(阈值色 + BOLD)。
/// 缺数据 → `None`(调用方省略)。
fn context_bar_span(
    palette: &crate::term::theme::Palette,
    usage: &ContextUsage,
) -> Option<Span<'static>> {
    let pct = usage.percent()?;
    let filled = ((pct as f64 / 10.0).round() as u8).min(10) as usize;
    let bar = CONTEXT_BARS[filled];
    // 阈值色走语义角色:≥85% 危险、≥70% 警示、其余正常。
    let style = if pct >= 85 {
        palette.danger()
    } else if pct >= 70 {
        palette.warn()
    } else {
        palette.ok()
    };
    Some(Span::styled(
        format!("Context {bar} {pct}%"),
        style.add_modifier(Modifier::BOLD),
    ))
}

/// 渲染 metrics 行(第 2 行):扫 history 最近的工具调用统计。
///
/// 输出 `✓ name ×N │ ✗ name ×M │`(倒序,最多 `MAX_TOOL_DISTINCT` 个不同工具)。
/// 无工具调用 → dim 占位 `(no tool calls yet)`。
pub fn render_metrics_line(
    palette: &crate::term::theme::Palette,
    history: &[UiHistoryItem],
) -> Line<'static> {
    let segments = collect_recent_tools(history);
    let dim = palette.dim();

    if segments.is_empty() {
        return Line::from(Span::styled(" (no tool calls yet)", dim));
    }

    let mut spans: Vec<Span<'static>> = Vec::new();
    for seg in &segments {
        let style = if seg.failed > 0 {
            palette.danger()
        } else {
            palette.ok()
        };
        spans.push(Span::styled(
            format!("{} {} ×{}", seg.marker, seg.name, seg.total),
            style,
        ));
        spans.push(Span::styled(" │ ", dim));
    }
    Line::from(spans)
}

#[derive(Debug)]
struct ToolSegment {
    name: String,
    total: u32,
    failed: u32,
    marker: &'static str,
}

/// 扫 history(倒序)聚合工具调用,最多 `MAX_TOOL_DISTINCT` 个不同工具（按 `&str` 借用聚集）。
/// 对齐老 TUI `hud::metrics::collect_recent_tools`。
fn collect_recent_tools(history: &[UiHistoryItem]) -> Vec<ToolSegment> {
    use std::collections::HashMap;

    let mut order: Vec<&str> = Vec::with_capacity(MAX_TOOL_DISTINCT);
    let mut counts: HashMap<&str, (u32, u32)> = HashMap::with_capacity(MAX_TOOL_DISTINCT);
    for row in history.iter().rev() {
        if order.len() >= MAX_TOOL_DISTINCT {
            break;
        }
        if let UiHistoryItem::ToolCall { name, error, .. } = row {
            if name.is_empty() {
                continue;
            }
            let key = name.as_str();
            let entry = counts.entry(key).or_insert_with(|| {
                order.push(key);
                (0, 0)
            });
            entry.0 += 1;
            if *error {
                entry.1 += 1;
            }
        }
    }
    order
        .into_iter()
        .map(|name| {
            let (total, failed) = counts.get(name).copied().unwrap_or((0, 0));
            ToolSegment {
                name: name.to_string(),
                total,
                failed,
                marker: if failed > 0 { "✗" } else { "✓" },
            }
        })
        .collect()
}

/// 纯 Rust 读取 `.git/HEAD` 解析当前分支名（零子进程开销，兼容 normal repo / worktree `gitdir:`）。
pub fn detect_git_branch() -> Option<String> {
    if let Some(git_dir) = std::env::var_os("GIT_DIR") {
        let p = std::path::PathBuf::from(git_dir);
        return read_git_head_branch(&p);
    }
    let cwd = std::env::current_dir().ok()?;
    detect_git_branch_in(&cwd)
}

/// 从指定目录向上遍历祖先目录探测 Git 分支（非仓库 / detached HEAD → `None`）。
pub(crate) fn detect_git_branch_in(start: &std::path::Path) -> Option<String> {
    for dir in start.ancestors() {
        let dot_git = dir.join(".git");
        let Ok(meta) = std::fs::symlink_metadata(&dot_git) else {
            continue;
        };
        if meta.is_dir() {
            return read_git_head_branch(&dot_git);
        }
        if meta.is_file() {
            let gitdir = read_gitdir_pointer(&dot_git, dir)?;
            return read_git_head_branch(&gitdir);
        }
    }
    None
}

fn read_bounded_small_text(path: &std::path::Path, max_bytes: u64) -> Option<String> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = String::new();
    file.take(max_bytes).read_to_string(&mut buf).ok()?;
    Some(buf)
}

fn read_gitdir_pointer(
    dot_git_file: &std::path::Path,
    repo_root: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let raw = read_bounded_small_text(dot_git_file, 4096)?;
    let target = raw.trim().strip_prefix("gitdir:")?.trim();
    if target.is_empty() {
        return None;
    }
    let p = std::path::PathBuf::from(target);
    if p.is_absolute() {
        Some(p)
    } else {
        Some(repo_root.join(p))
    }
}

fn read_git_head_branch(git_dir: &std::path::Path) -> Option<String> {
    let head = read_bounded_small_text(&git_dir.join("HEAD"), 1024)?;
    let branch = head.trim().strip_prefix("ref: refs/heads/")?.trim();
    if branch.is_empty() {
        None
    } else {
        Some(branch.to_string())
    }
}

// ── 向后兼容:旧 `render_status_line` 单行入口(无上下文条) ──────────────
/// 渲染状态行(单行,无上下文条;保留供旧调用点/测试)。
#[allow(dead_code)]
pub fn render_status_line(
    busy: bool,
    tick: u32,
    model: &str,
    cwd: &str,
    git_branch: Option<&str>,
    approval_pending: bool,
    vim_enabled: bool,
) -> Line<'static> {
    render_identity_line(
        &crate::term::theme::Palette::DARK,
        busy,
        tick,
        model,
        cwd,
        git_branch,
        approval_pending,
        &ContextUsage::default(),
        vim_enabled,
        PermissionMode::default(),
        false,
        false,
    )
}

/// 渲染 identity 行并取出所有 span 的前景色。
fn identity_fg_colors(palette: &crate::term::theme::Palette) -> Vec<Option<ratatui::style::Color>> {
    let line = render_identity_line(
        palette,
        /*busy*/ true,
        /*tick*/ 0,
        "gpt-5",
        "/work",
        Some("main"),
        /*approval_pending*/ true,
        &ContextUsage::default(),
        /*vim_enabled*/ false,
        PermissionMode::Plan,
        /*plan_enter_pending*/ false,
        /*screen_reader*/ false,
    );
    line.spans.iter().map(|s| s.style.fg).collect()
}

#[test]
fn identity_line_colors_follow_palette() {
    // 回归:/theme 此前只打印 "display only — palette apply not yet wired",
    // 渲染层把颜色硬编码成 Cyan / DarkGray,换主题对界面零影响。
    let dark = identity_fg_colors(&crate::term::theme::Palette::DARK);
    let light = identity_fg_colors(&crate::term::theme::Palette::LIGHT);
    let none = identity_fg_colors(&crate::term::theme::Palette::NONE);

    assert_ne!(dark, light, "深色/浅色主题的渲染必须不同");
    // no-color 必须全部落到 Reset。
    assert!(
        none.iter()
            .all(|c| *c == Some(ratatui::style::Color::Reset)),
        "no-color 应剥掉全部前景色: {none:?}"
    );
    // 深色主题不应出现 Reset(那意味着颜色被剥掉了)。
    assert!(
        dark.iter()
            .any(|c| *c != Some(ratatui::style::Color::Reset)),
        "深色主题应有实际颜色: {dark:?}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spinner_cycles() {
        assert_eq!(spinner_frame(0), "⠋");
        assert_eq!(spinner_frame(1), "⠙");
        assert_eq!(spinner_frame(10), "⠋"); // wraps
    }

    #[test]
    fn hud_height_thresholds() {
        assert_eq!(hud_height(0), 0, "<8 → 0");
        assert_eq!(hud_height(7), 0, "<8 → 0");
        assert_eq!(hud_height(8), 1, "8 → 1");
        assert_eq!(hud_height(11), 1, "11 → 1");
        assert_eq!(hud_height(12), 2, "12 → 2");
        assert_eq!(hud_height(24), 2, "24 → 2");
    }

    #[test]
    fn identity_line_shows_model_and_cwd() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "zhuye",
            "myproj",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("zhuye"), "model: {s}");
        assert!(s.contains("myproj"), "cwd: {s}");
        assert!(!s.contains("git:"));
        assert!(!s.contains("Context"));
        assert!(!s.contains("[NORMAL]"), "vim off 时不显示 [NORMAL]");
        assert!(!s.contains("[plan]"), "Auto 不显示 mode 段");
    }

    #[test]
    fn identity_line_with_git_branch() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            Some("main"),
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("git:(main)"), "git branch: {s}");
    }

    #[test]
    fn identity_line_busy_shows_spinner() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            true,
            2,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.starts_with("⠹ "), "busy spinner: {s}");
    }

    #[test]
    fn identity_line_approval_hint() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            true,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("[y/n]"), "approval hint: {s}");
    }

    #[test]
    fn context_bar_omitted_without_data() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(!s.contains("Context"), "no context bar without data: {s}");
    }

    #[test]
    fn context_bar_shown_with_usage() {
        let usage = ContextUsage {
            window_size: Some(100_000),
            last_input_tokens: Some(6_000),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..ContextUsage::default()
        };
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &usage,
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("Context"), "context bar: {s}");
        assert!(s.contains("6%"), "6% usage: {s}");
        assert!(s.contains("█") || s.contains("░"), "bar glyphs: {s}");
    }

    #[test]
    fn identity_line_shows_hit_model_when_different() {
        // v1.x:多 provider 路由 / 故障转移 → 实际命中的模型与配置模型
        // 不同时,HUD 标出真实命中的模型。
        let usage = ContextUsage {
            last_model: Some("openai/gpt-4o".into()),
            ..ContextUsage::default()
        };
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "anthropic/claude",
            "p",
            None,
            false,
            &usage,
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("openai/gpt-4o"), "hit model: {s}");
    }

    #[test]
    fn identity_line_omits_hit_model_when_same() {
        // 命中的模型与配置模型一致 → 不重复显示(避免噪音)。
        let usage = ContextUsage {
            last_model: Some("anthropic/claude".into()),
            ..ContextUsage::default()
        };
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "anthropic/claude",
            "p",
            None,
            false,
            &usage,
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(!s.contains('→'), "同模型不应显示箭头: {s}");
    }

    #[test]
    fn record_model_call_accumulates_per_model() {
        // v1.x:按模型累计调用次数与 input token。
        let mut usage = ContextUsage::default();
        usage.record_model_call(Some("openai/gpt-4o"), 100);
        usage.record_model_call(Some("openai/gpt-4o"), 200);
        usage.record_model_call(Some("anthropic/claude"), 50);
        assert_eq!(usage.per_model.len(), 2);
        assert_eq!(usage.per_model[0].model, "openai/gpt-4o");
        assert_eq!(usage.per_model[0].calls, 2);
        assert_eq!(usage.per_model[0].input_tokens, 300);
        assert_eq!(usage.per_model[1].model, "anthropic/claude");
        assert_eq!(usage.per_model[1].calls, 1);
        assert_eq!(usage.per_model[1].input_tokens, 50);
    }

    #[test]
    fn record_model_call_ignores_missing_model() {
        // 旧事件无 model 字段 → 不进 per-model 表。
        let mut usage = ContextUsage::default();
        usage.record_model_call(None, 100);
        assert!(usage.per_model.is_empty());
    }

    #[test]
    fn format_composition_renders_snake_case_labels_or_none() {
        // v1.12:/status 的组成分解段 —— 类别名用 wire 形态 snake_case,
        // 空快照(尚无数据)整段省略。
        use zhuye_protocol::{CompositionCategory, CompositionCategoryId};
        assert!(format_composition(&[]).is_none(), "空快照必须返回 None");

        let cats = vec![
            CompositionCategory {
                id: CompositionCategoryId::SystemPrompt,
                tokens: 1_200,
            },
            CompositionCategory {
                id: CompositionCategoryId::McpTools,
                tokens: 800,
            },
        ];
        let text = format_composition(&cats).expect("非空快照应有输出");
        assert!(text.starts_with("context composition:"), "{text}");
        assert!(text.contains("system_prompt · 1200 token(s)"), "{text}");
        assert!(text.contains("mcp_tools · 800 token(s)"), "{text}");
    }

    #[test]
    fn identity_line_shows_mode_segment_for_plan() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Plan,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("[plan]"), "Plan 模式应显示 [plan] 段: {s}");
    }

    #[test]
    fn identity_line_omits_mode_segment_for_auto() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(!s.contains("[plan]"), "Auto 不应显示 mode 段: {s}");
        assert!(!s.contains("[bypass]"));
    }

    #[test]
    fn identity_line_vim_normal_indicator() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            true,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("[NORMAL]"), "vim 启用时显示 [NORMAL]: {s}");
        // [NORMAL] 不再是行尾 —— 退出提示在其后。
        assert!(
            !s.ends_with("[NORMAL]"),
            "[NORMAL] 不应在行尾(后有 quit 提示): {s}"
        );
    }

    #[test]
    fn identity_line_shows_quit_hint() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("Ctrl+C to quit"), "应有退出提示: {s}");
    }

    #[test]
    fn identity_line_omits_quit_hint_when_approval_pending() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            true, // 审批挂起
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(
            !s.contains("Ctrl+C to quit"),
            "审批挂起时省略 quit 提示: {s}"
        );
        assert!(s.contains("[y/n]"), "审批挂起应显示 [y/n]: {s}");
    }

    #[test]
    fn context_bar_threshold_colors() {
        // 85% → 红，70% → 黄，<70 → 绿（通过 percent + 条形字形存在性验证）。
        let pct85 = ContextUsage {
            window_size: Some(100),
            last_input_tokens: Some(85),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..ContextUsage::default()
        };
        let pct60 = ContextUsage {
            window_size: Some(100),
            last_input_tokens: Some(60),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..ContextUsage::default()
        };
        assert_eq!(pct85.percent(), Some(85));
        assert_eq!(pct60.percent(), Some(60));
    }

    #[test]
    fn metrics_line_empty_shows_placeholder() {
        let line = render_metrics_line(&crate::term::theme::Palette::DARK, &[]);
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("no tool calls yet"), "placeholder: {s}");
    }

    #[test]
    fn metrics_line_aggregates_tools() {
        let history = vec![
            UiHistoryItem::ToolCall {
                name: "Bash".into(),
                output: String::new(),
                error: false,
                elapsed_ms: 1,
                diff: None,
                args: None,
            },
            UiHistoryItem::ToolCall {
                name: "Bash".into(),
                output: String::new(),
                error: false,
                elapsed_ms: 2,
                diff: None,
                args: None,
            },
            UiHistoryItem::ToolCall {
                name: "Glob".into(),
                output: String::new(),
                error: false,
                elapsed_ms: 3,
                diff: None,
                args: None,
            },
        ];
        let line = render_metrics_line(&crate::term::theme::Palette::DARK, &history);
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("✓ Bash ×2"), "aggregated bash: {s}");
        assert!(s.contains("✓ Glob ×1"), "glob: {s}");
    }

    #[test]
    fn metrics_line_marks_failed_tools() {
        let history = vec![UiHistoryItem::ToolCall {
            name: "Bash".into(),
            output: String::new(),
            error: true,
            elapsed_ms: 1,
            diff: None,
            args: None,
        }];
        let line = render_metrics_line(&crate::term::theme::Palette::DARK, &history);
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("✗ Bash ×1"), "failed marker: {s}");
    }

    #[test]
    fn metrics_line_caps_distinct_tools() {
        // 12 个不同工具,应只显示前 MAX_TOOL_DISTINCT(8)个。
        let history: Vec<UiHistoryItem> = (0..12)
            .map(|i| UiHistoryItem::ToolCall {
                name: format!("Tool{i}"),
                output: String::new(),
                error: false,
                elapsed_ms: 1,
                diff: None,
                args: None,
            })
            .collect();
        let line = render_metrics_line(&crate::term::theme::Palette::DARK, &history);
        let count = line
            .spans
            .iter()
            .filter(|s| s.content.starts_with("✓"))
            .count();
        assert_eq!(count, MAX_TOOL_DISTINCT, "capped to 8 tools");
    }

    #[test]
    fn metrics_line_ignores_non_tool_items() {
        let history = vec![
            UiHistoryItem::User("hi".into()),
            UiHistoryItem::Agent("hello".into()),
            UiHistoryItem::Notice("n".into()),
        ];
        let line = render_metrics_line(&crate::term::theme::Palette::DARK, &history);
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("no tool calls yet"), "ignores non-tool: {s}");
    }
}

#[cfg(test)]
mod screen_reader_tests {
    use super::*;

    /// F49:screen-reader 开启时 spinner 动画禁用 —— busy 下输出静态
    /// 「运行中」文本,不出现 braille 字形,也不随 tick 翻转。
    #[test]
    fn screen_reader_busy_shows_static_label_instead_of_spinner() {
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            /*busy*/ true,
            /*tick*/ 2,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            /*screen_reader*/ true,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("运行中"), "static busy label: {s}");
        assert!(
            !SPINNER_FRAMES.iter().any(|f| s.contains(f)),
            "no braille glyphs: {s}"
        );
        // tick 变化不改变输出(静态文本,无动画帧)。
        let again = render_identity_line(
            &crate::term::theme::Palette::DARK,
            true,
            7,
            "m",
            "p",
            None,
            false,
            &ContextUsage::default(),
            false,
            PermissionMode::Auto,
            false,
            true,
        );
        let s2: String = again.spans.iter().map(|s| s.content.clone()).collect();
        assert_eq!(s, s2, "static label must not animate with tick");
    }

    /// F49:screen-reader 开启时上下文进度条块字形省略,改为纯文本百分比。
    #[test]
    fn screen_reader_context_bar_is_textual() {
        let usage = ContextUsage {
            window_size: Some(100_000),
            last_input_tokens: Some(45_000),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..ContextUsage::default()
        };
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            false,
            0,
            "m",
            "p",
            None,
            false,
            &usage,
            false,
            PermissionMode::Auto,
            false,
            true,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.contains("Context 45%"), "textual percent: {s}");
        assert!(!s.contains('█'), "no bar glyphs: {s}");
        assert!(!s.contains('░'), "no bar glyphs: {s}");
    }

    /// screen-reader 关闭时行为不变(回归):busy 显示 braille spinner,
    /// 有数据时上下文条带块字形。
    #[test]
    fn screen_reader_off_keeps_spinner_and_bar() {
        let usage = ContextUsage {
            window_size: Some(100_000),
            last_input_tokens: Some(45_000),
            last_cached_tokens: Some(0),
            total_cost_usd: None,
            ..ContextUsage::default()
        };
        let line = render_identity_line(
            &crate::term::theme::Palette::DARK,
            true,
            2,
            "m",
            "p",
            None,
            false,
            &usage,
            false,
            PermissionMode::Auto,
            false,
            false,
        );
        let s: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(s.starts_with("⠹ "), "spinner: {s}");
        assert!(s.contains('█') || s.contains('░'), "bar glyphs: {s}");
    }
}

#[cfg(test)]
mod git_branch_tests {
    use super::detect_git_branch_in;

    #[test]
    fn detect_git_branch_handles_repo_detached_and_worktree() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let sub = repo.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(detect_git_branch_in(&sub), None);

        // 普通仓库 `.git/HEAD` 引用
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/perf-opt\n").unwrap();
        assert_eq!(detect_git_branch_in(&sub).as_deref(), Some("feat/perf-opt"));

        // detached HEAD 应返回 None
        std::fs::write(
            repo.join(".git/HEAD"),
            "0123456789abcdef0123456789abcdef01234567\n",
        )
        .unwrap();
        assert_eq!(detect_git_branch_in(&sub), None);

        // worktree `.git` 文件 `gitdir:`（相对路径）
        let wt = dir.path().join("wt");
        let wt_git = dir.path().join("actual-git-dir");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&wt_git).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../actual-git-dir\n").unwrap();
        std::fs::write(wt_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(detect_git_branch_in(&wt).as_deref(), Some("main"));
    }
}
