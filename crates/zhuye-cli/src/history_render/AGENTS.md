# AGENTS.md — history_render(历史行渲染与 statusline)

> **何时读我**:改历史行渲染(cells / marker / notify)、statusline 渲染与上下文用量显示前,先读本篇。本篇契约域 =
> `history_render.rs`(src 根文件)+ `history_render/` 目录的双形态模块。

## 模块概述

纯渲染中介层:向上被 `adapter` / `events` / `tui` / `views::tasks_pager` 消费,向下复用
`tui_core::history_cell`。原 slash legacy 文本分发通道(`is_legacy_passthrough_slash` /
`dispatch_slash` / `SlashOutcome`)已在单一事实源改造后全部清除,slash 解析与帮助生成统一迁入
[src/slash/](../slash/AGENTS.md)。

## 核心文件导航

| 文件 | 职责 |
|---|---|
| `history_render.rs` | `sanitize_agent_display_text`、`history_item_to_lines`、`fullscreen_item_to_lines`、`render_history_item` 及文本清理单测 |
| `history_render/statusline.rs` | 状态栏 HUD 渲染、`hud_height`、上下文组成结构与调色板回归测试(`identity_line_colors_follow_palette`) |
| `cells.rs` / `marker.rs` / `notify.rs` | 历史行单元 / 标记 / 通知渲染(单文件子模块,非目录) |

## 本地契约 / 同步点

1. **v1.12 上下文组成快照**:`ContextUsage.composition` 由 adapter `ContextComposition` 臂投影落账;`format_composition()` 只供 `tui/slash_exec.rs` 的 `/status` 渲染六类分解,**状态栏 HUD 不渲染**(一行 HUD 放不下);空快照 = 尚无数据,整段省略。改渲染口径先看 T 组 `test_turn.py::test_status_shows_context_composition_after_turn`。
2. **状态栏 Git 分支探测（纯 Rust，零子进程）**：`detect_git_branch` 自当前目录向上遍历祖先
   解析 `.git/HEAD`（普通仓库读 `.git/HEAD`，worktree 读 `.git` 文件的 `gitdir:` 指针），
   不 spawn `git` 子进程；detached HEAD / 非仓库返回 `None`。`.git` 文件与 `HEAD` 均有界读取
   （`read_bounded_small_text`）。回归锚点：`git_branch_tests::detect_git_branch_handles_repo_detached_and_worktree`。

3. **控制序列安全边界(`strip_terminal_controls`)**:向终端输出模型文本前必须经过控制序列清理 —— `sanitize_agent_display_cow` / `sanitize_agent_display_text` 在剥离 `FINAL ANSWER:` 后统一调用 `crate::ansi_escape::strip_terminal_controls(..., true)`,`thinking_cell_lines` 对整段思考文本先行剥离,`markdown_render/writer.rs` 在 Span 出口剥离(不重写流式 `input`,保留字节偏移与合法 `TerminalHyperlink`),`sanitize_user_text` 同源委托;修改须保留单测并过 W 组(W15 / W15b)控制序列注入测试。

## 禁止事项

- 不在本模块重建斜杠命令白名单、字符串解析器或 `dispatch_slash` 分发通道。
- 不在本模块引入对 `crate::tui` 的依赖(保持中介层向下单向)。
- 不在本文档写入易随重构漂移的源码行号。

## 注意事项

- `history_render.rs` 与 `history_render/` 是同一模块的文件 + 目录双形态(声明见根文件头注释),新增子模块落目录、纯历史行适配逻辑留根文件。

## 深入阅读

- [slash 篇](../slash/AGENTS.md)(单一命令注册表与解析器)· [tui 篇](../tui/AGENTS.md)(渲染布局与执行器)
