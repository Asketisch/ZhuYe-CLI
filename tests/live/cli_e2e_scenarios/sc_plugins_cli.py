"""sc_plugins_cli.py —— 插件加载/门控与 TUI→6 大 Headless CLI 子命令串联场景。

覆盖：
- `plugin_slash_and_gates`：在隔离 `$ZHUYE_HOME/plugins/` 预装本地插件 `e2e@inline`
  并启用 `[plugins] enabled_plugins = ["e2e@inline"]`、同时禁用门控插件
  `disabled_plugins = ["notebook"]` → 验证 `Plugin 'e2e@inline' loaded` 通知、
  `/plugin` overlay 展示、插件斜杠命令 `/e2e:hello` 提交不被拦截、且 `notebook`
  门控工具从注册表剔除；
- `cli_headless_full_chain`：先通过真实 TUI 回合产出主会话 + `call_explorer`
  子会话血缘 + `preference(observe)` 待确认记录 + telemetry traces，再在同一隔离
  沙箱下串联验收 `zhuye-cli` 全部 6 大 Headless CLI 子命令：
  `session` / `traces` / `preference` / `discussion` / `security` / `workspace`。
"""

from __future__ import annotations

import json
import os
import re
import subprocess
from pathlib import Path

import cli_e2e_lib as lib
from tui_gateway import make_aux_intercept

PLUGIN_ID = "e2e@inline"
CLI_CHILD_MARKER = "E2E_CLI_CHILD_OK"
CLI_PARENT_MARKER = "E2E_CLI_PARENT_OK"
CLI_PREF_KEY = "e2e_cli_style"


def _stage_inline_plugin(zhuye_home: str) -> Path:
    """在隔离 `$ZHUYE_HOME/plugins/` 下安装轻量测试插件 `e2e@inline`（commands + skills）。"""
    plugins_root = Path(zhuye_home) / "plugins"
    install_dir = plugins_root / "cache" / "inline" / "e2e" / "0.1.0"
    (install_dir / "commands").mkdir(parents=True, exist_ok=True)
    (install_dir / "skills" / "guide").mkdir(parents=True, exist_ok=True)

    (install_dir / "plugin.toml").write_text(
        'name = "e2e"\n'
        'version = "0.1.0"\n'
        'description = "ZhuYe-CLI 全链路测试插件"\n'
        'commands = "./commands"\n'
        'skills = "./skills"\n',
        encoding="utf-8",
    )
    (install_dir / "commands" / "hello.md").write_text(
        "请只回复这串标记：E2E_PLUGIN_CMD_OK ($ARGUMENTS)\n",
        encoding="utf-8",
    )
    (install_dir / "skills" / "guide" / "SKILL.md").write_text(
        "---\nname: guide\ndescription: E2E 测试技能\n---\nE2E_PLUGIN_SKILL_BODY\n",
        encoding="utf-8",
    )

    installed = {
        "version": 2,
        "plugins": {
            PLUGIN_ID: [
                {
                    "scope": "user",
                    "install_path": str(install_dir),
                    "version": "0.1.0",
                    "installed_at": "2026-01-01T00:00:00Z",
                    "last_updated": "2026-01-01T00:00:00Z",
                }
            ]
        },
    }
    (plugins_root / "installed_plugins.json").write_text(
        json.dumps(installed, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )
    return install_dir


# ── 1) plugin_slash_and_gates ───────────────────────────────────────────────


def _gw_plugin_slash_gates(_params: dict) -> list[dict]:
    return [
        {"type": "tool_call", "name": "tool_search", "args": {"query": "notebook"}},
        {"type": "text", "text": "已确认 notebook 工具未注册。"},
        {"type": "text", "text": "E2E_PLUGIN_CMD_OK"},
    ]


def run_plugin_slash_and_gates(cx: lib.Ctx) -> None:
    """插件挂载通知、`/plugin` overlay、`/e2e:hello` 命令注入与门控插件禁用校验。"""
    env = cx.env(plugins=[PLUGIN_ID], disabled_plugins=["notebook"])
    _stage_inline_plugin(env.zhuye_home)

    with cx.tui(env) as driver:
        try:
            driver.wait_screen(f"Plugin '{PLUGIN_ID}' loaded", timeout=30.0)
            cx.checks.add(f"启动通知展示 Plugin '{PLUGIN_ID}' loaded", True)
        except lib.WaitTimeout as e:
            cx.checks.add(f"启动通知展示 Plugin '{PLUGIN_ID}' loaded", False, str(e))

        driver.send_slash("/plugin")
        try:
            p_screen = driver.wait_screen("Installed Plugins", timeout=20.0)
            cx.checks.add(
                "/plugin 浮层列出插件及版本/启用状态",
                PLUGIN_ID in p_screen and "0.1.0" in p_screen and "enabled" in p_screen,
                "overlay 缺少插件 id/版本/enabled 标识",
            )
            driver.s.key("esc")
        except lib.WaitTimeout as e:
            cx.checks.add("/plugin 浮层列出插件及版本/启用状态", False, str(e))

        s1 = driver.turn(
            cx.p("prompt") or "请用 tool_search 搜索名为 notebook 的工具。",
            timeout=cx.timeout(),
        )
        if cx.gateway and env.gateway is not None:
            tool_names = [
                t.get("function", {}).get("name") or t.get("name")
                for t in (env.gateway.requests[0].get("tools") or [])
            ]
            cx.checks.add(
                "disabled_plugins=['notebook'] 从工具注册表剔除 notebook 工具",
                "notebook_edit" not in tool_names and "No tools matched" in s1,
                f"tool_names_sample={tool_names[:10]}",
            )
        else:
            cx.checks.add("门控禁用环境下工具查询回合正常收尾", True)

        # 验证插件注入斜杠命令 `/e2e:hello` 可正常提交不被未知命令拦截。
        s2 = driver.turn("/e2e:hello world", timeout=cx.timeout(), check_echo=False)
        cx.checks.add(
            "插件斜杠命令 /e2e:hello 正常提交(无 Unrecognized 拦截)",
            "Unrecognized" not in s2 and ("E2E_PLUGIN_CMD_OK" in s2 or "/e2e:hello" in s2),
            "插件斜杠命令未正常提交",
        )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 2) cli_headless_full_chain ──────────────────────────────────────────────


def _gw_cli_full_chain(_params: dict) -> list[dict]:
    return [
        {
            "type": "tool_call",
            "name": "preference",
            "args": {
                "action": "observe",
                "key": CLI_PREF_KEY,
                "value": "bullet_points",
                "evidence": "CLI 全家桶测试记录偏好",
            },
        },
        {"type": "tool_call", "name": "call_explorer", "args": {"prompt": "核查 README"}},
        {"type": "text", "text": CLI_CHILD_MARKER},
        {"type": "text", "text": CLI_PARENT_MARKER},
    ]


def _discussion_router(request: dict, _req_no: int) -> list[dict] | None:
    # 让 discussion run 期间的模型调用快速产出共识并结束：
    # 首次仅在 tools Schema 中出现 finish_discussion 时调用一次工具；
    # 工具结果已进入 messages 后改回纯文本，避免重复调工具耗尽 32 步迭代预算。
    blob = json.dumps(request, ensure_ascii=False)
    if "finish_discussion" not in blob:
        return None
    msgs_blob = json.dumps(request.get("messages") or [], ensure_ascii=False)
    if "finish_discussion" in msgs_blob:
        return [{"type": "text", "text": "讨论已达成共识并结束。"}]
    return [{"type": "tool_call", "name": "finish_discussion", "args": {"summary": "达成共识"}}]


def _create_bare_git_remote(work: str) -> str:
    """在临时目录构造离线本地裸仓库，供 `workspace clone` 验收使用。"""
    seed = os.path.join(work, "git-seed")
    bare = os.path.join(work, "remote-repo.git")
    os.makedirs(seed, exist_ok=True)
    with open(os.path.join(seed, "HELLO.txt"), "w", encoding="utf-8") as f:
        f.write("WORKSPACE_CLONE_MARKER\n")
    git_env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "zhuye-e2e",
        "GIT_AUTHOR_EMAIL": "zhuye-e2e@example.com",
        "GIT_COMMITTER_NAME": "zhuye-e2e",
        "GIT_COMMITTER_EMAIL": "zhuye-e2e@example.com",
    }
    subprocess.run(["git", "init", "-b", "main"], cwd=seed, env=git_env, check=True, capture_output=True)
    subprocess.run(["git", "add", "HELLO.txt"], cwd=seed, env=git_env, check=True, capture_output=True)
    subprocess.run(["git", "commit", "-m", "init"], cwd=seed, env=git_env, check=True, capture_output=True)
    subprocess.run(["git", "clone", "--bare", seed, bare], cwd=work, env=git_env, check=True, capture_output=True)
    return bare


def run_cli_headless_full_chain(cx: lib.Ctx) -> None:
    """TUI 真落盘数据 → 全量串联 6 大 Headless CLI 子命令验收。"""
    env = cx.env(
        setup=lambda ws: cx.write_file(ws, "README.md", "# Headless Chain\n"),
        router_override=_discussion_router,
        intercept_override=make_aux_intercept(),
    )

    # 阶段 1：运行一次 TUI 回合，真实生成主会话、子代理血缘会话、pending 偏好与 traces。
    with cx.tui(env) as driver:
        driver.turn(
            cx.p("prompt")
            or f"请先调用 preference(action=observe, key={CLI_PREF_KEY}, value=bullet_points, evidence=test)，"
            "再派发 call_explorer 检查工作区，最后简短汇总。",
            timeout=cx.timeout(),
        )
        cx.checks.add("阶段 1 TUI 回合执行完成且无 panic", not driver.s.has_panic())

    parent_files = env.parent_session_files()
    child_files = env.child_session_files()
    cx.checks.add("TUI 产生主会话 JSONL", len(parent_files) >= 1, f"files={parent_files}")
    if not parent_files:
        return
    parent_sid = Path(parent_files[-1]).stem
    child_sid = Path(child_files[-1]).stem if child_files else None

    # ── 1) session 子命令全族（ls / show / stats / rename / export / fork / search / rm）
    r_ls = env.run_cli("session", "ls")
    ls_ok = r_ls.returncode == 0 and parent_sid in r_ls.stdout
    if cx.gateway or child_sid:
        ls_ok = ls_ok and ("↳" in r_ls.stdout)
    cx.checks.add(
        "CLI `session ls` 列出主会话与子代理血缘(↳)",
        ls_ok,
        f"rc={r_ls.returncode}, out={r_ls.stdout[:400]}",
    )

    r_show = env.run_cli("session", "show", parent_sid[:8])
    cx.checks.add(
        "CLI `session show` 支持前缀查询并展示元数据与 token",
        r_show.returncode == 0 and "Model:" in r_show.stdout and "Tokens:" in r_show.stdout,
        f"rc={r_show.returncode}, err={r_show.stderr[:200]}",
    )
    if child_sid:
        r_show_child = env.run_cli("session", "show", child_sid)
        cx.checks.add(
            "CLI `session show` 对子会话展示 Parent 血缘行",
            r_show_child.returncode == 0 and "Parent:" in r_show_child.stdout,
            f"out={r_show_child.stdout[:300]}",
        )

    r_stats = env.run_cli("session", "stats")
    cx.checks.add(
        "CLI `session stats` 输出 Per-model 与 TOTAL 统计",
        r_stats.returncode == 0 and "Per-model usage:" in r_stats.stdout and "TOTAL" in r_stats.stdout,
        f"out={r_stats.stdout[:300]}",
    )

    r_rename = env.run_cli("session", "rename", parent_sid, "e2e-chain-session")
    name_file = Path(env.zhuye_home) / "sessions" / "_names" / f"{parent_sid}.name"
    cx.checks.add(
        "CLI `session rename` 写入 .name 文件",
        r_rename.returncode == 0 and name_file.is_file() and "e2e-chain-session" in name_file.read_text(encoding="utf-8"),
        f"rc={r_rename.returncode}, out={r_rename.stdout!r}",
    )

    export_out = Path(env.work) / "cli-exported.md"
    r_export = env.run_cli("session", "export", parent_sid, "--out", str(export_out))
    cx.checks.add(
        "CLI `session export --out` 原子导出 Markdown",
        r_export.returncode == 0 and export_out.is_file() and export_out.stat().st_size > 0,
        f"rc={r_export.returncode}, err={r_export.stderr!r}",
    )

    r_fork = env.run_cli("session", "fork", parent_sid, "--branch", "e2e-fork")
    m_fork = re.search(r"([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})", r_fork.stdout)
    fork_sid = m_fork.group(1) if m_fork else ""
    cx.checks.add(
        "CLI `session fork` 创建子会话并输出 --resume 提示",
        r_fork.returncode == 0 and "Resume with" in r_fork.stdout and bool(fork_sid),
        f"out={r_fork.stdout[:300]}",
    )

    if cx.gateway:
        r_search = env.run_cli("session", "search", CLI_PARENT_MARKER, "--json")
        cx.checks.add(
            "CLI `session search --json` 命中真实落盘内容",
            r_search.returncode == 0 and parent_sid in r_search.stdout,
            f"out={r_search.stdout[:300]}",
        )

    if fork_sid:
        r_rm = env.run_cli("session", "rm", fork_sid, "--yes")
        cx.checks.add(
            "CLI `session rm --yes` 删除指定 fork 会话",
            r_rm.returncode == 0 and "removed" in r_rm.stdout,
            f"out={r_rm.stdout!r}",
        )

    # ── 2) traces 子命令（ls / show / spans）────────────────────────────────
    r_tls = env.run_cli("traces", "ls")
    cx.checks.add(
        "CLI `traces ls` 列出本轮真实模型调用轨迹",
        r_tls.returncode == 0 and "session_id" in r_tls.stdout,
        f"out={r_tls.stdout[:300]}",
    )
    m_tsid = re.search(r"([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})", r_tls.stdout)
    if m_tsid:
        r_tshow = env.run_cli("traces", "show", m_tsid.group(1)[:8])
        cx.checks.add(
            "CLI `traces show` 展示 model 与 usage 明细",
            r_tshow.returncode == 0 and "model:" in r_tshow.stdout and "usage:" in r_tshow.stdout,
            f"out={r_tshow.stdout[:300]}",
        )
    r_tspans = env.run_cli("traces", "spans")
    cx.checks.add(
        "CLI `traces spans` 读取本地 span 日志",
        r_tspans.returncode == 0 and ("turn.started" in r_tspans.stdout or "span" in r_tspans.stdout.lower()),
        f"out={r_tspans.stdout[:300]}",
    )

    # ── 3) preference 子命令（ls / accept / forget）─────────────────────────
    r_pls = env.run_cli("preference", "ls")
    if cx.gateway or CLI_PREF_KEY in r_pls.stdout:
        r_pacc = env.run_cli("preference", "accept", CLI_PREF_KEY)
        r_pforget = env.run_cli("preference", "forget", CLI_PREF_KEY)
        cx.checks.add(
            "CLI `preference` ls → accept → forget 全闭环",
            r_pls.returncode == 0
            and CLI_PREF_KEY in r_pls.stdout
            and r_pacc.returncode == 0
            and "accepted" in r_pacc.stdout
            and r_pforget.returncode == 0,
            f"ls={r_pls.stdout!r}, acc={r_pacc.stdout!r}, forget={r_pforget.stdout!r}",
        )
    else:
        cx.checks.add("CLI `preference ls` 正常执行", r_pls.returncode == 0, f"rc={r_pls.returncode}")

    # ── 4) discussion run 子命令 ────────────────────────────────────────────
    disc_toml = Path(env.work) / "discussion.toml"
    disc_out = Path(env.work) / "discussion-out.json"
    disc_toml.write_text(
        '[discussion]\n'
        'mode = "concurrent"\n'
        'topic = "E2E offline discussion smoke"\n'
        'consensus_window = 1\n'
        'max_rounds = 1\n'
        'mailbox_capacity = 16\n\n'
        '[[agents]]\n'
        'role = "advocate"\n'
        'system_prompt = "请直接调用 finish_discussion 结束讨论。"\n'
        'allowed_tools = ["send_message", "read_messages", "finish_discussion"]\n',
        encoding="utf-8",
    )
    r_disc = env.run_cli("discussion", "run", "--config", str(disc_toml), "--output", str(disc_out), timeout=90.0)
    cx.checks.add(
        "CLI `discussion run` 跑通并生成 JSON 结果",
        r_disc.returncode == 0 and disc_out.is_file() and "rounds_completed" in disc_out.read_text(encoding="utf-8"),
        f"rc={r_disc.returncode}, out={r_disc.stdout[:200]}, err={r_disc.stderr[:200]}",
    )

    # ── 5) security audit 子命令 ────────────────────────────────────────────
    r_sec = env.run_cli("security", "audit", "--workspace", env.ws, timeout=45.0)
    cx.checks.add(
        "CLI `security audit` 输出结构化审计报告",
        r_sec.returncode == 0 and "ZhuYe security audit" in r_sec.stdout,
        f"rc={r_sec.returncode}, out={r_sec.stdout[:200]}, err={r_sec.stderr[:200]}",
    )

    # ── 6) workspace clone 子命令（本地裸仓库，纯离线）──────────────────────
    bare_repo = _create_bare_git_remote(env.work)
    clone_dest = Path(env.work) / "cloned-ws"
    r_clone = env.run_cli("workspace", "clone", bare_repo, "--dest", str(clone_dest))
    cx.checks.add(
        "CLI `workspace clone` 从本地裸仓库克隆工作区成功",
        r_clone.returncode == 0
        and "cloned to" in r_clone.stdout
        and (clone_dest / "HELLO.txt").is_file(),
        f"rc={r_clone.returncode}, out={r_clone.stdout[:200]}, err={r_clone.stderr[:200]}",
    )


PLUGIN_SLASH_AND_GATES = lib.Scenario(
    "plugin_slash_and_gates",
    "插件面：安装加载通知、/plugin overlay、/e2e:hello 命令与门控禁用",
    run_plugin_slash_and_gates,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_plugin_slash_gates,
)

CLI_HEADLESS_FULL_CHAIN = lib.Scenario(
    "cli_headless_full_chain",
    "CLI 全家桶：TUI 真实落盘串联 6 大 Headless 子命令全闭环验收",
    run_cli_headless_full_chain,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_cli_full_chain,
)
