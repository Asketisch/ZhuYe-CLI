#!/usr/bin/env python3
"""覆盖自审工具 —— 唯一事实源 `--dump-slash-registry` × `test_slash.py::MATRIX` 的双向核对。

不再使用易漂移的 Rust 源码正则解析，而是直接调用已编译 `zhuye-cli --dump-slash-registry`
输出的权威 JSON 注册表与 picker 清单，再通过 Python AST 提取 `test_slash.py::MATRIX` 进行：
1. 双向差集核对（`declared - tested` 与 `tested - declared`）；
2. 重名/别名冲突核对（registry 内名称与别名唯一）；
3. 语义类别一致性核对（`effectively_available` + `status` 与 MATRIX `kind` 在当前 OS 对齐）；
4. 11 个 picker 模块与 `PICKER_MANIFEST` 标题有效性核对。

用法:
    python3 tests/tools/coverage_audit.py            # 人读报告
    python3 tests/tools/coverage_audit.py --json     # 机器读 JSON
    python3 tests/tools/coverage_audit.py --strict   # 存在任何缺口或不一致时退出码 1
"""

from __future__ import annotations

import ast
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

# Windows 控制台/管道默认 cp1252,中文与 ✅/❌ 等符号无法编码,打印阶段即抛
# UnicodeEncodeError(2026-12 CI functional-suite (windows) 实测)。统一强制
# UTF-8 输出;非 TextIOWrapper(如已被子进程捕获替换)无 reconfigure 则跳过。
for _stream in (sys.stdout, sys.stderr):
    if hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8")

ROOT = Path(__file__).resolve().parents[2]
SLASH_TEST = ROOT / "tests" / "functional" / "test_slash.py"
PICKER_DIR = ROOT / "crates" / "zhuye-cli" / "src" / "picker"


def resolve_binary() -> Path:
    """定位用于导出权威注册表 JSON 的 zhuye-cli 二进制。"""
    exe_name = "zhuye-cli.exe" if sys.platform == "win32" else "zhuye-cli"
    env_bin = os.environ.get("ZHUYE_CLI_BIN")
    if env_bin:
        p = Path(env_bin)
        if not p.is_file():
            raise FileNotFoundError(f"ZHUYE_CLI_BIN 指向的文件不存在: {p}")
        return p

    candidates: list[Path] = []
    target_dir = os.environ.get("CARGO_TARGET_DIR")
    if target_dir:
        candidates.append(Path(target_dir) / "release" / exe_name)
    candidates.append(ROOT / "target" / "release" / exe_name)
    for c in candidates:
        if c.is_file():
            return c
    raise FileNotFoundError(
        "未找到 release 二进制（"
        + ", ".join(str(c) for c in candidates)
        + "）。请先运行 `cargo build --release -p zhuye-cli --locked` 或设置 ZHUYE_CLI_BIN。"
    )


def load_registry_dump(bin_path: Path) -> dict[str, Any]:
    """执行 `zhuye-cli --dump-slash-registry` 并解析 JSON。"""
    proc = subprocess.run(
        [str(bin_path), "--dump-slash-registry"],
        capture_output=True,
        text=True,
        check=True,
        timeout=30,
    )
    data = json.loads(proc.stdout)
    if not isinstance(data, dict) or "commands" not in data or "pickers" not in data:
        raise ValueError(f"--dump-slash-registry 输出格式异常: keys={list(data) if isinstance(data, dict) else type(data)}")
    return data


def _eval_matrix_ast(node: ast.AST) -> Any:
    """安全求值 `MATRIX` AST 节点（仅允许字面量、容器与 `sys.platform` 条件表达）。"""
    if isinstance(node, ast.Constant):
        return node.value
    if isinstance(node, ast.List):
        return [_eval_matrix_ast(elt) for elt in node.elts]
    if isinstance(node, ast.Tuple):
        return tuple(_eval_matrix_ast(elt) for elt in node.elts)
    if isinstance(node, ast.Attribute):
        if isinstance(node.value, ast.Name) and node.value.id == "sys" and node.attr == "platform":
            return sys.platform
        raise ValueError(f"不支持的属性访问: {ast.dump(node)}")
    if isinstance(node, ast.IfExp):
        return _eval_matrix_ast(node.body) if _eval_matrix_ast(node.test) else _eval_matrix_ast(node.orelse)
    if isinstance(node, ast.Compare) and len(node.ops) == 1 and len(node.comparators) == 1:
        left = _eval_matrix_ast(node.left)
        right = _eval_matrix_ast(node.comparators[0])
        op = node.ops[0]
        if isinstance(op, ast.Eq):
            return left == right
        if isinstance(op, ast.NotEq):
            return left != right
        if isinstance(op, ast.In):
            return left in right
        if isinstance(op, ast.NotIn):
            return left not in right
    raise ValueError(f"MATRIX 包含不支持的动态表达式: {ast.dump(node)}")


def load_test_matrix(path: Path = SLASH_TEST) -> list[tuple[str, str, str, str]]:
    """从 `tests/functional/test_slash.py` AST 提取 `MATRIX` 列表。"""
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    target_node: ast.AST | None = None
    for stmt in tree.body:
        if isinstance(stmt, ast.AnnAssign) and isinstance(stmt.target, ast.Name) and stmt.target.id == "MATRIX":
            target_node = stmt.value
            break
        if isinstance(stmt, ast.Assign) and any(
            isinstance(t, ast.Name) and t.id == "MATRIX" for t in stmt.targets
        ):
            target_node = stmt.value
            break
    if target_node is None:
        raise ValueError(f"未在 {path} 找到顶层 MATRIX 定义")

    rows = _eval_matrix_ast(target_node)
    result: list[tuple[str, str, str, str]] = []
    for row in rows:
        if not (isinstance(row, tuple) and len(row) == 4 and all(isinstance(x, str) for x in row)):
            raise ValueError(f"MATRIX 行格式异常，期望 4 元字符元组: {row!r}")
        result.append(row)
    return result


def expected_matrix_kind(spec: dict[str, Any]) -> str:
    """将注册表条目的运行态语义映射到 `test_slash.py::MATRIX` 的 `kind` 字段。"""
    if not spec["effectively_available"]:
        return "unrecognized"
    status = spec["status"]
    if status == "unimplemented":
        return "placeholder"
    return status  # "wired" | "panel" | "exit"


def discover_picker_modules(picker_dir: Path = PICKER_DIR) -> list[str]:
    """列出磁盘 `src/picker/*.rs`（排除 `mod.rs`）的模块名。"""
    return sorted(p.stem for p in picker_dir.glob("*.rs") if p.stem != "mod")


def _title_has_syntax_garbage(title: str) -> bool:
    if not title or not title.strip():
        return True
    return any(tok in title for tok in ("format!", ".to_string(", "Line::", "Span::", "\n"))


def audit() -> dict[str, Any]:
    """执行完整覆盖自审并返回结构化报告。"""
    bin_path = resolve_binary()
    dump = load_registry_dump(bin_path)
    commands: list[dict[str, Any]] = dump["commands"]
    pickers: list[dict[str, str]] = dump["pickers"]
    matrix = load_test_matrix()

    declared_map: dict[str, dict[str, Any]] = {}
    duplicate_declared_literals: list[str] = []
    for spec in commands:
        for literal in [spec["name"], *spec.get("aliases", [])]:
            if literal in declared_map:
                duplicate_declared_literals.append(literal)
            declared_map[literal] = spec

    tested_names = {cmd for cmd, _args, _kind, _expect in matrix}
    declared_names = set(declared_map.keys())

    missing_from_matrix = sorted(declared_names - tested_names)
    extra_in_matrix = sorted(tested_names - declared_names)

    category_mismatches: list[dict[str, Any]] = []
    for cmd, args, kind, _expect in matrix:
        spec = declared_map.get(cmd)
        if spec is None:
            continue
        exp = expected_matrix_kind(spec)
        if kind != exp:
            category_mismatches.append(
                {
                    "command": cmd,
                    "args": args,
                    "matrix_kind": kind,
                    "expected_kind": exp,
                    "status": spec["status"],
                    "visibility": spec["visibility"],
                    "effectively_available": spec["effectively_available"],
                }
            )

    disk_pickers = discover_picker_modules()
    manifest_modules = sorted(p["module"] for p in pickers)
    missing_picker_manifest = sorted(set(disk_pickers) - set(manifest_modules))
    extra_picker_manifest = sorted(set(manifest_modules) - set(disk_pickers))
    invalid_picker_titles = [
        p for p in pickers if _title_has_syntax_garbage(p.get("title", ""))
    ]

    status_summary: dict[str, int] = {}
    for spec in commands:
        key = expected_matrix_kind(spec)
        status_summary[key] = status_summary.get(key, 0) + 1

    has_gaps = any(
        [
            duplicate_declared_literals,
            missing_from_matrix,
            extra_in_matrix,
            category_mismatches,
            missing_picker_manifest,
            extra_picker_manifest,
            invalid_picker_titles,
        ]
    )

    return {
        "binary": str(bin_path),
        "commands_count": len(commands),
        "in_tui_core_enum_count": sum(1 for c in commands if c.get("in_tui_core_enum")),
        "declared_literals_count": len(declared_names),
        "matrix_entries_count": len(matrix),
        "matrix_commands_count": len(tested_names),
        "duplicate_declared_literals": duplicate_declared_literals,
        "missing_from_matrix": missing_from_matrix,
        "extra_in_matrix": extra_in_matrix,
        "category_mismatches": category_mismatches,
        "pickers": pickers,
        "disk_picker_modules": disk_pickers,
        "missing_picker_manifest": missing_picker_manifest,
        "extra_picker_manifest": extra_picker_manifest,
        "invalid_picker_titles": invalid_picker_titles,
        "status_summary": status_summary,
        "has_gaps": has_gaps,
    }


def main(argv: list[str] | None = None) -> int:
    args = argv if argv is not None else sys.argv[1:]
    strict = "--strict" in args
    as_json = "--json" in args
    report = audit()

    if as_json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        print("=== ZhuYe-CLI 覆盖自审报告（权威 JSON 注册表 × MATRIX AST）===")
        print(f"二进制: {report['binary']}")
        print(
            f"唯一命令: {report['commands_count']} "
            f"(tui_core 枚举投影: {report['in_tui_core_enum_count']} / "
            f"全名+别名: {report['declared_literals_count']})"
        )
        print(f"运行态分类分布: {report['status_summary']}")
        print(
            f"测试矩阵: {report['matrix_entries_count']} 条用例 / "
            f"{report['matrix_commands_count']} 个唯一命令字面量"
        )
        print(f"Picker 清单: {len(report['pickers'])} 个（磁盘 {len(report['disk_picker_modules'])} 个）")

        if report["duplicate_declared_literals"]:
            print(f"❌ 注册表存在重复名称/别名: {report['duplicate_declared_literals']}")
        if report["missing_from_matrix"]:
            print(f"❌ 声明存在但 MATRIX 缺失: {report['missing_from_matrix']}")
        if report["extra_in_matrix"]:
            print(f"❌ MATRIX 存在但注册表未声明（残留/拼写错）: {report['extra_in_matrix']}")
        if report["category_mismatches"]:
            print(f"❌ MATRIX 结局类别与注册表语义不一致 ({len(report['category_mismatches'])} 项):")
            for m in report["category_mismatches"]:
                print(f"   - /{m['command']}: matrix={m['matrix_kind']!r} vs registry={m['expected_kind']!r}")
        if report["missing_picker_manifest"] or report["extra_picker_manifest"] or report["invalid_picker_titles"]:
            print(
                f"❌ Picker 清单不一致: missing={report['missing_picker_manifest']}, "
                f"extra={report['extra_picker_manifest']}, invalid={report['invalid_picker_titles']}"
            )
        if not report["has_gaps"]:
            print("✅ 零差集、零类别偏差、Picker 清单完整有效")

    return 1 if (strict and report["has_gaps"]) else 0


if __name__ == "__main__":
    raise SystemExit(main())
