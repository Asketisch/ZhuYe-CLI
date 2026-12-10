#!/usr/bin/env bash
# tests/e2e_gateway/run.sh —— ZhuYe-CLI 真实 HTTP/SSE 调用路径的离线门禁（零 token）。
#
# ## 定位：真 Provider + reqwest HTTP/SSE Wire 也能零成本进 CI
#
# 对标 submodule `zhuye-agent/tests/e2e_gateway/run.sh`：
# `tests/functional/` 使用进程内 `ZHUYE_MODEL=mock/mock-1`，绕过 HTTP 传输、
# SSE 解析、缓存分段与 429 路由降级；本套件为 `tests/live/cli_e2e.sh` 接上
# 本地假 provider（`tests/live/tui_gateway.py` 只读复用 submodule `ScriptedGateway`），
# 运行全部 8 组 21 个全链路场景，走完整真实的 HTTP/SSE 路径，同时保持零 token、零外网、100% 确定性。
#
# 用法：
#   ./tests/run_all.sh e2e-gateway
#   bash tests/e2e_gateway/run.sh
#
# 环境变量：
#   ZHUYE_CLI_BIN        —— 被测二进制（默认 target/release/zhuye-cli）
#   ZHUYE_E2E_TIMEOUT    —— 单场景超时秒数（默认 180）
#   ZHUYE_E2E_KEEP=1     —— 保留临时目录供排障
#   ZHUYE_E2E_SCENARIOS  —— 只跑指定场景（空格分隔）

set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/../lib.sh"

cd "$ROOT"

echo "── ZhuYe-CLI 真实 HTTP/SSE 调用路径 · 网关门禁（本地假 provider，零 token）──"

# ── 0. 门禁前置产物与依赖校验（不悄悄代建，保证被测对象确定性）────────────────
BIN="${ZHUYE_CLI_BIN:-$ROOT/target/release/zhuye-cli}"
if [ ! -x "$BIN" ]; then
    echo "  [FAIL] 缺少可执行 release 二进制：$BIN（请先执行 cargo build --release -p zhuye-cli）" >&2
    exit 1
fi
if ! require_cmd python3; then
    echo "  [INFRA] 网关门禁需要 python3" >&2
    exit 2
fi
if ! python3 -c "import pyte" 2>/dev/null; then
    echo "  [INFRA] 网关门禁需要 pyte（pip install pyte）" >&2
    exit 2
fi

# ── 1. 运行全量 TUI 全链路演练套件（网关轨道）────────────────────────────────
export ZHUYE_E2E_BIN="$BIN"
if ZHUYE_E2E_GATEWAY=1 bash "$HERE/../live/cli_e2e.sh"; then
    echo
    echo "══════════════ ZhuYe-CLI 网关门禁通过（零 token）══════════════"
    exit 0
else
    echo
    echo "══════════════ ZhuYe-CLI 网关门禁存在失败 ══════════════"
    exit 1
fi
