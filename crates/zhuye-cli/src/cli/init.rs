//! `zhuye-cli init` —— 在当前工作目录生成 `AGENTS.md` 项目说明模板。

use std::path::{Path, PathBuf};

use anyhow::Context;

/// `zhuye-cli init [--force]`：生成 `AGENTS.md` 并返回文件路径。
pub fn run(force: bool) -> anyhow::Result<(PathBuf, bool)> {
    let cwd = std::env::current_dir().context("无法获取当前目录")?;
    write_agents_md(&cwd, force)
}

/// 在 `dir` 下写入 `AGENTS.md`，返回 `(目标路径, 是否实际写入)`。
pub(crate) fn write_agents_md(dir: &Path, force: bool) -> anyhow::Result<(PathBuf, bool)> {
    let target = dir.join("AGENTS.md");
    if target.exists() && !force {
        return Ok((target, false));
    }
    let project_name = dir.file_name().map_or_else(
        || "this project".into(),
        |n| n.to_string_lossy().to_string(),
    );
    let body = render_template(&project_name, detect_stack(dir));
    std::fs::write(&target, body).with_context(|| format!("write {}", target.display()))?;
    Ok((target, true))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stack {
    Rust,
    Node,
    Python,
    Go,
    Generic,
}

fn detect_stack(dir: &Path) -> Stack {
    if dir.join("Cargo.toml").exists() {
        Stack::Rust
    } else if dir.join("package.json").exists() {
        Stack::Node
    } else if dir.join("pyproject.toml").exists() || dir.join("setup.py").exists() {
        Stack::Python
    } else if dir.join("go.mod").exists() {
        Stack::Go
    } else {
        Stack::Generic
    }
}

fn render_template(project_name: &str, stack: Stack) -> String {
    let commands = match stack {
        Stack::Rust => {
            "\
# 构建 / 检查
cargo build
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace"
        }
        Stack::Node => {
            "\
# 构建 / 检查
npm install
npm run build
npm test
npm run lint"
        }
        Stack::Python => {
            "\
# 构建 / 检查
pip install -e .[dev]
pytest
ruff check ."
        }
        Stack::Go => {
            "\
# 构建 / 检查
go build ./...
go test ./...
go vet ./..."
        }
        Stack::Generic => {
            "\
# 构建 / 检查
# TODO: 补充本项目的构建、测试、lint 命令"
        }
    };
    format!(
        r#"# AGENTS.md — {project_name}

本文件是 AI agent（以及新加入的人类协作者）的项目上下文锚点。
由 `zhuye-cli init` 生成，请按项目实际情况修改；agent 每次会话启动时
自动读取本文件。

## 项目概览

TODO: 一句话说明本仓库是什么、解决什么问题。

## 常用命令

```bash
{commands}
```

## 代码约定

TODO: 补充本项目的硬性约定（命名、错误处理风格、注释语言等）。
示例：
- 注释与 commit message 统一使用中文
- 错误处理：库 crate 用 `thiserror`，应用层用 `anyhow`

## 目录结构

TODO: 列出关键目录及职责，例如：
- `src/` — 源码
- `tests/` — 集成测试

## 注意事项

TODO: agent 容易踩的坑（需要的外部服务、平台差异、不可动的生成文件等）。
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_then_skips_existing() {
        let tmp = tempfile::tempdir().unwrap();
        let (p, written) = write_agents_md(tmp.path(), false).unwrap();
        assert!(written);
        assert!(p.exists());
        std::fs::write(&p, "user content").unwrap();
        let (_, skipped) = write_agents_md(tmp.path(), false).unwrap();
        assert!(!skipped);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "user content");
        let (_, overwritten) = write_agents_md(tmp.path(), true).unwrap();
        assert!(overwritten);
        assert!(std::fs::read_to_string(&p).unwrap().contains("AGENTS.md"));
    }

    #[test]
    fn detects_stack_by_marker_files() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(detect_stack(tmp.path()), Stack::Generic);
        std::fs::write(tmp.path().join("go.mod"), "module x").unwrap();
        assert_eq!(detect_stack(tmp.path()), Stack::Go);
        std::fs::write(tmp.path().join("package.json"), "{}").unwrap();
        assert_eq!(detect_stack(tmp.path()), Stack::Node);
        std::fs::write(tmp.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(detect_stack(tmp.path()), Stack::Rust);
    }
}
