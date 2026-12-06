use strum::IntoEnumIterator;
use strum_macros::AsRefStr;
use strum_macros::EnumIter;
use strum_macros::EnumString;
use strum_macros::IntoStaticStr;

use crate::slash::{SlashCommandId, spec_of};

/// 通过以斜杠开头来调用的命令（供 `tui_core/chatwidget` 与弹窗使用；
/// 元数据单一事实源在 `crate::slash::SLASH_REGISTRY`）。
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, EnumString, EnumIter, AsRefStr, IntoStaticStr,
)]
#[strum(serialize_all = "kebab-case")]
pub enum SlashCommand {
    // 不要按字母顺序排序！枚举的顺序即弹出框中的展示顺序，
    // 因此更常用的命令应列在前面。
    Model,
    Ide,
    Permissions,
    Keymap,
    Vim,
    #[strum(serialize = "setup-default-sandbox")]
    ElevateSandbox,
    #[strum(serialize = "sandbox-add-read-dir")]
    SandboxReadRoot,
    Experimental,
    #[strum(to_string = "approve")]
    AutoReview,
    Memories,
    Skills,
    Import,
    Hooks,
    Review,
    Rename,
    New,
    Archive,
    Delete,
    Resume,
    /// v1.5 `/rewind` —— 对话回退。
    Rewind,
    Fork,
    App,
    Init,
    Compact,
    Plan,
    Goal,
    /// `/loop [interval] [command]` —— 按间隔重复执行某个命令。
    Loop,
    Agent,
    Side,
    Btw,
    Copy,
    Raw,
    Diff,
    Mention,
    Status,
    Usage,
    DebugConfig,
    Title,
    Statusline,
    Theme,
    #[strum(to_string = "pets", serialize = "pet")]
    Pets,
    Mcp,
    /// `/lsp` —— 语言服务诊断状态。
    Lsp,
    /// `/todo` —— agent 当前的待办清单。
    Todo,
    Apps,
    #[strum(to_string = "plugins", serialize = "plugin")]
    Plugins,
    /// `/prompt [list|reload]` —— 提示词层管理。
    Prompt,
    Logout,
    Quit,
    Exit,
    Feedback,
    Rollout,
    Ps,
    #[strum(to_string = "stop", serialize = "clean")]
    Stop,
    Clear,
    Personality,
    TestApproval,
    #[strum(serialize = "subagents")]
    MultiAgents,
    // 调试命令。
    #[strum(serialize = "debug-m-drop")]
    MemoryDrop,
    #[strum(serialize = "debug-m-update")]
    MemoryUpdate,
}

impl From<SlashCommand> for SlashCommandId {
    fn from(cmd: SlashCommand) -> Self {
        match cmd {
            SlashCommand::Model => Self::Model,
            SlashCommand::Ide => Self::Ide,
            SlashCommand::Permissions => Self::Permissions,
            SlashCommand::Keymap => Self::Keymap,
            SlashCommand::Vim => Self::Vim,
            SlashCommand::ElevateSandbox => Self::ElevateSandbox,
            SlashCommand::SandboxReadRoot => Self::SandboxReadRoot,
            SlashCommand::Experimental => Self::Experimental,
            SlashCommand::AutoReview => Self::AutoReview,
            SlashCommand::Memories => Self::Memories,
            SlashCommand::Skills => Self::Skills,
            SlashCommand::Import => Self::Import,
            SlashCommand::Hooks => Self::Hooks,
            SlashCommand::Review => Self::Review,
            SlashCommand::Rename => Self::Rename,
            SlashCommand::New => Self::New,
            SlashCommand::Archive => Self::Archive,
            SlashCommand::Delete => Self::Delete,
            SlashCommand::Resume => Self::Resume,
            SlashCommand::Rewind => Self::Rewind,
            SlashCommand::Fork => Self::Fork,
            SlashCommand::App => Self::App,
            SlashCommand::Init => Self::Init,
            SlashCommand::Compact => Self::Compact,
            SlashCommand::Plan => Self::Plan,
            SlashCommand::Goal => Self::Goal,
            SlashCommand::Loop => Self::Loop,
            SlashCommand::Agent => Self::Agent,
            SlashCommand::Side => Self::Side,
            SlashCommand::Btw => Self::Btw,
            SlashCommand::Copy => Self::Copy,
            SlashCommand::Raw => Self::Raw,
            SlashCommand::Diff => Self::Diff,
            SlashCommand::Mention => Self::Mention,
            SlashCommand::Status => Self::Status,
            SlashCommand::Usage => Self::Usage,
            SlashCommand::DebugConfig => Self::DebugConfig,
            SlashCommand::Title => Self::Title,
            SlashCommand::Statusline => Self::Statusline,
            SlashCommand::Theme => Self::Theme,
            SlashCommand::Pets => Self::Pets,
            SlashCommand::Mcp => Self::Mcp,
            SlashCommand::Lsp => Self::Lsp,
            SlashCommand::Todo => Self::Todo,
            SlashCommand::Apps => Self::Apps,
            SlashCommand::Plugins => Self::Plugins,
            SlashCommand::Prompt => Self::Prompt,
            SlashCommand::Logout => Self::Logout,
            SlashCommand::Quit => Self::Quit,
            SlashCommand::Exit => Self::Exit,
            SlashCommand::Feedback => Self::Feedback,
            SlashCommand::Rollout => Self::Rollout,
            SlashCommand::Ps => Self::Ps,
            SlashCommand::Stop => Self::Stop,
            SlashCommand::Clear => Self::Clear,
            SlashCommand::Personality => Self::Personality,
            SlashCommand::TestApproval => Self::TestApproval,
            SlashCommand::MultiAgents => Self::MultiAgents,
            SlashCommand::MemoryDrop => Self::MemoryDrop,
            SlashCommand::MemoryUpdate => Self::MemoryUpdate,
        }
    }
}

impl TryFrom<SlashCommandId> for SlashCommand {
    type Error = ();

    fn try_from(id: SlashCommandId) -> Result<Self, Self::Error> {
        match id {
            SlashCommandId::Model => Ok(Self::Model),
            SlashCommandId::Ide => Ok(Self::Ide),
            SlashCommandId::Permissions => Ok(Self::Permissions),
            SlashCommandId::Keymap => Ok(Self::Keymap),
            SlashCommandId::Vim => Ok(Self::Vim),
            SlashCommandId::ElevateSandbox => Ok(Self::ElevateSandbox),
            SlashCommandId::SandboxReadRoot => Ok(Self::SandboxReadRoot),
            SlashCommandId::Experimental => Ok(Self::Experimental),
            SlashCommandId::AutoReview => Ok(Self::AutoReview),
            SlashCommandId::Memories => Ok(Self::Memories),
            SlashCommandId::Skills => Ok(Self::Skills),
            SlashCommandId::Import => Ok(Self::Import),
            SlashCommandId::Hooks => Ok(Self::Hooks),
            SlashCommandId::Review => Ok(Self::Review),
            SlashCommandId::Rename => Ok(Self::Rename),
            SlashCommandId::New => Ok(Self::New),
            SlashCommandId::Archive => Ok(Self::Archive),
            SlashCommandId::Delete => Ok(Self::Delete),
            SlashCommandId::Resume => Ok(Self::Resume),
            SlashCommandId::Rewind => Ok(Self::Rewind),
            SlashCommandId::Fork => Ok(Self::Fork),
            SlashCommandId::App => Ok(Self::App),
            SlashCommandId::Init => Ok(Self::Init),
            SlashCommandId::Compact => Ok(Self::Compact),
            SlashCommandId::Plan => Ok(Self::Plan),
            SlashCommandId::Goal => Ok(Self::Goal),
            SlashCommandId::Loop => Ok(Self::Loop),
            SlashCommandId::Agent => Ok(Self::Agent),
            SlashCommandId::Side => Ok(Self::Side),
            SlashCommandId::Btw => Ok(Self::Btw),
            SlashCommandId::Copy => Ok(Self::Copy),
            SlashCommandId::Raw => Ok(Self::Raw),
            SlashCommandId::Diff => Ok(Self::Diff),
            SlashCommandId::Mention => Ok(Self::Mention),
            SlashCommandId::Status => Ok(Self::Status),
            SlashCommandId::Usage => Ok(Self::Usage),
            SlashCommandId::DebugConfig => Ok(Self::DebugConfig),
            SlashCommandId::Title => Ok(Self::Title),
            SlashCommandId::Statusline => Ok(Self::Statusline),
            SlashCommandId::Theme => Ok(Self::Theme),
            SlashCommandId::Pets => Ok(Self::Pets),
            SlashCommandId::Mcp => Ok(Self::Mcp),
            SlashCommandId::Lsp => Ok(Self::Lsp),
            SlashCommandId::Todo => Ok(Self::Todo),
            SlashCommandId::Apps => Ok(Self::Apps),
            SlashCommandId::Plugins => Ok(Self::Plugins),
            SlashCommandId::Prompt => Ok(Self::Prompt),
            SlashCommandId::Logout => Ok(Self::Logout),
            SlashCommandId::Quit => Ok(Self::Quit),
            SlashCommandId::Exit => Ok(Self::Exit),
            SlashCommandId::Feedback => Ok(Self::Feedback),
            SlashCommandId::Rollout => Ok(Self::Rollout),
            SlashCommandId::Ps => Ok(Self::Ps),
            SlashCommandId::Stop => Ok(Self::Stop),
            SlashCommandId::Clear => Ok(Self::Clear),
            SlashCommandId::Personality => Ok(Self::Personality),
            SlashCommandId::TestApproval => Ok(Self::TestApproval),
            SlashCommandId::MultiAgents => Ok(Self::MultiAgents),
            SlashCommandId::MemoryDrop => Ok(Self::MemoryDrop),
            SlashCommandId::MemoryUpdate => Ok(Self::MemoryUpdate),
            SlashCommandId::Help
            | SlashCommandId::Mode
            | SlashCommandId::Cost
            | SlashCommandId::Tasks
            | SlashCommandId::Effort
            | SlashCommandId::ExitPlan
            | SlashCommandId::Split
            | SlashCommandId::Retry
            | SlashCommandId::Think
            | SlashCommandId::Version
            | SlashCommandId::Doctor
            | SlashCommandId::History
            | SlashCommandId::Files
            | SlashCommandId::Branch
            | SlashCommandId::Image
            | SlashCommandId::Checkpoint
            | SlashCommandId::Traces => Err(()),
        }
    }
}

impl SlashCommand {
    /// 在弹出框中显示的用户可见描述（读取单一注册表）。
    pub fn description(self) -> &'static str {
        spec_of(self.into()).description
    }

    /// 不带前导斜杠的命令字符串。
    pub fn command(self) -> &'static str {
        self.into()
    }

    /// 此命令在 Tab 补全/内联参数时是否保留已有草稿尾随内容。
    pub fn supports_inline_args(self) -> bool {
        matches!(
            self,
            SlashCommand::Review
                | SlashCommand::Rename
                | SlashCommand::Compact
                | SlashCommand::Plan
                | SlashCommand::Goal
                | SlashCommand::Loop
                | SlashCommand::Ide
                | SlashCommand::Keymap
                | SlashCommand::Mcp
                | SlashCommand::Prompt
                | SlashCommand::Raw
                | SlashCommand::Usage
                | SlashCommand::Pets
                | SlashCommand::Side
                | SlashCommand::Btw
                | SlashCommand::Resume
                | SlashCommand::Stop
        )
    }

    /// 此命令在活动的侧边对话中是否仍然可用（读取单一注册表）。
    pub fn available_in_side_conversation(self) -> bool {
        spec_of(self.into()).available_in_side
    }

    /// 此命令是否可以在任务进行中运行（读取单一注册表）。
    pub fn available_during_task(self) -> bool {
        spec_of(self.into()).available_during_task
    }

    fn is_visible(self) -> bool {
        spec_of(self.into()).visibility.is_platform_enabled()
    }
}

/// 以 Vec 的形式返回所有内置命令及其对应的命令字符串。
pub fn built_in_slash_commands() -> Vec<(&'static str, SlashCommand)> {
    SlashCommand::iter()
        .filter(|command| command.is_visible())
        .map(|c| (c.command(), c))
        .collect()
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    use std::str::FromStr;

    use super::SlashCommand;

    #[test]
    fn stop_command_is_canonical_name() {
        assert_eq!(SlashCommand::Stop.command(), "stop");
    }

    #[test]
    fn clean_alias_parses_to_stop_command() {
        assert_eq!(SlashCommand::from_str("clean"), Ok(SlashCommand::Stop));
    }

    #[test]
    fn pet_alias_parses_to_pets_command() {
        assert_eq!(SlashCommand::Pets.command(), "pets");
        assert_eq!(SlashCommand::from_str("pet"), Ok(SlashCommand::Pets));
    }

    #[test]
    fn certain_commands_are_available_during_task() {
        assert!(SlashCommand::Goal.available_during_task());
        assert!(SlashCommand::Ide.available_during_task());
        assert!(SlashCommand::Title.available_during_task());
        assert!(SlashCommand::Statusline.available_during_task());
        assert!(SlashCommand::Raw.available_during_task());
        assert!(SlashCommand::Raw.available_in_side_conversation());
        assert!(SlashCommand::Raw.supports_inline_args());
        assert!(SlashCommand::App.available_during_task());
    }

    #[test]
    fn auto_review_command_is_approve() {
        assert_eq!(SlashCommand::AutoReview.command(), "approve");
        assert_eq!(
            SlashCommand::from_str("approve"),
            Ok(SlashCommand::AutoReview)
        );
    }
}
