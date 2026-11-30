"""sc_session.py —— 会话持久化场景：`--resume` 回放续作与 `/rewind` 历史回退。

覆盖：
- `session_resume`：首轮落盘 `<tid>.jsonl` → 退出后 `--resume <唯一前缀>` 重启 →
  回填标记 `已恢复历史会话` 与首轮标记可见 → 续作第二轮累计落盘 ≥2 条；
- `session_rewind`：连续两轮对话后 `/rewind` 打开回退选择器 → 回车截断末轮 →
  `Rewound:` 提示与 `.rewind-*.bak` 备份文件生成 → 清理后继续新回合仍正常收尾。
"""

from __future__ import annotations

import glob
import os
from pathlib import Path

import cli_e2e_lib as lib

RESUME_MARKER = "E2E-RESUME-7788"
CONT_MARKER = "E2E-RESUME-CONT"
REWIND_R1 = "E2E-REWIND-ONE"
REWIND_R2 = "E2E-REWIND-TWO"
REWIND_R3 = "E2E-REWIND-THREE"


def _gw_session_resume(_params: dict) -> list[dict]:
    return [
        {"type": "text", "text": f"已记住 {RESUME_MARKER}"},
        {"type": "text", "text": f"续作回执 {CONT_MARKER}"},
    ]


def _gw_session_rewind(_params: dict) -> list[dict]:
    return [
        {"type": "text", "text": REWIND_R1},
        {"type": "text", "text": REWIND_R2},
        {"type": "text", "text": REWIND_R3},
    ]


def run_session_resume(cx: lib.Ctx) -> None:
    """首轮落盘 → 退出 → `--resume <前缀>` 重启回放 → 续作再落盘。"""
    env = cx.env()
    first_prompt = cx.p("prompt", f"请只回复这串标记：{RESUME_MARKER}")
    with cx.tui(env) as driver:
        cx.checks.add("首轮 TUI 启动到稳定首屏", True)
        screen1 = driver.turn(first_prompt, timeout=cx.timeout())
        cx.checks.add("首轮回合收尾", True)
        if cx.gateway:
            cx.checks.add(
                "首轮回执上屏(网关确定性)",
                RESUME_MARKER in screen1,
                f"屏幕未出现 {RESUME_MARKER}",
            )
        files = env.parent_session_files()
        cx.checks.add("首轮会话 JSONL 落盘", len(files) >= 1, "sessions/ 下没有 jsonl")
        if not files:
            return
        thread_id = Path(files[-1]).stem
        cx.metrics["thread_id"] = thread_id

    # ── 第二段：复用同一隔离 HOME 与网关，`--resume <8位唯一前缀>` 重启 ────
    prefix = thread_id[:8]
    with cx.tui(env, args=["--resume", prefix]) as driver:
        cx.checks.add("续作 TUI 启动到稳定首屏", True)
        try:
            screen_r = driver.wait_screen("已恢复历史会话", timeout=30.0)
            cx.checks.add(
                "续作回放重建历史(提示 + 首轮标记可见)",
                RESUME_MARKER in screen_r,
                f"回放屏幕未包含 {RESUME_MARKER}",
            )
        except lib.WaitTimeout as e:
            cx.checks.add("续作回放重建历史(提示 + 首轮标记可见)", False, str(e))

        screen2 = driver.turn(
            cx.p("continue_prompt", f"继续对话，只回复：续作回执 {CONT_MARKER}"),
            timeout=cx.timeout(),
        )
        cx.checks.add("续作回合收尾", True)
        stats = env.stats()
        cx.checks.add(
            "续作 assistant 消息累计落盘 ≥2",
            stats["assistant_messages"] >= 2,
            f"实际 {stats['assistant_messages']} 条",
        )
        if cx.gateway:
            cx.checks.add(
                "续作回执上屏(网关确定性)",
                CONT_MARKER in screen2,
                f"屏幕未出现 {CONT_MARKER}",
            )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        cx.metrics["assistant_messages"] = stats["assistant_messages"]


def run_session_rewind(cx: lib.Ctx) -> None:
    """两轮对话后 `/rewind` 打开选择器并回车截断 → 生成 `.bak` 备份 → 续聊成功。"""
    env = cx.env()
    with cx.tui(env) as driver:
        driver.turn(cx.p("prompt") or f"第一轮，请只回复 {REWIND_R1}", timeout=cx.timeout())
        driver.turn(f"第二轮，请只回复 {REWIND_R2}", timeout=cx.timeout())
        cx.checks.add("两轮对话落盘完成", len(env.assistant_texts()) >= 2, "assistant 消息不足 2 条")

        # 打开 /rewind 选择器，默认高亮最后一条 user prompt，Enter 确认回退截断。
        driver.send_slash("/rewind")
        try:
            driver.wait_screen("Rewind — select user prompt", timeout=20.0)
            cx.checks.add("/rewind 打开历史回退选择器", True)
        except lib.WaitTimeout as e:
            cx.checks.add("/rewind 打开历史回退选择器", False, str(e))
            return

        driver.s.key("enter")
        try:
            rw_screen = driver.wait_screen("Rewound:", timeout=20.0)
            cx.checks.add(
                "回车回退触发 Rewound 提示",
                "/rewind: loaded prompt" in rw_screen and "Rewound:" in rw_screen,
                "未同时出现回填与 Rewound 提示",
            )
        except lib.WaitTimeout as e:
            cx.checks.add("回车回退触发 Rewound 提示", False, str(e))

        baks = sorted(glob.glob(os.path.join(env.zhuye_home, "sessions", "**", "*.bak"), recursive=True))
        cx.checks.add("回退截断保留 .rewind-*.bak 备份文件", bool(baks), "未在 sessions/ 下发现 .bak 备份")

        # 回退会把选中 prompt 填回 composer；Ctrl+U 清掉后提交全新第三轮。
        driver.s.key("ctrl+u")
        s3 = driver.turn(f"第三轮，请只回复 {REWIND_R3}", timeout=cx.timeout())
        if cx.gateway:
            cx.checks.add(
                "回退后继续新回合正常上屏",
                REWIND_R3 in s3,
                f"屏幕未出现 {REWIND_R3}",
            )
        else:
            cx.checks.add("回退后继续新回合正常收尾", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


SESSION_RESUME = lib.Scenario(
    "session_resume",
    "会话落盘与 --resume 前缀续作回放",
    run_session_resume,
    effort="low",
    defaults={"prompt": "", "continue_prompt": ""},
    gateway_script=_gw_session_resume,
)

SESSION_REWIND = lib.Scenario(
    "session_rewind",
    "对话回退：/rewind 选择器截断、.bak 备份与回退后续聊",
    run_session_rewind,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_session_rewind,
)
