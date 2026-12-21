#!/usr/bin/env python3
"""校验外层根 Cargo.toml 与 zhuye-agent/Cargo.toml 的 workspace 镜像一致性。

由于 Cargo 不支持嵌套 workspace，核心 crate 的 `workspace = true` 继承会解析到
本仓库根 `Cargo.toml` 的 `[workspace.dependencies]` 与 `[workspace.lints]`。
本脚本用于防止升级 submodule 或修改根清单后出现版本漂移或漏项。
"""

from __future__ import annotations

import pathlib
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
ROOT_CARGO = ROOT / "Cargo.toml"
UPSTREAM_CARGO = ROOT / "zhuye-agent" / "Cargo.toml"

# 子模块独有且不在本仓库依赖图内的豁免项（如 Python 绑定）
UPSTREAM_EXEMPT = {"pyo3"}
# 本仓库 TUI 专属外部依赖（子模块不需要）
ROOT_ONLY_DEPS = {"ratatui", "crossterm", "color-eyre"}


# 临时安全补丁豁免：上游 zhuye-agent（含最新 v0.1.29）仍精确锁死 =36.0.24，
# 而 36.0.24 命中 RUSTSEC-2026-0691 / RUSTSEC-2026-0693（修复版 36.0.25）。
# 仅放行「上游版本 == expected_upstream 且根清单版本 == expected_root，且除 version 外
# 所有字段（features / default-features 等）完全一致」这一精确组合；
# 上游一旦同步至 >=36.0.25 或任意字段出现额外漂移，立即提示移除或判失败。
TEMPORARY_SECURITY_OVERRIDES: dict[str, tuple[str, str]] = {
    "wasmtime": ("=36.0.24", "=36.0.25"),
    "wasmtime-wasi": ("=36.0.24", "=36.0.25"),
}


def normalize_dep(spec: object) -> object:
    """规范化依赖声明以便对比版本、features 与 default-features。"""
    if isinstance(spec, str):
        return {"version": spec}
    if isinstance(spec, dict):
        return {k: v for k, v in spec.items() if k != "path"}
    return spec


def _matches_temporary_security_override(
    name: str, r_spec: object, u_spec: object
) -> bool:
    """校验依赖差异是否严格落在临时安全补丁豁免范围内。"""
    pair = TEMPORARY_SECURITY_OVERRIDES.get(name)
    if pair is None:
        return False
    expected_upstream, expected_root = pair
    r_norm = normalize_dep(r_spec)
    u_norm = normalize_dep(u_spec)
    if not isinstance(r_norm, dict) or not isinstance(u_norm, dict):
        return False
    if u_norm.get("version") != expected_upstream or r_norm.get("version") != expected_root:
        return False
    r_rest = {k: v for k, v in r_norm.items() if k != "version"}
    u_rest = {k: v for k, v in u_norm.items() if k != "version"}
    return r_rest == u_rest


def main() -> int:
    if not UPSTREAM_CARGO.exists():
        print(
            f"❌ 未找到 {UPSTREAM_CARGO}，请先执行 git submodule update --init --recursive",
            file=sys.stderr,
        )
        return 2

    root_data = tomllib.loads(ROOT_CARGO.read_text(encoding="utf-8"))
    upstream_data = tomllib.loads(UPSTREAM_CARGO.read_text(encoding="utf-8"))

    errors: list[str] = []

    # 1. 校验 [workspace.lints]
    root_lints = root_data.get("workspace", {}).get("lints", {})
    upstream_lints = upstream_data.get("workspace", {}).get("lints", {})
    if root_lints != upstream_lints:
        errors.append(
            "[workspace.lints] 与 zhuye-agent/Cargo.toml 不一致，请同步对齐"
        )

    # 2. 校验 [workspace.dependencies]
    root_deps: dict[str, object] = root_data.get("workspace", {}).get("dependencies", {})
    upstream_deps: dict[str, object] = upstream_data.get("workspace", {}).get(
        "dependencies", {}
    )
    upstream_members: set[str] = set(
        upstream_data.get("workspace", {}).get("members", [])
    )

    for name, u_spec in sorted(upstream_deps.items()):
        if name in UPSTREAM_EXEMPT:
            continue
        if name not in root_deps:
            errors.append(f"根 Cargo.toml 缺少上游声明的依赖镜像: {name} = {u_spec!r}")
            continue

        r_spec = root_deps[name]
        if isinstance(u_spec, dict) and "path" in u_spec:
            expected_path = f"zhuye-agent/{u_spec['path']}"
            if not isinstance(r_spec, dict) or r_spec.get("path") != expected_path:
                errors.append(
                    f"路径依赖镜像不一致 ({name}): root={r_spec!r}, expected path={expected_path!r}"
                )
        elif normalize_dep(r_spec) != normalize_dep(u_spec):
            if _matches_temporary_security_override(name, r_spec, u_spec):
                print(
                    f"⚠️ 临时安全补丁豁免生效 ({name}): "
                    f"root={r_spec!r}, upstream={u_spec!r}"
                    "（待 zhuye-agent 同步后移除 TEMPORARY_SECURITY_OVERRIDES）"
                )
                continue
            errors.append(
                f"外部依赖版本/特性漂移 ({name}): root={r_spec!r}, upstream={u_spec!r}"
            )
        elif name in TEMPORARY_SECURITY_OVERRIDES:
            print(
                f"⚠️ 上游已同步 ({name})，请清理 check_workspace_mirror.py 中的 "
                "TEMPORARY_SECURITY_OVERRIDES 对应条目"
            )

    for name, r_spec in sorted(root_deps.items()):
        if name in upstream_deps or name in ROOT_ONLY_DEPS:
            continue
        # 允许保留 `zhuye-*` 别名条目指向 zhuye-agent 的 workspace.members（如 zhuye-core → core / zhuye-kms → kms）
        if isinstance(r_spec, dict) and "path" in r_spec:
            raw_path = str(r_spec["path"])
            if (
                raw_path.startswith("zhuye-agent/")
                and raw_path[len("zhuye-agent/") :] in upstream_members
            ):
                member_cargo = ROOT / raw_path / "Cargo.toml"
                if not member_cargo.exists():
                    errors.append(f"别名依赖路径不存在 ({name}): {raw_path}")
                    continue
                member_pkg = (
                    tomllib.loads(member_cargo.read_text(encoding="utf-8"))
                    .get("package", {})
                    .get("name")
                )
                declared_pkg = r_spec.get("package")
                if declared_pkg != member_pkg:
                    errors.append(
                        f"别名依赖 package 字段不一致 ({name}): root={declared_pkg!r}, member={member_pkg!r}"
                    )
                if member_pkg in root_deps:
                    bare_spec = root_deps[member_pkg]
                    if not isinstance(bare_spec, dict) or bare_spec.get("path") != raw_path:
                        errors.append(
                            f"别名与裸名路径不一致 ({name} vs {member_pkg}): alias={raw_path!r}, bare={bare_spec!r}"
                        )
                    elif bare_spec.get("features") != r_spec.get("features"):
                        errors.append(
                            f"别名与裸名 features 不一致 ({name} vs {member_pkg}): alias={r_spec.get('features')!r}, bare={bare_spec.get('features')!r}"
                        )
                continue
        errors.append(
            f"根 Cargo.toml 存在未纳入白名单的额外依赖声明: {name} = {r_spec!r}"
        )

    if errors:
        print("❌ workspace 镜像一致性检查失败:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print(
        f"✅ workspace 镜像校验通过（同步上游 {len(upstream_deps) - len(UPSTREAM_EXEMPT)} 项 + lints 规则）"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
