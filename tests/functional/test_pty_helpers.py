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
import random
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from tui_pty import KEY_SEQS, Sandbox, normalize, screen_lines, text_reply, tool_call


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


def test_sandbox_env_is_toolchain_hermetic(tmp_path: Path) -> None:
    """U3b 沙箱 env 必须对**已装 toolchain** 可见,且禁用 rustup 自动安装。

    事故背景(2026-12-12 macOS CI):HOME 被隔离后,rustup 代理
    (`cargo`/`rustc` 的 binstub)在自己的 RUSTUP_HOME(= `$HOME/.rustup`,
    随 HOME 一起被隔离)里找不到已装 toolchain,于是**联网自动安装**。
    在 macOS 15.8.3 runner 上该下载永久挂起(卡在
    "downloading 6 components"),`verification` Stop hook 的
    `cargo test` 子进程永不退出 → 回合收尾事件永不发出 →
    15 个用例「回合收尾(spinner 消失)」超时。

    两道保险都要在:
      1. RUSTUP_HOME / CARGO_HOME 指向宿主真实路径(仅当目录确实存在),
         让已装 toolchain 可见 —— 代理不触发自动安装;
      2. RUSTUP_AUTO_INSTALL=0 —— 万一仍找不到,rustup 立即报错退出
         而不是联网下载,杜绝「子进程永久挂起」这一类拖死回合的失败模式。
    """
    sb = Sandbox.create(prefix="u3b-")
    try:
        env = sb.env()
        # 第 2 道保险:无论宿主是否装了 toolchain,都必须禁止自动安装。
        assert env.get("RUSTUP_AUTO_INSTALL") == "0", (
            "必须禁用 rustup 自动安装,否则找不到 toolchain 时会联网下载"
            "(macOS 15.8.3 runner 上该下载永久挂起)"
        )
        # 第 1 道保险:RUSTUP_HOME 若给出,必须指向宿主真实目录(非沙箱),
        # 且该目录必须确实存在 —— 指到空壳路径等于没设。
        rustup_home = env.get("RUSTUP_HOME")
        if rustup_home:
            assert not str(rustup_home).startswith(str(sb.home)), (
                f"RUSTUP_HOME 不应指向沙箱 HOME:{rustup_home}"
            )
            assert Path(rustup_home).is_dir(), (
                f"RUSTUP_HOME 指向的目录应存在:{rustup_home}"
            )
        cargo_home = env.get("CARGO_HOME")
        if cargo_home:
            assert not str(cargo_home).startswith(str(sb.home)), (
                f"CARGO_HOME 不应指向沙箱 HOME:{cargo_home}"
            )
    finally:
        sb.cleanup()


def test_sandbox_env_toolchain_probe_terminates(tmp_path: Path) -> None:
    """U3c 沙箱 env 下 `cargo test` 必须**及时退出**(不永久挂起)。

    这是 U3b 的行为级兜底:直接用沙箱 env 跑一次 `cargo test`
    (cwd = 沙箱空目录,无 Cargo.toml),断言它在有限时间内退出 ——
    而不是像 macOS 15.8.3 事故那样卡在 rustup 自动安装的下载上。

    只在 `cargo` 确实在 PATH 上时跑(否则跳过);断言只看「有没有超时」,
    不看退出码 —— 命令不存在(127)与「无 Cargo.toml」都是**正常**结局。
    """
    sb = Sandbox.create(prefix="u3c-")
    try:
        env = sb.env()
        if shutil.which("cargo", path=env.get("PATH")) is None:
            pytest.skip("cargo 不在 PATH,跳过 toolchain 行为级断言")
        env["ZHUYE_CLI_BIN"] = str(sb.cwd)
        try:
            proc = subprocess.run(
                ["sh", "-c", "cargo test"],
                cwd=str(sb.cwd),
                env=env,
                capture_output=True,
                timeout=60,
            )
        except subprocess.TimeoutExpired:
            pytest.fail(
                "沙箱 env 下 `cargo test` 超时未退出 —— rustup 自动安装又挂起了"
                "(2026-12-12 macOS 15.8.3 CI 事故)"
            )
        # 只断言「及时退出」;退出码可为 0/非 0/127(命令不存在),均属正常。
        assert proc.returncode is not None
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


def test_esc_uses_literal_escape_convention() -> None:
    """U13 `esc` 必须用 `ESC ESC` 字面 Escape 约定,不能是裸 `ESC`(D26)。

    裸 `ESC` 与后续输入落在**同一次 pty read** 时,crossterm 会走
    「ESC 前缀」分支:把 `buffer[1]` 当 `Alt+<key>` 解析,**ESC 本身被吞**,
    后续文本的首字符也变成 Alt+字符。后果是「按 Esc 关浮层」不生效、
    紧随其后的提示词被浮层吞掉(回合永不开始)。

    `ESC ESC` 是终端的字面 Escape 约定:crossterm 遇 `buffer[1] == ESC`
    直接产出**单个** `KeyCode::Esc`,既不吞 Esc 也不改写后继字节。
    """
    assert KEY_SEQS["esc"] == b"\x1b\x1b", (
        "esc 必须发 ESC ESC(crossterm 字面 Escape 约定),否则与后续输入"
        "同批到达时会被解析成 Alt+key 而吞掉 Esc"
    )
    assert KEY_SEQS["escape"] == KEY_SEQS["esc"], "escape 与 esc 应是同一序列"
    assert KEY_SEQS["esc"] != b"\x1b", "esc 不得是裸 ESC(会被 crossterm 吞掉)"


def test_esc_sequence_carries_no_trailing_bytes() -> None:
    """U14 `esc` 序列恰好两个 ESC 字节、不得带后缀(D26)。

    「ESC ESC」只解决 ESC 被吞;若序列自身还带后缀字节,那些字节仍会与
    后续输入同批被解析。真正的行为断言(浮层能关、文本能回显)见
    `test_overlay.py` 的 O6b —— 那是本条的存在意义:钉住「ESC ESC 只产生
    一个 Escape 事件」这一字面约定不被改回裸 ESC。
    """
    seq = KEY_SEQS["esc"]
    assert seq.count(b"\x1b") == 2, "ESC ESC 应恰好两个 ESC 字节"
    assert len(seq) == 2, "esc 序列不应带任何后缀字节"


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


# ── tests/lib.sh 的 coordinator scratchpad 清扫助手(真跑 bash 的行为级用例)──────
#
# 回归背景:引擎 coordinator 模式启用时在 /tmp/zhuye-<pid>/… 建便笺目录且只建不删,
# 网关门禁每跑一次就在 /tmp 留孤儿。清扫是带删除的动作,这里逐分支钉死取舍:只删
# 「快照之后新增 + 属主进程已退出 + 归当前用户 + 纯数字 pid 目录」,其余一律不碰;
# 拿不到快照(路径不可读 / 为空)时一个都不删。


_LIB_SH = Path(__file__).resolve().parents[1] / "lib.sh"
_TMP = Path("/tmp")


def _require_posix_bash() -> None:
    """清扫助手依赖 POSIX 的 /tmp 与 bash;其余平台整组跳过。"""
    if os.name != "posix" or not shutil.which("bash") or not _TMP.is_dir():
        pytest.skip("scratchpad 清扫助手依赖 POSIX /tmp 与 bash")


def _sh(fn: str, *args: str) -> "subprocess.CompletedProcess[str]":
    """在独立 bash 里 source tests/lib.sh 并调用指定助手,返回其输出。"""
    return subprocess.run(
        ["bash", "-c", 'source "$1"; shift; "$@"', "_", str(_LIB_SH), fn, *args],
        capture_output=True, text=True, timeout=60, check=False,
    )


def _dead_pid() -> int:
    """取一个保证不属于任何存活进程的 pid:远超各平台 pid 上限(macOS 99998 / Linux 4194304)。"""
    while True:
        pid = 90_000_000 + random.randrange(90_000_000)
        if not (_TMP / f"zhuye-{pid}").exists():
            return pid


class _FakeScratchpads:
    """在真实 /tmp 下造 scratchpad 根目录条目;cleanup 只删本次造出的那些。"""

    def __init__(self) -> None:
        self.paths: list[Path] = []

    def root(self, name: object, *, note: bool = True) -> Path:
        path = _TMP / f"zhuye-{name}"
        if note:
            (path / "x" / "y" / "scratchpad").mkdir(parents=True)
            (path / "x" / "y" / "scratchpad" / "plan.md").write_text("note\n")
        else:
            path.mkdir(parents=True)
        self.paths.append(path)
        return path

    def cleanup(self) -> None:
        for path in self.paths:
            if path.is_dir() and not path.is_symlink():
                shutil.rmtree(path, ignore_errors=True)
            else:
                path.unlink(missing_ok=True)


def test_scratchpad_list_only_matches_pid_named_dirs(tmp_path: Path) -> None:
    """U10 `list_scratchpad_dirs` 只认 `/tmp/zhuye-<纯数字>` 目录,其余命名与普通文件不进快照。"""
    _require_posix_bash()
    fx = _FakeScratchpads()
    try:
        with_note = fx.root(_dead_pid())                   # 带便笺的完整目录树
        bare = fx.root(_dead_pid(), note=False)            # 只有根目录(建了没人写)
        fx.root(f"notapid.{random.randrange(10**8)}")      # 无数字前缀
        fx.root(f"12ab{random.randrange(10**6)}")          # 数字开头但不是纯数字
        plain = _TMP / f"zhuye-{_dead_pid()}"              # 同名普通文件
        plain.write_text("")
        fx.paths.append(plain)
        out = _sh("list_scratchpad_dirs")
        assert out.returncode == 0, f"list_scratchpad_dirs 退出码应为 0:{out.stderr}"
        lines = out.stdout.splitlines()
        for wanted in (with_note, bare):
            assert wanted.as_posix() in lines, f"pid 命名的目录应被列出:{wanted}"
        for other in fx.paths[2:]:
            assert other.as_posix() not in lines, f"非 pid 命名目录 / 普通文件不应进快照:{other}"
    finally:
        fx.cleanup()


def _live_scratchpad(fx: "_FakeScratchpads") -> "subprocess.Popen[bytes]":
    """起一个存活进程并造它的 scratchpad 根;pid 撞上历史残留目录时换一个进程。"""
    while True:
        proc = subprocess.Popen(["sleep", "120"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        if not (_TMP / f"zhuye-{proc.pid}").exists():
            fx.root(proc.pid)
            return proc
        proc.kill()
        proc.wait()


def test_scratchpad_stale_selection_keeps_existing_and_live(tmp_path: Path) -> None:
    """U11 只把「快照之后新增 + 属主已退出」判为可删:存量、存活进程的目录都不算。"""
    _require_posix_bash()
    fx = _FakeScratchpads()
    sleeper = None
    try:
        existing = fx.root(_dead_pid())                     # 进快照的存量
        snapshot = tmp_path / "snapshot.txt"
        snapshot.write_text(_sh("list_scratchpad_dirs").stdout)
        stale = fx.root(_dead_pid())                        # 快照后新增,属主已退出
        sleeper = _live_scratchpad(fx)                      # 属主进程仍存活
        live = _TMP / f"zhuye-{sleeper.pid}"
        out = _sh("stale_scratchpad_dirs_since", str(snapshot))
        assert out.returncode == 0, f"助手退出码应为 0:{out.stderr}"
        assert out.stdout.splitlines() == [stale.as_posix()], (
            f"可删清单应恰好是新出现的孤儿目录,实际:{out.stdout.splitlines()!r}"
        )
        for kept in (existing, live):
            assert kept.is_dir(), f"不该动的目录被删了:{kept}"
    finally:
        if sleeper is not None:
            sleeper.kill()
            sleeper.wait()
        fx.cleanup()


def test_scratchpad_gc_removes_only_stale_and_fails_closed(tmp_path: Path) -> None:
    """U12 `gc_scratchpads_since` 连同整棵便笺树删除孤儿并报告个数;快照不可读时一个不删。"""
    _require_posix_bash()
    fx = _FakeScratchpads()
    sleeper = None
    try:
        existing = fx.root(_dead_pid())
        snapshot = tmp_path / "snapshot.txt"
        snapshot.write_text(_sh("list_scratchpad_dirs").stdout)
        stale = [_dead_pid(), _dead_pid()]
        for pid in stale:
            fx.root(pid)
        sleeper = _live_scratchpad(fx)
        live = _TMP / f"zhuye-{sleeper.pid}"

        # 拿不到基线就不删:路径不存在 / 路径为空时孤儿目录必须原样保留。
        for bad_snapshot in (str(tmp_path / "missing.txt"), ""):
            out = _sh("stale_scratchpad_dirs_since", bad_snapshot)
            assert out.returncode == 0 and out.stdout == "", (
                f"快照不可读({bad_snapshot!r})时不应输出任何目录:{out.stdout!r}"
            )
        assert all((_TMP / f"zhuye-{pid}").is_dir() for pid in stale), "无快照时孤儿目录不得被删"

        out = _sh("gc_scratchpads_since", str(snapshot))
        assert out.returncode == 0, f"清扫退出码应为 0:{out.stderr}"
        assert str(len(stale)) in out.stdout, f"应报告清理个数,实际输出:{out.stdout!r}"
        for pid in stale:
            assert not (_TMP / f"zhuye-{pid}").exists(), f"孤儿目录应被整棵删除:{pid}"
        for kept in (existing, live):
            assert kept.is_dir() and any(kept.rglob("plan.md")), (
                f"存量 / 存活进程的目录连同便笺必须原样保留:{kept}"
            )
        assert _sh("no_stale_scratchpads_since", str(snapshot)).returncode == 0, "清扫后不应再有残留"
        again = _sh("gc_scratchpads_since", str(snapshot))
        assert again.returncode == 0 and again.stdout == "", f"重复清扫应是无操作:{again.stdout!r}"
    finally:
        if sleeper is not None:
            sleeper.kill()
            sleeper.wait()
        fx.cleanup()


def test_screen_lines_tolerates_wide_char_stub_overwrite() -> None:
    """U15 宽字符补位格被覆写后 `screen_lines` 不崩溃(D29)。

    pyte 给双宽字符后一格写入 `data=""` 的 stub;stub 之后被普通字符
    覆写、或宽字符后紧跟字符时,渲染 `char[0]` 抛 IndexError
    (2026-12-14 Windows ConPTY 冒烟在读输入回显时崩溃)。`screen_lines`
    就地把空数据格补成空格:宽字符与正常文本不受影响。
    """
    pyte = pytest.importorskip("pyte")
    screen = pyte.Screen(10, 2)
    stream = pyte.ByteStream(screen)
    stream.feed("中x".encode("utf-8"))
    screen.cursor.x = 0
    screen.draw("y")
    lines = screen_lines(screen)
    assert lines[0].startswith("y"), f"覆写后的首格应为 y,实际:{lines[0]!r}"
    assert "x" in lines[0], f"尾随字符不应丢失,实际:{lines[0]!r}"

    clean = pyte.Screen(10, 2)
    pyte.ByteStream(clean).feed("中文abc".encode("utf-8"))
    assert screen_lines(clean)[0].startswith("中文abc"), (
        f"正常宽字符行不应被修复逻辑改动,实际:{screen_lines(clean)[0]!r}"
    )
