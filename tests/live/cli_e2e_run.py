#!/usr/bin/env python3
"""cli_e2e_run.py —— TUI 单场景执行器（由 `cli_e2e.sh` 逐场景调用）。

一个场景一个独立进程：崩溃 / 超时 / TUI 异常均隔离在本进程内，结果经
`--result` JSON 交付，套件入口将每个检查项折算为一条 tcase。

双轨模式：
- `--gateway`：本地多方言 HTTP/SSE 假网关回放预置模型响应（真实 Provider 链路，零 token）；
- 不带 `--gateway`：直连 `cli_e2e.toml` 中的真实外部模型服务运行。

退出码：0 = PASS；2 = SKIP（环境性跳过 / 上游限流 / 真模型跳过 gateway_only）；1 = FAIL。
"""

from __future__ import annotations

import argparse
import json
import os
import sys
import traceback

HERE = os.path.dirname(os.path.abspath(__file__))
if HERE not in sys.path:
    sys.path.insert(0, HERE)

import cli_e2e_lib as lib  # noqa: E402
from cli_e2e_scenarios import SCENARIOS  # noqa: E402


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--scenario", required=True, help="场景名（见 cli_e2e_scenarios）")
    ap.add_argument("--bin", required=True, help="zhuye-cli 二进制路径")
    ap.add_argument("--work", required=True, help="本场景的临时工作根（隔离 HOME / 工作区落此）")
    ap.add_argument("--toml", required=True, help="模型配置 toml（端点 / 运行参数 / 场景参数）")
    ap.add_argument("--result", required=True, help="结果 JSON 输出路径")
    ap.add_argument(
        "--gateway",
        action="store_true",
        help="网关模式（本地假 provider 按真实 HTTP/SSE wire 回放模型响应，零 token）",
    )
    args = ap.parse_args()

    if args.scenario not in SCENARIOS:
        print(f"未知场景：{args.scenario}（可用：{', '.join(sorted(SCENARIOS))}）", file=sys.stderr)
        return 1
    scenario = SCENARIOS[args.scenario]
    cfg = lib.load_config(args.toml)
    # 场景参数 = 注册默认值 ← toml [scenarios.<name>]（字段级覆盖）。
    params = {**scenario.defaults, **(cfg.get("scenarios") or {}).get(args.scenario, {})}

    result = {
        "scenario": scenario.name,
        "title": scenario.title,
        "status": "FAIL",
        "checks": [],
        "metrics": {},
        "session_id": None,
        "work": args.work,
    }
    if not args.gateway and scenario.gateway_only:
        result["status"] = "SKIP"
        result["checks"] = [
            {
                "name": "真实模型适用性",
                "status": "skip",
                "detail": "场景依赖本地网关确定性构造（HTTP 429 注入/特定方言/固定分片），仅在网关模式运行",
            }
        ]
        return finish(result, args.result)

    cx = lib.Ctx(scenario, cfg, params, args.work, args.bin, gateway=args.gateway)
    try:
        scenario.run(cx)
    except lib.WaitTimeout as e:
        cx.checks.add("场景在时限内跑完", False, str(e))
    except lib.TuiDied as e:
        cx.checks.add("TUI 进程存活到场景结束", False, str(e))
    except lib.RateLimited as e:
        # 上游限流 / 配额耗尽属环境原因，非代码缺陷 —— 整场景判 SKIP。
        result["status"] = "SKIP"
        result["checks"] = cx.checks.items + [
            {"name": "未触发上游限流", "status": "skip", "detail": str(e)}
        ]
        return finish(result, args.result)
    except Exception:
        cx.checks.add("场景执行无未捕获异常", False, traceback.format_exc(limit=8))
    finally:
        # 从隔离 HOME 尝试记录首个主会话 ID 供诊断追踪。
        for env in cx.envs:
            files = env.session_files()
            if files:
                result["session_id"] = os.path.splitext(os.path.basename(files[-1]))[0]
                break
        cx.close_all()

    result["checks"] = cx.checks.items
    result["metrics"] = cx.metrics
    result["status"] = cx.checks.status
    return finish(result, args.result)


def finish(result: dict, path: str) -> int:
    with open(path, "w", encoding="utf-8") as f:
        json.dump(result, f, ensure_ascii=False, indent=2)
    print(json.dumps(result, ensure_ascii=False))
    return {"PASS": 0, "SKIP": 2}.get(result["status"], 1)


if __name__ == "__main__":
    sys.exit(main())
