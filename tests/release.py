#!/usr/bin/env python3
"""TUI 发布产物审查:压缩包结构、版本一致性与本机可执行冒烟。"""

from __future__ import annotations

import hashlib
import json
import os
import platform
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]


def _fail(message: str) -> None:
    print(f"[ERROR] {message}", file=sys.stderr)
    raise SystemExit(1)


def _version() -> str:
    output = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=True,
    ).stdout
    return str(json.loads(output)["packages"][0]["version"])


def _archive_names(artifact: Path) -> list[str]:
    if artifact.suffix == ".gz":
        with tarfile.open(artifact, "r:gz") as archive:
            return archive.getnames()
    with zipfile.ZipFile(artifact) as archive:
        return archive.namelist()


def _extract(artifact: Path, destination: Path) -> None:
    if artifact.suffix == ".gz":
        with tarfile.open(artifact, "r:gz") as archive:
            archive.extractall(destination, filter="data")
    else:
        with zipfile.ZipFile(artifact) as archive:
            archive.extractall(destination)


def _norm_arch(machine: str) -> str:
    m = machine.lower()
    if m in ("x86_64", "amd64", "x64"):
        return "x86_64"
    if m in ("arm64", "aarch64"):
        return "arm64"
    return m


def _host_archive(name: str) -> bool:
    system = platform.system().lower()
    arch = _norm_arch(platform.machine())
    if system == "darwin":
        if "-apple-darwin" not in name:
            return False
        return ("arm64-apple-darwin" in name or "aarch64-apple-darwin" in name) if arch == "arm64" else "x86_64-apple-darwin" in name
    if system == "linux":
        if "-unknown-linux" not in name:
            return False
        return "aarch64-unknown-linux" in name if arch == "arm64" else "x86_64-unknown-linux" in name
    if "-pc-windows" not in name:
        return False
    return "aarch64-pc-windows" in name if arch == "arm64" else "x86_64-pc-windows" in name


def _verify_binary_magic(artifact_name: str, binary: Path) -> str:
    """校验归档内二进制魔数与目标架构一致（尤其用于交叉编译产物冒烟）。"""
    data = binary.read_bytes()[:4096]
    if "x86_64-apple-darwin" in artifact_name:
        if data[:8] != b"\xcf\xfa\xed\xfe\x07\x00\x00\x01":
            _fail(f"Mach-O x86_64 魔数异常: {data[:8]!r}")
        return "ok:x86_64-apple-darwin"
    if "arm64-apple-darwin" in artifact_name or "aarch64-apple-darwin" in artifact_name:
        if data[:8] != b"\xcf\xfa\xed\xfe\x0c\x00\x00\x01":
            _fail(f"Mach-O arm64 魔数异常: {data[:8]!r}")
        return "ok:arm64-apple-darwin"
    if "aarch64-unknown-linux" in artifact_name:
        if len(data) < 20 or data[:4] != b"\x7fELF" or data[4] != 2 or struct.unpack("<H", data[18:20])[0] != 183:
            _fail(f"ELF64 aarch64 魔数异常: {data[:20]!r}")
        return "ok:aarch64-unknown-linux"
    if "x86_64-unknown-linux" in artifact_name:
        if len(data) < 20 or data[:4] != b"\x7fELF" or data[4] != 2 or struct.unpack("<H", data[18:20])[0] != 62:
            _fail(f"ELF64 x86_64 魔数异常: {data[:20]!r}")
        return "ok:x86_64-unknown-linux"
    if "aarch64-pc-windows" in artifact_name:
        if len(data) < 0x40:
            _fail("PE 文件头过短")
        pe_off = struct.unpack("<I", data[0x3C:0x40])[0]
        if len(data) < pe_off + 6 or data[pe_off:pe_off + 4] != b"PE\x00\x00" or struct.unpack("<H", data[pe_off + 4:pe_off + 6])[0] != 0xAA64:
            _fail(f"PE ARM64 魔数异常: offset={pe_off}")
        return "ok:aarch64-pc-windows"
    if "x86_64-pc-windows" in artifact_name:
        if len(data) < 0x40:
            _fail("PE 文件头过短")
        pe_off = struct.unpack("<I", data[0x3C:0x40])[0]
        if len(data) < pe_off + 6 or data[pe_off:pe_off + 4] != b"PE\x00\x00" or struct.unpack("<H", data[pe_off + 4:pe_off + 6])[0] != 0x8664:
            _fail(f"PE x86_64 魔数异常: offset={pe_off}")
        return "ok:x86_64-pc-windows"
    return "skipped:unknown-triple"


def main() -> int:
    artifact = Path(os.environ.get("RUNNER_ARTIFACT") or (sys.argv[1] if len(sys.argv) > 1 else ""))
    if not artifact.is_file():
        print("[ERROR] 缺少发布产物;先 ./scripts/build.sh --dist", file=sys.stderr)
        return 2
    if artifact.suffix not in (".gz", ".zip"):
        _fail(f"不支持的发布产物格式:{artifact.name}")

    size = artifact.stat().st_size
    if size < 1024 * 1024:
        _fail(f"发布产物小于 1MiB:{size} bytes")
    if size > 128 * 1024 * 1024:
        _fail(f"发布产物大于 128MiB:{size} bytes")

    version = _version()
    if f"-{version}-" not in artifact.name:
        _fail(f"发布产物未包含当前版本 {version}:{artifact.name}")
    names = _archive_names(artifact)
    binary_names = [
        name
        for name in names
        if name.rstrip("/").endswith("/zhuye-cli")
        or name.rstrip("/").endswith("/zhuye-cli.exe")
        or name.rstrip("/") in ("zhuye-cli", "zhuye-cli.exe")
    ]
    if len(binary_names) != 1:
        _fail(f"发布产物应恰好包含一个二进制,实际 {len(binary_names)}:{binary_names}")
    if not any(name.endswith("/README.txt") for name in names):
        _fail("发布产物缺少 README.txt")
    if any("/target/" in name or name.endswith(".dSYM") for name in names):
        _fail("发布产物包含 target 或 dSYM 调试残留")

    report: dict[str, object] = {
        "artifact": str(artifact),
        "sha256": hashlib.sha256(artifact.read_bytes()).hexdigest(),
        "size_bytes": size,
        "version": version,
        "entries": names,
        "executable_smoke": "not-host-archive",
    }

    with tempfile.TemporaryDirectory(prefix="zhuye-release-check-") as temp_name:
        destination = Path(temp_name)
        _extract(artifact, destination)
        binary = destination / binary_names[0]
        report["binary_arch_check"] = _verify_binary_magic(artifact.name, binary)
        if _host_archive(artifact.name):
            if platform.system() != "Windows":
                binary.chmod(0o755)
            result = subprocess.run(
                [str(binary), "--version"],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
                timeout=15,
            )
            report["executable_smoke"] = {
                "returncode": result.returncode,
                "stdout": result.stdout.strip(),
                "stderr": result.stderr.strip(),
            }
            if result.returncode != 0 or version not in result.stdout + result.stderr:
                _fail(f"发布二进制 --version 失败或版本不匹配:{result.stdout}{result.stderr}")

            # Windows 分发是 zip 手动解包,install.sh 只覆盖 Unix 安装矩阵。
            if platform.system() != "Windows":
                install_dir = destination / "bin"
                installed = install_dir / binary.name
                install_dir.mkdir()
                installed.write_text("stale-installation\n")
                result = subprocess.run(
                    [
                        str(ROOT / "scripts/install.sh"),
                        "--install-dir",
                        str(install_dir),
                    ],
                    capture_output=True,
                    text=True,
                    encoding="utf-8",
                    errors="replace",
                    timeout=120,
                    env={
                        "PATH": f"{install_dir}{os.pathsep}{os.environ.get('PATH', '')}",
                        "HOME": str(destination / "home"),
                    },
                )
                report["install_upgrade_uninstall"] = {
                    "returncode": result.returncode,
                    "stdout_tail": result.stdout[-1000:],
                    "stderr_tail": result.stderr[-1000:],
                }
                if result.returncode != 0:
                    _fail(f"安装脚本失败:{result.stdout}{result.stderr}")
                if not installed.is_file() or installed.stat().st_size <= len(b"stale-installation\n"):
                    _fail("安装脚本没有用真实二进制覆盖旧安装")
                installed.unlink()
                if installed.exists():
                    _fail("卸载后二进制仍存在")

    result_dir = ROOT / ".test-results"
    result_dir.mkdir(exist_ok=True)
    (result_dir / "tui-release.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    print("PASS", artifact.name, report["sha256"])
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
