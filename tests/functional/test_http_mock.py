"""真实 HTTP 链路的能力覆盖层:Anthropic Messages API 的 SSE 协议 + 确定性 busy 窗口。

既有能力覆盖层用 `ZHUYE_MODEL=mock/mock-1` —— 那是 zhuye-llm
`ModelClient` 层的内置 provider,**完全绕过** HTTP 传输、SSE 分帧与
Anthropic 协议形态;内置 mock 还「瞬时完成」,离线无法确定性制造 busy
窗口(见 `tests/COVERAGE.md` §6 的相关记录)。

本模块在**测试进程内**起 `mock_anthropic_server.MockAnthropicServer`
(守护线程 + 内核分配端口),让 TUI 真的走一遍:
- 请求构造(URL / header / body);
- SSE 事件分帧:`content_block_start` / `content_block_delta` /
  `content_block_stop` / `message_stop`;
- `tool_use` 块与 `content_block_delta` 聚合。

另外用 `delay` 人为拉长模型响应,制造**确定性 busy 窗口**,
让「回合中断」这类需要时序的用例可复现。历史上这里是 python
子进程 + 轮询探测,在 macos runner 上冷启动可卡死 30s 且无输出
(CI #27/#28),故改为进程内:构造即监听,无启动等待。
"""

from __future__ import annotations

import json
import time
from pathlib import Path

import pytest

from mock_anthropic_server import MockAnthropicServer
from tui_pty import Sandbox, TuiSession

HERE = Path(__file__).resolve().parent

# busy 用例需要的模型响应延迟(秒)。留出足够窗口让用例按下 Esc,
# 同时不至于让整条测试链路拖太久。
BUSY_DELAY_SECS = 6.0


def _start_server(delay_secs: float) -> tuple[MockAnthropicServer, str]:
    """起一个 mock Anthropic server,返回 (server, base_url)。

    构造即完成 bind + listen(端口 0 = 内核分配),无需启动探测。
    """
    server = MockAnthropicServer(port=0, delay=delay_secs)
    return server, server.base_url


def _stop_server(server: MockAnthropicServer) -> None:
    server.stop()


def _wait_exit(s: TuiSession, timeout: float = 10.0) -> int | None:
    """等待 TUI 子进程退出;超时返回 None 而不挂死测试。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and s.returncode() is None:
        time.sleep(0.1)
    return s.returncode()


@pytest.fixture(scope="session")
def http_mock() -> str:
    """无延迟的 mock Anthropic server(会话级,全程复用)。"""
    server, base_url = _start_server(0.0)
    try:
        yield base_url
    finally:
        _stop_server(server)


@pytest.fixture(scope="session")
def http_mock_slow() -> str:
    """带延迟的 mock Anthropic server:制造确定性 busy 窗口。"""
    server, base_url = _start_server(BUSY_DELAY_SECS)
    try:
        yield base_url
    finally:
        _stop_server(server)


def _write_http_config(sandbox: Sandbox, base_url: str) -> None:
    """把 config.toml 指向本地 mock server(走真实 Anthropic provider)。"""
    (sandbox.home / ".zhuye" / "config.toml").write_text(
        "[active]\n"
        'provider = "anthropic"\n'
        "\n"
        "[anthropic]\n"
        'api_key = "sk-ant-mock"\n'
        f'base_url = "{base_url}"\n'
        'model = "mock-claude"\n'
    )


@pytest.fixture()
def http_tui(sandbox: Sandbox, http_mock: str, monkeypatch: pytest.MonkeyPatch):
    """起一个走真实 HTTP(mock server)的 TUI 会话工厂。"""
    # 宿主机若设了 ZHUYE_MODEL=mock/... 会被子进程继承,把真实 provider
    # 顶掉 —— 去掉它,让 config.toml 的 anthropic 段生效。
    monkeypatch.delenv("ZHUYE_MODEL", raising=False)
    _write_http_config(sandbox, http_mock)
    created: list[TuiSession] = []

    def _make(
        args: list[str] | None = None,
        env: dict[str, str] | None = None,
        cols: int = 110,
        rows: int = 34,
    ) -> TuiSession:
        child_env = dict(env or {})
        s = TuiSession(sandbox, args=args, env=child_env, cols=cols, rows=rows)
        created.append(s)
        return s

    yield _make
    for s in created:
        try:
            s.close()
        except Exception:
            pass


def _session_id_of(path: Path) -> str:
    """从会话 JSONL 首行读内部 session_id(双 ID 设计下它可能 ≠ 文件名)。"""
    first = path.read_text(encoding="utf-8").splitlines()[0]
    record = json.loads(first)
    if record.get("type") == "session_meta":
        return str(record["session_id"])
    return path.stem


def test_http_anthropic_sse_roundtrip(http_tui) -> None:
    """H1 真实 HTTP + SSE:一次对话往返,回复经 `content_block_delta` 聚合上屏。

    内置 mock provider 在 `ModelClient` 层就返回了内容,这一层完全不碰
    HTTP 与 Anthropic 协议;本用例让请求真的打到本地 mock server 上,
    走完 URL / header / body / SSE 分帧 / delta 聚合整条链路。
    """
    with http_tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("HTTP_PROBE")
        s.key("enter")
        txt = s.wait_text("MOCK REPLY", timeout=40)
        assert "MOCK REPLY" in txt, f"应收到 mock server 的回复:\n{txt[-400:]}"
        assert "HTTP_PROBE" in txt, f"用户消息应上屏:\n{txt[-400:]}"
        assert not s.has_panic()


def test_resume_across_date_buckets_over_http(http_tui, sandbox) -> None:
    """H2 真实 HTTP 产生的会话:搬到旧日期桶后 `--resume` 仍能回放历史。

    会话文件是 TUI 自己经真实 HTTP 回合写出来的(不是手搓的 fixture),
    把它移到 `2026/01/01` 桶模拟「3 天以上前创建的会话」——这正是旧实现
    `reader::replay` 只扫近 3 天日期桶时会静默丢历史的场景。
    """
    with http_tui() as s:
        s.wait_boot(timeout=30)
        s.type_text("OLD_SESSION_PROBE")
        s.key("enter")
        s.wait_text("MOCK REPLY", timeout=40)
        # 会话落盘在回合提交时;收尾后再退出,确保文件完整。
        s.wait_idle(timeout=30)

    # 会话文件应已落盘。
    files = sandbox.session_files()
    assert files, "回合结束后应有会话 JSONL 落盘"
    src = files[0]
    sid = _session_id_of(src)

    # 搬到旧日期桶。
    old_dir = sandbox.home / ".zhuye" / "sessions" / "2026" / "01" / "01"
    old_dir.mkdir(parents=True, exist_ok=True)
    dst = old_dir / src.name
    src.rename(dst)

    with http_tui(args=["--resume", sid]) as s:
        s.wait_boot(timeout=30)
        txt = s.wait_text("已恢复历史会话", timeout=20)
        assert "回放" in txt, f"跨天会话应回放既往消息:\n{txt[-400:]}"
        assert "回放 0 条消息" not in txt, f"不应回放 0 条:\n{txt[-400:]}"
        assert not s.has_panic()


def test_esc_interrupt_during_deterministic_busy_window(http_tui, sandbox) -> None:
    """H3 确定性 busy 窗口下按 Esc 中断回合,且连按只发一次中断请求。

    内置 mock provider 瞬时完成,离线造不出 busy 窗口(见 COVERAGE §6),
    所以这里用带延迟的 mock server 把模型响应拉长到 `BUSY_DELAY_SECS`。

    断言:
    - 按 Esc 后出现「已发送中断请求」提示;
    - 连按 3 次 Esc,提示**只出现一次**(去抖生效,见 tui/mod.rs 的
      `interrupt_requested` 标记)。
    """
    server, base_url = _start_server(BUSY_DELAY_SECS)
    try:
        _write_http_config(sandbox, base_url)
        with http_tui() as s:
            s.wait_boot(timeout=30)
            s.type_text("BUSY_PROBE")
            s.key("enter")
            # 等模型响应的延迟窗口打开(请求已在途,回合处于 busy)。
            time.sleep(1.5)
            s.key("escape")
            txt = s.wait_text("已发送中断请求", timeout=15)
            assert "已发送中断请求" in txt, f"应提示已发送中断:\n{txt[-400:]}"

            # 连按两次:去抖生效则不再产生新提示。
            s.key("escape")
            s.key("escape")
            time.sleep(0.8)
            after = s.normalized()
            assert after.count("已发送中断请求") == 1, (
                f"连按 Esc 只应发一次中断请求,实际 {after.count('已发送中断请求')} 次:\n{after[-400:]}"
            )
            assert not s.has_panic()
    finally:
        _stop_server(server)


def test_http_credential_failover_switches_to_backup(sandbox, monkeypatch) -> None:
    """H4 primary 凭据 HTTP 429 后切换 backup,最终回复和路由提示可见。"""
    server = MockAnthropicServer(port=0, rate_limit_keys={"sk-primary"})
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'provider = "anthropic"\n'
            "[anthropic]\n"
            f'base_url = "{server.base_url}"\n'
            'model = "mock-claude"\n'
            "[[anthropic.credentials]]\n"
            'label = "primary"\n'
            'api_key = "sk-primary"\n'
            f'base_url = "{server.base_url}"\n'
            "weight = 100\n"
            "cooldown_override_secs = 60\n"
            "[[anthropic.credentials]]\n"
            'label = "backup"\n'
            'api_key = "sk-backup"\n'
            f'base_url = "{server.base_url}"\n'
            "weight = 1\n"
            "cooldown_override_secs = 60\n"
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("H4_ROUTE_PROBE")
            s.key("enter")
            txt = s.wait_text("MOCK REPLY: H4_ROUTE_PROBE", timeout=40)
            keys = server.recorded_keys()
            assert keys[:2] == ["sk-primary", "sk-backup"], f"请求凭据顺序错误:{keys}"
            assert "路由切换" in txt or "路由切换" in s.raw_output(), (
                f"429 后应渲染路由切换提示:\n{txt[-600:]}"
            )
            assert not s.has_panic()
    finally:
        _stop_server(server)


def test_http_spec_fallback_switches_to_configured_model(sandbox, monkeypatch) -> None:
    """H6 主模型凭据池耗尽后,按配置切换到 fallback 模型并完成本回合。"""
    server = MockAnthropicServer(port=0, rate_limit_keys={"sk-primary"})
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'provider = "anthropic"\n'
            "[anthropic]\n"
            f'base_url = "{server.base_url}"\n'
            'model = "primary-model"\n'
            "[[anthropic.credentials]]\n"
            'label = "primary"\n'
            'api_key = "sk-primary"\n'
            f'base_url = "{server.base_url}"\n'
            "weight = 1\n"
            "cooldown_override_secs = 60\n"
            "\n"
            "[openai]\n"
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-fallback"\n'
            'model = "fallback-model"\n'
            "\n"
            "[routing]\n"
            "max_attempts = 4\n"
            "[routing.main]\n"
            'primary = "anthropic/primary-model"\n'
            'fallbacks = ["openai/fallback-model"]\n'
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("H6_FALLBACK_PROBE")
            s.key("enter")
            txt = s.wait_text("模型降级", timeout=40)
            assert "primary-model" in txt and "fallback-model" in txt, (
                f"降级提示应包含起止模型:\n{txt[-800:]}"
            )
            deadline = time.monotonic() + 10
            models = server.recorded_models()
            while "fallback-model" not in models and time.monotonic() < deadline:
                time.sleep(0.05)
                models = server.recorded_models()
            assert "primary-model" in models, f"主模型未请求:{models}"
            assert "fallback-model" in models, f"降级模型未到达网关:{models}"
            assert models.index("primary-model") < models.index("fallback-model"), (
                f"模型切换顺序错误:{models}"
            )
            assert not s.has_panic()
    finally:
        _stop_server(server)


def test_ctrl_c_interrupts_busy_turn_then_second_press_exits(sandbox, monkeypatch) -> None:
    """H5 busy 回合 Ctrl+C:首按中断,1.5s 内二按强制退出。"""
    server = MockAnthropicServer(port=0, delay=BUSY_DELAY_SECS)
    try:
        _write_http_config(sandbox, server.base_url)
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("H5_BUSY_PROBE")
            s.key("enter")
            time.sleep(1.5)
            s.key("ctrl+c")
            txt = s.wait_text("已发送中断请求", timeout=15)
            assert "再按 Ctrl-C 强制退出" in txt, f"首按应提示强制退出:\n{txt[-500:]}"
            assert s.alive(), "首按 Ctrl+C 只应中断回合,不应退出进程"
            assert not s.has_panic()

            s.key("ctrl+c")
            rc = _wait_exit(s, timeout=10)
            assert rc == 0, f"1.5s 内二按 Ctrl+C 应以 0 退出,实际 {rc}"
    finally:
        _stop_server(server)


def test_dynamic_free_model_resolves_from_real_openai_catalog(sandbox, monkeypatch) -> None:
    """H7 `model = "free"` 从真实 OpenAI `/models` 响应解析并用于首个请求。"""
    server = MockAnthropicServer(port=0)
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'provider = "openai"\n'
            "[openai]\n"
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-free"\n'
            'model = "free"\n'
            "[model_discovery]\n"
            "enabled = true\n"
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            assert "openai/mock-free" in s.screen_text(), (
                f"HUD 应显示从清单解析的真实模型:\n{s.screen_text()[-500:]}"
            )
            s.type_text("H7_FREE_PROBE")
            s.key("enter")
            s.wait_text("OPENAI MOCK REPLY: H7_FREE_PROBE", timeout=30)
            assert "mock-free" in server.recorded_models(), "解析结果应进入真实请求"
            assert not s.has_panic()
    finally:
        _stop_server(server)


def test_http_402_wallet_exhaustion_fails_over_to_fallback_group(sandbox, monkeypatch) -> None:
    """H8 主组 402 insufficient_balance → 配额耗尽提示 + 跨组模型降级成功收尾(smart-switch)。"""
    server = MockAnthropicServer(port=0, exhausted_keys={"sk-drained"})
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'group = "group-a"\n'
            "\n"
            "[[model_group]]\n"
            'id = "group-a"\n'
            'endpoint = "anthropic"\n'
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-drained"\n'
            'model = "primary-wallet"\n'
            "\n"
            "[[model_group]]\n"
            'id = "group-b"\n'
            'endpoint = "openai"\n'
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-backup"\n'
            'model = "backup-wallet"\n'
            "\n"
            "[routing.main]\n"
            'primary = "group-a/primary-wallet"\n'
            'fallbacks = ["group-b/backup-wallet"]\n'
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("H8_WALLET_PROBE")
            s.key("enter")
            txt = s.wait_text("OPENAI MOCK REPLY", timeout=40)
            assert "配额耗尽" in txt or "配额耗尽" in s.raw_output(), (
                f"402 耗尽应显示配额耗尽提示:\n{txt[-800:]}"
            )
            assert "模型降级" in txt or "模型降级" in s.raw_output(), (
                f"402 后应显示跨模型降级提示:\n{txt[-800:]}"
            )
            models = server.recorded_models()
            assert "primary-wallet" in models and "backup-wallet" in models, models
            assert not s.has_panic()
    finally:
        _stop_server(server)


def test_http_model_routing_plugin_tiers_and_disable_gate(sandbox, monkeypatch) -> None:
    """H9 `[plugins.config.model-routing]` tiers 自动分级切换,禁用插件后回归单模型。"""
    server = MockAnthropicServer(port=0)
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'group = "openai"\n'
            "\n"
            "[[model_group]]\n"
            'id = "openai"\n'
            'endpoint = "openai"\n'
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-tier"\n'
            'model = "tier-standard"\n'
            "\n"
            "[plugins.config.model-routing]\n"
            "auto_tier = true\n"
            "hysteresis = 2\n"
            "models_dev_refresh = false\n"
            "[plugins.config.model-routing.tiers]\n"
            'cheap = "openai/tier-cheap"\n'
            'standard = "openai/tier-standard"\n'
            'flagship = "openai/tier-flagship"\n'
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("请重构整个模块架构")
            s.key("enter")
            s.wait_text("OPENAI MOCK REPLY", timeout=40)
            assert "tier-flagship" in server.recorded_models(), (
                f"架构重构词应触发 flagship tier:{server.recorded_models()}"
            )

        # 禁用 model-routing 插件后同一复杂提示词不再切换 tier。
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'group = "openai"\n'
            "\n"
            "[[model_group]]\n"
            'id = "openai"\n'
            'endpoint = "openai"\n'
            f'base_url = "{server.base_url}"\n'
            'api_key = "sk-tier"\n'
            'model = "tier-standard"\n'
            "\n"
            "[plugins]\n"
            'disabled_plugins = ["model-routing"]\n'
            "[plugins.config.model-routing]\n"
            "auto_tier = true\n"
            "models_dev_refresh = false\n"
            "[plugins.config.model-routing.tiers]\n"
            'flagship = "openai/tier-flagship"\n'
        )
        before = len(server.recorded_models())
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("请重构整个模块架构")
            s.key("enter")
            s.wait_text("OPENAI MOCK REPLY", timeout=40)
            after_models = server.recorded_models()[before:]
            assert after_models and all(m == "tier-standard" for m in after_models), (
                f"禁用 model-routing 后不应触发 tier 切换:{after_models}"
            )
    finally:
        _stop_server(server)


def test_http_turn_meter_reminder_does_not_shadow_last_user(sandbox, monkeypatch) -> None:
    """H10 显式启用 turn-meter 后,提醒段不抢占「最后一条用户输入」(指针 62ddd352)。

    引擎 v0.1.21 起 `DynamicReminder`(turn-meter 计量行)改为**请求级**尾部注入:
    作为独立的 user `<system-reminder>` 消息追加,不写历史、不落 rollout(此前
    逐迭代持久化一条会让长工具回路上下文膨胀)。按 last-user 路由的测试网关
    (上游 zhuye-core AGENTS 契约)必须跳过这类提醒段;同时落盘会话不得含提醒段。
    """
    server = MockAnthropicServer(port=0)
    try:
        (sandbox.home / ".zhuye" / "config.toml").write_text(
            "[active]\n"
            'provider = "anthropic"\n'
            "[anthropic]\n"
            f'base_url = "{server.base_url}"\n'
            'model = "mock-claude"\n'
            "[[anthropic.credentials]]\n"
            'label = "primary"\n'
            'api_key = "sk-turnmeter"\n'
            f'base_url = "{server.base_url}"\n'
            "weight = 100\n"
            "\n"
            "[plugins]\n"
            'enabled_plugins = ["turn-meter"]\n'
        )
        monkeypatch.delenv("ZHUYE_MODEL", raising=False)
        with TuiSession(sandbox) as s:
            s.wait_boot(timeout=30)
            s.type_text("H10_TURN_PROBE")
            s.key("enter")
            txt = s.wait_text("MOCK REPLY: H10_TURN_PROBE", timeout=40)
            assert "MOCK REPLY: H10_TURN_PROBE" in txt, (
                f"提醒段不得抢占 last-user 回显:\n{txt[-600:]}"
            )
            assert not s.has_panic()
        # 请求面:每个请求都按真实输入路由(一次提交会多次调用模型);
        # turn-meter 提醒确实到达 wire 且被网关跳过(show_always 默认开,
        # 每次 pre_loop 都产出计量行,注入是确定性的)。
        recorded = server.recorded_last_users()
        assert recorded and all(u == "H10_TURN_PROBE" for u in recorded), (
            f"每个请求的 last_user 都应是真实输入:{recorded}"
        )
        assert server.reminder_skips() >= 1, "turn-meter 提醒应到达请求并被网关跳过"
        # 落盘面:请求级提醒不入盘 —— 会话 JSONL 不得出现 plugin-reminders 段。
        sessions_dir = sandbox.home / ".zhuye" / "sessions"
        for path in sessions_dir.rglob("*.jsonl"):
            body = path.read_text(encoding="utf-8", errors="replace")
            assert "plugin-reminders" not in body, f"提醒段不应落盘: {path}"
    finally:
        _stop_server(server)
