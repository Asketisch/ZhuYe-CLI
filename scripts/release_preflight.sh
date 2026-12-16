#!/usr/bin/env bash
# scripts/release_preflight.sh —— ZhuYe-CLI 发布前本地终检门禁（仅严谨发版时执行，平时不增负）。
#
# 用法:
#   ./scripts/release_preflight.sh             # 标准发版终检:镜像/守卫/fmt + clippy + Windows 交叉 check
#   ./scripts/release_preflight.sh --fast      # 秒级纯静态终检:mirror/runner-tests/YAML/fmt
#   ./scripts/release_preflight.sh --full      # 全量深度终检:标准 + make release-check + dist-dry
#
# 选项:
#   --skip-windows-check   跳过 x86_64-pc-windows-gnu 交叉 typecheck
#   --docker               追加在 Docker 容器内运行跨平台检查（Linux clippy + Windows MSVC xwin）
#   --docker-full          在 Docker 容器内运行全量门禁（含 nextest / release-check）
#   --docker-arch=<arch>   指定 Docker 架构（amd64 / arm64，默认 amd64）
#   -h, --help             显示帮助

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

MODE="standard"
SKIP_WINDOWS_CHECK=false
DOCKER_MODE=""
DOCKER_ARCH="amd64"

for arg in "$@"; do
  case "$arg" in
    --fast) MODE="fast" ;;
    --standard) MODE="standard" ;;
    --full) MODE="full" ;;
    --skip-windows-check) SKIP_WINDOWS_CHECK=true ;;
    --docker) DOCKER_MODE="quick" ;;
    --docker-full) DOCKER_MODE="full" ;;
    --docker-arch=*) DOCKER_ARCH="${arg#--docker-arch=}" ;;
    -h|--help) sed -n '2,15p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "FAIL: 未知参数 $arg" >&2; exit 2 ;;
  esac
done

step() {
  echo
  echo "── [preflight] $* ──"
}

check_yaml_syntax() {
  if command -v actionlint >/dev/null 2>&1; then
    actionlint
    return 0
  fi
  python3 - <<'PY'
from pathlib import Path
import sys

try:
    import yaml  # type: ignore
except ImportError:
    print("提示: 未安装 actionlint 与 PyYAML，跳过 workflow YAML 语法解析（建议 brew install actionlint）")
    sys.exit(0)

for wf in sorted(Path(".github/workflows").glob("*.yml")):
    yaml.safe_load(wf.read_text(encoding="utf-8"))
print("YAML 语法解析通过（提示: 建议再装 actionlint 检查表达式语义）")
PY
}

# ── 1. 秒级静态与守卫检查 ────────────────────────────────────────────────
step "1/3 工作区镜像与调度器门禁 (check_workspace_mirror + runner-tests + release_gate)"
python3 scripts/check_workspace_mirror.py

# verify_scripts 只跑 verify_all.sh 的 --list / --dry-run 与失败路径，不会回调本脚本，无递归风险。
RUNNER_TESTS=(tests.test_runner tests.test_verify_scripts)
# 单测调用 pre-push 门禁时跳过自我递归，避免嵌套无限重入。
if [ "${ZHUYE_IN_RELEASE_GATE_TEST:-0}" != "1" ]; then
  RUNNER_TESTS+=(tests.test_release_gate)
fi
python3 -m unittest -v "${RUNNER_TESTS[@]}"

step "2/3 Workflow YAML 与 Rust 格式检查"
check_yaml_syntax
cargo fmt --all -- --check

if [ "$MODE" = "fast" ]; then
  if [ -n "$DOCKER_MODE" ]; then
    step "Docker 跨平台检查 ($DOCKER_MODE / $DOCKER_ARCH)"
    DOCKER_SCRIPT="$ROOT/scripts/docker_ci.sh"
    [ -x "$DOCKER_SCRIPT" ] || { echo "FAIL: 未找到跨平台 Docker 脚本: $DOCKER_SCRIPT" >&2; exit 1; }
    "$DOCKER_SCRIPT" check --arch "$DOCKER_ARCH" --mode "$DOCKER_MODE"
  fi
  echo
  echo "✅ ZhuYe-CLI release_preflight (--fast) 通过。"
  exit 0
fi

# ── 2. 标准发版终检：CI 同口径 Clippy + Windows 交叉 check ───────────────
step "3/3 CI 同口径 Rust 编译与跨平台检查"
RUSTFLAGS="-D warnings" CARGO_INCREMENTAL=0 \
  cargo clippy --workspace --all-targets --locked -- -D warnings

if ! $SKIP_WINDOWS_CHECK; then
  if rustup target list --installed 2>/dev/null | grep -qx "x86_64-pc-windows-gnu"; then
    # 修复依据（ci.yml Windows 编译面）：本地无 Windows Runner 时先做交叉编译面校验。
    echo "── Windows 目标交叉 typecheck (x86_64-pc-windows-gnu) ──"
    RUSTFLAGS="-D warnings" CARGO_INCREMENTAL=0 \
      cargo check --workspace --all-targets --locked --target x86_64-pc-windows-gnu
  else
    echo "提示: 未安装 rustup target x86_64-pc-windows-gnu，跳过 Windows 交叉 check"
  fi
fi

if [ "$MODE" != "full" ]; then
  if [ -n "$DOCKER_MODE" ]; then
    step "Docker 跨平台检查 ($DOCKER_MODE / $DOCKER_ARCH)"
    DOCKER_SCRIPT="$ROOT/scripts/docker_ci.sh"
    [ -x "$DOCKER_SCRIPT" ] || { echo "FAIL: 未找到跨平台 Docker 脚本: $DOCKER_SCRIPT" >&2; exit 1; }
    "$DOCKER_SCRIPT" check --arch "$DOCKER_ARCH" --mode "$DOCKER_MODE"
  fi
  echo
  echo "✅ ZhuYe-CLI release_preflight (standard) 通过。"
  exit 0
fi

# ── 3. 深度发版终检（--full）：make release-check + 打包预演 ────────────────
step "4/4 深度发版终检 (make release-check + dist-dry)"
make release-check
./scripts/build.sh --dist --dry-run

if [ -n "$DOCKER_MODE" ]; then
  step "Docker 跨平台检查 ($DOCKER_MODE / $DOCKER_ARCH)"
  DOCKER_SCRIPT="$ROOT/scripts/docker_ci.sh"
  [ -x "$DOCKER_SCRIPT" ] || { echo "FAIL: 未找到跨平台 Docker 脚本: $DOCKER_SCRIPT" >&2; exit 1; }
  "$DOCKER_SCRIPT" check --arch "$DOCKER_ARCH" --mode "$DOCKER_MODE"
fi

echo
echo "✅ ZhuYe-CLI release_preflight (--full) 全部通过。"
