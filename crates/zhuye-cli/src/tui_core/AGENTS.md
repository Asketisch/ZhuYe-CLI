# AGENTS.md — tui_core/(自包含呈现原语)

> **何时读我**:改任何呈现原语 —— 换行 / composer / 终端后端 / 历史单元 / markdown
> 渲染 / 快照,或触碰 vendored 上游移植代码 —— 之前,先读本篇。

## 模块概述

本目录约 12.5 万行、占 src 约 72.5%,是本仓库自包含的呈现原语集合:大量代码
**vendored 自上游 TUI**(ChatWidget / bottom_pane / history_cell 等),行为以
本仓库代码为准,第三方来源与许可证见 [NOTICE](../../../../NOTICE)。
真实依赖边界:**不引用 `crate::tui`**,但单向依赖 `crate::slash` 权威注册表、四个桩层(契约见
[crate 篇](../../AGENTS.md) §桩层)与 `ComposerInput` 提示通道。

## 二级目录速览

| 目录 | 职责一句话 |
|---|---|
| `bottom_pane/`(约 5.4 万行) | composer 输入区(textarea / slash 输入 / vim / 附件)与各类 footer |
| `chatwidget/`(约 2.4 万行) | 上游 ChatWidget 全量移植,含 embed 模式 slash 分发(`slash_dispatch.rs`) |
| `history_cell/` | 上游历史单元与 markdown 渲染缓存 |
| `markdown_render/` / `diff_render/` | markdown 渲染器 / diff 视图(各自带快照) |
| `streaming/` | 流式管线(StreamState / controller / chunking / commit_tick),队列顺序不变量 |
| `keymap.rs` + `keymap_setup/` | 键位表与配置向导 |
| `pager_overlay/` / `onboarding/` / `pets/` / `inline_visualization/` | 浮层分页 / 首跑引导 / 宠物 / 内联可视化 |
| `ide_context/` | IDE 桥接(Windows named pipe / Unix socket,unsafe 集中区) |
| 根文件(`slash_command.rs` / `custom_terminal.rs` / `insert_history.rs` / `live_wrap.rs` / `test_backend.rs` 等) | 见下表 |

## 核心文件导航

| 文件 | 职责 |
|---|---|
| `slash_command.rs` | `SlashCommand` 枚举(60 个变体,与 `crate::slash::SlashCommandId` 双向映射) |
| `custom_terminal.rs` | 自定义终端后端,文件头声明衍生自 `ratatui::Terminal`(MIT) |
| `insert_history.rs` | 定稿行以转义序列写进原生 scrollback(`HistoryLineWrapPolicy`) |
| `live_wrap.rs` + `wrapping/` + `width.rs` | CJK / emoji 宽度感知换行与宽度护栏 |
| `bottom_pane/chat_composer.rs` | composer 主体,含 `slash_input` / vim / 附件子模块与 `CommandItem::Registry` |
| `public_widgets/composer_input.rs` | `ComposerAction` / `take_notices`:供 crate 外(`tui` / `events`)复用的最小 composer 接口 |
| `test_backend.rs` | 测试后端,仅 `#[cfg(test)]` |

## 本地契约 / 同步点

1. **命令顺序、注册表映射与弹窗过滤**:`SlashCommand` 顺序即弹窗展示顺序(禁止按字母排序),
   同时扩展命令由 `crate::slash::SLASH_REGISTRY` 的 `popup_visible` 项(`CommandItem::Registry`)自动附加到弹窗,
   弹窗过滤仅纳入 `effectively_available` 且可展示的条目(Linux 下 `/app` 不可用且不再劫持回车)。
   `supports_inline_args` 收录 `Compact` 与 `Stop`,分别允许 `/compact <focus>` 与 `/stop <task_id>` 携带内联参数;
   `Model` 在弹窗补全维度有意保持 `supports_inline_args == false` 以保留 `Tab` 覆写契约。
   新增/改名命令走 `crate::slash` 并跑 `make coverage-audit`。
   **未知 slash 拒绝提示(D2)**:`chat_composer` 通过 `insert_history` 事件队列发出的
   `Unrecognized command` 提示由 `ComposerInput::take_notices()` 提取并由 `tui/key_router.rs`
   与 `tui/mod.rs` 注入主历史 Notice。
2. **embed 通道隔离(Q4)**:`chatwidget/slash_dispatch.rs` 是独立内嵌分发(`SlashCommandDispatchSource`),
   对主 TUI 新路径(`InputResult::RegistryCommand` 与 `SlashCommandItem::Registry`)采取隔离兜底(无操作/回退普通提交),
   保持其原有内嵌行为与单测独立稳定。
3. **原 `tui-upstream-tests` 门控测试面已清理**:`bottom_pane/textarea`、`notifications`、
   `markdown`、`motion` 等活跃原语单测已并入默认 `cargo test`,其余针对死桩/缺失快照的
   不可达上游测试连同 `tui-upstream-tests` feature 一并裁撤(不再维护死门控面)。
4. **fork unstable features 消费面**:`custom_terminal.rs` / `insert_history.rs`
   深度使用 scrolling-regions / unstable-backend-writer / rendered-line-info /
   WidgetRef —— 换官方版 ratatui/crossterm 直接编译失败,rev 锁定见 crate 篇。
5. **CJK / URL 换行不变量**:`live_wrap` 的 RowBuilder、`wrapping/mixed_url`
   (CJK 窄行不死循环)、`diff_render/wrap`(CJK / 制表符死循环防御)、`width.rs`
   护栏 —— 改换行逻辑必须跑 V 组(宽字符 / 折行)与对应 Rust 单测。
6. **快照资产**:insta 快照全部在本目录树内(各模块 `snapshots/` 子目录,共 145 个
   活跃 `.snap`,已清理 `git_action_directives` 遗留快照)。**`bottom_pane/snapshots/` 与子模块自己的 `snapshots/` 存在同名双副本**,
   是 `INSTA_WORKSPACE_ROOT` 路径迁移的残留 —— 不要手工单删一侧,先跑快照确认
   insta 实际读写的落点再清理。
7. **unsafe 集中区**:`clipboard_copy.rs`(macOS pasteboard)、`pets/image_protocol.rs`
   (env)、`ide_context/`(Win32 named pipe 约 20 处 / Unix socket `SO_PEERCRED`)——
   `ide_context` 新增 import 必须同步 `crates/zhuye-cli/Cargo.toml` 的
   `windows-sys` feature 面(注释明说「一一对应」)。
8. `history_cell/markdown_render_cache.rs` 对中毒锁 `unwrap_or_else(PoisonError::into_inner)`
   恢复 —— 改缓存结构时保持该恢复语义。
9. **平铺根文件 = 移植形态,不按功能重组**:本目录根的平铺 `.rs` 与
   子目录是一次性移植的既有形态(上游即本仓库前代 ZhuYe-CLI,已更名
   ZhuYe,无外部上游需 diff;insta 快照按模块路径命名、审计改由
   `src/slash` 权威 JSON 导出承担)。
   文件扇出 / 目录扇出信号经评估**接受为移植形态产物**:唯一可成簇的前缀族
   (`terminal_*` 5 个)不足以把扇出降到阈值以下,局部搬移需在 vendored 引用面
   加垫片并重挂快照,扰动不抵收益。新增文件跟随既有落点:上游镜像文件落根,
   本仓自有原语入既有子目录;`chatwidget/`、`bottom_pane/` 的内部扇出同判。

10. **同步帧序位(deferred-flush)**:`custom_terminal.rs` 的 `set_deferred_flush` 打开后,
    `insert_history.rs` 跳过帧中 `flush`(由同步帧尾统一单次刷盘),且命中延迟模式时复用
    `last_known_screen_size` 免去帧内重复 `ioctl`。改历史插入 / 帧尾刷盘顺序时保持该序位不变量
    (延迟模式外仍须立即 flush 保证滚动区操作先生效);光标样式 / 可见性缓存经 `reset_cursor_cache` 失效。

## 禁止事项

- 不改回 crates.io 官方版 ratatui / crossterm;不删除 unstable feature 声明。
- 不让本目录新增 `use crate::tui` / 对 adapter 的非测试引用(现有 adapter 引用仅
  1 处测试)。
- 不手工删除双副本快照的一侧(见契约 6)。
- 不按功能重组本目录根平铺文件或既有子目录(移植形态,见契约 9);模块目录
  增删须同步本篇速览表。

## 深入阅读

- [crate 篇](../../AGENTS.md)(桩层 / fork / feature 面)· [NOTICE](../../../../NOTICE)(上游来源)
- [tests/AGENTS.md](../../../../tests/AGENTS.md)(V 组 / 快照如何被套件消费)
