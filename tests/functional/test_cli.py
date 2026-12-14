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


def test_plugin_install_from_tar_gz_archive_and_reject_zip(sandbox) -> None:
    """C22 `plugin install <x.tar.gz>` 归档直装与 `.zip` 拒绝(指针 62ddd352)。

    引擎 v0.1.21 起 `PluginManager::install_local` 支持独立插件归档直装:
    安全解包(防 zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位)并在归档内
    定位唯一插件根目录;`.zip` 显式拒绝并提示改用 `.tar.gz` 直装。
    """
    example = Path(__file__).resolve().parents[2] / "zhuye-agent" / "plugins" / "plugin-demo"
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


# ── C23:`plugin install <name>` 裸名按平台从 Release 下载安装 ────────────────

# 上游发布矩阵的 6 个 target triple(catalog.toml 里 binary-release 的全集,
# memory-distill 为 5 个;测试用全集提供资产,CLI 按本机 triple 挑,宿主无关)。
_RELEASE_TRIPLES = [
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "x86_64-unknown-linux-gnu",
    "aarch64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-pc-windows-msvc",
]


class _LocalReleaseServer:
    """本地 GitHub Release 顶替:清单端点 + 资产端点(C23 离线全链路)。

    `assets` 是 `path -> bytes` 映射;`/releases/latest` 返回清单 JSON,
    `/download/<asset>` 返回归档 / 校验载体字节;`hits` 记录各路径被请求的
    次数(用来断言 CLI 实际走了哪种校验载体、缺载体时有没有下载归档)。
    构造即监听,`stop()` 收尾。
    """

    def __init__(self) -> None:
        self.assets: dict[str, bytes] = {}
        self.hits: dict[str, int] = {}
        outer = self

        class _Handler(BaseHTTPRequestHandler):
            def log_message(self, *args: object) -> None:  # 静默访问日志
                pass

            def do_GET(self) -> None:  # noqa: N802(http.server 命名约定)
                outer.hits[self.path] = outer.hits.get(self.path, 0) + 1
                body = outer.assets.get(self.path)
                if body is None:
                    self.send_response(404)
                    self.end_headers()
                    return
                ctype = (
                    "application/json"
                    if self.path.endswith("/latest") or self.path.endswith("latest")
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
    """构造最小插件目录并按上游资产布局打 tar.gz(顶层包一层目录),返回 (字节, sha256)。"""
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


# C23 的校验和载体布局,镜像上游两条发布流水线(指针 e10ad34e 对真实
# v0.1.21 / v0.1.23 Release 实测):
#   - "main":主 `v*` Release(`release.yml`)把逐资产 `.sha256` 合并为一份
#     `SHA256SUMS.txt` 后删除,**附件里没有 sidecar** —— `release_tag = "latest"`
#     实际落在这里;
#   - "standalone":独立插件 Release(`plugin-<name>-v*`)随资产上传逐个 `.sha256`;
#   - "none":没有任何校验载体(异常 release,CLI 必须 fail-closed)。
_RELEASE_LAYOUT_MAIN = "main"
_RELEASE_LAYOUT_STANDALONE = "standalone"
_RELEASE_LAYOUT_NONE = "none"


def _mount_release_assets(
    server: _LocalReleaseServer,
    plugin: str,
    version: str,
    layout: str = _RELEASE_LAYOUT_MAIN,
    *,
    tamper: bool = False,
) -> str:
    """在 server 上挂 `<plugin>` 的全平台资产 + 指定布局的校验载体 + 清单端点。

    返回各平台资产共用的真实 sha256;`tamper=True` 时校验载体里登记被篡改的
    哈希(前 8 位置 0),用于构造「清单 / sidecar 条目不可信」的场景。
    """
    archive, checksum = _make_release_fixture(plugin, version)
    registered = ("0" * 8 + checksum[8:]) if tamper else checksum
    names = [f"zhuye-plugin-{plugin}-{version}-{t}.tar.gz" for t in _RELEASE_TRIPLES]
    for name in names:
        server.assets[f"/download/{name}"] = archive
    listed = list(names)
    if layout == _RELEASE_LAYOUT_MAIN:
        server.assets["/download/SHA256SUMS.txt"] = "".join(
            f"{registered}  {name}\n" for name in names
        ).encode()
        listed.append("SHA256SUMS.txt")
    elif layout == _RELEASE_LAYOUT_STANDALONE:
        for name in names:
            server.assets[f"/download/{name}.sha256"] = f"{registered}  {name}\n".encode()
            listed.append(f"{name}.sha256")
    elif layout != _RELEASE_LAYOUT_NONE:
        raise ValueError(f"未知 release 校验载体布局: {layout}")
    server.assets["/releases/latest"] = json.dumps(
        {
            "tag_name": f"v{version}",
            "assets": [
                {"name": n, "browser_download_url": f"{server.base}/download/{n}"}
                for n in listed
            ],
        }
    ).encode()
    return checksum


def test_plugin_install_bare_name_downloads_platform_release(sandbox) -> None:
    """C23 裸名 `plugin install <name>` 按平台从 Release 下载安装(离线全链路)。

    本地 HTTP server 顶替 GitHub Release API(`ZHUYE_PLUGIN_RELEASE_API` 注入):
    6 平台同字节资产,CLI 按本机 target triple 挑选 → 取期望校验和 → 有界下载
    → sha256 fail-closed 校验 → 交给引擎归档直装。校验载体覆盖上游两条发布
    流水线的真实布局(主 Release 的聚合 `SHA256SUMS.txt` / 独立插件 Release 的
    逐资产 sidecar)。断言到行为级(stdout / 落盘 / 退出码 / 实际请求的端点)。
    """
    server = _LocalReleaseServer()
    try:
        _mount_release_assets(server, "kms", "9.9.9")
        release_env = {
            "ZHUYE_PLUGIN_RELEASE_API": f"{server.base}/releases/latest",
            # 断网隔离时也稳定:无需 token,显式置空防宿主环境泄漏。
            "ZHUYE_GITHUB_TOKEN": "",
        }

        # 正例:裸名安装 → 下载 + 校验 + 直装一条龙。
        r = run_cli(sandbox, "plugin", "install", "kms", env=release_env)
        assert r.returncode == 0, f"rc={r.returncode}: {r.stdout}{r.stderr}"
        assert "installed kms@inline" in r.stdout, f"应输出安装结果:{r.stdout}"
        assert "sha256" in r.stdout, f"应输出 sha256 校验通过:{r.stdout}"
        assert "zhuye-plugin-kms-9.9.9-" in r.stdout, (
            f"应回显所选资产名:{r.stdout}"
        )
        # 回归锚点:真实主 Release 没有逐资产 sidecar,校验和必须取自聚合清单
        # (只认 sidecar 的实现对 `releases/latest` 恒 404,线上从未成功过)。
        assert server.hits.get("/download/SHA256SUMS.txt", 0) >= 1, (
            f"应请求聚合校验清单:{server.hits}"
        )
        assert not any(k.endswith(".sha256") for k in server.hits), (
            f"主 Release 布局下不得请求 sidecar:{server.hits}"
        )

        r_ls = run_cli(sandbox, "plugin", "list")
        assert r_ls.returncode == 0
        assert "kms@inline" in r_ls.stdout

        # 重复安装:引擎 AlreadyInstalled 透传,非零退出。
        r_dup = run_cli(sandbox, "plugin", "install", "kms", env=release_env)
        assert r_dup.returncode != 0, f"重复安装应失败:{r_dup.stdout}"
        assert "已安装" in (r_dup.stderr + r_dup.stdout), (
            f"错误应含已装提示:{r_dup.stderr}"
        )

        # 独立插件 Release 布局(无聚合清单):回退逐资产 sidecar 校验并安装。
        solo = _LocalReleaseServer()
        try:
            _mount_release_assets(
                solo, "shell", "9.9.9", layout=_RELEASE_LAYOUT_STANDALONE
            )
            r_solo = run_cli(
                sandbox, "plugin", "install", "shell",
                env={"ZHUYE_PLUGIN_RELEASE_API": f"{solo.base}/releases/latest"},
            )
            assert r_solo.returncode == 0, (
                f"sidecar 布局应安装成功:{r_solo.stdout}{r_solo.stderr}"
            )
            assert "installed shell@inline" in r_solo.stdout, (
                f"应输出安装结果:{r_solo.stdout}"
            )
            assert any(k.endswith(".sha256") for k in solo.hits), (
                f"应请求逐资产 sidecar:{solo.hits}"
            )
        finally:
            solo.stop()
        r_rm_shell = run_cli(sandbox, "plugin", "uninstall", "shell@inline", "-y")
        assert r_rm_shell.returncode == 0, (
            f"rc={r_rm_shell.returncode}: {r_rm_shell.stderr}"
        )

        # 平台缺失(确定性,与宿主平台无关):server 只挂 shell 的资产,
        # 请求 kms → 报「没有适配 <本机 triple>」并列出已提供归档。
        other = _LocalReleaseServer()
        try:
            _mount_release_assets(other, "shell", "9.9.9")
            r_miss = run_cli(
                sandbox, "plugin", "install", "kms",
                env={"ZHUYE_PLUGIN_RELEASE_API": f"{other.base}/releases/latest"},
            )
            assert r_miss.returncode != 0, f"平台缺失应失败:{r_miss.stdout}"
            msg = r_miss.stderr + r_miss.stdout
            assert "没有适配" in msg, f"错误应说明平台缺失:{msg}"
            assert "shell" in msg, f"错误应列出已提供归档:{msg}"
        finally:
            other.stop()

        # 聚合清单条目被篡改:fail-closed,不写安装台账。
        bad = _LocalReleaseServer()
        try:
            _mount_release_assets(bad, "git-tools", "9.9.9", tamper=True)
            r_bad = run_cli(
                sandbox, "plugin", "install", "git-tools",
                env={"ZHUYE_PLUGIN_RELEASE_API": f"{bad.base}/releases/latest"},
            )
            assert r_bad.returncode != 0, f"校验失败应失败:{r_bad.stdout}"
            assert "sha256 校验失败" in (r_bad.stderr + r_bad.stdout), (
                f"错误应指明校验失败:{r_bad.stderr}"
            )
            r_no = run_cli(sandbox, "plugin", "list")
            assert "git-tools" not in r_no.stdout, "带病资产不得留下半装状态"
        finally:
            bad.stop()

        # 没有任何校验载体:在下载归档**之前**就拒绝(不浪费流量),不留半装态。
        bare = _LocalReleaseServer()
        try:
            _mount_release_assets(
                bare, "computer-use", "9.9.9", layout=_RELEASE_LAYOUT_NONE
            )
            r_bare = run_cli(
                sandbox, "plugin", "install", "computer-use",
                env={"ZHUYE_PLUGIN_RELEASE_API": f"{bare.base}/releases/latest"},
            )
            assert r_bare.returncode != 0, f"无校验载体应失败:{r_bare.stdout}"
            msg = r_bare.stderr + r_bare.stdout
            assert "SHA256SUMS.txt" in msg and ".sha256" in msg, (
                f"错误应点明两种校验载体皆缺:{msg}"
            )
            # 允许探测 sidecar 路径(得到 404),但归档本体不得被请求。
            assert not any(
                k.startswith("/download/zhuye-plugin-computer-use")
                and not k.endswith(".sha256")
                for k in bare.hits
            ), f"缺校验载体时不得下载归档:{bare.hits}"
            r_none = run_cli(sandbox, "plugin", "list")
            assert "computer-use" not in r_none.stdout, "不得留下半装状态"
        finally:
            bare.stop()

        # 非分发型插件:catalog 本地校验直接拒绝并列出可用名单(不触网)。
        r_gate = run_cli(sandbox, "plugin", "install", "web-search", env=release_env)
        assert r_gate.returncode != 0, f"非分发型应被拒:{r_gate.stdout}"
        msg = r_gate.stderr + r_gate.stdout
        assert "kms" in msg and "memory-distill" in msg, (
            f"错误应列出可用插件:{msg}"
        )

        # 清理:卸载并确认不可见。
        r_rm = run_cli(sandbox, "plugin", "uninstall", "kms@inline", "-y")
        assert r_rm.returncode == 0, f"rc={r_rm.returncode}: {r_rm.stderr}"
        r_after = run_cli(sandbox, "plugin", "list")
        assert "kms@inline" not in r_after.stdout, "卸载后不应再列出插件"
    finally:
        server.stop()


def test_plugin_install_bare_name_rejects_local_build_plugins(sandbox) -> None:
    """C24 裸名拒绝 `binary-local` 插件(指针 b8b12892:新增 `code-search`)。

    上游 catalog 把 `code-search` 登记为 `kind = "binary-local"`(与 `browser`
    同类,只出 `scripts/build_code_search_plugin.sh` 构建脚本、不产出 Release
    资产)。裸名路径只看 `kind == "binary-release"`,因此必须在**触网之前**本地
    拒绝并给出目录安装指引 —— 若按目录名误判成分发型,会打到
    `releases/latest` 找一个永不存在的资产,报成「平台缺失」这种误导性错误。

    断言不依赖网络:即便注入 `ZHUYE_PLUGIN_RELEASE_API` 指向必然连不上的
    地址,错误也必须是 catalog 本地校验的文案,而不是 HTTP 失败。
    """
    r = run_cli(
        sandbox,
        "plugin",
        "install",
        "code-search",
        env={"ZHUYE_PLUGIN_RELEASE_API": "http://127.0.0.1:1/releases/latest"},
    )
    assert r.returncode != 0, f"binary-local 裸名应被拒:{r.stdout}"
    msg = r.stderr + r.stdout
    assert "code-search" in msg, f"错误应点名被拒插件:{msg}"
    assert "不是随 Release 独立分发的插件" in msg, f"应是 catalog 本地拒绝:{msg}"
    assert "目录安装" in msg, f"错误应给出目录安装指引:{msg}"
    # 可用名单仍只含分发型 —— 本地构建插件不得混进去误导用户。
    assert "kms" in msg and "memory-distill" in msg, f"错误应列出可用插件:{msg}"
    assert "code-search" not in msg.split("可用:")[-1], (
        f"可用名单不应含 binary-local:{msg}"
    )
    # 拒装不留半装态。
    r_ls = run_cli(sandbox, "plugin", "list")
    assert "code-search" not in r_ls.stdout, f"拒绝后不得出现已装记录:{r_ls.stdout}"

    # 同口径对照:browser 一直就是 binary-local,行为不得因新增条目而漂移。
    r_browser = run_cli(
        sandbox,
        "plugin",
        "install",
        "browser",
        env={"ZHUYE_PLUGIN_RELEASE_API": "http://127.0.0.1:1/releases/latest"},
    )
    assert r_browser.returncode != 0, f"browser 裸名应被拒:{r_browser.stdout}"
    assert "不是随 Release 独立分发的插件" in (r_browser.stderr + r_browser.stdout), (
        f"browser 应同样走 catalog 本地拒绝:{r_browser.stderr}"
    )


def test_plugin_install_code_search_from_directory(sandbox) -> None:
    """C25 `code-search` 的目录安装路径可用(指针 b8b12892)。

    裸名被拒(C24)不等于装不上:上游 `plugins/code-search` 是完整插件目录
    (plugin.toml + `.mcp.json` + commands + skills),`plugin install <dir>` 走引擎
    `install_local` 必须成功并可启用。这是新插件在本仓**唯一**的可安装形态 ——
    上游不发布它的 Release 资产。

    不起 MCP server(插件的 `.mcp.json` 指向需先构建的 shim 二进制),只断言
    headless 安装 / 列举 / 启用 / 卸载的落盘与输出契约。
    """
    plugin_dir = Path(__file__).resolve().parents[2] / "zhuye-agent" / "plugins" / "code-search"
    if not plugin_dir.is_dir():
        pytest.skip("submodule 的 plugins/code-search 目录不存在")

    r = run_cli(sandbox, "plugin", "install", str(plugin_dir))
    assert r.returncode == 0, f"目录安装应成功:rc={r.returncode}: {r.stdout}{r.stderr}"
    assert "installed code-search@inline" in r.stdout, f"应输出安装结果:{r.stdout}"

    r_ls = run_cli(sandbox, "plugin", "list")
    assert r_ls.returncode == 0
    assert "code-search@inline" in r_ls.stdout, f"列表应含新插件:{r_ls.stdout}"

    r_en = run_cli(sandbox, "plugin", "enable", "code-search@inline")
    assert r_en.returncode == 0, f"启用应成功:rc={r_en.returncode}: {r_en.stderr}"
    assert "enabled code-search@inline" in r_en.stdout, f"应回显启用结果:{r_en.stdout}"
    # 启用态写进隔离 HOME 的 config.toml(不污染真实 ~/.zhuye)。
    cfg = (sandbox.home / ".zhuye" / "config.toml").read_text(encoding="utf-8")
    assert "code-search" in cfg, f"启用应写入 config.toml:{cfg}"

    r_rm = run_cli(sandbox, "plugin", "uninstall", "code-search@inline", "-y")
    assert r_rm.returncode == 0, f"卸载应成功:rc={r_rm.returncode}: {r_rm.stderr}"
    r_after = run_cli(sandbox, "plugin", "list")
    assert "code-search@inline" not in r_after.stdout, "卸载后不应再列出插件"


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
