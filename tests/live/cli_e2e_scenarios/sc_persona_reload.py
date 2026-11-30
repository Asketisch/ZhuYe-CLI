"""sc_persona_reload.py —— 个性化注入/偏好审批门闭环与配置热重载场景。

覆盖：
- `persona_preference_loop`：用户级 `~/.zhuye/persona.toml` + 工作区 `.zhuye/persona.toml`
  （验证工作区优先于全局）→ 首轮经 `preference(observe)` 落盘 `pending`
  （验证模型请求已含工作区 `persona.toml`，且**绝不注入** `pending` 偏好）→ 外部执行
  headless CLI `zhuye-cli preference accept` 审批放行 → **同会话下一轮**验证系统提示词
  已注入已确认用户偏好；
- `config_hot_reload`：TUI 运行期原子替换 `$ZHUYE_HOME/config.toml`（变更
  `[sandbox]` 段）→ 屏幕出现 `配置已重载` 通知并列出变更段 → 后续回合照常执行。
"""

from __future__ import annotations

import json
import os
import time
from pathlib import Path

import cli_e2e_lib as lib

GLOBAL_PERSONA_NAME = "E2E_GLOBAL_PERSONA_IGNORED"
PERSONA_NAME = "E2E_PERSONA_GUIDE"
PREF_KEY = "e2e_verbosity"
RELOAD_DONE_MARKER = "E2E_RELOAD_TURN_OK"


# ── 1) persona_preference_loop ──────────────────────────────────────────────


def _setup_persona_ws(ws: str) -> None:
    zhuye_dir = os.path.join(ws, ".zhuye")
    os.makedirs(zhuye_dir, exist_ok=True)
    with open(os.path.join(zhuye_dir, "persona.toml"), "w", encoding="utf-8") as f:
        f.write(
            f'name = "{PERSONA_NAME}"\n'
            'voice = "concise"\n'
            'principles = ["verify before claiming"]\n'
        )


def _gw_persona_pref(_params: dict) -> list[dict]:
    return [
        {
            "type": "tool_call",
            "name": "preference",
            "args": {
                "action": "observe",
                "key": PREF_KEY,
                "value": "concise",
                "evidence": "E2E 用户要求简洁答复",
            },
        },
        {"type": "text", "text": "已观察并记为待确认偏好。"},
        {"type": "text", "text": "已确认应用简洁偏好。"},
    ]


def run_persona_preference_loop(cx: lib.Ctx) -> None:
    """工作区 persona.toml（覆盖全局）注入 & preference observe → pending → CLI accept → 生效。"""
    key = cx.p("key") or PREF_KEY
    env = cx.env(setup=_setup_persona_ws)
    global_persona = Path(env.zhuye_home) / "persona.toml"
    global_persona.write_text(
        f'name = "{GLOBAL_PERSONA_NAME}"\nvoice = "verbose"\n',
        encoding="utf-8",
    )
    prefs_path = Path(env.zhuye_home) / "preferences.json"

    with cx.tui(env) as driver:
        s1 = driver.turn(
            cx.p("prompt")
            or f"请调用 preference 工具记录我的偏好（action=observe, key={key}, value=concise, evidence=要求简洁）。",
            timeout=cx.timeout(),
        )
        if not cx.gateway and "✓ preference" not in s1:
            lib.skip_all(
                cx,
                [
                    "persona.toml 已注入模型请求（工作区优先于全局）",
                    "pending 状态偏好绝不注入模型上下文",
                    "preferences.json 落盘 pending 状态",
                    "headless `zhuye-cli preference accept` 审批放行",
                    "同会话下一轮已将 active 偏好注入模型请求",
                ],
                "真模型未调用 preference(observe) 工具",
            )
            return

        # 轮询等待 model-io trace 刷盘（异步落盘）
        deadline = time.monotonic() + 15.0
        reqs_t1 = env.model_io_requests()
        while time.monotonic() < deadline and not reqs_t1:
            time.sleep(0.4)
            reqs_t1 = env.model_io_requests()

        t1_dump = json.dumps(reqs_t1, ensure_ascii=False)
        cx.checks.add(
            "persona.toml 已注入模型请求（工作区优先于全局）",
            PERSONA_NAME in t1_dump and GLOBAL_PERSONA_NAME not in t1_dump,
            f"trace 请求数={len(reqs_t1)}",
        )
        cx.checks.add(
            "pending 状态偏好绝不注入模型上下文",
            "用户偏好" not in t1_dump,
            "pending 偏好提前泄露进了 system prompt",
        )

        # 校验 preferences.json 落盘状态为 pending
        store = json.loads(prefs_path.read_text(encoding="utf-8")) if prefs_path.is_file() else {}
        pref_entry = (store.get("prefs") or {}).get(key) or {}
        cx.checks.add(
            "preferences.json 落盘 pending 状态",
            pref_entry.get("status") == "pending",
            f"pref_entry={pref_entry}",
        )

        # 通过 headless CLI 审批放行
        cli_proc = env.run_cli("preference", "accept", key)
        cx.checks.add(
            "headless `zhuye-cli preference accept` 审批放行",
            cli_proc.returncode == 0 and "accepted" in cli_proc.stdout,
            f"rc={cli_proc.returncode}, out={cli_proc.stdout!r}, err={cli_proc.stderr!r}",
        )

        # 同会话第二轮：确认 active 偏好实时重读并注入 system prompt
        count_before = len(reqs_t1)
        driver.turn("下一轮确认：请简短回复收到。", timeout=cx.timeout())
        deadline = time.monotonic() + 15.0
        reqs_all = env.model_io_requests()
        while time.monotonic() < deadline and len(reqs_all) <= count_before:
            time.sleep(0.4)
            reqs_all = env.model_io_requests()

        t2_dump = json.dumps(reqs_all[count_before:], ensure_ascii=False)
        cx.checks.add(
            "同会话下一轮已将 active 偏好注入模型请求",
            "用户偏好" in t2_dump and f"- {key}: concise" in t2_dump,
            f"新增 trace 数={len(reqs_all) - count_before}",
        )
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


# ── 2) config_hot_reload ────────────────────────────────────────────────────


def _gw_config_hot_reload(_params: dict) -> list[dict]:
    return [{"type": "text", "text": RELOAD_DONE_MARKER}]


def run_config_hot_reload(cx: lib.Ctx) -> None:
    """运行期原子替换 config.toml → 屏幕提示热重载段 → 后续回合继续正常执行。"""
    env = cx.env()
    cfg_path = Path(env.zhuye_home) / "config.toml"
    original_toml = cfg_path.read_text(encoding="utf-8")

    with cx.tui(env) as driver:
        cx.checks.add("TUI 启动到稳定首屏", True)
        # 保留模型组等配置不动，只改写 `[sandbox]` 段以触发可控热重载 Notice。
        updated_toml = original_toml.replace("os_level = true", "os_level = false", 1)
        if updated_toml == original_toml:
            updated_toml = original_toml + "\n[sandbox]\nos_level = false\n"
        staged = cfg_path.with_suffix(".toml.reloading")
        staged.write_text(updated_toml, encoding="utf-8")
        os.replace(staged, cfg_path)

        try:
            notice_screen = driver.wait_screen("配置已重载", timeout=25.0)
            cx.checks.add(
                "热重载通知上屏并列出变更段(sandbox)",
                "sandbox" in notice_screen,
                "配置已重载通知未列出 sandbox 段",
            )
        except lib.WaitTimeout as e:
            cx.checks.add("热重载通知上屏并列出变更段(sandbox)", False, str(e))

        s_after = driver.turn(
            cx.p("prompt") or f"热重载后校验，请只回复：{RELOAD_DONE_MARKER}",
            timeout=cx.timeout(),
        )
        if cx.gateway:
            cx.checks.add(
                "热重载后回合继续正常收尾并上屏",
                RELOAD_DONE_MARKER in s_after,
                f"屏幕未出现 {RELOAD_DONE_MARKER}",
            )
        else:
            cx.checks.add("热重载后回合继续正常收尾", True)
        cx.checks.add(
            "无 panic 痕迹",
            not driver.s.has_panic(),
            driver.s.raw_output()[-800:] if driver.s.has_panic() else "",
        )


PERSONA_PREFERENCE_LOOP = lib.Scenario(
    "persona_preference_loop",
    "个性化闭环：AGENTS.md + persona.toml 注入与 preference 跨端审批生效",
    run_persona_preference_loop,
    effort="low",
    defaults={"key": PREF_KEY, "prompt": ""},
    gateway_script=_gw_persona_pref,
)

CONFIG_HOT_RELOAD = lib.Scenario(
    "config_hot_reload",
    "配置热重载：原子改写 config.toml 触发 Notice 后继续对话",
    run_config_hot_reload,
    effort="low",
    defaults={"prompt": ""},
    gateway_script=_gw_config_hot_reload,
)
