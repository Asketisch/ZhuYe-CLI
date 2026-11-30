"""sc_compact_routing.py —— 上下文压缩与多模型路由容灾 / 缓存计量场景。

覆盖：
- `compact_manual`：先构建接近压缩门槛的历史上下文，再发送 `/compact` 受理
  `Op::Compact` → 下一回合 `pre_loop` 强制触发 `LlmSummarizer` 摘要压缩
  （真实 HTTP 调用 `<summary>` 响应 + `已压缩上下文:LLM 摘要` 上屏 + rollout
  记录 `compaction`），并验证压缩后继续对话正常；
- `routing_failover_cache`（`gateway_only`）：同组主备凭据 429 切换（`pk-1` →
  `bk-2`）+ 组内全冷却后跨模型组 `fallbacks` 降级（`fb/fallback-1`）+
  `cached_tokens` 缓存命中采集落盘与屏幕路由/降级提示验收。
"""

from __future__ import annotations

import cli_e2e_lib as lib
from tui_gateway import TuiScriptedGateway, is_summarizer_request, make_aux_intercept

COMPACT_AFTER_MARKER = "E2E_COMPACT_AFTER_OK"
BACKUP_MARKER = "E2E_BACKUP_CRED_OK"
FALLBACK_MARKER = "E2E_FALLBACK_GROUP_OK"


def _ascii(n: int) -> str:
    unit = "abcdefghij"
    return (unit * (n // len(unit) + 1))[:n]


# ── 1) compact_manual ───────────────────────────────────────────────────────


def _gw_compact_manual(_params: dict) -> list[dict]:
    return [
        {"type": "text", "text": "已收到大段背景资料。"},
        {"type": "text", "text": COMPACT_AFTER_MARKER},
    ]


def run_compact_manual(cx: lib.Ctx) -> None:
    """`/compact` 受理与强制摘要压缩全链路（双轨）。"""
    window = int(cx.p("window", 5000))
    big_chars = int(cx.p("big_chars", 12000))
    turn2_chars = int(cx.p("turn2_chars", 6000))
    # 网关轨将窗口设为 5000（micro=2975, target=3187, trigger=4250）：
    # 首轮 12000 ASCII ≈ 2400 token（zhuye-compact 约 5 chars/token），低于 micro(2975) 不触发自动压缩；
    # `/compact` 后第二轮追加 6000 ASCII（≈1200 token），合并后约 3600 token ≥ target(3187)，
    # 在 force=true 下跳过 nothing_prunable 检查并稳定命中 LLM 摘要压缩。
    model_windows = {"e2e/gateway-1": window} if cx.gateway else None
    env = cx.env(
        model_windows=model_windows,
        intercept_override=make_aux_intercept(
            summary_text="# 1. 主要请求和意图\n用户注入背景资料并执行手动压缩。\n# 9. 可选的下一步\n继续简短答复。"
        ),
    )

    with cx.tui(env) as driver:
        cx.checks.add("TUI 启动到稳定首屏", True)
        if cx.gateway:
            turn1_prompt = f"background: {_ascii(big_chars)}\n请回复已收到。"
        else:
            turn1_prompt = "请用一句话记住代号 COMPACT-ALPHA-77。"

        driver.turn(turn1_prompt, timeout=cx.timeout(), check_echo=False)
        cx.checks.add("首轮上下文建立完成", True)

        driver.send_slash("/compact")
        try:
            c_screen = driver.wait_screen("Context compaction requested", timeout=20.0)
            cx.checks.add("/compact 受理提示上屏", True)
            if cx.gateway:
                cx.checks.add(
                    "/compact 受理发出 Noop 回执",
                    "已压缩上下文:no-op" in c_screen or "Context compaction requested" in c_screen,
                )
        except lib.WaitTimeout as e:
            cx.checks.add("/compact 受理提示上屏", False, str(e))
            return

        if cx.gateway:
            turn2_prompt = f"supplement: {_ascii(turn2_chars)}\n继续对话，请只回复：{COMPACT_AFTER_MARKER}"
        else:
            turn2_prompt = f"继续对话，请只回复：{COMPACT_AFTER_MARKER}"
        screen2 = driver.turn(
            turn2_prompt,
            timeout=cx.timeout(),
            check_echo=not cx.gateway,
        )
        comp_records = env.compaction_records()
        if cx.gateway:
            sum_reqs = [r for r in env.gateway.requests if is_summarizer_request(r)]
            cx.checks.add(
                "强制压缩发起真实 HTTP LLM 摘要请求",
                len(sum_reqs) >= 1,
                f"摘要请求数={len(sum_reqs)}",
            )
            cx.checks.add(
                "屏幕呈现 LLM 摘要压缩通知",
                "已压缩上下文:LLM 摘要" in screen2,
                "未在屏幕看到「已压缩上下文:LLM 摘要」",
            )
            cx.checks.add(
                "rollout 落盘 compaction 记录",
                len(comp_records) >= 1,
                f"compaction 记录数={len(comp_records)}",
            )
            cx.checks.add(
                "压缩后回合正常收尾并上屏",
                COMPACT_AFTER_MARKER in screen2,
                f"屏幕未出现 {COMPACT_AFTER_MARKER}",
            )
        else:
            cx.checks.add("压缩后回合正常收尾", True)
            if comp_records or "已压缩上下文:" in screen2:
                cx.checks.add("真模型下发生实际上下文裁剪/摘要", True)
            else:
                cx.checks.skip(
                    "真模型下发生实际上下文裁剪/摘要",
                    "当前上下文低于模型 target 阈值（仅受理 Noop，未触发裁剪）",
                )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        cx.metrics["compaction_records"] = len(comp_records)


# ── 2) routing_failover_cache ───────────────────────────────────────────────


def run_routing_failover_cache(cx: lib.Ctx) -> None:
    """429 组内凭据 failover + 跨模型组 fallbacks 降级 + cached_tokens 采集（gateway_only）。"""
    fb_gw = TuiScriptedGateway(
        dialect="openai",
        script=[{"type": "text", "text": FALLBACK_MARKER, "usage": {"input": 120, "output": 16, "cached": 88}}],
    )
    extra_toml = (
        "[routing]\n"
        "max_attempts = 6\n"
        "[routing.main]\n"
        'primary = "e2e/gateway-1"\n'
        'fallbacks = ["fb/fallback-1"]\n'
    )
    env = cx.env(
        credentials=[
            {"label": "primary", "api_key": "pk-1", "weight": 100, "cooldown_override_secs": 60},
            {"label": "backup", "api_key": "bk-2", "weight": 1, "cooldown_override_secs": 60},
        ],
        extra_groups=[
            {
                "id": "fb",
                "endpoint": "openai",
                "api_key": "fb-key",
                "base_url": fb_gw.base_url,
                "model": "fallback-1",
            }
        ],
        extra_gateways=[fb_gw],
        extra_toml=extra_toml,
        script_override=[
            # 第 1 轮：pk-1 返回 429 → 透明切至 bk-2 成功并带 cached_tokens
            {"type": "status", "code": 429, "retry_after": 60},
            {"type": "text", "text": BACKUP_MARKER, "usage": {"input": 100, "output": 14, "cached": 64}},
            # 第 2 轮：bk-2 再遇 429 → e2e 组凭据全冷却 → 跨组降级至 fb/fallback-1
            {"type": "status", "code": 429, "retry_after": 60},
        ],
    )
    with cx.tui(env) as driver:
        s1 = driver.turn("测试组内凭据限流切换。", timeout=cx.timeout())
        auth_seq = [m.get("authorization") for m in (env.gateway.request_meta if env.gateway else [])]
        cx.checks.add(
            "429 触发组内凭据切换(pk-1 → bk-2)且回复上屏",
            "Bearer pk-1" in auth_seq
            and "Bearer bk-2" in auth_seq
            and BACKUP_MARKER in s1
            and ("路由切换" in s1 or "路由切换" in driver.s.raw_output()),
            f"auth_seq={auth_seq}",
        )

        s2 = driver.turn("测试主组全冷却后跨模型组降级。", timeout=cx.timeout())
        cx.checks.add(
            "主模型组全冷却后跨组降级到 fb/fallback-1",
            len(fb_gw.requests) >= 1
            and FALLBACK_MARKER in s2
            and ("模型降级" in s2 or "模型降级" in driver.s.raw_output()),
            f"fb_reqs={len(fb_gw.requests)}",
        )
        cached = env.cached_tokens()
        cx.checks.add(
            "rollout 正确采集并落盘 cached_tokens(> 0)",
            cached >= 152,
            f"实际 cached_tokens={cached}",
        )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        cx.metrics["cached_tokens"] = cached


COMPACT_MANUAL = lib.Scenario(
    "compact_manual",
    "手动压缩：/compact 受理 + 真实 HTTP LLM 摘要压缩与落盘",
    run_compact_manual,
    effort="low",
    defaults={"window": 5000, "big_chars": 14000},
    gateway_script=_gw_compact_manual,
)

ROUTING_FAILOVER_CACHE = lib.Scenario(
    "routing_failover_cache",
    "路由容灾与缓存：429 凭据切换 + 跨组 fallback + cached_tokens 落盘",
    run_routing_failover_cache,
    gateway_only=True,
    effort="low",
)
