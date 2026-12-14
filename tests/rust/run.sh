#!/usr/bin/env bash
# tests/rust/run.sh —— Rust 侧测试总入口。
#
# 依次执行:
#   1. workspace_tests.sh   cargo test / clippy / fmt / doc
#   2. cli_core.sh          顶层 CLI 参数矩阵(--help / --version / --cwd / 分派)
#   3. cli_modules.sh       session / traces 参数矩阵与输出契约
#   4. build_tooling.sh     构建工具面(Makefile 清理目标 gc / gc-deep 语义)
#
# `ZHUYE_SKIP_WORKSPACE=1` 时跳过第 1 步 —— CI 的功能门禁入口用此模式:
# 那部分由既有 CI job 覆盖,避免重复消耗 CI 时间。
#
# 全程离线(ZHUYE_MODEL=mock/mock-1)+ 隔离 HOME,不污染真实 ~/.zhuye。
# 退出码 0 = 全部通过。

set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/../lib.sh"

cd "$ROOT"

# 被测二进制不存在则构建(幂等);profile 跟随 lib.sh 的 ZHUYE_TEST_PROFILE。
if [ ! -x "$ZHUYE_CLI_BIN" ]; then
    echo "── 构建 $ZHUYE_TEST_PROFILE 二进制 ──"
    cargo build --profile "$ZHUYE_TEST_PROFILE" -p zhuye-cli --quiet || exit 2
fi

TOTAL_RC=0

if [ "${ZHUYE_SKIP_WORKSPACE:-0}" = "1" ]; then
    echo
    echo "════════════════════════════════════════════════"
    echo "  1/4 workspace 测试 —— 跳过(ZHUYE_SKIP_WORKSPACE=1)"
    echo "════════════════════════════════════════════════"
else
    echo
    echo "════════════════════════════════════════════════"
    echo "  1/4 workspace 测试(cargo test + clippy + fmt + doc)"
    echo "════════════════════════════════════════════════"
    bash "$HERE/workspace_tests.sh" || TOTAL_RC=1
fi

echo
echo "════════════════════════════════════════════════"
echo "  2/4 顶层 CLI 参数矩阵"
echo "════════════════════════════════════════════════"
bash "$HERE/cli_core.sh" || TOTAL_RC=1

echo
echo "════════════════════════════════════════════════"
echo "  3/4 session / traces 参数矩阵"
echo "════════════════════════════════════════════════"
bash "$HERE/cli_modules.sh" || TOTAL_RC=1

echo
echo "════════════════════════════════════════════════"
echo "  4/4 构建工具面(Makefile 清理目标语义)"
echo "════════════════════════════════════════════════"
bash "$HERE/build_tooling.sh" || TOTAL_RC=1

echo
if [ "$TOTAL_RC" -eq 0 ]; then
    echo "  ✅ Rust 测试套件全部通过"
else
    echo "  ❌ Rust 测试套件存在失败(见上方 [FAIL] 行)"
fi
exit "$TOTAL_RC"
