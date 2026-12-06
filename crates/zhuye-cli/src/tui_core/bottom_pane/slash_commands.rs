//! 用于过滤和匹配内置及模型服务层级 slash 命令的共享辅助函数。
//!
//! composer 和命令弹窗统一由 `crate::slash::SLASH_REGISTRY` 获取命令元数据，
//! 确保弹窗、校验、前缀提示与实际分发保持单一事实源同步。

use crate::slash::{
    ArgMode, RegistryFilterFlags, SLASH_REGISTRY, SlashCommandId, find_resolvable_spec, find_spec,
    spec_of,
};
use crate::utils::fuzzy_match::fuzzy_match;

use crate::tui_core::slash_command::SlashCommand;
use crate::tui_core::slash_command::built_in_slash_commands;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ServiceTierCommand {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) description: String,
}

/// 插件 slash 命令弹窗条目(bootstrap 期从插件命令注册表快照)。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginCommandEntry {
    pub(crate) name: String,
    pub(crate) description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SlashCommandItem {
    Builtin(SlashCommand),
    /// 不在 `SlashCommand` 枚举里、但登记在 `SLASH_REGISTRY` 的内置命令（原 legacy 扩展命令）。
    Registry(SlashCommandId),
    ServiceTier(ServiceTierCommand),
    /// 插件命令(bootstrap 期快照)。派发走纯文本提交，
    /// 提交前由 `expand_plugin_submission` 展开为命令 md 正文。
    Plugin(PluginCommandEntry),
}

impl SlashCommandItem {
    pub(crate) fn command(&self) -> &str {
        match self {
            Self::Builtin(cmd) => cmd.command(),
            Self::Registry(id) => spec_of(*id).name,
            Self::ServiceTier(command) => &command.name,
            Self::Plugin(entry) => &entry.name,
        }
    }

    pub(crate) fn supports_inline_args(&self) -> bool {
        match self {
            Self::Builtin(cmd) => cmd.supports_inline_args(),
            Self::Registry(id) => spec_of(*id).arg_mode != ArgMode::NoArgs,
            Self::ServiceTier(_) => false,
            Self::Plugin(_) => false,
        }
    }

    pub(crate) fn available_in_side_conversation(&self) -> bool {
        match self {
            Self::Builtin(cmd) => cmd.available_in_side_conversation(),
            Self::Registry(id) => spec_of(*id).available_in_side,
            Self::ServiceTier(_) => false,
            Self::Plugin(_) => true,
        }
    }

    pub(crate) fn available_during_task(&self) -> bool {
        match self {
            Self::Builtin(cmd) => cmd.available_during_task(),
            Self::Registry(id) => spec_of(*id).available_during_task,
            Self::ServiceTier(_) => true,
            Self::Plugin(_) => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct BuiltinCommandFlags {
    pub(crate) collaboration_modes_enabled: bool,
    pub(crate) connectors_enabled: bool,
    pub(crate) plugins_command_enabled: bool,
    pub(crate) token_activity_command_enabled: bool,
    pub(crate) service_tier_commands_enabled: bool,
    pub(crate) goal_command_enabled: bool,
    pub(crate) personality_command_enabled: bool,
    pub(crate) allow_elevate_sandbox: bool,
    pub(crate) side_conversation_active: bool,
}

impl From<BuiltinCommandFlags> for RegistryFilterFlags {
    fn from(f: BuiltinCommandFlags) -> Self {
        Self {
            collaboration_modes_enabled: f.collaboration_modes_enabled,
            connectors_enabled: f.connectors_enabled,
            plugins_command_enabled: f.plugins_command_enabled,
            token_activity_command_enabled: f.token_activity_command_enabled,
            goal_command_enabled: f.goal_command_enabled,
            personality_command_enabled: f.personality_command_enabled,
            allow_elevate_sandbox: f.allow_elevate_sandbox,
            side_conversation_active: f.side_conversation_active,
        }
    }
}

/// 返回当前输入下应可见/可用的内置枚举命令。
pub(crate) fn builtins_for_input(flags: BuiltinCommandFlags) -> Vec<(&'static str, SlashCommand)> {
    let reg_flags: RegistryFilterFlags = flags.into();
    built_in_slash_commands()
        .into_iter()
        .filter(|(_, cmd)| spec_of(SlashCommandId::from(*cmd)).is_visible_for_input(reg_flags))
        .collect()
}

/// 返回仅在 `SLASH_REGISTRY` 中、不在 `SlashCommand` 枚举里且需要在弹窗展示的命令项。
pub(crate) fn registry_popup_extras(flags: BuiltinCommandFlags) -> Vec<SlashCommandId> {
    let reg_flags: RegistryFilterFlags = flags.into();
    SLASH_REGISTRY
        .iter()
        .filter(|spec| {
            !spec.in_tui_core_enum && spec.popup_visible && spec.is_visible_for_input(reg_flags)
        })
        .map(|spec| spec.id)
        .collect()
}

pub(crate) fn commands_for_input(
    flags: BuiltinCommandFlags,
    service_tier_commands: &[ServiceTierCommand],
    plugin_commands: &[PluginCommandEntry],
) -> Vec<SlashCommandItem> {
    let mut commands = Vec::new();
    let tiers_enabled = flags.service_tier_commands_enabled;
    for (_, cmd) in builtins_for_input(flags) {
        commands.push(SlashCommandItem::Builtin(cmd));
        if cmd == SlashCommand::Model && tiers_enabled {
            commands.extend(
                service_tier_commands
                    .iter()
                    .cloned()
                    .map(SlashCommandItem::ServiceTier),
            );
        }
    }
    // 插件命令追加在内置命令之后。
    commands.extend(
        plugin_commands
            .iter()
            .cloned()
            .map(SlashCommandItem::Plugin),
    );
    commands
        .into_iter()
        .filter(|cmd| !flags.side_conversation_active || cmd.available_in_side_conversation())
        .collect()
}

/// 应用功能门控后，按可识别的名称或别名查找单个内置枚举命令。
pub(crate) fn find_builtin_command(name: &str, flags: BuiltinCommandFlags) -> Option<SlashCommand> {
    let reg_flags = RegistryFilterFlags {
        token_activity_command_enabled: true,
        side_conversation_active: false,
        ..flags.into()
    };
    let spec = find_resolvable_spec(name, reg_flags)?;
    SlashCommand::try_from(spec.id).ok()
}

pub(crate) fn find_slash_command(
    name: &str,
    flags: BuiltinCommandFlags,
    service_tier_commands: &[ServiceTierCommand],
    plugin_commands: &[PluginCommandEntry],
) -> Option<SlashCommandItem> {
    let reg_flags = RegistryFilterFlags {
        token_activity_command_enabled: true,
        side_conversation_active: false,
        ..flags.into()
    };
    if let Some(spec) = find_resolvable_spec(name, reg_flags) {
        return match SlashCommand::try_from(spec.id) {
            Ok(cmd) => Some(SlashCommandItem::Builtin(cmd)),
            Err(()) => Some(SlashCommandItem::Registry(spec.id)),
        };
    }

    let tiers_enabled = flags.service_tier_commands_enabled;
    if tiers_enabled
        && let Some(command) = service_tier_commands
            .iter()
            .find(|command| command.name == name)
            .cloned()
    {
        return Some(SlashCommandItem::ServiceTier(command));
    }

    // 插件命令按全名精确匹配(与 expand_user_input 的查找一致)。
    plugin_commands
        .iter()
        .find(|entry| entry.name == name)
        .cloned()
        .map(SlashCommandItem::Plugin)
}

pub(crate) fn has_slash_command_prefix(
    name: &str,
    flags: BuiltinCommandFlags,
    service_tier_commands: &[ServiceTierCommand],
    plugin_commands: &[PluginCommandEntry],
) -> bool {
    let reg_flags: RegistryFilterFlags = flags.into();
    // 输入精确匹配到「已注册但当前平台/配置不可用」的命令（如 Linux 下 `/app` 或 `/apps`）时，
    // 立即返回 false 关闭弹窗，防止被其他前缀命令（如 `/approve`）劫持。
    if let Some(spec) = find_spec(name)
        && !spec.is_resolvable_for_dispatch(RegistryFilterFlags {
            token_activity_command_enabled: true,
            side_conversation_active: false,
            ..reg_flags
        })
    {
        return false;
    }

    let lower = name.to_ascii_lowercase();
    if registry_popup_extras(flags)
        .into_iter()
        .any(|id| fuzzy_match(spec_of(id).name, &lower).is_some())
    {
        return true;
    }

    commands_for_input(flags, service_tier_commands, plugin_commands)
        .into_iter()
        .filter(|item| match item {
            SlashCommandItem::Builtin(cmd) => spec_of(SlashCommandId::from(*cmd)).popup_visible,
            _ => true,
        })
        .any(|command| {
            fuzzy_match(&command.command().to_ascii_lowercase(), &lower).is_some()
                || fuzzy_match(command.command(), name).is_some()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;
    use std::slice::from_ref;

    fn all_enabled_flags() -> BuiltinCommandFlags {
        BuiltinCommandFlags {
            collaboration_modes_enabled: true,
            connectors_enabled: true,
            plugins_command_enabled: true,
            token_activity_command_enabled: true,
            service_tier_commands_enabled: true,
            goal_command_enabled: true,
            personality_command_enabled: true,
            allow_elevate_sandbox: true,
            side_conversation_active: false,
        }
    }

    #[test]
    fn debug_command_still_resolves_for_dispatch() {
        let cmd = find_builtin_command("debug-config", all_enabled_flags());
        assert_eq!(cmd, Some(SlashCommand::DebugConfig));
    }

    #[test]
    fn clear_command_resolves_for_dispatch() {
        assert_eq!(
            find_builtin_command("clear", all_enabled_flags()),
            Some(SlashCommand::Clear)
        );
    }

    #[test]
    fn goal_command_allows_extra_os_for_dispatch() {
        assert_eq!(
            find_builtin_command("goooooooooooal", all_enabled_flags()),
            Some(SlashCommand::Goal)
        );
    }

    #[test]
    fn stop_command_resolves_for_dispatch() {
        assert_eq!(
            find_builtin_command("stop", all_enabled_flags()),
            Some(SlashCommand::Stop)
        );
    }

    #[test]
    fn clean_command_alias_resolves_for_dispatch() {
        assert_eq!(
            find_builtin_command("clean", all_enabled_flags()),
            Some(SlashCommand::Stop)
        );
    }

    #[test]
    fn service_tier_commands_are_hidden_when_disabled() {
        let mut flags = all_enabled_flags();
        flags.service_tier_commands_enabled = false;
        let commands = vec![ServiceTierCommand {
            id: "priority".to_string(),
            name: "fast".to_string(),
            description: "fastest inference".to_string(),
        }];

        assert_eq!(find_slash_command("fast", flags, &commands, &[]), None);
    }

    #[test]
    fn all_service_tiers_are_exposed_as_commands_after_model() {
        let commands = vec![
            ServiceTierCommand {
                id: "priority".to_string(),
                name: "fast".to_string(),
                description: "fastest inference".to_string(),
            },
            ServiceTierCommand {
                id: "batch".to_string(),
                name: "slow".to_string(),
                description: "slower inference with lower priority".to_string(),
            },
        ];

        let items = commands_for_input(all_enabled_flags(), &commands, &[]);
        let model_idx = items
            .iter()
            .position(|item| matches!(item, SlashCommandItem::Builtin(SlashCommand::Model)))
            .expect("model command should be visible");
        let inserted = items
            .into_iter()
            .skip(model_idx + 1)
            .take(commands.len())
            .collect::<Vec<_>>();
        let expected = commands
            .into_iter()
            .map(SlashCommandItem::ServiceTier)
            .collect::<Vec<_>>();

        assert_eq!(inserted, expected);
    }

    #[test]
    fn goal_command_is_hidden_when_disabled() {
        let mut flags = all_enabled_flags();
        flags.goal_command_enabled = false;
        assert_eq!(find_builtin_command("goal", flags), None);
    }

    #[test]
    fn usage_command_is_hidden_from_input_when_account_token_activity_is_disabled() {
        let mut flags = all_enabled_flags();
        flags.token_activity_command_enabled = false;
        assert_eq!(
            builtins_for_input(flags)
                .into_iter()
                .find(|(_, command)| *command == SlashCommand::Usage),
            None
        );
    }

    #[test]
    fn usage_command_exact_lookup_still_resolves_when_account_token_activity_is_disabled() {
        let mut flags = all_enabled_flags();
        flags.token_activity_command_enabled = false;
        assert_eq!(
            find_builtin_command("usage", flags),
            Some(SlashCommand::Usage)
        );
    }

    #[test]
    fn side_conversation_hides_commands_without_side_flag() {
        let commands = builtins_for_input(BuiltinCommandFlags {
            side_conversation_active: true,
            ..all_enabled_flags()
        })
        .into_iter()
        .map(|(_, command)| command)
        .collect::<Vec<_>>();

        assert_eq!(
            commands,
            vec![
                SlashCommand::Ide,
                SlashCommand::Copy,
                SlashCommand::Raw,
                SlashCommand::Diff,
                SlashCommand::Mention,
                SlashCommand::Status,
                SlashCommand::Usage,
            ]
        );
    }

    #[test]
    fn side_conversation_exact_lookup_still_resolves_hidden_commands_for_dispatch_error() {
        assert_eq!(
            find_builtin_command(
                "review",
                BuiltinCommandFlags {
                    side_conversation_active: true,
                    ..all_enabled_flags()
                },
            ),
            Some(SlashCommand::Review)
        );
    }

    #[test]
    fn side_conversation_exact_lookup_still_resolves_service_tier_commands_for_dispatch_error() {
        let command = ServiceTierCommand {
            id: "priority".to_string(),
            name: "fast".to_string(),
            description: "fastest inference".to_string(),
        };
        let flags = BuiltinCommandFlags {
            side_conversation_active: true,
            ..all_enabled_flags()
        };

        assert_eq!(
            find_slash_command("fast", flags, from_ref(&command), &[]),
            Some(SlashCommandItem::ServiceTier(command))
        );
    }
}
