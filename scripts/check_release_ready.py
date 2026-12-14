#!/usr/bin/env python3
"""ZhuYe-CLI 发版就绪检查器：在打 tag 或推送 release tag 前校验本地、上游 submodule 与远端演练全绿。

作为上游 `ZhuYe` 的下游仓库，同时核对四道门禁：
1. 本仓版本与 `CHANGELOG.md`：`Cargo.toml` `[workspace.package].version` 与目标 tag 一致，且 `CHANGELOG.md` 已转正目标版本段；
2. 父仓锁定的 `zhuye-agent` gitlink（`git ls-tree <commit_sha> zhuye-agent`）：工作树干净且指针一致，已合入上游跟踪分支（默认 `origin/main`）；
3. 上游 `Asketisch/ZhuYe` 远端就绪度：`pinned_sha` 在上游 `docs-gate` 与 `CI` 均已通过（防下游带出未合入或上游挂红的核心提交）；
4. 本仓远端 Actions 状态：`ci` 与 `release` 演练（可用 `--skip-release-drill` 跳过 `release` 要求）最新非取消运行均为 `completed/success`。
"""

from __future__ import annotations

import argparse
from dataclasses import dataclass
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib
from typing import Iterable

ROOT = Path(__file__).resolve().parents[1]
SEMVER_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:[-+][0-9A-Za-z.-]+)?$")


@dataclass(frozen=True)
class WorkflowSpec:
    """单条必绿工作流定义。"""

    workflow_name: str
    workflow_file: str
    dispatch_cmd: str


@dataclass(frozen=True)
class WorkflowStatus:
    """单条工作流在目标 commit 上的判定结果。"""

    spec: WorkflowSpec
    state: str  # pass / running / fail / missing
    detail: str
    url: str = ""


@dataclass(frozen=True)
class TagTarget:
    """解析后的发布 tag 目标。"""

    tag_name: str
    version: str
    workflows: tuple[WorkflowSpec, ...]


CI_WORKFLOW = WorkflowSpec("ci", "ci.yml", "gh workflow run ci.yml --ref main")
RELEASE_WORKFLOW = WorkflowSpec("release", "release.yml", "gh workflow run release.yml --ref main")
UPSTREAM_WORKFLOWS = (
    WorkflowSpec("CI", "ci.yml", "gh workflow run ci.yml --ref main"),
    WorkflowSpec("docs-gate", "docs-gate.yml", "gh workflow run docs-gate.yml --ref main"),
)


def parse_tag_target(tag_name: str | None, *, require_release_drill: bool = True) -> TagTarget:
    """解析发布 tag 名并返回本仓必绿工作流矩阵。"""
    workflows = (CI_WORKFLOW, RELEASE_WORKFLOW) if require_release_drill else (CI_WORKFLOW,)
    if not tag_name:
        return TagTarget(tag_name="", version="", workflows=workflows)
    if not tag_name.startswith("v"):
        raise ValueError(f"不支持的发布 tag 命名: {tag_name}（期望如 v0.1.6）")
    ver = tag_name[1:]
    if not SEMVER_RE.match(ver):
        raise ValueError(f"发布 tag 版本格式非法: {tag_name}（期望如 v0.1.6）")
    return TagTarget(tag_name=tag_name, version=ver, workflows=workflows)


def read_workspace_version(root_dir: Path) -> str:
    """读取根 Cargo.toml `[workspace.package].version`。"""
    data = tomllib.loads((root_dir / "Cargo.toml").read_text(encoding="utf-8"))
    return str(data.get("workspace", {}).get("package", {}).get("version", ""))


def read_submodule_config(root_dir: Path, submodule_rel: str = "zhuye-agent") -> tuple[str, str]:
    """从 `.gitmodules` 读取上游 repo slug 与跟踪分支名（默认 `main`）。"""
    gitmodules = root_dir / ".gitmodules"
    branch = "main"
    repo_slug = ""
    if gitmodules.is_file():
        text = gitmodules.read_text(encoding="utf-8")
        b = re.search(r"^\s*branch\s*=\s*(\S+)", text, re.M)
        if b:
            branch = b.group(1).strip()
        u = re.search(r"^\s*url\s*=\s*(\S+)", text, re.M)
        if u:
            m = re.search(r"github\.com[:/]([^/]+/[^/.]+?)(?:\.git)?$", u.group(1).strip())
            if m:
                repo_slug = m.group(1)
    if not repo_slug:
        proc = subprocess.run(
            ["git", "-C", str(root_dir / submodule_rel), "remote", "get-url", "origin"],
            capture_output=True,
            text=True,
            check=False,
        )
        if proc.returncode == 0:
            m = re.search(r"github\.com[:/]([^/]+/[^/.]+?)(?:\.git)?$", proc.stdout.strip())
            if m:
                repo_slug = m.group(1)
    return repo_slug or "Asketisch/ZhuYe", branch


def resolve_pinned_submodule_sha(
    root_dir: Path, commit_sha: str, submodule_rel: str = "zhuye-agent"
) -> str:
    """读取目标父仓 commit 实际锁定的 submodule gitlink SHA。"""
    proc = subprocess.run(
        ["git", "-C", str(root_dir), "ls-tree", commit_sha, submodule_rel],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0 or not proc.stdout.strip():
        raise RuntimeError(f"无法在 commit {commit_sha[:12]} 中读取 `{submodule_rel}` 指针")
    parts = proc.stdout.strip().split()
    if len(parts) < 3 or parts[1] != "commit":
        raise RuntimeError(f"`{submodule_rel}` 不是 gitlink commit 对象: {proc.stdout.strip()}")
    return parts[2]


def validate_local_state(
    root_dir: Path,
    target: TagTarget,
    *,
    commit_sha: str = "HEAD",
    check_submodule_remote: bool = True,
    allow_unmerged_submodule: bool = False,
) -> tuple[list[str], str | None]:
    """校验版本号、CHANGELOG 转正状态与父仓锁定的 submodule 指针。返回 `(errors, pinned_sha)`。"""
    errors: list[str] = []
    cur = read_workspace_version(root_dir)
    if not cur:
        errors.append("Cargo.toml [workspace.package] 缺少 version")
        return errors, None

    if target.version and cur != target.version:
        errors.append(f"Cargo.toml 版本 `{cur}` 与目标 tag `{target.tag_name}` 不一致")

    check_ver = target.version or cur
    changelog_path = root_dir / "CHANGELOG.md"
    if not changelog_path.is_file():
        errors.append("缺少 CHANGELOG.md")
    else:
        cl_text = changelog_path.read_text(encoding="utf-8")
        if not re.search(rf"^## \[{re.escape(check_ver)}\]", cl_text, re.M):
            errors.append(f"CHANGELOG.md 尚未包含版本段 `## [{check_ver}]`（请先通过 --prepare 转正）")

    submodule = root_dir / "zhuye-agent"
    if not submodule.exists():
        errors.append("缺少 zhuye-agent submodule 目录")
        return errors, None

    st = subprocess.run(
        ["git", "-C", str(submodule), "status", "--porcelain"],
        capture_output=True,
        text=True,
        check=False,
    )
    if st.returncode != 0 or st.stdout.strip():
        errors.append("zhuye-agent submodule 内部存在未提交改动或无法读取状态")

    pinned_sha: str | None = None
    try:
        pinned_sha = resolve_pinned_submodule_sha(root_dir, commit_sha)
    except RuntimeError as exc:
        # 兼容孤立临时目录单测（非父仓 git 树时不强求 ls-tree）
        if (root_dir / ".git").exists():
            errors.append(str(exc))

    if pinned_sha and (submodule / ".git").exists():
        sub_head = subprocess.run(
            ["git", "-C", str(submodule), "rev-parse", "--verify", "HEAD"],
            capture_output=True,
            text=True,
            check=False,
        )
        if sub_head.returncode == 0 and sub_head.stdout.strip() != pinned_sha:
            errors.append(
                f"zhuye-agent 当前检出 {sub_head.stdout.strip()[:12]} 与父仓锁定指针 {pinned_sha[:12]} 不一致（请执行 git submodule update）"
            )

    if check_submodule_remote and pinned_sha:
        _, tracked_branch = read_submodule_config(root_dir)
        fetch = subprocess.run(
            ["git", "-C", str(submodule), "fetch", "origin", "--quiet"],
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
        if fetch.returncode == 0:
            contains = subprocess.run(
                ["git", "-C", str(submodule), "branch", "-r", "--contains", pinned_sha],
                capture_output=True,
                text=True,
                check=False,
            )
            branches = [ln.strip() for ln in contains.stdout.splitlines() if ln.strip()]
            if not branches:
                errors.append(
                    f"zhuye-agent 锁定指针 {pinned_sha[:12]} 不在上游远端任何分支上，CI clone 将失败"
                )
            elif not allow_unmerged_submodule and not any(
                b == f"origin/{tracked_branch}" or b.endswith(f"-> origin/{tracked_branch}")
                for b in branches
            ):
                errors.append(
                    f"zhuye-agent 锁定指针 {pinned_sha[:12]} 尚未合入上游 origin/{tracked_branch}（当前仅见于: {', '.join(branches)}；应急可用 --allow-unmerged-submodule）"
                )

    return errors, pinned_sha


def resolve_repo_slug(root_dir: Path, explicit_repo: str = "") -> str:
    """从 git origin 解析 `owner/repo`。"""
    if explicit_repo:
        return explicit_repo
    proc = subprocess.run(
        ["git", "-C", str(root_dir), "remote", "get-url", "origin"],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode == 0:
        m = re.search(r"github\.com[:/]([^/]+/[^/.]+?)(?:\.git)?$", proc.stdout.strip())
        if m:
            return m.group(1)
    raise RuntimeError("无法解析 GitHub 仓库 owner/repo（请检查 git origin 或传入 --repo）")


def resolve_commit_sha(root_dir: Path, ref_or_sha: str) -> str:
    """将 ref/annotated tag 解引用为底层 commit SHA。"""
    proc = subprocess.run(
        ["git", "-C", str(root_dir), "rev-parse", "--verify", f"{ref_or_sha}^{{commit}}"],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"无法解析目标 commit `{ref_or_sha}`: {proc.stderr.strip()}")
    return proc.stdout.strip()


def fetch_runs_for_commit(repo: str, commit_sha: str) -> list[dict]:
    """调用 `gh run list` 获取指定 commit 的 Actions 记录。"""
    if not shutil.which("gh"):
        raise RuntimeError("未检测到 `gh` CLI（请安装 GitHub CLI 并执行 `gh auth login`）")
    proc = subprocess.run(
        [
            "gh",
            "run",
            "list",
            "--repo",
            repo,
            "--commit",
            commit_sha,
            "--limit",
            "100",
            "--json",
            "databaseId,workflowName,status,conclusion,event,headBranch,createdAt,url",
        ],
        capture_output=True,
        text=True,
        timeout=30,
        check=False,
    )
    if proc.returncode != 0:
        err = proc.stderr.strip() or proc.stdout.strip()
        raise RuntimeError(f"查询 GitHub Actions 状态失败 ({repo}): {err}")
    data = json.loads(proc.stdout or "[]")
    if not isinstance(data, list):
        raise RuntimeError(f"gh run list 返回结构异常: {type(data).__name__}")
    return data


def evaluate_workflow_runs(
    runs: Iterable[dict],
    workflows: Iterable[WorkflowSpec],
    *,
    require_latest: bool = True,
) -> tuple[bool, list[WorkflowStatus]]:
    """纯函数判定必绿 workflow 状态。

    - `require_latest=True`（本仓 `HEAD` 门禁）：忽略 `cancelled` 后按时间取最新一条，防早期绿灯掩盖后续回归；
    - `require_latest=False`（上游已合入指针校验）：只要存在 `completed/success` 即放行（避免因其它 ref 并发触发被 runner 取消拖累），若全无成功记录仍按最新非取消状态报错。
    """
    all_runs = list(runs)
    results: list[WorkflowStatus] = []
    all_ok = True

    for spec in workflows:
        matched = [
            r
            for r in all_runs
            if r.get("workflowName") == spec.workflow_name
            and r.get("conclusion") != "cancelled"
        ]
        if not matched:
            all_ok = False
            results.append(WorkflowStatus(spec=spec, state="missing", detail="尚未在该 commit 上运行"))
            continue

        matched.sort(
            key=lambda r: (str(r.get("createdAt", "")), int(r.get("databaseId", 0))),
            reverse=True,
        )
        chosen = matched[0]
        if not require_latest:
            success_run = next(
                (
                    r
                    for r in matched
                    if r.get("status") == "completed" and r.get("conclusion") == "success"
                ),
                None,
            )
            if success_run is not None:
                chosen = success_run

        status = str(chosen.get("status", ""))
        conclusion = str(chosen.get("conclusion", ""))
        event = str(chosen.get("event", ""))
        branch = str(chosen.get("headBranch", ""))
        url = str(chosen.get("url", ""))
        ctx = f"{event}/{branch}".strip("/")

        if status != "completed":
            all_ok = False
            results.append(
                WorkflowStatus(
                    spec=spec,
                    state="running",
                    detail=f"仍在运行 ({status}, {ctx})",
                    url=url,
                )
            )
        elif conclusion == "success":
            results.append(
                WorkflowStatus(
                    spec=spec,
                    state="pass",
                    detail=f"success ({ctx})",
                    url=url,
                )
            )
        else:
            all_ok = False
            results.append(
                WorkflowStatus(
                    spec=spec,
                    state="fail",
                    detail=f"{conclusion or status} ({ctx})",
                    url=url,
                )
            )

    return all_ok, results


def _print_report(
    commit_sha: str,
    target: TagTarget,
    local_errors: list[str],
    statuses: list[WorkflowStatus],
    pinned_sha: str | None,
    upstream_repo: str,
    upstream_statuses: list[WorkflowStatus],
) -> None:
    label = target.tag_name or "(当前 main HEAD)"
    print(f"ZhuYe-CLI 发版门禁检查: commit={commit_sha[:12]}  target={label}")
    if local_errors:
        print("本地 / Submodule 指针校验失败:")
        for err in local_errors:
            print(f"  ✗ {err}")
    else:
        print("本地版本 / CHANGELOG / submodule 指针校验: ✓ 通过")

    badge_map = {
        "pass": "[PASS]   ",
        "running": "[RUNNING]",
        "fail": "[FAIL]   ",
        "missing": "[MISSING]",
    }
    remedies: list[str] = []

    if upstream_statuses:
        sub_label = pinned_sha[:12] if pinned_sha else "unknown"
        print(f"上游 {upstream_repo} ({sub_label}) 状态:")
        for item in upstream_statuses:
            line = f"  {badge_map[item.state]} {item.spec.workflow_name:<16} {item.detail}"
            if item.url:
                line += f"  {item.url}"
            print(line)

    print("本仓 GitHub Actions 状态:")
    for item in statuses:
        line = f"  {badge_map[item.state]} {item.spec.workflow_name:<16} {item.detail}"
        if item.url:
            line += f"  {item.url}"
        print(line)
        if item.state in ("missing", "fail"):
            remedies.append(item.spec.dispatch_cmd)

    if remedies:
        print("待补跑/触发演练命令:")
        for cmd in dict.fromkeys(remedies):
            print(f"  {cmd}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default="", help="待校验的发布 tag 名（如 v0.1.6）")
    parser.add_argument("--commit", default="HEAD", help="目标 commit/ref（默认 HEAD）")
    parser.add_argument("--repo", default="", help="GitHub owner/repo（默认读 origin）")
    parser.add_argument("--skip-local", action="store_true", help="跳过本地版本/CHANGELOG/submodule 校验")
    parser.add_argument("--skip-submodule-remote", action="store_true", help="跳过 submodule 远端 fetch 与上游 CI 校验")
    parser.add_argument("--allow-unmerged-submodule", action="store_true", help="允许 submodule 指向尚未合入上游跟踪分支的提交")
    parser.add_argument("--skip-release-drill", action="store_true", help="跳过本仓 release.yml 演练要求（仅要求 ci 全绿）")
    parser.add_argument("--skip-remote", action="store_true", help="跳过全部远端 GitHub Actions 绿灯校验")
    parser.add_argument("--json", action="store_true", help="输出 JSON 格式结果")
    args = parser.parse_args(argv)

    try:
        target = parse_tag_target(
            args.tag or None,
            require_release_drill=not args.skip_release_drill,
        )
        commit_sha = resolve_commit_sha(ROOT, args.commit)
    except (ValueError, RuntimeError) as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 2

    local_errors: list[str] = []
    pinned_sha: str | None = None
    if not args.skip_local:
        local_errors, pinned_sha = validate_local_state(
            ROOT,
            target,
            commit_sha=commit_sha,
            check_submodule_remote=(not args.skip_submodule_remote) and (not args.skip_remote),
            allow_unmerged_submodule=args.allow_unmerged_submodule,
        )
    elif (ROOT / ".git").exists():
        try:
            pinned_sha = resolve_pinned_submodule_sha(ROOT, commit_sha)
        except RuntimeError:
            pinned_sha = None

    remote_ok = True
    upstream_ok = True
    statuses: list[WorkflowStatus] = []
    upstream_statuses: list[WorkflowStatus] = []
    upstream_repo, _ = read_submodule_config(ROOT)

    if not args.skip_remote:
        try:
            repo = resolve_repo_slug(ROOT, args.repo)
            runs = fetch_runs_for_commit(repo, commit_sha)
            remote_ok, statuses = evaluate_workflow_runs(runs, target.workflows, require_latest=True)
            if pinned_sha and not args.skip_submodule_remote:
                up_runs = fetch_runs_for_commit(upstream_repo, pinned_sha)
                upstream_ok, upstream_statuses = evaluate_workflow_runs(
                    up_runs, UPSTREAM_WORKFLOWS, require_latest=False
                )
        except RuntimeError as exc:
            print(f"FAIL: {exc}", file=sys.stderr)
            return 2

    overall_ok = (not local_errors) and remote_ok and upstream_ok
    if args.json:
        print(
            json.dumps(
                {
                    "commit": commit_sha,
                    "tag": target.tag_name,
                    "ok": overall_ok,
                    "local_errors": local_errors,
                    "pinned_submodule_sha": pinned_sha,
                    "upstream_repo": upstream_repo,
                    "upstream_workflows": [
                        {
                            "workflow": s.spec.workflow_name,
                            "state": s.state,
                            "detail": s.detail,
                            "url": s.url,
                        }
                        for s in upstream_statuses
                    ],
                    "workflows": [
                        {
                            "workflow": s.spec.workflow_name,
                            "file": s.spec.workflow_file,
                            "state": s.state,
                            "detail": s.detail,
                            "url": s.url,
                            "dispatch_cmd": s.spec.dispatch_cmd,
                        }
                        for s in statuses
                    ],
                },
                ensure_ascii=False,
                indent=2,
            )
        )
    else:
        _print_report(
            commit_sha,
            target,
            local_errors,
            statuses,
            pinned_sha,
            upstream_repo,
            upstream_statuses,
        )

    return 0 if overall_ok else 1


if __name__ == "__main__":
    sys.exit(main())
