# AGENTS.md — cli/(headless 子命令)

> **何时读我**:改 headless 子命令(共 26 组:`exec` / `serve` / `mcp-serve` / `eval` /
> `capabilities` / `login` / `init` / `mcp` / `config` / `secrets` / `doctor` / `models` /
> `plugin` / `skill` / `lsp` / `hooks` / `task` / `pipeline` / `session` / `traces` /
> `workspace` / `discussion` / `security` / `preference` / `update` / `version`)或
> `src/bin/main.rs` 的 clap 路由之前,先读本篇。

## 模块概述

headless 子命令实现:执行完即退出,不进 TUI。**只走 submodule 公开 API**
(zhuye-exec / zhuye-session / zhuye-plugin / zhuye-hooks / zhuye-task / zhuye-pipeline /
zhuye-secrets / zhuye-mcp / zhuye-lsp / zhuye-skills / zhuye-rollout / zhuye-telemetry /
zhuye-stream / zhuye-protocol / zhuye-fs / zhuye-discussion / zhuye-integration / zhuye-memory /
zhuye-config),不依赖 `tui_core`(渲染层与 headless 无关)。`src/bin/main.rs` 是 thin binary:
clap 路由,无子命令 → TUI,子命令 → 本模块或直连引擎(`exec`/`serve`/`skill`/`version`)。

## 核心文件导航

| 文件 | 职责 |
|---|---|
| `cli/mod.rs` | 子命令模块声明(21 个子模块)与公共约定 |
| `cli/capabilities.rs` | `capabilities [--json]`:输出编译期 `zhuye_protocol::wire` 协议变体清单 |
| `cli/eval.rs` | `eval score|scenario|vcr-check`:离线确定性评分、场景回放与 VCR 磁带校验 |
| `cli/mcp_serve.rs` | `mcp-serve` / `mcp serve`:自暴露只读工作区能力(AST/图谱/记忆/任务/LSP)stdio MCP Server |
| `cli/util.rs` | 通用 CLI 辅助(`truncate_chars` 等) |
| `cli/config.rs` | `config` 子命令:show / get / set / unset / edit / doctor(含 `plugins.profile`) |
| `cli/doctor.rs` | `doctor` 环境诊断与 `--dump-config` 脱敏配置导出(含 `plugins.profile`) |
| `cli/hooks.rs` | `hooks` 子命令:ls / disable / enable(共享 disabled 状态持久化) |
| `cli/init.rs` | `init` 初始化工作区 `AGENTS.md` |
| `cli/login.rs` | `login` 凭证交互引导与 API Key 校验 |
| `cli/lsp.rs` | `lsp` 子命令:list(ls) / status |
| `cli/mcp.rs` | `mcp` 子命令:add / remove / ls / show [--reveal] / status / registry / test / auth(show 默认脱敏 headers/client_secret/env) |
| `cli/models.rs` | `models` 子命令:列出与检查可用模型目录 |
| `cli/pipeline.rs` | `pipeline` 子命令:run / team(DAG 多阶段流水线) |
| `cli/plugin/{mod,release,marketplace}.rs` | `plugin` 与 `plugin marketplace` 全生命周期(list/info/enable/disable 对齐 `@builtin` 与内置插件裸名、`load_bundled_with_profile`、`Pure` 预设白名单;install 经引擎 `install_local` 支持 `.tar.gz`/`.tgz` 归档直装,`.zip` 显式拒绝;**自指针 `0193235b`(v0.1.28)起独立插件迁至 `Asketisch/ZhuYe-Plugins`**,`release.rs` 瘦身为 `zhuye_plugin::release::install_from_release` 薄封装,同时支撑裸名 `plugin install <name>` 与 `plugin install-release <name> [--repo] [--tag] [--triple] [--api-base] [--scope]`:默认走浮动 `catalog` Release(`plugins-index.json`)解析独立 tag 并校验 `hosts` 含 `"cli"`、强制校验 `SHA256SUMS.txt`(含重复摘要拒绝)、安装前交叉校验 manifest `name` 不一致即回滚、`ZHUYE_GITHUB_TOKEN` 鉴权;`ZHUYE_PLUGIN_REPO` / `ZHUYE_PLUGIN_API_BASE` 可覆写仓库与 API 根) |
| `cli/secrets.rs` | `secrets` 子命令:set / list / delete(走 `zhuye_secrets`) |
| `cli/task.rs` | `task` 与 `task team` CRUD(`TaskManager` + 团队同步) |
| `cli/update.rs` | `update` 打印本地版本与升级指引(离线不联网、无自动下载/签名校验) |
| `cli/session.rs`(约 1.1K 行) | `session` 子命令:ls / show / rm / fork / rename / export / stats / search(消费 zhuye-rollout 索引与统计) |
| `cli/traces.rs` | `traces` 子命令:ls / show / spans(zhuye-telemetry 读取) |
| `cli/discussion.rs` | `discussion` 子命令:run / ls(`zhuye_discussion`) |
| `cli/security.rs` | `security audit`(转发 `zhuye_integration::security_scan`)与 `security audit-verify`(校验 `audit.jsonl` SHA-256 防篡改哈希链) |
| `cli/workspace.rs` | `workspace` 子命令:clone / ls |
| `cli/preference.rs` | `preference` 子命令:ls / accept / reject / forget(zhuye-memory PreferenceStore,F19 审批门用户侧) |
| `src/bin/main.rs` | clap 路由(全部 26 组子命令)、`exec`/`serve`/`skill`/`version` 直通与各入口 runtime 选择 |

## 本地契约 / 同步点

1. **聚合逻辑复用引擎侧,不在本仓库复刻**:会话统计走 `zhuye_rollout` 的共享
   API(session_stats 等),traces 走 `zhuye_telemetry` 读取口 —— 两边各持一份
   聚合会漂移。
2. **落盘统一 `zhuye_fs::write_atomic`**(如 export 导出,`cli/session.rs`),
   不手写 temp+rename。
3. **输出契约被双层断言**:语义断言在 `tests/functional/test_cli.py`(C 组,
   subprocess + json 解析),参数面在 `tests/rust/cli_modules.sh` /
   `cli_core.sh` —— 新增 / 改子命令的参数与输出,两处都要同步。
4. **runtime 选择**(细节单点见 [crate 篇](../../AGENTS.md) 契约 5):TUI 路径
   `current_thread`;`exec` 与 `serve` 自建内部 tokio runtime,**外层严禁包裹**
   `block_on_cli`(`src/bin/main.rs` 顶层分支直接同步调用并映射到 exit code);
   `discussion` 例外必须多线程 `Runtime::new()`(`src/bin/main.rs` 入口路由,跨 task
   等待,current_thread 死锁);其余 `cli::*` 异步入口通过单线程 `block_on_cli` 执行。
   新增 headless 入口按是否自建 runtime 或跨 task 等待对号入座。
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
   `zhuye-agent/crates/runtime/cli/src/commands/preference.rs`(指针 2eb2937 引入;2b723bc2 前目录名为 `zhuye-cli`),
   两侧漂移时以引擎为准同步;装配面四件同步见 [crate 篇](../../AGENTS.md)
   契约 13。

8. **有界 I/O(2026-12-13 安全加固,6f5a0f2)**:stdin 的密钥读取(`login` / `secrets set`)经
   `.take(64 KiB)` 截断,禁止整段无界读入;`session show` / `export` 改流式逐行读
   (前 20 行预览 / 全量导出),不再把整份 rollout 一次性读入内存。新增 CLI 读入面跟随同一口径。

## 禁止事项

- 不引入对 `tui_core` / `crate::tui` 的依赖(headless 产物不拉渲染层)。
- 不复刻 submodule 已提供的聚合 / 读取逻辑。
- 不新增子命令而不同步第 5 条的四个落点(补充:`mcp auth` / `config compact.trigger_ratio` / `pipeline` 使用 `pipeline_default_tools` / `plugin --scope project` 与 `show` 已于 `09f58993` 批对齐并纳入 C27)。

## 深入阅读

- [crate 篇](../../AGENTS.md)(runtime 铁律 / write_atomic)· [tests/AGENTS.md](../../../../tests/AGENTS.md)(C 组与参数面分工)
