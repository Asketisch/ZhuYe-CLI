#!/usr/bin/env bash
# ── ZhuYe-CLI 跨平台构建脚本 ───────────────────────────────────────
# 编译 `zhuye-cli` 二进制,可选打包成平台分发包。
#
# 核心 crate 由 `zhuye-agent/` submodule 提供,打包前会检查 submodule
# 是否已初始化,未初始化时提示 `git submodule update --init --recursive`。
#
# 用法:
#   ./scripts/build.sh                            # 编译(release,默认)
#   ./scripts/build.sh --fast                     # release-fast profile(无 LTO,快)
#   ./scripts/build.sh --install                  # 编译 + 安装到 /usr/local/bin(需 sudo)
#   ./scripts/build.sh --dist                     # 编译 + 打包成平台包到 dist/
#   ./scripts/build.sh --dist --target=<triple>   # 交叉编译 + 打包
#   ./scripts/build.sh --dry-run                  # 只打印命令不执行
#   ./scripts/build.sh --help
#
# --dist 打包格式(三平台统一压缩包,TUI 作为终端工具无需 DMG 拖拽体验):
#   macOS    → tar.gz
#   Linux    → tar.gz
#   Windows  → zip
# ────────────────────────────────────────────────────────────────────────
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
BINARY_NAME="zhuye-cli"
INSTALL_DIR="/usr/local/bin"

usage() {
    cat <<EOF
Usage: $(basename "$0") [OPTIONS]

选项:
  --fast             用 release-fast profile(无 LTO,增量编译快)
                     默认: release(LTO,体积小)
  --install          编译 + 安装到 ${INSTALL_DIR}/(需 sudo)
  --dist             编译 + 打包成平台分发包到 dist/
  --locked           透传 --locked 给 cargo（CI / 发布构建推荐）
  --target=TRIPLE    指定 rustc target(交叉编译)
  --dry-run          只打印命令不实际执行
  -h, --help         显示本帮助

环境变量:
  ZHUYE_CARGO_SUBCMD  cargo 子命令（默认 build；交叉 Linux ARM64 可传 zigbuild）

--dist 各平台打包格式:
  macOS / Linux → tar.gz
  Windows       → zip

示例:
  ./scripts/build.sh                          # 编译(release)
  ./scripts/build.sh --fast                   # 快速编译(开发循环)
  ./scripts/build.sh --dist                   # 打包当前平台分发包
  ./scripts/build.sh --dist --target=x86_64-unknown-linux-gnu
EOF
}

# ── 默认值 ────────────────────────────────────────────────────────────
USE_FAST=false
DO_INSTALL=false
DO_DIST=false
USE_LOCKED=false
DRY_RUN=false
TARGET_OVERRIDE=""

# ── 参数解析 ──────────────────────────────────────────────────────────
while [[ $# -gt 0 ]]; do
    arg="$1"
    case "$arg" in
        --fast)     USE_FAST=true; shift ;;
        --install)  DO_INSTALL=true; shift ;;
        --dist)     DO_DIST=true; shift ;;
        --locked)   USE_LOCKED=true; shift ;;
        --dry-run)  DRY_RUN=true; shift ;;
        --target)   TARGET_OVERRIDE="${2:?--target requires a value}"; shift 2 ;;
        --target=*) TARGET_OVERRIDE="${arg#--target=}"; shift ;;
        -h|--help)  usage; exit 0 ;;
        *)          echo "未知选项: $1" >&2; usage; exit 1 ;;
    esac
done

# ── 辅助:打印 + 执行(尊重 DRY_RUN)──────────────────────────────────
run() {
    echo "+ $*"
    if ! $DRY_RUN; then
        eval "$@"
    fi
}

# ── OS 检测 ───────────────────────────────────────────────────────────
OS_NAME="$(uname -s)"
case "$OS_NAME" in
    Darwin)         PLATFORM="macos" ;;
    Linux)          PLATFORM="linux" ;;
    MINGW*|MSYS*|CYGWIN*) PLATFORM="windows" ;;
    *)
        echo "不支持的 OS: $OS_NAME" >&2
        exit 1
        ;;
esac

# ── submodule 检查:TUI 依赖 zhuye-agent/ submodule 提供核心 crate ──
SUBMODULE_DIR="${REPO_ROOT}/zhuye-agent"
if [[ ! -f "${SUBMODULE_DIR}/Cargo.toml" ]]; then
    echo "✗ zhuye-agent submodule 未初始化:缺少 ${SUBMODULE_DIR}/Cargo.toml" >&2
    echo "  请先运行:git submodule update --init --recursive" >&2
    if ! $DRY_RUN; then
        exit 1
    fi
    echo "  (dry-run 模式:继续)" >&2
fi

# ── profile 决策 ──────────────────────────────────────────────────────
if $USE_FAST; then
    PROFILE="release-fast"
    CARGO_PROFILE_FLAG="--profile release-fast"
    BIN_SUBDIR="release-fast"
else
    PROFILE="release"
    CARGO_PROFILE_FLAG="--release"
    BIN_SUBDIR="release"
fi

# ── target 参数(交叉编译)────────────────────────────────────────────
# 支持 cargo-zigbuild 的 glibc 版本后缀（如 aarch64-unknown-linux-gnu.2.35）：
# 传给 cargo 的保留原始 --target，产物目录与打包三元组去掉后缀归一化。
CARGO_SUBCMD="${ZHUYE_CARGO_SUBCMD:-build}"
if [[ ! "$CARGO_SUBCMD" =~ ^[a-zA-Z0-9_-]+$ ]]; then
    echo "✗ 非法 ZHUYE_CARGO_SUBCMD: ${CARGO_SUBCMD}" >&2
    exit 1
fi
LOCKED_FLAG=""
if $USE_LOCKED; then
    LOCKED_FLAG="--locked"
fi
TARGET_ARGS=()
TARGET_SUBDIR=""
TARGET_DIR_TRIPLE=""
PACK_PLATFORM="$PLATFORM"
if [[ -n "$TARGET_OVERRIDE" ]]; then
    TARGET_ARGS=(--target "$TARGET_OVERRIDE")
    TARGET_DIR_TRIPLE="$TARGET_OVERRIDE"
    if [[ "$TARGET_DIR_TRIPLE" =~ ^(.+-linux-(gnu|musl))\.[0-9]+(\.[0-9]+)*$ ]]; then
        TARGET_DIR_TRIPLE="${BASH_REMATCH[1]}"
    fi
    TARGET_SUBDIR="${TARGET_DIR_TRIPLE}/"
    # 按目标三元组派发打包格式与可执行后缀，避免交叉编译误按宿主 OS 分支。
    case "$TARGET_DIR_TRIPLE" in
        *apple-darwin*) PACK_PLATFORM="macos" ;;
        *windows*)      PACK_PLATFORM="windows" ;;
        *linux*)        PACK_PLATFORM="linux" ;;
    esac
fi

# 版本号:从 root Cargo.toml [workspace.package] 提取
extract_version() {
    awk -F'=' '
        /^\[workspace\.package\]/ { in_pkg=1; next }
        /^\[/ { in_pkg=0 }
        in_pkg && $1 ~ /^version[[:space:]]*$/ { gsub(/[ "]/,"",$2); print $2; exit }
    ' "${REPO_ROOT}/Cargo.toml"
}
VERSION="$(extract_version)"

# 二进制产物路径(按目标平台判定 .exe 后缀)
case "$PACK_PLATFORM" in
    windows) BIN_PATH="${REPO_ROOT}/target/${TARGET_SUBDIR}${BIN_SUBDIR}/${BINARY_NAME}.exe" ;;
    *)       BIN_PATH="${REPO_ROOT}/target/${TARGET_SUBDIR}${BIN_SUBDIR}/${BINARY_NAME}" ;;
esac

echo "── ZhuYe-CLI 构建 ──────────────────────────────────────"
echo "宿主平台:      $PLATFORM ($OS_NAME)"
echo "目标打包平台:  $PACK_PLATFORM"
echo "cargo 子命令:  $CARGO_SUBCMD"
echo "profile:       $PROFILE"
echo "target:        ${TARGET_OVERRIDE:-<host>}"
echo "locked:        $USE_LOCKED"
echo "产物路径:      ${BIN_PATH#"$REPO_ROOT"/}"
echo "version:       ${VERSION:-<unknown>}"
echo "dist:          $DO_DIST"
echo "install:       $DO_INSTALL"
echo "dry-run:       $DRY_RUN"
echo "───────────────────────────────────────────────────────────"

# ── 工具链检查 ────────────────────────────────────────────────────────
need_cmd() {
    command -v "$1" >/dev/null 2>&1 || {
        echo "缺少必需工具: $1" >&2
        exit 1
    }
}
need_cmd cargo
need_cmd rustc

# ── 编译 ──────────────────────────────────────────────────────────────
echo "→ 编译 ${BINARY_NAME} (${PROFILE}, cargo ${CARGO_SUBCMD}) ..."
run "cargo ${CARGO_SUBCMD} ${CARGO_PROFILE_FLAG} ${LOCKED_FLAG} ${TARGET_ARGS[*]:-} -p ${BINARY_NAME}"

# ── 安装分支 ──────────────────────────────────────────────────────────
if $DO_INSTALL; then
    if ! $DRY_RUN && [[ ! -e "${BIN_PATH}" ]]; then
        echo "✗ 编译产物不存在: ${BIN_PATH}" >&2
        exit 1
    fi
    echo "→ 安装到 ${INSTALL_DIR}/${BINARY_NAME} ..."
    if [[ ! -w "${INSTALL_DIR}" ]]; then
        run "sudo install -m 0755 '${BIN_PATH}' '${INSTALL_DIR}/${BINARY_NAME}'"
    else
        run "install -m 0755 '${BIN_PATH}' '${INSTALL_DIR}/${BINARY_NAME}'"
    fi
    if ! $DRY_RUN; then
        echo ""
        echo "✓ 安装成功。运行 '${BINARY_NAME} --help' 查看用法。"
    fi
    exit 0
fi

# ── 打包分支(--dist)─────────────────────────────────────────────────
if $DO_DIST; then
    if ! $DRY_RUN && [[ ! -e "${BIN_PATH}" ]]; then
        echo "✗ 编译产物不存在: ${BIN_PATH}" >&2
        exit 1
    fi

    # 确定 target triple（优先使用归一化后的交叉目标；macOS arm64 对齐历史发布包命名）
    if [[ -n "$TARGET_DIR_TRIPLE" ]]; then
        case "$TARGET_DIR_TRIPLE" in
            aarch64-apple-darwin) TRIPLE="arm64-apple-darwin" ;;
            *)                    TRIPLE="$TARGET_DIR_TRIPLE" ;;
        esac
    else
        ARCH="$(uname -m)"
        case "$OS_NAME" in
            Darwin) TRIPLE="${ARCH}-apple-darwin" ;;
            Linux)  TRIPLE="${ARCH}-unknown-linux-gnu" ;;
            *)      TRIPLE="${ARCH}-pc-windows-msvc" ;;
        esac
    fi

    PKG_NAME="${BINARY_NAME}-${VERSION}-${TRIPLE}"
    DIST_DIR="${REPO_ROOT}/dist"
    if ! $DRY_RUN; then
        # GNU mktemp(Linux / Windows Git Bash)要求模板自带 X 占位符,否则
        # 「too few X's in template」直接退出;显式模板三平台(BSD/GNU)通用。
        STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zhuye-cli-dist.XXXXXX")"
        PKG_DIR="${STAGING_DIR}/${PKG_NAME}"
        mkdir -p "${PKG_DIR}" "${DIST_DIR}"

        # staging 内容:二进制 + LICENSE + README.txt
        cp "${BIN_PATH}" "${PKG_DIR}/"
        [[ -f "${REPO_ROOT}/LICENSE" ]] && cp "${REPO_ROOT}/LICENSE" "${PKG_DIR}/" || true
        cat > "${PKG_DIR}/README.txt" <<README_EOF
ZhuYe-CLI ${VERSION}  (${TRIPLE})
=========================================================

ZhuYe-CLI 是 ZhuYe 的终端交互界面(TUI)。

【安装】解压后把二进制放到 PATH:
    tar xzf ${PKG_NAME}.tar.gz        # 或解压 zip
    install -m 0755 ${PKG_NAME}/${BINARY_NAME} /usr/local/bin/${BINARY_NAME}

【验证】
    ${BINARY_NAME} --help
    ${BINARY_NAME}                     # 启动 TUI

【环境变量】需要 OPENAI_API_KEY 或 ANTHROPIC_API_KEY。
详见 README.md。
README_EOF
    else
        STAGING_DIR="<staging>"
    fi

    case "$PACK_PLATFORM" in
        macos|linux)
            ARCHIVE_PATH="${DIST_DIR}/${PKG_NAME}.tar.gz"
            echo "→ 打包 tar.gz ..."
            run "(cd '${STAGING_DIR}' && tar -czf '${ARCHIVE_PATH}' '${PKG_NAME}')"
            ;;
        windows)
            ARCHIVE_PATH="${DIST_DIR}/${PKG_NAME}.zip"
            echo "→ 打包 zip ..."
            if command -v zip >/dev/null 2>&1; then
                run "(cd '${STAGING_DIR}' && zip -r -q '${ARCHIVE_PATH}' '${PKG_NAME}')"
            else
                PS_STAGING="$(cygpath -w "${STAGING_DIR}" 2>/dev/null || echo "${STAGING_DIR}")"
                PS_ARCHIVE="$(cygpath -w "${ARCHIVE_PATH}" 2>/dev/null || echo "${ARCHIVE_PATH}")"
                run "powershell.exe -NoProfile -Command \"Compress-Archive -Path '${PS_STAGING}\\\\${PKG_NAME}' -DestinationPath '${PS_ARCHIVE}' -Force\""
            fi
            ;;
    esac

    if ! $DRY_RUN; then
        rm -rf "${STAGING_DIR}"
        echo ""
        echo "── 产物 ────────────────────────────────────────────────────"
        for entry in "${DIST_DIR}"/*; do
            [[ -e "$entry" ]] || continue
            size="$(du -h "$entry" 2>/dev/null | cut -f1)"
            printf "  %8s  %s\n" "$size" "$entry"
        done
        echo "───────────────────────────────────────────────────────────"
    fi
    exit 0
fi

# ── 默认:仅编译 ──────────────────────────────────────────────────────
if ! $DRY_RUN; then
    echo "✓ 编译完成: ${BIN_PATH}"
fi
