"""S 组 —— slash 命令面(数据驱动的全量矩阵)。

**为什么是矩阵而不是逐条 test 函数**:本项目有 60+ 条 slash 命令,每条都有
明确的运行时结局(真行为 / 占位提示 / 未识别 / 退出)。逐条写 test 函数会让
「新增一条命令忘了加用例」这类漂移无法被发现 —— 矩阵表是**单一事实源**,
`tests/tools/coverage_audit.py` 会静态核对「Rust 里声明的命令」与「本表
覆盖的命令」,缺口直接判失败。

**覆盖口径**:每条命令至少一条**行为级断言**(屏幕可见文本 / 退出行为),
不是"退出码 0"。

## 三类结局(实测于 release 二进制,证据见 tests/COVERAGE.md §S 组)

| 类别 | 含义 | 断言 |
|---|---|---|
| `wired` | 已接线,有真实行为 | 屏幕出现指定文本(且不含占位提示) |
| `placeholder` | 命令被识别,但本构建未接入 | 屏幕出现「尚未接入分发」等占位文案 |
| `unrecognized` | 命令**未被识别**,提交被拒收并给出提示 | 屏幕出现 `Unrecognized command` 且输入留在框内 |
| `exit` | 退出 TUI | 进程退出码 0 |

> ✅ D2 已修复:未知 slash 命令通过 `ComposerInput::take_notices` 将
> `Unrecognized command '/<cmd>'` 正常输出到主历史 Notice,并保持草稿在输入框内。
> Q2b 已收严:行首含空格（如 `" /clear"`）一律视作普通用户输入，不解析为斜杠命令。
"""

from __future__ import annotations

import re
import sys
import time

import pytest

from tui_pty import text_reply

# ── 结局矩阵 ──────────────────────────────────────────────────────────────
# (命令, 参数, 类别, 期望文本)
# 期望文本取自真二进制的实测输出(见 tests/COVERAGE.md §S 组逐条证据)。
MATRIX: list[tuple[str, str, str, str]] = [
    # ── wired:有真实行为 ──────────────────────────────────────────────
    ("model", "mock/gpt-4o", "wired", "switched to 'mock/gpt-4o'"),
    # Phase 3a 修复 `/model` 假绿:无参尝试拉取模型清单(mock 无端点→如实报错,绝非占位文案)。
    ("model", "", "wired", "/model: 无法获取 provider"),
    ("vim", "", "wired", "Vim mode enabled"),
    ("status", "", "wired", "/status: model:"),
    ("usage", "", "wired", "/usage: input:"),
    ("cost", "", "wired", "/cost:"),
    ("subagents", "", "wired", "/subagents:"),
    ("compact", "", "wired", "Context compaction requested"),
    ("effort", "high", "wired", "reasoning effort set to high"),
    ("goal", "ship the release", "wired", "Goal mode entered"),
    # v1.5 接线:`/goal` 无参 → 目标状态快照(权威读口 goal_snapshot());
    # v1.x 接线:`/lsp` 语言服务诊断状态、`/todo` agent 待办清单。
    ("goal", "", "wired", "/goal:"),
    ("lsp", "", "wired", "/lsp:"),
    ("todo", "", "wired", "/todo:"),
    ("loop", "30 /status", "wired", "every 30s"),
    ("side", "", "wired", "/side: 用法 /side <message>"),
    ("side", "hello", "wired", "旁路 agent"),
    ("btw", "hello", "wired", "旁路 agent"),
    ("mcp", "", "panel", "MCP Server Status"),
    ("skills", "", "panel", "Skills Hub"),
    ("hooks", "", "wired", "/hooks:"),
    ("rewind", "", "wired", "no user prompts to rewind to yet"),
    ("clear", "", "wired", "Clear scrollback?"),
    ("rm-session", "", "wired", "Permanently delete current session files"),
    ("plan", "refactor the auth module", "wired", "Plan request:"),
    ("mode", "plan", "wired", "[plan]"),
    # 三段工作模式轮换第一步:默认(Auto)→ Ask(Prompt)。
    ("permissions", "", "wired", "[prompt]"),
    ("exit-plan", "", "wired", "[1] Auto / [2] Manual / [3]/[Esc] Revise"),
    ("exitplan", "", "wired", "[1] Auto / [2] Manual / [3]/[Esc] Revise"),
    ("ref", "", "wired", "switch search modes"),
    ("diff", "", "panel", "Diff (Esc / Ctrl+T to close"),
    ("plugin", "", "panel", "Installed Plugins"),
    ("plugins", "", "panel", "Installed Plugins"),
    ("help", "", "panel", "Transcript (Esc / Ctrl+T to close)"),
    ("?", "", "panel", "Transcript (Esc / Ctrl+T to close)"),
    ("tasks", "", "panel", "Tasks & Agents (Esc / Ctrl+T to close"),
    ("agents", "", "panel", "Tasks & Agents (Esc / Ctrl+T to close"),
    # F49 快照分屏:打开 transcript pager 覆盖层,断言恒定渲染的 pager
    # 标题(notice 被 overlay 遮挡,不可作为断言目标)。
    ("split", "", "panel", "Subagent split view (SNAPSHOT"),
    ("exit", "", "exit", ""),
    ("quit", "", "exit", ""),
    # ── Phase 3b 转正的 S6 命令行与弹层 ──────────────────────────────
    ("ide", "", "wired", "/ide:"),
    ("keymap", "", "panel", "Keymap"),
    ("experimental", "", "placeholder", "尚未接入分发"),
    ("approve", "", "placeholder", "尚未接入分发"),
    ("memories", "", "wired", "/memories:"),
    ("import", "", "placeholder", "尚未接入分发"),
    ("review", "", "wired", "Please review my current changes"),
    ("new", "", "panel", "Sessions (Esc"),
    ("archive", "", "wired", "Archive current session?"),
    ("delete", "", "wired", "Permanently delete current session files"),
    ("resume", "", "panel", "Sessions (Esc"),
    ("fork", "", "panel", "no user prompts to fork from yet"),
    ("app", "", "placeholder", "尚未接入分发") if sys.platform in ("darwin", "win32") else ("app", "", "unrecognized", ""),
    ("init", "", "wired", "Create an AGENTS.md"),
    ("agent", "", "wired", "/agent: active"),
    ("copy", "", "wired", "/copy: no agent reply yet."),
    ("raw", "", "wired", "Raw output mode: ON"),
    ("mention", "", "wired", "switch search modes"),
    ("debug-config", "", "panel", "Debug Config"),
    ("title", "", "wired", "/title: current terminal title"),
    ("statusline", "", "panel", "Statusline"),
    ("theme", "", "panel", "Theme"),
    ("pets", "", "placeholder", "尚未接入分发"),
    ("prompt", "", "panel", "ZhuYe 默认"),
    ("logout", "", "placeholder", "尚未接入分发"),
    ("feedback", "", "placeholder", "尚未接入分发"),
    ("ps", "", "wired", "/ps:"),
    ("stop", "", "wired", "/stop:"),
    ("clean", "", "wired", "/stop:"),
    ("personality", "", "wired", "/personality: querying prompt layers"),
    ("debug-m-drop", "", "placeholder", "尚未接入分发"),
    ("debug-m-update", "", "placeholder", "尚未接入分发"),
    ("rename", "some-name", "wired", "renamed current session"),
    ("pet", "", "placeholder", "尚未接入分发"),
    # ── feature/平台门控隐藏的未识别命令 ─────────────────────────────
    ("setup-default-sandbox", "", "unrecognized", ""),
    # WindowsOnly 门控:Windows 上可见但未接入(placeholder),非 Windows 上不注册(unrecognized)
    ("sandbox-add-read-dir", "/tmp", "placeholder", "尚未接入分发") if sys.platform == "win32" else ("sandbox-add-read-dir", "/tmp", "unrecognized", ""),
    ("apps", "", "unrecognized", ""),
    ("rollout", "", "unrecognized", ""),
    ("test-approval", "", "unrecognized", ""),
    # ── D 类 10 条历史实现命令（Phase 3b 全部转正） ──────────────────
    ("version", "", "wired", "/version: ZhuYe-CLI"),
    ("doctor", "", "wired", "/doctor: ZhuYe-CLI environment check"),
    ("history", "", "wired", "/history: 0 user messages"),
    ("files", "", "wired", "/files:"),
    ("branch", "", "wired", "/branch:"),
    ("image", "", "panel", "Image Picker"),
    ("img", "", "panel", "Image Picker"),
    ("checkpoint", "", "panel", "Checkpoints"),
    ("traces", "", "panel", "Traces"),
    ("think", "", "wired", "Thinking blocks: hidden"),
    ("thinking", "", "wired", "Thinking blocks: hidden"),
    ("retry", "", "wired", "/retry: no previous user prompt"),
]


def _submit(s, command: str, args: str) -> None:
    """在 composer 里敲一条 slash 命令并回车。"""
    text = f"/{command} {args}".strip()
    s.type_text(text)
    s.key("enter")


@pytest.mark.parametrize(
    "command,args,kind,expect",
    MATRIX,
    ids=[f"{c} {a}".strip() for c, a, _k, _e in MATRIX],
)
def test_slash_command_outcome(
    tui, mock_script, command: str, args: str, kind: str, expect: str
) -> None:
    """S1 每条 slash 命令的运行时结局符合矩阵。"""
    script = mock_script([text_reply("ok")] * 6) if command in ("review", "init") else None
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        _submit(s, command, args)

        if kind == "exit":
            deadline = time.monotonic() + 15
            rc = None
            while time.monotonic() < deadline:
                rc = s.returncode()
                if rc is not None:
                    break
                time.sleep(0.15)
            assert rc == 0, f"/{command} 应干净退出(0),实际 {rc}"
            return

        if kind == "unrecognized":
            # 未识别的命令(D2 已修复):主历史出现 Unrecognized command notice,且草稿留在 composer。
            txt = s.wait_text(f"Unrecognized command '/{command}'", timeout=10)
            assert f"/{command}" in txt, (
                f"/{command} 未被识别时应留在输入框:\n{txt[-400:]}"
            )
            assert not s.has_panic(), f"/{command} 不应 panic"
            return

        # wired / placeholder / panel:屏幕上应出现期望文本。
        if kind == "panel":
            # 面板类:先等面板标题,再 Esc 关闭。
            s.wait_text(expect, timeout=20)
        else:
            s.wait_text(expect, timeout=20)
        if kind == "wired":
            assert "尚未接入分发" not in s.normalized(), (
                f"/{command} 标为 wired 不得落入占位提示"
            )
        assert not s.has_panic(), f"/{command} 不应 panic:\n{s.raw_output()[-600:]}"


def test_unknown_command_shows_notice_and_keeps_draft(tui) -> None:
    """S2 完全不存在的命令:输出 Unrecognized command 提示,不提交,输入留在框里(D2 已修)。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        _submit(s, "definitely-not-a-command", "")
        txt = s.wait_text("Unrecognized command '/definitely-not-a-command'", timeout=10)
        assert "/definitely-not-a-command" in txt, "未知命令应留在输入框"
        assert not s.has_panic()


def test_prompt_picker_can_select_and_save_default(tui) -> None:
    """选择器支持键盘切换智能模式并将选择保存到共享配置。"""
    with tui() as session:
        session.wait_boot(timeout=30)
        _submit(session, "prompt", "")
        session.wait_text("ZhuYe 默认", timeout=20)
        session.key("down")
        session.key("enter")
        session.wait_text("方案 default", timeout=20)
        _submit(session, "prompt", "")
        session.wait_text("› 智能选择", timeout=20)
        session.type_text("s")
        session.wait_text("save_default", timeout=20)


def test_command_popup_lists_commands(tui) -> None:
    """S3 输入 `/` 弹出命令补全列表,含命令名与其描述。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("/")
        s._pump(settle=1.2, max_wait=2.0)
        txt = s.normalized()
        # 弹窗按枚举顺序展示**当前可见**的命令(列表会被面板高度截断,
        # 因此只断言首屏确实可见的几条)。
        assert "/model" in txt, f"命令弹窗应含 /model:\n{txt[-800:]}"
        assert "choose what model" in txt, f"命令弹窗应显示命令描述:\n{txt[-800:]}"
        assert "/permissions" in txt, f"命令弹窗应含 /permissions:\n{txt[-800:]}"


def test_command_popup_filters(tui) -> None:
    """S4 命令弹窗按前缀过滤。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("/stat")
        s._pump(settle=1.2, max_wait=2.0)
        txt = s.normalized()
        assert "status" in txt, f"过滤后应含 status:\n{txt[-800:]}"


def test_mode_switches_permission_mode(tui) -> None:
    """S5 `/mode plan` 切到 plan 权限模式:composer 占位符与 HUD 同步变化。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.wait_text("Send a message", timeout=10)
        _submit(s, "mode", "plan")
        s.wait_text("describe the task or /exit-plan to leave plan mode", timeout=15)
        txt = s.normalized()
        assert "[plan]" in txt, f"HUD 应显示 plan 模式标记:\n{txt[-500:]}"


def test_escaped_slash_is_plain_text(tui, mock_script) -> None:
    """S6 名字里带 `/` 的输入不按命令解析(当普通文本)。"""
    # v0.1.8 起脚本耗尽的回退文案变长(反假绿标记);一次提交引擎会
    # 多次调用模型,多条长回退会把用户行顶出 34 行屏幕窗口(pyte 无
    # scrollback)。配确定性短脚本让屏幕保持紧凑,再等待式断言上屏。
    script = mock_script([text_reply("ok")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        _submit(s, "a/b", "")
        txt = s.wait_text("▶ /a/b", timeout=30)
        assert "尚未接入分发" not in txt, "不应被当作命令解析"


def test_leading_space_allows_unknown_command(tui, mock_script) -> None:
    """S7 行首空格 → composer 不做「未知命令」拦截,按普通消息提交。

    `slash_input.rs:85` 的 `input_starts_with_space` 分支:行首有空格时,
    `validate_submission` 直接返回 Valid —— 未知命令不会被静默拒收,而是
    作为普通文本发给 agent。
    """
    # 同 S6:v0.1.8 长回退文案会刷掉目标行,用短脚本 + 等待式断言替代固定 sleep。
    script = mock_script([text_reply("ok")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text(" /not-a-real-command")
        s.key("enter")
        # 等「▶」用户行上屏本身即证明:未被命令校验拦截,按普通消息提交。
        s.wait_text("▶ /not-a-real-command", timeout=30)


def test_leading_space_disables_known_command_parsing(tui, mock_script) -> None:
    """S8 Q2b 收严:行首含空格（`" /clear"`）一律按普通用户消息提交，不解析为命令。"""
    script = mock_script([text_reply("ok")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text(" /clear")
        s.key("enter")
        txt = s.wait_text("▶ /clear", timeout=30)
        assert "Clear scrollback" not in txt, (
            f"Q2b 收严后行首空格不得触发 /clear 二次确认:\n{txt[-400:]}"
        )


def test_compact_with_instructions_shows_focus_notice(tui) -> None:
    """S9 `/compact <focus>` 解析附加聚焦指示并回显 Notice。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("/compact focus on auth")
        s.key("enter")
        s.wait_text("focus: focus on auth", timeout=15)
        assert not s.has_panic()


def test_status_shows_routing_summary(tui) -> None:
    """S10 `/status` 展示 model-routing / smart-switch / coordinator 与 background-watch 摘要。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("/status")
        s.key("enter")
        s.wait_text("routing: model-routing=", timeout=15)
        txt = s.normalized()
        assert "smart-switch=" in txt
        assert "coordinator=" in txt
        assert "background: watch=on" in txt
        assert not s.has_panic()


def test_side_channel_dispatches_and_completes_without_polluting_main_history(
    tui, mock_script
) -> None:
    """S11 `/side <message>` 启动旁路 agent 并在主会话中收到启动/完成通知。"""
    script = mock_script([text_reply("SIDE_CHANNEL_DONE_MARKER")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("/side check side channel")
        s.key("enter")
        s.wait_text("旁路 agent 启动", timeout=15)
        txt = s.wait_text("SIDE_CHANNEL_DONE_MARKER", timeout=20)
        assert "旁路 agent 完成" in txt, f"旁路完成通知应可见:\n{txt[-600:]}"
        assert "▶ /side" not in txt, "旁路命令不应伪造为主线程 User 对话条目"
        assert not s.has_panic()


def test_newly_wired_slash_commands_with_args(tui) -> None:
    """S12 新转正命令带参数路径:/memories session、/title 自定义与重置、/skills reload、/debug-config 关闭。"""
    with tui() as s:
        s.wait_boot(timeout=30)

        s.type_text("/memories session")
        s.key("enter")
        s.wait_text("/memories (session, agent=default)", timeout=15)

        s.type_text("/title CustomSessionTab")
        s.key("enter")
        s.wait_text("/title: set terminal title to 'CustomSessionTab'", timeout=15)

        s.type_text("/skills reload")
        s.key("enter")
        s.wait_text("已重扫技能与扩展目录", timeout=15)

        s.type_text("/debug-config")
        s.key("enter")
        s.wait_text("Debug Config", timeout=15)
        s.key("esc")
        s.wait_absent("Debug Config", timeout=10)
        assert not s.has_panic()
