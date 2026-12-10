#!/usr/bin/env bash
# tests/live/cli_e2e.sh —— ZhuYe-CLI 双轨真实 Wire 全链路演练套件。
#
# ## 双轨定位：本地多方言网关回放（进门禁） + 真模型在线演练
#
#   1) 网关模式（ZHUYE_E2E_GATEWAY=1）：zhuye-cli 走 100% 真实的 Provider +
#      reqwest HTTP/SSE 代码路径，对端由本地 TuiScriptedGateway（复用
#      submodule ScriptedGateway）回放预置响应数据 —— 零 token、零外网、
#      100% 确定性，经 `tests/e2e_gateway/run.sh` 纳入门禁。
#   2) 真模型模式（ZHUYE_LIVE=1）：对接 `cli_e2e.toml` 配置的真实推理端点，
#      验证真实模型的工具决策、Plan 编排与多轮交互（手动/夜间触发）。
#
# 每个场景一个独立进程（崩溃 / 超时 / 沙箱互相隔离）；每个检查项折成一条 tcase。
#
# ## 用法
#
#   # 默认跳过（不发任何网络请求，退出码 0）
#   bash tests/live/cli_e2e.sh
#
#   # 1) 网关模式（真实 HTTP/SSE wire，零 token）
#   ZHUYE_E2E_GATEWAY=1 bash tests/live/cli_e2e.sh
#
#   # 2) 真模型模式（需要 cli_e2e.toml 端点可达）
#   ZHUYE_LIVE=1 bash tests/live/cli_e2e.sh
#
# 常用环境变量：
#   ZHUYE_E2E_TOML      —— 模型配置路径（网关模式默认读 cli_e2e.example.toml；
#                          真模型模式依次找 cli_e2e.toml → zhuye-agent/tests/live/cli_e2e.toml）
#   ZHUYE_E2E_BIN       —— zhuye-cli 二进制（默认走 ensure_release_binary 对齐源码）
#   ZHUYE_E2E_SCENARIOS —— 空格分隔的场景过滤列表（默认跑全量 8 组 21 场景）
#   ZHUYE_E2E_KEEP=1    —— 保留临时目录（运行日志 / 会话落盘 / result.json）供排障
#   ZHUYE_E2E_TIMEOUT   —— 单场景墙钟超时秒数（网关默认 180，真模型默认 1500）

set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/../lib.sh"

# ── 1. 模式门控（先判定跳过，避免默认空跑触发构建或网络请求）──────────────────
GATEWAY="${ZHUYE_E2E_GATEWAY:-0}"
LIVE="${ZHUYE_LIVE:-0}"
if [ "$GATEWAY" != "1" ] && [ "$LIVE" != "1" ]; then
    echo "  [SKIP] TUI 全链路演练套件 —— 未设 ZHUYE_E2E_GATEWAY=1（网关）或 ZHUYE_LIVE=1（真模型），默认不发网络请求"
    exit 0
fi

if ! require_cmd python3; then
    echo "  [SKIP] 未找到 python3；演练套件跳过"
    exit 0
fi
if ! python3 -c "import pyte" 2>/dev/null; then
    if [ "$GATEWAY" = "1" ]; then
        echo "  [INFRA] 网关门禁需要 pyte（pip install pyte）" >&2
        exit 2
    fi
    echo "  [SKIP] 未安装 pyte（pip install pyte）；演练套件跳过"
    exit 0
fi

# ── 2. 被测二进制校验 ──────────────────────────────────────────────────────
if [ -n "${ZHUYE_E2E_BIN:-}" ]; then
    BIN="$ZHUYE_E2E_BIN"
elif [ "$GATEWAY" = "1" ]; then
    # 网关模式先看 ZHUYE_CLI_BIN 或 release 产物；直接由 run.sh 呼叫时外部已校验。
    ensure_release_binary
    BIN="$ZHUYE_CLI_BIN"
else
    ensure_release_binary
    BIN="$ZHUYE_CLI_BIN"
fi
[ -x "$BIN" ] || { tcase "zhuye-cli 二进制可执行：$BIN" false; tfinish; exit 1; }

# ── 3. 配置与超时加载 ──────────────────────────────────────────────────────
KEEP="${ZHUYE_E2E_KEEP:-0}"
if [ "$GATEWAY" = "1" ]; then
    TIMEOUT="${ZHUYE_E2E_TIMEOUT:-180}"
    TOML="${ZHUYE_E2E_TOML:-$HERE/cli_e2e.example.toml}"
else
    TIMEOUT="${ZHUYE_E2E_TIMEOUT:-1500}"
    TOML="${ZHUYE_E2E_TOML:-}"
    if [ -z "$TOML" ] && [ -f "$HERE/cli_e2e.toml" ]; then
        TOML="$HERE/cli_e2e.toml"
    fi
    if [ -z "$TOML" ] && [ -f "$ROOT/zhuye-agent/tests/live/cli_e2e.toml" ]; then
        TOML="$ROOT/zhuye-agent/tests/live/cli_e2e.toml"
    fi
    if [ -z "$TOML" ]; then
        if [ -f "$HERE/cli_e2e.example.toml" ]; then
            cp "$HERE/cli_e2e.example.toml" "$HERE/cli_e2e.toml"
            echo "  [SKIP] 已从模板生成 $HERE/cli_e2e.toml —— 请填写真实模型端点后重跑 ZHUYE_LIVE=1"
            exit 0
        fi
        echo "  [SKIP] 找不到模型配置（请设 ZHUYE_E2E_TOML 指向 cli_e2e.toml）"
        exit 0
    fi
fi

[ -f "$TOML" ] || { tcase "测试配置可读：$TOML" false; tfinish; exit 1; }

# ── 4. 场景清单（来自注册表；可用 ZHUYE_E2E_SCENARIOS 过滤）────────────────
SCENARIOS=$(python3 - "$HERE" << 'PYEOF'
import sys
sys.path.insert(0, sys.argv[1])
from cli_e2e_scenarios import SCENARIOS
print(" ".join(SCENARIOS.keys()))
PYEOF
)
if [ -n "${ZHUYE_E2E_SCENARIOS:-}" ]; then
    SCENARIOS="$ZHUYE_E2E_SCENARIOS"
fi
if [ -z "$SCENARIOS" ]; then
    tcase "场景注册表可读" false
    tfinish
    exit 1
fi

if [ "$GATEWAY" = "1" ]; then
    echo "  模式：网关（真实 HTTP/SSE wire + TuiScriptedGateway 确定性回放，零 token）"
else
    echo "  模式：真模型（外部真实端点）"
fi
echo "  配置：$TOML"
echo "  二进制：$BIN"
echo "  场景：$SCENARIOS"

# ── 5. 逐场景执行（一场景一进程：崩溃 / 超时互不牵连）────────────────────────
SUITE_WORK="$(mktemp -d "${TMPDIR:-/tmp}/zhuye-cli-e2e-suite.XXXXXX")"
# coordinator 场景以 [coordinator] enabled = true 起进程,场景进程退出后会在 /tmp 留下
# 孤儿 scratchpad(引擎只建不删,详见 lib.sh「coordinator scratchpad 清扫」)。进套件前
# 先快照既有目录,收尾只清本次新增且属主已退出的;KEEP=1 时便笺随排障现场一并保留。
SCRATCH_SNAPSHOT="$(mktemp "${TMPDIR:-/tmp}/zhuye-cli-e2e-scratch.XXXXXX")"
list_scratchpad_dirs > "$SCRATCH_SNAPSHOT"
cleanup() {
    if [ "$KEEP" != "1" ]; then
        rm -rf "$SUITE_WORK"
        gc_scratchpads_since "$SCRATCH_SNAPSHOT"
    else
        echo "  [keep] 临时目录保留：$SUITE_WORK"
    fi
    rm -f "$SCRATCH_SNAPSHOT"
}
trap cleanup EXIT

for scenario in $SCENARIOS; do
    echo
    echo "  ── 场景：$scenario ──"
    SC_DIR="$SUITE_WORK/$scenario"
    RESULT="$SC_DIR/result.json"
    mkdir -p "$SC_DIR"

    ARGS=(--scenario "$scenario" --bin "$BIN" --work "$SC_DIR/ws-root"
          --toml "$TOML" --result "$RESULT")
    [ "$GATEWAY" = "1" ] && ARGS+=(--gateway)

    run_with_timeout "$TIMEOUT" python3 "$HERE/cli_e2e_run.py" "${ARGS[@]}" \
        > "$SC_DIR/run.out" 2> "$SC_DIR/run.err"
    rc=$?
    if [ "$rc" = "124" ]; then
        tcase "$scenario · 场景执行未超时(${TIMEOUT}s)" bash -c \
            'printf "超时 %ss：可能是端点慢或 TUI 阻塞，请翻 run.err 与 result.json\n" "$1"; exit 1' _ "$TIMEOUT"
        tail -10 "$SC_DIR/run.err" 2>/dev/null | sed 's/^/         │ /'
        continue
    fi
    if [ "$rc" != "0" ] && [ "$rc" != "2" ] && [ ! -s "$RESULT" ]; then
        tcase "$scenario · 场景执行器正常产出结果" false
        tail -20 "$SC_DIR/run.err" 2>/dev/null | sed 's/^/         │ /'
        continue
    fi

    # 将每个检查项折算为一条 tcase（带场景名前缀便于定位）。
    while IFS=$'\t' read -r status name detail; do
        [ -z "$name" ] && continue
        case "$status" in
            ok)
                tcase "$scenario · $name" true
                ;;
            FAIL)
                # 失败细节直接打 stderr:tcase 会吞掉命令 stdout(>/dev/null),
                # 不补这一行 CI 日志里只有用例名,排障时看不到 approved=0 之类的关键现场。
                tcase "$scenario · $name" false
                printf '         │ %s\n' "$detail" >&2
                ;;
            *)
                echo "  [skip] $scenario · $name —— $detail"
                ;;
        esac
    done < <(python3 - "$RESULT" << 'PYEOF'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as f:
    result = json.load(f)
for item in result.get("checks", []):
    status = item.get("status")
    tag = "ok" if status == "pass" else ("FAIL" if status == "fail" else "SKIP")
    detail = (item.get("detail") or "").replace("\n", " ⏎ ")
    print(f"{tag}\t{item.get('name')}\t{detail}")
PYEOF
    )
done

echo
echo "  结果 JSON 目录：$SUITE_WORK"

# ── 6. 收尾清扫:不让门禁每跑一次就在 /tmp 留孤儿 scratchpad ─────────────────
# coordinator 场景的每个场景进程退出后都会留一份 /tmp/zhuye-<pid>(引擎只建不删)。
# 先清后验:清掉本次新增且属主已退出的目录,再把「清完无残留」折成一条 tcase 进
# 门禁 —— 清扫助手失效会在这里响,而不是悄悄堆垃圾。异常中途退出由 trap 兜底清。
if [ "$KEEP" = "1" ]; then
    echo "  [skip] coordinator scratchpad 清扫 —— ZHUYE_E2E_KEEP=1,便笺随排障现场一并保留"
else
    gc_scratchpads_since "$SCRATCH_SNAPSHOT"
    tcase "coordinator scratchpad 无残留(本次新增且属主进程已退出的目录已清)" \
        no_stale_scratchpads_since "$SCRATCH_SNAPSHOT"
fi
tfinish
