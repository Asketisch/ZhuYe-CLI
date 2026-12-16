"""本地全量顺序测试编排脚本(scripts/verify_all.sh)与门禁同步的守卫测试。"""

from __future__ import annotations

import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = ROOT / "scripts"
WORKFLOWS_DIR = ROOT / ".github" / "workflows"
VERIFY = SCRIPTS_DIR / "verify_all.sh"

EXPECTED_STAGES = [
    "static",
    "host-rust",
    "host-e2e",
    "host-pkg",
    "linux-x64",
    "windows-xwin",
    "linux-arm64",
    "deps-audit",
    "nightly",
    "artifacts-verify",
]

# 只含系统工具目录的 PATH 需要覆盖到的命令:verify_all.sh 在被隔离的 PATH 下跑失败路径时用到它们。
_SYSTEM_TOOLS = (
    "git", "mkdir", "tee", "date", "sed", "tr", "grep", "diff",
    "find", "sort", "awk", "mktemp", "rm", "cat", "uname",
)

# CI 引用、但本地链路有意不复刻的脚本:每一项都必须在 verify_all.sh 的「设计性排除」清单里留名。
_EXCLUDED_FROM_LOCAL = {
    "tests/conpty.py": "Windows runner 专属(ConPTY),本脚本面向 macOS / Linux 宿主",
}


def _bash() -> str:
    """优先使用宿主 /bin/bash,校验 macOS Bash 3.2 兼容性。"""
    return "/bin/bash" if Path("/bin/bash").is_file() else "bash"


def _run(args: list[str], *, env_extra: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    """在仓库根用 bash 运行一条命令;屏蔽 stdin,任何被测脚本都不得等待交互输入。"""
    env = os.environ.copy()
    if env_extra:
        env.update(env_extra)
    return subprocess.run(
        [_bash(), *args],
        cwd=str(ROOT),
        capture_output=True,
        text=True,
        check=False,
        env=env,
        stdin=subprocess.DEVNULL,
    )


def _run_verify(
    args: list[str], *, log_root: Path, env_extra: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    """运行 verify_all.sh,日志根指到临时目录,不往仓库的 target/verify-all 里写。"""
    extra = {"ZHUYE_VERIFY_LOG_ROOT": str(log_root)}
    if env_extra:
        extra.update(env_extra)
    return _run([str(VERIFY), *args], env_extra=extra)


def _system_path(test: unittest.TestCase) -> str:
    """只含系统工具目录的 PATH:让装在 ~/.cargo/bin 之类的可选工具(cargo-audit)不可见。"""
    dirs: list[str] = []
    for tool in _SYSTEM_TOOLS:
        path = shutil.which(tool)
        test.assertIsNotNone(path, f"缺少系统工具 {tool}")
        assert path is not None
        parent = str(Path(path).resolve().parent)
        if parent not in dirs:
            dirs.append(parent)
    for d in dirs:
        test.assertFalse(
            os.path.exists(os.path.join(d, "cargo-audit")),
            f"系统工具目录 {d} 里出现 cargo-audit,无法用 PATH 隔离模拟缺工具",
        )
    return os.pathsep.join(dirs)


def _assert_contains(test: unittest.TestCase, haystack: str, needle: str, msg: str) -> None:
    """断言 haystack 含 needle,失败时只报 msg(assertIn 会把整个 haystack 打进失败信息)。"""
    if needle not in haystack:
        test.fail(msg)


def _code_only(text: str) -> str:
    """去掉注释与面向人的输出(echo 的参数),只留可执行代码,供「不得触发远端」断言使用。"""
    text = re.sub(r"^[ \t]*#.*$", "", text, flags=re.M)
    text = re.sub(r"[ \t]+#.*$", "", text, flags=re.M)
    text = re.sub(r"echo[ \t]+(?:\"(?:[^\"\\]|\\.)*\"|'[^']*'|[^;&|]*)", "", text)
    return text


class VerifyScriptsTest(unittest.TestCase):
    """覆盖 verify_all.sh / workflow.sh / release_preflight.sh / docker_ci.sh 的语法与契约。"""

    def test_工作台脚本通过_bash_语法检查(self) -> None:
        for rel in (
            "scripts/verify_all.sh",
            "scripts/workflow.sh",
            "scripts/release_preflight.sh",
            "scripts/docker_ci.sh",
        ):
            with self.subTest(script=rel):
                proc = _run(["-n", str(ROOT / rel)])
                self.assertEqual(proc.returncode, 0, f"{rel} 语法错误:\n{proc.stderr}")

    def test_verify_all_阶段列表与_dry_run_按序覆盖且无副作用(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            log_root = Path(tmp) / "logs"

            lst = _run_verify(["--list"], log_root=log_root)
            self.assertEqual(lst.returncode, 0, lst.stderr)
            last_pos = -1
            for sid in EXPECTED_STAGES:
                pos = lst.stdout.find(sid)
                self.assertGreater(pos, last_pos, f"--list 输出顺序异常或缺失 {sid}:\n{lst.stdout}")
                last_pos = pos
            self.assertIn("设计性排除", lst.stdout)

            dry = _run_verify(["--dry-run"], log_root=log_root)
            self.assertEqual(dry.returncode, 0, dry.stderr)
            self.assertIn("Dry-run 预览完成", dry.stdout)
            # 每个阶段的核心命令都要出现在预览里(防止阶段被悄悄掏空)。
            # 注:Bash 3.2 的 printf %q 会把逗号转义成 `\,`,所以含逗号的参数只断言到逗号前。
            for token in (
                "release_preflight.sh --fast",
                "cargo clippy --workspace --all-targets --locked -- -D warnings",
                "--bin mock_mcp_server",
                "run_all.sh functional",
                "coverage_audit.py --strict",
                "run_all.sh e2e-gateway",
                "build.sh --dist",
                "docker_ci.sh check --arch amd64 --mode full --targets linux",
                "docker_ci.sh pkg --arch amd64",
                "docker_ci.sh check --arch amd64 --mode quick --targets win-x64",
                "tests/performance.py",
                "tests/soak.py",
                "run --task tui.contract.differential",
                "verify_dist_checksums",
                "verify_clean_git_delta",
            ):
                with self.subTest(dry_run_token=token):
                    _assert_contains(self, dry.stdout, token, f"--dry-run 预览缺少阶段命令: {token}")
            self.assertIn("未传 --with-linux-arm64", dry.stdout)
            self.assertIn("未传 --with-audit", dry.stdout)

            dry_opt = _run_verify(
                ["--dry-run", "--with-linux-arm64", "--with-audit", "--ci-only"], log_root=log_root
            )
            self.assertEqual(dry_opt.returncode, 0, dry_opt.stderr)
            self.assertIn("模式: CI-Only", dry_opt.stdout)
            self.assertIn("Docker Linux ARM64 全量门禁", dry_opt.stdout)
            self.assertIn("cargo audit --deny warnings", dry_opt.stdout)
            self.assertIn("跳过 (--ci-only)", dry_opt.stdout)
            self.assertNotIn("docker_ci.sh pkg", dry_opt.stdout, "--ci-only 不重复打包")

            dry_from = _run_verify(["--dry-run", "--from", "5"], log_root=log_root)
            self.assertEqual(dry_from.returncode, 0, dry_from.stderr)
            self.assertIn("跳过 (--from=linux-x64)", dry_from.stdout)

            dry_nodocker = _run_verify(["--dry-run", "--no-docker"], log_root=log_root)
            self.assertEqual(dry_nodocker.returncode, 0, dry_nodocker.stderr)
            self.assertEqual(dry_nodocker.stdout.count("跳过 (--no-docker)"), 3, dry_nodocker.stdout)

            dry_kg = _run_verify(
                ["--dry-run", "--keep-going", "--only", "static,windows-xwin"], log_root=log_root
            )
            self.assertEqual(dry_kg.returncode, 0, dry_kg.stderr)
            self.assertIn("Keep-Going: true", dry_kg.stdout)

            self.assertFalse(log_root.exists(), "--dry-run / --list 不得创建日志目录")

    def test_verify_all_非法参数与阶段名_fail_closed(self) -> None:
        bad_cases = [
            ["--unknown-flag"],
            ["--from", "not-a-stage"],
            ["--from", ""],
            ["--from="],
            ["--from", "0"],
            ["--from", "11"],
            ["--only", "static,bogus"],
            ["--only", ""],
            ["--only", "static,,"],
            ["--skip", "unknown-stage"],
            ["--skip", ""],
            ["--skip=a,b"],
            ["--from", "static", "--only", "host-rust"],
        ]
        with tempfile.TemporaryDirectory() as tmp:
            for args in bad_cases:
                with self.subTest(args=args):
                    proc = _run_verify(args, log_root=Path(tmp) / "logs")
                    self.assertEqual(proc.returncode, 2, f"应以退出码 2 拒绝非法参数 {args}")
                    self.assertFalse((Path(tmp) / "logs").exists(), "参数校验失败不得留下日志目录")

    def test_verify_all_不触发远端也不跑真模型(self) -> None:
        """「除触发 GitHub Actions 之外」的可执行断言:代码里不得出现任何远端触发或真模型入口。"""
        text = VERIFY.read_text(encoding="utf-8")
        code = _code_only(text)
        banned_patterns = (
            r"\bgh\b",
            r"\bgit\b[^\n]*\b(push|tag)\b",
            r"ci_dispatch",
            r"create_tag",
            r"check_release_ready",
            r"run_all\.sh\" live",
            r"ZHUYE_LIVE",
        )
        for pattern in banned_patterns:
            with self.subTest(banned=pattern):
                self.assertIsNone(re.search(pattern, code), f"verify_all.sh 不得包含远端/真模型入口: {pattern}")
        # 同时确认本地入口确实被编排(防「把远端调用删光、本地调用也一并删掉」的空壳通过)。
        for required in (
            "scripts/release_preflight.sh",
            "scripts/build.sh",
            "scripts/docker_ci.sh",
            "tests/run_all.sh",
            "tests/tools/coverage_audit.py",
            "tests/performance.py",
            "tests/soak.py",
            "tests/release.py",
            "tests/runner.py",
            "cargo audit",
        ):
            with self.subTest(required=required):
                _assert_contains(self, code, required, f"verify_all.sh 未编排本地入口: {required}")

    def test_本地链路覆盖_ci_与_release_的可复刻检查项(self) -> None:
        """Twin Guard:workflow 引用的每个本地脚本与守卫单测模块,都必须出现在本地全链路调用的脚本里。

        CI 新增检查而本地链路没跟上时这条直接红;确属远端 / 平台专属的,登记进 _EXCLUDED_FROM_LOCAL
        并在 verify_all.sh 的设计性排除清单里留名。
        """
        local_text = "\n".join(
            path.read_text(encoding="utf-8")
            for path in (
                SCRIPTS_DIR / "verify_all.sh",
                SCRIPTS_DIR / "release_preflight.sh",
                SCRIPTS_DIR / "docker_ci.sh",
                ROOT / "tests" / "functional" / "run_differential.sh",
            )
        )
        tokens: set[str] = set()
        for name in ("ci.yml", "release.yml", "audit.yml"):
            workflow = (WORKFLOWS_DIR / name).read_text(encoding="utf-8")
            body = "\n".join(
                line for line in workflow.splitlines() if not line.lstrip().startswith("#")
            )
            tokens.update(re.findall(r"(?:scripts|tests)/[A-Za-z0-9_./-]+\.(?:py|sh)", body))
            tokens.update(re.findall(r"\btests\.[A-Za-z0-9_]+(?:\.[A-Za-z0-9_]+)*\b", body))
        self.assertGreaterEqual(len(tokens), 12, f"抽取到的 workflow 检查项异常偏少: {sorted(tokens)}")

        verify_text = (SCRIPTS_DIR / "verify_all.sh").read_text(encoding="utf-8")
        for token in sorted(tokens):
            with self.subTest(token=token):
                if token in _EXCLUDED_FROM_LOCAL:
                    _assert_contains(
                        self, verify_text, token, f"例外 {token} 必须在 verify_all.sh 的设计性排除清单里留名"
                    )
                    continue
                _assert_contains(self, local_text, token, f"本地链路缺少 workflow 引用的检查项: {token}")

        audit_workflow = (WORKFLOWS_DIR / "audit.yml").read_text(encoding="utf-8")
        if "cargo audit" in audit_workflow:
            _assert_contains(self, verify_text, "cargo audit", "audit.yml 跑 cargo audit,verify_all.sh 必须覆盖")

    def test_verify_all_阶段失败_非零退出并给出续跑命令(self) -> None:
        """真实失败路径:依赖缺失的阶段必须判 FAIL、非零退出、落盘日志并给出续跑命令。"""
        system_path = _system_path(self)
        with tempfile.TemporaryDirectory() as tmp:
            log_root = Path(tmp) / "logs"
            proc = _run_verify(
                ["--with-audit", "--only", "deps-audit"],
                log_root=log_root,
                env_extra={"PATH": system_path},
            )
            self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
            self.assertIn("FAIL: 未安装 cargo-audit", proc.stdout)
            self.assertIn("[ 8] deps-audit", proc.stdout)
            self.assertIn("FAIL", proc.stdout)
            self.assertIn("(exit=2)", proc.stdout)
            # 未传 --keep-going:首个失败即停,其后的阶段保持 PENDING。
            self.assertIn("[ 9] nightly           PENDING", proc.stdout)
            self.assertIn("失败日志:", proc.stderr)
            self.assertIn("./scripts/verify_all.sh --from deps-audit --with-audit", proc.stderr)
            logs = list(log_root.glob("*/08_deps-audit.log"))
            self.assertEqual(len(logs), 1, "失败阶段应有且只有一份日志")
            self.assertIn("未安装 cargo-audit", logs[0].read_text(encoding="utf-8"))

    def test_verify_all_keep_going_失败后仍跑完再汇总(self) -> None:
        system_path = _system_path(self)
        with tempfile.TemporaryDirectory() as tmp:
            log_root = Path(tmp) / "logs"
            proc = _run_verify(
                ["--keep-going", "--only", "deps-audit,artifacts-verify", "--ci-only"],
                log_root=log_root,
                env_extra={"PATH": system_path},
            )
            self.assertEqual(proc.returncode, 2, proc.stdout + proc.stderr)
            self.assertIn("按 --keep-going 继续执行后续阶段", proc.stderr)
            self.assertIn("工作区洁净度校验通过", proc.stdout)
            self.assertIn("[10] artifacts-verify  PASS", proc.stdout)
            self.assertIn("共 1 个阶段失败: [8] deps-audit", proc.stderr)

    def test_零污染守卫_快照不一致即红_一致即绿(self) -> None:
        """直调 verify_clean_git_delta(同 U10–U12 直调 lib.sh 助手的测法):守卫必须能对污染打出真 FAIL。"""
        red = _run(
            [
                "-c",
                'source "$1"; INITIAL_GIT_STATUS="$2"; verify_clean_git_delta',
                "verify-guard",
                str(VERIFY),
                " M __verify_all_guard_probe__",
            ]
        )
        self.assertNotEqual(red.returncode, 0, "快照与实际不一致时守卫必须失败")
        self.assertIn("预期之外的工作区变更", red.stderr)
        self.assertIn("__verify_all_guard_probe__", red.stdout)

        green = _run(
            [
                "-c",
                'source "$1"; INITIAL_GIT_STATUS="$(git status --porcelain)"; verify_clean_git_delta',
                "verify-guard",
                str(VERIFY),
            ]
        )
        self.assertEqual(green.returncode, 0, green.stderr)
        self.assertIn("工作区洁净度校验通过", green.stdout)

    def test_阶段解析器_支持编号_名称_大小写_并拒绝非法值(self) -> None:
        snippet = 'source "$1"; resolve_stage_index "$2"'
        for raw, expected in (
            ("1", "0"),
            ("5", "4"),
            ("10", "9"),
            ("08", "7"),
            ("host-rust", "1"),
            ("LINUX-X64", "4"),
            ("Artifacts-Verify", "9"),
        ):
            with self.subTest(stage=raw):
                proc = _run(["-c", snippet, "resolver", str(VERIFY), raw])
                self.assertEqual(proc.returncode, 0, proc.stderr)
                self.assertEqual(proc.stdout.strip(), expected)
        for bad in ("0", "11", "nope", ""):
            with self.subTest(stage=bad):
                proc = _run(["-c", snippet, "resolver", str(VERIFY), bad])
                self.assertNotEqual(proc.returncode, 0, f"应拒绝非法阶段 {bad!r}")

    def test_workflow_接入_verify_all_并透传参数(self) -> None:
        workflow = SCRIPTS_DIR / "workflow.sh"
        help_proc = _run([str(workflow), "--help"])
        self.assertEqual(help_proc.returncode, 0, help_proc.stderr)
        self.assertIn("--all", help_proc.stdout)
        self.assertIn("verify_all.sh", workflow.read_text(encoding="utf-8"))

        with tempfile.TemporaryDirectory() as tmp:
            all_dry = _run(
                [str(workflow), "--all", "--dry-run", "--only", "static"],
                env_extra={"ZHUYE_VERIFY_LOG_ROOT": str(Path(tmp) / "logs")},
            )
            self.assertEqual(all_dry.returncode, 0, all_dry.stdout + all_dry.stderr)
            self.assertIn("Dry-run 预览完成", all_dry.stdout)
            self.assertIn("release_preflight.sh --fast", all_dry.stdout)
            self.assertFalse((Path(tmp) / "logs").exists())


if __name__ == "__main__":
    unittest.main()
