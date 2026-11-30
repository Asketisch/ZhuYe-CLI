"""sc_turn.py —— 基础轮次与多方言真实 Wire 场景。

覆盖：
- `turn_basic`：单轮问答收尾 / assistant 消息与 token 用量落盘 / 无 panic；
- `turn_tool_approve`：写工具 `bash` 触发 `APPROVAL NEEDED` → `y` 放行 →
  `✓ bash` 与工作区文件落盘（F04 起纯读命令免审批，用写命令稳定锻炼审批链）；
- `turn_anthropic_wire`（`gateway_only`）：`endpoint = "anthropic"` 走真实
  Anthropic Messages SSE（含 `input_json_delta` 分片工具参数聚合与流式文本）。
"""

from __future__ import annotations

import cli_e2e_lib as lib

BASIC_MARKER = "E2E-OK-4021"
TOOL_MARKER = "zhuye-e2e-tool-probe"
ANTHROPIC_DELTA_MARKER = "ANTHROPIC_DELTA_OK"
ANTHROPIC_DONE_MARKER = "ANTHROPIC_WIRE_DONE"


def _gw_turn_basic(_params: dict) -> list[dict]:
    return [{"type": "text", "text": BASIC_MARKER}]


def _gw_turn_tool(_params: dict) -> list[dict]:
    return [
        {
            "type": "tool_call",
            "name": "bash",
            "args": {"command": f"touch E2E_TOOL_PROBE.txt && echo {TOOL_MARKER}"},
        },
        {"type": "text", "text": f"工具执行完成：{TOOL_MARKER}"},
    ]


def _gw_turn_anthropic(_params: dict) -> list[dict]:
    return [
        {
            "type": "tool_call_delta",
            "name": "echo",
            "chunks": ['{"text":"', f'{ANTHROPIC_DELTA_MARKER}"}}'.replace("}}", "}")],
        },
        {"type": "text", "text": ANTHROPIC_DONE_MARKER},
    ]


def run_turn_basic(cx: lib.Ctx) -> None:
    """单轮问答：真实 HTTP/SSE 回合收尾、rollout 落盘、token 计量与无 panic。"""
    env = cx.env()
    prompt = (
        cx.p("prompt", f"请只回复这串标记：{BASIC_MARKER}")
        if cx.gateway
        else cx.p("prompt", "1+1 等于几？只回答数字，不要调用任何工具。")
    )
    with cx.tui(env) as driver:
        cx.checks.add("TUI 启动到稳定首屏", True)
        screen = driver.turn(prompt, timeout=cx.timeout())
        cx.checks.add("回合收尾(spinner 消失)", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        stats = env.stats()
        cx.checks.add(
            "assistant 消息落盘 ≥1",
            stats["assistant_messages"] >= 1,
            f"实际 {stats['assistant_messages']} 条",
        )
        cx.checks.add(
            "token 用量落盘(total > 0)",
            stats["usage"]["total_tokens"] > 0,
            f"实际 {stats['usage']}",
        )
        if cx.gateway and env.gateway is not None:
            cx.checks.add(
                "请求走真实 HTTP 网关",
                len(env.gateway.requests) >= 1,
                f"请求数={len(env.gateway.requests)}",
            )
            cx.checks.add(
                "屏幕出现回执标记(网关确定性)",
                BASIC_MARKER in screen,
                f"屏幕未出现 {BASIC_MARKER}",
            )
        cx.metrics["usage"] = stats["usage"]


def run_turn_tool_approve(cx: lib.Ctx) -> None:
    """写命令工具调用触发 `APPROVAL NEEDED` → `y` 放行 → 输出与文件双落盘。"""
    env = cx.env()
    prompt = cx.p(
        "prompt",
        f"请用 bash 工具执行 `touch E2E_TOOL_PROBE.txt && echo {TOOL_MARKER}`，不要额外解释。",
    )
    with cx.tui(env) as driver:
        cx.checks.add("TUI 启动到稳定首屏", True)
        screen = driver.turn(prompt, timeout=cx.timeout())
        cx.checks.add("回合收尾(spinner 消失)", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        stats = env.stats()
        cx.checks.add(
            "assistant 消息落盘 ≥1",
            stats["assistant_messages"] >= 1,
            f"实际 {stats['assistant_messages']} 条",
        )
        probe_exists = cx.exists(env.ws, "E2E_TOOL_PROBE.txt")
        if cx.gateway:
            cx.checks.add(
                "触发审批面板并经 y 放行",
                bool(driver.approvals_seen),
                f"审批记录={len(driver.approvals_seen)}",
            )
            cx.checks.add(
                "工具输出与成功行上屏(✓ bash)",
                "✓ bash" in screen and TOOL_MARKER in screen,
                f"屏幕未含 ✓ bash 或 {TOOL_MARKER}",
            )
            cx.checks.add(
                "工作区副作用文件落盘(E2E_TOOL_PROBE.txt)",
                probe_exists,
                "工作区未见 E2E_TOOL_PROBE.txt",
            )
        else:
            if "✓ bash" in screen or probe_exists:
                cx.checks.add("真模型调用 bash 工具并成功落盘", True)
            else:
                lib.skip_all(
                    cx,
                    ["真模型调用 bash 工具并成功落盘"],
                    "真模型未按提示词调用 bash 工具",
                )
        cx.metrics["usage"] = stats["usage"]


def run_turn_anthropic_wire(cx: lib.Ctx) -> None:
    """Anthropic Messages SSE 全链路：分片 tool_use 聚合 + 流式文本 + 真实路径断言。"""
    env = cx.env(dialect="anthropic")
    with cx.tui(env) as driver:
        cx.checks.add("Anthropic 方言 TUI 启动到稳定首屏", True)
        screen = driver.turn(
            "请调用 echo 工具输出测试标记。",
            timeout=cx.timeout(),
        )
        cx.checks.add("回合收尾(spinner 消失)", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        meta = env.gateway.request_meta if env.gateway is not None else []
        cx.checks.add(
            "请求命中 Anthropic /v1/messages 端点",
            bool(meta) and all(m.get("path") == "/v1/messages" for m in meta),
            f"paths={[m.get('path') for m in meta]}",
        )
        cx.checks.add(
            "input_json_delta 分片参数聚合并执行成功(✓ echo)",
            "✓ echo" in screen and ANTHROPIC_DELTA_MARKER in screen,
            f"屏幕未含 ✓ echo 或 {ANTHROPIC_DELTA_MARKER}",
        )
        cx.checks.add(
            "Anthropic 流式文本收尾上屏",
            ANTHROPIC_DONE_MARKER in screen,
            f"屏幕未出现 {ANTHROPIC_DONE_MARKER}",
        )
        stats = env.stats()
        cx.checks.add(
            "token 用量落盘(total > 0)",
            stats["usage"]["total_tokens"] > 0,
            f"实际 {stats['usage']}",
        )
        cx.metrics["usage"] = stats["usage"]


TURN_BASIC = lib.Scenario(
    "turn_basic",
    "单轮问答：真实 HTTP/SSE 收尾与落盘",
    run_turn_basic,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_turn_basic,
)

TURN_TOOL_APPROVE = lib.Scenario(
    "turn_tool_approve",
    "写工具审批链：APPROVAL NEEDED → y 放行 → 输出与文件落盘",
    run_turn_tool_approve,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_turn_tool,
)

TURN_ANTHROPIC_WIRE = lib.Scenario(
    "turn_anthropic_wire",
    "Anthropic Messages SSE：分片 tool_use 聚合与流式往返",
    run_turn_anthropic_wire,
    gateway_only=True,
    effort="low",
    gateway_dialect="anthropic",
    gateway_script=_gw_turn_anthropic,
)
