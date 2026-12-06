"""覆盖自审门禁（纳入默认 functional 门禁套件）。

`tests/tools/coverage_audit.py` 直接调用已编译二进制的 `--dump-slash-registry`
权威 JSON 并通过 AST 解析 `test_slash.py::MATRIX`，把「有人改/加/删命令却忘了
同步矩阵或类别」变成一条自动失败的测试。
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

TOOLS_DIR = Path(__file__).resolve().parents[1] / "tools"
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from coverage_audit import audit  # noqa: E402


@pytest.fixture(scope="module")
def report() -> dict:
    return audit()


def test_no_uncovered_slash_commands(report: dict) -> None:
    """所有注册表声明的 slash 命令与别名必须在 test_slash MATRIX 有用例，且无名称冲突。"""
    assert report["duplicate_declared_literals"] == [], (
        f"注册表存在重名或别名冲突: {report['duplicate_declared_literals']}"
    )
    missing = report["missing_from_matrix"]
    assert missing == [], (
        f"以下 slash 命令/别名已在注册表声明但 tests/functional/test_slash.py::MATRIX 未覆盖: "
        f"{missing}。请为它们补充 MATRIX 行为断言。"
    )


def test_matrix_covers_every_declared_command_bidirectionally(report: dict) -> None:
    """双向核对 + 语义一致性：MATRIX 无残留死命令，且每条 kind 与当前 OS 注册表语义一致。"""
    extra = report["extra_in_matrix"]
    assert extra == [], (
        f"MATRIX 存在注册表未声明的残留或拼写错误命令: {extra}"
    )
    mismatches = report["category_mismatches"]
    assert mismatches == [], (
        f"MATRIX 的结局类别(kind)与权威注册表语义不一致: {mismatches}"
    )


def test_audit_parses_all_pickers(report: dict) -> None:
    """PICKER_MANIFEST 与磁盘 src/picker/*.rs 1:1 匹配且标题不含源码语法残渣。"""
    assert len(report["pickers"]) == 11, (
        f"picker manifest 数量异常: {len(report['pickers'])}, 期望 11"
    )
    assert report["missing_picker_manifest"] == [], (
        f"以下 picker 文件未纳入 PICKER_MANIFEST: {report['missing_picker_manifest']}"
    )
    assert report["extra_picker_manifest"] == [], (
        f"PICKER_MANIFEST 包含不存在的模块: {report['extra_picker_manifest']}"
    )
    assert report["invalid_picker_titles"] == [], (
        f"存在无效或包含源码残渣的 picker 标题: {report['invalid_picker_titles']}"
    )


def test_registry_command_counts_are_stable(report: dict) -> None:
    """防回归：唯一命令数与 tui_core 枚举投影规模不可意外坍塌。"""
    assert report["in_tui_core_enum_count"] >= 60, (
        f"tui_core 枚举投影数量过少({report['in_tui_core_enum_count']})"
    )
    assert report["commands_count"] >= 75, (
        f"注册表唯一命令数量过少({report['commands_count']})"
    )
    assert report["declared_literals_count"] >= 87, (
        f"注册表名称+别名总量过少({report['declared_literals_count']})"
    )
