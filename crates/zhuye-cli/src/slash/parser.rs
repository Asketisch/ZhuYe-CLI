//! Slash 命令纯解析器与动态帮助行生成。
//!
//! 本模块不依赖 `tui_core` / `tui` / `history_render`：
//! - 严格遵循 Q2b：行首存在空白字符（如 `" /clear"`）一律视作普通用户输入，不做命令拦截；
//! - 单一解析逻辑供 composer 提交入口与测试共享，消除旧版双通道与多份重复解析分支；
//! - `/help` 行表直接由 `SLASH_REGISTRY` 动态渲染。

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use super::registry::{
    RegistryFilterFlags, SLASH_REGISTRY, SlashCommandId, find_resolvable_spec, find_spec, spec_of,
};

/// `/prompt` 子命令动作（映射到 `zhuye_protocol::PromptAction`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptSlashAction {
    Picker,
    List,
    Switch {
        layer: Option<String>,
    },
    Select {
        selection: Option<zhuye_protocol::PromptSelection>,
    },
    SaveDefault {
        selection: zhuye_protocol::PromptSelection,
    },
}

impl PromptSlashAction {
    /// 映射到协议 `PromptAction`（构造 `Op::PromptCommand` 时消费）。
    pub fn into_protocol(self) -> zhuye_protocol::PromptAction {
        match self {
            Self::Picker | Self::List => zhuye_protocol::PromptAction::List,
            Self::Switch { layer } => zhuye_protocol::PromptAction::Switch { layer },
            Self::Select { selection } => zhuye_protocol::PromptAction::Select { selection },
            Self::SaveDefault { selection } => {
                zhuye_protocol::PromptAction::SaveDefault { selection }
            }
        }
    }
}

/// 推理深度档位（映射到 `Op::SetEffort::effort`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningEffort {
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl ReasoningEffort {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }

    /// 解析 `/effort <name>`，未知值返回 `None`。
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::XHigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    /// 映射到协议枚举 `ReasoningEffortMirror`。
    pub fn to_mirror(self) -> zhuye_protocol::item::ReasoningEffortMirror {
        use zhuye_protocol::item::ReasoningEffortMirror as M;
        match self {
            Self::Low => M::Low,
            Self::Medium => M::Medium,
            Self::High => M::High,
            Self::XHigh => M::XHigh,
            Self::Max => M::Max,
        }
    }
}

/// 结构化解析后的 slash 命令调用载荷。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSlashDetail {
    /// 无需额外结构化参数的命令（裸命令或保留原文 `raw_args`）。
    Simple,
    /// `/mode` 参数。
    Mode(ModeArg),
    /// `/effort` 参数。
    Effort(EffortArg),
    /// `/goal` 参数。
    Goal(GoalArg),
    /// `/loop` 参数。
    Loop(LoopArg),
    /// `/raw` 参数。
    Raw(RawArg),
    /// `/split` 参数。
    Split(SplitArg),
    /// `/prompt` 参数。
    Prompt(PromptSlashAction),
    /// `/history` 或 `/copy` 中的可选数字参数。
    OptionalCount(Option<usize>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModeArg {
    Cycle,
    Set(zhuye_protocol::PermissionMode),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EffortArg {
    Missing,
    Set(ReasoningEffort),
    Unknown(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoalArg {
    Show,
    Clear,
    Enter {
        goal: String,
        verify_command: Option<String>,
        token_budget: Option<u64>,
    },
    InvalidUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoopArg {
    MissingUsage,
    Stop,
    Schedule { interval_secs: u64, command: String },
    InvalidInterval(String),
    MissingCommand,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RawArg {
    Toggle,
    Set(bool),
    InvalidUsage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SplitArg {
    Open,
    Close,
    InvalidArg(String),
}

/// 一条已识别的 slash 命令及其解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSlashCommand {
    pub id: SlashCommandId,
    pub invoked_name: String,
    pub raw_args: Option<String>,
    pub detail: ParsedSlashDetail,
}

/// 字符串入口的完整解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashParseResult {
    /// 已识别且在当前运行期可用的命令。
    Command(ParsedSlashCommand),
    /// 非斜杠命令（包含行首空格 `" /..."`、不含 `/` 前缀、或命令名含 `/` 如 `/a/b`）。
    NotCommand(String),
    /// 形式上是 `/name` 但未在当前环境下启用或未知。
    Unknown { name: String, raw: String },
}

/// 按默认稳定 TUI 门控规则解析整行用户输入。
///
/// 严格遵循 Q2b：不对行首做 `.trim()` —— 若以空白字符开头（例如 `" /clear"`），
/// 直接返回 `SlashParseResult::NotCommand`，当作普通文本提交。
pub fn parse_slash(input: &str) -> SlashParseResult {
    parse_slash_with_flags(input, RegistryFilterFlags::stable_tui_defaults())
}

/// 按显式特征标志解析整行用户输入。
pub fn parse_slash_with_flags(input: &str, flags: RegistryFilterFlags) -> SlashParseResult {
    if !input.starts_with('/') {
        return SlashParseResult::NotCommand(input.to_string());
    }
    let after_slash = &input[1..];
    let mut name_end = after_slash.len();
    for (idx, ch) in after_slash.char_indices() {
        if ch.is_whitespace() {
            name_end = idx;
            break;
        }
    }
    let name = &after_slash[..name_end];
    if name.is_empty() || name.contains('/') {
        return SlashParseResult::NotCommand(input.to_string());
    }
    let rest = after_slash[name_end..].trim();
    let Some(spec) = find_resolvable_spec(name, flags) else {
        return SlashParseResult::Unknown {
            name: name.to_string(),
            raw: input.to_string(),
        };
    };
    let raw_args = (!rest.is_empty()).then(|| rest.to_string());
    SlashParseResult::Command(build_parsed_command(spec.id, name, raw_args))
}

/// 忽略运行期可见性，按注册表解析（仅用于测试或已筛选完毕的命令构造）。
pub fn parse_registered_slash(input: &str) -> Option<ParsedSlashCommand> {
    if !input.starts_with('/') {
        return None;
    }
    let after_slash = &input[1..];
    let mut name_end = after_slash.len();
    for (idx, ch) in after_slash.char_indices() {
        if ch.is_whitespace() {
            name_end = idx;
            break;
        }
    }
    let name = &after_slash[..name_end];
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let spec = find_spec(name)?;
    let rest = after_slash[name_end..].trim();
    let raw_args = (!rest.is_empty()).then(|| rest.to_string());
    Some(build_parsed_command(spec.id, name, raw_args))
}

/// 根据已解析出的命令标识与可选参数构造规范化 `ParsedSlashCommand`。
pub fn build_parsed_command(
    id: SlashCommandId,
    invoked_name: impl Into<String>,
    raw_args: Option<String>,
) -> ParsedSlashCommand {
    let args_clean = raw_args
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let detail = parse_detail(id, args_clean.as_deref());
    let name_str = {
        let s = invoked_name.into();
        if s.is_empty() {
            spec_of(id).name.to_string()
        } else {
            s
        }
    };
    ParsedSlashCommand {
        id,
        invoked_name: name_str,
        raw_args: args_clean,
        detail,
    }
}

fn parse_detail(id: SlashCommandId, args: Option<&str>) -> ParsedSlashDetail {
    let trimmed = args.unwrap_or("").trim();
    match id {
        SlashCommandId::Mode => {
            let arg = trimmed
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if arg.is_empty() || arg == "cycle" {
                ParsedSlashDetail::Mode(ModeArg::Cycle)
            } else if let Some(mode) = parse_permission_mode(&arg) {
                ParsedSlashDetail::Mode(ModeArg::Set(mode))
            } else {
                ParsedSlashDetail::Mode(ModeArg::Unknown(arg))
            }
        }
        SlashCommandId::Effort => {
            let arg = trimmed
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            if arg.is_empty() {
                ParsedSlashDetail::Effort(EffortArg::Missing)
            } else if let Some(effort) = ReasoningEffort::parse(&arg) {
                ParsedSlashDetail::Effort(EffortArg::Set(effort))
            } else {
                ParsedSlashDetail::Effort(EffortArg::Unknown(arg))
            }
        }
        SlashCommandId::Goal => {
            if trimmed.is_empty() {
                ParsedSlashDetail::Goal(GoalArg::Show)
            } else if trimmed.eq_ignore_ascii_case("clear") {
                ParsedSlashDetail::Goal(GoalArg::Clear)
            } else if let Some(cmd) = parse_goal_command(trimmed) {
                ParsedSlashDetail::Goal(GoalArg::Enter {
                    goal: cmd.objective,
                    verify_command: cmd.verify_command,
                    token_budget: cmd.token_budget,
                })
            } else {
                ParsedSlashDetail::Goal(GoalArg::InvalidUsage)
            }
        }
        SlashCommandId::Loop => {
            if trimmed.is_empty() {
                return ParsedSlashDetail::Loop(LoopArg::MissingUsage);
            }
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            let first = parts.next().unwrap_or("").trim();
            let rest_after = parts.next().unwrap_or("").trim();
            if first.eq_ignore_ascii_case("stop") || first == "0" {
                ParsedSlashDetail::Loop(LoopArg::Stop)
            } else {
                match first.parse::<u64>() {
                    Ok(secs) if secs >= 1 => {
                        if rest_after.is_empty() {
                            ParsedSlashDetail::Loop(LoopArg::MissingCommand)
                        } else {
                            ParsedSlashDetail::Loop(LoopArg::Schedule {
                                interval_secs: secs,
                                command: rest_after.to_string(),
                            })
                        }
                    }
                    _ => ParsedSlashDetail::Loop(LoopArg::InvalidInterval(first.to_string())),
                }
            }
        }
        SlashCommandId::Raw => {
            let arg = trimmed
                .split_whitespace()
                .next()
                .map(str::to_ascii_lowercase);
            match arg.as_deref() {
                Some("on" | "enable" | "true") => ParsedSlashDetail::Raw(RawArg::Set(true)),
                Some("off" | "disable" | "false") => ParsedSlashDetail::Raw(RawArg::Set(false)),
                None => ParsedSlashDetail::Raw(RawArg::Toggle),
                Some(_) => ParsedSlashDetail::Raw(RawArg::InvalidUsage),
            }
        }
        SlashCommandId::Split => {
            let arg = trimmed
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            match arg.as_str() {
                "" | "on" => ParsedSlashDetail::Split(SplitArg::Open),
                "off" => ParsedSlashDetail::Split(SplitArg::Close),
                other => ParsedSlashDetail::Split(SplitArg::InvalidArg(other.to_string())),
            }
        }
        SlashCommandId::Prompt => {
            let mut parts = trimmed.split_whitespace();
            let first = parts.next().unwrap_or("");
            let action = match first.to_ascii_lowercase().as_str() {
                "" => PromptSlashAction::Picker,
                "list" => PromptSlashAction::List,
                "reload" | "rescan" => PromptSlashAction::Switch { layer: None },
                "default" => PromptSlashAction::Select {
                    selection: Some(zhuye_protocol::PromptSelection::Default),
                },
                "auto" => PromptSlashAction::Select {
                    selection: Some(zhuye_protocol::PromptSelection::Auto),
                },
                "follow" => PromptSlashAction::Select { selection: None },
                "use" => PromptSlashAction::Select {
                    selection: Some(zhuye_protocol::PromptSelection::Manual {
                        profile: parts.next().unwrap_or_default().into(),
                    }),
                },
                "save" => {
                    let value = parts.next().unwrap_or_default();
                    let selection = match value {
                        "default" => zhuye_protocol::PromptSelection::Default,
                        "auto" => zhuye_protocol::PromptSelection::Auto,
                        profile => zhuye_protocol::PromptSelection::Manual {
                            profile: profile.into(),
                        },
                    };
                    PromptSlashAction::SaveDefault { selection }
                }
                _ => PromptSlashAction::Switch {
                    layer: Some(first.to_string()),
                },
            };
            ParsedSlashDetail::Prompt(action)
        }
        SlashCommandId::Copy | SlashCommandId::History => {
            let n = trimmed
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<usize>().ok());
            ParsedSlashDetail::OptionalCount(n)
        }
        _ => ParsedSlashDetail::Simple,
    }
}

/// 解析 `/mode <name>` 的名称到 `PermissionMode`。
pub fn parse_permission_mode(name: &str) -> Option<zhuye_protocol::PermissionMode> {
    use zhuye_protocol::PermissionMode as P;
    match name.trim().to_ascii_lowercase().as_str() {
        "auto" => Some(P::Auto),
        "prompt" => Some(P::Prompt),
        "deny" => Some(P::Deny),
        "plan" => Some(P::Plan),
        "accept_edits" | "accept-edits" | "accept" | "auto_edits" | "yes" => Some(P::AcceptEdits),
        "bubble" => Some(P::Bubble),
        "bypass" => Some(P::Bypass),
        _ => None,
    }
}

/// 由 `SLASH_REGISTRY` 动态生成 `/help` 内容行（零硬编码命令列表）。
pub fn help_lines() -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(Span::styled(
        "ZhuYe slash commands",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ))];
    for spec in SLASH_REGISTRY.iter().filter(|s| s.show_in_help) {
        let cmd_col = if spec.help_arg_hint.is_empty() {
            format!("/{}", spec.name)
        } else {
            format!("/{} {}", spec.name, spec.help_arg_hint)
        };
        let alias_note = if spec.aliases.is_empty() {
            String::new()
        } else {
            let joined = spec
                .aliases
                .iter()
                .map(|a| format!("/{a}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!(" ({joined})")
        };
        lines.push(Line::from(format!(
            "  {cmd_col:<14}{}{}",
            spec.description, alias_note
        )));
    }
    lines.push(Line::from(Span::styled(
        "Shortcuts",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )));
    for shortcut in [
        "  Ctrl+T        Transcript overlay (alt-screen pager)",
        "  Shift+Tab     Cycle permission mode",
        "  Ctrl+O        Copy last agent reply",
        "  Ctrl+G        Open external editor",
        "  Ctrl+L        Force redraw",
        "  Ctrl+Shift+D  Open diff overlay",
        "  Ctrl+C        Exit",
        "  Enter         Submit  ·  Shift+Enter newline",
    ] {
        lines.push(Line::from(shortcut));
    }
    lines
}

/// `/goal <objective>` 的解析结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoalCommand {
    /// 目标文本（去掉选项后的剩余部分）。
    pub objective: String,
    /// 命令式校验命令（`--verify <cmd>`）—— 跑通才算达成目标。
    pub verify_command: Option<String>,
    /// token 预算上限（`--budget <n>`）。
    pub token_budget: Option<u64>,
}

/// 解析 `/goal <objective> [--verify <cmd>] [--budget <n>]`。
///
/// 返回 `None` = 没有目标文本（调用方应给用法提示）。
///
/// 选项语法刻意做成最小集：
/// - `--verify <cmd>` —— 校验命令（可含空格，取到下一个 `--` 之前的内容）；
/// - `--budget <n>` —— token 预算（纯数字）。
///
/// 未知选项 → 忽略（当普通文本并入目标），不报错。
pub fn parse_goal_command(input: &str) -> Option<GoalCommand> {
    let mut objective = String::new();
    let mut verify_command: Option<String> = None;
    let mut token_budget: Option<u64> = None;
    let mut rest = input.trim();
    while !rest.is_empty() {
        if let Some(tail) = rest.strip_prefix("--verify") {
            let tail = tail.trim_start();
            // `--verify=cmd` 与 `--verify cmd` 两种写法都认。
            let (cmd, remainder) = if let Some(cmd) = tail.strip_prefix('=') {
                split_at_next_flag(cmd)
            } else {
                split_at_next_flag(tail)
            };
            // 切分点落在下一个 `--` 之前，尾部可能带空格，须 trim。
            let cmd = cmd.trim();
            if !cmd.is_empty() {
                verify_command = Some(cmd.to_string());
            }
            rest = remainder.trim_start();
            continue;
        }
        if let Some(tail) = rest.strip_prefix("--budget") {
            let tail = tail.trim_start();
            let (num, remainder) = if let Some(n) = tail.strip_prefix('=') {
                split_at_next_flag(n)
            } else {
                split_at_next_flag(tail)
            };
            if let Ok(n) = num.trim().parse::<u64>() {
                token_budget = Some(n);
            }
            rest = remainder.trim_start();
            continue;
        }
        if !objective.is_empty() {
            objective.push(' ');
        }
        let (word, remainder) = split_at_next_flag(rest);
        objective.push_str(word);
        rest = remainder.trim_start();
    }
    let objective = objective.trim().to_string();
    if objective.is_empty() {
        None
    } else {
        Some(GoalCommand {
            objective,
            verify_command,
            token_budget,
        })
    }
}

/// 在下一个 `--` 选项（或字符串末尾）之前切一段文本。
fn split_at_next_flag(s: &str) -> (&str, &str) {
    match s.find("--") {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

#[cfg(test)]
mod goal_parser_tests {
    use super::parse_goal_command;

    #[test]
    fn parse_plain_objective() {
        let c = parse_goal_command("refactor auth module").unwrap();
        assert_eq!(c.objective, "refactor auth module");
        assert!(c.verify_command.is_none());
        assert!(c.token_budget.is_none());
    }

    #[test]
    fn parse_verify_and_budget() {
        let c = parse_goal_command("ship it --verify cargo test --budget 50000").unwrap();
        assert_eq!(c.objective, "ship it");
        assert_eq!(c.verify_command.as_deref(), Some("cargo test"));
        assert_eq!(c.token_budget, Some(50000));
    }

    #[test]
    fn parse_equals_syntax() {
        let c = parse_goal_command("ship it --verify=cargo+test --budget=1000").unwrap();
        assert_eq!(c.objective, "ship it");
        assert_eq!(c.verify_command.as_deref(), Some("cargo+test"));
        assert_eq!(c.token_budget, Some(1000));
    }

    #[test]
    fn parse_rejects_empty_objective() {
        assert!(parse_goal_command("").is_none());
        assert!(parse_goal_command("   ").is_none());
        assert!(parse_goal_command("--verify cargo test").is_none());
    }

    #[test]
    fn parse_keeps_multiword_objective() {
        let c = parse_goal_command("make the build fast again").unwrap();
        assert_eq!(c.objective, "make the build fast again");
    }

    #[test]
    fn parse_invalid_budget_is_ignored() {
        let c = parse_goal_command("ship it --budget abc").unwrap();
        assert_eq!(c.objective, "ship it");
        assert!(c.token_budget.is_none());
    }
}
