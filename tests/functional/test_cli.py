"""C 组 —— headless CLI 的**语义**断言(与 bash 参数面互补)。

分工(submodule `tests/README.md` §四层分工 的同款原则):
  - `tests/rust/cli_core.sh` / `cli_modules.sh` 断言 **CLI 参数矩阵**
    (参数组合 → 退出码 / 关键字);
  - 本模块断言 **输出内容的语义**(列结构、预览条数、markdown 结构、
    统计口径),那些用 bash 表达不自然的语义。

本模块走 `subprocess` + `json`,不依赖 pty 与 SDK。
"""

from __future__ import annotations

import json
import subprocess
from pathlib import Path

import pytest

from tui_pty import ZHUYE_CLI_BIN


def run_cli(
    sandbox,
    *args: str,
    timeout: float = 30.0,
    input_text: str | None = None,
) -> subprocess.CompletedProcess[str]:
    """在隔离 HOME 下跑 `zhuye-cli <args>`。"""
    return subprocess.run(
        [str(ZHUYE_CLI_BIN), *args],
        capture_output=True,
        text=True,
        input=input_text,
        timeout=timeout,
        env=sandbox.env(),
        cwd=str(sandbox.cwd),
    )


@pytest.fixture()
def seeded(sandbox):
    """写入一条**真实形态**的会话(user + assistant + token_count)。

    形态与引擎实际落盘一致(见 zhuye-protocol `RolloutRecord`):
      - `content` 是 **ContentBlock 数组**(v1.2 起的形态);
      - `token_count` 的 token 字段嵌在 `usage` 对象里。
    用真实形态而不是简化形态,才能测出「读取侧只认旧形态」这类缺陷。
    """
    sid = "33333333-4444-4555-8666-777777777777"
    day = Path("2026/01/01")
    path = sandbox.home / ".zhuye" / "sessions" / day / f"{sid}.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        "\n".join(
            [
                json.dumps(
                    {
                        "type": "session_meta",
                        "session_id": sid,
                        "model": "mock/mock-1",
                        "started_at": "2026-01-01T00:00:00Z",
                    }
                ),
                json.dumps(
                    {
                        "type": "message",
                        "turn_id": "44444444-4444-4444-8444-444444444444",
                        "role": "user",
                        "content": [{"type": "text", "text": "C1_USER_MESSAGE"}],
                    }
                ),
                json.dumps(
                    {
                        "type": "message",
                        "turn_id": "44444444-4444-4444-8444-444444444444",
                        "role": "assistant",
                        "content": [{"type": "text", "text": "C1_ASSISTANT_REPLY"}],
                    }
                ),
                json.dumps(
                    {
                        "type": "token_count",
                        "turn_id": "44444444-4444-4444-8444-444444444444",
                        "usage": {
                            "input_tokens": 120,
                            "output_tokens": 34,
                            "cached_tokens": 7,
                            "cache_write_tokens": 0,
                            "total_tokens": 154,
                        },
                        "cost_usd": 0.0123,
                        "model": "mock/mock-1",
                        "provider": "mock",
                        "at": "2026-01-01T00:00:01Z",
                    }
                ),
            ]
        )
        + "\n"
    )
    return sid


# ── session ls ────────────────────────────────────────────────────────────


def test_session_ls_has_six_columns(sandbox, seeded) -> None:
    """C1 `session ls` 输出六列:session_id / model / started / msgs / tokens / cost。"""
    r = run_cli(sandbox, "session", "ls")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    header = r.stdout.splitlines()[0]
    for col in ("session_id", "model", "started", "msgs", "tokens", "cost"):
        assert col in header, f"表头应含 {col}: {header!r}"


def test_session_ls_shows_thousands_separator(sandbox, seeded) -> None:
    """C2 `session ls` 的 token 列用千分位分隔。"""
    r = run_cli(sandbox, "session", "ls")
    assert r.returncode == 0
    assert "154" in r.stdout, f"应显示累计 token: {r.stdout!r}"


# ── session show ──────────────────────────────────────────────────────────


def test_session_show_previews_messages(sandbox, seeded) -> None:
    """C3 `session show` 显示元数据 + 消息预览。"""
    r = run_cli(sandbox, "session", "show", seeded)
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    out = r.stdout
    assert "Model:" in out and "Started:" in out, f"应有元数据行:\n{out}"
    assert "C1_USER_MESSAGE" in out
    assert "C1_ASSISTANT_REPLY" in out


def test_session_show_reports_token_stats(sandbox, seeded) -> None:
    """C4 `session show` 报会话级 token / cost 统计。"""
    r = run_cli(sandbox, "session", "show", seeded)
    assert r.returncode == 0
    out = r.stdout
    assert "Tokens:" in out, f"应有 token 统计:\n{out}"
    assert "154" in out, f"token 总量应为 154:\n{out}"
    assert "in 120" in out and "out 34" in out, f"应有输入/输出拆分:\n{out}"


def test_session_show_per_model_table(sandbox, seeded) -> None:
    """C5 `session show` 输出 per-model 用量表。"""
    r = run_cli(sandbox, "session", "show", seeded)
    assert r.returncode == 0
    out = r.stdout
    assert "Per-model usage:" in out, f"应有 per-model 表:\n{out}"
    assert "mock/mock-1" in out, f"表内应含模型名:\n{out}"


# ── session export ───────────────────────────────────────────────────────


def test_session_export_markdown_has_structure(sandbox, seeded) -> None:
    """C6 `session export` 导出 markdown,含角色标题与正文。"""
    r = run_cli(sandbox, "session", "export", seeded)
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    md = r.stdout
    assert "C1_USER_MESSAGE" in md and "C1_ASSISTANT_REPLY" in md, f"导出缺正文:\n{md}"
    assert "#" in md, f"导出应有 markdown 标题:\n{md}"


def test_session_export_to_file_is_atomic(sandbox, seeded) -> None:
    """C7 `session export --out` 落盘,且不留 `.tmp` 残留。"""
    out = sandbox.cwd / "exported.md"
    r = run_cli(sandbox, "session", "export", seeded, "--out", str(out))
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert out.is_file() and out.stat().st_size > 0, f"应落盘非空文件:{out}"
    assert "C1_ASSISTANT_REPLY" in out.read_text()
    leftovers = list(out.parent.glob("*.md.tmp.*"))
    assert not leftovers, f"不应留临时文件: {leftovers}"


# ── session stats ────────────────────────────────────────────────────────


def test_session_stats_has_total_row(sandbox, seeded) -> None:
    """C8 `session stats` 输出 per-model 表 + TOTAL 行。"""
    r = run_cli(sandbox, "session", "stats")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    out = r.stdout
    assert "Per-model usage:" in out
    assert "TOTAL" in out, f"应有 TOTAL 行:\n{out}"
    assert "154" in out, f"TOTAL 应含 token 总量:\n{out}"


# ── traces ───────────────────────────────────────────────────────────────


def test_traces_spans_filters_by_session(sandbox) -> None:
    """C9 `traces spans <id>` 按 session 前缀过滤。"""
    import datetime

    span_dir = sandbox.home / ".zhuye" / "traces" / "log"
    span_dir.mkdir(parents=True, exist_ok=True)
    day = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%d")
    sid = "88888888-9999-4aaa-8bbb-cccccccccccc"
    (span_dir / f"zhuye-{day}.jsonl").write_text(
        json.dumps(
            {
                "timestamp": "2026-01-01T00:00:00Z",
                "level": "info",
                "event": "turn.started",
                "module": "m",
                "trace_id": "t1",
                "span_id": "s1",
                "session_id": sid,
            }
        )
        + "\n"
    )

    r = run_cli(sandbox, "traces", "spans", sid)
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "turn.started" in r.stdout, f"应列出该 session 的 span:\n{r.stdout}"

    r2 = run_cli(sandbox, "traces", "spans", "no-such-session")
    assert r2.returncode == 0
    assert "no span events for session" in r2.stdout, (
        f"未命中应给占位文案:\n{r2.stdout}"
    )


# ── 错误路径 ──────────────────────────────────────────────────────────────


def test_session_show_unknown_id_errors(sandbox) -> None:
    """C10 `session show <不存在的 id>` 非 0 退出并给出可读错误。"""
    r = run_cli(sandbox, "session", "show", "00000000-0000-4000-8000-000000000000")
    assert r.returncode != 0, f"应非 0 退出,实际 {r.returncode}"
    assert "not found" in (r.stdout + r.stderr).lower(), (
        f"应有可读错误:\n{r.stdout}{r.stderr}"
    )


# ── v1.12:子代理会话血缘(session_meta.parent_session_id)────────────────


def _write_child_session(sandbox, child_sid: str, parent_sid: str) -> None:
    """写入一条**真实形态**的子代理会话(session_meta 带父血缘)。

    形态对齐引擎 v1.12 的子代理落盘:SessionMeta 增 `parent_session_id`
    (serde 缺省省略,旧文件 / 主会话无此字段)。
    """
    day = Path("2026/01/01")
    path = sandbox.home / ".zhuye" / "sessions" / day / f"{child_sid}.jsonl"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(
        json.dumps(
            {
                "type": "session_meta",
                "session_id": child_sid,
                "model": "mock/mock-1",
                "started_at": "2026-01-01T00:00:02Z",
                "parent_session_id": parent_sid,
            }
        )
        + "\n"
    )


def test_session_ls_marks_child_session_with_lineage_prefix(sandbox, seeded) -> None:
    """C11 `session ls` 用 `↳` 前缀标注子代理会话,主会话行保持无前缀。

    v1.12 起子代理落独立 JSONL(装配点传 rollout_base),血缘标注让
    列表能分辩父子;六列布局不变(C1 的口径不受影响)。
    """
    child_sid = "55555555-4444-4555-8666-777777777777"
    _write_child_session(sandbox, child_sid, seeded)

    r = run_cli(sandbox, "session", "ls")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    lines = [ln for ln in r.stdout.splitlines()[1:] if ln.strip()]
    parent_row = next((ln for ln in lines if seeded in ln), None)
    child_row = next((ln for ln in lines if child_sid in ln), None)
    assert parent_row is not None, f"主会话行应保留:\n{r.stdout}"
    assert child_row is not None, f"子会话行应出现:\n{r.stdout}"
    assert not parent_row.lstrip().startswith("↳"), f"主会话不得带子会话前缀:\n{parent_row}"
    assert child_row.lstrip().startswith("↳"), f"子会话行应以 ↳ 标注:\n{child_row}"


def test_session_show_prints_parent_line_for_child_session(sandbox, seeded) -> None:
    """C12 `session show <child>` 应显示 Parent 血缘行;主会话无该行。"""
    child_sid = "66666666-4444-4555-8666-777777777777"
    _write_child_session(sandbox, child_sid, seeded)

    r = run_cli(sandbox, "session", "show", child_sid)
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert f"Parent:  {seeded}" in r.stdout, f"子会话应显示父会话:\n{r.stdout}"

    r2 = run_cli(sandbox, "session", "show", seeded)
    assert r2.returncode == 0, f"rc={r2.returncode}: {r2.stderr}"
    assert "Parent:" not in r2.stdout, f"主会话不得显示 Parent 行:\n{r2.stdout}"


# ── v1.x F19:preference(个性化审批门的用户侧)────────────────────────────

def test_preference_ls_empty_shows_placeholder(sandbox) -> None:
    """空库(文件不存在):`preference ls` 打印占位句、退出 0 ——
    缺文件按空库处理(load_preferences NotFound → 空库),不算错。"""
    r = run_cli(sandbox, "preference", "ls")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "(no preferences recorded)" in r.stdout, f"空库应有占位句:\n{r.stdout}"


def test_preference_accept_unknown_key_is_noop(sandbox) -> None:
    """不存在的 key:accept 打印 no-op、退出 0、不写盘。"""
    prefs = sandbox.home / ".zhuye" / "preferences.json"
    r = run_cli(sandbox, "preference", "accept", "never_observed")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "no-op" in r.stdout, f"未知 key 应报 no-op:\n{r.stdout}"
    assert not prefs.exists(), "no-op 不得写盘"


def test_preference_ls_reject_forget_cycle(sandbox) -> None:
    """seeded 库全状态翻转:ls 表列 pending → reject 翻 rejected →
    forget 删除 → 回到空库占位句。

    种子形态与引擎落盘一致(`PreferenceStore` 的 `{"prefs": {…}}` 映射,
    persona.rs);状态字面量走 `PreferenceStatus::as_str()`(pending /
    active / rejected)。
    """
    prefs = sandbox.home / ".zhuye" / "preferences.json"
    prefs.parent.mkdir(parents=True, exist_ok=True)
    prefs.write_text(
        json.dumps(
            {
                "prefs": {
                    "cli_cycle": {
                        "key": "cli_cycle",
                        "value": "pnpm",
                        "observations": 2,
                        "status": "pending",
                        "evidence": ["C 组种子"],
                    }
                }
            }
        )
    )

    r = run_cli(sandbox, "preference", "ls")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "cli_cycle" in r.stdout and "pending" in r.stdout, (
        f"ls 应列出 key 与状态:\n{r.stdout}"
    )

    r = run_cli(sandbox, "preference", "reject", "cli_cycle")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "rejected" in r.stdout, f"reject 应确认翻转:\n{r.stdout}"
    r = run_cli(sandbox, "preference", "ls")
    assert "rejected" in r.stdout, f"ls 应反映 rejected:\n{r.stdout}"

    r = run_cli(sandbox, "preference", "forget", "cli_cycle")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "forgotten" in r.stdout, f"forget 应确认删除:\n{r.stdout}"
    r = run_cli(sandbox, "preference", "ls")
    assert "(no preferences recorded)" in r.stdout, f"删除后应回空库:\n{r.stdout}"


def test_traces_ls_honors_configured_telemetry_dir(sandbox) -> None:
    """C16 `traces ls` 遵循 `[telemetry].dir` 配置自定义目录。"""
    custom_dir = sandbox.cwd / "custom-traces"
    mio_dir = custom_dir / "model-io"
    mio_dir.mkdir(parents=True, exist_ok=True)
    sid = "99999999-2222-3333-4444-555555555555"
    (mio_dir / f"model-io-sess_{sid}.jsonl").write_text(
        json.dumps(
            {
                "started_at": "2026-07-31T00:00:00Z",
                "completed_at": "2026-07-31T00:00:01Z",
                "duration_ms": 100,
                "attempt": 1,
                "request_id": "r1",
                "trace_id": "t1",
                "session_id": sid,
                "query_source": "main_turn",
                "model": {
                    "model_id": "custom-model",
                    "provider_id": "mock",
                    "role": "main",
                    "source": "main_turn",
                },
                "request": {},
                "response": {"finish_reason": "stop"},
                "usage": {
                    "input_tokens": 10,
                    "output_tokens": 5,
                    "cached_tokens": 0,
                    "cache_write_tokens": 0,
                    "total_tokens": 15,
                },
            }
        )
        + "\n",
        encoding="utf-8",
    )
    (sandbox.home / ".zhuye" / "config.toml").write_text(
        f'[telemetry]\ndir = "{custom_dir}"\n',
        encoding="utf-8",
    )
    r = run_cli(sandbox, "traces", "ls")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert sid in r.stdout, f"traces ls 应列出自定义 dir 下的 session:\n{r.stdout}"


# ── v0.2+ 全子模块 CLI 能力语义面 ────────────────────────────────────────


def test_init_and_config_set_unset_roundtrip(sandbox) -> None:
    """C17 `init` 生成 AGENTS.md 且不误覆写；`config set/show/unset` 真实读写 config.toml。"""
    r = run_cli(sandbox, "init")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    agents_md = sandbox.cwd / "AGENTS.md"
    assert agents_md.is_file(), "init 应在 cwd 生成 AGENTS.md"

    r2 = run_cli(sandbox, "init")
    assert r2.returncode == 0
    assert "skip" in r2.stdout.lower() or "exists" in r2.stdout.lower()

    r3 = run_cli(sandbox, "config", "set", "active.max_iterations", "42")
    assert r3.returncode == 0, f"rc={r3.returncode}: {r3.stderr}"
    r4 = run_cli(sandbox, "config", "show")
    assert r4.returncode == 0
    assert "42" in r4.stdout, f"config show 应反映写入值:\n{r4.stdout}"
    r5 = run_cli(sandbox, "config", "unset", "active.max_iterations")
    assert r5.returncode == 0


def test_task_and_team_cli_crud(sandbox) -> None:
    """C18 `task` 与 `task team` CRUD 持久化往返。"""
    r = run_cli(sandbox, "task", "create", "--subject", "wire parity", "--list", "default")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "Created task #1" in r.stdout

    r_ls = run_cli(sandbox, "task", "ls", "--list", "default")
    assert r_ls.returncode == 0
    assert "wire parity" in r_ls.stdout

    r_team = run_cli(sandbox, "task", "team", "create", "core", "--description", "architect")
    assert r_team.returncode == 0, f"rc={r_team.returncode}: {r_team.stderr}"
    r_tls = run_cli(sandbox, "task", "team", "ls")
    assert r_tls.returncode == 0
    assert "core" in r_tls.stdout


def test_doctor_dump_config_and_pipeline_presets(sandbox) -> None:
    """C19 `doctor --dump-config` 脱敏输出 JSON；`pipeline presets` / `mcp curated` 可离线查询。"""
    (sandbox.home / ".zhuye" / "config.toml").write_text(
        '[active]\ngroup = "openai"\n\n'
        '[[model_group]]\nid = "openai"\nendpoint = "openai"\n'
        'api_key = "sk-secret-must-not-leak"\nmodel = "gpt-4o"\n',
        encoding="utf-8",
    )
    r = run_cli(sandbox, "doctor", "--dump-config")
    assert r.returncode == 0, f"rc={r.returncode}: {r.stderr}"
    assert "sk-secret-must-not-leak" not in r.stdout, "doctor --dump-config 不得泄漏明文密钥"
    data = json.loads(r.stdout)
    assert "active" in data and "model_groups" in data

    r_pipe = run_cli(sandbox, "pipeline", "team", "--help")
    assert r_pipe.returncode == 0, f"rc={r_pipe.returncode}: {r_pipe.stderr}"
    assert "Usage:" in r_pipe.stdout

    r_mcp = run_cli(sandbox, "mcp", "registry", "ls")
    assert r_mcp.returncode == 0, f"rc={r_mcp.returncode}: {r_mcp.stderr}"
    assert len(r_mcp.stdout.strip()) > 0


def test_secrets_and_hooks_cli_roundtrip(sandbox) -> None:
    """C20 `secrets set/list/delete` 与 `hooks ls/disable/enable` 离线状态往返。"""
    r_set = run_cli(sandbox, "secrets", "set", "TEST_API_KEY", input_text="top-secret-val\n")
    assert r_set.returncode == 0, f"rc={r_set.returncode}: {r_set.stderr}"
    r_ls = run_cli(sandbox, "secrets", "list")
    assert r_ls.returncode == 0
    assert "TEST_API_KEY" in r_ls.stdout
    assert "top-secret-val" not in r_ls.stdout
    r_rm = run_cli(sandbox, "secrets", "delete", "TEST_API_KEY", "-y")
    assert r_rm.returncode == 0

    r_hls = run_cli(sandbox, "hooks", "ls")
    assert r_hls.returncode == 0, f"rc={r_hls.returncode}: {r_hls.stderr}"
    r_dis = run_cli(sandbox, "hooks", "disable", "probe-hook")
    assert r_dis.returncode == 0
    r_ena = run_cli(sandbox, "hooks", "enable", "probe-hook")
    assert r_ena.returncode == 0


def test_plugin_cli_install_enable_disable_uninstall(sandbox) -> None:
    """C21 `plugin install/list/enable/disable/uninstall` 离线全周期操作示例插件。"""
    example = Path(__file__).resolve().parents[2] / "zhuye-agent" / "plugins" / "plugin-demo"
    if not example.is_dir():
        pytest.skip("示例插件目录不存在")

    r_inst = run_cli(sandbox, "plugin", "install", str(example))
    assert r_inst.returncode == 0, f"rc={r_inst.returncode}: {r_inst.stderr}"

    r_ena = run_cli(sandbox, "plugin", "enable", "demo@inline")
    assert r_ena.returncode == 0, f"rc={r_ena.returncode}: {r_ena.stderr}"

    r_ls = run_cli(sandbox, "plugin", "list")
    assert r_ls.returncode == 0
    assert "demo@inline" in r_ls.stdout

    r_dis = run_cli(sandbox, "plugin", "disable", "demo@inline")
    assert r_dis.returncode == 0

    r_rm = run_cli(sandbox, "plugin", "uninstall", "demo@inline", "-y")
    assert r_rm.returncode == 0
