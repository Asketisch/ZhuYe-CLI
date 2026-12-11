#![allow(clippy::collapsible_if)]
#![allow(dead_code)]
// 宽松头(沿用 ZhuYe 工作区惯例):以下 lint 命中的是仓库既有代码
// 风格,批量改写收益低、风险高(rust 1.98 clippy 新增/收紧后全量暴露),
// 统一在此豁免;新代码仍以 `cargo clippy -D warnings` 全绿为门槛。
#![allow(
    clippy::field_reassign_with_default,
    clippy::result_large_err,
    clippy::doc_lazy_continuation,
    clippy::empty_line_after_doc_comments,
    clippy::unnecessary_fallible_conversions,
    clippy::too_many_arguments
)]
//! ZhuYe-CLI —— ZhuYe 的终端交互界面(ratatui)。
//!
//! 架构:核心引擎(zhuye-core / AgentThread 等)由 zhuye-agent submodule 提供,
//! 本 crate 只负责表现层 —— 事件循环、布局、ratatui 渲染、协议事件适配。
//!
//! `tui_core` 下是本仓库自包含的呈现原语;ratatui/crossterm fork 的来源说明
//! 见根 `Cargo.toml` `[patch.crates-io]` 段注释。外层 `tui` 模块拥有本地
//! 事件循环、布局与 event/adapter 边界。

mod adapter;
mod bootstrap;
mod bootstrap_wiring;
mod config_reload;
mod events;
mod history_render;
mod logging;
mod picker;
pub mod slash;
mod term;
mod tui;
mod tui_core;
mod views;

pub mod ansi_escape;
pub mod app_server_client;
pub mod app_server_protocol;
/// Headless 子命令(fork / rename / export / traces),由顶层二进制 dispatch。
pub mod cli;
/// 为 vendored tui_core 兜上游 API 的兼容垫片族(原 src 根平铺,restructure 批 3)。
pub mod compat;
pub mod config_compat;
/// `zhuye_*` 引擎 crate 的本地桩实现族(原 src 根平铺,restructure 批 2)。
pub mod crate_stubs;
pub mod install_context;
pub mod prompt_history;
pub mod protocol_compat;
pub mod resume;
pub mod shell_command;
pub mod utils;

use clap::Args;

pub use adapter::{UiEvent, UiEventKind, UiHistoryItem};
pub use events::UiState;
pub use tui_core::custom_terminal::Terminal as ZhuyeTerminal;
pub use tui_core::insert_history::{HistoryLineWrapPolicy, insert_history_lines};
pub use tui_core::live_wrap::{Row, RowBuilder, take_prefix_by_width};
pub use tui_core::markdown_render::render_markdown_text;
pub use tui_core::public_widgets::composer_input::{ComposerAction, ComposerInput};
pub use tui_core::wrapping::RtOptions;

/// 输出全量 slash 命令注册表与 picker 清单的权威 JSON（供 `--dump-slash-registry` 自审调用）。
pub fn dump_slash_registry_json() -> String {
    serde_json::json!({
        "commands": slash::dump_command_specs(),
        "pickers": picker::PICKER_MANIFEST,
    })
    .to_string()
}

/// TUI 启动期插件装配预设枚举（对应协议 `PluginProfile`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TuiPluginProfile {
    /// 标准模式（默认开启全部非实验默认插件）。
    Standard,
    /// 纯净基座模式（仅保留纯净基座与显式启用插件）。
    Pure,
}

impl From<TuiPluginProfile> for zhuye_protocol::PluginProfile {
    fn from(value: TuiPluginProfile) -> Self {
        match value {
            TuiPluginProfile::Standard => Self::Standard,
            TuiPluginProfile::Pure => Self::Pure,
        }
    }
}

#[derive(Debug, Default, Args)]
pub struct TuiArgs {
    #[arg(long)]
    pub prompt: Option<String>,
    #[arg(long, short = 'c', conflicts_with_all = ["resume_by", "resume"])]
    pub continue_last: bool,
    #[arg(long, short = 'r', value_name = "N", conflicts_with_all = ["continue_last", "resume"])]
    pub resume_by: Option<usize>,
    #[arg(long, conflicts_with_all = ["continue_last", "resume_by"])]
    pub resume: Option<String>,
    #[arg(long, conflicts_with_all = ["full_auto", "fullscreen"])]
    pub plan_mode: bool,
    /// 启动后进入完全托管模式(`PermissionMode::Bubble`):非高危工具通知式自动放行,
    /// 高危工具仍强制人工确认。与 `--plan-mode` 互斥。
    #[arg(long, alias = "yolo", conflicts_with = "plan_mode")]
    pub full_auto: bool,
    #[arg(long, default_value_t = false)]
    pub ephemeral_tasks: bool,
    #[arg(long, default_value_t = false)]
    pub ephemeral_teams: bool,
    #[arg(long, default_value_t = false)]
    pub auto_root: bool,
    #[arg(long, default_value_t = false)]
    pub fullscreen: bool,
    /// Agent 定义名（在 `~/.zhuye/agents/*.md` 与 `{workspace}/.zhuye/agents/*.md` 中查找，默认 `"default"`）。
    #[arg(long, value_name = "NAME")]
    pub agent: Option<String>,
    /// 本次会话使用的提示词方案（`default`、`auto` 或 `.zhuye/prompts/*.md` 中的方案标识）。
    #[arg(long, value_name = "PROFILE")]
    pub prompt_profile: Option<String>,
    /// 启动期附加的本地图片路径（可多次传入；支持 png/jpeg/gif/webp/bmp，单张 ≤10MiB）。
    #[arg(long = "image", short = 'i', value_name = "PATH")]
    pub images: Vec<String>,
    /// 显式启用的插件 ID 列表（可多次传入；非空时覆盖 `[plugins].enabled_plugins`）。
    #[arg(long = "plugin", value_name = "ID")]
    pub plugins: Option<Vec<String>>,
    /// 命令行追加禁用的插件 ID 列表（可多次传入；与 `[plugins].disabled_plugins` 合并）。
    #[arg(long = "disable-plugin", value_name = "ID")]
    pub disable_plugins: Vec<String>,
    /// 命令行插件预设档位覆盖（`standard` 默认全开 | `pure` 仅留纯净基座与显式启用插件）。
    #[arg(
        long = "plugin-profile",
        alias = "profile",
        value_enum,
        value_name = "PROFILE"
    )]
    pub plugin_profile: Option<TuiPluginProfile>,
}

/// 启动稳定的 ZhuYe 风格表现层,启用完整的 ZhuYe 运行时。
pub fn run(args: TuiArgs) -> anyhow::Result<()> {
    bootstrap::run(args)
}

// 被 vendored 的 `tui_core::terminal_detection` 以原名 `terminal_detection` 重新导出,
// 供使用未限定 crate 名的 vendored 代码使用。
pub use crate::tui_core::terminal_detection;

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, clap::Parser)]
    #[command(name = "zhuye", disable_help_flag = true)]
    struct TestCli {
        #[arg(long)]
        prompt: Option<String>,
        #[arg(long)]
        plan_mode: bool,
    }

    #[test]
    fn cli_arguments_keep_zhuye_compatibility() {
        let args = TestCli::try_parse_from(["zhuye", "--plan-mode", "--prompt", "hello"])
            .expect("compatible TUI args");
        assert!(args.plan_mode);
        assert_eq!(args.prompt.as_deref(), Some("hello"));
    }

    #[test]
    fn tui_args_full_auto_parses_and_conflicts_with_plan_mode() {
        #[derive(Debug, clap::Parser)]
        struct FullCli {
            #[command(flatten)]
            tui: TuiArgs,
        }
        let ok =
            FullCli::try_parse_from(["zhuye-cli", "--full-auto"]).expect("--full-auto 应可解析");
        assert!(ok.tui.full_auto);
        let yolo = FullCli::try_parse_from(["zhuye-cli", "--yolo"]).expect("--yolo 别名应可解析");
        assert!(yolo.tui.full_auto);
        assert!(
            FullCli::try_parse_from(["zhuye-cli", "--full-auto", "--plan-mode"]).is_err(),
            "--full-auto 与 --plan-mode 应互斥"
        );
        assert!(
            FullCli::try_parse_from(["zhuye-cli", "--fullscreen", "--plan-mode"]).is_err(),
            "--fullscreen 与 --plan-mode 应互斥"
        );
        assert!(
            FullCli::try_parse_from(["zhuye-cli", "-c", "--resume", "abc"]).is_err(),
            "-c 与 --resume 应互斥"
        );
        let parity = FullCli::try_parse_from([
            "zhuye-cli",
            "--plan-mode",
            "--agent",
            "reviewer",
            "--prompt-profile",
            "coding",
            "--image",
            "a.png",
            "-i",
            "b.jpg",
            "--plugin",
            "goal-queue",
            "--plugin",
            "smart-switch",
            "--disable-plugin",
            "web-search",
            "--plugin-profile",
            "pure",
        ])
        .expect("TUI 扩展启动参数应可与运行模式组合");
        assert!(parity.tui.plan_mode);
        assert_eq!(parity.tui.agent.as_deref(), Some("reviewer"));
        assert_eq!(parity.tui.prompt_profile.as_deref(), Some("coding"));
        assert_eq!(parity.tui.images, vec!["a.png", "b.jpg"]);
        assert_eq!(
            parity.tui.plugins,
            Some(vec!["goal-queue".to_string(), "smart-switch".to_string()])
        );
        assert_eq!(parity.tui.disable_plugins, vec!["web-search".to_string()]);
        assert_eq!(parity.tui.plugin_profile, Some(TuiPluginProfile::Pure));
    }

    #[test]
    fn zhuye_live_wrap_preserves_cjk_width() {
        let mut rb = RowBuilder::new(6);
        rb.push_fragment("😀😀 你好");
        assert_eq!(
            rb.rows().to_vec(),
            vec![Row {
                text: "😀😀 ".to_string(),
                explicit_break: false
            }]
        );
    }

    #[test]
    fn zhuye_take_prefix_respects_unicode_width() {
        let (prefix, suffix, width) = take_prefix_by_width("你好世界", 4);
        assert_eq!(prefix, "你好");
        assert_eq!(suffix, "世界");
        assert_eq!(width, 4);
    }

    #[test]
    fn zhuye_usable_content_width_exhausted_returns_none() {
        use crate::tui_core::width::usable_content_width;
        assert_eq!(usable_content_width(2, 2), None);
        assert_eq!(usable_content_width(5, 4), Some(1));
    }

    #[test]
    fn zhuye_adaptive_wrap_breaks_long_token() {
        use crate::tui_core::wrapping::adaptive_wrap_line;
        let line = ratatui::text::Line::from("aaaaaa");
        let lines = adaptive_wrap_line(&line, RtOptions::new(3));
        assert!(
            lines
                .iter()
                .all(|l: &ratatui::text::Line<'_>| l.width() <= 3)
        );
        assert!(lines.len() >= 2);
    }

    #[test]
    fn zhuye_markdown_render_basic() {
        let text = render_markdown_text("hello world");
        assert!(!text.lines.is_empty());
    }

    #[test]
    fn zhuye_markdown_render_respects_width() {
        let text = render_markdown_text("a very long sentence without strong breaks");
        assert!(text.lines.iter().all(|l| l.width() <= 200));
    }

    // ── ComposerInput 集成测试 ─────────────────────────────
    // 通过 ComposerInput 使用 VT100 测试后端验证完整的 ChatComposer。
    // 它们通过直接读取屏幕缓冲区来绕过 PTY 增量渲染问题。
    use crate::tui_core::custom_terminal::Frame;
    use crate::tui_core::test_backend::VT100Backend;
    use crossterm::event::{KeyCode, KeyEventKind, KeyEventState, KeyModifiers};

    fn composer_key(ch: char) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent {
            code: KeyCode::Char(ch),
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn composer_keycode(code: KeyCode) -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        }
    }

    fn composer_render(
        terminal: &mut ZhuyeTerminal<VT100Backend>,
        composer: &ComposerInput,
    ) -> String {
        terminal
            .draw(|frame: &mut Frame| {
                composer.render_ref(frame.area(), frame.buffer_mut());
                if let Some((x, y)) = composer.cursor_pos(frame.area()) {
                    frame.set_cursor_position((x, y));
                }
            })
            .unwrap();
        terminal.backend().vt100().screen().contents()
    }

    /// 向 composer 输入字符串。使用禁用粘贴突发的 composer,
    /// 这样字符可以立即插入,无需突发缓冲。
    fn composer_type(composer: &mut ComposerInput, text: &str) {
        for ch in text.chars() {
            composer.input(composer_key(ch));
        }
    }

    /// 创建一个禁用粘贴突发的测试 composer,以实现确定性输入。
    fn test_composer() -> ComposerInput {
        ComposerInput::new_with_config(
            "Compose new task".to_string(),
            /*disable_paste_burst*/ true,
        )
    }

    #[test]
    fn composer_empty_renders_content() {
        let backend = VT100Backend::new(60, 10);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(ratatui::layout::Rect::new(0, 0, 60, 10));
        let composer = test_composer();
        let text = composer_render(&mut terminal, &composer);
        assert!(!text.is_empty(), "Composer should render even when empty");
    }

    #[test]
    fn composer_typing_shows_text() {
        let backend = VT100Backend::new(60, 10);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(ratatui::layout::Rect::new(0, 0, 60, 10));
        let mut composer = test_composer();
        composer_type(&mut composer, "hello");
        let text = composer_render(&mut terminal, &composer);
        assert!(
            text.contains("hello"),
            "Typed text should be visible: {text}"
        );
    }

    #[test]
    fn composer_slash_popup_shows_commands() {
        let backend = VT100Backend::new(80, 20);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(ratatui::layout::Rect::new(0, 0, 80, 20));
        let mut composer = test_composer();
        composer_type(&mut composer, "/");
        let text = composer_render(&mut terminal, &composer);
        let has_cmd = ["model", "status", "new", "quit", "clear", "plan"]
            .iter()
            .any(|w| text.to_lowercase().contains(w));
        assert!(has_cmd, "Slash popup should show command names: {text}");
    }

    #[test]
    fn composer_slash_popup_filters() {
        let backend = VT100Backend::new(80, 20);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(ratatui::layout::Rect::new(0, 0, 80, 20));
        let mut composer = test_composer();
        composer_type(&mut composer, "/st");
        let text = composer_render(&mut terminal, &composer);
        assert!(
            text.to_lowercase().contains("status"),
            "Filtered popup should show status: {text}"
        );
    }

    #[test]
    fn composer_enter_submits() {
        let mut composer = test_composer();
        composer_type(&mut composer, "test");
        let action = composer.input(composer_keycode(KeyCode::Enter));
        assert!(
            matches!(action, ComposerAction::Submitted(ref t) if t == "test"),
            "Enter should submit 'test': {action:?}"
        );
    }

    #[test]
    fn composer_backspace_deletes() {
        let backend = VT100Backend::new(60, 10);
        let mut terminal = ZhuyeTerminal::with_options(backend).unwrap();
        terminal.set_viewport_area(ratatui::layout::Rect::new(0, 0, 60, 10));
        let mut composer = test_composer();
        composer_type(&mut composer, "hello");
        composer.input(composer_keycode(KeyCode::Backspace));
        let text = composer_render(&mut terminal, &composer);
        assert!(text.contains("hell"), "After backspace: 'hell': {text}");
        assert!(!text.contains("hello"), "Should NOT have 'hello': {text}");
    }

    #[test]
    fn composer_cursor_pos_set() {
        let mut composer = test_composer();
        for ch in "hi".chars() {
            composer.input(composer_key(ch));
        }
        let pos = composer.cursor_pos(ratatui::layout::Rect::new(0, 0, 60, 10));
        assert!(pos.is_some(), "Cursor position should be set");
    }

    #[test]
    fn composer_height_grows() {
        let mut composer = test_composer();
        let h0 = composer.desired_height(80);
        composer_type(
            &mut composer,
            "this is a very long line of text that should wrap to multiple lines in a narrow terminal",
        );
        let h1 = composer.desired_height(80);
        assert!(h1 >= h0, "Height should grow: {} -> {}", h0, h1);
    }
}
