"""B 组 —— 启动、渲染锚点与退出生命周期。

**这一组锁的是「用户第一眼看到什么」**:banner、HUD identity 行、HUD metrics
行、composer 占位符、终端标题,以及各种退出路径。

锚点字面量来源(证据见 `tests/COVERAGE.md` §B 组):
  - `  ZhuYe-CLI v<version> — /help for commands`  cells.rs:160
  - `Send a message… (shift+enter for newline)`   events.rs:593 / tui/mod.rs:990
  - ` (no tool calls yet)`                        statusline.rs:273
  - `Ctrl+C to quit`                              statusline.rs:218
  - 终端标题 `ZhuYe · <model> · [<mode>] · …`   tui/mod.rs:958-971
"""

from __future__ import annotations

import re

from tui_pty import Sandbox, TuiSession

# 终端标题(OSC 0):`ZhuYe · <model> · [<mode>] · git:(<branch>)`
_TITLE_RE = re.compile(r"\x1b\]0;([^\x07\x1b]*)")


def test_boot_renders_banner_and_version_line(tui) -> None:
    """B1 启动到稳定首屏:banner + 版本提示行。"""
    with tui() as s:
        txt = s.wait_boot(timeout=30)
        assert "ZhuYe-CLI" in txt, f"首屏应含 ZhuYe-CLI 字样: {txt[:300]}"
        assert "/help for commands" in txt, f"首屏应含 /help 提示: {txt[:300]}"


def test_boot_shows_zhuye_block_letter_art(tui) -> None:
    """B2 启动 banner 含 "ZHUYE" 块字形画(非 braille 动画帧)。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        raw = s.screen_text()
        # 块字形画用 █ / ╗ / ╝ 等制表符号绘制 "ZHUYE"。
        assert "█" in raw, "banner 应含块字形字符"
        assert "╗" in raw or "╔" in raw, "banner 应含块字形边框"


def test_boot_shows_logo_dot_matrix(tui) -> None:
    """B2a 启动 banner 含雄鸡点阵画(logo 配色渐变的 braille 装饰区)。

    点阵画由 logo 原图双带半调重绘(14 行 × 26 列,120×30 窗口内 banner
    完整可见),替代旧莫比乌斯环。密集特征字形(⣾ ⣽)位于点阵中下部,
    启动视口内可见;spinner 帧字形(⠋⠙⠹…)均为稀疏字形,不会误命中。
    配色用 `38;2;240;…`(金/橙族 R=240)原始 SGR 锁定。
    """
    with tui() as s:
        s.wait_boot(timeout=30)
        raw = s.screen_text()
        for glyph in ("⣾", "⣽"):
            assert glyph in raw, f"banner 应含雄鸡点阵字形 {glyph}: {raw[:300]}"
        # logo 配色渐变:金/橙族色标 R=240(#f0d890/#f0c060/#f09018/#f07800)。
        assert "\x1b[38;2;240;" in s.raw_output(), "banner 应输出 logo 金橙族 RGB 前景"


def test_hud_identity_shows_model_and_quit_hint(tui) -> None:
    """B3 HUD identity 行:模型名 + 退出提示。"""
    with tui() as s:
        txt = s.wait_boot(timeout=30)
        assert "mock/mock-1" in txt, f"HUD 应显示当前模型: {txt[:400]}"
        assert "Ctrl+C to quit" in txt, f"HUD 应显示退出提示: {txt[:400]}"


def test_hud_metrics_line_shows_no_tool_calls(tui) -> None:
    """B4 HUD metrics 行:尚无工具调用时的占位文案。"""
    with tui() as s:
        txt = s.wait_boot(timeout=30)
        assert "no tool calls yet" in txt, f"HUD metrics 应有占位文案: {txt[:400]}"


def test_composer_placeholder_visible(tui) -> None:
    """B5 composer 占位符文案正确(shift+enter 换行提示)。"""
    with tui() as s:
        txt = s.wait_boot(timeout=30)
        assert "Send a message" in txt, f"应有 composer 占位符: {txt[:400]}"
        assert "shift+enter" in txt, f"占位符应含换行提示: {txt[:400]}"


def test_terminal_title_contains_model(tui) -> None:
    """B6 终端标题(OSC 0)含模型名。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        raw = s.raw_output()
        titles = _TITLE_RE.findall(raw)
        assert titles, "应发出终端标题序列(OSC 0)"
        assert any("mock/mock-1" in t for t in titles), f"标题应含模型名: {titles}"


def test_ctrl_c_exits_cleanly(tui) -> None:
    """B7 Ctrl+C 空闲态直接退出,进程干净结束且无 panic。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        rc = s.quit(timeout=10)
        assert rc is not None, "Ctrl+C 后进程应退出"
        assert rc == 0, f"退出码应为 0,实际 {rc}"
        assert not s.has_panic(), f"退出时不应 panic:\n{s.raw_output()[-800:]}"


def test_ctrl_d_exits_cleanly(tui) -> None:
    """B8 Ctrl+D(EOF 语义)退出,进程干净结束。"""
    with tui() as s:
        s.wait_boot(timeout=30)
        s.key("ctrl+d")
        deadline = 10.0
        rc = None
        import time

        start = time.monotonic()
        while time.monotonic() - start < deadline:
            rc = s.returncode()
            if rc is not None:
                break
            time.sleep(0.15)
        assert rc is not None, "Ctrl+D 后进程应退出"
        assert rc == 0, f"退出码应为 0,实际 {rc}"


def test_resize_rerenders_without_panic(tui) -> None:
    """B9 改窗口尺寸后重绘,不 panic、不崩。"""
    with tui(cols=110, rows=34) as s:
        s.wait_boot(timeout=30)
        s.resize(80, 24)
        s._pump(settle=0.6, max_wait=1.5)
        assert not s.has_panic(), f"resize 后不应 panic:\n{s.raw_output()[-800:]}"
        assert s.alive(), "resize 后进程应存活"


def test_missing_provider_exits_with_error(sandbox: Sandbox) -> None:
    """B10 未配置任何模型组(v2 唯一接入单元,旧称 provider)且无
    ZHUYE_MODEL 时,报清晰错误并退出(非 0)。"""
    from tui_pty import TuiSession

    # 显式清掉 provider 变量:boot 需要可用模型组,缺配置应快速失败而不是挂死。
    # 剔除语义(值 None)—— 合并语义下 pop 删不掉 runner 注入的底座键,
    # 见 `Sandbox.env` 注释。
    env: dict[str, str | None] = {
        "ZHUYE_MODEL": None,
        "OPENAI_API_KEY": None,
        "ANTHROPIC_API_KEY": None,
    }
    with TuiSession(sandbox, env=env, cols=100, rows=30) as s:
        import time

        deadline = time.monotonic() + 30
        while time.monotonic() < deadline and s.returncode() is None:
            time.sleep(0.2)
        rc = s.returncode()
        assert rc is not None, "无模型组时应快速退出而不是挂死"
        assert rc != 0, f"无模型组应以非 0 退出,实际 {rc}"
        raw = s.raw_output()
        # v2(上游 8da90e5)起模型组是唯一接入单元,报错文案改用「模型组」
        # 语汇(不再提 provider 段)。
        assert "模型组" in raw, f"错误信息应提到模型组:\n{raw[-600:]}"
        assert "model_group" in raw, f"错误信息应指出 [[model_group]] 段:\n{raw[-600:]}"


def test_fullscreen_enters_alt_screen(tui) -> None:
    """B11 `--fullscreen` 启动:进备用屏(ESC[?1049h),首屏锚点齐全。

    全屏走 `draw_fullscreen`(tui/mod.rs,与 inline 视口不同的渲染路径),
    此前只有 clap 参数互斥测试,从未真正跑过这条路径。
    """
    with tui(args=["--fullscreen"]) as s:
        s.wait_text("/help for commands", timeout=30)
        txt = s.normalized()
        assert "███" in txt, "全屏模式 banner 块字应渲染"
        assert "Send a message" in txt, "全屏模式 composer 占位符应渲染"
        # alt-screen 进入序列必须出现在原始字节流里。
        assert "\x1b[?1049h" in s.raw_output(), "应发送 ESC[?1049h 进入备用屏"
        assert not s.has_panic()


def test_fullscreen_exit_restores_main_screen(tui) -> None:
    """B12 全屏模式退出:还原主屏(ESC[?1049l),退出码 0。"""
    import time as _time

    with tui(args=["--fullscreen"]) as s:
        s.wait_text("/help for commands", timeout=30)
        rc = s.quit(timeout=10)
        assert rc == 0, f"全屏模式退出码应为 0,实际 {rc}"
        # 退出序列在进程退出前写出;给读线程一点排空时间再检查。
        _time.sleep(0.5)
        assert "\x1b[?1049l" in s.raw_output(), "退出时应发送 ESC[?1049l 还原主屏"
        assert not s.has_panic()


def _write_config(sandbox: Sandbox, body: str) -> None:
    """把配置写进隔离 HOME 的 `~/.zhuye/config.toml`。"""
    (sandbox.home / ".zhuye" / "config.toml").write_text(body)


def _boot_env(sandbox: Sandbox) -> dict[str, str | None]:
    """启动 env:清掉 provider/model 相关变量,让 TOML 说了算。

    用**剔除语义**(值为 None):`TuiSession` 的 env 参数是合并语义,
    runner 门禁恒注入 `ZHUYE_MODEL=mock`(tests/runner.py 离线约定),
    仅在传入副本上 pop 删不掉底座环境里的该键 —— 详见 `Sandbox.env` 注释。
    """
    _ = sandbox  # 保留签名便于调用方统一;剔除语义不再需要读 sandbox
    return {
        "ZHUYE_MODEL": None,
        "ZHUYE_PROVIDER": None,
        "OPENAI_API_KEY": None,
        "ANTHROPIC_API_KEY": None,
    }


def _await_exit(s, timeout: float = 30.0) -> int | None:
    """等进程退出,返回退出码(超时返回 None)。"""
    import time

    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        rc = s.returncode()
        if rc is not None:
            return rc
        time.sleep(0.2)
    return s.returncode()


def test_dynamic_model_free_resolves_via_catalog(sandbox: Sandbox) -> None:
    """B13 `model = "free"` 走清单发现:解析不到时报清晰错误(非 0 退出)。

    v1.7 起 `model = "free"` 是「运行时才知道」的动态值 —— 启动期必须
    经 `zhuye_config::resolve_model_spec` 从 provider 清单里挑出真实 id。
    未接线时这里会拿着占位串 `"anthropic/free"` 照常启动(HUD 显示
    一个不存在的模型),接线后则在启动期如实失败。

    本例的 provider(anthropic)没有清单端点 → 期望报「无法获取模型清单」。
    """
    from tui_pty import TuiSession

    _write_config(
        sandbox,
        '[active]\nprovider = "anthropic"\n\n'
        '[anthropic]\napi_key = "sk-test-not-real"\nmodel = "free"\n',
    )
    with TuiSession(sandbox, env=_boot_env(sandbox), cols=100, rows=30) as s:
        rc = _await_exit(s)
        assert rc is not None, "动态 model 解析失败时应快速退出而不是挂死"
        assert rc != 0, f"解析失败应以非 0 退出,实际 {rc}"
        raw = s.raw_output()
        assert "模型清单" in raw, f"错误信息应指向模型清单发现:\n{raw[-600:]}"
        # 不能静默用占位串启动 —— 屏上不应出现 "anthropic/free"。
        assert "anthropic/free" not in raw, f"不应拿占位符当模型:\n{raw[-600:]}"


def test_dynamic_model_free_reports_discovery_disabled(sandbox: Sandbox) -> None:
    """B14 `model = "free"` 且 `[model_discovery] enabled = false`:提示开开关。

    关闭发现能力后 `model = "free"` 是明确失败(而不是模糊兜底)——
    错误信息必须点出是哪一段、怎么改。
    """
    from tui_pty import TuiSession

    _write_config(
        sandbox,
        '[active]\nprovider = "anthropic"\n\n'
        '[anthropic]\napi_key = "sk-test-not-real"\nmodel = "free"\n\n'
        "[model_discovery]\nenabled = false\n",
    )
    with TuiSession(sandbox, env=_boot_env(sandbox), cols=100, rows=30) as s:
        rc = _await_exit(s)
        assert rc is not None, "发现能力关闭时应快速退出而不是挂死"
        assert rc != 0, f"解析失败应以非 0 退出,实际 {rc}"
        raw = s.raw_output()
        assert "model_discovery" in raw, f"错误信息应点出配置段:\n{raw[-600:]}"
        assert "free" in raw, f"错误信息应点出触发该错误的 model 值:\n{raw[-600:]}"


def test_static_model_from_toml_still_boots(sandbox: Sandbox) -> None:
    """B15 静态 model 走原路径:照常启动,HUD 显示 TOML 里的 spec。

    动态接线不得回归静态路径 —— `routing_policy_with` 拿到的必须是
    已解析的真实 spec,而不是占位串。
    """
    from tui_pty import TuiSession

    _write_config(
        sandbox,
        '[active]\nprovider = "anthropic"\n\n'
        '[anthropic]\napi_key = "sk-test-not-real"\nmodel = "claude-test-model"\n',
    )
    with TuiSession(sandbox, env=_boot_env(sandbox), cols=110, rows=34) as s:
        txt = s.wait_boot(timeout=30)
        assert "anthropic/claude-test-model" in txt, f"HUD 应显示 TOML 里的模型: {txt[:400]}"
        rc = s.quit(timeout=10)
        assert rc == 0, f"退出码应为 0,实际 {rc}"
        assert not s.has_panic(), f"退出时不应 panic:\n{s.raw_output()[-800:]}"


def test_full_auto_starts_in_bubble_mode(tui) -> None:
    """B16 `--full-auto` 启动:进入完全托管模式,HUD 显示 `[bubble]`。"""
    with tui(args=["--full-auto"]) as s:
        txt = s.wait_boot(timeout=30)
        assert "[bubble]" in txt, f"--full-auto 启动后 HUD 应显示 [bubble]:\n{txt[:500]}"
        rc = s.quit(timeout=10)
        assert rc == 0, f"退出码应为 0,实际 {rc}"
        assert not s.has_panic(), f"退出时不应 panic:\n{s.raw_output()[-800:]}"


def test_tui_startup_agent_prompt_and_profile(tui, mock_script) -> None:
    """B17 `--agent` + `--prompt-profile` + `--prompt` 启动首轮自动提交并反映活跃 agent。"""
    from tui_pty import text_reply

    script = mock_script([text_reply("B17_INIT_REPLY")] * 6)
    with tui(
        args=["--agent", "reviewer", "--prompt-profile", "auto", "--prompt", "B17 initial prompt"],
        script=script,
    ) as s:
        s.wait_text("▶ B17 initial prompt", timeout=20)
        s.wait_text("B17_INIT_REPLY", timeout=20)
        s.type_text("/agent")
        s.key("enter")
        s.wait_text("/agent: active = 'reviewer'", timeout=15)
        assert not s.has_panic()


def test_tui_invalid_image_flag_fails_fast(sandbox: Sandbox) -> None:
    """B18 非法 `--image` 路径在进 TUI 前快速失败退出。"""
    from tui_pty import TuiSession

    with TuiSession(
        sandbox,
        args=["--image", "/nonexistent/missing.png"],
        cols=100,
        rows=30,
    ) as s:
        rc = _await_exit(s)
        assert rc is not None and rc != 0, f"非法 --image 应非 0 退出,实际 {rc}"
        raw = s.raw_output()
        assert "missing.png" in raw or "读取图片失败" in raw, f"错误信息应提及坏图片路径:\n{raw[-500:]}"
