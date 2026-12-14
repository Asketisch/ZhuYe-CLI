"""ZhuYe-CLI 两段式发版门禁与 pre-push tag 守卫单元测试。"""

from __future__ import annotations

import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = ROOT / "scripts"
sys.path.insert(0, str(SCRIPTS_DIR))

import check_release_ready  # noqa: E402


class CliReleaseGateTest(unittest.TestCase):
    """覆盖 tag 解析、远端 ci/release 状态判定、CHANGELOG 与 pre-push 门禁。"""

    def test_tag解析与远端运行状态判定(self) -> None:
        target = check_release_ready.parse_tag_target("v0.1.6")
        self.assertEqual(target.version, "0.1.6")
        self.assertEqual([w.workflow_name for w in target.workflows], ["ci", "release"])
        skip_drill = check_release_ready.parse_tag_target("v0.1.6", require_release_drill=False)
        self.assertEqual([w.workflow_name for w in skip_drill.workflows], ["ci"])

        for bad in ("v1", "0.1.6", "plugin-kms-v0.1.0"):
            with self.assertRaises(ValueError):
                check_release_ready.parse_tag_target(bad)

        runs_ok = [
            {
                "databaseId": 1,
                "workflowName": "ci",
                "status": "completed",
                "conclusion": "cancelled",
                "event": "push",
                "headBranch": "main",
                "createdAt": "2026-12-14T10:00:00Z",
                "url": "https://example.com/1",
            },
            {
                "databaseId": 2,
                "workflowName": "ci",
                "status": "completed",
                "conclusion": "success",
                "event": "push",
                "headBranch": "main",
                "createdAt": "2026-12-14T10:05:00Z",
                "url": "https://example.com/2",
            },
            {
                "databaseId": 3,
                "workflowName": "release",
                "status": "completed",
                "conclusion": "success",
                "event": "workflow_dispatch",
                "headBranch": "main",
                "createdAt": "2026-12-14T10:10:00Z",
                "url": "https://example.com/3",
            },
        ]
        ok, statuses = check_release_ready.evaluate_workflow_runs(runs_ok, target.workflows)
        self.assertTrue(ok)
        self.assertTrue(all(s.state == "pass" for s in statuses))

        runs_missing_release = runs_ok[:2]
        ok_miss, miss_statuses = check_release_ready.evaluate_workflow_runs(
            runs_missing_release, target.workflows
        )
        self.assertFalse(ok_miss)
        rel_status = next(s for s in miss_statuses if s.spec.workflow_name == "release")
        self.assertEqual(rel_status.state, "missing")

        runs_newer_fail = [
            *runs_ok,
            {
                "databaseId": 4,
                "workflowName": "release",
                "status": "completed",
                "conclusion": "failure",
                "event": "workflow_dispatch",
                "headBranch": "main",
                "createdAt": "2026-12-14T10:20:00Z",
                "url": "https://example.com/4",
            },
        ]
        ok_fail, fail_statuses = check_release_ready.evaluate_workflow_runs(
            runs_newer_fail, target.workflows
        )
        self.assertFalse(ok_fail)
        self.assertEqual(
            next(s for s in fail_statuses if s.spec.workflow_name == "release").state,
            "fail",
        )

        # 上游指针校验模式 (require_latest=False): 只要存在 success 即放行，全无 success 仍拦截
        up_ok, _ = check_release_ready.evaluate_workflow_runs(
            [
                {
                    "databaseId": 1,
                    "workflowName": "CI",
                    "status": "completed",
                    "conclusion": "success",
                    "event": "push",
                    "headBranch": "main",
                    "createdAt": "2026-12-14T10:00:00Z",
                    "url": "https://example.com/u1",
                },
                {
                    "databaseId": 2,
                    "workflowName": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "event": "push",
                    "headBranch": "v0.1.26",
                    "createdAt": "2026-12-14T10:05:00Z",
                    "url": "https://example.com/u2",
                },
                {
                    "databaseId": 3,
                    "workflowName": "docs-gate",
                    "status": "completed",
                    "conclusion": "success",
                    "event": "push",
                    "headBranch": "main",
                    "createdAt": "2026-12-14T10:01:00Z",
                    "url": "https://example.com/u3",
                },
            ],
            check_release_ready.UPSTREAM_WORKFLOWS,
            require_latest=False,
        )
        self.assertTrue(up_ok)

        up_fail, _ = check_release_ready.evaluate_workflow_runs(
            [
                {
                    "databaseId": 4,
                    "workflowName": "CI",
                    "status": "completed",
                    "conclusion": "failure",
                    "event": "push",
                    "headBranch": "main",
                    "createdAt": "2026-12-14T10:00:00Z",
                    "url": "https://example.com/u4",
                },
                {
                    "databaseId": 5,
                    "workflowName": "docs-gate",
                    "status": "completed",
                    "conclusion": "success",
                    "event": "push",
                    "headBranch": "main",
                    "createdAt": "2026-12-14T10:01:00Z",
                    "url": "https://example.com/u5",
                },
            ],
            check_release_ready.UPSTREAM_WORKFLOWS,
            require_latest=False,
        )
        self.assertFalse(up_fail)

    def test_gitlink读取与真实submodule指针解析(self) -> None:
        pinned = check_release_ready.resolve_pinned_submodule_sha(ROOT, "HEAD")
        self.assertRegex(pinned, r"^[0-9a-f]{40}$")
        repo_slug, branch = check_release_ready.read_submodule_config(ROOT)
        self.assertEqual(repo_slug, "Asketisch/ZhuYe")
        self.assertEqual(branch, "main")

    def test_版本与CHANGELOG校验及缺失拦截(self) -> None:
        cur = check_release_ready.read_workspace_version(ROOT)
        self.assertTrue(cur)

        with tempfile.TemporaryDirectory() as tmp:
            tmp_root = Path(tmp)
            shutil.copy2(ROOT / "Cargo.toml", tmp_root / "Cargo.toml")
            sub = tmp_root / "zhuye-agent"
            sub.mkdir()
            subprocess.run(["git", "-C", str(sub), "init", "-q"], check=True)
            (tmp_root / "CHANGELOG.md").write_text(
                f"## [Unreleased]\n\n(无)\n\n## [{cur}] — 2026-12-14\n\n- init\n",
                encoding="utf-8",
            )
            errs_init, _ = check_release_ready.validate_local_state(
                tmp_root,
                check_release_ready.parse_tag_target(f"v{cur}"),
                check_submodule_remote=False,
            )
            self.assertEqual(
                errs_init,
                [],
            )

            # 缺少当前版本小节时必须被拦截
            (tmp_root / "CHANGELOG.md").write_text("## [Unreleased]\n\n(无)\n", encoding="utf-8")
            errs, _ = check_release_ready.validate_local_state(
                tmp_root,
                check_release_ready.parse_tag_target(f"v{cur}"),
                check_submodule_remote=False,
            )
            self.assertTrue(any("CHANGELOG.md" in e for e in errs))

            # 对齐版本段后应无错误
            (tmp_root / "CHANGELOG.md").write_text(
                f"## [Unreleased]\n\n(无)\n\n## [{cur}] — 2026-12-14\n\n- init\n",
                encoding="utf-8",
            )
            errs_ok, _ = check_release_ready.validate_local_state(
                tmp_root,
                check_release_ready.parse_tag_target(f"v{cur}"),
                check_submodule_remote=False,
            )
            self.assertEqual(errs_ok, [])

    def test_pre_push钩子仅拦截发布tag且普通分支零阻塞放行(self) -> None:
        head_sha = subprocess.check_output(
            ["git", "-C", str(ROOT), "rev-parse", "HEAD"], text=True
        ).strip()
        gate = str(SCRIPTS_DIR / "git_pre_push_tag_gate.sh")

        branch_push = subprocess.run(
            ["bash", gate, "origin", "https://example.com/repo.git"],
            input=f"refs/heads/main {head_sha} refs/heads/main {head_sha}\n",
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(branch_push.returncode, 0, branch_push.stderr)

        delete_tag = subprocess.run(
            ["bash", gate, "origin", "https://example.com/repo.git"],
            input=f"(delete) {'0'*40} refs/tags/v0.1.0 {head_sha}\n",
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(delete_tag.returncode, 0, delete_tag.stderr)

        bad_tag = subprocess.run(
            ["bash", gate, "origin", "https://example.com/repo.git"],
            input=f"refs/tags/v99.99.99 {head_sha} refs/tags/v99.99.99 {'0'*40}\n",
            env={
                **os.environ,
                "ZHUYE_SKIP_REMOTE_TAG_GATE": "1",
                "ZHUYE_IN_RELEASE_GATE_TEST": "1",
            },
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(bad_tag.returncode, 0)

    def test_release演练已校验归档且create_tag拒绝无模式直推(self) -> None:
        rel_yml = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
        release_block = rel_yml.split("  release:", 1)[1]
        self.assertNotIn("runs-on: ubuntu-latest\n    if: startsWith(github.ref", release_block)
        self.assertIn("if: startsWith(github.ref, 'refs/tags/v')", release_block)
        self.assertIn("SHA256SUMS.txt", release_block)

        bare = subprocess.run(
            ["bash", str(SCRIPTS_DIR / "create_tag.sh")],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertNotEqual(bare.returncode, 0)
        self.assertIn("--prepare", bare.stderr)
        self.assertIn("--tag", bare.stderr)

        help_res = subprocess.run(
            ["bash", str(SCRIPTS_DIR / "create_tag.sh"), "--help"],
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(help_res.returncode, 0, help_res.stderr)
        self.assertIn("--status", help_res.stdout)


if __name__ == "__main__":
    unittest.main()
