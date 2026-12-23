# AGENTS.md — slash/(命令注册表与唯一解析边界)

> **何时读我**:新增 / 改名 / 调整权限或结局的 slash 命令前,先读本篇。

## 模块概述

`src/slash/` 是全仓所有 slash 命令的**单一事实源**,零依赖 `tui_core` / `tui` /
`history_render`。命令声明、别名、可见性门控、执行状态、参数解析与 `/help` 帮助列表均在本模块声明后向下游单向投影:

- `slash/registry.rs`:`SlashCommandId` 枚举、`ArgMode`、`Visibility`、`CommandStatus`、
  `FeatureGate`、`SLASH_REGISTRY` 表、Easter Egg 匹配(`is_goal_easter_egg`)与
  `--dump-slash-registry` JSON 导出数据结构 `RegistryCommandDump`;
- `slash/parser.rs`:唯一输入解析器 `parse_slash` / `parse_slash_with_flags` /
  `parse_registered_slash` 与结构化载荷(`ParsedSlashDetail`)、动态 `help_lines()`;
- `tui_core/slash_command.rs` 从本表同步可见投影(`SlashCommand`)与弹窗分组过滤(`CommandItem::Registry`);
- `tui/slash_exec.rs` 通过穷举 `match parsed.id` 的 `execute_slash` 执行命令。

## 本地契约 / 同步点

1. **严格行首空白语义(Q2b)**:`parse_slash` 不对输入做 `trim_start()`,任何以空白字符开头的文本(如 `" /clear"`)一律按普通用户消息(`SlashParseResult::NotCommand`)处理,不得回退成旧版 `trim()` 放行。
2. **禁止名称与别名碰撞**:`SLASH_REGISTRY` 内所有 `name` 与 `aliases` 必须全局唯一;单测 `registry_has_no_duplicate_names_or_aliases` 与 `coverage_audit.py` 会机械校验。
3. **跨平台可见性与弹窗边界**:
   - `Visibility` / `FeatureGate` 控制命令在当前 OS 与特性标志下的 `effectively_available`;
   - `popup_visible` 控制 `/` 弹窗默认列表是否展示(隐身/别名命令不得在用户输入 `/<name>` 后错误落到弹窗中另一条同名不同义命令,以免劫持回车补全);
   - `/model` 的 `ArgMode` 在 `tui_core` 弹窗补全视角保留 `OptionalArgs`(`supports_inline_args() == false`),避免 `Tab` 补全保留参数草案。
4. **权威审计导出**:修改任何命令后须同步 `tests/functional/test_slash.py::MATRIX`,并运行 `make coverage-audit` 验证 `--dump-slash-registry` JSON 与 `MATRIX` 零差集、零语义偏差。

## 禁止事项

- 不在本模块引入对 `crate::tui`、`crate::tui_core`、`crate::history_render` 或 `crate::views` 的依赖。
- 不在下游各处另起独立白名单、平行解析器或手工维护 `/help` 命令静态表。
- 不在本篇记录易漂移的源码行号,定位代码统一写符号名。

## 深入阅读

- [tui 篇](../tui/AGENTS.md)(执行器 `slash_exec.rs`)· [tui_core 篇](../tui_core/AGENTS.md)(composer 弹窗与提示通道)· [tests 篇](../../../../tests/AGENTS.md)(`--dump-slash-registry` 覆盖自审门禁)
