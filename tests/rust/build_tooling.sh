#!/usr/bin/env bash
# tests/rust/build_tooling.sh —— 构建工具面(Makefile 清理目标 / profile 开关 / 增量范围)的语义断言。
#
# 覆盖:
#   make gc            —— incremental 按总量上限 LRU 淘汰(超出 GC_INC_MAX_MB 才从旧到新删)、
#                         examples、llvm-cov-target、tmp,以及超过 GC_DAYS(默认 7)天的
#                         build/<crate>/<hash> 单元;**不**误伤未超限的 incremental /
#                         .fingerprint / deps / 未过期 build 单元 / release 二进制
#   make gc DRY_RUN=1  —— 只打印待删路径,不删除任何文件
#   make gc-release    —— 只清 release / release-fast 的 build/,dev 热缓存与最终二进制不动
#   make gc-deep       —— 深清理:在 gc 之外再清全部 incremental / build / deps / .fingerprint
#   产物根覆盖          —— TARGET_DIR 可覆盖(默认跟随 CARGO_TARGET_DIR)
#   增量范围契约        —— 根 Cargo.toml「增量只对 zhuye-cli 具名打开」+ 真实 target/ 的运行时核对
#   被测 profile 开关   —— tests/lib.sh 的 ZHUYE_TEST_PROFILE 与 Makefile 的对应入口
#
# 断言方式:清理目标在临时产物根上跑真实 make,再检查文件系统结果 ——
# 断言到「哪些目录被清、哪些被保留」这一行为级,而不是「退出码 0」;
# profile 开关用桩函数顶替 cargo,只断言「传了什么参数、定位到哪个二进制」。
#
# 不依赖 release 二进制;除增量范围的运行时核对(只读 target/debug/incremental)外
# 不触碰仓库真实的 target/。退出码 0 = 全部通过。

set -u

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$HERE/../lib.sh"

cd "$ROOT"

# make 不存在时跳过(Windows 侧无 GNU make;CI 的 functional 套件本就不在 Windows 跑)。
if ! require_cmd make; then
    echo "  [SKIP] 未找到 make —— 构建工具面用例跳过(该平台无 GNU make)"
    exit 0
fi

TMP="$(mktemp -d "${TMPDIR:-/tmp}/zhuye-cli-build-tooling.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

FAKE_TARGET="$TMP/target"

# 单元体积:每个假增量单元 600 KB。上限取 1 MB 时「最新者保留、第二旧起淘汰」,
# 取 2 MB(或默认值)时全部保留 —— 淘汰只看总量,不看单元有几个。
UNIT_KB=600

# ok <名称> <0/1 结果>:记一条通过/失败(文件系统断言用)。
ok() {
    if [ "$2" -eq 0 ]; then
        PASS_COUNT+=1; echo "  [ok]   $1"
    else
        FAIL_COUNT+=1; FAIL_NAMES+=("$1"); echo "  [FAIL] $1"
    fi
}

# kept <路径...> / removed <路径...>:列出的路径全部存在 / 全部不存在时返回 0。
kept()    { local p; for p in "$@"; do [ -e "$p" ] || return 1; done; return 0; }
removed() { local p; for p in "$@"; do [ -e "$p" ] && return 1; done; return 0; }

# verdict <条件命令...>:条件成功输出 0、失败输出 1(喂给 ok 的第二个参数)。
verdict() { if "$@"; then echo 0; else echo 1; fi; }

# lru_evicted_oldest <旧单元路径> <新单元路径>:旧单元已淘汰且新单元仍在(喂给 verdict)。
lru_evicted_oldest() { [ ! -e "$1" ] && [ -e "$2" ]; }

# stamp_days_ago <天数>:N 天前的时间戳(touch -t 用),macOS 与 GNU date 各走各的写法。
stamp_days_ago() {
    if date -v-"$1"d +%Y%m%d%H%M >/dev/null 2>&1; then
        date -v-"$1"d +%Y%m%d%H%M
    else
        date -d "$1 days ago" +%Y%m%d%H%M
    fi
}

# unit <单元目录> <回拨天数>:造一个 600 KB 的假增量单元(含一个 session 子目录),
# 并把单元目录的修改时间回拨 —— LRU 按单元目录的修改时间排序。
unit() {
    mkdir -p "$1/s-session"
    dd if=/dev/zero of="$1/s-session/dep-graph.bin" bs=1024 count=$UNIT_KB 2>/dev/null
    [ "$2" -eq 0 ] || touch -t "$(stamp_days_ago "$2")" "$1"
}

# seed_fake_target:造一棵假的产物目录树,覆盖所有会影响清理结果的布局:
#   <profile>/incremental/<crate>-<hash>/ —— 各 profile 的增量单元(新 / 旧各一,LRU 用)
#   <triple>/<profile>/incremental/        —— 交叉编译(scripts/build.sh --target=<triple>)
#   <profile>/.fingerprint/                —— cargo 的新鲜度凭据
#   <profile>/deps/ + examples/            —— 已编译依赖与示例产物
#   <profile>/build/<crate>/<hash>/        —— Cargo 1.100 构建单元(过期才清)
#   release{,-fast}/build/                 —— release 系 profile 的构建单元(gc-release 专清)
#   llvm-cov-target/ + tmp/                —— 覆盖与临时产物
#   <profile>/<bin>                        —— release 二进制(测试套件依赖它)
seed_fake_target() {
    rm -rf "$FAKE_TARGET"
    mkdir -p "$FAKE_TARGET/debug/incremental" "$FAKE_TARGET/release-fast/incremental"
    mkdir -p "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental"
    # debug:zhuye_cli-live 刚用过(保留),zhuye_cli-stale 两天前(哈希变化留下的孤儿)
    unit "$FAKE_TARGET/debug/incremental/zhuye_cli-live" 0
    unit "$FAKE_TARGET/debug/incremental/zhuye_cli-stale" 2
    unit "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-new" 0
    unit "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-old" 3
    unit "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental/zhuye_cli-win-new" 0
    unit "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental/zhuye_cli-win-old" 4
    mkdir -p "$FAKE_TARGET/debug/.fingerprint/lib-foo"
    mkdir -p "$FAKE_TARGET/debug/deps" "$FAKE_TARGET/debug/examples"
    mkdir -p "$FAKE_TARGET/debug/build/some-crate/oldhash" "$FAKE_TARGET/debug/build/some-crate/newhash"
    mkdir -p "$FAKE_TARGET/release/build/rel-crate/h1" "$FAKE_TARGET/release-fast/build/rf-crate/h2"
    mkdir -p "$FAKE_TARGET/release" "$FAKE_TARGET/llvm-cov-target" "$FAKE_TARGET/tmp"
    : > "$FAKE_TARGET/debug/deps/libfoo.rlib"
    : > "$FAKE_TARGET/debug/examples/foo-example"
    : > "$FAKE_TARGET/debug/build/some-crate/oldhash/out"
    : > "$FAKE_TARGET/debug/build/some-crate/newhash/out"
    : > "$FAKE_TARGET/release/build/rel-crate/h1/out"
    : > "$FAKE_TARGET/release-fast/build/rf-crate/h2/out"
    : > "$FAKE_TARGET/llvm-cov-target/marker"
    : > "$FAKE_TARGET/tmp/marker"
    : > "$FAKE_TARGET/release/zhuye-cli"
    # find -mtime +N 按整天计;GC_DAYS 默认 7,回拨 8 天确保落在清理面内。
    touch -t "$(stamp_days_ago 8)" "$FAKE_TARGET/debug/build/some-crate/oldhash"
    touch -t "$(stamp_days_ago 8)" "$FAKE_TARGET/debug/build/some-crate/oldhash/out"
}

# ── 1. make gc:增量按总量上限 LRU 淘汰,不误伤已编译产物 ───────────────────

seed_fake_target

make gc TARGET_DIR="$FAKE_TARGET" GC_INC_MAX_MB=1 > "$TMP/gc.log" 2>&1
assert_exit "make gc 退出码为 0" 0 "$?"

# 增量单元各 600 KB:最新者累计 600 ≤ 1024 保留,第二旧起累计超 1024 淘汰。
ok "make gc 保留未超限的活跃 incremental 单元" \
    "$(verdict kept "$FAKE_TARGET/debug/incremental/zhuye_cli-live/s-session")"
ok "make gc 超出上限时淘汰较旧的 incremental 单元" \
    "$(verdict removed "$FAKE_TARGET/debug/incremental/zhuye_cli-stale")"
ok "make gc 的 LRU 在 release-fast 的 incremental 目录内独立计算" \
    "$(verdict lru_evicted_oldest \
        "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-old" \
        "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-new")"
ok "make gc 的 LRU 覆盖交叉编译 target 的 incremental" \
    "$(verdict lru_evicted_oldest \
        "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental/zhuye_cli-win-old" \
        "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental/zhuye_cli-win-new")"

# 回归护栏:删 .fingerprint 会让 cargo 把所有依赖判为「从未构建」
# (DirtyReason::FreshBuild)而下次 build 全量重编,代价远大于它占的体积 ——
# gc 不得碰它。
ok "make gc 保留 .fingerprint(删它会导致下次全量重编)" \
    "$(verdict kept "$FAKE_TARGET/debug/.fingerprint/lib-foo")"
ok "make gc 保留 deps 里已编译的 rlib" \
    "$(verdict kept "$FAKE_TARGET/debug/deps/libfoo.rlib")"
ok "make gc 清掉 examples 产物" "$(verdict removed "$FAKE_TARGET/debug/examples")"
ok "make gc 清掉 llvm-cov-target" "$(verdict removed "$FAKE_TARGET/llvm-cov-target")"
ok "make gc 清掉 tmp" "$(verdict removed "$FAKE_TARGET/tmp")"
ok "make gc 清掉超过 7 天的 build 单元" \
    "$(verdict removed "$FAKE_TARGET/debug/build/some-crate/oldhash")"
ok "make gc 保留未过期的 build 单元" \
    "$(verdict kept "$FAKE_TARGET/debug/build/some-crate/newhash/out")"
ok "make gc 保留 release 二进制(测试套件依赖它)" \
    "$(verdict kept "$FAKE_TARGET/release/zhuye-cli")"
ok "make gc 不碰 release 系 profile 的 build 单元(归 gc-release 管)" \
    "$(verdict kept "$FAKE_TARGET/release/build/rel-crate/h1/out")"

# ── 2. 上限充足时 LRU 不动手(淘汰只看总量,不看天数)───────────────────────

seed_fake_target
make gc TARGET_DIR="$FAKE_TARGET" GC_INC_MAX_MB=2 > "$TMP/gc-cap2.log" 2>&1
ok "上限充足时三天前的 incremental 单元也保留" \
    "$(verdict kept "$FAKE_TARGET/debug/incremental/zhuye_cli-stale/s-session" \
        "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-old")"

seed_fake_target
make gc TARGET_DIR="$FAKE_TARGET" > "$TMP/gc-default.log" 2>&1
ok "默认上限(2000MB)下未超限的 incremental 单元一律保留" \
    "$(verdict kept "$FAKE_TARGET/debug/incremental/zhuye_cli-stale/s-session" \
        "$FAKE_TARGET/x86_64-unknown-linux-gnu/debug/incremental/zhuye_cli-win-old")"

# ── 3. DRY_RUN=1:只打印待删路径,不删除 ────────────────────────────────────

seed_fake_target
make gc TARGET_DIR="$FAKE_TARGET" GC_INC_MAX_MB=1 DRY_RUN=1 > "$TMP/gc-dry.log" 2>&1
assert_exit "make gc DRY_RUN=1 退出码为 0" 0 "$?"
assert_contains "DRY_RUN 输出列出将淘汰的 incremental 单元" \
    "debug/incremental/zhuye_cli-stale" "$TMP/gc-dry.log"
assert_contains "DRY_RUN 输出列出将清理的过期 build 单元" \
    "some-crate/oldhash" "$TMP/gc-dry.log"
assert_contains "DRY_RUN 输出列出 llvm-cov-target" "llvm-cov-target" "$TMP/gc-dry.log"
ok "DRY_RUN=1 不淘汰 incremental 单元" \
    "$(verdict kept "$FAKE_TARGET/debug/incremental/zhuye_cli-stale/s-session")"
ok "DRY_RUN=1 不清过期 build 单元" \
    "$(verdict kept "$FAKE_TARGET/debug/build/some-crate/oldhash/out")"
ok "DRY_RUN=1 不清 llvm-cov-target / examples / tmp" \
    "$(verdict kept "$FAKE_TARGET/llvm-cov-target/marker" "$FAKE_TARGET/debug/examples/foo-example" \
        "$FAKE_TARGET/tmp/marker")"

# 预览后真跑一遍:待删集合应与预览一致(预览不是「仅供参考」)。
make gc TARGET_DIR="$FAKE_TARGET" GC_INC_MAX_MB=1 > "$TMP/gc-after-dry.log" 2>&1
ok "DRY_RUN 预览的 incremental 单元随后被真实 gc 淘汰" \
    "$(verdict removed "$FAKE_TARGET/debug/incremental/zhuye_cli-stale")"

# ── 4. 产物根默认跟随 CARGO_TARGET_DIR ────────────────────────────────────

# 把 Makefile 复制到临时目录再跑:这样即使配方硬编码了相对路径 target/,
# 落点也只是临时目录,不会碰到仓库真实的 target/。
# 断言「CARGO_TARGET_DIR 指向哪就清哪」—— 清理面必须跟着 cargo 的产物位置走,
# 不能钉死在仓库根的 target/。
mkdir -p "$TMP/mk"
cp "$ROOT/Makefile" "$TMP/mk/Makefile"

seed_fake_target
CARGO_TARGET_DIR="$FAKE_TARGET" make -C "$TMP/mk" gc GC_INC_MAX_MB=1 > "$TMP/gc-cargo-target-dir.log" 2>&1
assert_exit "make gc 在 CARGO_TARGET_DIR 下退出码为 0" 0 "$?"
ok "make gc 跟随 CARGO_TARGET_DIR 淘汰超限的 incremental、保留最新的" \
    "$(verdict lru_evicted_oldest \
        "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-old" \
        "$FAKE_TARGET/release-fast/incremental/zhuye_cli-rf-new")"
ok "make gc 跟随 CARGO_TARGET_DIR 时同样保留 .fingerprint" \
    "$(verdict kept "$FAKE_TARGET/debug/.fingerprint/lib-foo")"

# ── 5. 产物根不存在时不报错(未匹配的 glob 被静默忽略)──────────────────────

make gc TARGET_DIR="$TMP/does-not-exist" > "$TMP/gc-empty.log" 2>&1
assert_exit "make gc 在产物根不存在时退出码仍为 0" 0 "$?"

# ── 6. make gc-release:只让出 release 系构建单元 ──────────────────────────

seed_fake_target
make gc-release TARGET_DIR="$FAKE_TARGET" > "$TMP/gc-release.log" 2>&1
assert_exit "make gc-release 退出码为 0" 0 "$?"
ok "make gc-release 清掉 release 与 release-fast 的 build" \
    "$(verdict removed "$FAKE_TARGET/release/build" "$FAKE_TARGET/release-fast/build")"
ok "make gc-release 保留 release 二进制与 dev 热缓存" \
    "$(verdict kept "$FAKE_TARGET/release/zhuye-cli" \
        "$FAKE_TARGET/debug/incremental/zhuye_cli-live/s-session" \
        "$FAKE_TARGET/debug/build/some-crate/newhash/out")"

# ── 7. make gc-deep:全量重置 ──────────────────────────────────────────────

seed_fake_target
make gc-deep TARGET_DIR="$FAKE_TARGET" > "$TMP/gc-deep.log" 2>&1
assert_exit "make gc-deep 退出码为 0" 0 "$?"
ok "make gc-deep 清掉活跃 incremental(全量重置)" "$(verdict removed "$FAKE_TARGET/debug/incremental")"
ok "make gc-deep 清掉 deps / .fingerprint / build / examples" \
    "$(verdict removed "$FAKE_TARGET/debug/deps" "$FAKE_TARGET/debug/.fingerprint" \
        "$FAKE_TARGET/debug/build" "$FAKE_TARGET/debug/examples")"
ok "make gc-deep 保留 release 二进制" "$(verdict kept "$FAKE_TARGET/release/zhuye-cli")"

# ── 8. help 与目标同步 ─────────────────────────────────────────────────────

make help > "$TMP/help.txt" 2>&1
assert_contains "make help 列出 gc 目标" "gc " "$TMP/help.txt"
assert_contains "make help 列出 gc-release 目标" "gc-release" "$TMP/help.txt"
assert_contains "make help 列出 gc-deep 目标" "gc-deep" "$TMP/help.txt"
assert_contains "make help 列出 run-fast 目标" "run-fast" "$TMP/help.txt"

# ── 9. 增量范围契约:增量只对 zhuye-cli 具名打开 ────────────────────────────
#
# 根 profile 保持 incremental = false,只对 zhuye-cli 打开 —— 引擎 crate 被 Cargo
# 自动吸收为 workspace 成员,package."*" 不匹配成员,所以不能用通配符把引擎排除;
# 而引擎 crate 一旦开增量,每个都会留一份增量目录且不再被全局 sccache 缓存。

# profile_section <段名>:打印根 Cargo.toml 中某个 [profile.*] 段的正文(到下一个段头为止)。
profile_section() {
    awk -v h="[$1]" '$0 == h { on = 1; next } on && /^\[/ { exit } on' "$ROOT/Cargo.toml"
}
assert_matches "[profile.dev] 根上保持 incremental = false" \
    '^incremental = false$' <(profile_section "profile.dev")
assert_matches "[profile.release-fast] 根上保持 incremental = false" \
    '^incremental = false$' <(profile_section "profile.release-fast")
assert_matches "[profile.dev.package.zhuye-cli] 打开增量" \
    '^incremental = true$' <(profile_section "profile.dev.package.zhuye-cli")
assert_matches "[profile.test.package.zhuye-cli] 打开增量(包级覆盖不从 dev 继承)" \
    '^incremental = true$' <(profile_section "profile.test.package.zhuye-cli")
assert_matches "[profile.release-fast.package.zhuye-cli] 打开增量" \
    '^incremental = true$' <(profile_section "profile.release-fast.package.zhuye-cli")

# 运行时核对:真实产物根里的增量单元只应属于 zhuye-cli 自己的 target(lib / bin 的
# crate 名都是 zhuye_cli,另有 tests/*.rs 各一个集成测试 crate)。出现任何引擎 crate
# 的增量目录即契约失效。目录不存在或为空(没构建过 debug profile,或 CI 以
# CARGO_INCREMENTAL=0 构建)时不计数。
REAL_INCR="$ROOT/target/debug/incremental"
if [ -d "$REAL_INCR" ] && [ -n "$(ls -A "$REAL_INCR" 2>/dev/null)" ]; then
    allowed="zhuye_cli"
    for f in "$ROOT"/crates/zhuye-cli/tests/*.rs; do
        [ -e "$f" ] || continue
        allowed="$allowed|$(basename "$f" .rs)"
    done
    # rustc 的 disambiguator 是 base62 串(本机实测 13 位),不是 16 位十六进制。
    stray="$(ls "$REAL_INCR" | grep -vE "^($allowed)-[[:alnum:]]+$" || true)"
    ok "真实产物根的 incremental 单元只属于 zhuye-cli 的 target" \
        "$([ -z "$stray" ] && echo 0 || echo 1)"
    [ -z "$stray" ] || echo "         越界单元: $stray"
else
    echo "  [SKIP] target/debug/incremental 不存在或为空(未构建 debug profile)"
fi

# ── 10. 被测 profile 开关:ZHUYE_TEST_PROFILE ──────────────────────────────
#
# 默认 release(发布同款 fat-LTO 产物);设为 release-fast 时入口脚本改用快构建,
# 并把定位到的二进制路径导出给下游(Python 层与各子脚本)。这里用桩函数顶替
# cargo,只断言「传了什么参数、定位到哪个二进制」,不触发真实构建。
cat > "$TMP/probe.sh" <<'EOF'
# 桩:记录 cargo 收到的参数,不触发真实构建。
cargo() { printf '%s\n' "$*" >> "$PROBE_LOG"; }
source "$1"
ensure_release_binary >/dev/null 2>&1
printf 'cargo=%s\nbin=%s\nchild=%s\n' \
    "$(tail -n 1 "$PROBE_LOG" 2>/dev/null)" "$ZHUYE_CLI_BIN" "$(bash -c 'printf %s "$ZHUYE_CLI_BIN"')"
EOF

# probe <输出文件> <环境变量赋值...>:清掉继承来的相关变量后,在给定环境下跑一次探针。
probe() {
    local out="$1"; shift
    : > "$TMP/probe.log"
    env -u ZHUYE_CLI_BIN -u ZHUYE_TEST_PROFILE PROBE_LOG="$TMP/probe.log" "$@" \
        bash "$TMP/probe.sh" "$HERE/../lib.sh" > "$out" 2>&1
}

probe "$TMP/probe-default.txt"
assert_contains "默认 profile 为 release:构建命令带 --profile release" \
    "cargo=build --manifest-path $ROOT/Cargo.toml --profile release -p zhuye-cli --quiet --locked" \
    "$TMP/probe-default.txt"
assert_contains "默认 profile 定位到 target/release/zhuye-cli" \
    "bin=$ROOT/target/release/zhuye-cli" "$TMP/probe-default.txt"

probe "$TMP/probe-fast.txt" ZHUYE_TEST_PROFILE=release-fast
assert_contains "ZHUYE_TEST_PROFILE=release-fast 时改用 --profile release-fast" \
    "--profile release-fast -p zhuye-cli --quiet --locked" "$TMP/probe-fast.txt"
assert_contains "release-fast 时定位到 target/release-fast/zhuye-cli" \
    "bin=$ROOT/target/release-fast/zhuye-cli" "$TMP/probe-fast.txt"
assert_contains "ZHUYE_CLI_BIN 已导出,子进程取到同一路径" \
    "child=$ROOT/target/release-fast/zhuye-cli" "$TMP/probe-fast.txt"

probe "$TMP/probe-external.txt" ZHUYE_CLI_BIN=/opt/external/zhuye-cli
assert_contains "显式指定外部 ZHUYE_CLI_BIN 时信任自带二进制" \
    "bin=/opt/external/zhuye-cli" "$TMP/probe-external.txt"
ok "显式指定外部 ZHUYE_CLI_BIN 时不代跑 cargo" \
    "$([ ! -s "$TMP/probe.log" ] && echo 0 || echo 1)"

# Makefile 入口与 lib.sh 同口径(make -n 只展开命令,不构建)。默认值断言要清掉
# 调用方环境里的 ZHUYE_TEST_PROFILE,否则套件以 release-fast 跑时会被当成默认值。
env -u ZHUYE_TEST_PROFILE make -n coverage-audit > "$TMP/audit-default.txt" 2>&1
assert_contains "make coverage-audit 默认构建 release profile" \
    "--profile release -p zhuye-cli --quiet --locked" "$TMP/audit-default.txt"
env -u ZHUYE_TEST_PROFILE make -n coverage-audit ZHUYE_TEST_PROFILE=release-fast \
    > "$TMP/audit-fast.txt" 2>&1
assert_contains "make coverage-audit 跟随 ZHUYE_TEST_PROFILE" \
    "--profile release-fast -p zhuye-cli --quiet --locked" "$TMP/audit-fast.txt"
assert_contains "make coverage-audit 把被测二进制路径交给审计脚本" \
    "ZHUYE_CLI_BIN=$ROOT/target/release-fast/zhuye-cli" "$TMP/audit-fast.txt"
env -u ZHUYE_TEST_PROFILE make -n release-check > "$TMP/release-check.txt" 2>&1
ok "make release-check 三条命令全部钉死 release profile" \
    "$([ "$(grep -c 'ZHUYE_TEST_PROFILE=release ' "$TMP/release-check.txt")" -eq 3 ] && echo 0 || echo 1)"
make -n run-fast > "$TMP/run-fast.txt" 2>&1
assert_contains "make run-fast 走 build.sh --fast" "./scripts/build.sh --fast" "$TMP/run-fast.txt"
assert_contains "make run-fast 启动 release-fast 产物" \
    "./target/release-fast/zhuye-cli" "$TMP/run-fast.txt"

tfinish "build_tooling"
