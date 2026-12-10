"""sc_orchestration.py —— 目标模式、定时循环与子代理血缘编排场景。

覆盖：
- `goal_lifecycle`：`/goal <目标> --verify "<cmd>"` 进入目标模式 → `/goal` 查询
  状态快照 → 执行任务触发真实 HTTP Goal 校验器并落盘 `goal.turn.verified` →
  `/goal clear` 清空退出；
- `loop_schedule`：`/loop <N> /status` 定时循环触发 ≥2 轮 → `/loop stop` 停止后
  出现原配置回执且不再继续触发；
- `subagent_lineage`：主会话调用 `call_explorer` 派发子代理 → 审批放行并回流
  结果 → 隔离 `sessions/` 产生带 `parent_session_id` 的独立子会话 JSONL 与父
  `fork` 血缘记录 → `/tasks` 面板打开验证分区后 Esc 关闭；
- `coordinator_scratchpad`：`[coordinator] enabled = true` 注入 WriteNote /
  ReadNotes 工具 → 写读闭环；TUI 进程退出后会在 `/tmp/zhuye-<pid>` 留下孤儿
  便笺目录（引擎只建不删），由 `cli_e2e.sh` 收尾的清扫钩子兜底
  （见 tests/lib.sh「coordinator scratchpad 清扫」）。
"""

from __future__ import annotations

import json
import time
from pathlib import Path

import cli_e2e_lib as lib
from tui_gateway import is_goal_verifier_request, make_aux_intercept

GOAL_FILE = "goal_done.txt"
SUBAGENT_CHILD_MARKER = "E2E_SUBAGENT_CHILD_OK"
SUBAGENT_PARENT_MARKER = "E2E_SUBAGENT_PARENT_DONE"
COORD_NOTE_MARKER = "E2E_COORD_NOTE_OK"


# ── 1) goal_lifecycle ───────────────────────────────────────────────────────


def _gw_goal_lifecycle(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "write", "args": {"path": GOAL_FILE, "content": "GOAL_OK\n"}},
        {"type": "text", "text": f"已创建 {GOAL_FILE}，目标条件就绪。"},
    ]


def run_goal_lifecycle(cx: lib.Ctx) -> None:
    """`/goal` 进入 → 状态查询 → 回合自校验闭环 → `/goal clear` 退出。"""
    env = cx.env(
        intercept_override=make_aux_intercept(
            goal_verdict={"verdict": "met", "evidence": [f"{GOAL_FILE} 已落盘且校验命令通过"]}
        )
    )
    goal_obj = cx.p("goal") or f"在工作区创建 {GOAL_FILE}"
    with cx.tui(env) as driver:
        # 注意：parse_goal_command 不剥离引号，--verify 后直接写裸命令。
        driver.send_slash(f"/goal {goal_obj} --verify test -f {GOAL_FILE}")
        try:
            driver.wait_screen("Goal mode entered", timeout=20.0)
            cx.checks.add("/goal 进入目标模式", True)
        except lib.WaitTimeout as e:
            cx.checks.add("/goal 进入目标模式", False, str(e))
            return

        driver.send_slash("/goal")
        try:
            driver.wait_screen("目标模式", timeout=15.0)
            cx.checks.add("/goal 查询目标状态快照", True)
        except lib.WaitTimeout as e:
            cx.checks.add("/goal 查询目标状态快照", False, str(e))

        driver.turn(
            f"请用 write 工具创建文件 {GOAL_FILE}（内容 GOAL_OK），完成后简短回复。",
            timeout=cx.timeout(),
        )
        file_ok = cx.exists(env.ws, GOAL_FILE)
        records = env.span_events("goal.turn.verified")
        if cx.gateway:
            verifier_reqs = [r for r in env.gateway.requests if is_goal_verifier_request(r)]
            cx.checks.add(f"目标产物落盘({GOAL_FILE})", file_ok, f"未见 {GOAL_FILE}")
            cx.checks.add(
                "回合末调用真实 HTTP Goal 校验器",
                len(verifier_reqs) >= 1,
                f"verifier_reqs={len(verifier_reqs)}",
            )
            ctx = (records[-1].get("context") or {}) if records else {}
            cx.checks.add(
                "遥测记录 goal.turn.verified 且状态 complete",
                bool(records) and ctx.get("status") == "complete",
                f"records={len(records)}, ctx={ctx}",
            )
        else:
            cx.checks.add("目标模式下对话回合收尾", True)
            if records:
                cx.checks.add("真模型目标自校验事件落盘", True)
            else:
                cx.checks.skip("真模型目标自校验事件落盘", "未生成 goal.turn.verified 日志")

        driver.send_slash("/goal clear")
        try:
            driver.wait_screen("Goal mode cleared", timeout=15.0)
            cx.checks.add("/goal clear 退出目标模式", True)
        except lib.WaitTimeout as e:
            cx.checks.add("/goal clear 退出目标模式", False, str(e))

        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 2) loop_schedule ────────────────────────────────────────────────────────


def _gw_loop_schedule(_params: dict) -> list[dict]:
    return [
        {"type": "repeat", "reply": {"type": "text", "text": "LOOPFIRE"}},
    ]


def run_loop_schedule(cx: lib.Ctx) -> None:
    """`/loop <secs> /status` 多次触发后 `/loop stop` 停表。"""
    interval = int(cx.p("interval_secs", 3))
    env = cx.env()
    with cx.tui(env) as driver:
        driver.send_slash(f"/loop {interval} /status")
        try:
            driver.wait_screen(f"every {interval}s", timeout=20.0)
            cx.checks.add(f"/loop {interval} /status 启动", True)
        except lib.WaitTimeout as e:
            cx.checks.add(f"/loop {interval} /status 启动", False, str(e))
            return

        # 网关轨由 repeat 回复 LOOPFIRE；真模型轨统计屏幕 `▶ /status` 出现次数。
        deadline = time.monotonic() + 35.0
        fired = 0
        while time.monotonic() < deadline:
            if cx.gateway:
                fired = driver.s.raw_output().count("LOOPFIRE")
            else:
                fired = driver.s.screen_text().count("▶ /status")
            if fired >= 2:
                break
            driver.s._pump(settle=0.4, max_wait=0.8)

        if fired >= 2:
            cx.checks.add(f"/loop 定时触发 ≥2 次(实际 {fired})", True)
        elif not cx.gateway and fired >= 1:
            cx.checks.add(f"/loop 定时触发 ≥1 次(实际 {fired})", True)
        else:
            cx.checks.add(f"/loop 定时触发 ≥2 次", False, f"实际仅触发 {fired} 次")

        # 重试直到空闲窗口命中 /loop stop（规避 D10 busy 吞输入）。
        stopped = False
        for _ in range(4):
            driver.send_slash("/loop stop", settle=0.4)
            try:
                s_txt = driver.wait_screen("/loop: stopped", timeout=8.0)
                if f"was: /status every {interval}s" in s_txt:
                    stopped = True
                    break
            except lib.WaitTimeout:
                continue
        cx.checks.add("/loop stop 停表并回显原配置", stopped, "未在屏幕上看到 stopped 提示")

        before_freeze = driver.s.raw_output().count("LOOPFIRE") if cx.gateway else driver.s.screen_text().count("▶ /status")
        time.sleep(interval + 1.5)
        after_freeze = driver.s.raw_output().count("LOOPFIRE") if cx.gateway else driver.s.screen_text().count("▶ /status")
        cx.checks.add(
            "/loop stop 后不再继续触发",
            after_freeze <= before_freeze + 1,
            f"before={before_freeze}, after={after_freeze}",
        )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 3) subagent_lineage ─────────────────────────────────────────────────────


def _gw_subagent_lineage(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "call_explorer", "args": {"prompt": "检索工作区并汇报"}},
        {"type": "text", "text": SUBAGENT_CHILD_MARKER},
        {"type": "text", "text": SUBAGENT_PARENT_MARKER},
    ]


def run_subagent_lineage(cx: lib.Ctx) -> None:
    """`call_explorer` 派发子代理 → 独立子会话血缘落盘 → `/tasks` 面板验收。"""
    env = cx.env(setup=lambda ws: cx.write_file(ws, "README.md", "# Lineage Probe\n"))
    with cx.tui(env) as driver:
        screen = driver.turn(
            cx.p("prompt")
            or "请派发 explorer 子代理（调用 call_explorer 工具）检查工作区里的 README.md 并汇总结果。",
            timeout=cx.timeout(),
        )
        children = env.child_session_files()
        parents = env.parent_session_files()

        if not cx.gateway and not children:
            lib.skip_all(
                cx,
                [
                    "子代理结果回流父回合(✓ call_explorer)",
                    "子会话独立落盘并带 parent_session_id",
                    "父会话 rollout 回填 fork 血缘记录",
                ],
                "真模型未选择调用 call_explorer 子代理",
            )
        else:
            if cx.gateway:
                cx.checks.add(
                    "子代理结果回流父回合(✓ call_explorer)",
                    "✓ call_explorer" in screen and SUBAGENT_CHILD_MARKER in screen and SUBAGENT_PARENT_MARKER in screen,
                    "屏幕缺少 call_explorer 成功行或子/父回执标记",
                )
            else:
                cx.checks.add("子代理调用完成(✓ call_explorer)", "✓ call_explorer" in screen)

            cx.checks.add(
                "子会话独立落盘(len == 1)",
                len(children) == 1,
                f"实际子会话文件数={len(children)}",
            )
            if children and parents:
                child_meta = json.loads(Path(children[0]).read_text(encoding="utf-8").splitlines()[0])
                child_sid = child_meta.get("session_id")
                parent_sid = child_meta.get("parent_session_id")
                parent_meta = json.loads(Path(parents[-1]).read_text(encoding="utf-8").splitlines()[0])
                parent_records = [
                    json.loads(ln)
                    for ln in Path(parents[-1]).read_text(encoding="utf-8").splitlines()
                    if ln.strip()
                ]
                forks = [r for r in parent_records if r.get("type") == "fork"]
                cx.checks.add(
                    "子会话元数据含 parent_session_id 且继承父 workspace",
                    parent_sid == parent_meta.get("session_id")
                    and Path(child_meta.get("workspace") or "").resolve() == Path(env.ws).resolve(),
                    f"child_meta={child_meta}",
                )
                cx.checks.add(
                    "父 rollout 写入 fork 血缘记录(child_session_id 匹配)",
                    any(f.get("child_session_id") == child_sid for f in forks),
                    f"forks={forks}",
                )

        # 验证 /tasks 面板可打开与 Esc 关闭。
        driver.send_slash("/tasks")
        try:
            t_screen = driver.wait_screen("Tasks & Agents", timeout=15.0)
            cx.checks.add(
                "/tasks 面板打开且展示 Agents 分区",
                "Agents" in t_screen,
                "面板缺少 Agents 分区",
            )
            driver.s.key("esc")
        except lib.WaitTimeout as e:
            cx.checks.add("/tasks 面板打开且展示 Agents 分区", False, str(e))

        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


GOAL_LIFECYCLE = lib.Scenario(
    "goal_lifecycle",
    "目标模式闭环：/goal 进入 → 状态查询 → HTTP 校验器 → /goal clear",
    run_goal_lifecycle,
    effort="low",
    defaults={"goal": ""},
    gateway_script=_gw_goal_lifecycle,
)

LOOP_SCHEDULE = lib.Scenario(
    "loop_schedule",
    "定时循环：/loop <secs> /status 多次触发与 /loop stop 停表",
    run_loop_schedule,
    effort="low",
    defaults={"interval_secs": 3},
    gateway_script=_gw_loop_schedule,
)

SUBAGENT_LINEAGE = lib.Scenario(
    "subagent_lineage",
    "子代理血缘：call_explorer 独立子会话落盘、fork 回填与 /tasks 面板",
    run_subagent_lineage,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_subagent_lineage,
)


# ── 4) coordinator_scratchpad:协调器便笺注入 + 写读闭环 ───────────────────────


def _gw_coordinator_scratchpad(_params: dict) -> list[dict]:
    """网关轨脚本:先写便笺,再读回,最后收口(校验断言读 TUI 屏与工具落盘)。"""
    return [
        {"type": "tool_call", "name": "WriteNote", "args": {"name": "coord-plan", "body": f"{COORD_NOTE_MARKER} 协调阶段记录\n"}},
        {"type": "tool_call", "name": "ReadNotes", "args": {"name": "coord-plan"}},
        {"type": "text", "text": "协调器便笺写读完成。"},
    ]


def run_coordinator_scratchpad(cx: lib.Ctx) -> None:
    """`[coordinator] enabled = true` 注入 WriteNote / ReadNotes → 写读闭环。

    不派发 worker(避免 worktree 依赖与多进程时长);场景进程退出后引擎留下的
    `/tmp/zhuye-<pid>` 孤儿便笺由套件收尾的清扫钩子负责,此处只验工具面。
    """
    coord_toml = (
        "[coordinator]\n"
        "enabled = true\n\n"
        '[[subagents]]\n'
        'name = "Worker"\n'
        'role = "worker"\n'
        'system_prompt = "在隔离 worktree 内工作"\n'
        'allowed_tools = ["bash"]\n'
    )
    env = cx.env(extra_toml=coord_toml)
    with cx.tui(env) as driver:
        screen = driver.turn(
            cx.p("prompt")
            or "请先用 WriteNote 工具写一条名为 coord-plan 的便笺,再用 ReadNotes 读回它。",
            timeout=cx.timeout(),
        )
        if not cx.gateway and "WriteNote" not in screen:
            lib.skip_all(cx, ["协调器便笺写读闭环"], "真模型未按提示调用协调器工具")
            return
        cx.checks.add(
            "协调器模式注入 WriteNote / ReadNotes 且写读闭环",
            "✓ WriteNote" in screen and "✓ ReadNotes" in screen,
            f"屏面缺 WriteNote / ReadNotes 成功行:{screen[-400:]}",
        )
        cx.checks.add("便笺内容回流(协调阶段记录可见)", COORD_NOTE_MARKER in screen or "协调阶段记录" in screen)
        cx.checks.add("无 panic 痕迹", not driver.s.has_panic(),
                      driver.s.raw_output()[-800:] if driver.s.has_panic() else "")


COORDINATOR_SCRATCHPAD = lib.Scenario(
    "coordinator_scratchpad",
    "协调器:[coordinator] 注入 WriteNote/ReadNotes 并写读闭环(便笺孤儿由套件清扫)",
    run_coordinator_scratchpad,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_coordinator_scratchpad,
)
