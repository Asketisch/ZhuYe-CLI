#!/usr/bin/env bash
# scripts/verify_all.sh —— ZhuYe-CLI 本地全量顺序测试(除触发 GitHub Actions 与联网发布之外的全链路)。
#
# 按「从快到慢、先静态后编译再跨平台」的顺序逐阶段门禁执行(任一阶段失败即停并给出续跑命令),
# 把本仓既有的本地入口(release_preflight / tests/run_all.sh / build.sh / docker_ci / tests/release.py /
# tests/runner.py)串成一条链。本脚本自身零 gh、零 git push、零 tag:远端演练与发版属于
# ci_dispatch.sh / create_tag.sh,这里一概不调用。
#
# 用法:
#   ./scripts/verify_all.sh                        # 完整全量顺序测试(阶段 1-6、9-10;7、8 默认关闭)
#   ./scripts/verify_all.sh --ci-only              # 仅对齐 ci.yml 与 Windows xwin 编译面(跳过重打包与 Nightly)
#   ./scripts/verify_all.sh --no-docker             # 跳过全部容器阶段(5-7)
#   ./scripts/verify_all.sh --with-linux-arm64      # 额外执行阶段 7(Docker Linux arm64 全量 + 打包)
#   ./scripts/verify_all.sh --with-audit            # 额外执行阶段 8(cargo audit;advisory DB 过期时联网刷新)
#   ./scripts/verify_all.sh --from <stage>         # 从指定编号或阶段名断点续跑(如 --from 5 或 --from linux-x64)
#   ./scripts/verify_all.sh --only <s1,s2,...>     # 仅顺序执行指定阶段(逗号分隔编号或阶段名)
#   ./scripts/verify_all.sh --skip <s1,s2,...>     # 跳过指定阶段(逗号分隔编号或阶段名)
#   ./scripts/verify_all.sh --clean-after          # Docker check 阶段结束后自动修剪容器构建缓存
#   ./scripts/verify_all.sh --keep-going           # 某阶段失败后仍继续执行后续阶段(最终非零退出,绝不假绿)
#   ./scripts/verify_all.sh --list                 # 列出全部阶段定义、对应 GitHub Actions 与设计性排除项
#   ./scripts/verify_all.sh --dry-run              # 预览将执行的阶段与命令,不实际执行
#   -h, --help                                     # 显示帮助
#
# 日志:target/verify-all/<时间戳>-<pid>/<NN>_<阶段>.log(可用 ZHUYE_VERIFY_LOG_ROOT 覆盖日志根)。
# 兼容 macOS 自带 Bash 3.2(不用关联数组)。守卫测试 tests/test_verify_scripts.py 会 source 本文件
# 直调纯函数,因此全部逻辑都在函数里,主流程只在被直接执行时进入。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# ── 阶段表(顺序即执行顺序;1-7 的编号与 ZhuYe 仓 scripts/release/verify_all.sh 对齐)──────
STAGE_IDS=(
    "static"
    "host-rust"
    "host-e2e"
    "host-pkg"
    "linux-x64"
    "windows-xwin"
    "linux-arm64"
    "deps-audit"
    "nightly"
    "artifacts-verify"
)

# ── 运行开关(parse_args 填充;被 source 时保持默认值)──────────────────────────────
FROM_STAGE=""
HAS_FROM=false
ONLY_STAGES=""
HAS_ONLY=false
SKIP_STAGES=""
HAS_SKIP=false
CI_ONLY=false
NO_DOCKER=false
WITH_LINUX_ARM64=false
WITH_AUDIT=false
CLEAN_AFTER=false
KEEP_GOING=false
LIST_ONLY=false
DRY_RUN=false
FROM_INDEX=0
ONLY_CSV=""
SKIP_CSV=""
EXPLICIT_ARM64=false
LOG_ROOT="${ZHUYE_VERIFY_LOG_ROOT:-$ROOT/target/verify-all}"
LOG_DIR=""
INITIAL_GIT_STATUS=""

# CI 同口径的 Rust 环境:与 ci.yml 的 job 级 env、release_preflight.sh / docker_ci.sh 的 clippy 段一致。
# RUSTFLAGS 变化会改变编译指纹,首次会多编一份 check / test 产物,之后走缓存 —— 这是「测的就是 CI 测的」的代价。
RUST_ENV=(env RUSTFLAGS="-D warnings" CARGO_INCREMENTAL=0)

# ── 通用助手 ──────────────────────────────────────────────────────────────────────
die() { echo "FAIL: $*" >&2; exit 2; }

usage() {
    # 从文件头截取到「-h, --help」行为止,usage 与头注释单源维护。
    sed -n '2,/^#[[:space:]]*-h, --help/p' "$0" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

# has_cmd <命令>:命令可用则返回 0(只探测,不安装任何东西)。
has_cmd() { command -v "$1" >/dev/null 2>&1; }

# rustup_target_installed <triple>:已装 rustup 且该 target 已安装(没装 rustup 一律视为未安装)。
rustup_target_installed() {
    has_cmd rustup || return 1
    rustup target list --installed 2>/dev/null | grep -qx -- "$1"
}

# workspace_version:根 Cargo.toml [workspace.package] 的版本号,取法与 scripts/build.sh 的 extract_version 一致。
workspace_version() {
    awk -F'=' '
        /^\[workspace\.package\]/ { in_pkg=1; next }
        /^\[/ { in_pkg=0 }
        in_pkg && $1 ~ /^version[[:space:]]*$/ { gsub(/[ "]/,"",$2); print $2; exit }
    ' "$ROOT/Cargo.toml"
}

# host_triple:宿主 target triple;没有 rustc 时输出空串(dry-run 不得因此失败)。
host_triple() {
    rustc -vV 2>/dev/null | sed -n 's/^host: //p' || true
}

# ── 阶段表查询 ────────────────────────────────────────────────────────────────────
stage_desc() {
    case "$1" in
        static)           echo "静态与守卫门禁 (镜像 / 调度器与门禁守卫单测 / YAML / cargo fmt)" ;;
        host-rust)        echo "宿主 Rust 编译面: CI 同口径 Clippy、mock_mcp_server 预构建、nextest 单测、doctest、doc、Windows GNU 交叉 check" ;;
        host-e2e)         echo "宿主真二进制: release 构建、能力覆盖层、覆盖自审、e2e-gateway 网关门禁" ;;
        host-pkg)         echo "宿主平台打包 (--dist)、发布产物审查与安装冒烟;Apple Silicon 另含 x86_64 交叉" ;;
        linux-x64)        echo "Docker Linux x64 全量门禁与容器内打包审查" ;;
        windows-xwin)     echo "Docker Windows MSVC (x64 + ARM64) cargo xwin 交叉检查" ;;
        linux-arm64)      echo "Docker Linux ARM64 全量门禁与容器内打包审查 (可选 --with-linux-arm64)" ;;
        deps-audit)       echo "依赖安全审计 cargo audit --deny warnings (可选 --with-audit)" ;;
        nightly)          echo "离线 Nightly 质量门禁 (性能基线 / 长稳冒烟 / 本地 TUI 版本差分)" ;;
        artifacts-verify) echo "归档 SHA256SUMS 生成与回验、工作区零污染检查" ;;
        *)                return 1 ;;
    esac
}

stage_ci_map() {
    case "$1" in
        static)           echo "ci.yml(preflight)" ;;
        host-rust)        echo "ci.yml(ci-ubuntu/ci-macos 的 clippy + test 阶段)" ;;
        host-e2e)         echo "ci.yml(ci-ubuntu/ci-macos 的 functional + e2e-gateway 阶段)" ;;
        host-pkg)         echo "release.yml(build[macos-dual/linux]: build.sh --dist + tests/release.py)" ;;
        linux-x64)        echo "ci.yml(ci-ubuntu) + release.yml(build[linux])" ;;
        windows-xwin)     echo "ci.yml(ci-windows) + release.yml(build[windows]) 的编译面" ;;
        linux-arm64)      echo "无对应 (release.yml 未含 linux-arm64;本地扩展)" ;;
        deps-audit)       echo "audit.yml(audit)" ;;
        nightly)          echo "ci.yml(ci-ubuntu/ci-macos 的 nightly 阶段离线项)" ;;
        artifacts-verify) echo "release.yml(release: Verify release archives & SHA256SUMS) + 工作区洁净守卫" ;;
        *)                return 1 ;;
    esac
}

stage_fn() {
    case "$1" in
        static)           echo "stage_static" ;;
        host-rust)        echo "stage_host_rust" ;;
        host-e2e)         echo "stage_host_e2e" ;;
        host-pkg)         echo "stage_host_pkg" ;;
        linux-x64)        echo "stage_linux_x64" ;;
        windows-xwin)     echo "stage_windows_xwin" ;;
        linux-arm64)      echo "stage_linux_arm64" ;;
        deps-audit)       echo "stage_deps_audit" ;;
        nightly)          echo "stage_nightly" ;;
        artifacts-verify) echo "stage_artifacts_verify" ;;
        *)                return 1 ;;
    esac
}

# resolve_stage_index <编号或阶段名>:统一解析为 0-based 索引;编号 1-based,名称大小写不敏感。
resolve_stage_index() {
    local raw="$1" i norm
    norm="$(printf '%s' "$raw" | tr '[:upper:]' '[:lower:]')"
    if printf '%s' "$norm" | grep -Eq '^[0-9]+$'; then
        # 10# 前缀去掉前导零,避免 08 / 09 被当成非法八进制。
        norm=$((10#$norm))
        if [ "$norm" -ge 1 ] && [ "$norm" -le "${#STAGE_IDS[@]}" ]; then
            echo $((norm - 1))
            return 0
        fi
        return 1
    fi
    for i in "${!STAGE_IDS[@]}"; do
        if [ "${STAGE_IDS[$i]}" = "$norm" ]; then
            echo "$i"
            return 0
        fi
    done
    return 1
}

print_stage_list() {
    local i id num
    echo "可用顺序测试阶段(共 ${#STAGE_IDS[@]} 个):"
    for i in "${!STAGE_IDS[@]}"; do
        id="${STAGE_IDS[$i]}"
        num=$((i + 1))
        printf "  [%2d] %-17s %s\n" "$num" "$id" "$(stage_desc "$id")"
        printf "       └ 对应 Actions: %s\n" "$(stage_ci_map "$id")"
    done
    echo ""
    echo "设计性排除(不在本脚本范围,由远端或其它入口承担):"
    echo "  - 触发 GitHub Actions 与远端全绿校验: ci_dispatch.sh / create_tag.sh / check_release_ready.py"
    echo "  - Windows runner 运行时面 (tests/conpty.py ConPTY) 与 Windows 安装包 (release.yml 的 windows build)"
    echo "  - 已发布二进制对照差分 (需 gh release download)"
    echo "  - live 真模型端到端 (tests/run_all.sh live,需 ZHUYE_LIVE=1 与凭据)"
}

# ── 参数解析 ──────────────────────────────────────────────────────────────────────
parse_args() {
    local tok idx
    while [ $# -gt 0 ]; do
        case "$1" in
            --from)
                [ $# -ge 2 ] || die "--from 需要阶段编号或名称"
                HAS_FROM=true; FROM_STAGE="$2"; shift 2 ;;
            --from=*)
                HAS_FROM=true; FROM_STAGE="${1#--from=}"; shift ;;
            --only)
                [ $# -ge 2 ] || die "--only 需要逗号分隔阶段列表"
                HAS_ONLY=true; ONLY_STAGES="$2"; shift 2 ;;
            --only=*)
                HAS_ONLY=true; ONLY_STAGES="${1#--only=}"; shift ;;
            --skip)
                [ $# -ge 2 ] || die "--skip 需要逗号分隔阶段列表"
                HAS_SKIP=true; SKIP_STAGES="$2"; shift 2 ;;
            --skip=*)
                HAS_SKIP=true; SKIP_STAGES="${1#--skip=}"; shift ;;
            --ci-only)          CI_ONLY=true; shift ;;
            --no-docker)        NO_DOCKER=true; shift ;;
            --with-linux-arm64) WITH_LINUX_ARM64=true; shift ;;
            --with-audit)       WITH_AUDIT=true; shift ;;
            --clean-after)      CLEAN_AFTER=true; shift ;;
            --keep-going)       KEEP_GOING=true; shift ;;
            --list)             LIST_ONLY=true; shift ;;
            --dry-run)          DRY_RUN=true; shift ;;
            -h|--help)          usage 0 ;;
            *)                  die "未知参数: $1(运行 --help 查看用法)" ;;
        esac
    done

    if $LIST_ONLY; then
        print_stage_list
        exit 0
    fi

    if $HAS_FROM && $HAS_ONLY; then
        die "--from 与 --only 不能同时使用"
    fi

    if $HAS_FROM; then
        [ -n "$FROM_STAGE" ] || die "--from 不能为空"
        FROM_INDEX="$(resolve_stage_index "$FROM_STAGE")" \
            || die "未知 --from 阶段: ${FROM_STAGE}(运行 --list 查看可用阶段)"
    fi

    # 用逗号包裹的索引集合(兼容 Bash 3.2,不用关联数组)。
    if $HAS_ONLY; then
        [ -n "$ONLY_STAGES" ] || die "--only 不能为空"
        IFS=',' read -r -a _only_tokens <<< "$ONLY_STAGES"
        [ "${#_only_tokens[@]}" -gt 0 ] || die "--only 不能为空"
        for tok in "${_only_tokens[@]}"; do
            [ -n "$tok" ] || die "--only 包含空阶段名: ${ONLY_STAGES}"
            idx="$(resolve_stage_index "$tok")" \
                || die "未知 --only 阶段: ${tok}(运行 --list 查看可用阶段)"
            ONLY_CSV="${ONLY_CSV},${idx},"
            if [ "${STAGE_IDS[$idx]}" = "linux-arm64" ]; then
                EXPLICIT_ARM64=true
            fi
        done
    fi

    if $HAS_SKIP; then
        [ -n "$SKIP_STAGES" ] || die "--skip 不能为空"
        IFS=',' read -r -a _skip_tokens <<< "$SKIP_STAGES"
        [ "${#_skip_tokens[@]}" -gt 0 ] || die "--skip 不能为空"
        for tok in "${_skip_tokens[@]}"; do
            [ -n "$tok" ] || die "--skip 包含空阶段名: ${SKIP_STAGES}"
            idx="$(resolve_stage_index "$tok")" \
                || die "未知 --skip 阶段: ${tok}(运行 --list 查看可用阶段)"
            SKIP_CSV="${SKIP_CSV},${idx},"
        done
    fi
}

# in_csv <逗号包裹集合> <值>:值是否在集合中。
in_csv() {
    local csv="$1" val="$2"
    case "$csv" in
        *,"${val}",*) return 0 ;;
        *) return 1 ;;
    esac
}

# ── 执行器 ────────────────────────────────────────────────────────────────────────
# run_step <标题> <命令...>:打印标题与可回放的完整命令后执行;--dry-run 时只打印。
run_step() {
    local title="$1"
    shift
    echo "  ▶ ${title}"
    printf '    $'
    printf ' %q' "$@"
    echo ""
    if $DRY_RUN; then
        return 0
    fi
    "$@"
}

# describe_env:只读环境探测(不安装、不拉起引擎),让「缺依赖」在跑之前就可见。
describe_env() {
    local nextest="无(降级 cargo test)" pydeps="缺" docker_ctx="${ZHUYE_DOCKER_CONTEXT:-kiri}" docker_state="不可达"
    has_cmd cargo-nextest && nextest="有"
    if python3 -c "import pytest, pyte" >/dev/null 2>&1; then
        pydeps="有"
    fi
    if has_cmd docker && docker --context "$docker_ctx" info >/dev/null 2>&1; then
        docker_state="可达"
    fi
    echo "  环境: nextest=${nextest} | pytest+pyte=${pydeps} | Docker context ${docker_ctx}=${docker_state}"
}

# warn_if_docker_unreachable:容器阶段在计划内但 Docker 不可达时提前告警(只提示,不改变阶段判定)。
warn_if_docker_unreachable() {
    local i id skip_reason will_run=false
    if $DRY_RUN; then
        return 0
    fi
    if has_cmd docker && docker --context "${ZHUYE_DOCKER_CONTEXT:-kiri}" info >/dev/null 2>&1; then
        return 0
    fi
    for i in "${!STAGE_IDS[@]}"; do
        id="${STAGE_IDS[$i]}"
        case "$id" in
            linux-*|windows-*)
                if ! skip_reason="$(should_skip_reason "$i" "$id")"; then
                    will_run=true
                fi
                ;;
        esac
    done
    if $will_run; then
        echo "  ⚠ Docker 不可达,但容器阶段仍在计划内:它们会失败。可加 --no-docker 跳过,或先启动容器引擎后重试。"
    fi
    return 0
}

# ── 阶段实现 ──────────────────────────────────────────────────────────────────────
stage_static() {
    run_step "执行镜像校验 + 调度器与门禁守卫单测 + YAML + cargo fmt (release_preflight --fast)" \
        "$ROOT/scripts/release_preflight.sh" --fast
}

stage_host_rust() {
    run_step "cargo clippy --workspace --all-targets --locked -- -D warnings" \
        "${RUST_ENV[@]}" cargo clippy --workspace --all-targets --locked -- -D warnings
    # submodule 的 mcp_integration 用例按 submodule 自己的 workspace root 推算该二进制路径
    # (tests/AGENTS.md 同步点 8),不预构建则那些用例恒红。
    run_step "预构建 mock_mcp_server (submodule mcp_integration 用例依赖)" \
        cargo build --locked --manifest-path zhuye-agent/Cargo.toml -p mcp --bin mock_mcp_server
    if has_cmd cargo-nextest; then
        run_step "cargo nextest run --profile ci --workspace --locked --all-targets --no-fail-fast" \
            "${RUST_ENV[@]}" cargo nextest run --profile ci --workspace --locked --all-targets --no-fail-fast
    else
        echo "  提示: 未安装 cargo-nextest,降级为 cargo test(无失败重试)"
        run_step "cargo test --workspace --all-targets --locked (未装 nextest 的降级口径)" \
            "${RUST_ENV[@]}" cargo test --workspace --all-targets --locked
    fi
    run_step "cargo test --workspace --locked --doc" \
        "${RUST_ENV[@]}" cargo test --workspace --locked --doc
    run_step "cargo doc --no-deps" cargo doc --no-deps
    if rustup_target_installed x86_64-pc-windows-gnu; then
        run_step "宿主 Windows GNU 交叉 typecheck (x86_64-pc-windows-gnu)" \
            "${RUST_ENV[@]}" cargo check --workspace --all-targets --locked --target x86_64-pc-windows-gnu
    else
        echo "  提示: 未安装 x86_64-pc-windows-gnu target,跳过宿主 GNU check(由阶段 6 windows-xwin 覆盖)"
    fi
}

stage_host_e2e() {
    run_step "构建 release 二进制 (CI 同口径)" cargo build --release -p zhuye-cli --locked
    # 钉死 release 并摘掉外部 ZHUYE_CLI_BIN:保证测的就是上一步刚构建的发布同款二进制,
    # 不受 shell 里残留的 release-fast 或外部二进制路径影响。
    run_step "能力覆盖层 + CLI 参数矩阵 + 构建工具面 (run_all.sh functional)" \
        env -u ZHUYE_CLI_BIN ZHUYE_TEST_PROFILE=release "$ROOT/tests/run_all.sh" functional
    run_step "覆盖自审 (slash 命令 × 测试矩阵双向差集)" \
        env -u ZHUYE_CLI_BIN ZHUYE_TEST_PROFILE=release python3 "$ROOT/tests/tools/coverage_audit.py" --strict
    run_step "真实 HTTP/SSE 全链路网关门禁 (e2e-gateway, 零 token)" \
        env -u ZHUYE_CLI_BIN ZHUYE_TEST_PROFILE=release "$ROOT/tests/run_all.sh" e2e-gateway
}

# dist_and_audit [build.sh 额外参数...]:打时间戳标记 → build.sh --dist → 找出新产出的归档 → tests/release.py 审查。
# 用「比标记新」定位产物,免得 dist/ 里旧版本的归档被拿去审查。
dist_and_audit() {
    local marker artifact rc=0
    marker="$(mktemp "${TMPDIR:-/tmp}/zhuye-verify-pkg.XXXXXX")"
    "$ROOT/scripts/build.sh" --dist "$@" || rc=$?
    artifact=""
    if [ "$rc" -eq 0 ]; then
        artifact="$(find "$ROOT/dist" -maxdepth 1 -type f \( -name '*.tar.gz' -o -name '*.zip' \) -newer "$marker" -print -quit)"
    fi
    rm -f "$marker"
    if [ "$rc" -ne 0 ]; then
        return "$rc"
    fi
    if [ -z "$artifact" ]; then
        echo "FAIL: build.sh --dist 之后未在 dist/ 找到新产出的归档" >&2
        return 1
    fi
    python3 "$ROOT/tests/release.py" "$artifact"
}

stage_host_pkg() {
    local triple
    triple="$(host_triple)"
    if $DRY_RUN; then
        run_step "宿主平台打包 (--dist)" "$ROOT/scripts/build.sh" --dist
        echo "  ▶ 发布产物审查 (tests/release.py)"
        printf '    $ python3 %q dist/zhuye-cli-<version>-%s.tar.gz\n' "$ROOT/tests/release.py" "${triple:-<host>}"
    else
        run_step "宿主平台打包 + 发布产物审查 (包结构 / 版本一致 / 可执行与安装升级卸载冒烟)" dist_and_audit
    fi
    if [ "$triple" = "aarch64-apple-darwin" ] && rustup_target_installed x86_64-apple-darwin; then
        run_step "macOS x86_64 全仓交叉 typecheck" \
            "${RUST_ENV[@]}" cargo check --workspace --all-targets --locked --target x86_64-apple-darwin
        if $DRY_RUN; then
            run_step "macOS x86_64 交叉打包 (--dist --target=x86_64-apple-darwin)" \
                "$ROOT/scripts/build.sh" --dist --target=x86_64-apple-darwin
        else
            run_step "macOS x86_64 交叉打包 + 归档结构审查 (非本机架构,不做可执行冒烟)" \
                dist_and_audit --target=x86_64-apple-darwin
        fi
    else
        echo "  提示: 跳过 x86_64-apple-darwin 交叉检查与交叉打包(宿主非 Apple Silicon 或未装该 target;release.yml 的 macos-dual 交叉腿由 CI runner 覆盖)"
    fi
}

# run_docker_stage <arch> <targets> <mode> <是否打包> <标题>:容器内检查,非 --ci-only 时再在容器内打包并审查归档。
# with_pkg=true 对应 release.yml 的 build + Audit 步骤;--ci-only 只对齐 ci.yml,不重复打包。
run_docker_stage() {
    local arch="$1" targets="$2" mode="$3" with_pkg="$4" title="$5"
    local args=("$ROOT/scripts/docker_ci.sh" check --arch "$arch" --mode "$mode" --targets "$targets")
    if $CLEAN_AFTER; then
        args+=(--clean-after)
    fi
    run_step "$title" "${args[@]}"
    if [ "$with_pkg" = "true" ] && ! $CI_ONLY; then
        run_step "Docker ${arch} 容器内打包并审查归档 (docker_ci pkg)" \
            "$ROOT/scripts/docker_ci.sh" pkg --arch "$arch"
    fi
}

stage_linux_x64() {
    run_docker_stage "amd64" "linux" "full" "true" "Docker Linux x64 全量门禁 (mirror + fmt + clippy + nextest + doctest + release-check)"
}

stage_windows_xwin() {
    # mode 只影响 linux 分支;本阶段只跑 Windows 交叉 check,quick 即为全量。
    run_docker_stage "amd64" "win-x64,win-arm64" "quick" "false" "Docker Windows MSVC (x64 + ARM64) cargo xwin 交叉检查"
}

stage_linux_arm64() {
    run_docker_stage "arm64" "linux" "full" "true" "Docker Linux ARM64 全量门禁与容器内打包审查"
}

stage_deps_audit() {
    if $DRY_RUN; then
        run_step "cargo audit --deny warnings (读取 .cargo/audit.toml 的 ignore 列表)" cargo audit --deny warnings
        return 0
    fi
    # 不代为安装(scripts/AGENTS.md 禁止事项:不隐式改宿主状态);显式要求却缺工具 = 失败,不降级为跳过。
    if ! has_cmd cargo-audit; then
        echo "FAIL: 未安装 cargo-audit;请先执行 cargo install cargo-audit --locked --version '^0.22'" >&2
        return 2
    fi
    run_step "cargo audit --deny warnings (读取 .cargo/audit.toml 的 ignore 列表)" cargo audit --deny warnings
}

stage_nightly() {
    run_step "构建 release 二进制 (差分基线)" cargo build --release -p zhuye-cli --locked
    run_step "性能基线 (启动 / 长历史 / 输出洪峰)" env -u ZHUYE_CLI_BIN python3 "$ROOT/tests/performance.py"
    run_step "长稳冒烟 (持续 resize / redraw 与 RSS 趋势)" env -u ZHUYE_CLI_BIN python3 "$ROOT/tests/soak.py"
    run_step "构建 debug 二进制 (差分候选)" cargo build -p zhuye-cli --locked
    # 与 ci.yml ci-ubuntu/ci-macos 的 nightly TUI 差分步骤同口径:同一提交的 release 与 debug 互为基线 / 候选。
    run_step "TUI 版本差分 (release 基线 vs debug 候选)" \
        env ZHUYE_DIFF=1 \
            ZHUYE_DIFF_BASELINE="$ROOT/target/release/zhuye-cli" \
            ZHUYE_DIFF_CANDIDATE="$ROOT/target/debug/zhuye-cli" \
            python3 "$ROOT/tests/runner.py" run --task tui.contract.differential
    echo "  提示: 已发布二进制对照差分(需 gh release download)与 live 实模型(需真 API Key)属远端/外网项,已按设计排除。"
}

# verify_dist_checksums:对 dist/ 中当前版本的归档生成 SHA256SUMS.txt 并回验(对应 release.yml 的
# 「Verify release archives & SHA256SUMS」步骤)。四个平台的归档在本地凑不齐(Windows 包只能由
# Windows runner 产出),所以齐备情况只报告、不判红;校验和不一致才判红。
verify_dist_checksums() {
    local dist_dir="$ROOT/dist" version f name suffix missing=""
    local names=()
    if [ ! -d "$dist_dir" ]; then
        echo "  提示: dist/ 目录不存在,跳过 SHA256 校验"
        return 0
    fi
    version="$(workspace_version)"
    if [ -z "$version" ]; then
        echo "FAIL: 无法从 Cargo.toml 读取 [workspace.package] 版本号" >&2
        return 1
    fi
    for f in "$dist_dir"/zhuye-cli-"$version"-*; do
        [ -f "$f" ] || continue
        name="${f##*/}"
        case "$name" in
            *.tar.gz|*.zip) names+=("$name") ;;
        esac
    done
    if [ "${#names[@]}" -eq 0 ]; then
        echo "  提示: dist/ 中没有当前版本 ${version} 的归档(本次未跑打包阶段),跳过 SHA256 校验"
        return 0
    fi
    (
        cd "$dist_dir" || exit 1
        rm -f SHA256SUMS.txt
        if has_cmd sha256sum; then
            sha256sum "${names[@]}" | LC_ALL=C sort -k2 > SHA256SUMS.txt
        else
            shasum -a 256 "${names[@]}" | LC_ALL=C sort -k2 > SHA256SUMS.txt
        fi
        cat SHA256SUMS.txt
        if has_cmd sha256sum; then
            sha256sum -c SHA256SUMS.txt
        else
            shasum -a 256 -c SHA256SUMS.txt
        fi
    )
    for suffix in \
        "arm64-apple-darwin.tar.gz" \
        "x86_64-apple-darwin.tar.gz" \
        "x86_64-unknown-linux-gnu.tar.gz" \
        "x86_64-pc-windows-msvc.zip"; do
        name="zhuye-cli-${version}-${suffix}"
        if ! printf '%s\n' "${names[@]}" | grep -qxF -- "$name"; then
            missing="${missing} zhuye-cli-*-${suffix}"
        fi
    done
    if [ -n "$missing" ]; then
        echo "  提示: 本地产物未覆盖的发布归档(由 GitHub Actions runner 产出,不计入判定):${missing}"
    fi
    return 0
}

# verify_clean_git_delta:测试 / 打包过程不得改动工作区。与启动时的快照比较而不是要求绝对干净,
# 这样带着未提交改动(例如正在改的 AGENTS.md)也能跑,只有「运行期间新增的变更」才判红。
verify_clean_git_delta() {
    local after_status
    after_status="$(git -C "$ROOT" status --porcelain)"
    if [ "$after_status" != "$INITIAL_GIT_STATUS" ]; then
        echo "FAIL: 测试过程引入了预期之外的工作区变更:" >&2
        diff -u <(printf '%s\n' "$INITIAL_GIT_STATUS") <(printf '%s\n' "$after_status") || true
        return 1
    fi
    echo "工作区洁净度校验通过(与启动前 git status 一致)。"
}

stage_artifacts_verify() {
    if ! $CI_ONLY; then
        run_step "对当前版本归档生成并回验 SHA256SUMS.txt" verify_dist_checksums
    fi
    run_step "校验工作区未被测试/打包脚本污染" verify_clean_git_delta
}

# should_skip_reason <索引> <阶段 id>:该阶段应跳过则输出原因并返回 0,否则返回 1。
should_skip_reason() {
    local idx="$1" id="$2"
    if [ "$idx" -lt "$FROM_INDEX" ]; then
        echo "--from=${STAGE_IDS[$FROM_INDEX]}"
        return 0
    fi
    if [ -n "$ONLY_CSV" ] && ! in_csv "$ONLY_CSV" "$idx"; then
        echo "不在 --only 列表"
        return 0
    fi
    if [ -n "$SKIP_CSV" ] && in_csv "$SKIP_CSV" "$idx"; then
        echo "命中 --skip"
        return 0
    fi
    case "$id" in
        linux-*|windows-*)
            if $NO_DOCKER; then
                echo "--no-docker"
                return 0
            fi
            ;;
    esac
    if [ "$id" = "linux-arm64" ] && ! $WITH_LINUX_ARM64 && ! $EXPLICIT_ARM64; then
        echo "未传 --with-linux-arm64"
        return 0
    fi
    # deps-audit 同理:--only / --from 显式点到它也算显式启用。
    if [ "$id" = "deps-audit" ] && ! $WITH_AUDIT && ! in_csv "$ONLY_CSV" "$idx" && ! $HAS_FROM; then
        echo "未传 --with-audit"
        return 0
    fi
    if $CI_ONLY && { [ "$id" = "host-pkg" ] || [ "$id" = "nightly" ]; }; then
        echo "--ci-only"
        return 0
    fi
    return 1
}

# ── 汇总 ──────────────────────────────────────────────────────────────────────────
RESULT_STATUSES=()
RESULT_DURATIONS=()
RESULT_NOTES=()
RESULT_LOGS=()

print_summary() {
    local total_s="$1" i id num st dur note log_p
    echo ""
    echo "═══════════════════════════════════════════════════════════════"
    echo "  ZhuYe-CLI 本地全量顺序测试汇总(总耗时: ${total_s}s)"
    echo "═══════════════════════════════════════════════════════════════"
    for i in "${!STAGE_IDS[@]}"; do
        id="${STAGE_IDS[$i]}"
        num=$((i + 1))
        st="${RESULT_STATUSES[$i]:-PENDING}"
        dur="${RESULT_DURATIONS[$i]:-0}"
        note="${RESULT_NOTES[$i]:-}"
        log_p="${RESULT_LOGS[$i]:-}"
        printf "  [%2d] %-17s %-8s %4ss" "$num" "$id" "$st" "$dur"
        if [ -n "$note" ]; then
            printf "  (%s)" "$note"
        fi
        if [ -n "$log_p" ]; then
            printf "  [%s]" "${log_p#$ROOT/}"
        fi
        echo ""
    done
    echo "═══════════════════════════════════════════════════════════════"
}

# build_resume_cmd <阶段 id>:生成续跑命令 —— 丢掉旧的 --from / --only,把其余生效的开关拼回去。
build_resume_cmd() {
    local cmd="./scripts/verify_all.sh --from $1"
    if $CI_ONLY; then cmd="${cmd} --ci-only"; fi
    if $NO_DOCKER; then cmd="${cmd} --no-docker"; fi
    if $WITH_LINUX_ARM64; then cmd="${cmd} --with-linux-arm64"; fi
    if $WITH_AUDIT; then cmd="${cmd} --with-audit"; fi
    if $CLEAN_AFTER; then cmd="${cmd} --clean-after"; fi
    if $KEEP_GOING; then cmd="${cmd} --keep-going"; fi
    if [ -n "$SKIP_STAGES" ]; then cmd="${cmd} --skip ${SKIP_STAGES}"; fi
    echo "$cmd"
}

print_banner() {
    echo "═══════════════════════════════════════════════════════════════"
    echo "  ZhuYe-CLI 本地全量顺序测试"
    echo "  模式: $(if $CI_ONLY; then echo "CI-Only"; else echo "Full (含打包 + Nightly 离线)"; fi) | Dry-Run: ${DRY_RUN} | No-Docker: ${NO_DOCKER} | Linux-ARM64: ${WITH_LINUX_ARM64} | Audit: ${WITH_AUDIT} | Keep-Going: ${KEEP_GOING}"
    if ! $DRY_RUN; then
        echo "  日志目录: ${LOG_DIR#$ROOT/}"
    fi
    describe_env
    warn_if_docker_unreachable
    echo "═══════════════════════════════════════════════════════════════"
}

run_stages() {
    local i id num fn stage_start rc skip_reason total_start
    local failed_list="" fail_count=0 first_fail_rc=0 first_fail_id=""
    total_start="$SECONDS"
    for i in "${!STAGE_IDS[@]}"; do
        id="${STAGE_IDS[$i]}"
        num=$((i + 1))
        RESULT_STATUSES[$i]="PENDING"
        RESULT_DURATIONS[$i]="0"
        RESULT_NOTES[$i]=""
        RESULT_LOGS[$i]=""

        if skip_reason="$(should_skip_reason "$i" "$id")"; then
            RESULT_STATUSES[$i]="SKIP"
            RESULT_NOTES[$i]="$skip_reason"
            echo ""
            echo "── [${num}/${#STAGE_IDS[@]}] ${id} · 跳过 (${skip_reason}) ──"
            continue
        fi

        echo ""
        echo "═══════════════════════════════════════════════════════════════"
        echo "  [${num}/${#STAGE_IDS[@]}] ${id}: $(stage_desc "$id")"
        echo "  映射 Actions: $(stage_ci_map "$id")"
        echo "═══════════════════════════════════════════════════════════════"

        fn="$(stage_fn "$id")"
        stage_start="$SECONDS"
        rc=0
        if ! $DRY_RUN; then
            mkdir -p "$LOG_DIR"
            RESULT_LOGS[$i]="$LOG_DIR/$(printf '%02d' "$num")_${id}.log"
            set +e
            (
                set -euo pipefail
                "$fn"
            ) 2>&1 | tee "${RESULT_LOGS[$i]}"
            rc="${PIPESTATUS[0]}"
            set -e
        else
            set +e
            (
                set -euo pipefail
                "$fn"
            )
            rc=$?
            set -e
        fi
        RESULT_DURATIONS[$i]=$((SECONDS - stage_start))

        if [ "$rc" -eq 0 ]; then
            if $DRY_RUN; then
                RESULT_STATUSES[$i]="DRY-RUN"
            else
                RESULT_STATUSES[$i]="PASS"
            fi
        else
            RESULT_STATUSES[$i]="FAIL"
            RESULT_NOTES[$i]="exit=${rc}"
            fail_count=$((fail_count + 1))
            failed_list="${failed_list} [${num}] ${id}"
            if [ "$first_fail_rc" -eq 0 ]; then
                first_fail_rc="$rc"
                first_fail_id="$id"
            fi
            if ! $KEEP_GOING; then
                print_summary $((SECONDS - total_start))
                echo "✗ 阶段 [${num}] ${id} 失败(退出码 ${rc})。" >&2
                if [ -n "${RESULT_LOGS[$i]}" ]; then
                    echo "  失败日志: ${RESULT_LOGS[$i]}" >&2
                fi
                echo "  修复后可从本阶段断点续跑:" >&2
                echo "    $(build_resume_cmd "$id")" >&2
                exit "$rc"
            fi
            echo "⚠ 阶段 [${num}] ${id} 失败(退出码 ${rc}),按 --keep-going 继续执行后续阶段。" >&2
        fi
    done

    print_summary $((SECONDS - total_start))
    if [ "$first_fail_rc" -ne 0 ]; then
        echo "✗ 共 ${fail_count} 个阶段失败:${failed_list}" >&2
        echo "  可从首个失败阶段断点续跑:" >&2
        echo "    $(build_resume_cmd "$first_fail_id")" >&2
        exit "$first_fail_rc"
    fi
    if $DRY_RUN; then
        echo "✅ Dry-run 预览完成(未执行实际测试)。"
    else
        echo "✅ 全部已选阶段顺序测试通过。"
    fi
}

main() {
    parse_args "$@"
    cd "$ROOT"
    if ! $DRY_RUN; then
        # 目录名带 pid:同一秒内的多次运行(例如守卫单测)不会互相覆盖日志。
        LOG_DIR="$LOG_ROOT/$(date +%Y%m%d-%H%M%S)-$$"
        INITIAL_GIT_STATUS="$(git -C "$ROOT" status --porcelain)"
    fi
    print_banner
    run_stages
}

# 仅在被直接执行时进入主流程;被 source 时只导出阶段表与函数(守卫单测据此直调纯函数)。
if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
    main "$@"
fi
