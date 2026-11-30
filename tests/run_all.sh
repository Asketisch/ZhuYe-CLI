#!/usr/bin/env bash
# tests/run_all.sh —— 全量测试入口:能力覆盖层 + Rust 侧 + 覆盖自审。
#
# 用法:
#   ./tests/run_all.sh              # 全部离线默认入口（functional + rust + audit）
#   ./tests/run_all.sh functional   # 能力覆盖层(真二进制 + pty 行为断言)
#   ./tests/run_all.sh rust         # Rust 侧(cargo test/clippy/fmt/doc + CLI 参数矩阵)
#   ./tests/run_all.sh audit        # 覆盖自审(slash 命令 × 测试矩阵的差集核对)
#   ./tests/run_all.sh e2e-gateway  # 真实 HTTP/SSE 全链路网关门禁(本地假 provider,零 token)
#   ./tests/run_all.sh live         # live 端到端(需真实 LLM,默认 SKIP;有 cli_e2e.toml 时串联 cli_e2e)
#   ./tests/run_all.sh live-e2e     # 只跑场景化全链路演练(cli_e2e.sh)
#   ./tests/run_all.sh live-full    # 实模型全功能实战组(test_full_feature_live.py)
#   ./tests/run_all.sh live-practice # 免费模型横向对比演练(practice.py)
#
# `functional` 是 CI 的门禁入口:跳过 cargo test / clippy / fmt / doc
# (那部分由既有 CI job 覆盖),跑真正的功能覆盖。
#
# 全程离线(ZHUYE_MODEL=mock/mock-1)+ 隔离 HOME,不污染真实 ~/.zhuye。
# 退出码 0 = 全部通过。

set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/lib.sh"

SUITES=("functional" "rust" "audit")
if [ $# -gt 0 ]; then
    SUITES=("$@")
fi

cd "$ROOT"

# release 二进制与源码对齐(每次 cargo 增量校验,详见 lib.sh 注释)
ensure_release_binary

OVERALL=0
for s in "${SUITES[@]}"; do
    case "$s" in
        functional)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:functional(能力覆盖层)"
            echo "╚══════════════════════════════════════════════════╝"
            # 能力覆盖层只跑 pytest + CLI 参数矩阵,不含 cargo 编译面 ——
            # 编译面由 rust 套件负责,两者不重复。
            if bash "$HERE/functional/run.sh"; then
                echo "  ✅ functional 通过"
            else
                echo "  ❌ functional 失败"
                OVERALL=1
            fi
            ;;
        rust)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:rust"
            echo "╚══════════════════════════════════════════════════╝"
            if bash "$HERE/rust/run.sh"; then
                echo "  ✅ rust 通过"
            else
                echo "  ❌ rust 失败"
                OVERALL=1
            fi
            ;;
        audit)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:audit(覆盖自审)"
            echo "╚══════════════════════════════════════════════════╝"
            if python3 "$HERE/tools/coverage_audit.py" --strict; then
                echo "  ✅ audit 通过"
            else
                echo "  ❌ audit 失败(有未覆盖的 slash 命令)"
                OVERALL=1
            fi
            ;;
        e2e-gateway)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:e2e-gateway(真实 HTTP/SSE 全链路门禁,零 token)"
            echo "╚══════════════════════════════════════════════════╝"
            if bash "$HERE/e2e_gateway/run.sh"; then
                echo "  ✅ e2e-gateway 通过"
            else
                echo "  ❌ e2e-gateway 失败"
                OVERALL=1
            fi
            ;;
        live)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:live(需真实 LLM)"
            echo "╚══════════════════════════════════════════════════╝"
            # 走 tests/live/run.sh(未设 ZHUYE_LIVE=1 时安全 SKIP,默认排除极重的 full_feature);
            # 若存在 tests/live/cli_e2e.toml 或显式设 ZHUYE_LIVE_WITH_E2E=1,串联跑全链路演练。
            if bash "$HERE/live/run.sh" -k "not full_feature" && \
               { [ "${ZHUYE_LIVE_WITH_E2E:-0}" != "1" ] && [ ! -f "$HERE/live/cli_e2e.toml" ] || bash "$HERE/live/cli_e2e.sh"; }; then
                echo "  ✅ live 通过"
            else
                echo "  ❌ live 失败"
                OVERALL=1
            fi
            ;;
        live-e2e)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:live-e2e(场景化全链路演练)"
            echo "╚══════════════════════════════════════════════════╝"
            if bash "$HERE/live/cli_e2e.sh"; then
                echo "  ✅ live-e2e 通过"
            else
                echo "  ❌ live-e2e 失败"
                OVERALL=1
            fi
            ;;
        live-full)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:live-full(实模型全功能实战)"
            echo "╚══════════════════════════════════════════════════╝"
            if bash "$HERE/live/run.sh" -k full_feature; then
                echo "  ✅ live-full 通过"
            else
                echo "  ❌ live-full 失败"
                OVERALL=1
            fi
            ;;
        live-practice)
            echo
            echo "╔══════════════════════════════════════════════════╗"
            echo "  套件:live-practice(免费模型横向对比)"
            echo "╚══════════════════════════════════════════════════╝"
            if python3 "$HERE/live/practice.py"; then
                echo "  ✅ live-practice 通过"
            else
                echo "  ❌ live-practice 失败"
                OVERALL=1
            fi
            ;;
        *)
            echo "未知套件:$s(可选:functional / rust / audit / e2e-gateway / live / live-e2e / live-full / live-practice)" >&2
            exit 2
            ;;
    esac
done

echo
if [ "$OVERALL" -eq 0 ]; then
    echo "══════════════ 全部测试套件通过 ══════════════"
else
    echo "══════════════ 存在失败套件(见上)══════════════"
fi
exit "$OVERALL"
