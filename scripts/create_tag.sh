#!/usr/bin/env bash
# scripts/create_tag.sh —— ZhuYe-CLI 两段式严谨发版入口（平时不增负，同 SHA 演练全绿后再打 tag）。
#
# 用法:
#   阶段一（本地终检 + 版本 bump + CHANGELOG 转正 + 推 main，暂不打 tag）:
#     ./scripts/create_tag.sh --prepare [ver] [--allow-current] [--full] [--dispatch] [--watch] [--no-push] [--dry-run] [--yes]
#
#   阶段二（校验当前 HEAD 本地、上游 submodule 与远端全绿后，原地打 v<ver> tag 并推送）:
#     ./scripts/create_tag.sh --tag [ver] [--skip-release-drill] [--skip-remote-check] [--no-push] [--dry-run] [--yes]
#
#   查看当前 HEAD 本地与远端演练就绪状态:
#     ./scripts/create_tag.sh --status [ver] [--skip-release-drill] [--watch] [--watch-timeout=3600]
#
# 其它选项:
#   --allow-current            允许基于当前 Cargo.toml 版本（未打 tag 且 CHANGELOG 未转正时）直接准备发版
#   --allow-unmerged-submodule 允许 submodule 指向尚未合入上游跟踪分支的 commit
#   --skip-release-drill       跳过本仓 release.yml 演练要求（仅校验 ci + 上游 submodule）
#   --skip-preflight           跳过阶段一的本地 release_preflight.sh 检查
#   --skip-remote-check        阶段二跳过远端 gh Actions 全绿校验（离线/应急用）
#   --one-shot                 显式沿用旧版单步 bump+tag+push（必须配合 --skip-remote-check）
#
# ⚠️ 推送 v* tag 会触发 release.yml → 三平台构建 tar.gz / zip 发 GitHub Release(公开)。

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
CARGO_TOML="$ROOT/Cargo.toml"
CHANGELOG="$ROOT/CHANGELOG.md"
SUBMODULE="$ROOT/zhuye-agent"

die() { echo "FAIL: $*" >&2; exit 1; }

# ── 版本号读取([workspace.package] 段,根清单是虚 manifest;依赖版本行不得误伤)──
cargo_version() {
  awk '/^\[workspace\.package\]/{f=1;next} /^\[/{f=0} f && /^version = /{print; exit}' \
    "$CARGO_TOML" | cut -d'"' -f2
}

is_semver() {
  printf '%s' "$1" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$'
}

usage() {
  sed -n '2,21p' "$0" | sed 's/^# \{0,1\}//'
  exit "${1:-0}"
}

ensure_clean_main_and_submodule() {
  local branch
  branch="$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
  # 分支约束属于安全边界:发版提交与 tag 必须落在 main 上。
  [ "$branch" = "main" ] || die "当前分支是 $branch —— 本脚本只能在 main 分支使用。"
  [ -z "$(git -C "$ROOT" status --porcelain)" ] \
    || die "工作区不干净 —— 发版前请先提交或暂存(stash)无关改动。"

  # submodule:指针必须已提交、内部干净、与父仓锁定指针一致且已合入上游跟踪分支。
  [ -z "$(git -C "$SUBMODULE" status --porcelain)" ] \
    || die "zhuye-agent submodule 内部有未提交改动 —— 核心改动回 ZhuYe 仓库提交。"
  local pinned_sha sub_head tracked_branch
  pinned_sha="$(git -C "$ROOT" ls-tree HEAD zhuye-agent | awk '{print $3}')"
  sub_head="$(git -C "$SUBMODULE" rev-parse --verify HEAD)"
  [ -n "$pinned_sha" ] && [ "$pinned_sha" = "$sub_head" ] \
    || die "zhuye-agent 当前检出(${sub_head:0:12})与父仓锁定指针(${pinned_sha:0:12})不一致 —— 先 git submodule update。"
  tracked_branch="$(git -C "$ROOT" config -f .gitmodules --get submodule.zhuye-agent.branch 2>/dev/null || echo main)"
  if git -C "$SUBMODULE" fetch origin --quiet 2>/dev/null; then
    local branches
    branches="$(git -C "$SUBMODULE" branch -r --contains "$pinned_sha" 2>/dev/null || true)"
    [ -n "$branches" ] \
      || die "zhuye-agent 锁定指针 ${pinned_sha:0:12} 不在 ZhuYe 远端任何分支上 —— 先推送上游或更新 submodule。"
    if ! $ALLOW_UNMERGED_SUBMODULE; then
      printf '%s\n' "$branches" | grep -Eq "(^|[[:space:]]|-> )origin/${tracked_branch}$" \
        || die "zhuye-agent 锁定指针 ${pinned_sha:0:12} 尚未合入上游 origin/${tracked_branch}（应急可用 --allow-unmerged-submodule）。"
    fi
  else
    echo "WARN: 无法 fetch ZhuYe 远端(离线?)—— 跳过 submodule 指针可达性校验。"
  fi
}

sync_check_origin_main() {
  local require_exact="${1:-false}"
  if git -C "$ROOT" fetch origin main --quiet 2>/dev/null; then
    local behind ahead
    behind="$(git -C "$ROOT" rev-list --count HEAD..origin/main)"
    [ "$behind" = "0" ] || die "本地 main 落后 origin/main $behind 个提交 —— 先 git pull。"
    if [ "$require_exact" = "true" ]; then
      ahead="$(git -C "$ROOT" rev-list --count origin/main..HEAD)"
      [ "$ahead" = "0" ] || die "本地 main 领先 origin/main $ahead 个提交尚未推送 —— 请先执行 --prepare 或 git push origin main。"
    fi
  else
    if [ "$require_exact" = "true" ]; then
      die "无法 fetch origin/main（离线？）—— 阶段二需确认当前 HEAD 已推送至 origin/main。"
    fi
    echo "WARN: 无法 fetch origin(离线?)—— 跳过远端同步校验。"
  fi
}

compute_next_version() {
  local cur="$1" arg="$2" allow_cur="${3:-false}" new
  if [ -n "$arg" ]; then
    new="${arg#v}"
    is_semver "$new" || die "非法版本号:$arg(应为 0.2.0 这样的三段式)"
    if [ "$new" = "$cur" ]; then
      # 若传入明确版本且与当前 Cargo.toml 一致，只要尚未打 tag 且 CHANGELOG 尚未转正即允许直接转正当前版本。
      if git -C "$ROOT" rev-parse -q --verify "refs/tags/v$new" >/dev/null; then
        die "tag v$new 已存在，不能复用当前版本。"
      fi
      if grep -qE "^## \[${new}\]" "$CHANGELOG"; then
        die "CHANGELOG.md 已存在 ## [${new}]，请指定新版本。"
      fi
      printf '%s' "$new"
      return 0
    fi
  elif [ "$allow_cur" = "true" ]; then
    if git -C "$ROOT" rev-parse -q --verify "refs/tags/v$cur" >/dev/null; then
      die "tag v$cur 已存在，无法使用 --allow-current。"
    fi
    if grep -qE "^## \[${cur}\]" "$CHANGELOG"; then
      die "CHANGELOG.md 已存在 ## [${cur}]，请指定新版本。"
    fi
    printf '%s' "$cur"
    return 0
  else
    local last="${cur##*.}"
    printf '%s' "$last" | grep -Eq '^[0-9]+$' \
      || die "当前版本 $cur 带预发布后缀,无法自动 +1 —— 请显式指定目标版本。"
    new="${cur%.*}.$((last + 1))"
  fi
  [ "$new" != "$cur" ] || die "目标版本 $new 与当前版本相同,无事可做。"
  printf '%s' "$new"
}

check_unreleased_non_empty() {
  python3 - "$CHANGELOG" <<'PYEOF'
import pathlib, sys

text = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
marker = "## [Unreleased]\n"
assert marker in text, "CHANGELOG 缺少 [Unreleased] 段 —— 请先补上再发版。"
body_start = text.index(marker) + len(marker)
next_h = text.find("\n## [", body_start)
next_h = text.find("\n## ", body_start) if next_h < 0 else next_h
assert next_h > 0, "CHANGELOG [Unreleased] 段之后找不到下一个版本段。"
body = text[body_start:next_h].strip("\n")
assert body and body != "(无)", "CHANGELOG [Unreleased] 段为空 —— 请先记录本次变更内容再发版。"
PYEOF
}

bump_promote_and_refresh_lock() {
  local old="$1" new="$2"
  python3 - "$CARGO_TOML" "$CHANGELOG" "$old" "$new" "$(date +%F)" <<'PYEOF'
import pathlib, sys

cargo, changelog, old, new, today = sys.argv[1:6]

if old != new:
    p = pathlib.Path(cargo)
    lines, inside, done, out = p.read_text(encoding="utf-8").splitlines(keepends=True), False, False, []
    for ln in lines:
        if ln.startswith("["):
            inside = ln.rstrip("\n") == "[workspace.package]"
        if inside and not done and ln.rstrip("\n") == f'version = "{old}"':
            ln, done = f'version = "{new}"\n', True
        out.append(ln)
    assert done, f"{cargo} 的 [workspace.package] 段中未找到 version = \"{old}\""
    p.write_text("".join(out), encoding="utf-8")

p = pathlib.Path(changelog)
text = p.read_text(encoding="utf-8")
marker = "## [Unreleased]\n"
assert marker in text, "CHANGELOG 缺少 [Unreleased] 段 —— 请先补上再发版。"
body_start = text.index(marker) + len(marker)
next_h = text.find("\n## [", body_start)
next_h = text.find("\n## ", body_start) if next_h < 0 else next_h
assert next_h > 0, "CHANGELOG [Unreleased] 段之后找不到下一个版本段。"
body = text[body_start:next_h].strip("\n")
assert body and body != "(无)", "CHANGELOG [Unreleased] 段为空 —— 请先记录本次变更内容再发版。"
text = (text[:body_start - len(marker)]
        + marker + "\n(无)\n\n"
        + f"## [{new}] — {today}\n\n{body}\n\n"
        + text[next_h + 1:])
p.write_text(text, encoding="utf-8")
PYEOF

  cargo check --workspace --quiet 2>/dev/null

  local cur2 stale_lock
  cur2="$(cargo_version)"
  [ "$cur2" = "$new" ] || die "bump 后版本复核失败(当前 $cur2,期望 $new)。"
  if [ "$old" != "$new" ]; then
    git -C "$ROOT" diff --quiet -- Cargo.lock \
      && die "Cargo.lock 未被刷新 —— 请手动执行 cargo check --workspace 后重试。"
  fi
  stale_lock="$(python3 - "$ROOT" "$new" <<'PYEOF'
import pathlib, sys, tomllib

root = pathlib.Path(sys.argv[1])
want = sys.argv[2]
expected_pkgs = {"zhuye-cli"}
up_cargo = root / "zhuye-agent" / "Cargo.toml"
if up_cargo.exists():
    for m in tomllib.loads(up_cargo.read_text(encoding="utf-8")).get("workspace", {}).get("members", []):
        m_cargo = root / "zhuye-agent" / m / "Cargo.toml"
        if m_cargo.exists():
            pkg = tomllib.loads(m_cargo.read_text(encoding="utf-8")).get("package", {}).get("name")
            if pkg:
                expected_pkgs.add(pkg)

lock = tomllib.loads((root / "Cargo.lock").read_text(encoding="utf-8"))
stale = [
    f'{p["name"]} {p.get("version")}'
    for p in lock.get("package", [])
    if p.get("name") in expected_pkgs and p.get("version") != want
]
print("\n".join(stale), end="")
PYEOF
)"
  [ -z "$stale_lock" ] || die "Cargo.lock 中工作区或子模块包仍有旧版本:$stale_lock"
}

dispatch_rehearsal() {
  command -v gh >/dev/null 2>&1 || die "未检测到 gh CLI，无法自动触发演练（可手动在 GitHub Actions 触发 release.yml）。"
  echo
  echo "── 触发远端发布演练工作流 (release.yml, main 分支) ──"
  gh workflow run release.yml --ref main
  echo "✓ 已触发 release.yml，ci.yml 会由 main 推送自动触发。"
}

wait_for_release_ready() {
  local ver="$1" timeout_s="$2" grace_s="$3"
  shift 3
  python3 - "$ROOT/scripts/check_release_ready.py" "v$ver" "$timeout_s" "$grace_s" "$@" <<'PYEOF'
import json, subprocess, sys, time

checker, tag, timeout_s, grace_s = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
extra = sys.argv[5:]
deadline = time.monotonic() + timeout_s
grace_deadline = time.monotonic() + grace_s

while True:
    proc = subprocess.run(
        ["python3", checker, "--tag", tag, "--commit", "HEAD", "--json", *extra],
        capture_output=True, text=True, check=False,
    )
    if proc.returncode == 2 or not proc.stdout.strip():
        print(proc.stderr or proc.stdout, file=sys.stderr)
        raise SystemExit(2)
    data = json.loads(proc.stdout)
    local_errors = data.get("local_errors") or []
    if local_errors:
        for e in local_errors:
            print(f"✗ {e}", file=sys.stderr)
        raise SystemExit(1)

    all_wfs = [
        *((f"upstream/{w.get('workflow')}", w) for w in (data.get("upstream_workflows") or [])),
        *((w.get("workflow"), w) for w in (data.get("workflows") or [])),
    ]
    lines = []
    any_fail = False
    any_running = False
    any_missing = False
    for label, w in all_wfs:
        st = w.get("state")
        detail = w.get("detail") or ""
        url = w.get("url") or ""
        if st == "fail":
            any_fail = True
        elif st == "running":
            any_running = True
        elif st == "missing":
            any_missing = True
        lines.append(f"  [{st.upper():<7}] {label:<18} {detail} {url}".rstrip())

    print(f"\n[{time.strftime('%H:%M:%S')}] {tag} @ {(data.get('commit') or '')[:12]}")
    print("\n".join(lines))

    if any_fail:
        raise SystemExit(1)
    if data.get("ok"):
        print(f"✅ {tag} 全部远端工作流已通过，可执行: ./scripts/create_tag.sh --tag {tag}")
        raise SystemExit(0)
    if any_missing and not any_running and time.monotonic() > grace_deadline:
        print("FAIL: 部分远端工作流仍未触发，请确认推送或手动 dispatch。", file=sys.stderr)
        raise SystemExit(1)
    if time.monotonic() >= deadline:
        print("FAIL: 等待远端工作流超时。", file=sys.stderr)
        raise SystemExit(1)
    time.sleep(15)
PYEOF
}

print_next_after_prepare() {
  local ver="$1"
  echo
  echo "下一步（等待当前 HEAD 在远端 ci + release 全绿后，再原地打 tag）:"
  if ! $DISPATCH; then
    echo "  1. 触发跨平台打包演练:"
    echo "     gh workflow run release.yml --ref main"
    echo "  2. 查看当前 commit 演练状态:"
  else
    echo "  1. 查看当前 commit 演练状态:"
  fi
  echo "     ./scripts/create_tag.sh --status $ver"
  echo "  3. 确认 [PASS] 后原地打 tag 发布:"
  echo "     ./scripts/create_tag.sh --tag $ver"
}

MODE=""
DRY_RUN=false
NO_PUSH=false
ASSUME_YES=false
FULL_PREFLIGHT=false
SKIP_PREFLIGHT=false
SKIP_REMOTE_CHECK=false
SKIP_RELEASE_DRILL=false
ALLOW_CURRENT=false
ALLOW_UNMERGED_SUBMODULE=false
DISPATCH=false
WATCH=false
WATCH_TIMEOUT=3600
VER_ARG=""

for arg in "$@"; do
  case "$arg" in
    --prepare)                 MODE="prepare" ;;
    --tag)                     MODE="tag" ;;
    --status)                  MODE="status" ;;
    --one-shot)                MODE="one-shot" ;;
    --dry-run)                 DRY_RUN=true ;;
    --no-push)                 NO_PUSH=true ;;
    --yes|-y)                  ASSUME_YES=true ;;
    --full)                    FULL_PREFLIGHT=true ;;
    --skip-preflight)          SKIP_PREFLIGHT=true ;;
    --skip-remote-check)       SKIP_REMOTE_CHECK=true ;;
    --skip-release-drill)      SKIP_RELEASE_DRILL=true ;;
    --allow-current)           ALLOW_CURRENT=true ;;
    --allow-unmerged-submodule) ALLOW_UNMERGED_SUBMODULE=true ;;
    --dispatch)                DISPATCH=true ;;
    --watch)                   WATCH=true ;;
    --watch-timeout=*)         WATCH_TIMEOUT="${arg#--watch-timeout=}" ;;
    --watch-timeout)           die "--watch-timeout 请使用 --watch-timeout=<秒>" ;;
    -h|--help)                 usage 0 ;;
    -*)                        die "未知参数: ${arg}（运行 --help 查看用法）" ;;
    *) [ -z "$VER_ARG" ] || die "只能指定一个版本,已收到:$VER_ARG 与 $arg"
       VER_ARG="$arg" ;;
  esac
done

if [ -z "$MODE" ]; then
  echo "FAIL: 为防误触发未经远端演练的 tag 发布，本脚本已拆分为两段式流程：" >&2
  echo "  1. 先 bump 并推 main 演练: ./scripts/create_tag.sh --prepare [ver] [--dispatch]" >&2
  echo "  2. 查看当前 HEAD 全绿状态: ./scripts/create_tag.sh --status [ver]" >&2
  echo "  3. 全绿后原地打 tag 发布:   ./scripts/create_tag.sh --tag [ver]" >&2
  echo "（如确需强制单步执行，请显式传入 --one-shot --skip-remote-check）" >&2
  exit 2
fi

if [ "$MODE" = "status" ]; then
  ver="${VER_ARG#v}"
  [ -n "$ver" ] || ver="$(cargo_version)"
  STATUS_FLAGS=()
  $SKIP_RELEASE_DRILL && STATUS_FLAGS+=(--skip-release-drill)
  $ALLOW_UNMERGED_SUBMODULE && STATUS_FLAGS+=(--allow-unmerged-submodule)
  if $WATCH; then
    wait_for_release_ready "$ver" "$WATCH_TIMEOUT" 15 "${STATUS_FLAGS[@]}"
    exit $?
  fi
  python3 "$ROOT/scripts/check_release_ready.py" --tag "v$ver" --commit HEAD "${STATUS_FLAGS[@]}"
  exit $?
fi

if [ "$MODE" = "prepare" ]; then
  ensure_clean_main_and_submodule
  sync_check_origin_main false

  CUR="$(cargo_version)"
  [ -n "$CUR" ] || die "Cargo.toml [workspace.package] 段读不到版本号。"
  NEW="$(compute_next_version "$CUR" "$VER_ARG" "$ALLOW_CURRENT")"
  git -C "$ROOT" rev-parse -q --verify "refs/tags/v$NEW" >/dev/null \
    && die "tag v$NEW 已存在 —— 换一个版本,或先清理旧 tag。"
  check_unreleased_non_empty

  echo "阶段一（发版准备）: $CUR → ${NEW}（提交 main，暂不打 tag v${NEW}）"

  if $DRY_RUN; then
    echo
    echo "── dry-run: 将执行以下动作 ──"
    if $SKIP_PREFLIGHT; then
      echo "  1. (--skip-preflight) 跳过本地发布终检"
    elif $FULL_PREFLIGHT; then
      echo "  1. 运行 ./scripts/release_preflight.sh --full"
    else
      echo "  1. 运行 ./scripts/release_preflight.sh"
    fi
    echo "  2. bump $CARGO_TOML ($CUR → $NEW) + cargo check 刷新 Cargo.lock + CHANGELOG 转正"
    echo "  3. git commit -m 'chore(release): v$NEW —— 版本 bump 与 CHANGELOG 转正'（不打 tag）"
    $NO_PUSH && echo "  4. (--no-push) 不推送 main" \
              || echo "  4. git push origin main"
    $DISPATCH && ! $NO_PUSH && echo "  5. 触发 release.yml (dry-run 演练)"
    exit 0
  fi

  if ! $SKIP_PREFLIGHT; then
    if $FULL_PREFLIGHT; then
      "$ROOT/scripts/release_preflight.sh" --full
    else
      "$ROOT/scripts/release_preflight.sh"
    fi
  fi

  bump_promote_and_refresh_lock "$CUR" "$NEW"

  git -C "$ROOT" add "$CARGO_TOML" "$ROOT/Cargo.lock" "$CHANGELOG"
  git -C "$ROOT" commit -m "chore(release): v$NEW —— 版本 bump 与 CHANGELOG 转正"
  echo
  echo "✓ 已提交 chore(release): v${NEW}（尚未打 tag）。"

  if $NO_PUSH; then
    echo "(--no-push) 未推送 main。后续手动执行: git push origin main"
    print_next_after_prepare "$NEW"
    exit 0
  fi

  if ! $ASSUME_YES; then
    read -r -p "确认推送 main 以触发 CI / 演练? 输入 yes 继续: " ans
    [ "$ans" = "yes" ] || { echo "已取消推送（提交保留在本地 main）。"; exit 1; }
  fi
  git -C "$ROOT" push origin main
  echo "✓ main 已推送。"

  if $DISPATCH; then
    dispatch_rehearsal
  fi
  if $WATCH; then
    WATCH_FLAGS=()
    $SKIP_RELEASE_DRILL && WATCH_FLAGS+=(--skip-release-drill)
    $ALLOW_UNMERGED_SUBMODULE && WATCH_FLAGS+=(--allow-unmerged-submodule)
    wait_for_release_ready "$NEW" "$WATCH_TIMEOUT" 90 "${WATCH_FLAGS[@]}"
  else
    print_next_after_prepare "$NEW"
  fi
  exit 0
fi

if [ "$MODE" = "tag" ]; then
  ensure_clean_main_and_submodule
  sync_check_origin_main true

  CUR="$(cargo_version)"
  if [ -n "$VER_ARG" ]; then
    TARGET="${VER_ARG#v}"
    is_semver "$TARGET" || die "非法版本号:$VER_ARG(应为 0.2.0 这样的三段式)"
    [ "$TARGET" = "$CUR" ] || die "当前版本为 $CUR 与目标 v$TARGET 不一致 —— 请先运行 ./scripts/create_tag.sh --prepare ${TARGET}。"
  else
    TARGET="$CUR"
  fi

  git -C "$ROOT" rev-parse -q --verify "refs/tags/v$TARGET" >/dev/null \
    && die "tag v$TARGET 已存在 —— 换一个版本,或先清理旧 tag。"

  echo "阶段二（原地打 Tag 发布）: v$TARGET @ $(git -C "$ROOT" rev-parse --short HEAD)"

  if ! $SKIP_PREFLIGHT; then
    "$ROOT/scripts/release_preflight.sh" --fast
  fi

  if ! $SKIP_REMOTE_CHECK; then
    TAG_CHECK_FLAGS=(--tag "v$TARGET" --commit HEAD)
    $SKIP_RELEASE_DRILL && TAG_CHECK_FLAGS+=(--skip-release-drill)
    $ALLOW_UNMERGED_SUBMODULE && TAG_CHECK_FLAGS+=(--allow-unmerged-submodule)
    python3 "$ROOT/scripts/check_release_ready.py" "${TAG_CHECK_FLAGS[@]}" \
      || die "当前 HEAD 尚未满足远端门禁（可用 --skip-release-drill 跳过演练要求，或 --skip-remote-check 应急跳过）。"
  else
    echo "WARN: 已使用 --skip-remote-check 跳过远端 GitHub Actions 绿灯检查。"
    python3 "$ROOT/scripts/check_release_ready.py" --tag "v$TARGET" --commit HEAD --skip-remote --skip-submodule-remote
  fi

  if $DRY_RUN; then
    echo
    echo "── dry-run: 将执行以下动作 ──"
    echo "  1. git tag -a v$TARGET (当前 HEAD)"
    $NO_PUSH && echo "  2. (--no-push) 不推送 tag" \
              || echo "  2. git push origin v${TARGET}（触发 release.yml 正式发版）"
    exit 0
  fi

  git -C "$ROOT" tag -a "v$TARGET" -m "zhuye-cli v$TARGET(终端 TUI 客户端)"
  echo "✓ 本地 tag v$TARGET 已创建。"

  if $NO_PUSH; then
    echo "(--no-push) 未推送。后续手动执行: git push origin v$TARGET"
    exit 0
  fi

  echo
  echo "⚠️  推送 v$TARGET 将触发正式发布:"
  echo "   - release.yml → 三平台 tar.gz / zip 发到 GitHub Release(公开)"
  if ! $ASSUME_YES; then
    read -r -p "确认推送 v$TARGET? 输入 yes 继续: " ans
    [ "$ans" = "yes" ] || { echo "已取消推送（tag v$TARGET 保留在本地）。"; exit 1; }
  fi

  if $SKIP_REMOTE_CHECK; then
    ZHUYE_SKIP_REMOTE_TAG_GATE=1 git -C "$ROOT" push origin "v$TARGET"
  elif $SKIP_RELEASE_DRILL; then
    ZHUYE_SKIP_RELEASE_DRILL=1 git -C "$ROOT" push origin "v$TARGET"
  else
    git -C "$ROOT" push origin "v$TARGET"
  fi
  echo "✓ tag v$TARGET 已推送,发布流水线已触发。"
  echo "发布成功后把 develop 快进到 main: git push origin main:develop"
  exit 0
fi

if [ "$MODE" = "one-shot" ]; then
  if ! $SKIP_REMOTE_CHECK && ! $DRY_RUN && ! $NO_PUSH; then
    die "--one-shot 会直接创建新 commit 并推送 tag，无法提前取得远端演练绿灯；请改用 --prepare + --tag，或显式补充 --skip-remote-check。"
  fi
  ensure_clean_main_and_submodule
  sync_check_origin_main false

  CUR="$(cargo_version)"
  NEW="$(compute_next_version "$CUR" "$VER_ARG")"
  git -C "$ROOT" rev-parse -q --verify "refs/tags/v$NEW" >/dev/null \
    && die "tag v$NEW 已存在 —— 换一个版本,或先清理旧 tag。"
  check_unreleased_non_empty

  echo "单步发版计划（--one-shot）:$CUR → $NEW,tag v$NEW"
  if $DRY_RUN; then
    echo "dry-run 结束,未改动任何东西。"
    exit 0
  fi

  if ! $SKIP_PREFLIGHT; then
    "$ROOT/scripts/release_preflight.sh"
  fi
  bump_promote_and_refresh_lock "$CUR" "$NEW"
  git -C "$ROOT" add "$CARGO_TOML" "$ROOT/Cargo.lock" "$CHANGELOG"
  git -C "$ROOT" commit -m "chore(release): v$NEW —— 版本 bump 与 CHANGELOG 转正"
  git -C "$ROOT" tag -a "v$NEW" -m "zhuye-cli v$NEW(终端 TUI 客户端)"

  if $NO_PUSH; then
    echo "(--no-push) 本地提交与 tag v$NEW 已创建，未推送。"
    exit 0
  fi
  if ! $ASSUME_YES; then
    read -r -p "确认推送 main 与 v$NEW? 输入 yes 继续: " ans
    [ "$ans" = "yes" ] || { echo "已取消（tag 与版本提交保留在本地）。"; exit 1; }
  fi
  ZHUYE_SKIP_REMOTE_TAG_GATE=1 git -C "$ROOT" push origin main "v$NEW"
  echo "tag v$NEW 已推送。"
  echo "发布成功后把 develop 快进到 main: git push origin main:develop"
fi
