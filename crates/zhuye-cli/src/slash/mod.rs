//! Slash 命令单一事实源领域模块（零依赖 `tui_core` / `tui` / `history_render`）。

pub mod parser;
pub mod registry;

pub use parser::{
    EffortArg, GoalArg, LoopArg, ModeArg, ParsedSlashCommand, ParsedSlashDetail, PromptSlashAction,
    RawArg, ReasoningEffort, SlashParseResult, SplitArg, build_parsed_command, help_lines,
    parse_permission_mode, parse_registered_slash, parse_slash, parse_slash_with_flags,
};
pub use registry::{
    ArgMode, CommandStatus, FeatureGate, RegistryCommandDump, RegistryFilterFlags, SLASH_REGISTRY,
    SlashCommandId, Visibility, dump_command_specs, find_resolvable_spec, find_spec,
    is_goal_easter_egg, spec_of,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn registry_has_no_duplicate_names_or_aliases() {
        let mut seen_ids = HashSet::new();
        let mut seen_names = HashSet::new();
        for spec in SLASH_REGISTRY {
            assert!(seen_ids.insert(spec.id), "重复 id: {:?}", spec.id);
            assert!(seen_names.insert(spec.name), "重复命令名: {}", spec.name);
            for alias in spec.aliases {
                assert!(seen_names.insert(*alias), "重复别名: {alias}");
            }
        }
        assert!(
            seen_names.len() >= 87,
            "命令字面量总数异常: {}",
            seen_names.len()
        );
    }

    #[test]
    fn leading_space_never_parses_as_command_q2b() {
        for input in [" /clear", "\t/help", "  /RETRY  ", " /not-a-real-command"] {
            assert!(
                matches!(parse_slash(input), SlashParseResult::NotCommand(_)),
                "Q2b: 行首空白必须当作普通文本: {input:?}"
            );
        }
    }

    #[test]
    fn case_insensitive_and_trailing_space_parse() {
        match parse_slash("/VIM  ") {
            SlashParseResult::Command(c) => assert_eq!(c.id, SlashCommandId::Vim),
            other => panic!("/VIM 应大小写不敏感, 实为 {other:?}"),
        }
        match parse_registered_slash("/RETRY  ") {
            Some(c) => assert_eq!(c.id, SlashCommandId::Retry),
            None => panic!("/RETRY 应可按注册表解析"),
        }
        assert!(matches!(
            parse_slash("/a/b"),
            SlashParseResult::NotCommand(ref s) if s == "/a/b"
        ));
    }

    #[test]
    fn goal_easter_egg_resolves_to_goal() {
        match parse_slash("/gooooooal refactor") {
            SlashParseResult::Command(c) => {
                assert_eq!(c.id, SlashCommandId::Goal);
                assert!(matches!(
                    c.detail,
                    ParsedSlashDetail::Goal(GoalArg::Enter { ref goal, .. }) if goal == "refactor"
                ));
            }
            other => panic!("gooooooal 应命中 Goal: {other:?}"),
        }
    }

    #[test]
    fn split_args_parse() {
        assert!(matches!(
            parse_slash("/split").unwrap_cmd().detail,
            ParsedSlashDetail::Split(SplitArg::Open)
        ));
        assert!(matches!(
            parse_slash("/split on").unwrap_cmd().detail,
            ParsedSlashDetail::Split(SplitArg::Open)
        ));
        assert!(matches!(
            parse_slash("/SPLIT OFF").unwrap_cmd().detail,
            ParsedSlashDetail::Split(SplitArg::Close)
        ));
        assert!(matches!(
            parse_slash("/split bogus").unwrap_cmd().detail,
            ParsedSlashDetail::Split(SplitArg::InvalidArg(ref s)) if s == "bogus"
        ));
    }

    #[test]
    fn prompt_actions_and_protocol_mapping() {
        assert!(matches!(
            parse_slash("/prompt").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::Picker)
        ));
        assert!(matches!(
            parse_slash("/PROMPT LIST").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::List)
        ));
        assert!(matches!(
            parse_slash("/prompt reload").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::Switch { layer: None })
        ));
        assert!(matches!(
            parse_slash("/prompt rescan").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::Switch { layer: None })
        ));
        assert!(matches!(
            parse_slash("/prompt claude").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::Switch { layer: Some(ref l) }) if l == "claude"
        ));
        assert!(matches!(
            parse_slash("/prompt use claude").unwrap_cmd().detail,
            ParsedSlashDetail::Prompt(PromptSlashAction::Select {
                selection: Some(zhuye_protocol::PromptSelection::Manual { ref profile })
            }) if profile == "claude"
        ));
        assert!(matches!(
            parse_slash("/prompts"),
            SlashParseResult::Unknown { .. }
        ));
        assert!(matches!(
            PromptSlashAction::List.into_protocol(),
            zhuye_protocol::PromptAction::List
        ));
    }

    #[test]
    fn effort_five_levels_and_errors() {
        assert!(matches!(
            parse_slash("/effort low").unwrap_cmd().detail,
            ParsedSlashDetail::Effort(EffortArg::Set(ReasoningEffort::Low))
        ));
        assert!(matches!(
            parse_slash("/effort").unwrap_cmd().detail,
            ParsedSlashDetail::Effort(EffortArg::Missing)
        ));
        assert!(matches!(
            parse_slash("/effort ultra").unwrap_cmd().detail,
            ParsedSlashDetail::Effort(EffortArg::Unknown(_))
        ));
        assert_eq!(
            ReasoningEffort::parse("xhigh").unwrap().to_mirror(),
            zhuye_protocol::item::ReasoningEffortMirror::XHigh
        );
        assert_eq!(
            ReasoningEffort::parse("max").unwrap().to_mirror(),
            zhuye_protocol::item::ReasoningEffortMirror::Max
        );
    }

    #[test]
    fn mode_goal_loop_raw_and_model_parse() {
        use zhuye_protocol::PermissionMode;
        assert!(matches!(
            parse_slash("/mode").unwrap_cmd().detail,
            ParsedSlashDetail::Mode(ModeArg::Cycle)
        ));
        assert!(matches!(
            parse_slash("/mode cycle").unwrap_cmd().detail,
            ParsedSlashDetail::Mode(ModeArg::Cycle)
        ));
        assert!(matches!(
            parse_slash("/mode plan").unwrap_cmd().detail,
            ParsedSlashDetail::Mode(ModeArg::Set(PermissionMode::Plan))
        ));
        assert!(matches!(
            parse_slash("/mode accept-edits").unwrap_cmd().detail,
            ParsedSlashDetail::Mode(ModeArg::Set(PermissionMode::AcceptEdits))
        ));
        assert!(matches!(
            parse_slash("/mode wat").unwrap_cmd().detail,
            ParsedSlashDetail::Mode(ModeArg::Unknown(_))
        ));
        assert!(matches!(
            parse_slash("/goal").unwrap_cmd().detail,
            ParsedSlashDetail::Goal(GoalArg::Show)
        ));
        assert!(matches!(
            parse_slash("/goal CLEAR").unwrap_cmd().detail,
            ParsedSlashDetail::Goal(GoalArg::Clear)
        ));
        assert!(matches!(
            parse_slash("/goal ship it --verify cargo test --budget 50000").unwrap_cmd().detail,
            ParsedSlashDetail::Goal(GoalArg::Enter {
                ref goal,
                verify_command: Some(ref v),
                token_budget: Some(50000),
            }) if goal == "ship it" && v == "cargo test"
        ));
        assert!(matches!(
            parse_slash("/goal --verify cargo test").unwrap_cmd().detail,
            ParsedSlashDetail::Goal(GoalArg::InvalidUsage)
        ));
        assert!(matches!(
            parse_slash("/loop 5 reply with PONG").unwrap_cmd().detail,
            ParsedSlashDetail::Loop(LoopArg::Schedule { interval_secs: 5, ref command })
                if command == "reply with PONG"
        ));
        assert!(matches!(
            parse_slash("/loop stop").unwrap_cmd().detail,
            ParsedSlashDetail::Loop(LoopArg::Stop)
        ));
        assert!(matches!(
            parse_slash("/loop 0 /x").unwrap_cmd().detail,
            ParsedSlashDetail::Loop(LoopArg::Stop)
        ));
        assert!(matches!(
            parse_slash("/loop abc /status").unwrap_cmd().detail,
            ParsedSlashDetail::Loop(LoopArg::InvalidInterval(_))
        ));
        assert!(matches!(
            parse_slash("/raw on").unwrap_cmd().detail,
            ParsedSlashDetail::Raw(RawArg::Set(true))
        ));
        assert!(matches!(
            parse_slash("/raw bogus").unwrap_cmd().detail,
            ParsedSlashDetail::Raw(RawArg::InvalidUsage)
        ));
        let m = parse_slash("/model gpt-4o").unwrap_cmd();
        assert_eq!(m.id, SlashCommandId::Model);
        assert_eq!(m.raw_args.as_deref(), Some("gpt-4o"));
    }

    #[test]
    fn help_lines_covers_tier4_commands() {
        let text: String = help_lines()
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.clone())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for cmd in &[
            "/effort",
            "/goal",
            "/review",
            "/init",
            "/new",
            "/archive",
            "/delete",
            "/resume",
            "/fork",
            "/rename",
            "/mention",
            "/copy",
            "/raw",
            "/think",
            "/theme",
            "/personality",
            "/version",
            "/doctor",
            "/history",
            "/files",
            "/branch",
            "/skills",
            "/ide",
            "Ctrl+O",
            "Ctrl+G",
            "Ctrl+L",
            "Ctrl+Shift+D",
        ] {
            assert!(text.contains(cmd), "/help 应包含 '{cmd}', 实际:\n{text}");
        }
    }

    trait UnwrapCmd {
        fn unwrap_cmd(self) -> ParsedSlashCommand;
    }

    impl UnwrapCmd for SlashParseResult {
        fn unwrap_cmd(self) -> ParsedSlashCommand {
            match self {
                Self::Command(c) => c,
                other => panic!("expected Command, got {other:?}"),
            }
        }
    }
}
