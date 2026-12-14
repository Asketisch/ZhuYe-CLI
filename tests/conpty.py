#!/usr/bin/env python3
"""Windows ConPTY 专项冒烟:驱动真实 TUI 二进制完成启动、输入与退出。"""

from __future__ import annotations

import os
import socket
import sys
import tempfile
import time
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
BINARY = Path(os.environ.get("ZHUYE_CLI_BIN", ROOT / "target/release/zhuye-cli.exe"))

sys.path.insert(0, str(ROOT / "tests"))
# 平台中立助手(tui_pty 导入 fcntl 只能在 Unix 跑,Windows 禁忌,见 COVERAGE D30)。
from screen_lines import screen_lines  # noqa: E402

# 两次 Ctrl+C 的间隔。必须**远小于** TUI 的双击退出窗口
# (`QUIT_DOUBLE_PRESS_WINDOW = 1500ms`,见 `crates/zhuye-cli/src/tui/key_router.rs`),
# 否则第二次会被当成「新一轮首次按下」而只发中断、不退出。
CTRL_C_DOUBLE_PRESS_GAP = 0.4


def _fail_infrastructure(message: str) -> None:
    print(f"[ERROR] {message}", file=sys.stderr)
    raise SystemExit(2)


def _read_nonblocking(process, timeout: float) -> str:
    """在 ``timeout`` 秒内尽力读取 pty 输出,读不到就返回空串。

    `PtyProcess.read()` 是**阻塞**调用:底层 socket 没有超时,一旦 TUI
    不再产生输出,它会一直挂着 —— 调用方写在 `while time.monotonic() < deadline`
    里的超时判断因此**永远轮不到执行**,整个步骤无限期挂死(2026-12-13
    Windows CI 的 `functional suite (windows)` 在 ConPTY 步骤卡了 3 小时,
    workflow 整体判红)。

    改为直接对底层 socket 设超时后读取:超时抛 `socket.timeout`,调用方
    捕获后当作「本轮没读到」继续走自己的 deadline 逻辑。

    解码口径与 pywinpty 的 `read()` 一致:遇到 UTF-8 截断(多字节字符被
    拆到两次读取)时补读后续字节,避免把一个汉字劈成两半。
    """
    sock = process.fileobj
    previous = sock.gettimeout()
    sock.settimeout(timeout)
    try:
        data = sock.recv(1024)
        if not data:
            # 对端已关闭(EOF):pywinpty 的 `read()` 在此处抛 EOFError,
            # 此处按「本轮没读到」处理,EOF 的判定交给调用方的
            # `process.isalive()` 与外层 finally。
            return ""
        # 补读被截断的 UTF-8 续字节(与 pywinpty `read()` 同款处理)。
        while True:
            try:
                data.decode("utf-8")
                break
            except UnicodeDecodeError:
                try:
                    extra = sock.recv(1)
                except (TimeoutError, socket.timeout):
                    # 续字节迟迟不到:保留已读部分,交给末尾的 replace 解码。
                    break
                if not extra:
                    break
                data += extra
    except (TimeoutError, socket.timeout):
        return ""
    except OSError:
        return ""
    finally:
        try:
            sock.settimeout(previous)
        except OSError:
            pass
    return data.decode("utf-8", errors="replace")


def _main() -> int:
    if sys.platform != "win32":
        _fail_infrastructure("ConPTY 专项仅在 Windows 上执行")
    if not BINARY.is_file():
        _fail_infrastructure(f"缺少 release 二进制:{BINARY};先 cargo build --release -p zhuye-cli")

    try:
        import pyte
        from winpty import PtyProcess
    except ImportError as exc:
        _fail_infrastructure(f"缺少 pywinpty/pyte:{exc};先 pip install pywinpty pyte")

    with tempfile.TemporaryDirectory(prefix="zhuye-conpty-") as temp_name:
        temp = Path(temp_name)
        home = temp / "home"
        cwd = temp / "cwd"
        config = home / ".zhuye"
        config.mkdir(parents=True)
        cwd.mkdir()
        (config / "config.toml").write_text(
            "# Windows ConPTY 测试用最小配置\n", encoding="utf-8"
        )

        env = os.environ.copy()
        for name in (
            "HOME",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "APPDATA",
            "LOCALAPPDATA",
        ):
            env.pop(name, None)
        env.update(
            {
                "HOME": str(home),
                "USERPROFILE": str(home),
                "APPDATA": str(home / "AppData/Roaming"),
                "LOCALAPPDATA": str(home / "AppData/Local"),
                "ZHUYE_MODEL": "mock/mock-1",
                "ZHUYE_TUI_UPDATE_CHECK": "0",
                "TERM": "xterm-256color",
            }
        )

        screen = pyte.Screen(110, 34)
        stream = pyte.ByteStream(screen)
        boot_text = ""
        process = PtyProcess.spawn(
            str(BINARY),
            dimensions=(110, 34),
            cwd=str(cwd),
            env=env,
        )
        try:
            deadline = time.monotonic() + 30
            boot_visible = False
            while time.monotonic() < deadline:
                if not process.isalive():
                    _fail_infrastructure("TUI 在启动完成前退出")
                chunk = _read_nonblocking(process, timeout=0.5)
                if chunk:
                    stream.feed(chunk.encode("utf-8", errors="replace"))
                    boot_text = "\n".join(screen_lines(screen))
                    # ConPTY 会在 110 列处折行,不能要求提示语在同一行连续出现。
                    boot_visible = "ZhuYe-CLI" in boot_text and "/help" in boot_text
                    if boot_visible:
                        break
                time.sleep(0.05)
            else:
                print(boot_text[-1000:], file=sys.stderr)
                _fail_infrastructure("ConPTY 30s 内未出现启动横幅关键内容")

            process.write("conpty-input-probe\r")
            deadline = time.monotonic() + 20
            input_visible = False
            while time.monotonic() < deadline:
                chunk = _read_nonblocking(process, timeout=0.5)
                if chunk:
                    stream.feed(chunk.encode("utf-8", errors="replace"))
                    visible = "\n".join(screen_lines(screen))
                    input_visible = "conpty-input-probe" in visible
                    if input_visible:
                        break
                time.sleep(0.05)
            if not input_visible:
                print("\n".join(screen_lines(screen))[-1000:], file=sys.stderr)
                _fail_infrastructure("输入未出现在 ConPTY 屏幕缓冲")

            # 退出:**回合进行中**时单次 Ctrl+C 只发中断(不退出)——
            # 这是 2026-10-27 起的既定契约(`term::keymap::exit_key_action`:
            # busy 时首次 Ctrl+C → Interrupt,双击窗口内的第二次 Ctrl+C → Quit,
            # 窗口长度 `QUIT_DOUBLE_PRESS_WINDOW = 1500ms`)。
            # 本用例刚提交过提示词,回合是否收尾取决于 mock provider 的应答
            # 时机(慢机上仍在跑),故按真实用户操作发**两次** Ctrl+C:
            # 第一次中断回合,第二次落在 1.5s 双击窗口内强制退出。
            # 两次之间只隔 `CTRL_C_DOUBLE_PRESS_GAP`(远小于窗口,留足余量),
            # 两次都发出后统一等退出。
            for _ in range(2):
                if not process.isalive():
                    break
                process.write(chr(3))
                gap_deadline = time.monotonic() + CTRL_C_DOUBLE_PRESS_GAP
                while time.monotonic() < gap_deadline and process.isalive():
                    chunk = _read_nonblocking(process, timeout=0.1)
                    if chunk:
                        stream.feed(chunk.encode("utf-8", errors="replace"))
                    time.sleep(0.05)
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and process.isalive():
                chunk = _read_nonblocking(process, timeout=0.5)
                if chunk:
                    stream.feed(chunk.encode("utf-8", errors="replace"))
                time.sleep(0.05)
            if process.isalive():
                process.terminate(force=True)
                _fail_infrastructure("Ctrl+C 后 TUI 未在 10s 内退出")
        finally:
            if process.isalive():
                process.terminate(force=True)

    print("PASS Windows ConPTY boot/input/exit smoke")
    return 0


if __name__ == "__main__":
    raise SystemExit(_main())
