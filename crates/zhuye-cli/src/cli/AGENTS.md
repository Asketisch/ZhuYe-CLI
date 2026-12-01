# AGENTS.md — cli/(headless 子命令)

> **何时读我**:改 headless 子命令(session / traces / discussion / security /
> workspace / preference)或 `src/bin/main.rs` 的 clap 路由之前,先读本篇。

## 模块概述

headless 子命令实现:执行完即退出,不进 TUI。**只走 submodule 公开 API**
(zhuye-rollout / zhuye-telemetry / zhuye-stream / zhuye-protocol / zhuye-fs /
zhuye-discussion / zhuye-integration / zhuye-memory / zhuye-config),不依赖 `tui_core`(渲染层与
headless 无关)。`src/bin/main.rs` 是 thin binary:clap 路由,无子命令 → TUI,
子命令 → 本模块。

## 核心文件导航

| 文件 | 职责 |
|---|---|
| `cli/mod.rs` | 子命令模块声明与公共约定(参照 headless 侧实现) |
| `cli/session.rs`(约 1.1K 行) | `session` 子命令:ls / show / rm / fork / rename / export / stats / search(消费 zhuye-rollout 索引与统计) |
| `cli/traces.rs` | `traces` 子命令:ls / show / spans(zhuye-telemetry 读取) |
| `cli/discussion.rs` | `discussion run`:转发 `zhuye_discussion::cli::run` |
| `cli/security.rs` | `security audit`:转发 `zhuye_integration::security_scan` |
| `cli/workspace.rs` | `workspace clone`:git clone 辅助 |
| `cli/preference.rs` | `preference` 子命令:ls / accept / reject / forget(zhuye-memory PreferenceStore,F19 审批门用户侧) |
| `src/bin/main.rs` | clap 路由与各入口的 runtime 选择 |

## 本地契约 / 同步点

1. **聚合逻辑复用引擎侧,不在本仓库复刻**:会话统计走 `zhuye_rollout` 的共享
   API(session_stats 等),traces 走 `zhuye_telemetry` 读取口 —— 两边各持一份
   聚合会漂移。
2. **落盘统一 `zhuye_fs::write_atomic`**(如 export 导出,`cli/session.rs:426`),
   不手写 temp+rename。
3. **输出契约被双层断言**:语义断言在 `tests/functional/test_cli.py`(C 组,
   subprocess + json 解析),参数面在 `tests/rust/cli_modules.sh` /
   `cli_core.sh` —— 新增 / 改子命令的参数与输出,两处都要同步。
4. **runtime 选择**(细节单点见 [crate 篇](../../AGENTS.md) 契约 5):TUI 路径
   `current_thread`;`discussion` 例外必须多线程 `Runtime::new()`
   (`src/bin/main.rs:249-257`,跨 task 等待,current_thread 死锁)。新增 headless
   入口按是否跨 task 等待对号入座。
5. 新增子命令同步面:README 的 CLI 子命令章节 + C 组用例 + 参数面脚本 +
   `tests/COVERAGE.md` §3(CLI 子命令清单)。
6. **v1.12 子会话血缘标注**:`session ls` 以 `↳` 前缀标注带
   `SessionMeta.parent_session_id` 的子代理会话(六列布局不变),
   `session show` 对子会话打印 `Parent:` 行 —— 血缘由引擎装配点
   (`build_m5` 的 `set_rollout_base` / `set_workspace`)落盘,本模块只做
   读取侧标注;改标注格式先看 C11 / C12 断言锚点。
7. **`preference` 是 F19 注入循环的唯一用户侧门**(指针 2eb2937 起):
   模型经 `preference` 工具 observe 的偏好恒为 pending(不注入),本命令
   的 accept / reject / forget 是唯一状态入口 —— 模型不能自我确认。与 TUI
   bootstrap 的 `PreferenceTool`、pre_loop 注入侧三方共用
   `$ZHUYE_HOME/preferences.json`(`zhuye_config::data_path_or_relative`,
   每次全量「load → 改 → save」不养进程内副本)。实现照搬引擎
   `runtime/zhuye-cli/src/commands/preference.rs`(指针 2eb2937 引入),
   两侧漂移时以引擎为准同步;装配面四件同步见 [crate 篇](../../AGENTS.md)
   契约 13。

## 禁止事项

- 不引入对 `tui_core` / `crate::tui` 的依赖(headless 产物不拉渲染层)。
- 不复刻 submodule 已提供的聚合 / 读取逻辑。
- 不新增子命令而不同步第 5 条的四个落点。

## 深入阅读

- [crate 篇](../../AGENTS.md)(runtime 铁律 / write_atomic)· [tests/AGENTS.md](../../../../tests/AGENTS.md)(C 组与参数面分工)
