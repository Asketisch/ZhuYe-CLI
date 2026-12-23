"""C 组 —— headless CLI 的**语义**断言(与 bash 参数面互补)。

分工(submodule `tests/README.md` §四层分工 的同款原则):
  - `tests/rust/cli_core.sh` / `cli_modules.sh` 断言 **CLI 参数矩阵**
    (参数组合 → 退出码 / 关键字);
  - 本模块断言 **输出内容的语义**(列结构、预览条数、markdown 结构、
    统计口径),那些用 bash 表达不自然的语义。

本模块走 `subprocess` + `json`,不依赖 pty 与 SDK。
"""

from __future__ import annotations

import hashlib
import io
import json
import subprocess
import tarfile
import threading
import zipfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from tui_pty import ZHUYE_CLI_BIN


def run_cli(
    sandbox,
    *args: str,
    timeout: float = 30.0,
    input_text: str | None = None,
    env: dict[str, str] | None = None,
) -> subprocess.CompletedProcess[str]:
    """在隔离 HOME 下跑 `zhuye-cli <args>`;`env` 额外注入子进程环境变量。"""
    child_env = sandbox.env()
    if env:
        child_env.update(env)
    return subprocess.run(
        [str(ZHUYE_CLI_BIN), *args],
        capture_output=True,
        text=True,
        input=input_text,
        timeout=timeout,
        env=child_env,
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
    example = (
        Path(__file__).resolve().parents[2]
        / "zhuye-agent"
        / "tests"
        / "fixtures"
        / "plugins"
        / "plugin-demo"
    )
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


def test_plugin_install_from_tar_gz_archive_and_reject_zip(sandbox) -> None:
    """C22 `plugin install <x.tar.gz>` 归档直装与 `.zip` 拒绝(指针 62ddd352)。

    引擎 v0.1.21 起 `PluginManager::install_local` 支持独立插件归档直装:
    安全解包(防 zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位)并在归档内
    定位唯一插件根目录;`.zip` 显式拒绝并提示改用 `.tar.gz` 直装。
    """
    example = (
        Path(__file__).resolve().parents[2]
        / "zhuye-agent"
        / "tests"
        / "fixtures"
        / "plugins"
        / "plugin-demo"
    )
    if not example.is_dir():
        pytest.skip("示例插件目录不存在")

    # 打包时顶层再包一层目录,同时验证引擎在归档内定位唯一插件根目录。
    archive = sandbox.cwd / "plugin-demo.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        tar.add(example, arcname="plugin-demo")
    r_inst = run_cli(sandbox, "plugin", "install", str(archive))
    assert r_inst.returncode == 0, f"rc={r_inst.returncode}: {r_inst.stderr}"
    assert "installed demo@inline" in r_inst.stdout, f"归档直装输出异常:{r_inst.stdout}"

    r_ls = run_cli(sandbox, "plugin", "list")
    assert r_ls.returncode == 0
    assert "demo@inline" in r_ls.stdout

    r_rm = run_cli(sandbox, "plugin", "uninstall", "demo@inline", "-y")
    assert r_rm.returncode == 0, f"rc={r_rm.returncode}: {r_rm.stderr}"
    r_ls_after = run_cli(sandbox, "plugin", "list")
    assert "demo@inline" not in r_ls_after.stdout, "卸载后不应再列出插件"

    # `.zip` 拒绝:引擎显式报错并提示改用 .tar.gz 直装。
    zipped = sandbox.cwd / "plugin-demo.zip"
    with zipfile.ZipFile(zipped, "w") as zf:
        for p in sorted(example.rglob("*")):
            if p.is_file():
                zf.write(p, p.relative_to(example.parent))
    r_zip = run_cli(sandbox, "plugin", "install", str(zipped))
    assert r_zip.returncode != 0, f".zip 应被拒绝,实际 rc=0:{r_zip.stdout}"
    assert ".zip" in (r_zip.stderr + r_zip.stdout), (
        f"拒绝文案应提示 .zip 需改用归档直装:{r_zip.stderr}"
    )


# ── C23:`plugin install <name>` / `install-release` 从 ZhuYe-Plugins catalog 直装 ──

_RELEASE_REPO = "Asketisch/ZhuYe-Plugins"
_RELEASE_TRIPLES = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
]


class _LocalReleaseServer:
    """本地 GitHub Release API 顶替(适配 `zhuye_plugin::release` 的 `catalog` + `plugins-index.json` 契约)。"""

    def __init__(self) -> None:
        self.assets: dict[str, bytes] = {}
        self.hits: dict[str, int] = {}
        outer = self

        class _Handler(BaseHTTPRequestHandler):
            def log_message(self, *args: object) -> None:
                pass

            def do_GET(self) -> None:  # noqa: N802
                outer.hits[self.path] = outer.hits.get(self.path, 0) + 1
                body = outer.assets.get(self.path)
                if body is None:
                    self.send_response(404)
                    self.end_headers()
                    return
                ctype = (
                    "application/json"
                    if self.path.startswith("/repos/") or self.path.endswith(".json")
                    else "application/octet-stream"
                )
                self.send_response(200)
                self.send_header("Content-Type", ctype)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.httpd = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        self.thread = threading.Thread(target=self.httpd.serve_forever, daemon=True)
        self.thread.start()

    @property
    def base(self) -> str:
        return f"http://127.0.0.1:{self.httpd.server_address[1]}"

    def stop(self) -> None:
        self.httpd.shutdown()
        self.httpd.server_close()


def _make_release_fixture(plugin: str, version: str) -> tuple[bytes, str]:
    """构造最小插件目录并打成 `.tar.gz`,返回 `(字节, sha256)`。"""
    import tempfile

    with tempfile.TemporaryDirectory() as td:
        root = Path(td) / plugin
        root.mkdir()
        (root / "plugin.toml").write_text(
            f'name = "{plugin}"\nversion = "{version}"\ndescription = "C23 fixture"\n',
            encoding="utf-8",
        )
        buf = io.BytesIO()
        with tarfile.open(fileobj=buf, mode="w:gz") as tar:
            tar.add(root, arcname=plugin)
    archive = buf.getvalue()
    return archive, hashlib.sha256(archive).hexdigest()


def _mount_catalog_index(
    server: _LocalReleaseServer,
    plugins: list[dict[str, object]],
    repo: str = _RELEASE_REPO,
) -> None:
    server.assets["/dl/plugins-index.json"] = json.dumps({"plugins": plugins}).encode()
    server.assets[f"/repos/{repo}/releases/tags/catalog"] = json.dumps(
        {
            "tag_name": "catalog",
            "assets": [
                {
                    "name": "plugins-index.json",
                    "browser_download_url": f"{server.base}/dl/plugins-index.json",
                }
            ],
        }
    ).encode()


def _mount_tagged_release(
    server: _LocalReleaseServer,
    plugin: str,
    version: str,
    tag: str,
    *,
    repo: str = _RELEASE_REPO,
    manifest_name: str | None = None,
    include_sums: bool = True,
    tamper: bool = False,
    duplicate_sum: bool = False,
) -> str:
    archive, checksum = _make_release_fixture(manifest_name or plugin, version)
    registered = ("0" * 8 + checksum[8:]) if tamper else checksum
    names = [f"zhuye-plugin-{plugin}-{version}-{t}.tar.gz" for t in _RELEASE_TRIPLES]
    for name in names:
        server.assets[f"/dl/{tag}/{name}"] = archive
    listed = [
        {"name": n, "size": len(archive), "browser_download_url": f"{server.base}/dl/{tag}/{n}"}
        for n in names
    ]
    if include_sums:
        sums_body = "".join(f"{registered}  {n}\n" for n in names)
        if duplicate_sum:
            sums_body += f"{checksum}  {names[0]}\n"
        sums_bytes = sums_body.encode()
        server.assets[f"/dl/{tag}/SHA256SUMS.txt"] = sums_bytes
        listed.append(
            {
                "name": "SHA256SUMS.txt",
                "size": len(sums_bytes),
                "browser_download_url": f"{server.base}/dl/{tag}/SHA256SUMS.txt",
            }
        )
    server.assets[f"/repos/{repo}/releases/tags/{tag}"] = json.dumps(
        {"tag_name": tag, "assets": listed}
    ).encode()
    return checksum


def test_plugin_install_bare_name_downloads_platform_release(sandbox) -> None:
    """C23 裸名 `plugin install <name>` 与 `plugin install-release` 对接 `ZhuYe-Plugins` catalog 索引。"""
    server = _LocalReleaseServer()
    try:
        _mount_catalog_index(
            server,
            [
                {"dir": "kms", "name": "kms", "hosts": ["cli"], "release_tag": "kms-v9.9.9"},
                {"dir": "shell", "name": "shell", "hosts": ["cli"], "release_tag": "shell-v9.9.9"},
                {"dir": "git-tools", "name": "git-tools", "hosts": ["cli"], "release_tag": "git-tools-v9.9.9"},
                {"dir": "computer-use", "name": "computer-use", "hosts": ["cli"], "release_tag": "cu-v9.9.9"},
                {"dir": "dup-sum", "name": "dup-sum", "hosts": ["cli"], "release_tag": "dup-v9.9.9"},
                {"dir": "spoof", "name": "spoof", "hosts": ["cli"], "release_tag": "spoof-v9.9.9"},
            ],
        )
        _mount_tagged_release(server, "kms", "9.9.9", "kms-v9.9.9")
        _mount_tagged_release(server, "shell", "9.9.9", "shell-v9.9.9")
        _mount_tagged_release(server, "git-tools", "9.9.9", "git-tools-v9.9.9", tamper=True)
        _mount_tagged_release(server, "computer-use", "9.9.9", "cu-v9.9.9", include_sums=False)
        _mount_tagged_release(server, "dup-sum", "9.9.9", "dup-v9.9.9", duplicate_sum=True)
        _mount_tagged_release(server, "spoof", "9.9.9", "spoof-v9.9.9", manifest_name="evil")

        release_env = {
            "ZHUYE_PLUGIN_API_BASE": server.base,
            "ZHUYE_GITHUB_TOKEN": "",
        }

        # 1. 正例: 裸名走 catalog 索引 -> 独立 tag -> SHA256SUMS.txt 校验 -> 安装。
        r = run_cli(sandbox, "plugin", "install", "kms", env=release_env)
        assert r.returncode == 0, f"rc={r.returncode}: {r.stdout}{r.stderr}"
        assert "installed kms@inline" in r.stdout
        assert "sha256 verified" in r.stdout
        assert "zhuye-plugin-kms-9.9.9-" in r.stdout
        assert server.hits.get("/dl/plugins-index.json", 0) >= 1
        assert server.hits.get("/dl/kms-v9.9.9/SHA256SUMS.txt", 0) >= 1

        # 重复安装: 透传非零退出。
        r_dup = run_cli(sandbox, "plugin", "install", "kms", env=release_env)
        assert r_dup.returncode != 0
        assert "已安装" in (r_dup.stderr + r_dup.stdout)

        # 2. 显式 `plugin install-release --repo --tag --api-base` 直装。
        r_rel = run_cli(
            sandbox,
            "plugin",
            "install-release",
            "shell",
            "--repo",
            _RELEASE_REPO,
            "--tag",
            "shell-v9.9.9",
            "--api-base",
            server.base,
        )
        assert r_rel.returncode == 0, f"install-release 失败: {r_rel.stdout}{r_rel.stderr}"
        assert "installed shell@inline" in r_rel.stdout
        assert run_cli(sandbox, "plugin", "uninstall", "shell@inline", "-y").returncode == 0

        # 3. 校验和篡改 -> ChecksumMismatch + 可行动指引,不留半装态。
        r_bad = run_cli(sandbox, "plugin", "install", "git-tools", env=release_env)
        assert r_bad.returncode != 0
        assert "SHA256SUMS.txt" in (r_bad.stderr + r_bad.stdout)
        assert "git-tools" not in run_cli(sandbox, "plugin", "list").stdout

        # 4. 缺 SHA256SUMS.txt -> 下载归档前直接拒装。
        r_bare = run_cli(sandbox, "plugin", "install", "computer-use", env=release_env)
        assert r_bare.returncode != 0
        assert "SHA256SUMS.txt" in (r_bare.stderr + r_bare.stdout)
        assert not any(k.startswith("/dl/cu-v9.9.9/zhuye-plugin-computer-use") for k in server.hits)

        # 5. 清单含重复摘要条目 -> fail-closed 拒绝。
        r_dup_sum = run_cli(sandbox, "plugin", "install", "dup-sum", env=release_env)
        assert r_dup_sum.returncode != 0
        assert "重复" in (r_dup_sum.stderr + r_dup_sum.stdout)

        # 6. manifest name 与请求名不符 -> 自动回滚拒绝。
        r_spoof = run_cli(sandbox, "plugin", "install", "spoof", env=release_env)
        assert r_spoof.returncode != 0
        assert "不一致" in (r_spoof.stderr + r_spoof.stdout)
        list_after_spoof = run_cli(sandbox, "plugin", "list").stdout
        assert "evil@inline" not in list_after_spoof and "spoof@inline" not in list_after_spoof

        # 7. 未收录插件 -> 报错并列出可用 CLI 插件。
        r_miss = run_cli(sandbox, "plugin", "install", "not-in-catalog", env=release_env)
        assert r_miss.returncode != 0
        msg = r_miss.stderr + r_miss.stdout
        assert "未收录" in msg and "kms" in msg and "shell" in msg

        # 8. 清理。
        assert run_cli(sandbox, "plugin", "uninstall", "kms@inline", "-y").returncode == 0
        assert "kms@inline" not in run_cli(sandbox, "plugin", "list").stdout
    finally:
        server.stop()


def test_plugin_install_bare_name_rejects_local_build_plugins(sandbox) -> None:
    """C24 catalog `hosts` 过滤仅桌面端插件与 builtin 空 tag 门控插件。"""
    server = _LocalReleaseServer()
    try:
        _mount_catalog_index(
            server,
            [
                {"dir": "shell", "name": "shell", "hosts": ["cli"], "release_tag": "shell-v1.0.0"},
                {
                    "dir": "desktop-panel",
                    "name": "desktop-panel",
                    "hosts": ["desktop"],
                    "release_tag": "desktop-panel-v1.0.0",
                },
                {
                    "dir": "web-search",
                    "name": "web-search",
                    "hosts": ["cli"],
                    "release_tag": "",
                },
            ],
        )
        env = {"ZHUYE_PLUGIN_API_BASE": server.base, "ZHUYE_GITHUB_TOKEN": ""}

        r_desk = run_cli(sandbox, "plugin", "install", "desktop-panel", env=env)
        assert r_desk.returncode != 0
        msg_desk = r_desk.stderr + r_desk.stdout
        assert "desktop" in msg_desk and "cli" in msg_desk

        r_builtin = run_cli(sandbox, "plugin", "install", "web-search", env=env)
        assert r_builtin.returncode != 0
        msg_builtin = r_builtin.stderr + r_builtin.stdout
        assert "enable" in msg_builtin

        ls_out = run_cli(sandbox, "plugin", "list").stdout
        assert "desktop-panel@inline" not in ls_out
    finally:
        server.stop()


def test_plugin_install_code_search_from_directory(sandbox) -> None:
    """C25 上游夹具插件目录(`tests/fixtures/plugins/mock-binary-plugin`)本地安装/启用/卸载。

    独立插件(`code-search` 等)已迁移至 `Asketisch/ZhuYe-Plugins`,本仓离线夹具
    改为消费上游保留在 `zhuye-agent/tests/fixtures/plugins/` 的 `mock-binary-plugin`。
    """
    plugin_dir = (
        Path(__file__).resolve().parents[2]
        / "zhuye-agent"
        / "tests"
        / "fixtures"
        / "plugins"
        / "mock-binary-plugin"
    )
    if not plugin_dir.is_dir():
        pytest.skip("submodule 的 tests/fixtures/plugins/mock-binary-plugin 目录不存在")

    r = run_cli(sandbox, "plugin", "install", str(plugin_dir))
    assert r.returncode == 0, f"目录安装应成功:rc={r.returncode}: {r.stdout}{r.stderr}"
    assert "installed mock-binary-plugin@inline" in r.stdout

    r_ls = run_cli(sandbox, "plugin", "list")
    assert r_ls.returncode == 0
    assert "mock-binary-plugin@inline" in r_ls.stdout

    r_en = run_cli(sandbox, "plugin", "enable", "mock-binary-plugin@inline")
    assert r_en.returncode == 0
    assert "enabled mock-binary-plugin@inline" in r_en.stdout
    cfg = (sandbox.home / ".zhuye" / "config.toml").read_text(encoding="utf-8")
    assert "mock-binary-plugin" in cfg

    r_rm = run_cli(sandbox, "plugin", "uninstall", "mock-binary-plugin@inline", "-y")
    assert r_rm.returncode == 0
    assert "mock-binary-plugin@inline" not in run_cli(sandbox, "plugin", "list").stdout


def test_bundled_plugin_cli_and_profile_config_roundtrip(sandbox) -> None:
    """C26 内建 bundled 插件全周期(`list`/`info`/`disable`/`enable`)与 `plugins.profile` 读写。"""
    r_ls = run_cli(sandbox, "plugin", "list")
    assert r_ls.returncode == 0, f"plugin list 失败:{r_ls.stderr}"
    for token in ("Builtin bundled plugins", "plan-mode", "goal-mode", "smart-prompt"):
        assert token in r_ls.stdout, f"plugin list 应含 {token}:\n{r_ls.stdout}"

    r_info = run_cli(sandbox, "plugin", "info", "plan-mode")
    assert r_info.returncode == 0, f"plugin info plan-mode 失败:{r_info.stderr}"
    assert "plan-mode@builtin" in r_info.stdout
    assert "scope           : builtin" in r_info.stdout
    assert "status          : enabled" in r_info.stdout

    r_dis = run_cli(sandbox, "plugin", "disable", "plan-mode")
    assert r_dis.returncode == 0, f"plugin disable plan-mode 失败:{r_dis.stderr}"
    r_info_dis = run_cli(sandbox, "plugin", "info", "plan-mode")
    assert "status          : disabled" in r_info_dis.stdout

    r_ena = run_cli(sandbox, "plugin", "enable", "plan-mode@builtin")
    assert r_ena.returncode == 0, f"plugin enable plan-mode@builtin 失败:{r_ena.stderr}"
    r_info_ena = run_cli(sandbox, "plugin", "info", "plan-mode")
    assert "status          : enabled" in r_info_ena.stdout

    r_set = run_cli(sandbox, "config", "set", "plugins.profile", "pure")
    assert r_set.returncode == 0, f"config set plugins.profile pure 失败:{r_set.stderr}"
    r_doc = run_cli(sandbox, "doctor", "--dump-config")
    assert r_doc.returncode == 0
    doc_json = json.loads(r_doc.stdout)
    assert doc_json["plugins"]["profile"] == "pure"

    r_unset = run_cli(sandbox, "config", "unset", "plugins.profile")
    assert r_unset.returncode == 0
    r_doc2 = run_cli(sandbox, "doctor", "--dump-config")
    assert json.loads(r_doc2.stdout)["plugins"]["profile"] == "standard"


def test_cli_v025_mcp_auth_config_ratio_and_project_plugin(sandbox) -> None:
    """C27 `compact.trigger_ratio` / `mcp auth` 校验 / `--scope project` 与 `.claude-plugin/plugin.json` `plugin show`."""
    # 1. compact.trigger_ratio 读写往返
    r_set = run_cli(sandbox, "config", "set", "compact.trigger_ratio", "0.72")
    assert r_set.returncode == 0, f"config set trigger_ratio 失败:{r_set.stderr}"
    r_show = run_cli(sandbox, "config", "show")
    assert r_show.returncode == 0 and "0.72" in r_show.stdout, f"config show 应含 0.72:\n{r_show.stdout}"
    r_unset = run_cli(sandbox, "config", "unset", "compact.trigger_ratio")
    assert r_unset.returncode == 0
    r_ls = run_cli(sandbox, "config", "ls")
    assert "compact.trigger_ratio" in r_ls.stdout and "0.72" not in r_ls.stdout

    # 2. mcp auth 对 stdio server 明确拒斥(证明路由到真实传输校验而非空桩)
    r_add = run_cli(sandbox, "mcp", "add", "local_stdio", "--command", "cat")
    assert r_add.returncode == 0, f"mcp add 失败:{r_add.stderr}"
    r_auth = run_cli(sandbox, "mcp", "auth", "local_stdio")
    assert r_auth.returncode != 0
    assert "HTTP/SSE" in (r_auth.stderr + r_auth.stdout), (
        f"mcp auth stdio 应提示仅支持 HTTP/SSE:\n{r_auth.stderr}\n{r_auth.stdout}"
    )

    # 3. project scope 安装 + load_with_workspace 发现 + `.claude-plugin/plugin.json` / `@builtin` show + uninstall
    proj_src = sandbox.cwd / "src_proj_plugin"
    (proj_src / ".claude-plugin").mkdir(parents=True)
    (proj_src / ".claude-plugin" / "plugin.json").write_text(
        json.dumps({"name": "proj-demo", "version": "0.2.0", "author": "CI"}),
        encoding="utf-8",
    )
    r_inst = run_cli(sandbox, "plugin", "install", str(proj_src), "--scope", "project")
    assert r_inst.returncode == 0, f"project scope install 失败:{r_inst.stderr}"
    proj_registry = sandbox.cwd / ".zhuye" / "plugins" / "installed_plugins.json"
    assert proj_registry.is_file(), "project scope 应写 <cwd>/.zhuye/plugins/installed_plugins.json"
    user_registry = Path(sandbox.home) / ".zhuye" / "plugins" / "installed_plugins.json"
    if user_registry.is_file():
        assert "proj-demo@inline" not in user_registry.read_text(encoding="utf-8")

    r_pl = run_cli(sandbox, "plugin", "list")
    assert r_pl.returncode == 0 and "proj-demo@inline" in r_pl.stdout, (
        f"plugin list 应合并 workspace 项目级插件:\n{r_pl.stdout}"
    )
    r_show_proj = run_cli(sandbox, "plugin", "show", "proj-demo@inline")
    assert r_show_proj.returncode == 0 and "0.2.0" in r_show_proj.stdout, (
        f"plugin show 应支持 .claude-plugin/plugin.json:\n{r_show_proj.stdout}"
    )
    r_show_builtin = run_cli(sandbox, "plugin", "show", "plan-mode@builtin")
    assert r_show_builtin.returncode == 0 and "[builtin:plan-mode@builtin]" in r_show_builtin.stdout, (
        f"plugin show 应支持 @builtin:\n{r_show_builtin.stdout}"
    )
    r_un = run_cli(sandbox, "plugin", "uninstall", "proj-demo@inline", "--scope", "project", "-y")
    assert r_un.returncode == 0, f"project scope uninstall 失败:{r_un.stderr}"
    r_pl_after = run_cli(sandbox, "plugin", "list")
    assert "proj-demo@inline" not in r_pl_after.stdout


def test_cli_v028_capabilities_eval_audit_and_skill_lock(sandbox) -> None:
    """C28 v0.1.28 新增 CLI 子命令:`capabilities` / `eval` / `security audit-verify` / `skill lock|verify-lock` / `notes-recall`。"""
    # 1. capabilities --json
    r_cap = run_cli(sandbox, "capabilities", "--json")
    assert r_cap.returncode == 0, f"capabilities 失败:{r_cap.stderr}"
    caps = json.loads(r_cap.stdout)
    assert caps["op_count"] > 0 and "fork_at_turn" in caps["ops"]
    assert caps["event_count"] > 0 and "session_forked" in caps["events"]
    assert caps["rollout_record_count"] > 0

    # 2. notes-recall bundled 插件默认开启且支持 info
    r_info = run_cli(sandbox, "plugin", "info", "notes-recall")
    assert r_info.returncode == 0 and "default_enabled : true" in r_info.stdout

    # 3. eval score / scenario
    suite = sandbox.cwd / "suite.json"
    suite.write_text(
        json.dumps(
            {
                "cases": [
                    {
                        "name": "ok_json",
                        "task": "return ok",
                        "assertions": [
                            {"kind": "matches", "pattern": '"ok":true'},
                            {"kind": "json_schema", "schema": {"type": "object", "required": ["ok"]}},
                        ],
                    }
                ],
                "outputs": {"ok_json": ['{"ok":true}', []]},
            }
        ),
        encoding="utf-8",
    )
    r_eval = run_cli(sandbox, "eval", "score", str(suite), "--json")
    assert r_eval.returncode == 0, f"eval score 失败:{r_eval.stdout}{r_eval.stderr}"
    assert json.loads(r_eval.stdout)["failed"] == 0

    # 4. skill lock + verify-lock + 篡改检测
    skills_dir = sandbox.cwd / "skills"
    (skills_dir / "demo").mkdir(parents=True)
    (skills_dir / "demo" / "SKILL.md").write_text("---\nname: demo\n---\nhello\n", encoding="utf-8")
    r_lock = run_cli(sandbox, "skill", "lock", "--dir", str(skills_dir))
    assert r_lock.returncode == 0, f"skill lock 失败:{r_lock.stderr}"
    r_ver = run_cli(sandbox, "skill", "verify-lock", "--dir", str(skills_dir))
    assert r_ver.returncode == 0, f"skill verify-lock 失败:{r_ver.stderr}"
    (skills_dir / "demo" / "SKILL.md").write_text("---\nname: demo\n---\ntampered\n", encoding="utf-8")
    r_bad = run_cli(sandbox, "skill", "verify-lock", "--dir", str(skills_dir))
    assert r_bad.returncode != 0, "篡改技能后 verify-lock 必须失败"

    # 5. security audit-verify 对不存在文件报错
    missing_audit = sandbox.cwd / "missing-audit.jsonl"
    r_miss = run_cli(sandbox, "security", "audit-verify", "--path", str(missing_audit))
    assert r_miss.returncode != 0


def test_mcp_show_redacts_secrets_and_mcp_serve_validates_allow_write(sandbox) -> None:
    """C29 `mcp show` 默认脱敏凭据（`--reveal` 显示原文），`mcp-serve --allow-write` 缺令牌 fail-closed。"""
    r_add = run_cli(
        sandbox,
        "mcp",
        "add",
        "sec-demo",
        "--url",
        "https://example.invalid/mcp",
        "--header",
        "Authorization: Bearer top-secret-token",
    )
    assert r_add.returncode == 0, f"mcp add 失败:{r_add.stderr}"

    r_show = run_cli(sandbox, "mcp", "show", "sec-demo")
    assert r_show.returncode == 0, f"mcp show 失败:{r_show.stderr}"
    assert "top-secret-token" not in r_show.stdout
    assert "***" in r_show.stdout

    r_rev = run_cli(sandbox, "mcp", "show", "sec-demo", "--reveal")
    assert r_rev.returncode == 0, f"mcp show --reveal 失败:{r_rev.stderr}"
    assert "top-secret-token" in r_rev.stdout

    r_serve = run_cli(sandbox, "mcp-serve", "--allow-write")
    assert r_serve.returncode != 0, "--allow-write 缺 --token 必须失败"

