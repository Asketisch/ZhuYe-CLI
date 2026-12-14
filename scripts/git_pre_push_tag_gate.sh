#!/usr/bin/env bash
# scripts/git_pre_push_tag_gate.sh —— ZhuYe-CLI Git pre-push 发布 tag 专属守卫。
#
# 平时推送分支直接放行（零耗时）；仅当推送 refs/tags/v* 时校验：
# 1. check_release_ready.py --skip-remote（版本号 / CHANGELOG / submodule 状态）
# 2. release_preflight.sh --fast（镜像 / 调度器 / YAML / fmt）
# 3. 确认 tagged commit 已合入 origin/main，且远端 ci + release 均已通过
#
# 安装到当前仓库（含 worktree）：
#   ./scripts/git_pre_push_tag_gate.sh --install

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"

if [ "${1:-}" = "--install" ]; then
  HOOK_PATH="$(git -C "$ROOT" rev-parse --git-path hooks/pre-push)"
  mkdir -p "$(dirname "$HOOK_PATH")"
  cat > "$HOOK_PATH" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
REPO_ROOT="$(git rev-parse --show-toplevel)"
exec "$REPO_ROOT/scripts/git_pre_push_tag_gate.sh" "$@"
EOF
  chmod +x "$HOOK_PATH"
  echo "✅ 已安装 pre-push 发布 tag 门禁到: $HOOK_PATH"
  exit 0
fi

if [ "${ZHUYE_SKIP_TAG_GATE:-0}" = "1" ]; then
  exit 0
fi

ZERO_SHA="0000000000000000000000000000000000000000"
RELEASE_TAGS=()

while read -r _local_ref local_sha remote_ref _remote_sha; do
  [ -n "${remote_ref:-}" ] || continue
  [ "$local_sha" != "$ZERO_SHA" ] || continue
  case "$remote_ref" in
    refs/tags/v*)
      RELEASE_TAGS+=("${remote_ref#refs/tags/}:${local_sha}")
      ;;
  esac
done

if [ "${#RELEASE_TAGS[@]}" -eq 0 ]; then
  exit 0
fi

echo
echo "🔒 检测到发布 tag 推送，执行 ZhuYe-CLI 发版严谨门禁（平时分支推送不触发）..."

SUB_REMOTE_FLAG=()
if [ "${ZHUYE_SKIP_REMOTE_TAG_GATE:-0}" = "1" ]; then
  SUB_REMOTE_FLAG+=(--skip-submodule-remote)
fi

for entry in "${RELEASE_TAGS[@]}"; do
  tag_name="${entry%%:*}"
  obj_sha="${entry##*:}"
  commit_sha="$(git -C "$ROOT" rev-parse --verify "${obj_sha}^{commit}")"
  python3 "$ROOT/scripts/check_release_ready.py" \
    --tag "$tag_name" \
    --commit "$commit_sha" \
    --skip-remote \
    "${SUB_REMOTE_FLAG[@]}" >/dev/null
done

"$ROOT/scripts/release_preflight.sh" --fast

git -C "$ROOT" fetch origin main --quiet 2>/dev/null || true

REMOTE_FLAG=()
if [ "${ZHUYE_SKIP_REMOTE_TAG_GATE:-0}" = "1" ]; then
  echo "WARN: 已设置 ZHUYE_SKIP_REMOTE_TAG_GATE=1，跳过远端 GitHub Actions 绿灯校验。"
  REMOTE_FLAG+=(--skip-remote --skip-submodule-remote)
fi
if [ "${ZHUYE_SKIP_RELEASE_DRILL:-0}" = "1" ]; then
  REMOTE_FLAG+=(--skip-release-drill)
fi
if [ "${ZHUYE_ALLOW_UNMERGED_SUBMODULE:-0}" = "1" ]; then
  REMOTE_FLAG+=(--allow-unmerged-submodule)
fi

for entry in "${RELEASE_TAGS[@]}"; do
  tag_name="${entry%%:*}"
  obj_sha="${entry##*:}"
  commit_sha="$(git -C "$ROOT" rev-parse --verify "${obj_sha}^{commit}")"

  if [ "${ZHUYE_SKIP_REMOTE_TAG_GATE:-0}" != "1" ] \
    && git -C "$ROOT" rev-parse --verify --quiet refs/remotes/origin/main >/dev/null; then
    if ! git -C "$ROOT" merge-base --is-ancestor "$commit_sha" refs/remotes/origin/main; then
      echo "FAIL: tag $tag_name 指向的 commit (${commit_sha:0:12}) 尚未合入并推送到 origin/main。" >&2
      echo "请先执行 ./scripts/create_tag.sh --prepare 推 main 并等待演练全绿后再推 tag。" >&2
      exit 1
    fi
  fi

  python3 "$ROOT/scripts/check_release_ready.py" \
    --tag "$tag_name" \
    --commit "$commit_sha" \
    "${REMOTE_FLAG[@]}"
done

echo "✅ ZhuYe-CLI 发布 tag 门禁全部通过，允许推送。"
