"""能力覆盖层设施自身的单元测试(不依赖真二进制)。

这些用例守的是**测试基础设施的正确性**:隔离环境真的隔离、按键映射
真的覆盖、mock 脚本真的按行消费。基础设施坏了,上面所有能力断言都会
变成「假绿」。

替代旧 `test/test_unit_utils.py`(那一份测的是已被本套件取代的
`test/harness.py`)。
"""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path

from tui_pty import KEY_SEQS, Sandbox, normalize, text_reply, tool_call


def test_normalize_collapses_whitespace() -> None:
    """U1 `normalize` 把折行/多空白折叠成单空格。"""
    assert normalize("a\n  b\tc") == "a b c"
    assert normalize("  多个   空格  ") == "多个 空格"
    assert normalize("") == ""


def test_sandbox_isolates_home_and_cwd(tmp_path: Path) -> None:
    """U2 Sandbox 的 HOME / cwd 互不干扰,且预写空 config。"""
    a = Sandbox.create(prefix="u2-a-")
    b = Sandbox.create(prefix="u2-b-")
    try:
        assert a.home != b.home, "两个沙箱的 HOME 必须不同"
        assert a.cwd != b.cwd, "两个沙箱的 cwd 必须不同"
        cfg = a.home / ".zhuye" / "config.toml"
        assert cfg.is_file(), "应预写 config.toml"
        assert cfg.read_text().strip().startswith("#"), "config 应是空配置(注释)"
    finally:
        a.cleanup()
        b.cleanup()


def test_sandbox_env_points_home_at_isolation(tmp_path: Path) -> None:
    """U3 Sandbox.env() 把 HOME 指向隔离目录,其余继承。"""
    sb = Sandbox.create(prefix="u3-")
    try:
        env = sb.env({"ZHUYE_MODEL": "mock/mock-1"})
        assert env["HOME"] == str(sb.home), "HOME 应指向隔离目录"
        assert env["ZHUYE_MODEL"] == "mock/mock-1"
        assert env["TERM"] not in (None, "", "dumb"), "TERM 应是可渲染的"
        # 宿主 HOME 不应泄漏进子进程 env。
        assert env["HOME"] != os.environ.get("HOME")
    finally:
        sb.cleanup()


def test_sandbox_cleanup_removes_everything(tmp_path: Path) -> None:
    """U4 cleanup 后隔离目录整体消失(不留残留)。"""
    sb = Sandbox.create(prefix="u4-")
    root = sb.home.parent
    assert root.exists()
    sb.cleanup()
    assert not root.exists(), f"隔离目录应被删除:{root}"


def test_sandbox_session_file_globbing(tmp_path: Path) -> None:
    """U5 session_files() 按 `YYYY/MM/DD/<id>.jsonl` 层级找会话文件。"""
    sb = Sandbox.create(prefix="u5-")
    try:
        assert sb.session_files() == []
        target = sb.home / ".zhuye" / "sessions" / "2026" / "01" / "01" / "abc.jsonl"
        target.parent.mkdir(parents=True)
        target.write_text("{}\n")
        found = sb.session_files()
        assert len(found) == 1, f"应找到 1 个会话文件,实际 {found}"
        assert found[0].name == "abc.jsonl"
    finally:
        sb.cleanup()


def test_key_sequences_cover_tui_shortcuts() -> None:
    """U6 按键表覆盖 TUI 用到的全部快捷键。"""
    for name in (
        "enter", "esc", "tab", "backspace", "up", "down", "left", "right",
        "home", "end", "pageup", "pagedown", "delete",
        "ctrl+c", "ctrl+d", "ctrl+t", "ctrl+o", "ctrl+g", "ctrl+l",
        "ctrl+shift+d", "alt+enter",
    ):
        assert name in KEY_SEQS, f"按键表缺 {name}"
        assert isinstance(KEY_SEQS[name], bytes) and KEY_SEQS[name], (
            f"按键 {name} 应映射到非空字节序列"
        )


def test_mock_script_helpers_produce_valid_lines() -> None:
    """U7 mock 脚本助手产出引擎能解析的 JSONL 行。"""
    line = text_reply("你好")
    obj = json.loads(line)
    assert obj == {"type": "text", "text": "你好"}

    line = tool_call("echo", {"text": "hi"})
    obj = json.loads(line)
    assert obj == {"type": "tool_call", "name": "echo", "args": {"text": "hi"}}


def test_tool_call_without_args_is_valid() -> None:
    """U8 无参 tool_call 也产出合法 JSON。"""
    obj = json.loads(tool_call("read"))
    assert obj["type"] == "tool_call"
    assert obj["args"] == {}


# ── TuiDriver 回合收尾判定（live/cli_e2e_lib 的驱动逻辑,离线纯逻辑单测）──────
#
# 回归背景:assistant 消息按逐模型调用落盘,回合中段 `count > baseline` 早已
# 成立;CI ubuntu(慢机)上 `plan_revise` 的第二回合在「审批弹窗仍在处理、
# write 未执行」时被单帧快拍(无 spinner)误判收尾,导致断言双失败。
# 守卫:① 屏上有待决弹窗一律不判收尾;② 收尾候选需静置二次确认。


_LIVE_DIR = str(Path(__file__).resolve().parents[1] / "live")
if _LIVE_DIR not in sys.path:
    sys.path.insert(0, _LIVE_DIR)

import cli_e2e_lib as lib  # noqa: E402


class _FakeScreen:
    """脚本化屏幕桩:屏幕帧与落盘消息数均按调用序推进,耗尽后停在末值。"""

    def __init__(self, frames: list[str], counts: list[int]) -> None:
        self._frames = frames
        self._counts = counts
        self.screen_reads = 0
        self.count_reads = 0
        self.typed: list[str] = []

    def normalized(self) -> str:
        frame = self._frames[min(self.screen_reads, len(self._frames) - 1)]
        self.screen_reads += 1
        return frame

    def alive(self) -> bool:
        return True

    def type_text(self, text: str) -> None:
        self.typed.append(text)

    def key(self, name: str) -> None:
        self.typed.append(f"<{name}>")

    def raw_output(self) -> str:
        return ""


class _FakeEnv:
    """落盘消息数桩:check_rate_limit 恒关,assistant_texts 按调用序取值。"""

    def __init__(self, screen: _FakeScreen, counts: list[int]) -> None:
        self._screen = screen
        self._counts = counts
        self.check_rate_limit = False

    def assistant_texts(self, *, include_children: bool = False) -> list[str]:
        n = self._counts[min(self._screen.count_reads, len(self._counts) - 1)]
        self._screen.count_reads += 1
        return ["msg"] * n


def _driver(screen: _FakeScreen, counts: list[int]) -> "lib.TuiDriver":
    return lib.TuiDriver(screen, _FakeEnv(screen, counts))  # type: ignore[arg-type]


def test_tui_driver_interaction_pending_anchors() -> None:
    """U9a 待决弹窗锚点识别:plan / 审批 / 提问任一在屏即视为交互未决。"""
    assert lib.TuiDriver._interaction_pending("批准后 [1] Auto 可切入")
    assert lib.TuiDriver._interaction_pending("⚠ APPROVAL NEEDED y/n")
    assert lib.TuiDriver._interaction_pending("Enter Plan Mode 确认")
    assert lib.TuiDriver._interaction_pending("QUESTION 请选择")
    assert lib.TuiDriver._interaction_pending("AGENT 等待你的回答")
    assert not lib.TuiDriver._interaction_pending("✓ Plan approved 已切入执行")


def test_tui_driver_turn_waits_for_pending_plan_modal() -> None:
    """U9b 弹窗可见期间不许判收尾:即使该帧无 spinner 且消息数已超基线。

    复刻 CI ubuntu 竞态:弹窗已按 `1` 但审批未处理完,单帧快拍无 spinner,
    旧判据在此提前返回(断言双失败);修复后必须等到弹窗关闭且两拍静默。
    """
    screen = _FakeScreen(
        frames=[
            "idle › describe the task",          # poll1:空闲
            "⠋ working [1] Auto",                # poll2:busy + 弹窗 → respond 按 1
            "[1] Auto still pending",            # poll3:无 spinner + 弹窗 + count>base(旧判据在此误判!)
            "⠋ working",                         # poll4:busy(审批已处理,回合推进)
            "✓ Plan approved final idle",        # poll5:空闲候选 → 二次确认
            "✓ Plan approved final idle",        # confirm:静默确认成立
        ],
        counts=[0, 0, 0, 5, 5, 5, 5],            # baseline 后第 3 读起消息数超基线(弹窗等待中)
    )
    drv = _driver(screen, screen._counts)
    approved: list[str] = []

    def _approve_once(drv: "lib.TuiDriver", txt: str) -> bool:
        if lib.PLAN_ANCHOR in txt and not approved:
            approved.append("1")
            drv.s.type_text("1")
            return True
        return False

    result = drv.turn("修订提示词", timeout=30.0, respond=[_approve_once], auto_approve=False)
    assert approved == ["1"], "弹窗应恰好被应答一次"
    assert "final idle" in result, f"必须等到真正收尾才返回,实际提前返回:{result!r}"
    assert screen.screen_reads >= 5, f"弹窗可见帧不得判收尾,实际读屏 {screen.screen_reads} 次"


def test_tui_driver_turn_requires_settle_confirmation() -> None:
    """U9c 收尾候选需静置二次确认:单帧无 spinner 的中途画面不得判收尾。"""
    screen = _FakeScreen(
        frames=[
            "你好，帮我做个任务 echo",            # poll1:回显可见(活动确认)
            "⠋ streaming output",                # poll2:busy
            "mid-turn no spinner frame",         # poll3:无 spinner 缺帧(旧判据在此误判!)
            "⠋ streaming again",                 # confirm:仍忙 → 推翻候选
            "⠋ streaming again",                 # poll5:busy
            "final answer idle done",            # poll6:空闲候选
            "final answer idle done",            # confirm:静默确认成立
        ],
        counts=[1, 1, 2, 2, 3, 3, 3, 3],         # 静置窗内仍有新落盘 → 候选被推翻
    )
    drv = _driver(screen, screen._counts)
    result = drv.turn("你好，帮我做个任务", timeout=30.0, auto_approve=False)
    assert "final answer" in result, f"缺帧画面不得判收尾,实际返回:{result!r}"
    assert "mid-turn" not in result, "不得把回合中段缺帧画面当作收尾屏幕返回"
