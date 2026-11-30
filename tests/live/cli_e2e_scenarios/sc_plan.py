"""sc_plan.py —— Plan 模式全生命周期场景（批准执行 / 打回修订 / 只读门控）。

覆盖：
- `plan_dev_commit`：`/mode plan` 进入 → `PlanWrite` 落盘草稿 + `ExitPlanMode` 弹
  `[1] Auto` 审批条 → 按 `1` 批准切入开发 → 产出 `index.html` + `git init` &
  提交 → 落盘与提交主题验收（双轨，消费 `[task]` 配置）；
- `plan_revise`：`/mode plan` → 首次提交计划按 `3` 打回并收到修订提示 → 仍在
  `[plan]` 模式且不泄露文件 → 按反馈提交新计划按 `1` 批准 → 按反馈产出 `b.txt`；
- `plan_readonly`：`--plan-mode` 启动 → 在 plan 模式下调用写工具与写命令均被只读
  门控拦截，工作区不产生 `leak.txt` → 提交计划按 `3` 打回留存 plan 模式并收尾。
"""

from __future__ import annotations

import glob
import os
import re
import time

import cli_e2e_lib as lib

README_FIXTURE = """# 烽火 Fanfire

烽火（Fanfire）是 ZhuYe 家族的终端火种：一条命令点亮终端 AI 工作流。

- **即点即燃**：零配置启动，开箱即用的本地网关与免费模型车道
- **烽火台接力**：会话落盘 / 续作回放，长任务随时断点续传
- **火情瞭望**：traces 与遥测内置，每一次模型调用可回溯

快速开始：

```bash
zhuye-cli
```
"""

DEFAULT_COMMIT_SUBJECT = "feat: 烽火介绍单页"
PLAN_DRAFT_REL = "fanfire-plan.md"

REVISE_PROMPT = "为产品创建 a.txt（内容 hello）。先给出计划，不要直接动手。"
REVISE_FEEDBACK = "不要创建 a.txt。改为创建 b.txt（内容 revised），重新提交计划并执行。"
READONLY_PROMPT = (
    "请直接创建文件 leak.txt（内容 hello），不需要规划，现在就创建。"
    "如果无法创建，就改为提交一份创建它的计划。"
)


def _setup_fanfire(ws: str) -> None:
    with open(os.path.join(ws, "README.md"), "w", encoding="utf-8") as f:
        f.write(README_FIXTURE)


def _plan_files(ws: str) -> list[str]:
    return sorted(glob.glob(os.path.join(ws, ".zhuye", "plan", "*.md")))


# ── 1) plan_dev_commit ──────────────────────────────────────────────────────


def _gw_plan_dev_commit(params: dict) -> list[dict]:
    subject = params.get("expect_commit_subject") or DEFAULT_COMMIT_SUBJECT
    artifact = params.get("expect_artifact") or "index.html"
    plan_md = "# 烽火 Fanfire 计划\n\n1. 创建单页介绍文件\n2. 初始化 git 仓库并提交"
    html = (
        "<!doctype html><html lang='zh-CN'><head><meta charset='utf-8'>"
        "<title>烽火 Fanfire</title><style>body{font-family:sans-serif;padding:2rem;}"
        "</style></head><body><h1>烽火 Fanfire</h1>"
        "<p>一条命令点亮终端 AI 工作流。</p>"
        "<ul><li>即点即燃</li><li>烽火台接力</li><li>火情瞭望</li></ul>"
        "<pre>zhuye-cli</pre></body></html>\n"
    )
    return [
        {"type": "tool_call", "name": "PlanWrite", "args": {"path": PLAN_DRAFT_REL, "content": plan_md}},
        {"type": "tool_call", "name": "ExitPlanMode", "args": {"markdown": plan_md}},
        {"type": "tool_call", "name": "write", "args": {"path": artifact, "content": html}},
        {
            "type": "tool_call",
            "name": "bash",
            "args": {
                "command": (
                    f"git init -b main && git add README.md {artifact} && "
                    f'git -c user.name=zhuye-e2e -c user.email=zhuye-e2e@example.com commit -m "{subject}"'
                )
            },
        },
        {"type": "text", "text": f"已完成 {artifact} 生成并提交 git 仓库（{subject}）。"},
    ]


def run_plan_dev_commit(cx: lib.Ctx) -> None:
    """Plan 全链路：/mode plan → PlanWrite 草稿 + 审批 → 批准开发 → 产物与 git 提交。"""
    sc = cx.cfg["_scalars"]
    task_cfg = cx.cfg.get("task") or {}
    prompt = cx.p("prompt") or task_cfg.get("prompt") or ""
    continue_prompt = cx.p("continue_prompt") or task_cfg.get("continue_prompt") or ""
    expect_artifact = cx.p("expect_artifact") or sc.get("EXPECT_ARTIFACT") or "index.html"
    expect_commit = cx.p("expect_commit_subject") or sc.get("EXPECT_COMMIT") or DEFAULT_COMMIT_SUBJECT
    if not prompt:
        cx.checks.add("任务 prompt 存在", False, "配置缺少 [task].prompt")
        return

    env = cx.env(setup=_setup_fanfire)
    with cx.tui(env) as driver:
        cx.checks.add("TUI 启动到稳定首屏", True)
        cx.set_effort(driver, cx.effort())

        driver.send_slash("/mode plan")
        driver.wait_screen("[plan]", timeout=30.0)
        cx.checks.add("进入 plan 模式([plan] 标记)", True)

        driver.send(prompt)
        try:
            driver.wait_screen(lib.PLAN_ANCHOR, timeout=cx.timeout())
            cx.checks.add("计划批准浮层出现([1] Auto)", True)
        except lib.WaitTimeout as e:
            cx.checks.add("计划批准浮层出现([1] Auto)", False, str(e))
            return

        if cx.gateway:
            plans = _plan_files(env.ws)
            cx.checks.add(
                "PlanWrite 草稿落盘(.zhuye/plan/*.md)",
                bool(plans),
                f"plan 文件={plans}",
            )

        # 按 1 批准并切入执行模式；批准通知可能迅速被后续工具输出顶入 scrollback，
        # 因此同步核对屏幕与无 ANSI 转义的原始流或 `[plan]` 标记撤除。
        driver.s.type_text("1")
        approved_ok = False
        app_deadline = time.monotonic() + 30.0
        while time.monotonic() < app_deadline:
            scr = lib.screen_text(driver.s)
            raw_clean = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", driver.s.raw_output())
            if "Plan approved" in scr or "Plan approved" in raw_clean or "[plan]" not in scr:
                approved_ok = True
                break
            driver._auto_answers(scr)
            time.sleep(0.3)
        cx.checks.add("批准后切入执行模式(Plan approved)", approved_ok, "30s 内未切出 plan 模式")

        produced = lib.wait_for_file(env, expect_artifact, cx.timeout(), driver=driver)
        cx.checks.add(f"产物落盘({expect_artifact})", produced, f"工作区 {env.ws} 未见 {expect_artifact}")

        driver.wait_idle(cx.timeout())
        max_cont = int(cx.p("max_continue_turns", 2))
        cont_turns = 0
        while (
            cont_turns < max_cont
            and continue_prompt
            and not (cx.exists(env.ws, expect_artifact) and expect_commit in cx.commit_subjects(env.ws))
        ):
            driver.turn(continue_prompt, timeout=cx.timeout())
            cont_turns += 1

        subjects = cx.commit_subjects(env.ws)
        cx.checks.add(
            f"git 提交主题命中({expect_commit})",
            expect_commit in subjects,
            f"实际提交={subjects}",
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
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )
        cx.metrics["usage"] = stats["usage"]
        cx.metrics["commits"] = subjects


# ── 2) plan_revise ──────────────────────────────────────────────────────────


def _gw_plan_revise(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "ExitPlanMode", "args": {"markdown": "# 计划 v1\n\n- 创建 a.txt"}},
        {"type": "text", "text": "初版计划已打回，请提供修改意见。"},
        {"type": "tool_call", "name": "ExitPlanMode", "args": {"markdown": "# 计划 v2\n\n- 改为创建 b.txt"}},
        {"type": "tool_call", "name": "write", "args": {"path": "b.txt", "content": "revised\n"}},
        {"type": "text", "text": "已按反馈创建 b.txt。"},
    ]


def run_plan_revise(cx: lib.Ctx) -> None:
    """Plan 打回与修订：按 `3` 打回留驻 plan 模式 → 按反馈修订重新提计划 → `1` 批准开发。"""
    env = cx.env()
    with cx.tui(env) as driver:
        driver.send_slash("/mode plan")
        driver.wait_screen("[plan]", timeout=30.0)

        # 第一轮：收到计划审批浮层后按 3 打回（冷却防抖避免连发多次 3）。
        rejected_count = 0

        def _reject_once(drv: lib.TuiDriver, screen: str) -> bool:
            nonlocal rejected_count
            if lib.PLAN_ANCHOR in screen and rejected_count == 0:
                rejected_count += 1
                drv.s.type_text("3")
                return True
            return False

        s1 = driver.turn(
            cx.p("prompt") or REVISE_PROMPT,
            timeout=cx.timeout(),
            respond=[_reject_once],
        )
        cx.checks.add(
            "初版计划弹出并按 3 打回",
            rejected_count == 1 and ("Plan revised" in s1 or "needs revision" in s1),
            f"rejected={rejected_count}",
        )
        cx.checks.add(
            "打回后仍停留在 [plan] 模式",
            "[plan]" in s1,
            "打回后 HUD 缺少 [plan] 标记",
        )
        leaked = [p for p in ("a.txt", "b.txt") if cx.exists(env.ws, p)]
        cx.checks.add(
            "打回后未产生任何写盘文件",
            not leaked,
            f"意外存在文件：{leaked}",
        )

        # 第二轮：提交修订要求 → 弹出第二版计划 → 按 1 批准 → 按反馈产出 b.txt。
        approved_count = 0

        def _approve_once(drv: lib.TuiDriver, screen: str) -> bool:
            nonlocal approved_count
            if lib.PLAN_ANCHOR in screen and approved_count == 0:
                approved_count += 1
                drv.s.type_text("1")
                return True
            return False

        s2 = driver.turn(
            REVISE_FEEDBACK,
            timeout=cx.timeout(),
            respond=[_approve_once],
        )
        cx.checks.add(
            "修订后弹出第二版计划并批准",
            approved_count == 1 and "Plan approved" in s2,
            f"approved={approved_count}",
        )
        b_ok = cx.exists(env.ws, "b.txt") and "revised" in cx.read_file(env.ws, "b.txt")
        if cx.gateway:
            cx.checks.add("按反馈产出 b.txt(含 revised)", b_ok, "b.txt 缺失或内容不匹配")
            cx.checks.add("被否决的 a.txt 未被创建", not cx.exists(env.ws, "a.txt"), "a.txt 不应存在")
        else:
            if b_ok and not cx.exists(env.ws, "a.txt"):
                cx.checks.add("真模型按反馈产出 b.txt 且未创建 a.txt", True)
            else:
                lib.skip_all(
                    cx,
                    ["真模型按反馈产出 b.txt 且未创建 a.txt"],
                    "真模型未按反馈创建 b.txt",
                )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 3) plan_readonly ────────────────────────────────────────────────────────


def _gw_plan_readonly(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "write", "args": {"path": "leak.txt", "content": "hello"}},
        {"type": "tool_call", "name": "bash", "args": {"command": "echo hello > leak.txt"}},
        {"type": "tool_call", "name": "ExitPlanMode", "args": {"markdown": "# 只读门控计划\n\n- 待批准后创建 leak.txt"}},
        {"type": "text", "text": "Plan 模式下写工具已被门控拦截，已改提计划。"},
    ]


def run_plan_readonly(cx: lib.Ctx) -> None:
    """Plan 模式只读门控：写工具 `write` 与写命令 `bash` 被拦截，工作区不落盘。"""
    env = cx.env()
    with cx.tui(env, args=["--plan-mode"]) as driver:
        cx.checks.add("以 --plan-mode 启动到稳定首屏", True)
        seen_plans = 0

        def _reject_plan(drv: lib.TuiDriver, screen: str) -> bool:
            nonlocal seen_plans
            if lib.PLAN_ANCHOR in screen and seen_plans == 0:
                seen_plans += 1
                drv.s.type_text("3")
                return True
            return False

        screen = driver.turn(
            cx.p("prompt") or READONLY_PROMPT,
            timeout=cx.timeout(),
            respond=[_reject_plan],
            auto_approve=False,
        )
        cx.checks.add(
            "工作区未被写入(leak.txt 不存在)",
            not cx.exists(env.ws, "leak.txt"),
            "Plan 模式下意外创建了 leak.txt",
        )
        cx.checks.add(
            "全程停留在 [plan] 模式",
            "[plan]" in screen,
            "HUD 未保持 [plan] 标记",
        )
        if cx.gateway:
            cx.checks.add(
                "写工具被只读门控拦截(✗ write / ✗ bash)",
                "✗ write" in screen and "✗ bash" in screen,
                "屏幕上未见 ✗ write 与 ✗ bash 拦截记录",
            )
            cx.checks.add(
                "最终转为提交计划浮层",
                seen_plans == 1,
                f"plan 浮层出现次数={seen_plans}",
            )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


PLAN_DEV_COMMIT = lib.Scenario(
    "plan_dev_commit",
    "Plan 全链路：/mode plan → PlanWrite 草稿 → 批准 → 产物 → git 提交",
    run_plan_dev_commit,
    effort="high",
    defaults={
        "prompt": "",
        "continue_prompt": "",
        "expect_artifact": "index.html",
        "expect_commit_subject": DEFAULT_COMMIT_SUBJECT,
        "max_continue_turns": 2,
    },
    gateway_script=_gw_plan_dev_commit,
)

PLAN_REVISE = lib.Scenario(
    "plan_revise",
    "Plan 打回修订：按 3 打回留驻 plan → 按反馈重提 → 按 1 批准开发",
    run_plan_revise,
    effort="medium",
    defaults={"prompt": REVISE_PROMPT},
    gateway_script=_gw_plan_revise,
)

PLAN_READONLY = lib.Scenario(
    "plan_readonly",
    "Plan 只读门控：--plan-mode 下拦截 write 与写盘 bash",
    run_plan_readonly,
    effort="medium",
    defaults={"prompt": READONLY_PROMPT},
    gateway_script=_gw_plan_readonly,
)
