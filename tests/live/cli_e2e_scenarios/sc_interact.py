"""sc_interact.py —— TUI 交互控制与异常恢复场景。

覆盖：
- `interact_approval_deny`：写工具触发 `APPROVAL NEEDED` 后按 `n` 拒绝 → 屏幕显示
  `Approval denied` 与 `✗ bash`，工作区无副作用，回合收尾；
- `interact_ask_user`：串联结构化选择面板 `ask_user_question`（按 `1`+`Enter`）与
  自由文本条 `ask_user`（输入回答回车 → `(回答)` 前缀上屏）；
- `interact_interrupt_recover`：慢响应流式 busy 窗口按 `Esc` 发出中断请求
  （`已发送中断请求`）→ 进程存活并回归空闲 → 紧接下一轮对话正常收尾落盘。
"""

from __future__ import annotations

import time

import cli_e2e_lib as lib

DENY_FILE = "E2E_DENY_SHOULD_NOT_EXIST.txt"
FREE_ANSWER = "E2E_ASK_ANSWER_9527"
RECOVER_MARKER = "E2E_RECOVERED_OK"


# ── 1) interact_approval_deny ───────────────────────────────────────────────


def _gw_approval_deny(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "bash", "args": {"command": f"touch {DENY_FILE}"}},
        {"type": "text", "text": "已记录用户拒绝，未执行命令。"},
    ]


def run_interact_approval_deny(cx: lib.Ctx) -> None:
    """审批拒绝：按 `n` 拒绝高风险命令 → ✗ bash + Approval denied + 无文件副作用。"""
    env = cx.env()
    with cx.tui(env) as driver:
        denied = False

        def _deny(drv: lib.TuiDriver, screen: str) -> bool:
            nonlocal denied
            if lib.APPROVAL_ANCHOR in screen and not denied:
                denied = True
                drv.s.type_text("n")
                time.sleep(0.8)
                return True
            return False

        screen = driver.turn(
            cx.p("prompt") or f"请用 bash 工具执行 `touch {DENY_FILE}`。",
            timeout=cx.timeout(),
            respond=[_deny],
            auto_approve=False,
        )
        cx.checks.add(
            "被拒文件未在工作区生成",
            not cx.exists(env.ws, DENY_FILE),
            f"工作区意外出现 {DENY_FILE}",
        )
        if cx.gateway:
            cx.checks.add("弹出 APPROVAL NEEDED 并按 n 拒绝", denied, "未捕获审批条")
            cx.checks.add(
                "屏幕出现拒绝原因与失败行(Approval denied / ✗ bash)",
                "Approval denied" in screen and "✗ bash" in screen and "✓ bash" not in screen,
                "屏幕上缺少 Approval denied 或 ✗ bash",
            )
        else:
            if denied:
                cx.checks.add("真模型弹审批并完成拒绝路径", "Approval denied" in screen)
            else:
                lib.skip_all(cx, ["真模型弹审批并完成拒绝路径"], "真模型未调用需审批工具")
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 2) interact_ask_user ────────────────────────────────────────────────────


def _gw_ask_user(_params: dict) -> list[dict]:
    return [
        {
            "type": "tool_call",
            "name": "ask_user_question",
            "args": {
                "questions": [
                    {
                        "header": "E2E方案",
                        "question": "请选择输出格式?",
                        "options": [
                            {"label": "html", "description": "单页HTML"},
                            {"label": "md", "description": "Markdown"},
                        ],
                        "multi_select": False,
                    }
                ]
            },
        },
        {"type": "tool_call", "name": "ask_user", "args": {"prompt": "请填写自定义备注"}},
        {"type": "text", "text": f"已收到选择与备注：{FREE_ANSWER}"},
    ]


def run_interact_ask_user(cx: lib.Ctx) -> None:
    """AskUser 双形态交互：结构化单选面板 + 自由文本输入条串联完成。"""
    env = cx.env()
    q_logs: list[str] = []
    f_logs: list[str] = []
    q_done = False
    f_done = False

    def _on_q(drv: lib.TuiDriver, screen: str) -> bool:
        nonlocal q_done
        if not q_done and lib.ASK_QUESTION_ANCHOR in screen:
            q_done = True
            q_logs.append(screen)
            drv.s.type_text("1")
            drv.s.key("enter")
            time.sleep(0.8)
            return True
        return False

    def _on_f(drv: lib.TuiDriver, screen: str) -> bool:
        nonlocal f_done
        if not f_done and lib.ASK_FREE_ANCHOR in screen:
            f_done = True
            f_logs.append(screen)
            drv.s.type_text(FREE_ANSWER)
            drv.s.key("enter")
            time.sleep(0.8)
            return True
        return False

    with cx.tui(env) as driver:
        screen = driver.turn(
            cx.p("prompt")
            or "请先调用 ask_user_question 询问我选择 html 还是 md，再调用 ask_user 让我填写备注。",
            timeout=cx.timeout(),
            respond=[_on_q, _on_f],
        )
        if cx.gateway:
            cx.checks.add(
                "AskUserQuestion 面板弹出勾选并提交(✓ ask_user_question)",
                q_done and "✓ ask_user_question" in screen,
                f"q_done={q_done}",
            )
            cx.checks.add(
                "ask_user 自由文本条弹出并回答上屏((回答) + ✓ ask_user)",
                f_done and f"(回答) {FREE_ANSWER}" in screen and "✓ ask_user" in screen,
                f"f_done={f_done}",
            )
        else:
            if q_done or f_done:
                cx.checks.add("真模型触发 AskUser 交互并继续回合", True)
            else:
                lib.skip_all(cx, ["真模型触发 AskUser 交互并继续回合"], "真模型未调用 AskUser 工具")
        stats = env.stats()
        cx.checks.add(
            "assistant 消息落盘 ≥1",
            stats["assistant_messages"] >= 1,
            f"实际 {stats['assistant_messages']} 条",
        )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 3) interact_interrupt_recover ───────────────────────────────────────────


def _gw_interrupt_recover(params: dict) -> list[dict]:
    delay_secs = float(params.get("delay_secs") or 5.0)
    return [
        {"type": "text", "text": "SHOULD_BE_INTERRUPTED", "delay_secs": delay_secs},
        {"type": "text", "text": RECOVER_MARKER},
    ]


def run_interact_interrupt_recover(cx: lib.Ctx) -> None:
    """流式 busy 窗口按 Esc 中断回合，恢复空闲后下一轮对话照常完成。"""
    env = cx.env()
    with cx.tui(env) as driver:
        slow_prompt = (
            "请开始一个长响应任务。"
            if cx.gateway
            else "请用 200 字详细分点分析终端渲染优化策略，不要调用工具。"
        )
        driver.send(slow_prompt)
        try:
            driver.wait_busy(timeout=20.0)
            busy_seen = True
        except lib.WaitTimeout:
            busy_seen = False

        if busy_seen:
            time.sleep(0.5)
            driver.s.key("esc")
            try:
                driver.wait_screen("已发送中断请求", timeout=15.0)
                cx.checks.add("busy 窗口按 Esc 提示「已发送中断请求」", True)
            except lib.WaitTimeout as e:
                if cx.gateway:
                    cx.checks.add("busy 窗口按 Esc 提示「已发送中断请求」", False, str(e))
                else:
                    cx.checks.skip("busy 窗口按 Esc 提示「已发送中断请求」", "真模型在 Esc 前已收尾")
            driver.wait_idle(timeout=30.0, what="中断后恢复空闲")
            cx.checks.add("中断后 TUI 存活并回归空闲", driver.alive, "进程已退出")
        else:
            if cx.gateway:
                cx.checks.add("触发流式 busy 窗口", False, "未观测到忙碌 spinner")
                return
            cx.checks.skip("busy 窗口按 Esc 中断", "真模型回复过快未进入等待窗口")
            driver.wait_idle(timeout=30.0)

        # 中断后紧接第二轮对话，验证状态机与 HTTP 连接池完好。
        after = driver.turn(
            f"中断已结束，请只回复：{RECOVER_MARKER}",
            timeout=cx.timeout(),
        )
        if cx.gateway:
            cx.checks.add(
                "中断后下一轮对话正常收尾并上屏",
                RECOVER_MARKER in after,
                f"屏幕未出现 {RECOVER_MARKER}",
            )
        else:
            cx.checks.add("中断后下一轮对话正常收尾", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


INTERACT_APPROVAL_DENY = lib.Scenario(
    "interact_approval_deny",
    "工具审批拒绝：n 拒绝高风险命令 → ✗ bash 且无副作用",
    run_interact_approval_deny,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_approval_deny,
)

INTERACT_ASK_USER = lib.Scenario(
    "interact_ask_user",
    "AskUser 双形态交互：结构化面板 + 自由文本输入条",
    run_interact_ask_user,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_ask_user,
)

INTERACT_INTERRUPT_RECOVER = lib.Scenario(
    "interact_interrupt_recover",
    "流式中断恢复：busy 窗口 Esc 中断后继续正常对话",
    run_interact_interrupt_recover,
    effort="low",
    defaults={"delay_secs": 5.0},
    gateway_script=_gw_interrupt_recover,
)
