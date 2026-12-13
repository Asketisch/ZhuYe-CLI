#!/usr/bin/env python3
"""cli_e2e_lib.py —— TUI 端到端全链路演练套件的共享库。

被 `cli_e2e_run.py`（单场景执行器）与 `cli_e2e_scenarios/*`（各场景）使用：

- 配置：`load_config` 读取 `cli_e2e.toml` / `cli_e2e.example.toml`，并应用
  `ZHUYE_E2E_*` 环境变量按字段名覆盖；
- 隔离环境：`make_env` 为单个场景生成独立的假 HOME（`ZHUYE_HOME`）、引擎配置、
  工作区与 git 身份 —— 会话 rollout / traces / 产物全落临时目录，不触碰真实 `~/.zhuye`；
- 双轨模型来源：
  1) **网关模式**（`ZHUYE_E2E_GATEWAY=1` / 执行器 `--gateway`）：通过
     `tui_gateway.TuiScriptedGateway` 在本地起 HTTP 服务（只读复用 submodule
     `ScriptedGateway`），`zhuye-cli` 走 100% 真实的 Provider + `reqwest` + SSE
     解析与缓存/路由链路，零 token、零外网，纳入 `e2e-gateway` 门禁；
  2) **真模型模式**（`ZHUYE_LIVE=1`）：直连 `cli_e2e.toml` 里的真实外部端点。
- TUI 驱动：`TuiDriver` 包装 `tui_pty.TuiSession`（pty + pyte 屏幕快照），提供
  「发提示词 → 等回合收尾 → 自动应答弹层」与 `send_slash` 等同步原语，并在同沙箱下
  提供 `Env.run_cli` 串联 headless CLI 子命令。
"""

from __future__ import annotations

import glob
import json
import os
import re
import subprocess
import sys
import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable

_HERE = os.path.dirname(os.path.abspath(__file__))
_FUNCTIONAL = os.path.join(os.path.dirname(_HERE), "functional")
for _p in (_HERE, _FUNCTIONAL):
    if _p not in sys.path:
        sys.path.insert(0, _p)

from live_lane import rate_limited, session_stats  # noqa: E402
from tui_gateway import TuiScriptedGateway, make_aux_intercept  # noqa: E402
from tui_pty import TuiSession  # noqa: E402

REPO_ROOT = os.path.abspath(os.path.join(_HERE, "..", ".."))

# 工具审批与 Plan 审批 / 进入确认的屏幕锚点。
APPROVAL_ANCHOR = "APPROVAL NEEDED"
PLAN_ANCHOR = "[1] Auto"
PLAN_ENTER_ANCHOR = "Enter Plan Mode"
ASK_QUESTION_ANCHOR = "QUESTION "
ASK_FREE_ANCHOR = "AGENT 等待你的回答"

# HUD 忙碌 spinner 帧（与 tui_pty._BUSY_RE 同源）。
_BUSY_RE = re.compile("[⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏] ")

# 「提示词提交后多久还看不到任何回合活动就快速失败」的阈值(秒)。
#
# 这是一条**快速失败**通道:提示词若压根没进 app(比如被浮层吞掉、ESC
# 前缀竞态导致首字符变成 Alt+字符),继续等到整场景墙钟超时只会浪费
# runner 时间,不如早失败并把屏幕尾部打出来。
#
# 但阈值必须**够宽**:CI runner 负载高时,app 从「收到回车」到「渲染出
# spinner / 落盘」可能明显滞后(2026-12-13 ubuntu 实测:场景启动到失败
# 共约 28s,其中 25s 全耗在这个阈值上 —— 而真实原因是 ESC 前缀竞态,
# 见 tests/COVERAGE.md D26,不是慢)。阈值取 60s:既覆盖负载抖动,
# 又远小于场景墙钟(网关模式 180s),不会把「真的没提交」拖成整场超时。
_NO_ACTIVITY_FASTFAIL_SECONDS = 60.0

# 标量配置：toml 字段 → 环境变量覆盖名（前缀 ZHUYE_E2E_）。
_SCALAR_KEYS = (
    "BASE_URL",
    "API_KEY",
    "MODEL",
    "ENDPOINT",
    "CONTEXT_WINDOW",
    "EFFORT",
    "PHASE_TIMEOUT",
    "EXPECT_ARTIFACT",
    "EXPECT_COMMIT",
)


# ── 配置 ────────────────────────────────────────────────────────────────────


def scalars(cfg: dict) -> dict[str, str]:
    """把 toml 的端点 / 运行参数 / 任务期望摊平成字符串字典。"""
    ep = cfg.get("endpoint") or {}
    run = cfg.get("run") or {}
    task = cfg.get("task") or {}
    return {
        "BASE_URL": str(ep.get("base_url") or ""),
        "API_KEY": str(ep.get("api_key") or ""),
        "MODEL": str(ep.get("model") or ""),
        "ENDPOINT": str(ep.get("endpoint") or "openai"),
        "CONTEXT_WINDOW": str(ep.get("context_window") or ""),
        "EFFORT": str(run.get("effort") or "high"),
        "PHASE_TIMEOUT": str(run.get("phase_timeout") or 1200),
        "EXPECT_ARTIFACT": str(task.get("expect_artifact") or ""),
        "EXPECT_COMMIT": str(task.get("expect_commit_subject") or ""),
    }


def load_config(toml_path: str, env: dict | None = None) -> dict:
    """读取模型配置并应用字段级环境变量覆盖（环境变量优先于 toml）。"""
    with open(toml_path, "rb") as f:
        cfg = tomllib.load(f)
    env = os.environ if env is None else env
    flat = scalars(cfg)
    for key in _SCALAR_KEYS:
        override = env.get(f"ZHUYE_E2E_{key}")
        if override:
            flat[key] = override
    cfg["_scalars"] = flat
    return cfg


# ── 隔离环境 ────────────────────────────────────────────────────────────────


def engine_config_toml(
    scalars_: dict,
    *,
    window: int | None = None,
    plugins: list[str] | None = None,
    disabled_plugins: list[str] | None = None,
    disallowed_tools: list[str] | None = None,
    max_iterations: int | None = None,
    model_windows: dict | None = None,
    endpoint_override: dict | None = None,
    credentials: list[dict] | None = None,
    responses_api: bool = False,
    extra_groups: list[dict] | None = None,
    enable_hooks: bool = False,
    active_extra: str = "",
    extra_toml: str = "",
) -> str:
    """生成隔离 HOME 里的引擎配置（zhuye-config v2 模型组格式）。

    默认关掉内置 hook（`[hooks] enabled = []`），确保纯文本回复不被 Stop hook
    拦截，网关脚本与模型请求保持严格 1:1 确定性；不继承真实 `~/.zhuye`。
    """
    q = json.dumps
    endpoint = {**scalars_, **(endpoint_override or {})}
    scalars_ = {**scalars_, **endpoint}
    model = scalars_.get("MODEL", "")
    window = (
        window
        if window is not None
        else (
            int(scalars_["CONTEXT_WINDOW"])
            if scalars_.get("CONTEXT_WINDOW", "").isdigit()
            else None
        )
    )
    plugins = plugins if plugins is not None else []
    disabled_plugins = disabled_plugins if disabled_plugins is not None else []

    lines = [
        "# 由 cli_e2e 套件生成 —— TUI 全链路演练的独立引擎配置。",
        "[active]",
        'group = "e2e"',
        *([f"max_iterations = {int(max_iterations)}"] if max_iterations else []),
        *(
            ["disallowed_tools = [" + ", ".join(q(t) for t in disallowed_tools) + "]"]
            if disallowed_tools
            else []
        ),
        *([active_extra.strip()] if active_extra.strip() else []),
        "",
    ]
    if not enable_hooks:
        lines += [
            "[hooks]",
            "enabled = []",
            "",
        ]

    lines += [
        "[[model_group]]",
        'id = "e2e"',
        f"endpoint = {q(scalars_.get('ENDPOINT') or 'openai')}",
        f"api_key = {q(scalars_.get('API_KEY', ''))}",
        f"base_url = {q(scalars_.get('BASE_URL', ''))}",
        # 慢思考与网关延迟场景需要足够读超时预算。
        "timeout_secs = 300",
        f"model = {q(model)}",
        f"responses_api = {'true' if responses_api else 'false'}",
    ]
    if credentials:
        lines.append("")
        for cred in credentials:
            lines += [
                "[[model_group.credentials]]",
                f"label = {q(cred['label'])}",
                f"api_key = {q(cred.get('api_key', ''))}",
                f"base_url = {q(cred.get('base_url', scalars_.get('BASE_URL', '')))}",
                *([f"model = {q(cred['model'])}"] if "model" in cred else []),
                *([f"weight = {int(cred['weight'])}"] if "weight" in cred else []),
                *(
                    [f"cooldown_override_secs = {int(cred['cooldown_override_secs'])}"]
                    if "cooldown_override_secs" in cred
                    else []
                ),
                "",
            ]
    else:
        lines += ["credentials = []", ""]

    for grp in extra_groups or []:
        lines += [
            "[[model_group]]",
            f"id = {q(grp['id'])}",
            f"endpoint = {q(grp.get('endpoint', 'openai'))}",
            f"api_key = {q(grp.get('api_key', ''))}",
            f"base_url = {q(grp['base_url'])}",
            f"timeout_secs = {int(grp.get('timeout_secs', 300))}",
            f"model = {q(grp.get('model', 'fallback-1'))}",
            f"responses_api = {'true' if grp.get('responses_api') else 'false'}",
            "credentials = []",
            "",
        ]

    entries = {}
    if window is not None and model:
        entries[model] = int(window)
    for spec, w in (model_windows or {}).items():
        entries[spec] = int(w)
    if entries:
        lines += ["[context_windows.entries]"]
        lines += [f"{q(spec)} = {int(w)}" for spec, w in sorted(entries.items())]
        lines += [""]

    lines += [
        "[sandbox]",
        "os_level = true",
        "writable_dirs = []",
        "allow_network = true",
        "",
        "[plugins]",
        "enabled_plugins = [" + ", ".join(q(p) for p in plugins) + "]",
        "disabled_plugins = [" + ", ".join(q(p) for p in disabled_plugins) + "]",
        "",
    ]
    if extra_toml:
        lines += [extra_toml.rstrip("\n"), ""]
    return "\n".join(lines)


@dataclass
class Env:
    """单个场景的隔离环境：假 HOME + 引擎配置 + 工作区 + 子进程 env + 网关句柄。"""

    work: str
    home: str
    ws: str
    zhuye_home: str
    proc_env: dict
    bin: str = ""
    gateway: TuiScriptedGateway | None = None
    extra_gateways: list[Any] = field(default_factory=list)
    check_rate_limit: bool = True

    def close_gateways(self) -> None:
        """关闭本环境关联的主网关与附加网关。"""
        for gw in [self.gateway, *self.extra_gateways]:
            if gw is not None:
                try:
                    gw.close()
                except Exception:  # noqa: BLE001 - 清理尽力而为
                    pass
        self.gateway = None
        self.extra_gateways = []

    # ── 观测面：会话 rollout / traces / headless CLI（都在假 HOME 下）──────

    def session_files(self) -> list[str]:
        """隔离 HOME 下的会话 JSONL 列表（排除 _names 等非会话文件）。"""
        pat = os.path.join(self.zhuye_home, "sessions", "**", "*.jsonl")
        return sorted(glob.glob(pat, recursive=True))

    def session_metas(self) -> list[tuple[str, dict]]:
        """返回 [(文件路径, 首行 session_meta 字典)]。"""
        out: list[tuple[str, dict]] = []
        for path in self.session_files():
            try:
                with open(path, encoding="utf-8") as f:
                    first = f.readline().strip()
                if not first:
                    continue
                rec = json.loads(first)
                if rec.get("type") == "session_meta":
                    out.append((path, rec))
            except (OSError, json.JSONDecodeError):
                continue
        return out

    def parent_session_files(self) -> list[str]:
        """不含 parent_session_id 的主会话 JSONL 文件列表。"""
        return [p for p, meta in self.session_metas() if meta.get("parent_session_id") is None]

    def child_session_files(self) -> list[str]:
        """带 parent_session_id 的子代理 / fork 会话 JSONL 文件列表。"""
        return [p for p, meta in self.session_metas() if meta.get("parent_session_id") is not None]

    def session_records(self, *, include_children: bool = True) -> list[dict]:
        """读取会话 rollout 记录（坏行跳过，统计不因单行失败）。"""
        files = self.session_files() if include_children else self.parent_session_files()
        out: list[dict] = []
        for path in files:
            with open(path, encoding="utf-8") as f:
                for line in f:
                    line = line.strip()
                    if line:
                        try:
                            out.append(json.loads(line))
                        except json.JSONDecodeError:
                            pass
        return out

    def assistant_texts(self, *, include_children: bool = False) -> list[str]:
        """已落盘的 assistant 消息文本（默认仅主会话，避免子代理提前触发收尾判定）。"""
        texts: list[str] = []
        for rec in self.session_records(include_children=include_children):
            if rec.get("type") == "message" and rec.get("role") == "assistant":
                content = rec.get("content")
                if isinstance(content, str):
                    texts.append(content)
                elif isinstance(content, list):
                    texts.append(
                        "".join(
                            b.get("text") or ""
                            for b in content
                            if isinstance(b, dict) and b.get("type") == "text"
                        )
                    )
        return texts

    def token_records(self) -> list[dict]:
        """全部 token_count 落盘记录。"""
        return [r for r in self.session_records() if r.get("type") == "token_count"]

    def compaction_records(self) -> list[dict]:
        """全部 compaction 落盘记录。"""
        return [r for r in self.session_records() if r.get("type") == "compaction"]

    def cached_tokens(self) -> int:
        """累计缓存命中 token 数（token_count.usage.cached_tokens）。"""
        total = 0
        for rec in self.token_records():
            u = rec.get("usage") or {}
            total += int(u.get("cached_tokens") or 0)
        return total

    def stats(self) -> dict:
        """会话统计（token 用量 / 实际服务模型 / assistant 条数）。"""
        return session_stats([Path(p) for p in self.session_files()])

    def model_io_requests(self) -> list[dict]:
        """读取 traces/model-io/ 下按时间排序的请求体列表。"""
        trace_dir = Path(self.zhuye_home) / "traces" / "model-io"
        if not trace_dir.is_dir():
            return []
        files = sorted(trace_dir.glob("*.jsonl"), key=lambda p: p.stat().st_mtime)
        out: list[dict] = []
        for p in files:
            for line in p.read_text(encoding="utf-8", errors="replace").splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    rec = json.loads(line)
                    out.append(rec.get("request") or {})
                except json.JSONDecodeError:
                    pass
        return out

    def trace_files(self) -> list[str]:
        """traces/ 下的全部 jsonl 文件路径。"""
        return sorted(glob.glob(os.path.join(self.zhuye_home, "traces", "**", "*.jsonl"), recursive=True))

    def span_events(self, event_name: str) -> list[dict]:
        """读取 traces/log/*.jsonl 中指定 event 名的全部 span 记录。"""
        out: list[dict] = []
        for path in sorted(glob.glob(os.path.join(self.zhuye_home, "traces", "log", "*.jsonl"))):
            with open(path, encoding="utf-8", errors="replace") as f:
                for line in f:
                    line = line.strip()
                    if not line:
                        continue
                    try:
                        rec = json.loads(line)
                    except json.JSONDecodeError:
                        continue
                    if rec.get("event") == event_name:
                        out.append(rec)
        return out

    def run_cli(
        self,
        *args: str,
        stdin_text: str | None = None,
        timeout: float = 60.0,
    ) -> subprocess.CompletedProcess[str]:
        """在同一隔离 HOME 与工作区下调用 `zhuye-cli` headless 子命令。"""
        if not self.bin:
            raise RuntimeError("Env.bin 未设置，无法调用 run_cli")
        return subprocess.run(
            [self.bin, *args],
            input=stdin_text,
            capture_output=True,
            text=True,
            timeout=timeout,
            env=self.proc_env,
            cwd=self.ws,
        )


def make_env(
    work: str,
    cfg: dict,
    *,
    bin_path: str = "",
    window: int | None = None,
    plugins: list[str] | None = None,
    disabled_plugins: list[str] | None = None,
    disallowed_tools: list[str] | None = None,
    max_iterations: int | None = None,
    model_windows: dict | None = None,
    credentials: list[dict] | None = None,
    responses_api: bool = False,
    extra_groups: list[dict] | None = None,
    enable_hooks: bool = False,
    active_extra: str = "",
    extra_toml: str = "",
    env_extra: dict | None = None,
    gateway_script: list[dict] | None = None,
    gateway_router=None,
    gateway_intercept=None,
    gateway_dialect: str = "openai",
    gateway_usage: dict | None = None,
    gateway_delay: float = 0.0,
    gateway_model: str = "gateway-1",
    extra_gateways: list | None = None,
) -> Env:
    """在 `work` 下生成隔离环境（假 HOME + 配置 + 工作区 + git 身份 + 可选本地网关）。"""
    home = os.path.join(work, "home")
    ws = os.path.join(work, "ws")
    zhuye_home = os.path.join(home, ".zhuye")
    os.makedirs(zhuye_home, exist_ok=True)
    os.makedirs(ws, exist_ok=True)

    scalars_ = cfg["_scalars"]
    gateway = None
    endpoint_override = None
    use_gateway = (
        gateway_script is not None
        or gateway_router is not None
        or gateway_intercept is not None
        or gateway_delay > 0
    )
    if use_gateway:
        gateway = TuiScriptedGateway(
            dialect=gateway_dialect,
            script=gateway_script or [],
            usage=gateway_usage,
            router=gateway_router,
            response_delay=gateway_delay,
            intercept=gateway_intercept or make_aux_intercept(),
        )
        endpoint_override = {
            "BASE_URL": gateway.base_url,
            "ENDPOINT": gateway_dialect,
            "API_KEY": "",
            "MODEL": gateway_model,
        }
        if credentials:
            credentials = [
                {**c, "base_url": c.get("base_url") or gateway.base_url}
                for c in credentials
            ]

    config_text = engine_config_toml(
        scalars_,
        window=window,
        plugins=plugins,
        disabled_plugins=disabled_plugins,
        disallowed_tools=disallowed_tools,
        max_iterations=max_iterations,
        model_windows=model_windows,
        endpoint_override=endpoint_override,
        credentials=credentials,
        responses_api=responses_api,
        extra_groups=extra_groups,
        enable_hooks=enable_hooks,
        active_extra=active_extra,
        extra_toml=extra_toml,
    )
    with open(os.path.join(zhuye_home, "config.toml"), "w", encoding="utf-8") as f:
        f.write(config_text)

    # git 身份经假 HOME 的 .gitconfig 提供（Plan/Workspace 等 git 操作不碰宿主配置）。
    with open(os.path.join(home, ".gitconfig"), "w", encoding="utf-8") as f:
        f.write(
            "[user]\n"
            "    name = zhuye-e2e\n"
            "    email = zhuye-e2e@example.com\n"
            "[init]\n"
            "    defaultBranch = main\n"
            "[commit]\n"
            "    gpgsign = false\n"
        )

    proc_env = dict(os.environ)
    proc_env["HOME"] = home
    proc_env["ZHUYE_HOME"] = zhuye_home
    for name in list(proc_env):
        if name.startswith("ZHUYE_") and name != "ZHUYE_HOME":
            del proc_env[name]
    for key in ("OPENAI_API_KEY", "ANTHROPIC_API_KEY", "GEMINI_API_KEY", "OLLAMA_API_KEY"):
        proc_env.pop(key, None)
    proc_env["ZHUYE_TUI_UPDATE_CHECK"] = "0"
    if not proc_env.get("TERM") or proc_env["TERM"] == "dumb":
        proc_env["TERM"] = "xterm-256color"

    if gateway is not None:
        # 组 id 前缀 = 模型 spec 前缀；关闭 models.dev 刷新确保离线零外网。
        proc_env["ZHUYE_MODEL"] = f"e2e/{gateway_model}"
        proc_env["ZHUYE_MODELS_DEV_REFRESH"] = "0"
    if env_extra:
        proc_env.update(env_extra)

    return Env(
        work=work,
        home=home,
        ws=ws,
        zhuye_home=zhuye_home,
        proc_env=proc_env,
        bin=bin_path,
        gateway=gateway,
        extra_gateways=list(extra_gateways or []),
        check_rate_limit=(gateway is None),
    )


class _EnvShim:
    """把 `Env` 适配成 `TuiSession(sandbox=...)` 需要的最小接口。"""

    def __init__(self, env: Env):
        self.cwd = env.ws
        self._env = env.proc_env

    def env(self, extra: dict | None = None) -> dict:
        merged = dict(self._env)
        if extra:
            merged.update(extra)
        return merged


# ── 检查报告 ────────────────────────────────────────────────────────────────


class Checks:
    """结构化检查项。fail 任一 → 场景 FAIL；全部 skip → 场景 SKIP。"""

    def __init__(self) -> None:
        self.items: list[dict] = []

    def add(self, name: str, ok: bool, detail: str = "") -> bool:
        self.items.append({"name": name, "status": "pass" if ok else "fail", "detail": detail})
        return ok

    def skip(self, name: str, reason: str) -> None:
        self.items.append({"name": name, "status": "skip", "detail": reason})

    @property
    def status(self) -> str:
        if any(i["status"] == "fail" for i in self.items):
            return "FAIL"
        if self.items and all(i["status"] == "skip" for i in self.items):
            return "SKIP"
        return "PASS"


# ── TUI 驱动与可复用交互算子 ──────────────────────────────────────────────────


class WaitTimeout(Exception):
    """等待条件超时。"""


class TuiDied(Exception):
    """TUI 进程意外退出。"""


class RateLimited(Exception):
    """上游限流 / 配额耗尽（真模型轨整场景判 SKIP 的信号）。"""


def screen_text(s: TuiSession) -> str:
    """读屏幕归一化文本；pyte 偶发解析异常不带崩用例。"""
    try:
        return s.normalized()
    except Exception:  # noqa: BLE001 - 读屏尽力而为
        return ""


def on_plan_approve(choice: str = "1", log: list[str] | None = None):
    """Plan 审批浮层（`[1] Auto`）自动应答算子。"""

    def _handler(driver: "TuiDriver", screen: str) -> bool:
        if PLAN_ANCHOR in screen:
            if log is not None:
                log.append(screen)
            driver.approvals_seen.append("plan:" + choice)
            driver.s.type_text(choice)
            time.sleep(0.8)
            return True
        return False

    return _handler


def on_plan_enter(choice: str = "1", log: list[str] | None = None):
    """进入 Plan 模式确认条（`Enter Plan Mode`）自动应答算子。"""

    def _handler(driver: "TuiDriver", screen: str) -> bool:
        if PLAN_ENTER_ANCHOR in screen:
            if log is not None:
                log.append(screen)
            driver.s.type_text(choice)
            driver.s.key("enter")
            time.sleep(0.8)
            return True
        return False

    return _handler


def on_ask_question(choice: str = "1", log: list[str] | None = None):
    """`ask_user_question` 面板自动勾选并回车确认算子。"""

    def _handler(driver: "TuiDriver", screen: str) -> bool:
        if ASK_QUESTION_ANCHOR in screen:
            if log is not None:
                log.append(screen)
            driver.s.type_text(choice)
            driver.s.key("enter")
            time.sleep(0.8)
            return True
        return False

    return _handler


def on_ask_free_text(answer: str, log: list[str] | None = None):
    """`ask_user` 自由文本输入条自动填写并回车算子。"""

    def _handler(driver: "TuiDriver", screen: str) -> bool:
        if ASK_FREE_ANCHOR in screen:
            if log is not None:
                log.append(screen)
            driver.s.type_text(answer)
            driver.s.key("enter")
            time.sleep(0.8)
            return True
        return False

    return _handler


class TuiDriver:
    """一个 TUI 进程的同步驱动：发提示词 → 等回合收尾 → 自动应答弹层。"""

    def __init__(self, session: TuiSession, env: Env):
        self.s = session
        self.env = env
        self.approvals_seen: list[str] = []

    def __enter__(self) -> "TuiDriver":
        return self

    def __exit__(self, exc_type, exc, tb) -> None:
        if exc is not None:
            try:
                self.s._proc  # noqa: B018 - 存在性检查
                os.killpg(os.getpgid(self.s._proc.pid), 9)
            except Exception:  # noqa: BLE001 - 收尾尽力而为
                pass
        self.quit()

    @property
    def alive(self) -> bool:
        return self.s.alive()

    def send(self, text: str) -> None:
        """写入提示词并回车（超长文本按 1024 字节切片，避免 macOS PTY 缓冲区截断）。"""
        raw = text.encode("utf-8")
        if len(raw) <= 1024:
            self.s.type_text(text)
        else:
            for offset in range(0, len(raw), 1024):
                self.s._send(raw[offset : offset + 1024])
                time.sleep(0.01)
            time.sleep(0.1)
        self.s.key("enter")

    def send_slash(self, cmd: str, *, settle: float = 0.6) -> None:
        """安全发送 slash 命令：等空闲 → Ctrl+U 清残余草稿 → 整串提交避开弹窗误选。"""
        self.wait_idle(timeout=30.0, what=f"发送 {cmd} 前等待空闲")
        self.s.key("ctrl+u")
        time.sleep(0.15)
        self.s.type_text(cmd)
        self.s.key("enter")
        time.sleep(settle)

    def _auto_answers(self, screen: str) -> bool:
        """兜底应答：工具审批面板出现 → 输入 y 放行（Plan 审批不兜底）。"""
        if APPROVAL_ANCHOR in screen:
            self.approvals_seen.append(screen)
            self.s.type_text("y")
            time.sleep(1.0)
            return True
        return False

    @staticmethod
    def _interaction_pending(screen: str) -> bool:
        """屏幕上有待决交互弹窗（审批 / plan / 提问）时不允许判定回合收尾。

        这些弹窗出现在回合中段：引擎阻塞等待用户决策，此时 assistant 消息
        已按逐模型调用落盘（`assistant_texts > baseline` 早已成立），慢机上
        spinner 也可能瞬时缺帧 —— 二者都不代表回合完成。弹窗必须等决策
        落地（PlanApproved / PlanRejected 等）关闭后，回合才会继续推进。
        """
        return any(
            anchor in screen
            for anchor in (
                APPROVAL_ANCHOR,
                PLAN_ANCHOR,
                PLAN_ENTER_ANCHOR,
                ASK_QUESTION_ANCHOR,
                ASK_FREE_ANCHOR,
            )
        )

    def _maybe_check_rate_limit(self, screen: str) -> None:
        if self.env.check_rate_limit and rate_limited(screen):
            raise RateLimited(screen[:200])

    def wait_idle(
        self,
        timeout: float,
        respond=None,
        what: str = "回合收尾",
        *,
        auto_approve: bool = True,
    ) -> str:
        """等回合收尾（spinner 消失）并返回当时屏幕文本。"""
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise WaitTimeout(f"等待「{what}」超时({timeout:.0f}s)")
            screen = screen_text(self.s)
            consumed = False
            if respond:
                for handler in respond:
                    if handler(self, screen):
                        consumed = True
                        break
            if not consumed and auto_approve:
                consumed = self._auto_answers(screen)
            self._maybe_check_rate_limit(screen)
            if (
                not consumed
                and not _BUSY_RE.search(screen)
                and not self._interaction_pending(screen)
            ):
                return screen
            if not self.s.alive():
                raise TuiDied("TUI 进程在等待回合收尾时退出")
            time.sleep(0.4)

    def wait_screen(
        self,
        needle: str,
        timeout: float,
        *,
        respond=None,
        auto_approve: bool = False,
    ) -> str:
        """等屏幕出现 `needle`（归一化子串匹配），期间可选执行 `respond` / 审批兜底。"""
        deadline = time.monotonic() + timeout
        while True:
            screen = screen_text(self.s)
            if needle in screen:
                return screen
            if respond:
                for handler in respond:
                    if handler(self, screen):
                        break
            elif auto_approve:
                self._auto_answers(screen)
            self._maybe_check_rate_limit(screen)
            if not self.s.alive():
                raise TuiDied(f"TUI 进程在等待「{needle}」时退出")
            if time.monotonic() > deadline:
                tail = "\n".join(self.s.display_lines()[-10:])
                raise WaitTimeout(f"等待「{needle}」超时({timeout:.0f}s)\n--- 屏幕尾部 ---\n{tail}")
            time.sleep(0.4)

    def wait_busy(self, timeout: float = 15.0) -> str:
        """等屏幕出现 HUD 忙碌 spinner（确认回合确已启动）。"""
        deadline = time.monotonic() + timeout
        while True:
            screen = screen_text(self.s)
            if _BUSY_RE.search(screen):
                return screen
            self._maybe_check_rate_limit(screen)
            if not self.s.alive():
                raise TuiDied("TUI 进程在等待忙碌状态时退出")
            if time.monotonic() > deadline:
                raise WaitTimeout(f"等待忙碌 spinner 超时({timeout:.0f}s)")
            time.sleep(0.15)

    def turn(
        self,
        text: str,
        *,
        timeout: float,
        respond=None,
        auto_approve: bool = True,
        check_echo: bool = True,
    ) -> str:
        """投递提示词并等回合真正收尾（spinner 消失且主会话落盘 assistant 消息递增）。"""
        baseline = len(self.env.assistant_texts(include_children=False))
        echo_needle = " ".join(text[:24].split())
        self.send(text)
        started = time.monotonic()
        deadline = started + timeout
        activity_seen = not check_echo or not echo_needle
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                tail = "\n".join(self.s.display_lines()[-10:])
                raise WaitTimeout(
                    f"等待回合收尾超时({timeout:.0f}s;基线 {baseline} 条,已落盘 "
                    f"{len(self.env.assistant_texts(include_children=False))} 条)\n--- 屏幕尾部 ---\n{tail}"
                )
            screen = screen_text(self.s)
            if not activity_seen:
                # 回合已开始（回显 / spinner / 审批或提问浮层 / 落盘）任一成立即视为提交成功，
                # 防止高并发工具调用秒弹审批面板把短回显顶出视口而卡死等待。
                if (
                    echo_needle in screen
                    or _BUSY_RE.search(screen)
                    or APPROVAL_ANCHOR in screen
                    or PLAN_ANCHOR in screen
                    or PLAN_ENTER_ANCHOR in screen
                    or ASK_QUESTION_ANCHOR in screen
                    or ASK_FREE_ANCHOR in screen
                    or len(self.env.assistant_texts(include_children=False)) > baseline
                ):
                    activity_seen = True
                elif time.monotonic() - started > min(timeout, _NO_ACTIVITY_FASTFAIL_SECONDS):
                    tail = "\n".join(self.s.display_lines()[-10:])
                    raise WaitTimeout(
                        f"提示词未被提交({_NO_ACTIVITY_FASTFAIL_SECONDS:.0f}s 内无输入回显或回合活动)"
                        f"\n--- 屏幕尾部 ---\n{tail}"
                    )
            consumed = False
            if respond:
                for handler in respond:
                    if handler(self, screen):
                        consumed = True
                        break
            if not consumed and auto_approve:
                consumed = self._auto_answers(screen)
            self._maybe_check_rate_limit(screen)
            if not self.s.alive():
                raise TuiDied("TUI 进程在等待回合收尾时退出")
            settled_count = len(self.env.assistant_texts(include_children=False))
            if (
                not consumed
                and not _BUSY_RE.search(screen)
                and settled_count > baseline
                and not self._interaction_pending(screen)
            ):
                # 收尾候选 ≠ 收尾：assistant 消息按逐模型调用落盘，回合中段
                # `count > baseline` 早已成立；单帧快拍还可能与慢渲染错帧
                # （spinner 缺帧 / 弹窗刚按键尚未处理）。静置后二次确认，
                # 两拍均「不忙、无弹窗」且静置窗内无新消息落盘才判定收尾。
                time.sleep(0.6)
                confirm = screen_text(self.s)
                if (
                    not _BUSY_RE.search(confirm)
                    and not self._interaction_pending(confirm)
                    and len(self.env.assistant_texts(include_children=False)) == settled_count
                ):
                    return confirm
            time.sleep(0.4)

    def quit(self) -> None:
        """礼貌退出（双击 Ctrl-C，SIGTERM 兜底）。"""
        self.s.close()


# ── 场景与执行上下文 ────────────────────────────────────────────────────────


class Scenario:
    """一个全链路端到端场景的注册信息。

    - `run(cx)`：场景主体；
    - `gateway_only=True`：依赖网关确定性构造（如 HTTP 429 / 小窗口 / Anthropic SSE），
      在真模型轨下自动 SKIP；
    - `gateway_script(params)`：网关轨下默认使用的脚本化响应序列；
    - `gateway_router(params)` / `gateway_dialect`：可选动态路由与线缆方言。
    """

    def __init__(
        self,
        name: str,
        title: str,
        run: Callable[["Ctx"], None],
        *,
        gateway_only: bool = False,
        effort: str | None = None,
        defaults: dict | None = None,
        gateway_script: Callable[[dict], list[dict]] | None = None,
        gateway_router: Callable[[dict], Callable[[dict, int], list[dict] | None]] | None = None,
        gateway_dialect: str = "openai",
    ):
        self.name = name
        self.title = title
        self.run = run
        self.gateway_only = gateway_only
        self.effort = effort
        self.defaults = defaults or {}
        self.gateway_script = gateway_script
        self.gateway_router = gateway_router
        self.gateway_dialect = gateway_dialect


class Ctx:
    """单个场景的执行上下文：参数、检查表、TUI 与网关生命周期管理、观测面。"""

    def __init__(
        self,
        scenario: Scenario,
        cfg: dict,
        params: dict,
        work: str,
        bin: str,
        *,
        gateway: bool,
    ):
        self.scenario = scenario
        self.cfg = cfg
        self.params = params
        self.work = work
        self.bin = bin
        self.gateway = gateway
        self.checks = Checks()
        self.tuis: list[TuiDriver] = []
        self.envs: list[Env] = []
        self.metrics: dict[str, Any] = {}
        os.makedirs(work, exist_ok=True)

    def p(self, key: str, default=None):
        """取场景参数；空串 / None 视为未设置并回落 `default`。"""
        value = self.params.get(key)
        if value is None or value == "":
            return default
        return value

    def timeout(self, default: float = 180.0) -> float:
        """阶段超时：网关模式给确定性短预算，真模型模式取配置 phase_timeout。"""
        value = self.params.get("phase_timeout")
        if value:
            return float(value)
        if self.gateway:
            return float(default)
        return float(self.cfg["_scalars"].get("PHASE_TIMEOUT") or 600.0)

    def effort(self) -> str:
        """思考强度：场景覆盖 > 注册默认 > 全局 run.effort。"""
        return str(
            self.params.get("effort")
            or self.scenario.effort
            or self.cfg["_scalars"].get("EFFORT")
            or "high"
        )

    def env(
        self,
        *,
        window: int | None = None,
        plugins: list[str] | None = None,
        disabled_plugins: list[str] | None = None,
        disallowed_tools: list[str] | None = None,
        max_iterations: int | None = None,
        model_windows: dict | None = None,
        credentials: list[dict] | None = None,
        responses_api: bool = False,
        extra_groups: list[dict] | None = None,
        enable_hooks: bool = False,
        active_extra: str = "",
        extra_toml: str = "",
        env_extra: dict | None = None,
        setup: Callable[[str], None] | None = None,
        script_override: list[dict] | None = None,
        router_override=None,
        intercept_override=None,
        dialect: str | None = None,
        usage: dict | None = None,
        delay: float = 0.0,
        gateway_model: str = "gateway-1",
        extra_gateways: list | None = None,
    ) -> Env:
        """生成隔离环境并在工作区运行 `setup(ws)`；网关轨自动启动 `TuiScriptedGateway`。"""
        gw_script = None
        gw_router = None
        if self.gateway:
            gw_script = (
                script_override
                if script_override is not None
                else (
                    self.scenario.gateway_script(self.params)
                    if self.scenario.gateway_script is not None
                    else []
                )
            )
            gw_router = (
                router_override
                if router_override is not None
                else (
                    self.scenario.gateway_router(self.params)
                    if self.scenario.gateway_router is not None
                    else None
                )
            )

        env = make_env(
            self.work,
            self.cfg,
            bin_path=self.bin,
            window=window,
            plugins=plugins,
            disabled_plugins=disabled_plugins,
            disallowed_tools=disallowed_tools,
            max_iterations=max_iterations,
            model_windows=model_windows,
            credentials=credentials,
            responses_api=responses_api,
            extra_groups=extra_groups,
            enable_hooks=enable_hooks,
            active_extra=active_extra,
            extra_toml=extra_toml,
            env_extra=env_extra,
            gateway_script=gw_script,
            gateway_router=gw_router,
            gateway_intercept=intercept_override,
            gateway_dialect=dialect or self.scenario.gateway_dialect,
            gateway_usage=usage,
            gateway_delay=delay,
            gateway_model=gateway_model,
            extra_gateways=extra_gateways,
        )
        self.envs.append(env)
        if setup:
            setup(env.ws)
        return env

    def tui(
        self,
        env: Env,
        *,
        args: list[str] | None = None,
        cols: int = 130,
        rows: int = 44,
        wait_boot: bool = True,
    ) -> TuiDriver:
        """在隔离环境里起一个 `zhuye-cli` TUI 进程并等到稳定首屏。"""
        driver = TuiDriver(
            TuiSession(
                _EnvShim(env),
                args=args,
                env=None,
                cols=cols,
                rows=rows,
                binary=Path(self.bin),
            ),
            env,
        )
        self.tuis.append(driver)
        if wait_boot:
            try:
                driver.s.wait_boot(timeout=90.0)
                driver.s.wait_stable(max_wait=12.0, quiet=0.4)
            except AssertionError as e:
                raise TuiDied(f"TUI 启动未到稳定首屏:{e}") from e
        return driver

    def set_effort(self, driver: TuiDriver, level: str) -> None:
        """经 `/effort` 设置思考强度（网关模式省略等待以加速）。"""
        driver.send_slash(f"/effort {level}", settle=0.8)

    def close_all(self) -> None:
        for d in self.tuis:
            try:
                d.s.close()
            except Exception:  # noqa: BLE001 - 收尾尽力而为
                pass
        self.tuis = []
        for env in self.envs:
            env.close_gateways()
        self.envs = []

    # ── 工作区 / git 观测面 ────────────────────────────────────────────────

    def write_file(self, ws: str, rel: str, content: str) -> str:
        path = os.path.join(ws, rel)
        os.makedirs(os.path.dirname(path) or ws, exist_ok=True)
        with open(path, "w", encoding="utf-8") as f:
            f.write(content)
        return path

    def exists(self, ws: str, rel: str) -> bool:
        return os.path.exists(os.path.join(ws, rel))

    def read_file(self, ws: str, rel: str) -> str:
        with open(os.path.join(ws, rel), encoding="utf-8") as f:
            return f.read()

    def commit_subjects(self, ws: str) -> list[str]:
        """工作区 git 仓库的全部提交主题行。"""
        proc = subprocess.run(
            ["git", "log", "--format=%s"],
            cwd=ws,
            capture_output=True,
            text=True,
            timeout=30,
        )
        if proc.returncode != 0:
            return []
        return [line for line in proc.stdout.splitlines() if line.strip()]


def skip_all(cx: Ctx, names: list[str], reason: str) -> None:
    """真模型未按提示走预期路径时，将依赖该路径的检查项标记为 skip。"""
    for name in names:
        cx.checks.skip(name, reason)


def wait_for_file(
    env: Env,
    rel: str,
    timeout: float,
    driver: TuiDriver | None = None,
    respond=None,
) -> bool:
    """等工作区产物落盘；期间继续泵屏幕以消化审批弹层。"""
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if os.path.exists(os.path.join(env.ws, rel)):
            return True
        if driver is not None:
            if not driver.s.alive():
                raise TuiDied("TUI 进程在等待产物时退出")
            screen = screen_text(driver.s)
            consumed = False
            if respond:
                for handler in respond:
                    if handler(driver, screen):
                        consumed = True
                        break
            if not consumed:
                consumed = driver._auto_answers(screen)
            driver._maybe_check_rate_limit(screen)
            time.sleep(0.5)
        else:
            time.sleep(0.3)
    return os.path.exists(os.path.join(env.ws, rel))
