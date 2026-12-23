"""W 组 —— 工作流与容错:审批链路、AskUser 面板、/loop 定时、恢复边界、坏输入、信号。

COVERAGE §8 曾把审批链路与 AskUser 面板登记为「离线难稳定触发」——
实证推翻:mock 脚本注入 `tool_call` 即可稳定触发(工具名全小写,如
`bash` / `ask_user` / `ask_user_question`),本组由此把这两块纳入离线覆盖。

锚点字面量来源(2026-10 实证,证据见 `tests/COVERAGE.md` §W 组):
  - 审批条 ` ⚠ APPROVAL NEEDED ` + `Tool: bash({…})` + `[Y]es / [N]o / [A]ll / [S]cope`
    (adapter.rs:889 approval_block;批准 → `✓ bash (Nms)`,拒绝 →
    `✗ bash (0ms)` + `Approval denied: denied by user`)
  - AskUserQuestion 面板 `❓ QUESTION 1/1 · <header> · 单选` + `[ ] <label> — <desc>`
    + `空格/数字勾选 · Enter 确认`;提交后 `✓ ask_user_question` + `selected":[0]`
  - ask_user 文本条 `❓ AGENT 等待你的回答` + `(回车=回答 · Esc=取消)`;
    回答后 `▶ (回答) <text>` + `✓ ask_user`
  - `/loop` 触发 `▶ /status` 重复上屏;`/loop stop` → `⚠ /loop: stopped (was: /status every Ns)`
  - `-c` 空目录 → `Error: no sessions found … nothing to resume`(非 0 退出)
  - `--resume` 短前缀 → `Error: invalid thread id '…': invalid length`(只认完整 UUID)
  - 非法 `ZHUYE_MODEL` → `Error: 未配置任何 provider …`(非 0 退出)
  - 坏 config.toml → **静默回落默认配置**,TUI 照常启动(锁定现状,见 §8 说明)
  - SIGTERM → 进程被信号终止(rc=-15),无 panic,会话文件已落盘
  - stdin 非 tty → `Error: Device not configured (os error 6)`,快速失败不挂死
"""

from __future__ import annotations

import json
import os
import signal
import subprocess
import time
from pathlib import Path

from tui_pty import ZHUYE_CLI_BIN, Sandbox, TuiSession, text_reply, tool_call


def _wait_exit(s: TuiSession, timeout: float = 25.0) -> int | None:
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and s.returncode() is None:
        time.sleep(0.2)
    return s.returncode()


# HUD busy 时 identity 行以 spinner 帧字符开头(statusline.rs:143-146)。
_SPINNER_CHARS = ("⠸", "⠹", "⠺", "⠼", "⠻", "⠶", "⠦", "⠧", "⠇", "⠏")


def _seed_session(sandbox: Sandbox, sid: str, msg: str) -> Path:
    """预置一条最小会话 JSONL(形态与引擎落盘一致)。

    `turn_id` 必须是**合法 UUID**:`RolloutRecord::Message.turn_id` 是
    `TurnId`(`#[serde(transparent)]` 包 Uuid),反序列化失败会让整行被
    跳过 —— 回放时只剩 SessionMeta,消息正文丢失(此前夹具写的是
    `"t1"`,只有「不崩」的断言时看不出来)。
    """
    base = sandbox.home / ".zhuye" / "sessions" / "2026" / "01" / "01"
    base.mkdir(parents=True, exist_ok=True)
    p = base / f"{sid}.jsonl"
    p.write_text(
        json.dumps({"type": "session_meta", "session_id": sid, "model": "mock/mock-1", "started_at": "2026-01-01T00:00:00Z"}) + "\n"
        + json.dumps({"type": "message", "turn_id": "11111111-2222-4333-8444-555555555555", "role": "user", "content": [{"type": "text", "text": msg}]}) + "\n"
    )
    return p


# ── 审批链路 ──────────────────────────────────────────────────────────────


def test_approval_grant_executes_tool(tui, mock_script) -> None:
    """W1 审批批准:tool_call(bash) 弹审批条,y 后工具执行、输出上屏。

    F04 起纯读命令(echo/ls)自动放行不弹审批 —— 本测试改用写命令
    `touch`(always-write)验证审批流。
    """
    script = mock_script(
        [tool_call("bash", {"command": "touch W1_PROBE_OK"}), text_reply("W1_AFTER")]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("run bash")
        s.key("enter")
        txt = s.wait_text("APPROVAL NEEDED", timeout=20)
        assert "Tool: bash" in txt, f"审批条应展示工具与参数:\n{txt[-300:]}"
        assert "[Y]es" in txt and "[N]o" in txt, "应给出 y/n 按键提示"

        s.type_text("y")
        # 审批条本身展示命令文本(`touch W1_PROBE_OK`),不能等输出子串 ——
        # 专等只有执行后才会出现的 `✓ bash` 工具成功行。
        txt = s.wait(lambda t: "✓ bash" in t, timeout=20, label="✓ bash")
        # touch 无 stdout —— 工具成功行(✓ bash)出现即证明批准后已执行。
        # 命令文本由审批条展示(touch W1_PROBE_OK),不在此断言。
        assert not s.has_panic()


def test_approval_deny_rejects_tool(tui, mock_script, sandbox) -> None:
    """W2 审批拒绝:n 后工具不执行,给出拒绝原因。F04 起用写命令触发审批。

    断言口径:被拒命令是否执行**只看文件系统**(工作区不应出现该文件)与
    工具行状态(无成功行)。不在屏幕上断言命令文本缺席 —— 审批条与工具
    失败行(核心 M5a 起 `ToolCallEnd` 带完整参数)都会展示命令文本,
    按子串缺席判定会假红。
    """
    script = mock_script(
        [tool_call("bash", {"command": "touch W2_SHOULD_NOT_RUN"}), text_reply("W2_AFTER")]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("run bash")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=20)
        s.type_text("n")
        txt = s.wait_text("Approval denied", timeout=20)
        assert "denied by user" in txt, f"应给出用户拒绝原因:\n{txt[-300:]}"
        assert "✗ bash" in txt, "应有工具失败行"
        assert "✓ bash" not in txt, "被拒命令不应产生成功工具行"
    assert not sandbox.workspace_files("W2_SHOULD_NOT_RUN"), "被拒命令不应执行(工作区不应留下文件)"


def test_out_of_workspace_write_asks_forced_approval(tui, mock_script, sandbox) -> None:
    """W16 越界写强制审批(引擎 ca7cc68 起):write 目标落在 workspace 写根
    之外时,不再 PathEscape 硬拒,而是弹「强制询问」审批条 —— 压过回合
    策略 / 会话模式的自动放行;用户批准后照常执行落盘。

    断言口径:旧行为(硬拒)下工作区外**不可能**出现该文件,因此
    「批准后文件落盘」本身就是强制审批接线成立的证据;再配合审批条
    锚点(Tool: write / y-n 提示)确认走的是弹层而非报错。
    """
    # 目标必须落在全部写根(workspace ∪ extra ∪ /tmp ∪ /var/tmp ∪
    # env temp_dir)之外 —— macOS 的 pytest 沙箱本身就在 env temp_dir 下,
    # 写沙箱 home 属于写根内放行,探不到强制审批分支;故用 $HOME。
    outside = Path.home() / "W16_OUTSIDE_PROBE.txt"
    outside.unlink(missing_ok=True)
    script = mock_script(
        [
            tool_call(
                "write",
                {"path": str(outside), "content": "W16_OUTSIDE_CONTENT"},
            ),
            text_reply("W16_AFTER"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("write outside")
        s.key("enter")
        txt = s.wait_text("APPROVAL NEEDED", timeout=20)
        assert "Tool: write" in txt, f"越界写应弹审批条并展示工具名:\n{txt[-300:]}"
        # 强制询问路径的按键提示渲染在状态行([y/n]),审批条本体不含
        # [Y]es/[N]o 按钮(与 W1 bash 审批的条内按钮不同)。
        assert "[y/n]" in txt, "应给出 y/n 按键提示(状态行)"

        s.type_text("y")
        s.wait(lambda t: "✓ write" in t, timeout=20, label="✓ write")
    assert outside.is_file(), "批准后越界写应落盘到工作区外"
    assert outside.read_text() == "W16_OUTSIDE_CONTENT"
    outside.unlink(missing_ok=True)


def test_preference_observe_pending_then_accept_injects_next_turn(
    tui, mock_script, sandbox
) -> None:
    """W17 preference 全链路(引擎 F19,指针 2eb2937 接线):observe 过审批
    门 → pending 落盘且**不注入** → CLI accept → **同一会话**下一 turn
    注入生效。

    锚点口径:
    - observe 写盘走 `PermissionMode::Prompt` → 与 W1 同一条审批链路
      (`APPROVAL NEEDED` + `Tool: preference`,批准 → `✓ preference`);
    - 「注入与否」断言走 model-io trace(`~/.zhuye/traces/model-io/`,
      C 组已有读 traces 先例):每个请求的 `request.system` 落盘可查,
      accept 前的请求无偏好段、accept 后的请求有 `## 用户偏好(从使用中
      学习,已确认)` + 条目 —— system prompt 不上屏,这是唯一不受屏上
      旧文本干扰的落盘锚点(/status 面板是历史行,旧拷贝会被 wait_text
      误配,不可作二次读数);
    - `zhuye-cli preference accept <key>`(审批门用户侧,headless 子命令)
      在另一进程翻状态,注入侧每 turn 重读同一份文件(AgentState 每 turn
      新建,persona_section_cache 天然 turn 作用域)。

    行数口径:沙箱无 `[hooks]` 配置 = 内置 Stop hook 全启用,纯文本收尾
    被连否 3 次,回合消耗脚本行数不固定(见 T7 注释同款容忍)——observe
    后垫足文本行,断言不锁精确行数。
    """
    import json as _json

    key = "w17_verbosity"
    observe_script = mock_script(
        [
            tool_call(
                "preference",
                {
                    "action": "observe",
                    "key": key,
                    "value": "concise",
                    "evidence": "W17 用户明确要求简短",
                },
            ),
        ]
        + [text_reply("W17_AFTER_OK")] * 24
    )
    prefs_path = sandbox.home / ".zhuye" / "preferences.json"

    def model_io_requests():
        """读全部 model-io trace 请求(按文件 mtime 最新者优先)。"""
        out = []
        for p in sorted(
            (sandbox.home / ".zhuye" / "traces" / "model-io").glob("*.jsonl"),
            key=lambda p: p.stat().st_mtime,
        ):
            for line in p.read_text().splitlines():
                out.append(_json.loads(line).get("request") or {})
        return out

    with tui(script=observe_script) as s:
        s.wait_boot(timeout=30)
        s.type_text("please remember i like short answers")
        s.key("enter")
        txt = s.wait_text("APPROVAL NEEDED", timeout=20)
        assert "Tool: preference" in txt, f"observe 应弹审批条并展示工具名:\n{txt[-300:]}"
        s.type_text("y")
        s.wait(lambda t: "✓ preference" in t, timeout=20, label="✓ preference")
        s.wait_idle(timeout=30)

        # ① pending 不注入:accept 前的全部请求无偏好段。
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not model_io_requests():
            time.sleep(0.5)
        assert model_io_requests(), "observe 会话应有 model-io trace 落盘"
        assert all(
            "用户偏好" not in _json.dumps(req, ensure_ascii=False)
            for req in model_io_requests()
        ), "pending 不得进 system prompt(accept 前的请求应无偏好段)"
        # 落盘状态:pending + 证据在案($ZHUYE_HOME/preferences.json)。
        store = _json.loads(prefs_path.read_text())
        pref = store["prefs"][key]
        assert pref["status"] == "pending", f"observe 后应为 pending:{pref}"
        assert pref["evidence"] == ["W17 用户明确要求简短"], f"证据应落盘:{pref}"

        # ② 审批门用户侧:headless 子命令 accept(另一进程改状态,注入侧
        # 每 turn 重读同一份文件)。
        proc = subprocess.run(
            [str(ZHUYE_CLI_BIN), "preference", "accept", key],
            capture_output=True,
            text=True,
            timeout=30,
            env=sandbox.env(),
            cwd=str(sandbox.cwd),
        )
        assert proc.returncode == 0, f"accept 应退出 0:{proc.stdout}{proc.stderr}"
        assert "accepted" in proc.stdout, f"accept 应确认放行:{proc.stdout}"

        # ③ 同会话下一 turn(脚本已耗尽,走兜底回复):active 偏好注入。
        # model-io trace 异步刷写,wait_idle 后未必已落盘 —— 轮询等待。
        s.type_text("any update?")
        s.key("enter")
        s.wait_idle(timeout=30)
        injected: list[str] = []
        deadline = time.monotonic() + 15
        while time.monotonic() < deadline:
            injected = [
                _json.dumps(req, ensure_ascii=False)
                for req in model_io_requests()
                if "用户偏好" in _json.dumps(req, ensure_ascii=False)
            ]
            if injected:
                break
            time.sleep(0.5)
        assert injected, "accept 后的请求应含偏好注入段"
        assert f"- {key}: concise" in injected[-1], (
            f"注入段应含条目本身:{injected[-1][-400:]}"
        )
        assert not s.has_panic(), f"不应 panic:\n{s.raw_output()[-600:]}"


# ── AskUser 面板 ──────────────────────────────────────────────────────────


def _question_args() -> dict:
    return {
        "questions": [
            {
                "header": "W3分支",
                "question": "W3选哪个分支?",
                "options": [
                    {"label": "main", "description": "W3主分支"},
                    {"label": "dev", "description": "W3开发分支"},
                ],
                "multi_select": False,
            }
        ]
    }


def test_ask_user_question_panel_selects_option(tui, mock_script) -> None:
    """W3 AskUserQuestion 面板:面板弹出 → 数字勾选 → Enter 确认 → 回合继续。"""
    script = mock_script(
        [tool_call("ask_user_question", _question_args()), text_reply("W3_AFTER_PANEL")]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("ask me")
        s.key("enter")
        txt = s.wait(lambda t: "W3选哪个分支" in t, timeout=20, label="问题面板")
        assert "QUESTION 1/1" in txt, f"面板应有题号:\n{txt[-300:]}"
        assert "[ ] main" in txt and "[ ] dev" in txt, "两个选项都应列出"

        s.type_text("1")  # 数字勾选第一项
        s.key("enter")  # 确认
        txt = s.wait_text("W3_AFTER_PANEL", timeout=30)
        assert "✓ ask_user_question" in txt, f"面板提交应记工具成功行:\n{txt[-300:]}"
        assert not s.has_panic()


def test_ask_user_free_text_answers_and_continues(tui, mock_script) -> None:
    """W4 ask_user 自由文本条:输入回答回车,回答被记录,回合继续。"""
    script = mock_script(
        [tool_call("ask_user", {"prompt": "W4_PROBE_PROMPT"}), text_reply("W4_AFTER_ASK")]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("ask")
        s.key("enter")
        txt = s.wait(lambda t: "W4_PROBE_PROMPT" in t and "AGENT" in t.upper(), timeout=20, label="ask_user 输入条")
        assert "回车=回答" in txt, f"应提示回车回答:\n{txt[-300:]}"

        s.type_text("W4_MY_ANSWER")
        s.key("enter")
        txt = s.wait_text("W4_AFTER_ASK", timeout=30)
        assert "(回答) W4_MY_ANSWER" in txt, f"回答应以 (回答) 前缀上屏:\n{txt[-300:]}"
        assert "✓ ask_user" in txt
        assert not s.has_panic()


# ── /loop 定时器(离线) ──────────────────────────────────────────────────


def test_loop_fires_repeatedly_and_stops(tui, mock_script) -> None:
    """W5 `/loop 3 /status` 每 3s 触发一次,`/loop stop` 停止。

    触发次数用 raw 流里的**单词**标记计数:`▶ /status` 行会随旧内容滚出
    pyte 视口(视口重绘带整屏擦除,视口计数会漏),而流式渲染以词为单位
    写出,单词 `LOOPFIRE` 一次写就、不会被光标定位序列打断 ——
    一次触发 = 4 次模型调用 = 4 个标记,≥8 即 ≥2 轮。
    间隔取 3s(而非 live 用例的 2s):拉宽迭代间的空闲窗口,让 stop
    有稳定机会落在空闲期(busy 窗口内的提交会被 composer 吞掉)。
    """
    script = mock_script([text_reply("LOOPFIRE")] * 20)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("/loop 3 /status")
        s.key("enter")
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            if s.raw_output().count("LOOPFIRE") >= 8:
                break
            s._pump(settle=0.5, max_wait=1.0)
        assert s.raw_output().count("LOOPFIRE") >= 8, (
            f"/loop 应至少触发 2 次(≥8 个 LOOPFIRE):\n{s.raw_output()[-600:]}"
        )

        # `/loop stop` 是本地即时分发,但提交若落在某次迭代的 busy 窗口会被吞,
        # 且草稿留在 composer 里(下次 type 会拼成非法命令)。每次提交前:
        #   1. 等空闲:identity 行连续两次采样都无 spinner 前缀;
        #   2. ctrl+u 清空可能残留的草稿。
        stopped = False
        for _attempt in range(4):
            calm_since = None
            deadline = time.monotonic() + 15
            while time.monotonic() < deadline:
                line = next(
                    (l for l in reversed(s.screen_text().splitlines()) if "mock/mock-1" in l),
                    "",
                )
                if line and not line.strip().startswith(_SPINNER_CHARS):
                    if calm_since is None:
                        calm_since = time.monotonic()
                    elif time.monotonic() - calm_since >= 0.5:
                        break  # 连续 0.5s 无 spinner,视为空闲
                else:
                    calm_since = None
                s._pump(settle=0.2, max_wait=0.4)
            s.key("ctrl+u")
            s.type_text("/loop stop")
            s.key("enter")
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                # 停止提示走归一化屏幕断言:raw 流里多词文案会被流式渲染的
                # 词间重绘打断(见上方 LOOPFIRE 注释),高负载 runner 上
                # "was: ..." 段会匹配失败 —— pyte 重建的逻辑屏幕不受影响。
                if "/loop: stopped" in s.normalized():
                    stopped = True
                    break
                s._pump(settle=0.4, max_wait=0.8)
            if stopped:
                break
        assert stopped, f"/loop stop 重试 4 次仍未生效:\n{s.raw_output()[-600:]}"
        assert "was: /status every 3s" in s.normalized(), "停止提示应带原配置"
        assert not s.has_panic()


# ── 会话恢复边界 ──────────────────────────────────────────────────────────


def test_continue_flag_with_no_sessions_fails_fast(tui) -> None:
    """W6 `-c` 无历史会话:给出可诊断错误并退出,不挂死。"""
    with tui(args=["-c"]) as s:
        rc = _wait_exit(s, timeout=25)
        assert rc is not None, "无会话可恢复时应快速退出而不是挂死"
        assert rc != 0, "无会话可恢复应以非 0 退出"
        raw = s.raw_output()
        assert "no sessions found" in raw, f"错误应说明没有会话:\n{raw[-400:]}"
        assert "nothing to resume" in raw, f"错误应说明无可恢复:\n{raw[-400:]}"


def test_resume_short_prefix_is_rejected(tui, sandbox) -> None:
    """W7 `--resume` 前缀过短(<4 位)被快速拒绝。

    此前只认完整 UUID;现支持唯一前缀(≥4 位)以便从 session 面板复制
    短 id 续作,但过短的前缀仍直接拒绝(避免全盘扫描式歧义)。
    """
    _seed_session(sandbox, "aaa11111-1111-4111-8111-111111111111", "W7_SEED_MSG")
    with tui(args=["--resume", "aaa"]) as s:
        rc = _wait_exit(s, timeout=25)
        assert rc is not None, "过短前缀应快速退出"
        assert rc != 0, "过短前缀应非 0 退出"
        raw = s.raw_output()
        assert "前缀过短" in raw, f"错误应说明前缀过短:\n{raw[-400:]}"


def test_resume_unique_prefix_resumes_session(tui, sandbox) -> None:
    """W7b `--resume <唯一前缀>`:命中唯一会话,并把既往消息真正回放出来。

    观测锚点是 TUI 启动时的回填提示 `↩ 已恢复历史会话 <id> · 回放 N 条消息`
    —— 修复前 `reader::replay` 只扫今天/昨天/前天且按文件名 thread id 拼
    路径,2026-01-01 的会话回放为空(prior_messages 为空),该提示根本不出现,
    用户看到的是「续作成功但没有任何上文」。

    旧消息本身进的是终端原生 scrollback,pyte 视口看不到,故断言提示里的
    回放条数而非消息正文。
    """
    _seed_session(sandbox, "aaa11111-1111-4111-8111-111111111111", "W7B_SEED_MSG")
    with tui(args=["--resume", "aaa11111"]) as s:
        s.wait_boot(timeout=30)
        txt = s.wait_text("已恢复历史会话", timeout=20)
        assert "已恢复历史会话" in txt, f"前缀命中后应给出回填提示:\n{txt[-400:]}"
        assert "回放 1 条消息" in txt, f"应回放 1 条既往消息:\n{txt[-400:]}"
        assert not s.has_panic()


def test_resume_full_uuid_of_old_session_restores_history(tui, sandbox) -> None:
    """W7c `--resume <完整 UUID>`:跨天会话(2026-01-01)也要能回放历史。

    修复前 `reader::replay` 用 `Utc::now() - days(0..3)` 拼日期桶,3 天以上
    前创建的会话回放为空 —— 续作「成功」但历史静默丢失。修复后改为全盘
    扫描所有日期桶,跨天会话照常回放。
    """
    sid = "ccc44444-3333-4444-8444-555555555555"
    _seed_session(sandbox, sid, "W7C_SEED_MSG")
    with tui(args=["--resume", sid]) as s:
        s.wait_boot(timeout=30)
        txt = s.wait_text("已恢复历史会话", timeout=20)
        assert "回放 1 条消息" in txt, f"跨天会话应回放既往消息:\n{txt[-400:]}"
        assert not s.has_panic()


def test_large_transcript_resume_stays_interactive(tui, mock_script, sandbox) -> None:
    """W8 200 条消息的大会话恢复:不挂死、可继续对话。

    旧消息经 insert_history 写入终端原生 scrollback,pyte 视口看不到 ——
    断言「恢复后仍可交互」而非「旧消息在视口内」。
    """
    sid = "bbb33333-2222-4333-8444-555555555555"
    base = sandbox.home / ".zhuye" / "sessions" / "2026" / "01" / "01"
    base.mkdir(parents=True, exist_ok=True)
    lines = [json.dumps({"type": "session_meta", "session_id": sid, "model": "mock/mock-1", "started_at": "2026-01-01T00:00:00Z"})]
    for i in range(100):
        # turn_id 必须是合法 UUID,否则整行反序列化失败被跳过(消息进不了回放)。
        turn_id = f"{i:08x}-0000-4000-8000-000000000000"
        lines.append(json.dumps({"type": "message", "turn_id": turn_id, "role": "user", "content": [{"type": "text", "text": f"big user message {i} " + "x" * 40}]}))
        lines.append(json.dumps({"type": "message", "turn_id": turn_id, "role": "assistant", "content": [{"type": "text", "text": f"big assistant reply {i} " + "y" * 40}]}))
    (base / f"{sid}.jsonl").write_text("\n".join(lines) + "\n")

    script = mock_script([text_reply("W8_PONG")] * 6)
    with tui(args=["--resume", sid], script=script) as s:
        s.wait_boot(timeout=40)
        assert not s.has_panic(), "大会话恢复不应 panic"
        s.type_text("ping")
        s.key("enter")
        txt = s.wait_text("W8_PONG", timeout=40)
        assert not s.has_panic(), "大会话恢复后继续对话不应 panic"


# ── 容错:坏输入与异常环境 ────────────────────────────────────────────────


def test_malformed_config_warns_and_falls_back_to_defaults(tui, sandbox) -> None:
    """W9 坏 config.toml 不挡启动:给出显式告警,并回落默认配置,TUI 正常可用。

    `zhuye_config::load_default()` 对解析失败静默回退默认值(内部只记
    tracing::debug,被 warn 级过滤器吞掉)——用户的 providers / 权限规则 /
    hooks 会**无声失效**。bootstrap 启动前显式体检一次,解析失败即在终端
    打印可见告警;同时坏配置不能导致启动崩溃/挂死。
    """
    (sandbox.home / ".zhuye" / "config.toml").write_text("this is [ not valid toml {{{\n")
    with tui() as s:
        s.wait_boot(timeout=30)
        txt = s.wait_text("/help for commands", timeout=15)
        assert "Send a message" in txt
        raw = s.raw_output()
        assert "解析失败" in raw, f"坏配置应给出可见告警:\n{raw[-600:]}"
        assert "config.toml" in raw, f"告警应指出配置文件路径:\n{raw[-600:]}"
        assert not s.has_panic(), "坏配置不应导致 panic"
        assert s.alive(), "坏配置下进程应存活"


def test_invalid_model_env_fails_fast(tui) -> None:
    """W10 `ZHUYE_MODEL=nonexistent/x`:给出可行动的错误并退出。

    v2(上游 8da90e5)起模型组是唯一接入单元 —— 未知前缀既不是已声明组 id,
    也无凭据组兜底时,启动报错改用「模型组」语汇。
    """
    with tui(env={"ZHUYE_MODEL": "nonexistent/x"}) as s:
        rc = _wait_exit(s, timeout=25)
        assert rc is not None, "未知模型组应快速退出而不是挂死"
        assert rc != 0, "未知模型组应非 0 退出"
        raw = s.raw_output()
        assert "模型组" in raw, f"错误应提到模型组:\n{raw[-400:]}"


def test_sigterm_terminates_cleanly(tui, sandbox, mock_script) -> None:
    """W11 SIGTERM:进程被信号终止,无 panic,会话文件已落盘。"""
    script = mock_script([text_reply("W11_REPLY")] * 6)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("hello before signal")
        s.key("enter")
        s._pump(settle=1.5, max_wait=2.0)
        os.killpg(os.getpgid(s._proc.pid), signal.SIGTERM)
        rc = _wait_exit(s, timeout=15)
        assert rc == -signal.SIGTERM, f"应死于 SIGTERM(rc=-15),实际 rc={rc}"
        assert not s.has_panic(), "SIGTERM 不应触发 panic"
        assert sandbox.session_files(), "终止前会话文件应已落盘"


def test_stdin_not_a_tty_fails_fast(sandbox) -> None:
    """W12 stdin 非 tty(管道):快速失败不挂死,错误可诊断。"""
    env = sandbox.env(sandbox.mock_env())
    proc = subprocess.run(
        [str(ZHUYE_CLI_BIN)],
        input="",
        capture_output=True,
        text=True,
        timeout=20,
        cwd=str(sandbox.cwd),
        env=env,
    )
    assert proc.returncode != 0, f"无 tty 应非 0 退出,实际 {proc.returncode}"
    out = proc.stdout + proc.stderr
    assert "Device not configured" in out or "Error" in out, (
        f"应给出可诊断错误:\n{out[-400:]}"
    )


def test_valid_config_reload_shows_notice_and_keeps_tui_alive(tui, sandbox) -> None:
    """W13 有效 config.toml 热重载:界面收到通知,进程保持可用。

    用同目录临时文件 + `os.replace` 触发一次真实文件系统事件,避免原地
    截断被 watcher 去抖吞掉。变更 `[sandbox]` 不依赖外部 provider,能稳定
    验证 ConfigWatcher → 后端应用 → UiEvent Notice 这条已完成链路。
    """
    with tui() as s:
        s.wait_boot(timeout=30)
        config = sandbox.home / ".zhuye" / "config.toml"
        staged = config.with_suffix(".toml.reloading")
        staged.write_text(
            "# W13 热重载探针\n[sandbox]\nos_level = false\n",
            encoding="utf-8",
        )
        os.replace(staged, config)

        txt = s.wait_text("配置已重载", timeout=20)
        assert "sandbox" in txt, f"通知应列出实际变更段:\n{txt[-500:]}"
        assert not s.has_panic(), "有效配置热重载不应 panic"
        assert s.alive(), "热重载后 TUI 应保持运行"


def test_subagent_dispatch_returns_child_result_to_parent(tui, mock_script, sandbox) -> None:
    """W14 离线触发真实 `call_explorer` 派发链路。

    mock 脚本按模型调用顺序消费三行:父模型发起 `call_explorer`、子模型
    返回最终答案、父模型基于工具结果收尾。这样可以覆盖 TUI 默认子代理
    spec 注册、工具可见、工厂 spawn、子代理结果回填与父回合继续。

    v1.12 起装配点传 rollout_base:子代理落**独立 JSONL** 并带父血缘
    (session_meta.parent_session_id),父 rollout 的 Fork 记录回填
    child_session_id —— 侧栏树形展示与 `session ls` 血缘标注的数据地基。
    """
    script = mock_script(
        [
            tool_call("call_explorer", {"prompt": "W14 look for the marker"}),
            text_reply("W14_CHILD_RESULT"),
            text_reply("W14_PARENT_RESULT"),
        ]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("delegate the search")
        s.key("enter")
        s.wait_text("APPROVAL NEEDED", timeout=30)
        s.type_text("y")
        txt = s.wait_text("✓ call_explorer", timeout=30)
        assert "W14_CHILD_RESULT" in txt, f"子代理最终结果应回填工具行:\n{txt[-600:]}"
        txt = s.wait_text("W14_PARENT_RESULT", timeout=30)
        assert not s.has_panic(), "子代理真实派发不应 panic"
        assert s.alive(), "父回合结束后 TUI 应保持可用"

        # v1.12:血缘落盘断言(父回合已完成,落盘应已发生)。
        sessions_dir = sandbox.home / ".zhuye" / "sessions"
        jsonl_files = sorted(sessions_dir.rglob("*.jsonl"))
        assert jsonl_files, f"会话应落盘:\n{sessions_dir}"

        def read_meta(path):
            first = path.read_text().splitlines()[0]
            return json.loads(first)

        def read_records(path):
            return [json.loads(ln) for ln in path.read_text().splitlines() if ln.strip()]

        child_paths = [
            p
            for p in jsonl_files
            if read_meta(p).get("parent_session_id") is not None
        ]
        assert len(child_paths) == 1, (
            f"应恰好一条带父血缘的子会话 JSONL,实际 {len(child_paths)}:\n"
            + "\n".join(str(p) for p in jsonl_files)
        )
        child_meta = read_meta(child_paths[0])
        child_sid = child_meta["session_id"]
        parent_sid = child_meta["parent_session_id"]
        # workspace 继承父会话(装配点 set_workspace;不继承会落「未归属」组)。
        # resolve 比较:macOS 的 /var → /private/var 符号链接会让引擎侧
        # current_dir() 与 mkdtemp 字面路径不一致。
        assert (
            Path(child_meta.get("workspace") or "").resolve() == sandbox.cwd.resolve()
        ), (
            f"子会话 workspace 应继承父会话:\n{child_meta}"
        )

        parent_path = next(
            p
            for p in jsonl_files
            if read_meta(p).get("session_id") == parent_sid
            and read_meta(p).get("parent_session_id") is None
        )
        forks = [r for r in read_records(parent_path) if r.get("type") == "fork"]
        assert forks, f"父 rollout 应有 Fork 血缘记录:\n{parent_path}"
        assert any(
            f.get("child_session_id") == child_sid for f in forks
        ), f"Fork 记录应回填 child_session_id={child_sid}:\n{forks}"


def test_tool_output_ansi_and_osc_do_not_control_terminal(tui, mock_script) -> None:
    """W15 工具输出中的控制序列只影响该行样式,不得控制终端或执行链接。"""
    payload = (
        "W15_BEFORE\x1b[2J\x1b]0;W15_ESCAPED_TITLE\x07"
        "\x1b]8;;https://evil.invalid\x07W15_LINK\x1b]8;;\x07"
        "\x1b[2K W15_AFTER"
    )
    script = mock_script(
        [tool_call('echo', {'text': payload}), text_reply('W15_DONE')]
    )
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("run W15")
        s.key("enter")
        txt = s.wait_text("W15_DONE", timeout=30)
        visible = s.normalized()
        assert "W15_BEFORE" in visible, visible[-800:]
        assert "W15_LINK" in visible, visible[-800:]
        assert "W15_AFTER" in visible, visible[-800:]
        assert "W15_ESCAPED_TITLE" not in visible
        assert "evil.invalid" not in s.raw_output()
        assert not s.has_panic()


def test_assistant_output_ansi_and_osc_do_not_control_terminal(tui, mock_script) -> None:
    """W15b 助手正文与代码块中的 CSI/OSC 序列必须剥离,不得控制终端或泄漏链接。"""
    payload = (
        "W15A_BEFORE\x1b[2J\x1b]0;W15A_TITLE\x07"
        "\x1b]8;;https://evil.invalid\x07W15A_LINK\x1b]8;;\x07"
        " `C\x1b[2KODE`\n```text\nW15A_BLOCK\x1b]0;W15A_BTITLE\x07END\n```"
    )
    script = mock_script([text_reply(payload)])
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("run W15A")
        s.key("enter")
        s.wait_text("W15A_BLOCK", timeout=30)
        visible = s.normalized()
        raw = s.raw_output()
        assert "W15A_BEFORE" in visible, visible[-800:]
        assert "W15A_LINK" in visible, visible[-800:]
        assert "CODE" in visible, visible[-800:]
        assert "W15A_TITLE" not in visible
        assert "W15A_BTITLE" not in visible
        assert "evil.invalid" not in raw
        assert "\x1b]0;W15A_" not in raw
        assert not s.has_panic()


def test_agents_md_injected_first_turn_and_disabled_by_config(
    tui, mock_script, sandbox
) -> None:
    """W18 `AgentsMdHook`:首轮注入工作区 `AGENTS.md`,置 `agents_md = false` 关闭。"""
    import json as _json

    (sandbox.cwd / "AGENTS.md").write_text(
        "# Project Rules\nALWAYS_USE_W18_MARKER_TOKEN\n",
        encoding="utf-8",
    )

    def read_trace_text() -> str:
        mio = sandbox.home / ".zhuye" / "traces" / "model-io"
        parts = []
        for p in sorted(mio.glob("*.jsonl"), key=lambda x: x.stat().st_mtime):
            parts.append(p.read_text(encoding="utf-8"))
        return "\n".join(parts)

    script1 = mock_script([text_reply("W18_OK")] * 4)
    with tui(script=script1) as s:
        s.wait_boot(timeout=30)
        s.type_text("hello w18")
        s.key("enter")
        s.wait_text("W18_OK", timeout=30)
        s.wait_idle(timeout=20)
        deadline = time.monotonic() + 10
        trace_txt = ""
        while time.monotonic() < deadline:
            trace_txt = read_trace_text()
            if "ALWAYS_USE_W18_MARKER_TOKEN" in trace_txt:
                break
            time.sleep(0.3)
        assert "ALWAYS_USE_W18_MARKER_TOKEN" in trace_txt, (
            f"首轮请求 trace 应含 AGENTS.md 内容:\n{trace_txt[-600:]}"
        )

    # 关闭 agents_md 后清掉旧 traces 再测一轮,不得注入 AGENTS.md。
    mio_dir = sandbox.home / ".zhuye" / "traces" / "model-io"
    if mio_dir.is_dir():
        for p in mio_dir.glob("*.jsonl"):
            p.unlink()
    cfg = sandbox.home / ".zhuye" / "config.toml"
    cfg.write_text(cfg.read_text(encoding="utf-8") + "\n[active]\nagents_md = false\n")

    script2 = mock_script([text_reply("W18_OFF_OK")] * 4)
    with tui(script=script2) as s:
        s.wait_boot(timeout=30)
        s.type_text("hello w18 off")
        s.key("enter")
        s.wait_text("W18_OFF_OK", timeout=30)
        s.wait_idle(timeout=20)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not read_trace_text():
            time.sleep(0.3)
        trace_after = read_trace_text()
        assert trace_after, "应生成 model-io trace"
        assert "ALWAYS_USE_W18_MARKER_TOKEN" not in trace_after, (
            f"agents_md = false 时不应注入 AGENTS.md:\n{trace_after[-600:]}"
        )


def test_user_command_md_from_workspace_executes_in_tui(
    tui, mock_script, sandbox
) -> None:
    """W19 `<workspace>/.zhuye/commands/*.md` 用户自定义斜杠命令进弹窗且可扩展提交。"""
    cmd_dir = sandbox.cwd / ".zhuye" / "commands"
    cmd_dir.mkdir(parents=True, exist_ok=True)
    (cmd_dir / "w19check.md").write_text(
        "---\ndescription: W19 custom check command\n---\nPlease run W19_EXPANDED_MARKER: $ARGUMENTS\n",
        encoding="utf-8",
    )

    script = mock_script([text_reply("W19_CMD_DONE")] * 4)
    with tui(script=script) as s:
        s.wait_boot(timeout=30)
        s.type_text("/")
        s._pump(settle=0.8, max_wait=1.2)
        s.type_text("w19check")
        s._pump(settle=1.0, max_wait=1.5)
        popup_txt = s.normalized()
        assert "w19check" in popup_txt, f"命令弹窗应列出用户命令 /w19check:\n{popup_txt[-600:]}"
        s.type_text(" arg1")
        s.key("enter")
        txt = s.wait_text("W19_CMD_DONE", timeout=30)
        assert not s.has_panic(), f"用户命令执行不应 panic:\n{txt[-400:]}"

        mio_dir = sandbox.home / ".zhuye" / "traces" / "model-io"
        deadline = time.monotonic() + 10
        trace_txt = ""
        while time.monotonic() < deadline:
            trace_txt = "\n".join(
                p.read_text(encoding="utf-8") for p in sorted(mio_dir.glob("*.jsonl"))
            )
            if "W19_EXPANDED_MARKER: arg1" in trace_txt:
                break
            time.sleep(0.3)
        assert "W19_EXPANDED_MARKER: arg1" in trace_txt, (
            f"用户命令应展开正文与参数进请求:\n{trace_txt[-600:]}"
        )
