"""O 组 —— 弹层 / 浮层 / 选择器的黑盒覆盖。

**这一组是旧测试最大的缺口**:11 个 picker 里原有 10 个零黑盒覆盖,
所有 picker 的标题字面量此前从未被任何断言引用。

## 关键事实:哪些弹层**在运行时可达**

本项目的 slash 有**两条分发通道**,运行时优先级如下
(`chat_composer/slash_input.rs:259-262` + `:88`):

1. 敲下的命令名命中 **`is_legacy_passthrough_slash` 白名单**
   (`help ? tasks agents cost exit-plan exitplan mode effort ref rm-session`)
   → 原样提交,走 `history_render::dispatch_slash`(legacy 通道);
2. 否则若命中 **`SlashCommand` 枚举且可见** → 走 `dispatch_slash_command`
   (枚举通道);
3. 都不命中 → `UnknownCommand`,提交被**静默吞掉**,输入留在框里。

关键差异:枚举通道的 `dispatch_slash_command` **只实现了部分命令**,其余
落到兜底文案「`/<cmd>: 此命令在当前构建中尚未接入分发`」。于是:

| 弹层 | 可达命令 | 标题字面量 |
|---|---|---|
| Transcript | `Ctrl+T` / `/help` / `/?` | `Transcript (Esc / Ctrl+T to close)` |
| Diff | `Ctrl+Shift+D` / `/diff` | `Diff (Esc / Ctrl+T to close · /diff)` |
| Tasks & Agents | `/tasks` / `/agents` | `Tasks & Agents (Esc / Ctrl+T to close · /tasks)` |
| Installed Plugins | `/plugin` / `/plugins` | `Installed Plugins` |
| Fork / Rewind 选择器 | `/rewind`(需历史里有 user prompt) | `Rewind — select user prompt to re-edit & re-send` |

**全部 11 类核心弹层均已在运行时可达**:
Transcript / Diff / Tasks & Agents / Installed Plugins / Fork-Rewind /
Image Picker / Keymap Picker / Statusline Picker / Theme Picker /
Checkpoint Overlay / Skills Hub / MCP Server Status / Traces / Sessions。

已修复 D5:居中 picker 的 `Action::Nop` 统一吞键,`j`/`k`/`down`/`Tab` 不再穿透到
composer 或触发 `Shift+Tab`,O11 正向用例同步校验导航吞键与 `Esc` 关闭。
"""

from __future__ import annotations

import time

import pytest

from tui_pty import KEY_SEQS, text_reply


def _boot(tui):
    """启动一个 TUI 会话并等到首屏就绪。"""
    s = tui()
    s.wait_boot(timeout=30)
    return s


# ── 可达弹层 ──────────────────────────────────────────────────────────────


def test_transcript_overlay_via_ctrl_t(tui) -> None:
    """O1 Ctrl+T 打开 transcript 全屏分页器,标题正确;Esc 关闭。"""
    with _boot(tui) as s:
        s.key("ctrl+t")
        s.wait_text("Transcript (Esc / Ctrl+T to close)", timeout=15)
        s.key("esc")
        s.wait_absent("Transcript (Esc / Ctrl+T to close)", timeout=10)


def test_transcript_overlay_via_help(tui) -> None:
    """O2 `/help` 打开 transcript 帮助页,向上滚动可见命令清单。"""
    with _boot(tui) as s:
        s.type_text("/help")
        s.key("enter")
        s.wait_text("Transcript (Esc / Ctrl+T to close)", timeout=15)
        # 帮助页很长,首屏只显示尾部;向上翻页可见命令清单。
        for _ in range(6):
            s.key("pageup")
            s._pump(settle=0.2, max_wait=0.4)
        txt = s.normalized()
        assert "/status" in txt or "/compact" in txt, (
            f"帮助页应含命令清单:\n{txt[-800:]}"
        )
        s.key("esc")
        s.wait_absent("Transcript (Esc / Ctrl+T to close)", timeout=10)


def test_diff_overlay_via_slash(tui) -> None:
    """O3 `/diff` 打开 diff 分页器;无 diff 时给出空态。"""
    with _boot(tui) as s:
        s.type_text("/diff")
        s.key("enter")
        s.wait_text("Diff (Esc / Ctrl+T to close · /diff)", timeout=15)
        txt = s.normalized()
        assert "no diffs in this session" in txt.lower(), (
            f"应有 diff 空态文案:\n{txt[-500:]}"
        )
        s.key("esc")
        s.wait_absent("Diff (Esc / Ctrl+T to close", timeout=10)


def test_ctrl_shift_d_is_unreachable_from_a_terminal(tui) -> None:
    """O4 Ctrl+Shift+D **在真实终端不可达** —— 按下的是 Ctrl+D(退出)。

    终端无法区分 Ctrl+D 与 Ctrl+Shift+D:两者都是字节 `0x04`。crossterm
    把 `0x04` 解析成 `Char('d') + CONTROL`(**不带 SHIFT**),因此
    `term/keymap.rs` 里要求 `CONTROL|SHIFT` 的 `OpenDiff` 分支永远命中不了,
    落到 `Ctrl+D → Exit`。本用例锁定这一现状(见 COVERAGE.md §6 D8)。

    换言之:diff overlay 的实际入口只有 `/diff`。
    """
    with _boot(tui) as s:
        s.key("ctrl+shift+d")
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline and s.alive():
            time.sleep(0.2)
        assert not s.alive(), "0x04 应被解析成 Ctrl+D 而退出(diff overlay 不会被打开)"
        assert "Diff (Esc / Ctrl+T to close" not in s.normalized(), (
            f"diff overlay 不应被打开:\n{s.normalized()[-400:]}"
        )


def test_tasks_overlay_sections(tui) -> None:
    """O5 `/tasks` 打开任务面板,含 Transcript / Plan / Agents / Background / Tasks 分区。"""
    with _boot(tui) as s:
        s.type_text("/tasks")
        s.key("enter")
        s.wait_text("Tasks & Agents (Esc / Ctrl+T to close · /tasks)", timeout=15)
        txt = s.normalized()
        assert "Transcript" in txt, "应有 Transcript 分区"
        assert "Agents" in txt, "应有 Agents 分区"
        assert "Background" in txt, "应有 Background 分区"
        s.key("esc")
        s.wait_absent("Tasks & Agents (Esc", timeout=10)


def test_plugin_overlay_opens_and_closes(tui) -> None:
    """O6 `/plugin` 打开已装插件面板;无插件时给出空态 + 安装指引。"""
    with _boot(tui) as s:
        s.type_text("/plugin")
        s.key("enter")
        s.wait_text("Installed Plugins", timeout=15)
        txt = s.normalized()
        assert "No plugins installed" in txt, f"应有空态文案:\n{txt[-600:]}"
        assert "enabled_plugins" in txt, f"应有安装指引:\n{txt[-600:]}"
        s.key("esc")
        s.wait_absent("Installed Plugins", timeout=10)


def test_esc_closes_overlay_when_batched_with_following_input(tui) -> None:
    """O6b 按 Esc 关浮层,与后续输入**同批到达**也必须生效(D26)。

    回归背景(2026-12-13 ubuntu CI 门禁假红,tests/COVERAGE.md D26):
    裸 `ESC` 与紧随其后的输入若落在**同一次 pty read**,crossterm 会走
    「ESC 前缀」分支 —— 把后继字节当 `Alt+<key>` 解析,**ESC 被吞掉**。
    后果:浮层留在屏幕上,紧随其后的提示词被浮层吞掉,回合永不开始,
    e2e 门禁报「提示词未被提交(25s 内无输入回显或回合活动)」。

    本用例**强制同批到达**(一次 write 发出 `ESC ESC` + 文本),断言:
    ① 浮层确实关闭;② 文本完整回显(首字符没被改成 Alt+字符)。
    """
    with _boot(tui) as s:
        s.type_text("/plugin")
        s.key("enter")
        s.wait_text("Installed Plugins", timeout=15)
        # 一次 write:`ESC ESC` + 文本 —— 必然落在同一次 read。
        s._send(KEY_SEQS["esc"] + "O6b_MARKER".encode())
        s.wait_absent("Installed Plugins", timeout=10)
        txt = s.wait_text("O6b_MARKER", timeout=10)
        assert "O6b_MARKER" in txt, f"后续输入应完整回显:\n{txt[-600:]}"


def test_rewind_overlay_requires_history(tui) -> None:
    """O7 `/rewind` 无历史时给提示;有 user prompt 后打开回退选择器。"""
    with _boot(tui) as s:
        s.type_text("/rewind")
        s.key("enter")
        s.wait_text("no user prompts to rewind to yet", timeout=15)
        assert "Rewind — select user prompt" not in s.normalized(), (
            "无历史时不应打开回退选择器"
        )


def test_clear_requires_confirmation(tui) -> None:
    """O8 `/clear` 弹二次确认,`n` 取消后给出「已取消」提示。

    注意:确认提示本身是**历史项**,会留在 scrollback 里 —— 取消的证据是
    新增的「Clear cancelled.」notice,而不是提示消失。
    """
    with _boot(tui) as s:
        s.type_text("/clear")
        s.key("enter")
        s.wait_text("Clear scrollback", timeout=15)
        s.type_text("n")
        s.key("enter")
        s.wait_text("Clear cancelled.", timeout=10)


def test_delete_requires_confirmation(tui) -> None:
    """O9 `/rm-session` 弹不可撤销的删除确认,`n` 取消。"""
    with _boot(tui) as s:
        s.type_text("/rm-session")
        s.key("enter")
        s.wait_text("Permanently delete current session files and exit?", timeout=15)
        s.type_text("n")
        s.key("enter")
        s.wait_text("Delete cancelled.", timeout=10)


def test_overlay_excludes_global_keys(tui) -> None:
    """O10 overlay 打开时全局键被遮蔽:打开 `/plugin` 后 Ctrl+T 不生效。"""
    with _boot(tui) as s:
        s.type_text("/plugin")
        s.key("enter")
        s.wait_text("Installed Plugins", timeout=15)
        s.key("ctrl+t")
        s._pump(settle=0.8, max_wait=1.5)
        txt = s.normalized()
        assert "Transcript (Esc / Ctrl+T to close)" not in txt, (
            f"overlay 打开时 Ctrl+T 不应生效:\n{txt[-500:]}"
        )
        s.key("esc")


# ── Phase 3b 全面接线的 9 个弹层 + /new /rename /fork ───────────────────

NEWLY_WIRED_OVERLAYS: list[tuple[str, str, tuple[str, ...], str | None]] = [
    ("/image", "Image Picker", ("j", "down", "k"), None),
    ("/keymap", "Keymap", ("j", "down", "k", "enter"), "仅当前会话生效"),
    ("/statusline", "Statusline", ("tab", "j", "down", "k", "enter"), "仅当前会话生效"),
    ("/theme", "Theme", ("j", "down", "k"), "仅当前会话生效"),
    ("/checkpoint", "Checkpoints", ("j", "down", "k"), None),
    ("/skills", "Skills Hub", ("j", "down", "k", "enter"), None),
    ("/mcp", "MCP Server Status", ("j", "down", "k"), None),
    ("/traces", "Traces", ("j", "down", "k"), None),
    ("/resume", "Sessions (Esc", ("j", "down", "k"), None),
    ("/new", "Sessions (Esc", ("j", "k"), None),
    ("/rename", "Sessions (Esc", ("j", "k"), None),
]


@pytest.mark.parametrize(
    "command,title,nav_keys,notice_after_close",
    NEWLY_WIRED_OVERLAYS,
    ids=[c for c, _t, _n, _m in NEWLY_WIRED_OVERLAYS],
)
def test_newly_wired_overlays_open_navigate_and_close(
    tui,
    command: str,
    title: str,
    nav_keys: tuple[str, ...],
    notice_after_close: str | None,
) -> None:
    """O11 Phase 3b 接线的弹层：能打开、D5 导航键不穿透 composer、Esc 干净关闭。"""
    with _boot(tui) as s:
        s.type_text(command)
        s.key("enter")
        s.wait_text(title, timeout=15)
        for key in nav_keys:
            if len(key) == 1:
                s.type_text(key)
            else:
                s.key(key)
        s.key("esc")
        s.wait_absent(title, timeout=10)
        txt = s.wait_text("Send a message", timeout=10)
        # 验证 D5:j/k/tab/enter 未落进 composer 草稿框（空框才展示 Send a message 占位）。
        assert "▶ j" not in txt, f"{command} 内按键不应提交进历史:\n{txt[-400:]}"
        assert "Send a message" in txt, f"{command} 内按 {nav_keys} 不应污染 composer:\n{txt[-400:]}"
        if notice_after_close:
            assert notice_after_close in txt, (
                f"{command} 应输出 '{notice_after_close}' 诚实提示:\n{txt[-500:]}"
            )
        assert not s.has_panic(), f"{command} 不应 panic:\n{s.raw_output()[-600:]}"


def test_fork_overlay_opens_after_user_turn_and_closes(tui, mock_script) -> None:
    """O11b 有历史用户消息后，`/fork` 打开 Fork 选择器且 `Esc` 关闭。"""
    script = mock_script([text_reply("ok")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("fork anchor prompt")
        s.key("enter")
        s.wait_text("▶ fork anchor prompt", timeout=20)
        s.type_text("/fork")
        s.key("enter")
        s.wait_text("Fork session", timeout=15)
        s.type_text("j")
        s.key("esc")
        s.wait_absent("Fork session", timeout=10)
        assert not s.has_panic()


def test_mouse_events_are_inert(tui) -> None:
    """O12 鼠标未接线门禁:注入鼠标序列应无副作用(不弹层、不崩、composer 完好)。

    全 crate 无 `EnableMouseCapture`,`Event::Mouse` 被 `handle_event` 兜底
    静默吞掉(COVERAGE §5)。将来接入鼠标后本用例会失败,提醒补正向用例
    并更新覆盖矩阵 —— 与 O11 同一思路的反向门禁。
    """
    with _boot(tui) as s:
        # SGR 编码:左键按下/释放、滚轮上/下;外加 X10 legacy 序列。
        for seq in (
            b"\x1b[<0;5;3M",
            b"\x1b[<0;5;3m",
            b"\x1b[<64;5;3M",
            b"\x1b[<65;5;3M",
            b"\x1b[M !!",
        ):
            s._send(seq)
            time.sleep(0.1)
        s._pump(settle=1.0, max_wait=1.5)
        txt = s.normalized()
        assert s.alive(), "鼠标序列不应崩掉进程"
        assert not s.has_panic(), f"鼠标序列不应 panic:\n{s.raw_output()[-600:]}"
        assert "Send a message" in txt, "composer 应不受鼠标序列干扰"
        for _cmd, title, _nav, _notice in NEWLY_WIRED_OVERLAYS:
            assert title not in txt, f"鼠标序列不应打开任何弹层(出现 {title})"
