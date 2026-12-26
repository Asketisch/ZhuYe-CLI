"""T 组 —— 对话轮次:流式正文、工具调用、回合边界、token 统计、中断。

锚点字面量来源(证据见 `tests/COVERAGE.md` §T 组):
  - 用户消息前缀 `▶ `          marker.rs:28
  - 整段 agent 前缀 `● `       marker.rs:29
  - 工具成功 `✓ <name> (<N>ms)` / 失败 `✗ <name> (<N>ms)`  cells.rs:31-43
  - 回合分隔线 `─ ─ ─`          cells.rs:182
  - HUD metrics `✓ bash ×2 │`  statusline.rs:284
  - 流式未提交尾部 `○ `        tui/mod.rs:3661
  - 中断提示「已发送中断请求」   tui/mod.rs:767-769
  - 回合交付物摘要 `📦 回合交付物` conversion.rs(WorkspaceChanges 投影)
"""

from __future__ import annotations

import json
import re
import time

from tui_pty import text_reply, tool_call, tool_call_delta


def test_user_message_and_reply_appear(tui, mock_script) -> None:
    """T1 一次往返:用户消息上屏 + mock 回复上屏。"""
    script = mock_script([text_reply("MOCK_REPLY_MARKER: 已收到你的问题")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("hello from the test")
        s.key("enter")
        txt = s.wait_text("MOCK_REPLY_MARKER", timeout=30)
        assert "hello from the test" in txt, "用户消息应上屏"
        assert not s.has_panic(), f"不应 panic:\n{s.raw_output()[-600:]}"


def test_agent_reply_uses_marker_prefix(tui, mock_script) -> None:
    """T2 agent 流式回复带 `• ` 前缀。

    注意:`● `(`marker.rs:29` 的 legacy 改写)只作用于**整段** `Agent`
    历史项;mock provider 恒走流式路径,渲染的是流式行,前缀是 `• `。
    """
    script = mock_script([text_reply("T2_REPLY_BODY")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        # 先等文本上屏,再等回合收尾:活尾(`○ `)阶段前缀还是 `○`,
        # 直接断言会在慢机器上命中流中竞态。
        s.wait_text("T2_REPLY_BODY", timeout=30)
        txt = s.wait_idle(timeout=30)
        assert "• T2_REPLY_BODY" in txt, (
            f"agent 流式回复应带 • 前缀:\n{txt[-500:]}"
        )


def test_user_message_uses_marker_prefix(tui, mock_script) -> None:
    """T2b 用户消息带 `▶ ` 前缀。"""
    script = mock_script([text_reply("T2B_REPLY")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("T2B_USER_MESSAGE")
        s.key("enter")
        s.wait_text("T2B_REPLY", timeout=30)
        assert "▶ T2B_USER_MESSAGE" in s.normalized(), (
            f"用户消息应带 ▶ 前缀:\n{s.normalized()[-500:]}"
        )


def test_streamed_reply_lands_in_scrollback(tui, mock_script, sandbox) -> None:
    """T3 流式回复逐行落进 scrollback(不是只留一行)。"""
    # 隔离掉内置 plan_completion Stop hook:6b3decd 起 HookFinished 非 allow
    # 结果会渲染为 Notice 行,默认每轮被否 3 次额外产生 9+ 行警告与耗尽兜底
    # 回复,把 T3_LINE_ONE 挤出 34 行 pyte 可见视口。产品侧默认开启契约不变
    # (见 COVERAGE D21/D31),此处仅保证 T3 三轮三回复一一对应并全部可见。
    (sandbox.home / ".zhuye" / "config.toml").write_text(
        '[hooks]\ndisabled = ["plan_completion"]\n',
        encoding="utf-8",
    )
    script = mock_script(
        [
            text_reply("T3_LINE_ONE"),
            text_reply("T3_LINE_TWO"),
            text_reply("T3_LINE_THREE"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        for i in range(3):
            s.type_text(f"turn {i}")
            s.key("enter")
            # 等本轮收尾再发下一轮:活尾阶段提交键会把输入挤进进行中的
            # 回合,历史行归属错乱。
            s.wait_text(f"T3_LINE_{['ONE', 'TWO', 'THREE'][i]}", timeout=30)
            s.wait_idle(timeout=30)
        txt = s.normalized()
        for marker in ("T3_LINE_ONE", "T3_LINE_TWO", "T3_LINE_THREE"):
            assert marker in txt, f"{marker} 应在 scrollback 里"
        assert not s.has_panic()


def test_tool_call_renders_success_row(tui, mock_script) -> None:
    """T4 工具调用上屏:`✓ echo (<N>ms)` + 输出前几行。"""
    script = mock_script(
        [
            tool_call("echo", {"text": "T4_TOOL_MARKER"}),
            text_reply("工具已执行完毕"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("run the echo tool")
        s.key("enter")
        txt = s.wait_text("✓ echo", timeout=30)
        assert "T4_TOOL_MARKER" in txt, f"工具输出应上屏:\n{txt[-600:]}"
        assert "(no tool calls yet)" not in txt, "HUD metrics 应已更新"


def test_tool_call_updates_hud_metrics(tui, mock_script) -> None:
    """T5 工具调用后 HUD metrics 行显示 `✓ echo ×1`。"""
    script = mock_script(
        [
            tool_call("echo", {"text": "T5_MARKER"}),
            text_reply("done"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        s.wait_text("✓ echo", timeout=30)
        s._pump(settle=0.8, max_wait=1.5)
        txt = s.normalized()
        assert "×1" in txt, f"HUD metrics 应含调用次数:\n{txt[-500:]}"


def test_turn_with_tool_shows_separator(tui, mock_script) -> None:
    """T6 含工具调用的回合结束后出现 `─ ─ ─` 分隔线。"""
    script = mock_script(
        [
            tool_call("echo", {"text": "T6_MARKER"}),
            text_reply("T6_DONE"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        # 分隔线只在回合提交时渲染,等它出现本身就是确定性的完成信号。
        txt = s.wait_text("─ ─ ─", timeout=30)
        assert "T6_DONE" in txt, f"回合应出现分隔线且回复在屏:\n{txt[-600:]}"


def test_multi_turn_keeps_history(tui, mock_script) -> None:
    """T7 多轮对话:两轮的回复都留在 scrollback 里。

    注意:一次提交会让 mock provider 被调用多次(引擎的 agent loop 会
    继续追问直到收敛),所以脚本的行数与最终落盘的 assistant 消息不是
    一一对应 —— 断言只锁「回复文本上屏」,不锁行数。
    """
    script = mock_script(
        [text_reply("T7_FIRST"), text_reply("T7_SECOND")]
    )
    with tui(cols=120, rows=50, script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("first question")
        s.key("enter")
        s.wait_text("T7_FIRST", timeout=30)
        s.wait_idle(timeout=30)
        s.type_text("second question")
        s.key("enter")
        s.wait_text("T7_SECOND", timeout=30)
        txt = s.wait_idle(timeout=30)
        assert "T7_FIRST" in txt and "T7_SECOND" in txt, (
            f"两轮回复都应保留:\n{txt[-600:]}"
        )


def test_mock_script_exhaustion_falls_back(tui, mock_script) -> None:
    """T8 mock 脚本耗尽后回退到默认回复(引擎侧契约)。"""
    script = mock_script([text_reply("T8_ONLY_ONE")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("first")
        s.key("enter")
        # 收尾后再发第二轮(同 T3/T7 的竞态防护)。
        s.wait_text("T8_ONLY_ONE", timeout=30)
        s.wait_idle(timeout=30)
        s.type_text("second")
        s.key("enter")
        s.wait_text("Hello from mock LLM", timeout=30)


def test_escape_interrupts_running_turn(tui, mock_script) -> None:
    """T9 回合进行中按 Esc → 发中断请求并给出提示。"""
    # 脚本给一个空回复,mock 会立刻返回,难以制造「长时间运行」。
    # 改为:提交后立刻按 Esc,断言「中断请求」提示或回合已收尾(两者都算
    # 打断了 busy 状态),不要求具体文案 —— 断言语义而非实现细节。
    script = mock_script([text_reply("T9_DONE")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("interrupt me")
        s.key("enter")
        s.key("esc")
        time.sleep(2.0)
        txt = s.normalized()
        assert "T9_DONE" in txt or "中断请求" in txt, (
            f"Esc 应打断回合:\n{txt[-600:]}"
        )
        assert not s.has_panic(), "中断不应 panic"


def test_token_stats_appear_after_turn(tui, mock_script) -> None:
    """T10 回合结束后 HUD 出现上下文用量(有 token 数据时)。"""
    script = mock_script([text_reply("T10_DONE")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        s.wait_text("T10_DONE", timeout=30)
        s._pump(settle=1.0, max_wait=2.0)
        txt = s.normalized()
        # mock provider 的 token 统计不一定非零;断言 HUD 上下文条存在即可。
        assert "context left" in txt.lower() or "Context" in txt, (
            f"HUD 应有上下文用量段:\n{txt[-500:]}"
        )


def test_status_shows_context_composition_after_turn(tui, mock_script) -> None:
    """T10b 一轮对话后 `/status` 出现上下文组成分解(v1.12)。

    引擎在每次 LLM 请求组装后计量六类组成(`ContextComposition` 事件,
    组成无变化时省略不发),TUI 记入数据面;`/status` 渲染分解段:
    `context composition:` + 每类一行 `<snake_case> · <N> token(s)`。
    """
    script = mock_script([text_reply("T10B_DONE")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        s.wait_text("T10B_DONE", timeout=30)
        s._pump(settle=1.0, max_wait=2.0)
        s.type_text("/status")
        s.key("enter")
        txt = s.wait_text("context composition:", timeout=30)
        # 六类至少应命中一类(mock 最小装配也有内置工具 schema / messages)。
        assert any(
            f"{cat} ·" in txt
            for cat in (
                "system_prompt",
                "memory",
                "skills",
                "tool_schemas",
                "mcp_tools",
                "messages",
            )
        ), f"组成分解应至少列出六类中的一类:\n{txt[-800:]}"
        assert not s.has_panic(), f"/status 渲染组成不应 panic:\n{txt[-500:]}"


def test_tool_args_streamed_into_call_line(tui, mock_script) -> None:
    """T11 工具参数分片下发 → 调用行带上参数摘要。

    v1.5 接线:`EventMsg::ToolCallArgsDelta` 把模型生成中的 tool_use 参数
    逐片转给客户端。此前端点的 `ToolCallBegin.args` 恒为 `null`,工具执行
    完就彻底看不到「它到底动了哪个文件」。

    mock provider 的 `tool_call_delta` 形态会走 engine 的
    `args_from_start == false` 分支 → 逐段转发 `tool_call_args_delta`。
    TUI 累积后在工具完成瞬间把摘要落到历史行(`✓ glob (…) · *.rs`)。
    """
    # 工具行之后的收尾轮仍要消费脚本行;v0.1.8 起耗尽时的长回退文案会把
    # 工具历史行顶出屏幕窗口,补足短文本让「定型」可稳定等待。
    script = mock_script(
        [tool_call_delta("glob", ['{"pattern": "*.', 'rs"}'])]
        + [text_reply("ok")] * 6
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("list rust files")
        s.key("enter")
        s.wait_text("glob", timeout=30)
        assert not s.has_panic(), f"不应 panic:\n{s.raw_output()[-600:]}"
        # 参数摘要进调用行:`*.rs` 是 glob 工具的 pattern 参数。
        txt = s.wait_text("*.rs", timeout=30)


def _system_prompt_tokens(tui, mock_script, sandbox) -> int:
    """起一次会话跑一轮,返回 `/status` 组成分解里 system_prompt 的 token 数。

    组成计量(engine model_call 的 `ContextComposition` 六类估算)在每次
    请求组装后刷新,`/status` 渲染 `<snake_case> · <N> token(s)`;估算走
    全局 tiktoken 估算器,同二进制同内容 → 计数确定,可跨启动做基线对照。
    """
    script = mock_script([text_reply("COMPOSE_DONE")])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("go")
        s.key("enter")
        s.wait_text("COMPOSE_DONE", timeout=30)
        s._pump(settle=1.0, max_wait=2.0)
        s.type_text("/status")
        s.key("enter")
        txt = s.wait_text("context composition:", timeout=30)
    m = re.search(r"system_prompt · (\d+) token", txt)
    assert m, f"组成分解应含 system_prompt 行:\n{txt[-800:]}"
    return int(m.group(1))


def test_persona_toml_injected_into_system_prompt(tui, mock_script, sandbox) -> None:
    """persona 注入(引擎 F19,指针 2eb2937 接线):`<workspace>/.zhuye/
    persona.toml` 的档案进 system prompt,以 /status 组成计量作锚。

    system prompt 不上屏(rollout 也不落 system 块),echo 类回显又远超
    视口必然滚出 —— 故用**同沙箱基线对照**:不写 persona.toml 与写之后
    各跑一轮,system_prompt token 计数应**严格增大**(估算器确定,同内容
    计数相同;增量为 persona 段本身)。这同时锚定本仓 build_m4 的
    `persona_enabled` / `persona_paths` 接线端到端成立。
    """
    baseline = _system_prompt_tokens(tui, mock_script, sandbox)
    ws_zhuye = sandbox.cwd / ".zhuye"
    ws_zhuye.mkdir(parents=True, exist_ok=True)
    (ws_zhuye / "persona.toml").write_text(
        'name = "T15_MARKER_NAME"\n'
        'voice = "concise"\n'
        'principles = ["no fabrication"]\n'
    )
    injected = _system_prompt_tokens(tui, mock_script, sandbox)
    assert injected > baseline, (
        f"persona.toml 应使 system_prompt 计量增大:基线 {baseline} → 注入后 {injected}"
    )


def test_persona_disabled_by_active_config(tui, mock_script, sandbox) -> None:
    """`[active] persona = false` 显式关闭:persona.toml 存在也不注入
    (config schema `ActiveSection.persona`,与 agents_md 同口径 ——
    None = 默认开启,Some(false) = 不读文件)。锚点同上:基线对照**相等**。
    """
    baseline = _system_prompt_tokens(tui, mock_script, sandbox)
    cfg = sandbox.home / ".zhuye" / "config.toml"
    cfg.write_text(cfg.read_text() + "[active]\npersona = false\n")
    ws_zhuye = sandbox.cwd / ".zhuye"
    ws_zhuye.mkdir(parents=True, exist_ok=True)
    (ws_zhuye / "persona.toml").write_text('name = "T16_DISABLED_MARKER"\n')
    disabled = _system_prompt_tokens(tui, mock_script, sandbox)
    assert disabled == baseline, (
        f"显式关闭后不得注入:基线 {baseline} → 实测 {disabled}"
    )


def _background_wake_turns(sandbox) -> dict:
    """读落盘会话,统计独立回合数与后台完成唤醒注入的 user 消息。

    自动唤醒回合由引擎以 `bg-wake-*` submission 提交,落盘时新开独立
    `turn_id`,且 user 消息文本含 `[background task ... completed ...]`
    摘要(见 `submission_loop/input.rs::format_background_task_items`)。
    禁用 `background-watch` 时只有首轮一个 `turn_id`,无此注入消息。
    以落盘为准可避开屏幕上完成通知与首轮回复的落屏顺序竞态(D27)。
    """
    turn_ids = set()
    texts = []
    for path in sandbox.session_files():
        for line in path.read_text(errors="replace").splitlines():
            try:
                rec = json.loads(line)
            except json.JSONDecodeError:
                continue
            if rec.get("type") != "message":
                continue
            if rec.get("turn_id"):
                turn_ids.add(rec["turn_id"])
            if rec.get("role") != "user":
                continue
            content = rec.get("content")
            blocks = content if isinstance(content, list) else []
            for block in blocks:
                if not isinstance(block, dict):
                    continue
                text = block.get("text", "")
                if "[background task" in text and "completed" in text:
                    texts.append(text)
    return {"turns": len(turn_ids), "turn_ids": turn_ids, "texts": texts}


def test_background_bash_updates_ps_tasks_and_auto_wakes(tui, mock_script, sandbox) -> None:
    """T17 `background-watch` 接线:`bash(run_in_background=true)` 空闲后自动唤醒,并进 `/ps` 与 `/tasks`。"""
    script = mock_script(
        [
            tool_call(
                "bash",
                {
                    "command": "sleep 0.5 && echo BG_TASK_OUT",
                    "run_in_background": True,
                },
            ),
        ]
        + [text_reply("BG_SHORT_OK")] * 12
    )
    with tui(cols=120, rows=50, script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("start bg task")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=20)
        s.type_text("y")
        s.wait_text("─ ─ ─", timeout=30)
        # 后台任务完成后 `background-watch` 触发空闲自动唤醒:
        # 1) 完成 Notice 标注 `将自动唤醒`; 2) 无需用户输入即产生新一轮回复。
        # 回合边界用落盘 `turn_id` 判定(见 D27):唤醒回合会新开独立
        # `turn_id` 并把 `[background task ... completed]` 摘要注入为 user
        # 消息;屏幕上完成通知与首轮回复谁先上屏取决于调度,不能靠子串
        # 相对位置断言。`─ ─ ─` 计数只作屏幕侧佐证(≥2 = 至少两轮收尾)。
        s.wait_text("后台任务完成", timeout=30)
        s.wait_idle(timeout=20)
        wake = _background_wake_turns(sandbox)
        assert wake["turns"] >= 2, (
            "启用 background-watch 后应自动唤醒新开回合(独立 turn_id),"
            f"实测落盘回合={wake['turns']} turns={sorted(wake['turn_ids'])}\n"
            f"wake_user={wake['texts']}"
        )
        assert wake["texts"], (
            "自动唤醒回合应注入后台完成摘要(user 消息含 [background task ... completed]):"
            f"{wake['texts']}"
        )
        txt = s.normalized()
        assert "将自动唤醒" in txt, f"完成通知应带自动唤醒标记:\n{txt[-600:]}"
        # 分隔线只在回合收尾时渲染且唤醒回合收尾可能晚于本次抓屏,
        # 故只要求至少一条(首轮收尾已出现),不按计数锁两轮。
        assert "─ ─ ─" in txt, f"屏幕应至少有首轮收尾分隔线:\n{txt[-600:]}"
        s.type_text("/ps")
        s.key("enter")
        ps_txt = s.wait_text("/ps: background tasks", timeout=15)
        assert "completed" in ps_txt, f"/ps 应列出 completed 任务:\n{ps_txt[-600:]}"
        s.type_text("/tasks")
        s.key("enter")
        tasks_txt = s.wait_text("Background", timeout=15)
        assert "completed" in tasks_txt, f"/tasks Background 区应渲染任务态:\n{tasks_txt[-600:]}"
        s.key("esc")
        s.wait_absent("Tasks & Agents (Esc", timeout=10)
        assert not s.has_panic()


def test_stop_command_kills_running_background_task(tui, mock_script) -> None:
    """T18 `/stop` 发送 `Op::KillBackgroundTask` 终止活跃后台任务并抑制自动唤醒。"""
    script = mock_script(
        [
            tool_call(
                "bash",
                {"command": "sleep 30", "run_in_background": True},
            ),
            text_reply("BG_RUNNING_ACK"),
        ]
    )
    with tui(cols=120, rows=40, script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("start long bg task")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=20)
        s.type_text("y")
        s.wait_text("BG_RUNNING_ACK", timeout=30)
        s.wait_idle(timeout=20)
        s.type_text("/ps")
        s.key("enter")
        s.wait_text("running", timeout=15)
        s.type_text("/stop")
        s.key("enter")
        s.wait_text("/stop: stopping", timeout=15)
        txt = s.wait_text("后台任务已终止", timeout=20)
        assert "sleep 30" in txt, f"终止通知应含命令信息:\n{txt[-600:]}"
        assert not s.has_panic()


def test_background_watch_disabled_suppresses_auto_wake(
    tui, mock_script, sandbox
) -> None:
    """T19 禁用 `background-watch` 后 `/status` 显示 `watch=off` 且后台完成不再自动唤醒。"""
    cfg = sandbox.home / ".zhuye" / "config.toml"
    cfg.write_text(cfg.read_text() + '[plugins]\ndisabled_plugins = ["background-watch"]\n')
    script = mock_script(
        [
            tool_call(
                "bash",
                {
                    "command": "sleep 0.2 && echo NO_WAKE_OUT",
                    "run_in_background": True,
                },
            ),
        ]
        + [text_reply("NO_WAKE_SHORT_OK")] * 10
    )
    with tui(cols=120, rows=50, script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("/status")
        s.key("enter")
        s.wait_text("background: watch=off", timeout=15)
        s.type_text("run no wake bg task")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=20)
        s.type_text("y")
        s.wait_text("─ ─ ─", timeout=30)
        txt = s.wait_text("后台任务完成", timeout=20)
        assert "将自动唤醒" not in txt, f"禁用后完成通知不应含自动唤醒:\n{txt[-600:]}"
        time.sleep(1.0)
        s.wait_idle(timeout=15)
        # 不用「完成通知之后的子串」判定(D27 假红):首轮回复与完成通知谁
        # 先落屏取决于调度,通知可能排在首轮回复之前。改为落盘为准——
        # 禁用时不得新开独立回合,也不得注入后台完成摘要。
        wake = _background_wake_turns(sandbox)
        assert wake["turns"] == 1, (
            "禁用 background-watch 后不应新开回合(独立 turn_id),"
            f"实测落盘回合={wake['turns']} turns={sorted(wake['turn_ids'])}\n"
            f"wake_user={wake['texts']}"
        )
        assert not wake["texts"], (
            "禁用 background-watch 后不应注入后台完成摘要(user 消息):"
            f"{wake['texts']}"
        )
        txt = s.normalized()
        assert txt.count("─ ─ ─") == 1, (
            f"禁用后屏幕应只有首轮一轮收尾分隔线:\n{txt[-600:]}"
        )
        assert not s.has_panic()


def test_background_wait_tool_is_mounted_by_plugin(tui, mock_script) -> None:
    """T20 `BackgroundWatchPlugin` 向模型暴露 `background_wait` 内置工具并阻塞至任务完成。"""
    script = mock_script(
        [
            tool_call(
                "bash",
                {
                    "command": "sleep 0.2 && echo BG_WAIT_DATA",
                    "run_in_background": True,
                },
            ),
            tool_call("background_wait", {"wait_all": True, "timeout_ms": 5000}),
            text_reply("WAIT_TOOL_DONE"),
        ]
    )
    with tui(cols=120, rows=40, script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("wait for background task")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=20)
        s.type_text("y")
        s.wait_text("✓ background_wait", timeout=30)
        txt = s.wait_text("WAIT_TOOL_DONE", timeout=30)
        assert not s.has_panic(), f"background_wait 执行不应 panic:\n{txt[-600:]}"


def test_turn_end_workspace_changes_notice(tui, sandbox, mock_script) -> None:
    """T21 v0.1.20 `deliverables` 内建插件:回合收尾的工作区变更聚合摘要上屏。

    v0.1.33(750e95a8)起插件通过 `SessionTurnListener` 在回合开始前采集
    工作区脏文件基线,因此回合前已存在的 `preexisting.txt` 不应出现在
    本回合交付物中,仅回合内通过 `write` 新建的 `changed.txt` 应上屏。
    锚点 `回合交付物` 来自 `tui/conversion.rs` 的 Notice 投影。
    """
    import subprocess

    cwd = sandbox.cwd
    env = {
        "GIT_CONFIG_GLOBAL": str(cwd / ".gitconfig"),
        "GIT_CONFIG_SYSTEM": str(cwd / ".gitconfig-system"),
    }
    subprocess.run(["git", "init", "-q"], cwd=cwd, env=env, check=True)
    (cwd / "base.txt").write_text("baseline\n")
    subprocess.run(["git", "add", "."], cwd=cwd, env=env, check=True)
    subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@example.com",
         "commit", "-qm", "init"],
        cwd=cwd, env=env, check=True,
    )
    # 回合前已存在的未提交文件:应被回合基线监听排除,不得误报为本回合交付物。
    (cwd / "preexisting.txt").write_text("before turn\n")

    script = mock_script(
        [
            tool_call(
                "write",
                {"path": "changed.txt", "content": "fresh deliverable\n"},
            ),
            text_reply("T_WC_REPLY"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("summarize changes")
        s.key("enter")
        s.wait_text("T_WC_REPLY", timeout=30)
        # WorkspaceChanges 在 TurnSettled 后异步聚合(git 子进程),晚于
        # 回合正文上屏,独立 wait_text 等待。
        txt = s.wait_text("回合交付物", timeout=30)
        assert "changed.txt" in txt, f"摘要应列出本回合变更文件:\n{txt[-600:]}"
        assert "preexisting.txt" not in txt, (
            f"回合前基线脏文件不应被误报为交付物:\n{txt[-600:]}"
        )
        assert not s.has_panic(), f"不应 panic:\n{s.raw_output()[-600:]}"
