"""平台中立的 pyte 读屏助手(无 Unix 专属依赖,Windows 可直接导入)。

独立成模块的原因:`tui_pty` 顶部导入 `fcntl`/`termios`,只能在 Unix
运行;`tests/conpty.py` 在 Windows runner 上需要同样的防御性读屏,
若直接 `from tui_pty import screen_lines` 会在导入期即因缺 `fcntl`
崩溃(2026-12-14 run 49311048382 实测,见 COVERAGE D30)。
"""

from __future__ import annotations


def screen_lines(screen) -> list[str]:
    """防御性读屏:pyte 0.8.2 的宽字符补位格可能残留空字符串数据。

    pyte 给双宽字符的后一格写入 ``data=""`` 的 stub,`Screen.display`
    渲染时假设 stub 紧跟宽字符并跳过;但 stub 之后若被回车覆写成普通
    字符、或宽字符本身后补上字符,前导格会以 ``""`` 形式进入渲染并在
    `char[0]` 处抛 ``IndexError``(2026-12-14 Windows ConPTY 冒烟实测,
    见 COVERAGE D29)。就地修复:把空数据格补成空格再读 `display`,
    屏幕文本除该格外不变。
    """
    for line in getattr(screen, "buffer", {}).values():
        for x, cell in line.items():
            if cell.data == "":
                line[x] = cell._replace(data=" ")
    return list(screen.display)
