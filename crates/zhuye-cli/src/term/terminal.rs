//! 基于 ZhuYe 的 `custom_terminal::Terminal` 构建的终端生命周期 RAII。
//!
//! 镜像 ZhuYe 的 "inline viewport"（行内视口）模型:我们停留在 **主屏**
//! (不使用备用屏),以保留终端的原生 scrollback。已提交
//! 的历史行通过 `insert_history_lines` 推入原生 scrollback,
//! 用户可以使用终端自身的 scrollback 控件(鼠标滚轮、PgUp 等)查看。
//! 每帧只将活动区、composer 和状态行渲染到屏幕底部
//! 锚定的小视口。
//!
//! 启用 Bracketed paste(`?2004h`),使粘贴文本以 `Event::Paste` 形式到达。
//! 故意**不**启用 Alternate scroll(`?1007h`):启用后,
//! 终端会把滚轮/触控板滚动转换为 Up/Down 方向键事件,
//! 而 composer 会用它进行输入历史导航。不启用时,
//! 终端直接滚动其原生 scrollback ——这正是我们
//! 审查已提交历史时想要的行为。

use crate::term::terminal_probe::{self, DefaultColors};
use crate::tui_core::custom_terminal::Terminal as ZhuyeTerminal;
use crate::tui_core::terminal_palette;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::style::{Color as CrosstermColor, query_background_color, query_foreground_color};
use ratatui::backend::CrosstermBackend;
use std::io::{self, BufWriter, IsTerminal, Read, Stdout, Write};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

pub type Backend = CrosstermBackend<BufWriter<Stdout>>;
pub type Terminal = ZhuyeTerminal<Backend>;

/// Kitty PNG 内联负载上限（4 MiB）。
const MAX_KITTY_PNG_BYTES: usize = 4 * 1024 * 1024;

/// 终端全局运行状态（供全场景 panic hook 在 `panic = "abort"` 下亦能安全恢复终端）。
static TERMINAL_ACTIVE: AtomicBool = AtomicBool::new(false);
static ALT_SCREEN_ACTIVE: AtomicBool = AtomicBool::new(false);
static MOUSE_ACTIVE: AtomicBool = AtomicBool::new(false);
static PANIC_HOOK_ONCE: Once = Once::new();
/// `[tui].screen_reader` 配置缓存：0=未初始化，1=false，2=true。
static SCREEN_READER_CFG_CACHE: AtomicU8 = AtomicU8::new(0);

pub struct TerminalGuard {
    terminal: Terminal,
    /// 是否已进入备用屏（Ctrl+T transcript overlay）。
    alt_screen: bool,
    /// 是否全屏模式：启动即进备用屏且不再退回主屏（overlay 与之共享同一屏）。
    fullscreen: bool,
    /// F49:本会话是否启用了鼠标捕获（由 [`mouse_capture_enabled`] 决定）。
    /// 记下来供 Drop 精确恢复 —— 未启用时不该多发 DisableMouseCapture。
    mouse: bool,
}

impl TerminalGuard {
    /// 初始化终端。`fullscreen=true` 时直接进入备用屏（替代 inline viewport 的
    /// 主屏 + 原生 scrollback 模型，避免 shrink 时空行污染 scrollback）。
    pub fn enter(fullscreen: bool) -> anyhow::Result<Self> {
        // 管道或重定向下（即使父进程仍持有控制终端 /dev/tty）提前快速失败：
        // 否则 crossterm::enable_raw_mode 会回退打开 /dev/tty 成功，随后向已重定向的
        // stdout 写 CPR 查询（\x1b[6n）并永远阻塞等待 /dev/tty 上的应答。
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            anyhow::bail!("stdin/stdout is not a terminal (Device not configured)");
        }
        // 安装全场景终端恢复 panic hook（在 raw mode 之前安装，且只安装一次）。
        install_terminal_panic_hook();
        crossterm::terminal::enable_raw_mode()?;

        // 启动中间步骤失败时的兜底回滚守卫，避免 raw mode / 粘贴捕获泄漏。
        struct EnterRollback {
            armed: bool,
            mouse: bool,
        }
        impl Drop for EnterRollback {
            fn drop(&mut self) {
                if self.armed {
                    TERMINAL_ACTIVE.store(false, Ordering::Release);
                    MOUSE_ACTIVE.store(false, Ordering::Release);
                    let mut out = io::BufWriter::new(io::stdout());
                    let _ = write_panic_restore_sequences(&mut out, false, self.mouse);
                    let _ = out.flush();
                    let _ = crossterm::terminal::disable_raw_mode();
                }
            }
        }

        let mouse = mouse_capture_enabled();
        let mut rollback = EnterRollback { armed: true, mouse };
        TERMINAL_ACTIVE.store(true, Ordering::Release);
        MOUSE_ACTIVE.store(mouse, Ordering::Release);
        ALT_SCREEN_ACTIVE.store(false, Ordering::Release);

        let mut buf_stdout = BufWriter::with_capacity(64 * 1024, io::stdout());
        // 主屏 + bracketed paste；不启 alternate scroll（与 ZhuYe 主界面一致）。
        crossterm::queue!(buf_stdout, crossterm::event::EnableBracketedPaste)?;

        // F49:鼠标捕获是 opt-in（默认关,防止改变现有用户的滚轮行为）。
        if mouse {
            crossterm::queue!(buf_stdout, crossterm::event::EnableMouseCapture)?;
        }
        buf_stdout.flush()?;

        // 启动时探测默认前景/背景色，供 user_message_style / TextArea 可见性使用。
        probe_and_cache_default_colors();

        let terminal = Terminal::with_options(CrosstermBackend::new(buf_stdout))?;
        // 预热 palette 缓存（若 probe 已写入则直接命中）。
        let _ = terminal_palette::default_colors();
        rollback.armed = false;
        let mut guard = Self {
            terminal,
            alt_screen: false,
            fullscreen,
            mouse,
        };
        if fullscreen {
            // 全屏模式启动即进备用屏，后续 overlay 共享此屏。
            let _ = guard.enter_alt_screen();
        }
        Ok(guard)
    }

    /// 在同步更新块（CSI ?2026h / ?2026l）与统一缓冲刷新下执行单帧绘制，
    /// 把整帧所有终端指令合并为一次底层 `write()` 系统调用。
    pub fn sync_frame<T>(
        &mut self,
        f: impl FnOnce(&mut Terminal) -> io::Result<T>,
    ) -> io::Result<T> {
        crossterm::queue!(
            self.terminal.backend_mut(),
            crossterm::terminal::BeginSynchronizedUpdate
        )?;
        self.terminal.set_deferred_flush(true);
        let res = f(&mut self.terminal);
        self.terminal.set_deferred_flush(false);
        let end_res = crossterm::queue!(
            self.terminal.backend_mut(),
            crossterm::terminal::EndSynchronizedUpdate
        );
        let flush_res = self.terminal.backend_mut().flush();
        let val = res?;
        end_res?;
        flush_res?;
        Ok(val)
    }

    pub fn terminal(&mut self) -> &mut Terminal {
        &mut self.terminal
    }

    /// 进入备用屏（transcript overlay）。启用 alternate scroll 以便在 overlay 内滚轮翻页。
    pub fn enter_alt_screen(&mut self) -> io::Result<()> {
        if self.alt_screen {
            return Ok(());
        }
        crossterm::queue!(
            self.terminal.backend_mut(),
            crossterm::terminal::EnterAlternateScreen,
        )?;
        // Overlay 内滚轮 → 方向键，供 pager 消费。
        self.terminal.backend_mut().write_all(b"\x1b[?1007h")?;
        self.terminal.backend_mut().flush()?;
        self.alt_screen = true;
        ALT_SCREEN_ACTIVE.store(true, Ordering::Release);
        self.terminal.reset_cursor_cache();
        let size = self.terminal.size()?;
        self.terminal
            .set_viewport_area(ratatui::layout::Rect::new(0, 0, size.width, size.height));
        self.terminal.clear()?;
        Ok(())
    }

    /// 离开备用屏，回到主屏 inline viewport。
    /// 真正离开备用屏（全屏模式退出 TUI 时也调用此内部方法恢复主屏）。
    fn leave_alt_screen_inner(&mut self) -> io::Result<()> {
        if !self.alt_screen {
            return Ok(());
        }
        self.terminal.backend_mut().write_all(b"\x1b[?1007l")?;
        crossterm::queue!(
            self.terminal.backend_mut(),
            crossterm::terminal::LeaveAlternateScreen,
        )?;
        self.terminal.backend_mut().flush()?;
        self.alt_screen = false;
        ALT_SCREEN_ACTIVE.store(false, Ordering::Release);
        self.terminal.reset_cursor_cache();
        Ok(())
    }

    /// 挂起 TUI 运行外部程序（如 `$EDITOR`）：无论 inline/fullscreen 都真正
    /// 离开备用屏。
    ///
    /// [`Self::leave_alt_screen`] 在 fullscreen 下会短路（overlay 与全屏主界面
    /// 共享同一屏），而外部程序需要真实主屏，否则编辑器会跑在 alt-screen 上
    /// 被 TUI 的重绘覆盖、输入也落错屏。
    pub fn suspend_alt_screen(&mut self) -> io::Result<()> {
        self.leave_alt_screen_inner()
    }

    pub fn leave_alt_screen(&mut self) -> io::Result<()> {
        // 全屏模式下不退出备用屏：overlay 与之共享同一屏，关闭 overlay 只是清除
        // 状态并回到全屏主界面，不应真正 LeaveAlternateScreen。
        if self.fullscreen {
            return Ok(());
        }
        self.leave_alt_screen_inner()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt_screen
    }

    pub fn viewport_area(&self) -> ratatui::layout::Rect {
        self.terminal.viewport_area
    }

    pub fn last_screen_size(&self) -> (u16, u16) {
        let s = self.terminal.last_known_screen_size;
        (s.width, s.height)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        TERMINAL_ACTIVE.store(false, Ordering::Release);
        MOUSE_ACTIVE.store(false, Ordering::Release);
        // 退出时始终真正离开备用屏（全屏模式也恢复主屏，避免终端残留）。
        let _ = self.leave_alt_screen_inner();
        let _ = self.terminal.show_cursor();
        // F49:只在本会话确实启用过鼠标捕获时才发恢复序列。
        if self.mouse {
            let _ = crossterm::queue!(
                self.terminal.backend_mut(),
                crossterm::event::DisableMouseCapture,
            );
        }
        let _ = crossterm::queue!(
            self.terminal.backend_mut(),
            crossterm::event::DisableBracketedPaste,
        );
        let _ = self.terminal.backend_mut().flush();
        let _ = crossterm::terminal::disable_raw_mode();
    }
}

/// 读 `~/.zhuye/config.toml` 中 `[tui].<key>` 布尔项。
fn read_tui_bool_config(key: &str) -> Option<bool> {
    let path = zhuye_config::default_config_path()?;
    let text = std::fs::read_to_string(path).ok()?;
    let value: toml::Value = toml::from_str(&text).ok()?;
    value
        .get("tui")
        .and_then(|tui| tui.get(key))
        .and_then(|m| m.as_bool())
}

/// F49:鼠标捕获是否启用（默认关 —— 硬要求,防止改变现有用户的滚轮行为）。
///
/// 优先级：
/// 1. 环境变量 `ZHUYE_TUI_MOUSE`：`1`/`true` 强制开，`0`/`false` 强制关；
/// 2. 配置 `~/.zhuye/config.toml` 的 `[tui] mouse = true`；
/// 3. 缺省关。
pub fn mouse_capture_enabled() -> bool {
    let env = std::env::var("ZHUYE_TUI_MOUSE").ok();
    if let Some(trimmed) = env.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return resolve_mouse_flag(Some(trimmed), None);
    }
    resolve_mouse_flag(None, read_tui_bool_config("mouse"))
}

/// 纯函数版开关解析（供单测）。
fn resolve_mouse_flag(env: Option<&str>, cfg_mouse: Option<bool>) -> bool {
    match env.map(str::trim).filter(|s| !s.is_empty()) {
        Some("1" | "true" | "TRUE" | "True") => true,
        Some("0" | "false" | "FALSE" | "False") => false,
        // 未知值按关（保守）。
        Some(_) => false,
        None => cfg_mouse.unwrap_or(false),
    }
}

/// 写入终端安全恢复序列（备屏 + 鼠标 + 同步更新 + 粘贴括号 + 滚动区 + 光标）。
///
/// **为什么全部手写 ANSI 而不走 `crossterm::queue!`**：
///
/// crossterm 在 Windows 上对 `LeaveAlternateScreen` / `DisableMouseCapture` /
/// `Show` 走 WinAPI 分支（`Command::execute_winapi`），而不是写 ANSI 转义。
/// 其中 `DisableMouseCapture` 的 WinAPI 实现要先读回「原始控制台模式」
/// （`ORIGINAL_CONSOLE_MODE`），而该值**只在 `EnableMouseCapture` 被调用过
/// 时**才初始化 —— 恢复路径往往发生在「鼠标捕获从未启用」或「启用失败」的
/// 场景，此时 crossterm 直接返回 `Initial console modes not set` 错误，
/// 导致整条恢复序列写不出去（终端停留在 raw mode / 备屏残态）。
///
/// 恢复路径的语义是「**尽力把终端复位**」，因此：
/// - 任何单条命令失败都不应中断其余复位动作；
/// - 复位序列本身是标准 VT 序列，Windows Terminal / ConPTY / Win10+ 均支持。
///
/// 故此处直接写 ANSI 字节，不依赖 crossterm 的平台分派。
pub(crate) fn write_panic_restore_sequences(
    w: &mut impl Write,
    alt_screen: bool,
    mouse: bool,
) -> io::Result<()> {
    // 终止同步更新块，防止 panic 发生在 sync_frame 中途导致终端冻结输出。
    w.write_all(b"\x1b[?2026l")?;
    if alt_screen {
        // 关闭 alternate scroll + 退出备屏（?1007l / ?1049l）。
        w.write_all(b"\x1b[?1007l\x1b[?1049l")?;
    }
    if mouse {
        // 关闭鼠标捕获（与 crossterm `DisableMouseCapture` 的 ANSI 形式逐条对齐：
        // ?1006l ?1015l ?1003l ?1002l ?1000l）。
        w.write_all(b"\x1b[?1006l\x1b[?1015l\x1b[?1003l\x1b[?1002l\x1b[?1000l")?;
    }
    // 关闭括号粘贴 + 显示光标 + 复位滚动区。
    w.write_all(b"\x1b[?2004l\x1b[?25h\x1b[r")?;
    Ok(())
}

/// 安装全场景终端恢复 panic hook（全进程只安装一次；即使启用 `panic = "abort"`
/// 也能在进程终止前将终端恢复到正常行模式，不留下 raw mode / alt-screen 残态）。
fn install_terminal_panic_hook() {
    PANIC_HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if TERMINAL_ACTIVE.load(Ordering::Acquire) {
                let alt = ALT_SCREEN_ACTIVE.load(Ordering::Acquire);
                let mouse = MOUSE_ACTIVE.load(Ordering::Acquire);
                let mut out = io::BufWriter::new(io::stdout());
                let _ = write_panic_restore_sequences(&mut out, alt, mouse);
                let _ = out.flush();
                let _ = crossterm::terminal::disable_raw_mode();
            }
            prev(info);
        }));
    });
}

/// 写入 OSC 序列(如 `ESC]0;titleBEL`)。
fn write_osc(w: &mut impl Write, seq: &str) -> io::Result<()> {
    w.write_all(seq.as_bytes())?;
    w.flush()
}

/// 设置终端标题(OSC 0 `ESC]0;titleBEL`)。
///
/// 对特殊字符做清洗(去除 ESC + 控制字符,保留可打印字符),截断到 80 字符。
pub fn set_terminal_title(title: &str) {
    let mut frame = String::with_capacity(title.len().min(80) + 5);
    frame.push_str("\x1b]0;");
    for ch in title
        .chars()
        .filter(|c| u32::from(*c) >= 0x20 && *c != '\x1b')
        .take(80)
    {
        frame.push(ch);
    }
    frame.push('\x07');
    let _ = write_osc(&mut io::stdout(), &frame);
}

/// 通过 crossterm OSC 查询写入 palette，并同步到 terminal_probe 形状。
fn probe_and_cache_default_colors() {
    if !should_probe_default_colors() {
        return;
    }
    let fg = query_foreground_color()
        .ok()
        .flatten()
        .and_then(crossterm_rgb);
    let bg = query_background_color()
        .ok()
        .flatten()
        .and_then(crossterm_rgb);
    let colors = fg.zip(bg).map(|(fg, bg)| DefaultColors { fg, bg });
    terminal_palette::set_default_colors_from_startup_probe(colors);
    // 若 OSC 不可用，尝试 terminal_probe stub 路径（当前恒为 None，保留扩展点）。
    if colors.is_none() {
        if let Ok(Some(c)) = terminal_probe::default_colors(terminal_probe::DEFAULT_TIMEOUT) {
            terminal_palette::set_default_colors_from_startup_probe(Some(c));
        }
    }
}

/// 启动期是否探测终端默认前景/背景色（OSC 10/11 查询）。
///
/// crossterm fork 的颜色查询对无响应终端**每次固定等 2s 超时**，两个 slot
/// 共 4s —— macOS Terminal.app、无透传的 tmux/screen、CI/测试用的哑 pty
/// 都不应答，直接表现为 TUI 启动黑屏数秒（叠加 CPR 光标查询可达 6s）。
/// 因此只在已知会应答 OSC 颜色查询的终端上探测；探测失败本就有安全的
/// 样式兜底，跳过只是少了 fg/bg 精确配色。
///
/// `ZHUYE_CLI_COLOR_PROBE=0` 强制关闭，`=1` 强制开启。
fn should_probe_default_colors() -> bool {
    if let Ok(v) = std::env::var("ZHUYE_CLI_COLOR_PROBE") {
        return v != "0";
    }
    use crate::tui_core::terminal_detection::{TerminalName, terminal_info};
    matches!(
        terminal_info().name,
        TerminalName::ITerm2
            | TerminalName::WezTerm
            | TerminalName::Kitty
            | TerminalName::Alacritty
            | TerminalName::Ghostty
            | TerminalName::Rio
            | TerminalName::Foot
            | TerminalName::Konsole
            | TerminalName::Contour
            | TerminalName::Warp
            | TerminalName::VSCode
            | TerminalName::VSCodeInsiders
            | TerminalName::VSCodium
            | TerminalName::Windsurf
            | TerminalName::Cursor
    )
}

fn crossterm_rgb(color: CrosstermColor) -> Option<(u8, u8, u8)> {
    match color {
        CrosstermColor::Rgb { r, g, b } => Some((r, g, b)),
        _ => None,
    }
}

// ── F49:kitty-graphics / Sixel 图片输出协议(渐进式,不追求完整协议) ──
//
// 设计原则(诚实降级):
// - 只有检测为 Kitty 且文件确实是 PNG 时才输出 APC 转义帧;
// - Sixel 本迭代只有协议头/数据透传占位(没有 PNG→Sixel 编码器,
//   完整编解码待后续 TODO),因此输出通道对 Sixel 同样返回 None,
//   绝不把原始文件字节当 Sixel 数据倾倒进终端(乱码);
// - 检测为 None(未知终端 / dumb / CI 哑 pty)时维持现状 —— 输出图片
//   元数据行,绝不输出任何转义序列。

/// 图片输出协议能力。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GraphicsProtocol {
    /// 无图片协议(默认):图片只出元数据行,不输出任何转义。
    #[default]
    None,
    /// kitty graphics protocol(APC `ESC _ G ...;... ESC \`)。
    Kitty,
    /// Sixel(占位:透传 helper 已就绪,完整编解码 TODO)。
    Sixel,
}

/// 检测当前终端的图片输出协议(读取真实环境变量)。
pub fn detect_graphics_protocol() -> GraphicsProtocol {
    detect_graphics_protocol_with(&|key| std::env::var(key).ok())
}

/// 纯函数版协议检测(注入 env 读取闭包,供单测)。
///
/// 判定顺序(保守优先):
/// 1. `TERM == "dumb"` → None(哑终端输出转义必然乱码);
/// 2. kitty:`KITTY_WINDOW_ID` 非空 / `TERM` 含 "kitty" /
///    `TERM_PROGRAM` 含 "kitty" → Kitty;
/// 3. iTerm2 / WezTerm / tmux → Sixel「可尝试」(本迭代仅占位,
///    输出通道仍诚实降级,见 [`image_view_output`]);
/// 4. 其他 → None。
pub fn detect_graphics_protocol_with(env: &dyn Fn(&str) -> Option<String>) -> GraphicsProtocol {
    let term = env("TERM").unwrap_or_default();
    let term_lower = term.to_ascii_lowercase();
    if term_lower == "dumb" {
        return GraphicsProtocol::None;
    }
    let term_program = env("TERM_PROGRAM").unwrap_or_default();
    let program_lower = term_program.to_ascii_lowercase();

    let kitty_window_id = env("KITTY_WINDOW_ID")
        .map(|v| !v.trim().is_empty())
        .unwrap_or(false);
    if kitty_window_id || term_lower.contains("kitty") || program_lower.contains("kitty") {
        return GraphicsProtocol::Kitty;
    }

    // iTerm2 / WezTerm:按任务规格归入「Sixel 可尝试」分组。
    if program_lower.contains("iterm")
        || program_lower.contains("wezterm")
        || env("WEZTERM_VERSION").is_some_and(|v| !v.trim().is_empty())
    {
        return GraphicsProtocol::Sixel;
    }
    // tmux:3.x 起支持透传,但 `$TMUX` 不携带版本号,无法可靠判定 ——
    // 只有 TERM 显式标注 sixel 能力时才标记为可尝试,否则诚实降级 None。
    if env("TMUX").is_some_and(|v| !v.trim().is_empty()) {
        if term_lower.contains("sixel") {
            return GraphicsProtocol::Sixel;
        }
        return GraphicsProtocol::None;
    }
    if term_lower.contains("sixel") {
        return GraphicsProtocol::Sixel;
    }
    GraphicsProtocol::None
}

/// 解析 PNG 的 IHDR 尺寸(宽, 高)。仅做头部校验,不解码像素。
pub fn png_dimensions(png: &[u8]) -> Option<(u32, u32)> {
    // 签名(8B) + chunk 头(4B len + 4B "IHDR") + 13B 数据 → 前 33 字节。
    const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    if png.len() < 33 || png[..8] != PNG_SIGNATURE || &png[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
    let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
    (width > 0 && height > 0).then_some((width, height))
}

/// Kitty 协议最小实现:把 PNG 原始字节组装为单个 APC 帧
/// `ESC _ G f=32,s=<w>,v=<h>,a=T;<base64> ESC \`。
///
/// - `f=32`:载荷为 PNG;`a=T`:传输并立即显示;
/// - `s`/`v`:像素尺寸(从 PNG IHDR 解析;解析失败返回 None,调用方
///   降级为元数据行 —— 宁可不显示也不发尺寸缺失的猜测帧);
/// - 尺寸小于阈值时才单帧发送(超 4MiB base64 的帧不拆块,直接放弃:
///   本迭代不实现 `m=1` 分块续传,诚实降级)。
pub fn kitty_png_frame(png: &[u8]) -> Option<String> {
    let (width, height) = png_dimensions(png)?;
    if png.len() > MAX_KITTY_PNG_BYTES {
        return None;
    }
    use base64::Engine as _;
    let payload = base64::engine::general_purpose::STANDARD.encode(png);
    Some(format!(
        "\x1b_Gf=32,s={width},v={height},a=T,q=2;{payload}\x1b\\"
    ))
}

/// Sixel 透传占位:把已编码的 Sixel 数据包上协议头(`ESC P`)与终止符
/// (`ESC \`)。
///
/// TODO:完整 Sixel 编解码待后续 —— 当前仓库没有通用的 PNG→Sixel
/// 编码器(宠物模块的 [`crate::tui_core::pets::sixel`] 是小尺寸 RGBA
/// 专用编码,不承担通用图片职责),因此输出通道在 Sixel 协议下同样
/// 诚实降级,不会把未编码数据灌进终端。
pub fn sixel_passthrough(encoded_sixel: &str) -> String {
    format!("\x1bP{encoded_sixel}\x1b\\")
}

/// image_view 输出通道(协议门控 + 诚实降级)。
///
/// 返回 `Some(description)` 表示已向终端输出了内联图片,调用方应把
/// 该描述追加到 image_view 的元数据单元格里;返回 `None` 表示降级 ——
/// 调用方维持现状(只输出元数据行),此时绝不输出转义序列。
pub fn image_view_output(protocol: GraphicsProtocol, path: &std::path::Path) -> Option<String> {
    // Screen-reader 会话不输出图形(视觉内容对读屏器毫无意义)。
    if screen_reader_enabled() {
        return None;
    }
    match protocol {
        // Sixel:编解码 TODO,本迭代诚实降级(见 sixel_passthrough 文档)。
        GraphicsProtocol::None | GraphicsProtocol::Sixel => None,
        GraphicsProtocol::Kitty => {
            // 有界读取：先核查普通文件与体积上限，再以 Read::take(MAX+1) 读取防止超大文件 / FIFO OOM。
            let meta = std::fs::metadata(path).ok()?;
            if !meta.is_file() || meta.len() > MAX_KITTY_PNG_BYTES as u64 {
                return None;
            }
            let file = std::fs::File::open(path).ok()?;
            let mut png = Vec::with_capacity(meta.len() as usize);
            file.take((MAX_KITTY_PNG_BYTES + 1) as u64)
                .read_to_end(&mut png)
                .ok()?;
            if png.len() > MAX_KITTY_PNG_BYTES {
                return None;
            }
            let frame = kitty_png_frame(&png)?;
            // 直写 stdout(与 insert_history 同级:发生在 ratatui draw 之外,
            // APC 帧进原生 scrollback,后续重绘只处理文本区)。
            let written =
                io::stdout().write_all(frame.as_bytes()).is_ok() && io::stdout().flush().is_ok();
            if !written {
                return None;
            }
            let (w, h) = png_dimensions(&png)?;
            let kb = png.len().saturating_add(1023) / 1024;
            Some(format!(
                "kitty graphics: displayed inline ({w}x{h} px, {kb} KB)"
            ))
        }
    }
}

// ── F49:screen-reader(读屏)模式 ────────────────────────────────────
//
// 最小诚实集:开关开启时
// ① spinner 动画禁用 → 状态行输出静态「运行中」文本;
// ② 工具输出等富渲染折叠为单行摘要;
// ③ 进度条(上下文条块字形)改为纯文本百分比,动画帧省略。

/// 刷新 `[tui] screen_reader` 进程内缓存（配置热重载时调用）。
pub fn refresh_screen_reader_cache() {
    let val = read_tui_bool_config("screen_reader").unwrap_or(false);
    SCREEN_READER_CFG_CACHE.store(if val { 2 } else { 1 }, Ordering::Release);
}

/// screen-reader 模式是否启用(默认关)。
///
/// 优先级:
/// 1. 环境变量 `ZHUYE_SCREEN_READER`:`1`/`true` 强制开,`0`/`false` 强制关,
///    未知值按关(保守);
/// 2. 配置 `~/.zhuye/config.toml` 的 `[tui] screen_reader = true`（原子缓存，热重载刷新）;
/// 3. 缺省关。
pub fn screen_reader_enabled() -> bool {
    if let Ok(env) = std::env::var("ZHUYE_SCREEN_READER") {
        let trimmed = env.trim();
        if !trimmed.is_empty() {
            return resolve_screen_reader_flag(Some(trimmed), None);
        }
    }
    match SCREEN_READER_CFG_CACHE.load(Ordering::Acquire) {
        1 => false,
        2 => true,
        _ => {
            let val = read_tui_bool_config("screen_reader").unwrap_or(false);
            SCREEN_READER_CFG_CACHE.store(if val { 2 } else { 1 }, Ordering::Release);
            val
        }
    }
}

/// 纯函数版开关解析(供单测)。
fn resolve_screen_reader_flag(env: Option<&str>, cfg_screen_reader: Option<bool>) -> bool {
    match env.map(str::trim).filter(|s| !s.is_empty()) {
        Some("1" | "true" | "TRUE" | "True") => true,
        Some("0" | "false" | "FALSE" | "False") => false,
        // 未知值按关(保守)。
        Some(_) => false,
        None => cfg_screen_reader.unwrap_or(false),
    }
}

pub fn poll_event(timeout: std::time::Duration) -> anyhow::Result<Option<Event>> {
    if !event::poll(timeout)? {
        return Ok(None);
    }
    Ok(Some(event::read()?))
}

pub fn is_exit_key(key: KeyEvent) -> bool {
    matches!(key.code, KeyCode::Char('c')) && key.modifiers.contains(KeyModifiers::CONTROL)
}

#[cfg(test)]
mod terminal_title_tests {

    #[test]
    fn terminal_title_sanitizes_esc_and_control_chars() {
        // 测试 sanitized 字符串逻辑:ESC 和控制字符被移除。
        let title = "ZhuYe · test\x1b\x00\x1f";
        let sanitized: String = title
            .chars()
            .filter(|c| u32::from(*c) >= 0x20)
            .filter(|c| *c != '\x1b')
            .take(80)
            .collect();
        assert!(!sanitized.contains('\x1b'), "ESC should be removed");
        assert!(!sanitized.contains('\x00'), "NUL should be removed");
        assert!(
            !sanitized.contains('\x1f'),
            "Control char should be removed"
        );
        assert_eq!(sanitized, "ZhuYe · test");
    }

    #[test]
    fn terminal_title_truncates_long_title() {
        let title = "a".repeat(100);
        let sanitized: String = title
            .chars()
            .filter(|c| u32::from(*c) >= 0x20)
            .filter(|c| *c != '\x1b')
            .take(80)
            .collect();
        assert_eq!(sanitized.len(), 80, "should be truncated to 80 chars");
    }
}

#[cfg(test)]
mod mouse_flag_tests {
    use super::resolve_mouse_flag;

    /// F49:鼠标捕获默认必须关 —— 硬要求,防止改变现有用户的滚轮行为。
    #[test]
    fn mouse_flag_defaults_off() {
        assert!(!resolve_mouse_flag(None, None));
        assert!(!resolve_mouse_flag(None, Some(false)));
    }

    /// 配置 `[tui] mouse = true` 单独生效;env 未设置时是唯一事实来源。
    #[test]
    fn mouse_flag_config_enables() {
        assert!(resolve_mouse_flag(None, Some(true)));
        // env 显式关可以压过配置开(逃生舱)。
        assert!(!resolve_mouse_flag(Some("0"), Some(true)));
        assert!(!resolve_mouse_flag(Some("false"), Some(true)));
    }

    /// env 显式开/关优先于配置。
    #[test]
    fn mouse_flag_env_overrides_config() {
        assert!(resolve_mouse_flag(Some("1"), Some(false)));
        assert!(resolve_mouse_flag(Some("true"), None));
        assert!(resolve_mouse_flag(Some("1"), Some(true)));
    }

    /// 未知 env 值按关(保守),空串视为未设置(回落配置)。
    #[test]
    fn mouse_flag_unknown_env_values_are_off() {
        assert!(!resolve_mouse_flag(Some("yes"), None));
        assert!(!resolve_mouse_flag(Some("on"), None));
        assert!(resolve_mouse_flag(Some(""), Some(true)), "空串=未设置");
        assert!(resolve_mouse_flag(Some(" 1 "), None), "值两侧空白被 trim");
    }
}

#[cfg(test)]
mod graphics_protocol_tests {
    use super::{
        GraphicsProtocol, detect_graphics_protocol_with, image_view_output, kitty_png_frame,
        png_dimensions, sixel_passthrough,
    };
    use std::collections::HashMap;

    /// 便捷 env 注入表。
    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<&str, String> =
            pairs.iter().map(|(k, v)| (*k, (*v).to_string())).collect();
        move |key| map.get(key).cloned()
    }

    /// 检测矩阵:kitty 系判定为 Kitty。
    #[test]
    fn detects_kitty_by_window_id_term_and_program() {
        let kitty = GraphicsProtocol::Kitty;
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("KITTY_WINDOW_ID", "7")])),
            kitty
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM", "xterm-kitty")])),
            kitty
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM_PROGRAM", "kitty")])),
            kitty
        );
        // 空串 KITTY_WINDOW_ID 不算数(空 = 未设置)。
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("KITTY_WINDOW_ID", "")])),
            GraphicsProtocol::None
        );
    }

    /// 检测矩阵:iTerm2 / WezTerm / tmux(+TERM sixel 标注)→ Sixel 可尝试。
    #[test]
    fn detects_sixel_for_iterm_wezterm_tmux_and_term_sixel() {
        let sixel = GraphicsProtocol::Sixel;
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM_PROGRAM", "iTerm.app")])),
            sixel
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM_PROGRAM", "WezTerm")])),
            sixel
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("WEZTERM_VERSION", "20240203")])),
            sixel
        );
        // tmux:仅 TERM 显式标注 sixel 才可尝试(版本号拿不到,保守)。
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TMUX", "/tmp/tmux-501/default,123,0")])),
            GraphicsProtocol::None
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[
                ("TMUX", "/tmp/tmux-501/default,123,0"),
                ("TERM", "tmux-256color"),
            ])),
            GraphicsProtocol::None
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[
                ("TMUX", "/tmp/tmux-501/default,123,0"),
                ("TERM", "xterm-sixel"),
            ])),
            sixel
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM", "xterm-sixel")])),
            sixel
        );
    }

    /// 检测矩阵:未知终端 / 无 env / dumb → None(诚实降级)。
    #[test]
    fn returns_none_for_unknown_dumb_and_empty_env() {
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[])),
            GraphicsProtocol::None
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM", "xterm-256color")])),
            GraphicsProtocol::None
        );
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM", "vt100")])),
            GraphicsProtocol::None
        );
        // dumb 终端即使带 kitty 痕迹也绝不输出转义(安全优先)。
        assert_eq!(
            detect_graphics_protocol_with(&env_of(&[("TERM", "dumb"), ("TERM_PROGRAM", "kitty"),])),
            GraphicsProtocol::None
        );
    }

    /// 最小合法 PNG 头(签名 + IHDR 1x1)。
    fn tiny_png(width: u32, height: u32) -> Vec<u8> {
        let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        png.extend_from_slice(&[0, 0, 0, 13]); // IHDR 数据长度
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&width.to_be_bytes());
        png.extend_from_slice(&height.to_be_bytes());
        png.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth / color type ...
        png.extend_from_slice(&[0, 0, 0, 0]); // CRC(占位,尺寸解析不校验)
        png
    }

    #[test]
    fn png_dimensions_parses_ihdr() {
        assert_eq!(png_dimensions(&tiny_png(3, 7)), Some((3, 7)));
        assert_eq!(png_dimensions(b"not a png"), None);
        assert_eq!(png_dimensions(&[]), None);
        // 尺寸为 0 的畸形 IHDR 拒绝。
        assert_eq!(png_dimensions(&tiny_png(0, 7)), None);
        // 截断的头拒绝。
        assert_eq!(png_dimensions(&tiny_png(3, 7)[..20]), None);
    }

    #[test]
    fn kitty_frame_assembles_apc_header_base64_and_terminator() {
        let png = tiny_png(2, 5);
        let frame = kitty_png_frame(&png).expect("frame built");
        assert!(frame.starts_with("\x1b_Gf=32,s=2,v=5,a=T,q=2;"));
        // base64 载荷以 PNG 签名开头:0x89PNG → "iVBORw0KGgo"。
        assert!(frame.contains("iVBORw0KGgo"));
        assert!(frame.ends_with("\x1b\\"));
        // 载荷里不允许再出现 ESC(APC 帧内嵌转义会破坏协议)。
        let payload = frame
            .strip_prefix("\x1b_Gf=32,s=2,v=5,a=T,q=2;")
            .unwrap()
            .strip_suffix("\x1b\\")
            .unwrap();
        assert!(!payload.contains('\x1b'), "base64 payload must be clean");
        // 非法输入 → None(诚实降级)。
        assert_eq!(kitty_png_frame(b"garbage"), None);
    }

    #[test]
    fn sixel_passthrough_wraps_protocol_header_and_terminator() {
        assert_eq!(sixel_passthrough("9;1;0q#0"), "\x1bP9;1;0q#0\x1b\\");
    }

    /// 输出通道门控:协议 None / Sixel / 路径不存在 / 非 PNG 一律 None,
    /// 绝不输出转义(诚实降级为元数据行)。
    #[test]
    fn image_view_output_gate_never_emits_without_kitty_and_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("img.png");
        std::fs::write(&path, tiny_png(4, 9)).unwrap();

        // None 协议:即使文件是合法 PNG 也不输出。
        assert_eq!(image_view_output(GraphicsProtocol::None, &path), None);
        // Sixel:编解码 TODO,本迭代同样降级。
        assert_eq!(image_view_output(GraphicsProtocol::Sixel, &path), None);
        // Kitty + 不存在的文件 → None。
        let missing = dir.path().join("missing.png");
        assert_eq!(image_view_output(GraphicsProtocol::Kitty, &missing), None);
        // Kitty + 非 PNG 内容 → None(不把乱数据当图片发)。
        let junk = dir.path().join("junk.png");
        std::fs::write(&junk, b"hello").unwrap();
        assert_eq!(image_view_output(GraphicsProtocol::Kitty, &junk), None);
    }
}

#[cfg(test)]
mod screen_reader_flag_tests {
    use super::resolve_screen_reader_flag;

    /// 默认关(与 mouse 同款硬要求:不改变现有用户行为)。
    #[test]
    fn screen_reader_defaults_off() {
        assert!(!resolve_screen_reader_flag(None, None));
        assert!(!resolve_screen_reader_flag(None, Some(false)));
    }

    /// env 显式开/关优先于配置。
    #[test]
    fn screen_reader_env_overrides_config() {
        assert!(resolve_screen_reader_flag(Some("1"), None));
        assert!(resolve_screen_reader_flag(Some("true"), Some(false)));
        assert!(!resolve_screen_reader_flag(Some("0"), Some(true)));
        assert!(!resolve_screen_reader_flag(Some("false"), Some(true)));
    }

    /// 配置 `[tui] screen_reader = true` 单独生效;未知值按关。
    #[test]
    fn screen_reader_config_enables_and_unknown_env_is_off() {
        assert!(resolve_screen_reader_flag(None, Some(true)));
        assert!(!resolve_screen_reader_flag(Some("yes"), None));
        assert!(!resolve_screen_reader_flag(Some("on"), None));
        assert!(
            resolve_screen_reader_flag(Some(""), Some(true)),
            "空串=未设置"
        );
        assert!(
            resolve_screen_reader_flag(Some(" 1 "), None),
            "值两侧空白被 trim"
        );
    }

    #[test]
    fn panic_restore_sequence_covers_raw_mode_and_alt_screen() {
        let mut buf = Vec::new();
        super::write_panic_restore_sequences(&mut buf, true, true).expect("write restore");
        let s = String::from_utf8_lossy(&buf);
        // 必须包含退出同步更新、退出备屏、关闭滚动映射、关闭鼠标捕获、关闭括号粘贴、显示光标、复位滚动区
        assert!(s.contains("\x1b[?2026l"), "missing sync update end: {s:?}");
        assert!(s.contains("\x1b[?1007l"), "missing alt scroll off: {s:?}");
        assert!(s.contains("\x1b[?1049l"), "missing leave alt screen: {s:?}");
        assert!(
            s.contains("\x1b[?2004l"),
            "missing disable bracketed paste: {s:?}"
        );
        assert!(s.contains("\x1b[?25h"), "missing show cursor: {s:?}");
        assert!(s.contains("\x1b[r"), "missing reset scroll region: {s:?}");
    }

    /// 回归:恢复序列必须**完整写出鼠标捕获关闭的全部 ANSI 序列**。
    ///
    /// 此前实现用 `crossterm::queue!(w, DisableMouseCapture)`,在 Windows 上
    /// 该命令走 crossterm 的 WinAPI 分支,要求「原始控制台模式」已被
    /// `EnableMouseCapture` 初始化过;恢复路径往往发生在鼠标捕获从未启用
    /// 的场景,crossterm 直接返回 `Initial console modes not set`,整条
    /// 恢复序列写不出去(Windows CI `test (windows)` 恒红)。
    ///
    /// 断言口径:逐条对齐 crossterm `DisableMouseCapture::write_ansi` 的
    /// 五条序列,缺一条即红 —— 变异验证:摘掉任意一条即翻红。
    #[test]
    fn panic_restore_sequence_disables_all_mouse_capture_modes() {
        let mut buf = Vec::new();
        super::write_panic_restore_sequences(&mut buf, false, true).expect("write restore");
        let s = String::from_utf8_lossy(&buf);
        for seq in [
            "\x1b[?1006l",
            "\x1b[?1015l",
            "\x1b[?1003l",
            "\x1b[?1002l",
            "\x1b[?1000l",
        ] {
            assert!(s.contains(seq), "missing mouse capture off {seq:?}: {s:?}");
        }
    }

    /// 回归:未启用鼠标捕获时,恢复序列**不得**发鼠标捕获关闭序列。
    ///
    /// `mouse=false` 是「本会话从未开过鼠标捕获」的精确表达;此时多发
    /// `?1000l` 等序列属于无意义转义(与 `TerminalGuard::drop` 里
    /// 「只在确实启用过时才发 DisableMouseCapture」的口径一致)。
    #[test]
    fn panic_restore_sequence_skips_mouse_off_when_not_enabled() {
        let mut buf = Vec::new();
        super::write_panic_restore_sequences(&mut buf, false, false).expect("write restore");
        let s = String::from_utf8_lossy(&buf);
        assert!(
            !s.contains("\x1b[?1000l"),
            "unexpected mouse capture off: {s:?}"
        );
        // 未启用鼠标时,其余复位序列仍须齐全。
        assert!(s.contains("\x1b[?2026l"), "missing sync update end: {s:?}");
        assert!(
            s.contains("\x1b[?2004l"),
            "missing disable bracketed paste: {s:?}"
        );
        assert!(s.contains("\x1b[?25h"), "missing show cursor: {s:?}");
        assert!(s.contains("\x1b[r"), "missing reset scroll region: {s:?}");
    }

    /// 回归:恢复序列在**任何组合**下都不得返回错误。
    ///
    /// 恢复路径的语义是「尽力复位」:单条命令失败不应中断其余复位动作。
    /// 旧实现把 `crossterm::queue!` 的 `?` 直接向上传播,Windows 上
    /// `DisableMouseCapture` 报错即整条序列中断,终端停在 raw mode 残态。
    #[test]
    fn panic_restore_sequence_never_fails_for_any_flag_combination() {
        for alt_screen in [false, true] {
            for mouse in [false, true] {
                let mut buf = Vec::new();
                super::write_panic_restore_sequences(&mut buf, alt_screen, mouse)
                    .expect("restore sequences must never fail");
                assert!(!buf.is_empty(), "restore sequences must not be empty");
            }
        }
    }
}
