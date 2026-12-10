"""cli_e2e 场景注册表（ZhuYe-CLI 双轨全链路端到端演练，8 组 21 场景）。

每个场景模块导出若干 `lib.Scenario`，在此统一汇总成 `SCENARIOS` 注册表。
`cli_e2e.sh` 直接消费本注册表发现全部场景。

场景分组：
1. `turn`（`sc_turn.py`）              —— 基础问答 / 写工具审批 / Anthropic Messages SSE；
2. `plan`（`sc_plan.py`）              —— Plan 批准开发提交 / 打回修订 / 只读门控；
3. `interact`（`sc_interact.py`）      —— 审批拒绝 / AskUser 双形态 / 流式 Esc 中断恢复；
4. `session`（`sc_session.py`）        —— `--resume` 前缀回放续作 / `/rewind` 回退与 `.bak`；
5. `compact_routing`（`sc_compact_routing.py`） —— `/compact` 摘要压缩 / 429 降级与缓存命中；
6. `orchestration`（`sc_orchestration.py`）    —— `/goal` 自校验闭环 / `/loop` 调度 / 子代理血缘；
7. `persona_reload`（`sc_persona_reload.py`）  —— Persona + 偏好跨端审批 / 配置热重载；
8. `plugins_cli`（`sc_plugins_cli.py`）        —— 插件挂载与门控 / TUI 串联 6 大 Headless CLI。
"""

from __future__ import annotations

import os
import sys

_HERE = os.path.dirname(os.path.abspath(__file__))
if _HERE not in sys.path:
    sys.path.insert(0, _HERE)

import cli_e2e_lib as lib
from . import (
    sc_compact_routing,
    sc_interact,
    sc_orchestration,
    sc_persona_reload,
    sc_plan,
    sc_plugins_cli,
    sc_session,
    sc_turn,
)

_ALL = (
    # 1. 基础轮次与多方言
    sc_turn.TURN_BASIC,
    sc_turn.TURN_TOOL_APPROVE,
    sc_turn.TURN_ANTHROPIC_WIRE,
    # 2. Plan 全生命周期
    sc_plan.PLAN_DEV_COMMIT,
    sc_plan.PLAN_REVISE,
    sc_plan.PLAN_READONLY,
    # 3. 交互控制与恢复
    sc_interact.INTERACT_APPROVAL_DENY,
    sc_interact.INTERACT_ASK_USER,
    sc_interact.INTERACT_INTERRUPT_RECOVER,
    # 4. 会话持久化与回退
    sc_session.SESSION_RESUME,
    sc_session.SESSION_REWIND,
    # 5. 压缩与路由韧性
    sc_compact_routing.COMPACT_MANUAL,
    sc_compact_routing.ROUTING_FAILOVER_CACHE,
    # 6. 编排与定时循环
    sc_orchestration.GOAL_LIFECYCLE,
    sc_orchestration.LOOP_SCHEDULE,
    sc_orchestration.SUBAGENT_LINEAGE,
    sc_orchestration.COORDINATOR_SCRATCHPAD,
    # 7. 个性化与热重载
    sc_persona_reload.PERSONA_PREFERENCE_LOOP,
    sc_persona_reload.CONFIG_HOT_RELOAD,
    # 8. 插件与 Headless CLI 全家桶
    sc_plugins_cli.PLUGIN_SLASH_AND_GATES,
    sc_plugins_cli.CLI_HEADLESS_FULL_CHAIN,
)

SCENARIOS: dict[str, lib.Scenario] = {s.name: s for s in _ALL}
