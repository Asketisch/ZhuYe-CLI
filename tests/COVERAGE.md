# 功能覆盖矩阵(测试 ↔ 功能面映射)

本矩阵回答一个问题:**当前测试是否完整覆盖了全部对外功能**(而非冒烟)。

覆盖口径:每条功能面至少有一个**字段级 / 行为级断言**(非「退出码 0」)
的用例;断言失败即失败。全程离线(`ZHUYE_MODEL=mock/mock-1`,零网络、
零 API key)+ 隔离 HOME(mktemp,不污染真实 `~/.zhuye`)。

> 本文件的结构与判据对齐 submodule `zhuye-agent/tests/COVERAGE.md`,
> 但**覆盖对象不同**:submodule 是 agent 基座(测 headless `zhuye serve`
> 的 JSONL wire);本仓是终端 TUI(测 pty 上的真实渲染、真实按键路由、
> 真实文件落盘)。

---

## 0. 覆盖分层:谁测什么

| 层 | 位置 | 测谁 | 依赖 SDK? | 规模 |
|---|---|---|---|---|
| **能力覆盖层**(主) | `tests/functional/` | **Rust 代码在真产物上的行为**(真二进制 + pty + pyte 屏幕快照) | ❌ | 299 条(收集;295 通过,仅差分场景 4 条未配双二进制时 SKIP) |
| **覆盖自审层** | `tests/tools/coverage_audit.py` | 「声明了什么」× 「测了什么」的**机械差集** | ❌ | 4 条门禁 |
| CLI 参数面 | `tests/rust/cli_core.sh`、`cli_modules.sh` | 全量 26 组 headless 子命令与 TUI 启动参数的**参数矩阵**与输出契约(bash,含退出码) | ❌ | 191 断言(120 + 71) |
| 构建工具面 | `tests/rust/build_tooling.sh` | Makefile 清理目标 `gc` / `gc-release` / `gc-deep` 的**语义**(增量按总量上限 LRU 淘汰、`DRY_RUN` 只预览、release 单独清理、保留 deps/.fingerprint/未过期单元/release 二进制;产物根跟随 `CARGO_TARGET_DIR`)+ 根 Cargo.toml 增量范围契约 + 真实 `incremental/` 目录核对 + `ZHUYE_TEST_PROFILE` / make 入口桩断言 | ❌ | 58 断言 |
| CLI 语义面 | `tests/functional/test_cli.py` | CLI 输出与状态的**语义**(列结构、预览条数、统计口径、config/task/doctor/secrets/hooks/plugin/capabilities/eval/skill/security CRUD/mcp 脱敏与 mcp-serve 校验) | ❌ | 29 条 |
| **TUI 版本差分层** | `tests/functional/test_differential.py` | baseline/candidate 两个真二进制在同一 mock 场景下的**行为语义对比**(rollout / 副作用 / 屏幕标记 / panic);纯比较器自测始终运行,真实差分需 ZHUYE_DIFF=1 | ❌ | 自测 6 条 + 差分场景 3 条 + 跨版本恢复 1 条 |
| Rust 单测 | `crates/zhuye-cli/src/**` | 内部单元与集成(含 `cli::plugin::release` 索引协议 wiremock、`conversion` v0.1.28 事件、`adapter` `McpElicitation`、`cli::security` 审计链、`ansi_escape::strip_terminal_controls`、`history_render`/`thinking`/`markdown_render`/`sanitize_user_text` 剥离、`cli::mcp_serve` 路径守卫、`cli::mcp` 默认脱敏、`config_reload` 引擎 diff 对等、`slash::parser` goal 解析) | — | 1675 条通过 / 19 条 ignored(共 1694 条 lib,另有 bin 1 + 集成 30 + doctest 2 ignored) |
| live 端到端 | `tests/live/` | 真实 LLM + 真实工具(L 组 4 条 + F 组 139 条) | — | 手动跑 |
| 双轨全链路演练 | `tests/e2e_gateway/` + `tests/live/cli_e2e.sh` + `cli_e2e_scenarios/` | 真实 HTTP/SSE Wire(网关轨 `ZHUYE_E2E_GATEWAY=1` 零 token 进 CI + 真模型轨 `ZHUYE_LIVE=1`)覆盖 TUI 与 6 大 Headless CLI 全链路(含 `coordinator_scratchpad` 便笺写读闭环,见 D20) | — | 8 组 21 场景(网关轨全量 140 tcase;`cli_e2e.sh` 收尾含 scratchpad 清扫 tcase) |

**判据**:
- 断言「用户真的看到了什么 / 真的落了什么盘」→ **能力覆盖层**;
- 断言「某个 CLI 参数组合的输出契约」→ bash 参数面;
- 断言「CLI 输出的语义口径」→ CLI 语义面;
- 断言「Makefile 清理目标清了什么、**保留**了什么」→ 构建工具面;
- **新增能力断言只落能力覆盖层一处** —— 不要在多处重复写。

> 为什么要把能力面与参数面分开:参数面只验「命令跑通了」,能力面验
> 「跑通之后的**语义**正确」。例如 `session show` 能跑通(cli_modules 绿),
> 但对真实会话(ContentBlock 数组形态)的消息预览曾恒为空 —— 只有能力面
> 用**真实落盘形态**的 fixture 才测得出来(见 §6 D1,已修)。

---

## 1. 能力 × 覆盖层矩阵

| 能力域 | 能力覆盖层 | CLI 参数面 | 覆盖自审 |
|---|---|---|---|
| 启动 / 渲染锚点 / 退出生命周期 / 全屏模式 / model 解析 / 启动参数齐备 | B1–B18 | cli_core(`--help`/`--version`/TUI 参数互斥) | — |
| slash 命令面(87 条命令) | S1–S12 | — | ✅ 全覆盖门禁 |
| 弹层 / 浮层 / 选择器 / 鼠标反向门禁 | O1–O12 | — | ✅ picker 数门禁 |
| 对话轮次 / 流式 / 工具 / 统计 / 后台任务 / 回合交付物 | T1–T21(T10b 上下文组成分解,v1.12;T12/T13 persona 注入 / 显式关闭,F19;T17–T20 `background-watch` 自动唤醒、`/ps`、`/stop`、禁用门控、`background_wait`;T21 `WorkspaceChanges` 回合交付物摘要,指针 2e903947) | — | — |
| 会话持久化 / 恢复 / plan 落盘 | P1–P9 | cli_modules(session) | — |
| headless CLI 语义 | C1–C29(C11/C12 子会话血缘,v1.12;C13–C15 preference 审批门,F19;C16 `traces ls` `[telemetry].dir`;C17–C21 config/task/doctor/secrets/hooks/plugin;C22 `.tar.gz` 归档直装 + `.zip` 拒绝,指针 62ddd352;C23/C24 `ZhuYe-Plugins` 浮动 `catalog` + `plugins-index.json` + `SHA256SUMS.txt` 校验/回滚与 `hosts` 拒绝,指针 `0193235b`;C25 `mock-binary-plugin` 夹具目录安装;C26 bundled 插件 `@builtin`/裸名 CRUD 与 `plugins.profile`,指针 2b723bc2;C27 `compact.trigger_ratio` / `mcp auth` / `--scope project` 与 `plugin show`,指针 09f58993;C28 `capabilities --json` / `plugin info notes-recall` / `eval score` / `skill lock\|verify-lock` / `security audit-verify`,指针 `0193235b`;C29 `mcp show` 默认脱敏与 `--reveal`、`mcp-serve --allow-write` 缺 `--token` fail-closed) | cli_core + cli_modules(26 组子命令参数面) | — |
| 键盘交互(权限循环 / 历史召回 / 编辑器 / 复制 / 多行 / vim) | K1–K11(无 K6) | — | — |
| 渲染与视觉(宽字符 / 折行 / markdown / 主题 / resize / 小窗) | V1–V9 | — | — |
| 工作流与容错(审批(含越界写强制审批)/ AskUser / loop / 恢复边界 / 坏输入 / 信号 / 热重载 / 子代理 / 控制序列注入 / AGENTS.md / 自定义命令) | W1–W19(W15 工具输出控制序列剥离 / W15b 助手正文与代码块控制序列剥离;W17 preference 注入循环;W18 `AGENTS.md`;W19 `.zhuye/commands`) | — | — |
| 真实 HTTP 链路(Anthropic/OpenAI SSE / 跨天恢复 / busy 窗口 Esc·Ctrl+C 中断 / 凭据 failover / 跨 provider 降级 / 动态免费模型发现 / 402 钱包耗尽 / ModelRoutingPlugin v2 / 提醒段不抢占 last-user) | H1–H10(H8 402 failover;H9 v2 分级路由与禁用门控;H10 turn-meter 请求级提醒跳过与不入盘,指针 62ddd352) | — | — |
| TUI 版本差分(rollout / 副作用 / 屏幕标记 / panic;3 场景 × 双二进制,另有发布版到候选版恢复与续写) | D 组(`test_differential.py`,需 ZHUYE_DIFF=1) | — | — |
| ANSI 解析 / 文本截断 / JSON 紧凑化不变量(任意输入不 panic、可见文本保持、字素上限、幂等、JSON 语义保持) | —(Rust 属性测试:`ansi_escape::tests` + `text_formatting::property_tests`,proptest) | — | — |
| 引擎 additive 诊断事件族投影(流恢复 `StreamRecovery*` ×4 / 缓存保温 `CacheWarming` / MCP 交互请求 `McpElicitation` / 恢复时结果未知的工具执行 `ToolExecutionUncertain` → Notice 行;回合级预算遥测 `TaskBudgetSnapshot` → 有意丢弃无消费面;`convert_event` 无通配臂,E0004 即接线门) | —(Rust 单测:`tui/conversion.rs` tests,锚定文案关键字) | — | — |
| v1.x 特性段装配(`[tool_journal]` / `[turn_scheduling]` / `[task_budget]` / `[dynamic_context]` / `[provenance]` / `[cache_warming]` / `[tool_results]` → `AgentConfig`,与 exec 同口径;F01 prompt 注入 guard 默认开) | —(Rust 单测:`bootstrap_wiring::tests` apply_feature_sections ×3;热重载段比 `config_reload::tests` v1x 段名清单) | — | — |
| F19 个性化装配(指针 2eb2937:`M4Deps` persona 三字段(`[active].persona` 默认开 / persona.toml 工作区优先 / `$ZHUYE_HOME/preferences.json`)+ `zhuye_exec::PreferenceTool` 注册 + explorer 兜底空串按子代理模型解析;引擎侧语义在 zhuye-memory / zhuye-core,本仓只装配) | 功能层:T12 / T13(persona 注入与关闭)、W17(observe 审批→pending 不注入→accept 同会话注入,trace 落盘锚点)、C13–C15(preference CLI 门) | cli_core(preference 参数面) | — |
| Plugin v2 / Model Routing / Smart Switch / 后台驱动全量对齐(指针 e8b04b3:`bootstrap_plugins_v2` + `ModelRoutingPlugin` + 9 类钱包 `QuotaSource` + `SmartSwitchController` 轮询 + `GroupDrained` + `--full-auto` + `/compact <focus>` + `AGENTS.md` + `user_commands` + `CronTool`/`goal-queue`/`ActivityLogger`/`CrossSessionRecall`/`spawn_autopilot_driver`/`spawn_memory_consolidation_task` + `config_reload.rs` 全量对齐 + `[telemetry].dir`) | 功能层:B16(`--full-auto`)、S9(`/compact <focus>`)、S10(`/status` 路由摘要)、W18(`AGENTS.md`)、W19(`.zhuye/commands`)、H8(402 钱包 failover)、H9(v2 分级路由与禁用门控)、C16(`traces ls [telemetry].dir`);Rust 单测 10 条 | cli_core(`--full-auto` 参数与互斥) | — |
| Background Watch 后台监控与残留对账收口(指针 d3a8be1:`BackgroundWatchPlugin` + `BackgroundTaskUpdated` + `Op::KillBackgroundTask` + `/ps`·`/stop`·`/clean`·`/tasks` Background 分区 + `with_approval_context` + resume `last_prompt_snapshot`/`recovered_tool_executions`/`unsettled_inputs` + `SideChannelDriver` & `/side`/`/btw`) | 功能层:S11(`/side` 旁路)、T17(`background-watch` 自动唤醒 + `/ps` + `/tasks`)、T18(`/stop` 终止)、T19(`disabled_plugins=["background-watch"]`)、T20(`background_wait`);Rust 单测 7 条 | — | — |
| Submodule 全功能同步接线(指针 `611b20c`:`zhuye_session` 引导委托、`old.diff(new)` 热重载、当时 23 组 headless 子命令(现行 26 组)、`TuiArgs` `--agent`/`--prompt-profile`/`-i`/`--plugin`、`/memories`/`/agent`/`/debug-config`/`/title`/`/hooks`/`/skills reload`/`/fork <name>`/`/rewind` `to_turn_id`/`/side ls\|cancel`、MCP elicitation `Link`/`Form` 交互与 TTL、`PermissionBubble`/`CollabMessage` Notice) | 功能层:B17–B18、S12、C17–C21、G1–G4(`plugins/plugin-demo`)；Rust 单测(`tui_args`/`bootstrap`/`skills_hub`/`fork_rewind`/`slash_exec`/`conversion`/`layout`/`mcp_elicitation`/`cli::*`) | cli_core(98 断言)+ cli_modules(65 断言) | ✅ 零差集门禁 |
| 引擎实验性能力统一启用(指针 `7157b5d2`:引擎把 17 个 crate 的实验性模块门控在 `[features] experimental` —— postgres 会话后端 / SSE Redis / CoW 沙箱 / egress 白名单 / Windows 沙箱 FFI / 上下文治理 / LLM 审批评审器 / 长尾记忆 / 混合检索 / 特征位注册表 / 提示词 mentions+rules / code_mode / 任务图 / 流水线动态流 / 长程自治 / 外部 agent 编排 / 子代理治理 / `RoleBinding`+`CapabilitySlots`;本仓根镜像 16 crate 带 `features=["experimental"]` + `zhuye-cli` crate `default=["experimental"]`,保证「submodule 的所有功能都能在当前项目内使用」;同期目标多轮编排收敛到 `zhuye_session::start_queue_driver`(删 `zhuye_stream::GoalProbe*`)、cron/M4 装配收口 `zhuye_session` 共享层、`PromptSnapshotSlot` 补 `permission_mode`/`tools_fingerprint`) | 编译面门禁:任一 experimental 模块未开启 → `cargo check` 因缺符号**直接失败**(早期失败信号);Rust 单测:`bootstrap::tests::build_tool_registry_and_prompt_snapshot_helper_work`(快照恢复) | cli_core(doctor postgres 分支)+ cli_modules(65 断言) | ✅ `make check-mirror` 85 项镜像通过;`cargo check` / `clippy` 0 error |
| 沙箱 `.git` 保护 / Goal 停机语义 / 子代理审批来源(指针 `e790f44c`:`[sandbox].protect_git` 三态、未设 token 预算不再套默认上限、连续无工具进展熔断、审批事件带 `source_role`/`source_session_id`;本批无新增 experimental 模块) | Rust 单测:`resolve_sandbox_baseline_reflects_configured_fields`、`side_channel_factory_isolates_tools_and_omits_recorder`、`approval_request_keeps_subagent_source`、`approval_block_shows_subagent_source`、`unset_budget_is_called_out_as_unlimited`、`no_progress_counter_is_shown` | build_tooling(gc 适配 Cargo 1.100:清 examples/llvm-cov/tmp 与过期 build 单元,保留 deps/.fingerprint/未过期单元) | — |
| Stage 2 默认内建插件套件 + 回合交付物摘要(指针 `2e903947` / v0.1.20:bootstrap 9.5 段挂载收口 `zhuye_session::default_runtime_plugins` 13 件内置插件(ModelRouting / PrivacyMasking / Deliverables / Btw / Arena / SpillLocator / MemoryCurator / SkillCurator / TurnMeter / HarnessProfile / CodeMode / WorkflowDag / BackgroundWatch)+ `thread_plugin_sinks` 双 sink 绑定;`[tool_results].emit_locator` 透传 S3 SpillLocator;`PromptSnapshotSlot.frozen_sections_fingerprint`;协议 additive `EventMsg::WorkspaceChanges` / `ReviewDecision::ApproveEdited`;引擎移除 `code_mode` / pipeline `durable`+`flow` / sandbox 段 experimental 门控提升为稳定,feature 面不扩) | 功能层:T21(git 工作区回合收尾 `📦 回合交付物` Notice)、V10(长单行回复不顶掉用户消息行)、H4/H7(mock server 收到真实用户输入);Rust 单测:`workspace_changes_renders_summary_notice` / `workspace_changes_empty_is_dropped`(conversion)、`long_single_line_delta_is_committed_instead_of_piling_up_in_live_region`(adapter live 上限)、`turn_meter_is_disabled_for_tui`(bootstrap)、`experimental_surface::zhuye_stage2_default_plugin_suite_is_reachable`(26 项断言) | — | ✅ `make check-mirror` 86 项镜像通过 |
| TUI 滚动区兼容 + live 区上限 + turn-meter 禁用(指针 `2e903947` 连带修复):① ratatui `scroll_region_up/down` 发 `CSI S`/`CSI T`,**pyte 不支持**(其 CSI 分派表无 `SU`/`SD`)→ 同一串字节两终端行为分叉 → 视口增高时清屏把已插入 scrollback 的用户消息行清掉(「用户消息没上屏」,一度 16 例回归);改用 `CSI M`+`CSI L` 等效实现(`term/viewport.rs`);② 流式提交以换行为边界,长单行堆在 live 区 → 视口突增 → 同样顶掉用户行,超 `MAX_UNCOMMITTED_LIVE_BYTES`(256)补软换行强制提交(`adapter.rs`);③ `turn-meter` 的 DynamicReminder 段被引擎当作一条新 User 消息注入,每轮最后一条 user message 变成提醒段而非用户输入(H4/H7 断言 `MOCK REPLY: <用户输入>` 变 `MOCK REPLY: <system-reminder>`)→ TUI 侧默认禁用该内建插件(`bootstrap.rs` `tui_disabled_plugins`;用户经 `[plugins].enabled_plugins` 显式启用时不追加禁用项) | 功能层:V10 / H4 / H7(上述三处的行为锚点);Rust 单测:见上一行 | — | — |
| 插件分发平台化 + 请求级动态提醒(指针 `e10ad34e` / v0.1.23,引擎 25 提交 = 17 提交能力批次 + 8 提交尾段(版本 bump / CI `docs-gate` 拆分 / release workflow `paths-ignore` / 文档徽章,零 `.rs` 变更);协议与 experimental 面零变更,`zhuye-config` 与 `zhuye-exec/src` 零变更(无新增装配点、无新增配置段),镜像 86 项零漂移):① `zhuye-plugin` 支持独立插件 `.tar.gz`/`.tgz` 归档直装(防 zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位 / 归档内定位唯一插件根)与多架构二进制探测(`${PLUGIN_TARGET}`/`${PLUGIN_PLATFORM}`/`${PLUGIN_OS}`/`${PLUGIN_ARCH}`/`${PLUGIN_EXE}` 占位符 + `bin/<target-triple>/` 优先、平台 slug 次之、扁平回退)—— 本仓 `plugin install` 经引擎 `install_local` 直接获得;② 插件托管 MCP Server 透传 `ZHUYE_PLUGIN_CONFIG_JSON` 与宿主 `ZHUYE_HOME`/`ZHUYE_MEMORY_BACKEND`/`ZHUYE_ROLLOUT_BASE`(显式声明优先)—— loader 内生效,零接线;③ privacy-masking 把 `[sanitize].marker` 纳入「已脱敏」识别(`safe_markers`,自定义标记不被二次掩码)—— 经 `zhuye_session::default_runtime_plugins` 自动生效;④ turn-meter 等 `DynamicReminder` 改**请求级**尾部注入(`AgentState::pending_plugin_reminder`,不写历史 / rollout;修掉逐迭代持久化撑爆上下文与 rapid-refill 误熔断),提示词缓存锚点跳过 `<system-reminder>` user 消息;⑤ hooks Windows 直执行解析 + ComSpec 回退;⑥ 新增 `zhuye-memory-distill` 端侧 GGUF 记忆沉淀独立插件 crate —— 按其自身 AGENTS 禁止事项**不进**本仓 `[workspace.dependencies]`(与 `zhuye-browser` 同类,不在依赖图)。本仓接线:`plugin install` 帮助文案补归档;mock 网关按上游契约跳过提醒段(新增记录通道);`turn-meter` 默认禁用决策不变(提醒仍占请求尾部 user 槽位),注释随新机制更新 | 功能层:C22(归档直装 + `.zip` 拒绝)、H10(显式启用 turn-meter 后回复仍回显真实输入 + 提醒确实上 wire 被跳过 + 提醒不入盘);Rust 单测:无新增(注释与文案级变化) | — | ✅ `cargo check --workspace --all-targets` / `make check-mirror` 86 项零漂移 |
| 裸名 Release 平台下载安装(本仓新能力,消费上游 v0.1.21 插件分发平台化 + `plugins/catalog.toml` SSOT):`plugin install <name>` 裸名(无路径分隔符 / 无 `@` / 非归档后缀 / 本地不存在同名路径)→ 内嵌 catalog(`include_str!`)解析 binary-release 名单与平台矩阵 → 按本机 target triple(镜像引擎 `host_target_triple` 口径)挑 release 资产 `zhuye-plugin-<name>-<version>-<triple>.tar.gz` → 有界流式下载(256 MiB 闸,对齐引擎 `MAX_ARCHIVE_FILE_BYTES`)→ 下载后比对 sha256(fail-closed;**期望校验和先于归档下载解析** —— 主 `v*` Release 的聚合 `SHA256SUMS.txt` 优先且存在即权威、缺条目不降级,独立插件 Release 的逐资产 `.sha256` sidecar 回退,皆无即拒)→ 交给引擎 `install_local` 归档直装;`release_tag` 支持 latest / 热修 tag,`ZHUYE_PLUGIN_RELEASE_API` 整体覆盖清单端点,`ZHUYE_GITHUB_TOKEN` 提升 API 配额;Rust 侧 dev-deps 新增 wiremock / tar / flate2(仅测试面,主依赖零新增) | 功能层:C23(离线全链路,校验载体按上游两条发布流水线建模:主 Release 聚合清单命中且不请求 sidecar / 独立插件 Release sidecar 回退 / 重复安装 / 平台缺失 / 聚合清单条目篡改 / 无载体不下载归档 / 非分发型拒绝 / 卸载清理);CLI 参数面:cli_core `plugin install --help` 含 GitHub Release;Rust 单测:release.rs 15 项(catalog 解析 / triple 落矩阵 / pick_asset 正负例 / release_tag URL / 聚合清单精确匹配、版式容错、无效与矛盾条目拒绝 / wiremock 全链路:聚合清单真装、清单篡改、缺条目不降级、sidecar 回退真装 + AlreadyInstalled、校验失败 fail-closed 不写台账、无载体不下载归档、平台缺失报错口径) | cli_core(99 断言) | ✅ wiremock 全链路断言真落盘(`installed_plugins.json` + cache 副本);变异验证:摘掉聚合清单分支(退回只认 sidecar)即 3 项全链路单测翻红、原 8 项照常通过;对真实 v0.1.23 Release 隔离走查 `plugin install kms` 成功,校验和与 `SHA256SUMS.txt` 逐字符一致 |
| 代码索引检索插件 `code-search`(指针 `b8b12892`,历史快照;现已于 `ZhuYe-Plugins` `plugins-index.json` 转为 **`kind = "binary-release"`** / `hosts = ["cli", "desktop"]`,C24/C25 现行口径已改用 `desktop-only` 与 `mock-binary-plugin` 夹具):引擎新增 `crates/integrations/zhuye-code-search` shim(Remote `coidx-http-server` REST / Local 双向代理本机 `coidx-mcp-server` + 注入 `readOnlyHint` + 隐藏无 `gitserver` 的 `file_log`/`diff` + 括号包裹默认 `repo`/`branch` 过滤 / Degraded 标准 `isError` 不阻断宿主;显式 `mode`/`bin_dir` 缺失必须报错进降级态,不得静默切换;`admin_token` 仅对 `/api/admin/*` 携带且脱敏),当时 `plugins/code-search` 登记进 catalog 为 `kind = "binary-local"`,本仓接线:① **不进依赖图**(按上游该 crate 禁止事项,与 `zhuye-browser` / `zhuye-memory-distill` 同类;`cargo metadata` 已验证,根清单不镜像);② 裸名安装拒绝口径锚定(判定只看 `kind` 不猜目录名);③ 目录安装路径锚定;④ `ui_hints` 本仓无消费面,留观不接(见 §8) | 功能层:C24(`hosts` 过滤 / 非 cli 宿主本地拒绝)、C25(`mock-binary-plugin` 夹具目录安装 / list / enable 写隔离 config.toml / uninstall);Rust 单测:见 `cli::plugin::release` wiremock 单测 | — | ✅ `make check-mirror` 86 项零漂移;`cargo check -p zhuye-cli --all-targets` / `clippy -D warnings` / `fmt` 全过 |
| post-v0.1.24 架构收敛、`PluginProfile` 与包名镜像(指针 `2b723bc2`,引擎 7 提交):引擎 39 个 workspace crate 目录与包名去 `zhuye-` 前缀(lib 保持 `zhuye_*`);引入 `PluginProfile::{Standard, Pure}`、`plan-mode` / `goal-mode` / `smart-prompt` 插件化、`EventMsg::{PluginsConfigured, PluginState}`、`ActivePromptPolicySnapshot`、`zhuye_session::build_side_channel_factory` 统一旁路、`[goal]` 配置段移除与 `[tool_defer]` 静态门控收归插件。本仓接线:① 根 `Cargo.toml` 无前缀镜像 + `zhuye-*` 兼容别名双层声明,`check_workspace_mirror.py` / `create_tag.sh` 同步适配;② `TuiArgs` 增 `--disable-plugin` 与 `--plugin-profile`(`--profile`),`bootstrap.rs` / `config_reload.rs` / `tui/mod.rs` 增 `CliPluginOverrides` + `watcher_seed_config` 防止首次 `~/.zhuye/` 写盘或热重载冲掉 CLI 覆盖;③ `bootstrap_wiring::build_side_channel_factory` 委托 `zhuye_session::build_side_channel_factory` 保留 `prompt_guard`;④ `conversion`/`adapter` 接入 `PluginsConfigured`(静默)与 `PluginState`(Notice);⑤ `open_prompt_picker` 消费 `ActivePromptPolicySnapshot`;⑥ `/plugin` overlay、`plugin` CLI、`/status`、`config`、`doctor` 全量对齐 `PluginProfile` 与 `@builtin`/裸名 | 功能层:G7(默认开启 `plan-mode` 挂载 `PlanWrite`)、G8(`--disable-plugin plan-mode` + `--plan-mode` 启动 fail-closed 且卸载 `PlanWrite`/`ExitPlanMode` 与 `/plan`)、G9(`--plugin-profile pure` 下 `/status` 展示 `profile=pure`、关闭非基座默认插件并支持白名单放行 `goal-mode`)、G10(`/plugin` 浮层展示 `Builtin Bundled Plugins` 与生效 profile)、C26(bundled 插件 `list`/`info`/`disable`/`enable` 与 `plugins.profile` `config`/`doctor` 读写);Rust 单测:lib/`tui`/`config_reload`/`plugin_overlay`/`doctor`/`config`/`experimental_surface`(27 项) | cli_core(103 断言:补 `--disable-plugin` / `--plugin-profile`) | ✅ `make check-mirror` 86 项零漂移;`coverage_audit` 零差集;`e2e-gateway` 140/140 全绿 |
| v0.1.25 依赖瘦身、运行时全装配审计、`ui_hints` 与 CLI 齐备(指针 `09f58993`,引擎 23 提交):`reqwest` 0.13 / `thiserror` 2 / `opentelemetry-http`、`McpLifecycleEvent::{ResourcesChanged, Disconnected}` + `with_runtime_sync`、`wire_plugin_runtime_session`、`register_context_injection_hooks`、`default_tool_registry_with_options`(`max_options`)、`handle_reload_with_lsp`、`PluginsConfiguredEvent.ui_hints`、CLI `mcp auth` / `compact.trigger_ratio` / `pipeline_default_tools` / `plugin --scope project` 与 `show`。本仓:`bootstrap_mcp` 委托 `with_runtime_sync`、`CliPluginOverrides` 保活 `--plugin`、headless CLI 补齐并新增 C27 与 G8 `/mode plan` 断言、`experimental_surface` 扩至 28 项 | 功能层:C27(`compact.trigger_ratio` / `mcp auth` stdio 拒斥 / `--scope project` + `plugin show` `.claude-plugin/plugin.json` & `@builtin`)、G8(`/mode plan` 禁用 fail-closed);Rust 单测:bootstrap ×2 / bootstrap_mcp ×1 / config_reload ×2 / cli::mcp auth ×1 / cli::config ×1 / cli::plugin ×2 / experimental_surface +1 | cli_modules(`mcp auth --help` / `config ls` `compact.trigger_ratio`) | ✅ `make check-mirror` 86 项同步;全套件绿 |
| `ZhuYe-Plugins` 仓外迁移 + v0.1.28 Pillars 1-B/2/5 全面接线(指针 `0193235b`):① 根镜像新增 `eval`/`zhuye-eval` 与 `quick-xml = "0.41"`,移除 `zhuye-kms`;`zhuye-cli` 新增 `zhuye-eval`/`zhuye-audit`;② `cli/plugin/release.rs` 委托 `zhuye_plugin::release::install_from_release`(`Asketisch/ZhuYe-Plugins` 浮动 `catalog` Release + `plugins-index.json` + `hosts` 检查 + `SHA256SUMS.txt` 重复摘要与 manifest 名回滚校验 + `ZHUYE_PLUGIN_REPO`/`ZHUYE_PLUGIN_API_BASE`/`--api-base`),新增 `plugin install-release`;③ `bootstrap_wiring` 委托 `zhuye_session::{bootstrap_mcp,bootstrap_lsp,spawn_memory_consolidation_task}` 并补 `async_yolo_classifier`;`bootstrap.rs` 接入 `[permissions]` `PolicyEngine`、`bootstrap_m4(..., rollout_enabled: true)`、`audit_log`、`RiskAwareYoloClassifier`、`notes-recall` 插件名单与 `resolve_session_index_any`,不覆写 `apply_zhuye_config` `[web_search]` `tool_env`;`resume.rs` 优先 `SqliteRolloutStore::replay_sync`(`rollout.db`);`config_reload` 补 `secrets`/`rollout`(41 段);④ `conversion.rs` 补 10 个新 `EventMsg` 变体;⑤ 新增 `mcp-serve`/`mcp serve`、`eval`、`capabilities`、`skill lock\|verify-lock`、`security audit-verify`(26 组);⑥ 修复 `views/tool_args.rs::collapse_ws` 工具实时参数预览 ANSI/OSC 注入(W15) | 功能层:C21–C25(`zhuye-agent/tests/fixtures/plugins/` 与 `ZhuYe-Plugins` 索引协议 + 篡改/缺清单/重复摘要/manifest 伪造回滚/非 CLI 宿主机拒斥)、C28(`capabilities --json` / `plugin info notes-recall` / `eval score` / `skill lock\|verify-lock` / `security audit-verify`)、W15(`tool_args.rs` 剥离控制序列);Rust 单测:`release.rs` wiremock ×2、`conversion::v028_protocol_events_convert_cleanly`、`cli::security`、`views::tool_args::preview_strips_ansi_and_osc_sequences`、`experimental_surface` +1(29 项) | cli_core(120 断言:26 组子命令)+ cli_modules(71 断言:`capabilities --json`) | ✅ `make check-mirror` 88 项同步;`coverage_audit` 零差集;`e2e-gateway` 140/140 全绿 |
| v0.1.33 安全审查、回合基线监听与 fail-closed 启动接线(指针 `cf32c7a0`,引擎 13 提交):① `adapter.rs` 补 `InteractionKind::McpElicitation { server }` 穷尽分支;② `bootstrap_wiring.rs` `SideChannelSecurity` 补齐 6 字段 + `Default`,透传全部 9 个安全治理/预算字段至 `zhuye_session::SideChannelSecurity`,`bootstrap_mcp` 扩展 `pending_interactions` 并委托 `bootstrap_mcp_with_pending`;③ `bootstrap.rs` 审计日志与插件启动切至 fail-closed `try_open_session_audit_log` / `try_bootstrap_plugins_v2`;④ `deliverables` 插件新增 `SessionTurnListener` 回合基线采集(T21 同步更新);`core`/`hooks`/`secrets` 直宣 `rustix = "1.1"`、`skills` 增 `uuid` | 功能层:T21(回合前预置 `preexisting.txt` 不误报、回合内 `write` 新建 `changed.txt` 上屏);Rust 单测:`adapter::interaction_resolved_mcp_elicitation_clears_state_and_emits_notice`、`bootstrap_wiring::side_channel_factory_isolates_tools_and_omits_recorder`(新增 6 项 `Arc::ptr_eq` 断言)、`experimental_surface::zhuye_v033_contract_surface_is_reachable`(30 项) | cli_core(120 断言)+ cli_modules(71 断言)+ build_tooling(58 断言) | ✅ `make check-mirror` 88 项同步;`coverage_audit` 零差集;`e2e-gateway` 140/140(缺失 Landlock LSM 的 VM 需临时豁免环境变量) |
| Rust 编译面 | — | workspace_tests(cargo test/clippy/fmt/doc) | — |
| 构建工具面(`gc` / `gc-release` / `gc-deep` 清理语义、增量范围契约、产物根跟随 `CARGO_TARGET_DIR`) | — | build_tooling(bash,文件系统结果断言 + cargo 桩断言) | — |

---

## 2. 能力覆盖层明细(`tests/functional/`)

### B 组 启动与生命周期(`test_boot.py`)

| # | 用例 | 断言锚点 |
|---|---|---|
| B1 | 启动到稳定首屏 | `ZhuYe` + `/help for commands` |
| B2 | banner 块字形画 | `█` / `╗` |
| B2a | banner 雄鸡点阵画(logo 配色,替代旧莫比乌斯环) | 点阵特征字形 `⣾` / `⣽` + 金橙族 SGR `\x1b[38;2;240;…`(cells.rs banner_cell) |
| B3 | HUD identity 行 | `mock/mock-1` + `Ctrl+C to quit`(statusline.rs:271) |
| B4 | HUD metrics 行 | `no tool calls yet`(statusline.rs:326) |
| B5 | composer 占位符 | `Send a message… (shift+enter for newline)`(events.rs:635) |
| B6 | 终端标题(OSC 0) | `ZhuYe · mock/mock-1 · …`(tui/mod.rs:1252-1273) |
| B7 | Ctrl+C 退出 | 退出码 0 + 无 panic |
| B8 | Ctrl+D 退出 | 退出码 0 |
| B9 | 窗口 resize 重绘 | 进程存活 + 无 panic |
| B10 | 缺模型组快速失败 | 非 0 退出 + 错误含 `模型组` 与 `[[model_group]]`(v2 口径,上游 8da90e5;旧文案为「provider 段」) |
| B11 | `--fullscreen` 进备用屏 | raw 含 `ESC[?1049h` + banner 块字 + composer 占位符(`draw_fullscreen` 独立渲染路径) |
| B12 | 全屏模式退出还原主屏 | raw 含 `ESC[?1049l` + 退出码 0 |
| B13 | `model = "free"` 走清单发现 | 非 0 退出 + 错误含 `模型清单`(未接线时会拿占位串 `provider/free` 照常启动) |
| B14 | `model = "free"` 且 `[model_discovery] enabled = false` | 非 0 退出 + 错误含 `model_discovery` / `free` |
| B15 | 静态 model 走原路径不回归 | 正常启动 + HUD 显示 `anthropic/claude-test-model` |
| B16 | `--full-auto` 启动模式(指针 e8b04b3) | `--full-auto` 进入完全托管模式(`PermissionMode::Bubble`),HUD 渲染 `[bubble]` |
| B17 | `--agent` 与 `--prompt-profile`(指针 `611b20c`) | `--agent`/`--prompt-profile` 激活指定档案/提示词层,首回合系统提示与运行态状态生效 |
| B18 | `-i`/`--image` 与 `--plugin`(指针 `611b20c`) | 非法图片格式快速失败,合法 `-i <img.png>` 附图启动或挂载 composer;`--plugin <dir>` 额外加载插件 |

### S 组 slash 命令面(`test_slash.py`,**数据驱动全量矩阵**)

87 条命令逐条断言运行时结局(矩阵 90 行 —— `/side` `/model` `/goal`
各测了带参与不带参两种)。
矩阵是**单一事实源**,由 `tests/tools/coverage_audit.py` 静态核对「Rust 里
声明的命令」与「矩阵覆盖的命令」,缺口直接判失败。

五类结局(实测于 release 二进制):

| 类别 | 行数(macOS 视口) | 运行时表现 | 断言 |
|---|---|---|---|
| `wired` | 46(对应 43 条命令) | 有真实行为 | 屏幕出现指定文本(且不含占位提示) |
| `placeholder` | 9 | 命令被识别,但本构建未接线 | `⚠ /<cmd>: 此命令在当前构建中尚未接入分发` |
| `unrecognized` | 5 | 命令未被识别,提交被拒收并给出 Notice | 屏幕出现 `Unrecognized command '/<cmd>'` + 原文留在框内(D2 已修) |
| `panel` | 18 | 打开弹层 | 面板标题出现 |
| `exit` | 2 | 退出 TUI | 退出码 0 |

另有 12 条独立用例:命令弹窗列出 / 过滤 / 未知命令拒收 Notice 与保草稿(D2 已修)/
`/prompt` 选择器可选层存默认 / `/mode` 切权限模式 / 含 `/` 的名字不按命令解析 /
行首空格两项校验(含 Q2b 收严 `/clear` 按普通文本提交)/ `/compact <focus>` 附加聚焦指示 /
`/status` 展示 `routing: model-routing=… · smart-switch=… · coordinator=…` 与 `background: watch=… · active=…` 摘要 /
`/side <message>` 旁路启动与完成通知(不伪造主线程 User 对话条目)/
**S12** 新转正带参命令(`/memories session`、`/title` 自定义与重置、`/skills reload`、`/debug-config` 关闭)。

**关键机制(Phase 3b 单一事实源 + 611b20c 扩展转正)**:

1. **单一事实源注册表 + 唯一解析与执行边界**。全部 77 条独立命令(含别名共 87 个字面量；
   原 `/ref` 与 `/rm-session` 已合并为 `/mention` 与 `/delete` 的别名)声明于
   `crates/zhuye-cli/src/slash/registry.rs::SLASH_REGISTRY`,经 `parse_slash` 唯一解析、
   由 `tui/slash_exec.rs::execute_slash` 单一穷举执行。
2. **S6 与历史死命令持续转正**。除已有转正命令外,`611b20c` 批再将 `/memories`、`/agent`、
   `/hooks [ls|enable|disable]`、`/title [title|reset]` 转为 `wired`,将 `/debug-config`
   转为 `panel`(`popup_visible: false`,直输打开脱敏配置分页面板),并补齐 `/skills reload`、
   `/fork <name>`、`/side ls|cancel` 与 `/rewind` 精确 `to_turn_id`;
   仅余 **9** 条明确未实现的选项为 `CommandStatus::Unimplemented`(输出 `尚未接入分发`),
   5 条平台/特性门控隐藏命令(`/apps` `/rollout` `/test-approval` `/setup-default-sandbox`
   `/sandbox-add-read-dir`)在默认平台落 `unrecognized` 拒收。
3. **跨 OS 可见性与 `/model` 防假绿**。`/app` 按 `macos_or_windows` 门控(Linux 为 `unrecognized`);
   `/sandbox-add-read-dir` 按 `WindowsOnly` 门控(MATRIX 分平台声明:Windows 上可见但未接入
   → `placeholder` 占位,非 Windows 上不注册 → `unrecognized`;该分平台行由覆盖自审在
   对应 OS 上分别校验);
   `/model` 无参真实尝试拉取模型清单(mock 无端点→如实报错 `/model: 无法获取 provider …`,不再占位假绿)。
4. **未知命令 = 拒收 Notice**。feature/平台隐藏或未识别命令均在 composer 拒收、保留草稿并经
   `ComposerInput::take_notices` 发出 `Unrecognized command` Notice(D2 已修)。

### O 组 弹层 / 浮层(`test_overlay.py`)

| # | 用例 | 断言锚点 |
|---|---|---|
| O1 | Ctrl+T 打开 transcript | `Transcript (Esc / Ctrl+T to close)` |
| O2 | `/help` 打开帮助页 | 同上 + 命令说明 |
| O3 | `/diff` 打开 diff | `Diff (Esc / Ctrl+T to close · /diff)` + `no diffs in this session` |
| O4 | Ctrl+Shift+D 不可达 | `0x04` 被解析成 Ctrl+D → 退出,不是打开 diff(见 §6 D8) |
| O5 | `/tasks` 打开任务面板 | `Tasks & Agents (Esc / Ctrl+T to close · /tasks)` + 分区 |
| O6 | `/plugin` 打开插件面板 | `Installed Plugins` + `No plugins installed` + 安装指引 |
| O6b | 按 Esc 关浮层,与后续输入**同批到达**也生效 | 浮层确实关闭 + 后续文本完整回显(裸 `ESC` 会被 crossterm 当 Alt 前缀吞掉,见 §6 D26) |
| O7 | `/rewind` 需历史 | `no user prompts to rewind to yet` |
| O8 | `/clear` 二次确认 | `Clear scrollback?` → `Clear cancelled.` |
| O9 | `/rm-session` 二次确认 | `Permanently delete current session files and exit?` |
| O10 | overlay 遮蔽全局键 | overlay 打开时 Ctrl+T 不生效 |
| O11 | Phase 3b 9 个新增可达弹层 + `/new`/`/rename`/`/fork` | 打开对应标题 + D5 导航键(`j`/`k`/`down`/`Tab`)不穿透 composer + `仅当前会话生效` 诚实提示 + `Esc` 关闭 |
| O12 | 鼠标序列无副作用 | SGR/X10 鼠标序列注入后:进程存活、无 panic、composer 完好、无弹层打开 |

> O11 / O12 是**反向门禁**:Image / Keymap / Statusline / Theme / Checkpoint /
> Skills Hub / MCP / Traces / Sessions 九个弹层的渲染代码存在且有 Rust
> 单测,但运行时不可达;鼠标默认不启用(F49 开关默认关),测试夹具
> 不开启捕获,鼠标序列注入后无副作用。
> 将来接线后对应用例会失败并提醒更新矩阵。

### T 组 对话轮次(`test_turn.py`)

| # | 用例 | 断言锚点 |
|---|---|---|
| T1 | 一次往返 | 用户消息 + mock 回复上屏 |
| T2 | agent 流式前缀 | `• `(marker.rs:28-29;`● ` 只作用于整段 `Agent` 历史项) |
| T2b | 用户消息前缀 | `▶ `(marker.rs:28) |
| T3 | 流式逐行落 scrollback | 三个标记都在 |
| T4 | 工具调用成功行 | `✓ echo (<N>ms)` + 输出正文 |
| T5 | HUD metrics 更新 | `×1` |
| T6 | 回合分隔线 | `─ ─ ─`(cells.rs:272) |
| T7 | 多轮保留 | 两轮回复都在 |
| T8 | 脚本耗尽回退 | `Hello from mock LLM!`(v0.1.8 起自带「mock 固定回复」标记长文案) |
| T9 | Esc 打断回合 | 回合收尾 / 中断提示 |
| T10 | 回合后 HUD 用量段 | `context left` |
| T10b | `/status` 上下文组成分解(v1.12) | 一轮对话后 `context composition:` + 六类至少一类(`<snake_case> · N token(s)`;引擎指纹去重,首回合必发) |
| T11 | 工具参数分片下发 | 调用行带参数摘要(`✓ glob (…) · *.rs`) |
| T12 | persona 注入(F19,指针 2eb2937) | `<workspace>/.zhuye/persona.toml` → 同沙箱基线对照 `/status` 组成计量 `system_prompt` token **严格增大**(system 不上屏,组成计量是屏上唯一稳定锚;估算器确定可跨启动对照) |
| T13 | persona 显式关闭(F19) | `[active] persona = false` → persona.toml 存在也不注入,计量与基线**相等**(`ActiveSection.persona` 与 agents_md 同口径:None 默认开) |
| T17 | `background-watch` 自动唤醒 + `/ps` + `/tasks`(指针 d3a8be1) | `bash(run_in_background=true)` → 完成 Notice 含 `将自动唤醒`,随后无需用户输入自动触发新一轮模型回复;`/ps` 列 `completed`,`/tasks` `Background` 分区可见 |
| T18 | `/stop` 终止后台任务(指针 d3a8be1) | 长时间后台任务运行中执行 `/stop` → 发送 `Op::KillBackgroundTask`,屏幕现 `/stop: stopping` 与 `后台任务已终止` |
| T19 | `background-watch` 插件禁用门控(指针 d3a8be1) | `disabled_plugins = ["background-watch"]` → `/status` 现 `background: watch=off`,后台完成不再含 `将自动唤醒` 也不触发自动唤醒 |
| T20 | `background_wait` 内置工具挂载(指针 d3a8be1) | 模型调用 `background_wait(wait_all=true)` → 阻塞至后台 bash 完结并上屏 `✓ background_wait` |
| T21 | 回合交付物摘要(指针 2e903947,`deliverables` 内建插件;指针 `cf32c7a0` 适配 `SessionTurnListener` 回合基线) | git 工作区预置基线脏文件 `preexisting.txt` 后在回合内经 `write` 新建 `changed.txt` → TurnSettled 异步聚合 `WorkspaceChanges` → 上屏「📦 回合交付物」含 `changed.txt` 且不误报 `preexisting.txt` |

> **mock provider 的语义(测试必须知道)**:
> `ZHUYE_MOCK_SCRIPT` 是 JSONL,**每次模型调用消费一行**
> (mock.rs:291 `script.lock().pop_front()`);脚本耗尽回退
> `Hello from mock LLM!`(v0.1.8 起加长为自带「zhuye mock 固定回复」标记
> 的文案,防只断言非空的假绿)。一次用户提交会让引擎**多次**调用模型
> (实测 4 次),所以:
> - 屏幕上的回复是**多次调用结果的拼接**;v0.1.8 的长回退 ×4 会把用户行
>   (`▶ …`)与工具历史行顶出 34 行屏幕窗口(pyte 无 scrollback,50ms 轮询
>   的 `wait` 抓不到瞬态)——凡断言这类行的用例必须配确定性短脚本
>   (`[text_reply(...)] * 6`)而非依赖耗尽回退(S6/S7/K3/T11/G3 教训);
> - 落盘的 assistant 消息是**最后一轮**的回复 —— 要断言落盘正文,脚本须
>   给足**同款行**(如 `[text_reply(x)] * 6`),否则落盘的是回退文本;
> - 要让工具在第一轮就执行,`tool_call` 必须是脚本**第一行**。
> - `echo` 工具的参数名是 `text`(不是 `message`)。
> - **工具名全小写且大小写敏感**:`bash` / `ask_user` / `ask_user_question`;
>   写成 `Bash` 会得到 `✗ Bash (0ms) tool not found: Bash`。

### P 组 会话持久化(`test_session.py`)

| # | 用例 | 断言 |
|---|---|---|
| P1 | 会话落盘 | `~/.zhuye/sessions/YYYY/MM/DD/*.jsonl`;首行 `session_meta`;user/assistant 消息;`token_count` 带嵌套 `usage` |
| P2 | prompt 历史落盘 | `~/.zhuye/prompt_history.jsonl` |
| P3 | `-c` 恢复 | 「已恢复历史会话」+ 既往消息上屏 |
| P4 | `--resume <id>` 恢复 | 同上 |
| P5 | 非法 `--resume` id | 快速失败(非 0),不挂死 |
| P6 | 会话名落盘 | `~/.zhuye/sessions/_names/<id>.name` |
| P7 | Plan 落盘 | `<workspace>/.zhuye/plan/*.md` + 正文 |
| P8 | 旧日期会话恢复 + 续写原文件 | 会话文件挪进旧日期桶后 `--resume` 历史回填;新轮次追加进原文件,当天桶不另立新文件 |
| P9 | 双 id 恢复(外部命名会话) | 文件名与首行 `SessionMeta.session_id` 脱钩后,按内部 id 恢复仍回填历史 |

### C 组 headless CLI 语义(`test_cli.py`)
| # | 用例 | 断言 |
|---|---|---|
| C1 | `session ls` 六列 | session_id/model/started/msgs/tokens/cost |
| C2 | token 列 | 累计 token 可见 |
| C3 | `session show` 预览 | 元数据 + 消息正文(**真实 ContentBlock 数组形态**) |
| C4 | `session show` 统计 | `Tokens:` + in/out 拆分 |
| C5 | `session show` per-model 表 | `Per-model usage:` + 模型名 |
| C6 | `session export` markdown | 角色标题 + 正文 |
| C7 | `session export --out` | 落盘非空 + **无 `.tmp` 残留**(原子写) |
| C8 | `session stats` | per-model 表 + TOTAL 行 + token 总量 |
| C9 | `traces spans` 过滤 | 按 session 前缀命中 / 未命中占位 |
| C10 | `session show` 不存在的 id | 非 0 + 可读错误 |
| C11 | `session ls` 子会话血缘(v1.12) | `session_meta.parent_session_id` 的会话行以 `↳` 前缀标注,主会话行无前缀(六列布局不变) |
| C12 | `session show` 子会话 Parent 行(v1.12) | 子会话显示 `Parent:  <parent_id>`,主会话无该行 |
| C13 | `preference ls` 空库(F19) | 文件不存在按空库(NotFound → 空库不算错):`(no preferences recorded)` + 退出 0 |
| C14 | `preference accept` 未知 key(F19) | `no-op` + 退出 0 + **不写盘** |
| C15 | `preference` 状态机循环(F19) | seeded 库 `ls` 表列 pending → `reject` 翻 rejected → `forget` 删除 → 回空库占位句(种子形态 = `PreferenceStore` 的 `{"prefs": {…}}` 映射) |
| C16 | `traces ls` 遵循 `[telemetry].dir`(指针 e8b04b3) | `config.toml` 配自定义 `[telemetry].dir` 后 `traces ls` 从该目录读取 trace 而不写死默认目录 |
| C17 | `config show/set/unset/doctor` 往返(指针 `611b20c`) | 无效 config / set → show 反映写入值 → unset 恢复 |
| C18 | `task` 与 `task team` CRUD 往返(指针 `611b20c`) | `task create --subject …` 输出 `#1` 并入 `task ls`;`task team create <name>` 落盘并入 `task team ls` |
| C19 | `doctor --dump-config` / `pipeline` / `mcp registry ls` | `doctor --dump-config` 输出 JSON 且严禁泄漏明文 `api_key`;`pipeline team --help` 与 `mcp registry ls` 离线可用 |
| C20 | `secrets` 与 `hooks` 状态往返 | `secrets set/list/delete` 不泄漏明文值;`hooks ls/disable/enable` 状态持久化往返 |
| C21 | `plugin install/enable/list/disable/uninstall` 全周期 | 针对 `zhuye-agent/tests/fixtures/plugins/plugin-demo`(`demo@inline`)完成离线全周期管理 |
| C22 | `plugin install <x.tar.gz>` 归档直装 + `.zip` 拒绝(指针 `62ddd352`) | 目录打包为顶层多包一层的 `.tar.gz` 直装成功(`installed demo@inline`、list 可见、卸载后不可见);`.zip` 非零退出且文案提示改用 `.tar.gz` 直装 |
| C23 | `ZhuYe-Plugins` 仓外插件安装与 `SHA256SUMS.txt` 校验(指针 `0193235b`) | 通过 `ZHUYE_PLUGIN_API_BASE` 与 `plugin install-release --repo --tag --api-base` 顶替 GitHub API,按浮动 `catalog` Release + `plugins-index.json` + 插件 Release `SHA256SUMS.txt` 建模:校验通过并装盘 + 重复安装拒斥 + 篡改摘要拒斥 + 缺 `SHA256SUMS.txt` 拒斥 + 重复摘要条目拒斥 + 归档 manifest `name` 伪造回滚 |
| C24 | `ZhuYe-Plugins` 索引拒斥(`hosts`/未知插件/builtin 空 tag,指针 `0193235b`) | 未知插件报错拒斥;非 CLI 宿主(`hosts = ["desktop"]`)插件本地拒斥不下载;builtin 条目缺 `tag` 明确拒斥且不留半装态 |
| C25 | `mock-binary-plugin` 夹具目录安装路径(指针 `0193235b`) | `plugin install zhuye-agent/tests/fixtures/plugins/mock-binary-plugin` 成功、`plugin list` 可见、`plugin enable` 写隔离 HOME config.toml、`plugin uninstall` 后 list 不可见 |
| C26 | bundled 插件与 `plugins.profile` 全周期(指针 `2b723bc2`) | `plugin list` 展示 `Builtin bundled plugins`(`plan-mode` / `goal-mode` / `smart-prompt`);`plugin info <id>` / `disable <id>` / `enable <id>@builtin` 读写切换状态并持久化;`config set/unset plugins.profile` 写入与还原并由 `doctor --dump-config` 输出 `"plugins.profile"` 校验(`pure` / `standard`) |
| C27 | `compact.trigger_ratio`、`mcp auth` 与 `--scope project`/`plugin show`(指针 `09f58993`) | `config set/unset compact.trigger_ratio` 读写与清理;`mcp auth` 对 `stdio` server 明确拒绝并提示仅支持 `HTTP/SSE`;`plugin install --scope project` 落盘 `<cwd>/.zhuye/plugins` 且不污染用户目录、`plugin list` 合并发现、`plugin show` 渲染 `.claude-plugin/plugin.json` 与 `@builtin`、`plugin uninstall --scope project` 清理 |
| C28 | v0.1.28 新增 headless CLI 面(指针 `0193235b`) | `capabilities --json` 输出协议与记录计数;`plugin info notes-recall` 可见;`eval score` 离线评分通过;`skill lock`/`verify-lock` 锁定与篡改检出;`security audit-verify` 对缺失文件非 0 报错 |

### K 组 键盘交互(`test_keys.py`)

`KEY_SEQS` 里定义但此前无用例引用的按键,逐一变成行为断言。

| # | 用例 | 断言锚点 |
|---|---|---|
| K1 | Shift+Tab 循环权限模式 | identity 行 `[prompt]` → `[plan]` → 无标记(Auto),三段工作模式循环(核心 81776217 起,见 §6 D11) |
| K2 | Ctrl+O 复制最后回复 | `⚠ Copied last reply (N chars) to clipboard.` |
| K3 | Ctrl+G 外部编辑器往返 | `⚠ External editor closed; content loaded into composer.` + `▶ TEXT_FROM_EDITOR` 提交 |
| K3b | 全屏模式 Ctrl+G 外部编辑器 | 编辑器前真正离开备用屏(`ESC[?1049l`),退出后重进(`ESC[?1049h`) |
| K4 | Ctrl+R 反向搜索历史 | composer 回填命中条目(`beta probe two`) |
| K5 | Up 召回最近历史 | composer 回填 `HIST_LAST_ENTRY` |
| K7 | alt+enter 多行输入 | composer 两行 + 落盘消息体含 `\n`(shift+enter 依赖 kitty 协议,哑 pty 用等价路径) |
| K8 | 大段粘贴 300+ 字符 | 落盘内容逐字符完整 |
| K9 | vim 模式编辑行为 | `⚠ Vim mode enabled` + HUD `[NORMAL]` + `x` 删除末字符 |
| K10 | 行内编辑(Ctrl+A 行首) | 落盘文本 = 前缀 + 原文 |
| K11 | 粘连突发多段输入 | 三段按序拼合,无丢失 |

> K6(Ctrl+C busy 首按中断)不设用例:mock 回复瞬时完成,离线无法
> 确定性制造 busy 窗口(空闲态 Ctrl+C 是退出,语义不可区分)。
> Esc 中断已由 T9 覆盖,空闲退出由 B7 覆盖。

### V 组 渲染与视觉(`test_render.py`)

| # | 用例 | 断言锚点 |
|---|---|---|
| V1 | 中文往返 | 中文输入/回复上屏 + 落盘 + 无 panic |
| V2 | emoji(含 ZWJ 组合) | 上屏 + 无 panic |
| V3 | 超长回复折行 | `V3_HEAD` 与 `V3_TAIL` 都在屏幕上(无整段丢失) |
| V4 | markdown 代码块 | 围栏内容(`fn probe_render_fn`)上屏 |
| V5 | markdown 表格 / 列表 | `CELLKEY42` / `LISTITEM_*` 上屏 |
| V6 | `NO_COLOR=1` 分支 | 首屏锚点齐全(`term/theme.rs` `resolve_startup`) |
| V7 | `ZHUYE_TUI_THEME=light` 分支 | 首屏锚点齐全 |
| V8 | resize 布局锚点 | 80x24 → 120x40 → 80x24,HUD 模型名 + composer 占位符始终可见(升级 B9) |
| V9 | 极小窗口 40x10 | 存活 + 有渲染输出 + 交互不崩 |
| V10 | 长单行回复不顶掉用户消息行(指针 `2e903947`) | 300 字符单行回复(超 live 区上限)上屏后,`V10_USER_PROBE` 用户消息行仍在可见区 |

### W 组 工作流与容错(`test_flow.py`)

| # | 用例 | 断言锚点 |
|---|---|---|
| W1 | 审批批准链路 | `⚠ APPROVAL NEEDED` + `Tool: bash({…})` + `[Y]es/[N]o/[A]ll/[S]cope` → y → `✓ bash` + 输出上屏 |
| W2 | 审批拒绝链路 | n → `✗ bash (0ms)` + `Approval denied: denied by user`,命令未执行 |
| W3 | AskUserQuestion 面板 | `❓ QUESTION 1/1 · <header> · 单选` + 选项列表 → 数字勾选 + Enter → `✓ ask_user_question` + 回合继续 |
| W4 | ask_user 自由文本条 | `❓ AGENT 等待你的回答` → 输入回车 → `▶ (回答) <text>` + `✓ ask_user` + 回合继续 |
| W5 | `/loop` 离线定时触发 | raw 流 `LOOPFIRE` 标记 ≥8(≥2 轮,视口计数会漏须用 raw);`/loop stop` → `⚠ /loop: stopped (was: /status every 3s)` |
| W6 | `-c` 无历史会话 | 非 0 退出 + `no sessions found` + `nothing to resume` |
| W7 | `--resume` 前缀过短拒绝 | 非 0 退出 + `前缀过短`(<4 位直接拒绝) |
| W7b | `--resume` 唯一前缀命中 | `↩ 已恢复历史会话 <id> · 回放 1 条消息` |
| W7c | `--resume` 跨天会话(完整 UUID) | `↩ 已恢复历史会话 <id> · 回放 1 条消息` |
| W8 | 200 条消息大会话恢复 | 不挂死、可继续对话、无 panic(旧消息进原生 scrollback,pyte 视口不可见) |
| W9 | 坏 config.toml | 终端给出显式告警(`解析失败` + 路径),并回落默认配置,TUI 照常启动 |
| W10 | 非法 `ZHUYE_MODEL` | 非 0 退出 + 错误含 `模型组`(v2 口径,上游 8da90e5) |
| W11 | SIGTERM | rc=-15(死于信号)+ 无 panic + 会话文件已落盘 |
| W12 | stdin 非 tty(管道) | 非 0 退出 + `Error: Device not configured`,不挂死 |
| W13 | 有效 config.toml 热重载 | 原子替换后 `配置已重载` + `sandbox` 通知上屏,进程存活且无 panic |
| W14 | 离线子代理真实派发 | 父模型 `call_explorer` → 子模型结果回填工具行 → 父模型继续收尾,TUI 存活;**v1.12 血缘断言**:子会话独立 JSONL(`session_meta.parent_session_id` + 继承父 workspace)+ 父 rollout Fork 记录回填 `child_session_id` |
| W15 | 工具输出 ANSI/OSC 注入 | 清屏 / 标题 / OSC 8 链接序列被剥离;`W15_BEFORE`、`W15_LINK`、`W15_AFTER` 可见,恶意 URL 不进入 raw 输出 |
| W16 | 越界写强制审批(引擎 ca7cc68,指针 31aeaba 接入) | `$HOME` 下目标(全部写根之外)→ `⚠ APPROVAL NEEDED` + `Tool: write({…})`(按键提示在状态行 `[y/n]`,条内无 [Y]es/[N]o 按钮)→ y → `✓ write` + 文件落盘工作区外;旧行为 PathEscape 硬拒不可能落盘 |
| W17 | preference 全链路(F19,指针 2eb2937) | observe 走审批门(`APPROVAL NEEDED` + `Tool: preference` → y → `✓ preference`)→ preferences.json 落 pending + 证据,accept 前 model-io trace 全部请求**无**偏好段 → `zhuye-cli preference accept`(headless 子命令)→ 同会话下一 turn 请求含 `## 用户偏好(从使用中学习,已确认)` + `- <key>: <value>`(trace 异步刷写,轮询读取) |
| W18 | `AGENTS.md` 首回合注入与关闭门控(指针 e8b04b3) | 默认首次对话系统提示词注入工作区 `AGENTS.md` 标记;配 `[active].agents_md = false` 后不再注入 |
| W19 | `.zhuye/commands/*.md` 自定义斜杠命令(指针 e8b04b3) | 工作区 `.zhuye/commands/*.md` 经 `register_user_commands` 注册进命令面并在 TUI 内执行触发对应 prompt |

> W5 的 stop 需要**空闲窗口**:busy 期间 composer 的提交会被吞且草稿
> 保留(§6 D10),用例内先等 HUD spinner 消失再提交(带重试)。

---

## 2b. 其余两组

### G 组 插件面(`test_plugin.py`)

| # | 用例 | 断言 |
|---|---|---|
| G1 | 启动通知 | scrollback 出现 `Plugin 'demo@inline' loaded …` |
| G2 | slash 弹窗注入插件命令 | 弹窗列出 `demo:hello` |
| G3 | 插件命令不被未知命令校验拦下 | 无 `Unrecognized`,命令上屏 |
| G4 | `/plugin` overlay | 展示真实已装插件(id / version / enabled) |
| G5 | 门控插件默认态零变化(上游 8da90e5) | 空 `[plugins]` 下 `tool_search` 命中 `web_search [builtin]`(默认开 + 升级零影响) |
| G6 | `disabled_plugins` = 注册门控 | `[plugins].disabled_plugins = ["web-search"]` 后 `tool_search` 报 `No tools matched`,直调报 `tool not found`(区别于可见性过滤与缺 key 执行错误) |
| G7 | `plan-mode` 默认开启(指针 `2b723bc2`) | 默认 Standard 预设下 `tool_search` 命中 `PlanWrite [builtin]` |
| G8 | `--disable-plugin plan-mode` fail-closed(指针 `2b723bc2`、`09f58993`) | `--plan-mode` + `--disable-plugin plan-mode` 启动非 0 退出且报错提及 `plan-mode`;单传 `--disable-plugin plan-mode` 时 `tool_search` 无 `PlanWrite [builtin]:` / `ExitPlanMode [builtin]:`,直调 `PlanWrite` 报 `✗ PlanWrite` + `tool not found`,且提交 `/plan` 与 `/mode plan` 均返回未启用/`plugin_disabled` 提示 |
| G9 | `--plugin-profile pure` + 白名单(指针 `2b723bc2`) | `--plugin-profile pure` 下 `/status` 展示 `profile=pure`、`/prompt` 提示 `smart-prompt` 已禁用、`tool_search("web_search")` 报 `No tools matched`;配置 `[plugins]` `profile = "pure"` + `enabled_plugins = ["goal-mode"]` 后 `tool_search("goal")` 命中 `goal [builtin]` |
| G10 | `/plugin` overlay 展示内建与预设(指针 `2b723bc2`) | `--plugin-profile pure` 下 `/plugin` 浮层同时展示 `Installed Plugins` 与 `Builtin Bundled Plugins`、`profile=pure`、`plan-mode` |

> 前置:G1–G4 优先使用本仓产物 `zhuye-cli`(已直接内置完整 `plugin` 子命令,回退 submodule
> `zhuye`)安装 `zhuye-agent/tests/fixtures/plugins/plugin-demo`,全 10 条在默认套件恒跑通过;G5–G9 测门控插件与预设、G10 测浮层展示。

### U 组 测试设施自身(`test_pty_helpers.py`)

| # | 用例 | 断言 |
|---|---|---|
| U1 | `normalize` 折叠空白 | 折行/多空白 → 单空格 |
| U2 | Sandbox 隔离 | 两个沙箱 HOME / cwd 互不相同 + 预写空 config |
| U3 | `Sandbox.env()` | HOME 指向隔离目录,TERM 可渲染,宿主 HOME 不泄漏 |
| U3b | 沙箱 env 工具链 hermetic | `RUSTUP_AUTO_INSTALL=0` 必设;`RUSTUP_HOME`/`CARGO_HOME` 若给出则指向宿主真实目录(非沙箱 HOME)且目录确实存在 |
| U3c | 沙箱 env 下 `cargo test` 及时退出 | 用沙箱 env 真跑一次 `cargo test`(cwd = 沙箱空目录),60s 内必须退出 —— 退出码不限(无 `Cargo.toml` / 127 均属正常),**只锁「不永久挂起」** |
| U4 | `cleanup()` | 隔离目录整体删除,不留残留 |
| U5 | `session_files()` | 按 `YYYY/MM/DD/<id>.jsonl` 层级找会话文件 |
| U6 | 按键表覆盖 | TUI 用到的全部快捷键都有非空字节序列 |
| U7 | mock 脚本助手 | 产出引擎能解析的 JSONL 行 |
| U8 | 无参 `tool_call` | 也产出合法 JSON |
| U13 | `esc` 用字面 Escape 约定 | `KEY_SEQS["esc"] == b"\x1b\x1b"`(非裸 `ESC`,见 §6 D26);`escape` 与 `esc` 同序列 |
| U14 | `esc` 序列无后缀字节 | 恰好两个 ESC 字节、不带任何尾随字节(避免后继字节仍被当作 Alt 序列的一部分) |
| U10 | `list_scratchpad_dirs` 快照口径 | 只列 `/tmp/zhuye-<纯数字>` 目录;`zhuye-12ab…` 等数字开头非 pid 命名与同名普通文件不进快照 |
| U11 | 可删清单的安全取舍 | 只把「快照之后新增 + 属主进程已退出」判为可删;存量目录与存活进程(sleep 挂起真 pid)的目录原样保留 |
| U12 | 清扫执行与 fail-closed | 孤儿目录连同整棵便笺树被删并报告个数;快照不可读(路径缺失 / 为空)时一个不删;重复清扫是无操作;清扫后无残留判定通过 |

> 这一组守的是**测试基础设施的正确性** —— 设施坏了,上面所有能力断言都会
> 变成「假绿」。U10–U12 守的是 `lib.sh` 的 **coordinator scratchpad 清扫助手**:
> 引擎 `[coordinator]` 便笺目录 `/tmp/zhuye-<pid>` 只建不删(根因在引擎
> `ensure_scratchpad` 无对称清理,见 §6 D20),清扫是带删除的动作,故用真跑
> bash 的用例逐分支钉死安全取舍;6 项守卫变异验证均红(属主 `-O` 判定单用户
> 环境造不出异主目录,变异不可达,记录在 D20)。U3b / U3c 守的是**沙箱工具链
> hermetic**:隔离 `HOME` 后 rustup 代理会联网自动安装 toolchain,在 macOS
> 15.8.3 runner 上该下载永久挂起,把回合收尾拖死(见 §6 D21)—— 这类故障
> 表现为「所有能力断言一起红」,根因却在设施里,故用设施自身的单测钉死。

### H 组 真实 HTTP 链路(`test_http_mock.py`)

| # | 用例 | 断言 |
|---|---|---|
| H1 | 真实 Anthropic SSE 往返 | 请求打到本地 mock server,`content_block_delta` 聚合出的回复上屏 |
| H2 | 跨天会话 resume(真实 HTTP 产出) | 会话搬到 `2026/01/01` 桶后 `--resume` 仍回放既往消息 |
| H3 | 确定性 busy 窗口下 Esc 中断 | 出现「已发送中断请求」,且连按 3 次只出现一次(去抖生效) |
| H4 | 同 provider 双凭据 429 failover | 真实请求 primary → backup;路由提示可见;备用凭据最终回复上屏 |
| H5 | busy 回合 Ctrl+C 首按中断 / 二按强退 | 首按显示中断与强退提示且进程存活;1.5s 内二按 rc=0 退出 |
| H6 | 主模型凭据池耗尽后跨 provider fallback | 降级提示含起止模型;网关实际收到 primary → fallback 模型并正常收尾 |
| H7 | 动态 `model = "free"` 清单发现 | 真实 `/models` 解析出 `mock-free`;HUD 与首个请求均使用 `openai/mock-free` |
| H8 | HTTP 402 钱包耗尽故障转移(指针 e8b04b3) | 首选模型组返回 HTTP 402 `insufficient_balance` 时触发冷却与 `fallbacks` 切换至备用组并渲染失败转移通知 |
| H9 | `ModelRoutingPlugin` v2 分级路由与禁用门控(指针 e8b04b3) | 默认挂载 `ModelRoutingPlugin` 按 `[routing.main.complexity]` 选定分组;`[plugins].disabled_plugins = ["model-routing"]` 时回归静态主模型 |
| H10 | turn-meter 提醒段不抢占 last-user(指针 `62ddd352`) | `[plugins].enabled_plugins=["turn-meter"]` 下回复仍回显 `MOCK REPLY: <真实输入>`;网关记录到提醒段确实上 wire 且被跳过(`recorded_last_users` / `reminder_skips`);会话 JSONL 不含 `plugin-reminders`(请求级内容不入盘) |

> **为什么要有这一组**:其余用例都用 `ZHUYE_MODEL=mock/mock-1` —— 那是
> zhuye-llm `ModelClient` 层的内置 provider,**完全绕过** HTTP 传输、
> SSE 分帧与 Anthropic 协议形态;内置 mock 还「瞬时完成」,离线造不出
> **确定性 busy 窗口**(这正是 §6 里「Ctrl+C busy 首按中断」等条目长期
> 锁在「未设用例」的原因)。本组用 `mock_anthropic_server.py` 起一个本地
> HTTP server,补上那一层,并用 `MOCK_ANTHROPIC_DELAY` 拉长模型响应来
> 制造 busy 窗口。

---

## 3. CLI 子命令(全量 26 组 headless 子命令,对齐引擎 CLI)

| 子命令 | 参数矩阵(bash) | 语义断言(Python) |
|---|---|---|
| `session ls/show/rm/fork/rename/export/stats/search` | cli_modules + cli_core | C1–C8, C10–C12, P6 |
| `traces ls/show/spans` | cli_modules + cli_core | C9, C16(`[telemetry].dir`) |
| `workspace clone/ls` | cli_core + cli_modules | — |
| `discussion run/ls` | cli_core + cli_modules | e2e-gateway |
| `security audit` / `audit-verify` | cli_core | C28, e2e-gateway |
| `preference ls/accept/reject/forget`(F19) | cli_core | C13–C15(注入循环 W17) |
| `exec` / `serve` / `mcp-serve` / `eval` / `capabilities` | cli_core + cli_modules(`--help`/`capabilities --json`) | C28 |
| `config` (`show`/`get`/`set`/`unset`/`edit`/`ls`) | cli_core(`--help`) + cli_modules(`config ls` `compact.trigger_ratio`) | C17, C27 |
| `task` (`ls`/`show`/`create`/`update`/`stop`/`purge`/`team`) | cli_core(`--help`) | C18 |
| `doctor` (`--dump-config`) / `pipeline` / `mcp` (`ls`/`add`/`remove`/`test`/`show`/`auth`/`serve`) | cli_core(`--help`) + cli_modules(`mcp ls`/`mcp auth --help`) | C19, C27 |
| `secrets` (`set`/`list`/`delete`) / `hooks` (`ls`/`disable`/`enable`) | cli_core(`--help`) | C20 |
| `plugin` (`install`/`install-release`/`list`/`info`/`enable`/`disable`/`show`/`uninstall`/`marketplace`) | cli_core(`--help`) | C21–C28, G1–G4, G10 |
| `login` / `init` / `models` / `skill` (`lock`/`verify-lock`) / `lsp` / `update` / `version` | cli_core + cli_modules(`lsp ls`/`skill`/`update`/`version`) | C28 |

顶层:`--help` / `-h` / `--version` / `--cwd` / `-C` / TUI 参数
(`--prompt` / `--agent` / `--prompt-profile` / `-i|--image` / `--plugin` / `--disable-plugin` /
`--plugin-profile` / `-c` / `-r` / `--resume` / `--plan-mode` / `--full-auto` / `--ephemeral-tasks` /
`--ephemeral-teams` / `--auto-root` / `--fullscreen`) → cli_core。

---

## 4. 集成面

本仓是表现层,引擎能力由 submodule 提供。**接线面**的可观测点:

| 能力 | 接线位置 | 黑盒可观测点 |
|---|---|---|
| 内置工具(默认门控注册 27 个) | `bootstrap.rs:172-190`(单一事实源 `register_builtin_tools_with_gates`) | `✓ <tool> (<N>ms)` 行 |
| Task / Team 工具 | `bootstrap.rs:233`(`zhuye_task::register_task_tools`) | `/tasks` 面板的 Tasks 分区 |
| Skills 工具与面板 | `bootstrap_wiring.rs` + `picker/skills_hub.rs` + `tui/slash_exec.rs` | `/skills` 读写真实 `SkillsCatalog` + `bundled_skills()`,支持 `r` 热重扫及 `/skills reload` (`Op::RescanExtensions`) |
| Hooks / Memories / Agent / DebugConfig / Title | `tui/slash_exec.rs` + `tui/overlay.rs` | `/hooks [ls\|enable\|disable]`、`/memories [scope\|topics\|prefs]`、`/agent [<name> [<prompt>]]`、`/debug-config`、`/title [title\|reset]`、`/fork [name]` 与 `/rewind` `to_turn_id` |
| MCP Elicitation 交互弹窗与 TTL(指针 `611b20c`) | `bootstrap_wiring.rs::bootstrap_mcp` + `bootstrap.rs` + `adapter.rs` + `views/interaction_widgets.rs` + `tui/key_router.rs` | 请求前登记 `approval_context().mcp_elicitations` + `ZHUYE_MCP_ELICITATION_TTL_SECS`(300s)超时 `cancel`,支持 `Link` 与 `Form` 交互提交 `Op::McpElicitationResponse` |
| Session note 工具 | `bootstrap_wiring.rs:371-373` | 工具行 |
| Preference 工具 + Persona 注入(F19,指针 2eb2937) | `bootstrap_wiring.rs::build_m4`(`M4Deps` persona 三字段 + `zhuye_exec::PreferenceTool`)+ `cli/preference.rs`(审批门用户侧) | 工具行 + `preferences.json` 落盘 + 注入循环(T12/T13/W17/C13–C15) |
| Memory 工具(指针 df4081d 批补缺口) | `build_m4` 经 `zhuye_memory::bootstrap_stack` + `zhuye_exec::MemoryTool::with_editor(...).with_session(...)` | 工具行 `✓ memory`;`/memory` slash 与模型读写同一 store(兼容 `ZHUYE_MEMORY_BACKEND=sqlite`) |
| `[sandbox]` 执行面(指针 df4081d 批补缺口;e790f44c 补 `protect_git`) | `bootstrap.rs` `resolve_sandbox_baseline` → `with_sandbox_default/writable/network/protect_git`;旁路经 `SideChannelSecurity.sandbox_protect_git` | `[sandbox].protect_git` 三态进入 `AgentConfig`(仅该字段表态也会打开 os 沙箱开关);`.git` 写放行在 FullAccess / `protect_git=false` 时生效,`.agents`/`.aws`/`.zhuye` 仍硬拒 |
| `[model].reasoning_effort` + `[routing.main.complexity]` 分级路由(df4081d 补缺口,e8b04b3 迁入 Plugin v2) | `bootstrap.rs` `with_initial_effort` + `ModelRoutingPlugin::from_zhuye_config`(`bootstrap_plugins_v2` / `reload_plugins_v2`) | 配置初始思考强度与 effort/complexity→模型分级生效;`/plugins` 可禁用(H9) |
| Model Routing Plugin v2 + Smart Switch 钱包配额(指针 e8b04b3 批) | `zhuye-model-routing` + `bootstrap_wiring::build_quota_tracker`(9 类钱包 `QuotaSource`)+ `SmartSwitchController` 轮询 + `views/routing_status.rs` + `tui/conversion.rs` | HTTP 402 钱包耗尽触发 failover(H8);组耗尽 `GroupDrained` 告警且恢复后可重告警;钱包模式 `QuotaExhausted` 省略 `0/0 tokens`;`/status` 展示 `routing:` 状态行(S10) |
| `AGENTS.md` / `CrossSessionRecall` / 自定义命令与后台驱动(指针 e8b04b3 批) | `bootstrap.rs` / `bootstrap_wiring.rs`(`AgentsMdHook` / `CrossSessionRecallHook` / `register_user_commands` / `CronTool` + `spawn_cron_driver` / `wire_goal_queue_plugin` / `ActivityLogger` `pump_events` / `spawn_memory_consolidation_task` / `spawn_autopilot_driver` / `TaskManager::with_hook_engine` / `.zhuye/permissions.toml` / `apply_active_tool_filter` / `.agents/skills` / `effective_context_window_overrides`) | `AGENTS.md` 注入与关闭(W18);`.zhuye/commands/*.md` 注册与热重载刷新(W19);`--full-auto` 进入 `[bubble]`(B16);`/compact <focus>` 传入指示(S9) |
| 配置热重载全量对齐(指针 e8b04b3 批) | `config_reload.rs`(`ConfigReloadDeps` + `CancellationToken`) | 重载同步重新挂载 `ModelRoutingPlugin`、刷新 `composer.set_plugin_commands`、`mcp_manager.reload`、`apply_coordinator_from_config`、`apply_hook_toggles`、预算/迭代/子代理表/保温/窗口覆盖与默认模型切换(单测锚定) |
| CLI 并发锁与 Trace 自定义目录(指针 e8b04b3 批) | `cli/preference.rs`(`zhuye_memory::update_preferences`)+ `cli/traces.rs` & `picker/traces_overlay.rs`(`traces_dir_from_config`) | `preference` 写改跨进程文件锁;`traces ls/show/spans` 与 `/traces` 遵循 `[telemetry].dir`(C16 + 单测) |
| tool-defer 门控 + models.dev 目录刷新(同批补缺口) | `cfg.tool_defer_enabled = gates.tool_defer` + `zhuye_llm::refresh_if_stale` 后台任务 | 显式启用 tool-defer 插件不再落空;`/model` 清单窗口/档位信息按 TTL 保鲜(mock / `ZHUYE_MODELS_DEV_REFRESH=0` 跳过) |
| MCP 注册竞态收拢 + 热重载重建守卫(指针 e5079d9 / df4081d 镜像) | `bootstrap_wiring.rs::sync_mcp_server_tools`(串行循环对账)+ `config_reload.rs::registry_cfg_changed` 守卫(单测锚定) | 启动与 list_changed 并发不再复活已下线工具;改 `[hooks]` 等无关段不再空重建连接池 |
| 子代理 `call_<role>` | `bootstrap_wiring.rs:498-586`(`build_m5` / `CallSubAgentTool`) | `/subagents` 面板 + `[子代理 <role>]` 通知 |
| MCP 资源 / Prompts 工具 | `bootstrap.rs:549-564` | `/mcp` 面板 |
| Plan 工具组(由 `plan-mode` 插件门控,指针 `2b723bc2`) | 随 `register_builtin_tools_with_gates` 按 `PluginProfile` 注册(`bootstrap.rs`),启用态经 `plan-mode` 插件挂载 | Plan 审批条 + `.zhuye/plan/*.md`;禁用态启动 `--plan-mode` fail-closed 且无 `PlanWrite`/`ExitPlanMode` |
| LSP 工具 | `bootstrap_wiring.rs:810+`(`bootstrap_lsp`) | `LSP server 'x' started` 通知 |
| 插件能力与预设(`PluginProfile`,指针 `2b723bc2`) | `bootstrap.rs`(`CliPluginOverrides` + `watcher_seed_config` + `bootstrap_plugins_v2`) + `bootstrap_wiring.rs::build_side_channel_factory`(委托 `zhuye_session`) + `picker/plugin_overlay.rs` + `tui/overlay.rs`(`ActivePromptPolicySnapshot`) + `tui/conversion.rs`(`PluginsConfigured`/`PluginState`) + `tui/slash_exec.rs`(`/status`/`/goal`) | `Plugin 'x' loaded (…)` 通知、`🔌 插件状态` Notice、`/plugin` 浮层列 `Builtin Bundled Plugins` + `profile=...`、`/status` 展示 `plugins: profile=...`、`--disable-plugin`/`--plugin-profile` 热重载不丢失 |
| Telemetry | `bootstrap_wiring.rs:75-129` | `~/.zhuye/traces/` 产物 + `traces spans` |
| 压缩 | `bootstrap.rs` + `zhuye-compact` | `🗜 已压缩上下文:…` 通知 |
| 权限模式 | `Op::CyclePermissionMode` | HUD `[prompt]` / `[plan]` 段 |
| 子代理审批来源(指针 e790f44c) | `tui/conversion.rs` `ApprovalRequest` → `PendingApproval.source_role` / `source_session_id` + `views/interaction_widgets.rs` | 审批条「来源: 子代理 <role> · <会话前 8 位>」;通知摘要带「子代理 <role>:」 |
| 工具参数流(`ToolCallArgsDelta`) | `tui/conversion.rs` + `adapter.rs` | 调用行参数摘要 `✓ glob (…) · *.rs` |
| 会话恢复回放(任意日期 + 轮转副本 + 双 id) | `resume.rs::replay_all`(:32,`zhuye_rollout::reader::replay`) | 旧日期会话 `--resume` 历史回填 + 续写原文件(P8);按内部 session id 恢复(P9) |
| 路由事件(failover / 冷却 / 跨模型降级) | `tui/conversion.rs` + `views/routing_status.rs` | `↻ 路由切换 · main: …` / `↘ 模型降级 · …` 通知行 |
| 目标模式状态快照 | `tui/mod.rs`(`AgentThread::goal_snapshot`) | `/goal` 无参 → `目标模式 · 进行中` + 进度行 |
| provider 模型清单 + 免费判定 | `zhuye_config::fetch_catalog` + `zhuye_llm::model_catalog` | `/model` 无参 → 清单行 + `免费` / `免费?` 标记 |
| 配置热重载 | `zhuye_config::ConfigWatcher` + `config_reload.rs` | `🔄 配置已重载(…)· 变更段: …` 通知行 |
| 分析遥测(OTLP) | `logging.rs`(`zhuye_config::init_exporter`) | `[analytics] enabled=true` → OTLP span 导出 |
| LSP 诊断 | `zhuye_lsp::DiagnosticRegistry` | `/lsp` → `诊断文档: N · 诊断条数: M` |
| Agent 待办清单 | `AgentConfig::todos_slot` | `/todo` → `N 项(✅ … 完成 · 🔄 … 进行中 · ⬜ … 待办)` |
| MCP 精选目录 | `zhuye_mcp::curated_catalog` | `/mcp` overlay 的 `Curated catalog` 段 + 安装片段 |
| 目标模式校验 / 预算 | `zhuye_goal` + `Op::EnterGoalMode` + `apply_zhuye_config` 的 `[goal].max_turns` | `/goal <目标> --verify <cmd> --budget <n>`;无 `--budget` 时 `/goal` 显示「不设上限」(不再套 500_000 默认预算);连续无工具进展显示停滞计数;停机原因经 `EventMsg::Error`(`GOAL_BUDGET_EXCEEDED` / `GOAL_BLOCKED` / `GOAL_NO_PROGRESS`) |
| OS 级沙箱状态 | `zhuye_sandbox::OsSandbox::status_line` | `/status` 的 `sandbox:` 段 |
| 终端通知开关 / 通道 | `zhuye_config::TuiNotificationsSection` | `[notifications.tui]` 的 `enabled` / `on_*` / `channels` 真正生效 |
| 挂起交互了结(InteractionResolved,v1.12) | `tui/conversion.rs` + `adapter.rs`(五类挂起态按 id 清理) | TTL 过期 / 取消 / 中断 → 弹条清理 + `⚠ <类别>已…` 通知行;用户应答(Answered)静默幂等 |
| 上下文组成(ContextComposition,v1.12) | `tui/conversion.rs` + `adapter.rs`(入 `context_usage.composition`)+ `statusline::format_composition` | `/status` 的 `context composition:` 段(六类 snake_case 分解;引擎组成无变化时省略不发) |
| 子代理会话血缘(v1.12) | `bootstrap_wiring.rs::build_m5`(`set_rollout_base` / `set_workspace`) | 子会话独立 JSONL(`parent_session_id`)+ `session ls` 的 `↳` 行 + `session show` 的 `Parent:` 行 + 父 Fork 回填 `child_session_id`(W14) |
| Background Watch 后台监控(d3a8be1) | `bootstrap.rs`(`BackgroundWatchPlugin::with_policy`)+ `conversion.rs` / `adapter.rs` / `tui/mod.rs` / `views/tasks_pager.rs` | `bash(run_in_background=true)` 进度/终态 Notice + 空闲自动唤醒 + `background_wait`/`background_kill` + `/ps` / `/stop` / `/clean` / `/tasks` `Background` 分区 / `/status` `background: watch=…` |
| Side-Channel 旁路驱动(d3a8be1) | `bootstrap_wiring.rs::build_side_channel_factory` + `bootstrap.rs` + `tui/mod.rs` | `/side <msg>` / `/btw <msg>` 派发 `Op::StartSideChannel`,独立 `SideChannelDriver` 不写主 rollout 并在对话流推 `[旁路 agent 启动/完成]` Notice |
| Coordinator 便笺注入(引擎 `[coordinator]`) | `bootstrap_wiring.rs::apply_coordinator_from_config`(`upsert_section("Coordinator")` + `WriteNote`/`ReadNotes` 注册;`ZHUYE_COORDINATOR_MODE` env 或 `[coordinator].enabled`) | e2e-gateway `coordinator_scratchpad` 场景:✓ WriteNote / ✓ ReadNotes 写读闭环 + 便笺内容回流屏面;孤儿 `/tmp/zhuye-<pid>` 由套件收尾清扫兜底(D20,U10–U12) |
| 恢复/审批上下文补齐(d3a8be1) | `bootstrap.rs`(`with_approval_context` / `last_prompt_snapshot` / `recovered_tool_executions` / `unsettled_inputs`) | 父子共享 `ApprovalContext`;恢复时激活 Prompt Snapshot、恢复未决工具对账并对异常退出遗留输入弹出启动提醒 |

---

## 5. 已知产品限制(测试断言当前行为,防退化)

- **尚余 9 条占位 slash 命令**:`/experimental` `/approve` `/import` `/app`
  `/pets` `/pet` `/logout` `/feedback` `/debug-m-drop` `/debug-m-update` 在当前构建
  尚未接入分发(统一回显「尚未接入分发」);其余 S6、D 类及 `/memories`/`/agent`/
  `/debug-config`/`/title` 命令均已转正接线。
- **9 个新增弹层已全面接线可达**(O11 已转为正向打开 + D5 吞键 + `Esc` 关闭验证;
  `/fork` 有历史后亦可直接打开选择器)。
- **`/theme` `/keymap` `/statusline` 配置持久化仍为内存会话态**
  (只回写内存态并提示「仅当前会话生效，display only」，Phase 3b 不假写盘)。
- **feature flag 恒全关**(`crate_stubs/features.rs:22-31`):17 个 flag 的
  `is_enabled` 恒 `false`,且**没有任何切换途径**(不读 config / env / CLI)。
- **`crate_stubs/` 桩族(`login.rs` / `cloud_config.rs` / `models_manager.rs` /
  `connectors.rs` / `core_plugins.rs`)都是桩**:鉴权只有 API key 一条路径。
- **`tui_core/chatwidget/` 整体不可达**:live TUI 只用 `tui_core` 的呈现
  原语;模型弹窗 / service tier / onboarding 都在未接线路径上。
  `tui_core/app.rs:1-5` 自述是「桩」。
- **鼠标支持为 opt-in**(F49,`ZHUYE_TUI_MOUSE` / `[tui] mouse` 配置,默认
  关):开启后滚轮/点击事件经 `handle_event` 消费;默认态鼠标序列无副作用
  (O12 反向门禁锁定)。正向交互用例未设(哑 pty 无法开启捕获后仍可靠注入)。
- **行首空格严格不解析命令(Q2b 收严)**:原 legacy 通道 `trim()` 导致的
  `" /clear"` 被误解析为命令问题已修复;`parse_slash` 与 composer 统一禁止对前导空白做
  命令解析,行首含空格(包括 `" /clear"`、`" /not-a-real-command"`)一律按普通用户输入提交
  (`test_slash.py` S7/S8、live F35/F36 同步锁定)。
- **`/prompt`** 打开提示词选择器，支持键盘选择、保存默认及 `list` / `reload` / `default` / `auto` / `use` 命令。
- **`--resume` 只认完整 UUID**:3 字符或 8 字符前缀都报 `invalid thread id
  … invalid length`;前缀解析只在 headless `session show` 里有(W7 锁定)。
  → **已修**:TUI 侧 `--resume` 支持唯一前缀(≥4 位,语义与 `session show`
  对齐),过短前缀仍拒绝并提示「前缀过短」;唯一前缀命中后回放既往消息
  (W7b),跨天会话也照常回放(W7c)。
- **`--resume` 只扫近 3 天的日期桶**:`reader::replay` 用
  `Utc::now() - days(0..3)` 拼路径,3 天以上前创建的会话回放为空 ——
  续作「成功」但历史静默丢失;轮转副本(`<id>.N.jsonl`)也不参与合并。
  → **已修**:先由本仓库维护全盘扫描 workaround;submodule `e4560bc` 起
  共享 `reader::replay` 具备同等定位能力(任意日期桶 + 轮转副本合并 +
  文件名/内部 id 双入口),workaround 已删除、消费点回归共享实现
  (P8、P9),恢复后的写入也续写原日期目录的原文件(writer 侧同步修复)。
- **Shift+Tab 是三段工作模式循环**(Auto → Prompt(Ask) → Plan → Auto,
  核心 81776217 起,见 §6 D11;K1 锁定)。
- **坏 `config.toml` 静默回落默认配置**:解析失败无任何用户可见告警,
  TUI 照常启动(W9 锁定「不崩」,见 §6 D9)。
  → **已修**:bootstrap 启动前显式体检 config.toml,解析失败即在终端打印
  `⚠ 警告:<路径> 解析失败(...)`,同时仍回落默认配置不挡启动(W9)。

---

## 6. 已知缺陷

| # | 缺陷 | 证据 | 状态 |
|---|---|---|---|
| D1 | **`session show` 对真实会话的消息预览恒为空**:`preview_message_body` 只认 `content` 为字符串 / `{text}` 对象,认不出 v1.2 起的 **ContentBlock 数组**形态 —— 而那正是引擎的实际落盘形态 | `crates/zhuye-cli/src/cli/session.rs:686`(修复前) | **已修**(`crates/zhuye-cli/src/cli/session.rs:686-713` + 4 条单测)。同款缺陷在 submodule `zhuye-cli` 亦存在,未同步修复 |
| D2 | ~~**未知 slash 命令的拒绝提示被丢弃**~~:`chat_composer.rs` 发出的 `AppEvent::InsertHistoryCell("Unrecognized command '/x'")` 曾被 `ComposerInput::handle_app_events` 丢弃,主循环也从未提取提示 | `tui_core/public_widgets/composer_input.rs`、`tui/key_router.rs` | **已修**:新增 `ComposerInput::take_notices()` 排空内部 info cell 并由 `flush_composer_notices` 注入主历史 Notice(`test_slash.py` S1/S2 与 live F31 已转为验证 Notice 提示) |
| D3 | ~~**`TurnAborted` 与 `TurnComplete` 折叠**~~:协议两者曾都映射 `UiEventKind::TurnCompleted`,屏幕无法区分「正常结束」与「被 Esc/Ctrl-C 中断」,且遗漏清理 `plan_approval`/`plan_enter_request` | `tui/conversion.rs`、`adapter.rs` | **已修**:拆出独立 `UiEventKind::TurnAborted { reason }`,写明显区别于正常结束的 `⏹ 回合已中止` Notice 并调用 `PendingInteractions::clear_on_turn_aborted()` 清理全部五类挂起交互(`conversion.rs` + `adapter.rs` 单测回归) |
| D4 | **部分协议事件静默忽略**:`PermissionBubble` 与 `CollabMessage` 已在 `611b20c` 接入为 Notice 行;`McpToolInvoked` 已有独立视觉臂;`ToolExecutionRequest` 与 `ShutdownComplete` 在 `convert_event` 里有意返回 `None`(另有 `SideChannelStatus`、`TaskBudgetSnapshot`、`SubmissionClosed` 属查询应答 / 遥测 / serve 专用忽略) | `tui/conversion.rs` | **部分已修**(仅保留非消费事件) |
| D5 | ~~**picker 的 `Nop` 键位不吞键**~~:在 image/keymap/statusline/theme/skills_hub 等 picker 里按 `j`/`k`/`Enter` 会穿透进 composer 且裸 `Tab` 劫持 `statusline_picker` | `tui/key_router.rs` | **已修**:重构为严格五层路由,`LocalOverlay` 先于裸 `Tab` 且全部居中 picker 在 `Action::Nop` 时统一 `return Ok(false)` 吞键(`key_router.rs` 覆盖 8 个 picker 与 `statusline_picker` `Tab` 的直接 Rust 单测全绿) |
| D6 | **`ZHUYE_TUI_UPDATE_CHECK` 无人读取**:旧 harness 设它以屏蔽启动期更新探测,但本 fork 的 `update_action.rs:29-33` 恒返回 `None` | `crates/zhuye-cli/src/tui_core/update_action.rs:29-33` | 未修(记录)。无害,但属残留 |
| D7 | **mock provider 一次提交触发多次模型调用**:实测 4 次,导致脚本行与最终落盘的 assistant 消息不是一一对应 | `zhuye-agent/crates/abilities/llm/src/providers/mock.rs` | 引擎侧行为,记录 |
| D8 | **`Ctrl+Shift+D` 快捷键在真实终端不可达**:终端无法区分 Ctrl+D 与 Ctrl+Shift+D(同为字节 `0x04`),crossterm 把 `0x04` 解析成 `Char('d') + CONTROL`(**不带 SHIFT**),而 `keymap.rs` 的 `OpenDiff` 分支要求 `CONTROL|SHIFT` —— 该分支永远命中不了,实际落到 `Ctrl+D → Exit` | `crates/zhuye-cli/src/term/keymap.rs:88-94`(要求 SHIFT)vs `:60-65`(Ctrl+D 排除 SHIFT);实测见 `test_overlay.py::test_ctrl_shift_d_is_unreachable_from_a_terminal` | 未修(记录)。diff overlay 的实际入口只有 `/diff` |
| D9 | ~~**坏 `config.toml` 静默回落**~~:`this is [ not valid toml {{{` 这类非法内容不产生任何用户可见告警,TUI 以默认配置照常启动 —— 用户改了配置却不生效时无从得知 | W9 实证(2026-10):进程存活、无 panic、raw 无 config 相关输出 | **已修**:bootstrap 启动前显式体检 config.toml,解析失败在终端打印 `⚠ 警告:<路径> 解析失败(...)`,仍回落默认配置不挡启动 |
| D10 | **busy 窗口内的 composer 提交被吞且草稿保留**:回合进行中按 Enter,提交内容不上传也不清框;`/loop stop` 在迭代 busy 窗口内提交即失效,且残留草稿会污染后续输入(与 `/loop` 的自动提交叠加尤其明显) | W5 调试实证(2026-10):第 2 轮触发后立刻 stop 无效,拖到空闲窗口才生效;残留草稿使后续 stop 拼成非法命令 | 未修(记录) |
| D11 | ~~**Shift+Tab 权限模式循环与注释不符**~~:`keymap.rs` 注释宣称五模式循环,旧实测 HUD 可见循环只有三态 Auto → AcceptEdits → Plan → Auto,Prompt / Bypass 到不了 | K1 实证(2026-10):连续 6 次 Shift+Tab 交替出现 `[accept_edits]`/`[plan]`/无标记 | **已对齐**:核心 81776217 起三段工作模式,轮换即 Auto → Prompt(Ask)→ Plan → Auto(`next_in_ui_cycle`),accept_edits/deny/bubble/bypass 弃用、不进循环;CLI 侧注释与 `/mode` 帮助同步(b905335),K1 锚点已更新 |
| D12 | **整段输入(paste-burst)会丢字符**:一次 `write` 写入的连续按键被当作 bracketed paste 处理,部分字符被吞 —— 实测 `/demo:hello` → `/emo:hello`、`/plugin` → `/lugin`,表现为 slash 弹窗不弹、命令不被识别 | G 组实证(2026-10):`test_plugin.py` 的 G2/G3/G4 在整组跑时**间歇**失败(单跑恒过),屏上可见缺字;与 submodule 升级无关(升级前后各复现一次,基线代码同样复现) | 未修(记录)。测试侧规避:分两段写入 + `_pump` 让出(G2/G3/G4 已按此改);产品侧 paste-burst 的字符丢弃待定 |
| D13 | **满载下 Ctrl+G 按键间歇丢失**:套件满载连续跑时 `ctrl+g`(0x07)偶发未被处理 —— 编辑器未拉起、无任何通知、composer 草稿原样保留;单跑稳定复现不了 | K3 / K3b 实证(2026-10-27,合并 submodule `e4560bc` 后):全套件跑复现 2 次(K3+K3b 同批)+ 单跑复现 1 次,随后单跑连 7 次全过;失败批次均在 7 分钟连续 pty 压测的高负载窗口。 ede1639 长驻阻塞读取任务事件循环下出现,基线(每轮 spawn poll 任务)同批次未复现 | 未修(记录)。疑与高负载下 fork 版 crossterm poll/read 或输入通道交接时序有关;复现率低,先挂观察 |
| D15 | **checkpoint 前缀随 submodule 收编统一,旧 tag 失联**:`9332aa9` 把 checkpoint 实现收编进 `zhuye_git::checkpoint`,前缀统一为引擎侧的 `zhuye-checkpoint:` / `zhuye-cp/`(`checkpoint.rs:28-31`);`/checkpoint` 列表按该前缀过滤,**develop 接线前**创建的历史 checkpoint 不再显示、也无法 rewind(提交仍在仓库里,手工 `git reset` 可达) | `zhuye-agent/crates/resources/git/src/checkpoint.rs:28-31`;`git tag` 可对照新前缀 `zhuye-cp/` 排查历史失联旧 tag | 未修(记录)。更名是 submodule 的既定口径(烛夜更名),属一次性迁移代价 |
| D14 | **套件入口二进制新鲜度缺陷(假绿通道)**:`run_all.sh` / `functional/run.sh` 旧写法「release 二进制不存在才构建」,submodule 指针升级后旧二进制继续冒充新行为 —— v0.1.8 升级实证:本地与 CI macos job 全绿,唯 ubuntu(缓存冷、真重建)暴露行为回归 | `tests/run_all.sh:29-33`(修复前);复盘见 §T 组 mock 语义段 | **已修**:入口统一 `ensure_release_binary`(tests/lib.sh),每次 `cargo build --release --locked` 增量校验;外部 `ZHUYE_CLI_BIN` 覆盖时旁路信任 |
| D16 | ~~**MCP elicitation 无交互面,请求即时取消**~~:原宿主装配侧在无交互表单 UI 时按 fail-closed 立即 `cancel` 回执并仅打印 Notice | `bootstrap_wiring.rs`(Elicitation 臂)+ `views/interaction_widgets.rs` + `tui/key_router.rs` | **已修**(指针 `611b20c`):在发事件前先登记 `factory.approval_context().mcp_elicitations` 并配 `ZHUYE_MCP_ELICITATION_TTL_SECS`(默认 300s)超时 fail-closed `cancel`,TUI 补齐 `McpElicitationPendingState` 与 `Link`/`Form` 交互弹窗并回执 `Op::McpElicitationResponse`(单测锚定) |
| D17 | **resume 回填历史被 banner 点阵画挤出 34 行视口,首行历史假红**:恢复屏幕总高 = 回填历史 + 雄鸡点阵画(14 行)+ banner + composer ≈ 35 行 > 夹具 110×34,顶部用户消息行滚出屏顶 —— `test_session.py` 的 P3/P4/P8/P9 四条 resume 回填断言(断言用户消息在屏上)恒红;2026-11-28 定位:回填数据链路(preload/coalesce/渲染)完好,纯属视口高度问题,与 submodule 指针无关(新旧指针 A/B 同样失败) | 76667d4 提交信息「功能覆盖层 228 通过 + 4 失败为既有 banner 视口问题」;逐行屏幕 dump:第 0 行为用户单元尾随空行,第 1 行起为 assistant 行;engine 分片落盘 + `coalesce_turn_messages` 使同回合多条模型回复拼为一条长 assistant 行(引擎 D7),较旧行为多 3 行 | **已修**:恢复场景(-c / `--resume` 有回填历史,`prior_messages` 非空)收起点阵画 —— 恢复屏幕属于历史,点阵画是首屏装饰;全新启动 banner 照常(B1 / B2 / B2a 锚定不受影响)。P3 / P4 / P8 / P9 转绿,功能覆盖层回到全绿(`tui/mod.rs` banner push 加 `prior_messages.is_empty()` 条件,注释含修复说明) |
| D18 | **e2e 驱动 `TuiDriver.turn()` 单帧快拍误判收尾**:assistant 消息按逐模型调用落盘(见引擎侧 D7 的落盘面),回合中段 `count > baseline` 早已成立;「屏幕无 spinner」的单帧快拍在慢机上与弹窗处理 / 渲染错帧时提前返回 —— e2e-gateway 门禁(ubuntu)首跑 `plan_revise` 第二回合在「弹窗已按 `1` 但审批未处理完、`write b.txt` 未执行」时被判收尾,批准与落盘两条断言双失败;macOS / Windows 快机 0.4s 内整回合完成,窗口被掩盖 | 7779c13 CI run 46429438146 ubuntu `functional suite (ubuntu)` 的 `Run e2e-gateway suite` 步骤;本地会话 JSONL 实证:turn 2 的 `ExitPlanMode` assistant 消息先于审批入盘 | **已修**:`live/cli_e2e_lib.py` 的 `turn()` / `wait_idle()` 收尾判定加两重守卫 —— ① 屏上有待决交互弹窗(plan / 审批 / 提问锚点)一律不判收尾;② 收尾候选静置 0.6s 后二次确认(仍不忙、无弹窗、静置窗内无新落盘)才返回。回归单测 `test_pty_helpers.py` U9a / U9b / U9c(变异验证:旧判据下 U9b / U9c 恒红)。同批修 `cli_e2e.sh` 失败细节被 `tcase` 吞进 /dev/null 的可观测性问题(细节改打 stderr) |
| D19 | **`zhuye-core` 后台任务进程组终止在 macOS 上不生效**:`background_tasks::spawn_command_tests::{session_cancel_kills_running_task, session_cancel_kills_background_descendants}` 两条恒红 —— 取消会话后后台 shell 未被终止(`取消后任务未终止`),其后代进程仍继续写文件(`assertion failed: !escaped.exists()`)。**非本次升级引入**:在 submodule **旧指针 `611b20c`** 的独立 worktree 跑同组测试,得到**完全相同的两条失败**(246 passed / 2 failed 中的同两项);`background_tasks.rs` 在 `611b20c..7157b5d2` 四提交区间内**零改动** | `zhuye-agent/crates/runtime/core/src/background_tasks.rs`（原 `zhuye-core` 目录）;A/B 复现:submodule 旧指针 worktree(`git worktree add /tmp/zy-old 611b20c`)跑 `cargo test -p zhuye-core --lib background_tasks` → `7 passed; 2 failed`(同两项) | **未修**(记录)。归因为 submodule 侧 macOS 进程组/`kill` 语义问题;`zhuye-agent/` 是只读消费边界,**不在本仓修改**。影响面:仅引擎内后台命令的取消终止路径,TUI 侧「后台任务取消」依赖引擎行为。补救路径:上游修好后随下次 submodule 升级自动转绿;在此之前本仓不因该失败阻断合流(与 D12 / D13 等既有平台耦合项同口径) |
| D20 | **引擎 coordinator 便笺目录 `/tmp/zhuye-<pid>` 只建不删,孤儿累积**:`[coordinator] enabled` 下 `ensure_scratchpad` 在 `/tmp/zhuye-<pid>/<sanitized-cwd>/<session_id>/scratchpad` 建目录(前缀写死 `/tmp`,不随 `TMPDIR`),全引擎无任何删除逻辑;读取方永远按「当前进程 pid」拼路径(`build_scratchpad_path`),属主进程一退出这份目录就再无人能访问。实测本机累积 312 个(约 200 个来自引擎 pytest/Rust 测试,其余来自 Desktop 测试与双轨套件;内含文件全是测试夹具 `outside.md` / `inside.md` / `coord-plan.md`)。变异验证期间还实证 pid 复用盲区:死目录的 pid 被新进程(Siri 服务)复用时 kill -0 成功,「存活即保留」的保守规则认不出它,只能手工判认后删除 | `zhuye-agent/crates/orchestration/task/src/coordinator.rs`（原 `zhuye-task` 目录）;引擎 Rust/pytest 与 Desktop 测试未清残留 | **本仓侧已缓解**:双轨套件收尾清扫钩子(`tests/lib.sh` U10–U12 + `cli_e2e.sh` 先清后验 tcase)让本仓套件不再累积;产品级修复(会话退出时清理 / 启动时 GC 死 pid)归引擎侧,随上游升级跟进 |
| D21 | **macOS CI 功能覆盖层 15 条恒红:回合收尾永不发生**(2026-12-12):`functional suite (macos)` 在 runner 镜像 `20261207.0896`(macOS 15.8.3)上恒失败 —— 15 条用例(T 组 / P 组 / W 组 / G 组 / K 组 / S 组 / H 组各若干)全部卡在「回合收尾(spinner 消失)」超时;同代码在镜像 `20260824.0482`(macOS 15.7.9)、ubuntu、windows 全绿。**根因**:沙箱隔离 `HOME` 后,rustup 代理(`cargo` binstub)的 `RUSTUP_HOME`(默认 `$HOME/.rustup`,随 HOME 一起被隔离)里找不到已装 toolchain,于是**联网自动安装**;该下载在 15.8.3 上**永久挂起**(卡在 "downloading 6 components",原生栈显示 rustup 主线程 `__psynch_cvwait` + tokio worker `kevent`),`verification` Stop hook 的 `cargo test` 子进程永不退出 → `Stop` hook dispatch 永不返回 → `TurnComplete` 永不发出 → spinner 不消失。定位证据:instrumented probe 的最后一个标记是 "before Stop hook dispatch";`ps` 见 `cargo test` 子进程;A/B 对照 —— 补 `RUSTUP_HOME=<宿主真实路径>` 后 15.8.3 **秒退**,输出与 15.7.9 结束态逐字相同 | `tests/functional/tui_pty.py::Sandbox.env()`;引擎侧 `zhuye-agent/crates/abilities/hooks/src/builtins/verification.rs`(Stop hook 跑 `sh -c "cargo test"`,5 分钟超时);两镜像 rustup 版本相同(1.29.1),差异只在下载路径 | **已修**(测试设施侧):`Sandbox.env()` 加两道保险 —— ① `RUSTUP_HOME`/`CARGO_HOME` 指回宿主真实路径(仅当目录确实存在),已装 toolchain 立即可见,代理不再触发自动安装;② `RUSTUP_AUTO_INSTALL=0` 兜底,万一仍找不到 toolchain 则**立即报错退出**而非联网下载,杜绝「子进程永久挂起」拖死回合。产品侧**不改**:`verification` Stop hook 默认开启是**既定契约**(README「为什么要换到空目录」明写),引擎 `exec` 侧同口径;回归单测 `test_pty_helpers.py` U3b / U3c(变异验证:摘掉 `RUSTUP_AUTO_INSTALL` 即红) |
| D22 | **CI `test` job 的 `mcp_integration` 用例恒红**(2026-12-12 起 ubuntu / macOS 持续失败):`zhuye-agent/crates/runtime/exec/tests/mcp_integration.rs` 的 `manager_start_server_real_subprocess` 要起一个真的 mock MCP server 子进程,二进制路径按 **submodule 自己的 workspace root** 推算(`zhuye-agent/target/<profile>/mock_mcp_server`)。但本仓构建产物落在**外层** `target/`(嵌套 workspace 下外层才是构建根),外层构建不会在 submodule target 目录留下该二进制 —— 用例的兜底逻辑本会自行 `cargo build` 一次,然而它用的包名 `zhuye-mcp` 在 submodule 2026-11 的 crate 去前缀重构后已改名为 `mcp`,构建必然失败(`package ID specification 'zhuye-mcp' did not match any packages`),子进程 spawn 报 `NotFound` → `mock server should start` panic | `zhuye-agent/crates/runtime/exec/tests/mcp_integration.rs`(`mock_binary_path()` / `build_mock_server()`);上游 `origin/main` 同一处**未修** | **已修**(本仓 CI 侧,不改 submodule):`test` job 在 `cargo test` 前加一步预构建 —— 在 `zhuye-agent/` 目录内用**正确**包名 `cargo build --locked -p mcp --bin mock_mcp_server`,产物正好落在用例查找的路径上,用例直接命中已存在二进制,不必走已失效的兜底路径。实测:清空两个 target 目录下的 `mock_mcp_server` 后按 CI 顺序跑,`cargo test --workspace --locked --all-targets` → rc=0(此前 8 passed / 1 failed)。**注**:命令必须单行写完且不含 shell 专有语法(Windows runner 默认 shell 是 PowerShell) |
| D23 | **submodule `core` 的 `session_stream_events_have_monotonic_seq` 偶发红**(CI 负载下 flaky):用例要求 3s 内收到 `SessionConfigured` 与 `ShutdownComplete` 两条赋号事件,实测偶发只收到 1 条(`至少应收到…实际 1`)—— 纯**时序敏感**断言,非逻辑错误。跨 run 观测:同代码 `a8a51e3` / `0d74c27` / `89117f3` 三次均 ok,`bc54a4a` 一次 FAILED;本地连跑 5 次全 ok | `zhuye-agent/crates/runtime/core/tests/session_events.rs:334`(3s deadline + `stamped_seen >= 2` 断言);失败发生在 submodule crate 内,本仓改动**零 submodule 代码**(`git diff a8a51e3..HEAD --name-only` 全为 `tests/` + `.github/`) | **本仓侧已缓解**(2026-12-13)。仍属 submodule 侧 flaky(与 D12 / D13 / D19 同口径:submodule 是只读消费边界,不在本仓修改),**根治归上游**(放宽 3s deadline 或改用「收到终态即止」的信号量判定)。本仓缓解手段:CI `test` job 改用 `cargo nextest --profile ci`,`[profile.ci]` 配 `retries = 2` + `final-status = "pass"`(见 `.config/nextest.toml`)—— 时序抖动重试通过即转绿,**恒定失败的用例三次全红仍判红**,不掩盖真实缺陷。附带收益:nextest 每用例独立进程,消除同二进制内用例间状态污染 |
| D24 | **Windows `test (windows)` 恒红:panic 恢复序列在 WinAPI 分支报错**(2026-12-13):`term::terminal::screen_reader_flag_tests::panic_restore_sequence_covers_raw_mode_and_alt_screen` 在 Windows runner 上 panic —— `write restore: Custom { kind: Other, error: "Initial console modes not set" }`。**根因**:`write_panic_restore_sequences` 用 `crossterm::queue!` 写恢复序列,而 crossterm 在 Windows 上对 `DisableMouseCapture` 走 WinAPI 分支(`Command::execute_winapi`),该实现先读回「原始控制台模式」(`ORIGINAL_CONSOLE_MODE`)—— 该值**只在 `EnableMouseCapture` 被调用过时才初始化**;恢复路径往往发生在「鼠标捕获从未启用」场景,于是 crossterm 直接报错,`?` 把错误向上传播,**整条恢复序列写不出去**(终端停留在 raw mode / 备屏残态)。**引入于** `57c859b perf(term)`(panic 恢复钩子) | CI run 49051498616 `test (windows)`:`test result: FAILED. 1655 passed; 1 failed`(同一条);crossterm fork `src/event/sys/windows.rs:44-48` `disable_mouse_capture()` 读 `original_console_mode()?` 抛 `Initial console modes not set` | **已修**:恢复序列改为**手写 ANSI 字节**(不经 crossterm 平台分派)—— 备屏 `?1049l` / 鼠标 `?1006l ?1015l ?1003l ?1002l ?1000l`(逐条对齐 crossterm `DisableMouseCapture::write_ansi`) / 粘贴 `?2004l` / 光标 `?25h` / 滚动区 `?r`。语义仍是「尽力复位」:任何一条失败都不中断其余复位动作。回归单测 ×3(逐条对齐五序列 / `mouse=false` 时不得多发鼠标序列 / 四种 flag 组合均不得返回错误),变异验证:摘掉任一序列即翻红。**注**:crossterm fork 是只读依赖,不修改上游 |
| D25 | **Windows `functional suite (windows)` 在 ConPTY 步骤无限期挂死**(2026-12-13):该步骤自 `01:31:29Z` 起 in_progress 超过 3 小时,workflow 整体判红且不释放 runner。**根因**:`tests/conpty.py` 用 `PtyProcess.read()` 读 pty 输出 —— pywinpty 的 `read()` 是**阻塞**调用(底层 socket 无超时),一旦 TUI 不再产生输出就永远挂着;而调用方把超时判断写在 `while time.monotonic() < deadline:` 里,**该判断永远轮不到执行**,死锁在 `read()` 内部。对照:同一提交在 `bb50d98` 上该步骤 2 秒跑完(`completed success`),说明是读侧超时缺失 + 某次 TUI 静默的组合触发 | CI run 49051498616 / 49051710692 的 `functional suite (windows)` job:step 10 `Run Windows ConPTY suite` 长期 `in_progress`;pywinpty 3.1.2 `winpty/ptyprocess.py:181-208` `read()` → `self.fileobj.recv(size)` 无超时 | **已修**(测试设施侧):新增 `_read_nonblocking(process, timeout)`,直接对 `process.fileobj` 设 socket 超时后 `recv`,超时按「本轮没读到」返回空串,调用方自己的 deadline 逻辑得以生效;三处读点全部改用。**注**:产品侧 TUI 静默的成因未定位(Windows runner 上无法本地复现),但测试设施不应因「对端没输出」而永久挂死 —— 超时后按既有失败信息退出(「ConPTY 30s 内未出现启动横幅关键内容」等),CI 判红而非挂死。**后续**(同一 run 49071642171):挂死修好后该步骤改为**快速失败**(`Ctrl+C 后 TUI 未在 10s 内退出`)—— 退出路径的期望与 2026-10-27 起的**忙态双击退出契约**(`term::keymap::exit_key_action`:busy 时首次 Ctrl+C → Interrupt,`QUIT_DOUBLE_PRESS_WINDOW = 1500ms` 内第二次 → Quit)不符:用例刚提交过提示词,回合仍在跑,单次 Ctrl+C 只发中断不退出。已改为按真实用户操作连发两次 Ctrl+C(间隔 400ms,远小于 1.5s 双击窗口) |
| D26 | **e2e-gateway 场景 `plugin_slash_and_gates` 在 ubuntu CI 假红:裸 `ESC` 与后续输入同批到达时,crossterm 把 ESC 当 Alt 序列前缀吞掉**(2026-12-13):`functional suite (ubuntu)` 的 `Run e2e-gateway suite` 步骤报 `plugin_slash_and_gates · 场景在时限内跑完` → `提示词未被提交(25s 内无输入回显或回合活动)`,屏幕尾部**全空**。**根因(测试设施侧)**:场景用 `driver.s.key("esc")` 关 `/plugin` 浮层,紧接 `driver.turn(<中文提示词>)` 提交下一轮;`key("esc")` 发的是**裸 `ESC` 单字节**。crossterm(`event/sys/unix/parse.rs`)的 ESC 分支里,`buffer[0] == ESC` 且 `buffer.len() >= 2` 时会把 `buffer[1]` 按 **`Alt+<key>`** 解析 —— **ESC 本身被吞**,后继字节的首字符也变成 Alt+字符。裸 ESC 与后续输入是否落在**同一次 pty read** 取决于 app 当时的调度:CI 负载高时 app 未被及时调度 → 二者合并成一次 read → 竞态必现(本地快机几乎撞不上,故「本地 0/4 复现、CI 必现」)。后果:① 浮层没关掉,留在屏幕上;② 紧随其后的提示词被浮层吞掉,回合永不开始 —— 25s 后快速失败。**实证**:把「Esc + 提示词」强制合并为一次 `os.write` 后,用**场景真实代码路径**复现出**逐字一致**的报错(`提示词未被提交(25s 内无输入回显或回合活动)` + 屏幕尾部全空 + 浮层仍在屏上) | CI run 49071642171 `functional suite (ubuntu)`:场景 `plugin_slash_and_gates` 从 `05:44:36` 启动、`05:45:04` 报失败(25s 全耗在快速失败阈值上);`tests/live/cli_e2e_scenarios/sc_plugins_cli.py:108`(`driver.s.key("esc")`)+ `:112`(紧随 `driver.turn(...)`);crossterm fork `src/event/sys/unix/parse.rs:84-138` ESC 分支(`buffer[1] == ESC` → 单个 `KeyCode::Esc`;否则 → `Alt+<key>`) | **已修**(测试设施侧):① `tests/functional/tui_pty.py` 的 `KEY_SEQS["esc"]` 改用 **`ESC ESC`**(终端的**字面 Escape 约定**)—— crossterm 遇 `buffer[1] == ESC` 直接产出**单个** `KeyCode::Esc`,既不吞 ESC 也不改写后继字节,竞态从根上消失;② 同批把 `cli_e2e_lib.py` 的「无回合活动」快速失败阈值 25s → 60s(`_NO_ACTIVITY_FASTFAIL_SECONDS`),避免 CI 负载抖动把**真**问题误判成超时(该阈值是快速失败通道,不是场景墙钟)。回归:`test_pty_helpers.py` U13 / U14(设施层钉住字节序列)+ `test_overlay.py` O12(**行为层**:一次 write 发出 `ESC ESC` + 文本,断言浮层确实关闭且文本完整回显);变异验证:改回裸 `ESC` 三条全红。**注**:产品侧**不改** —— 真实终端里用户按 Esc 与后续输入几乎不会落在同一次 read(内核逐键投递 + 人手速度),这是**哑 pty 测试夹具**特有的批次合并;`ESC ESC` 是终端标准约定,真实终端同样接受 |
| D27 | **`functional suite (macos)` 的 T19 低频假红:完成通知与首轮回复落屏顺序竞态**(2026-12-14,run 49284362400):`test_background_watch_disabled_suppresses_auto_wake` 报「禁用后完成通知之后不应触发自动唤醒」,屏幕尾部为 `后台任务完成 … • NO_WAKE_SHORT_OK…`——看似禁用后仍自动唤醒。**根因(测试设施侧,非产品回归)**:后台任务在首个模型回复流式输出期间就已完成(submodule 完成回调 `background_tasks.rs::emit_task_event` 与模型流并发,`adapter.rs` 收到 `BackgroundTaskUpdated` 即 `push` Notice 入 history),完成 Notice 可能排在首轮回复提交行**之前**上屏;旧断言按「通知之后的子串」判定有无唤醒回复,通知排前时首轮回复被误判为唤醒回复。本地实测首跑即复现(与 CI 同一断言、同一屏幕形态),后续连跑全过——低概率时序竞态,ubuntu 同轮同代码通过。**对照实验**:探针脚本对启用/禁用各跑一遍比落盘——启用时多出独立 `turn_id` 的唤醒回合且 user 消息含 `[background task … completed …]` 摘要,禁用时仅首轮一个 `turn_id`、无此注入,证明禁用门控本身有效 | CI run 49284362400 job `functional suite (macos)`(151635176647):`1 failed, 290 passed`;`tests/functional/test_turn.py` T19 旧断言 `txt.split("后台任务完成", 1)[1]`;`crates/zhuye-cli/src/adapter.rs:1072-1092`(`BackgroundTaskUpdated` → Notice push);`zhuye-agent/crates/runtime/core/src/submission_loop/input.rs:111-154`(唤醒摘要与 `bg-wake-*`) | **已修**(测试设施侧):T17/T19 弃屏幕子串相对位置,改为落盘为准——`_background_wake_turns()` 按会话 JSONL 的独立 `turn_id` 数与 user 消息中 `[background task … completed …]` 注入文本判定唤醒回合有无(启用须 ≥2 回合且有注入,禁用须恰 1 回合且无注入);屏幕侧只保留不受序影响的锚点(完成通知无/有 `将自动唤醒`、分隔线存在性)。回归:本地 T17+T19 连跑 8 次全过(旧断言首跑即红);**注**:产品侧不改——通知与活尾回复的先后取决于并发事件到达顺序,属可接受的展示交错,门控语义以落盘回合为准 |
| D28 | **Dependabot PR #16(`opentelemetry-otlp 0.27→0.33`)使 CI `fmt` job 判红:根清单镜像漂移**(2026-12-14,run 49284786858):`scripts/check_workspace_mirror.py` 报「外部依赖版本/特性漂移 (opentelemetry-otlp): root 0.33 vs upstream 0.27」。**根因(配置侧)**:本仓根 `Cargo.toml` 的 `[workspace.dependencies]` 是 submodule `zhuye-agent` 的强制镜像(嵌套 workspace 下核心 crate 的 `workspace = true` 继承解析到根清单),其版本只能随 submodule 指针升级同步;Dependabot 直接抬根清单中一项即单边漂移,且 OTel 0.27→0.33 跨大版本须在 submodule 侧先适配 API。`rankfns`(PR #18)/`futures`(PR #19)在两仓同为宽松版本约束(`0.1`/`0.3`),锁文件更新不触发镜像校验,不受影响 | PR #16(run 49284786858、`fmt` job 151636518117);`scripts/check_workspace_mirror.py:78-81`;`.github/workflows/ci.yml` fmt job 镜像步骤;根 `Cargo.toml:200` vs `zhuye-agent/Cargo.toml:271` | **已修**(配置侧):`.github/dependabot.yml` 的 cargo 更新项新增 `ignore: opentelemetry-otlp`,该族随 submodule 指针升级一并吸收;PR #16 关闭。2026-12-22 复现于 PR #24(`opentelemetry 0.27→0.33`)与 PR #26(`quick-xml 0.41→0.42`):二者同样触发根清单镜像漂移，已一并关闭并在 `.github/dependabot.yml` 补充忽略 `opentelemetry` 与 `quick-xml`。镜像校验脚本**不放宽**——它在本仓是刻意的早期失败信号(指针升级时漏同步镜像即在此判红) |
| D29 | **Windows ConPTY 冒烟读屏崩溃:pyte 宽字符 stub 被覆写后 `display` 抛 IndexError**(2026-12-14,run 49299685055):`tests/conpty.py:159` 读 `screen.display` 时 `pyte/screens.py:244 render()` 在 `wcwidth(char[0])` 抛 `IndexError: string index out of range`,步骤直接崩溃退出(非断言失败)。该 job 为 `experimental`(continue-on-error),run 整体仍 success。**根因(pytest 设施侧;pyte 库脆弱点)**:pyte 0.8.2 给双宽字符后一格写入 `data=""` 的 stub,渲染假设 stub 紧跟宽字符并跳过;但 stub 之后被普通字符覆写(回车重绘首格)时前面宽字符的格以 `""`进入渲染序号,`char[0]` 越界。本机对照:`wcwidth` 0.3.2 与 CI 的 0.9.6 均可触发(与版本无关,pyte 渲染逻辑本身的问题);本地可确定性复现序列:喂 `中x` 后光标归零覆写 `y` | CI run 49299685055 job `functional suite (windows)`(151688557236);`tests/conpty.py:142/159/165`;已修后本地以 `wcwidth 0.9.6`(等价 CI 组合)注入复现并验证 | **已修**(测试设施侧):新增 `tui_pty.screen_lines()` 防御性读屏——就地把空数据格补成空格(该格实为宽字符占位,文本语义不变)再取 `display`;`TuiSession.display_lines()` 与 `conpty.py` 三处读屏统一走它。回归:`test_pty_helpers.py` U15(确定性复现序列 + 正常宽字符行不受影响,双 `wcwidth` 版本验证)。**注**:universal(pypi)同样装在 ubuntu/macos 的 functional job,同一读屏路径故一并受益;根治待 pyte 上游修复渲染逻辑 |
| D30 | **D29 修复在 Windows 上导入即崩:`conpty.py` 导入 `tui_pty.screen_lines` 触发 Unix 专属 `fcntl`**(2026-12-14,run 49311048382):`functional suite (windows)` 的 ConPTY 步骤在模块加载期即 `ModuleNotFoundError: No module named 'fcntl'`(`tui_pty.py:24`),D29 的加固代码根本没有机会运行。**根因(测试设施侧,上一修引入)**:`screen_lines` 落在 `tui_pty` 里,而该模块顶部无条件导入 `fcntl`/`termios`(仅 Unix 的 pty 尺寸 ioctl 用),Windows runner 导入即失败。macOS 的 `test (macos)`/`functional suite (macos)` 同轮仍在运行中,该失败只影响 experimental 的 Windows job,run 整体结论待定 | CI run 49311048382 job `functional suite (windows)`(151728556319):`tests/conpty.py:18` → `tests/functional/tui_pty.py:24` | **已修**(测试设施侧):防御性读屏助手抽到平台中立新模块 `tests/screen_lines.py`(零 Unix 导入),`tui_pty` 改为再导出(既有调用点不变),`conpty.py` 改导入新模块。回归:`tests/test_runner.py::ScreenLinesImportTest`(屏蔽 `fcntl`/`termios` 后仍可导入读屏——助手若回迁 `tui_pty` 测试即红)。**注**:此为 D29 修复路径的 Windows 专属盲区,本地 macOS 无法直测,靠离线守卫测试锁定 |
| D31 | **`6b3decd` 后 `functional suite (ubuntu/macos)` 恒红:T3 `T3_LINE_ONE` 被 `HookFinished` 提示行挤出 34 行视口**(2026-12-19,run 50513316549):`test_turn.py::test_streamed_reply_lands_in_scrollback` 在 ubuntu 与 macos 双平台均报 `T3_LINE_ONE 应在 scrollback 里`,屏顶只剩 `尽) ▶ turn 1 ▶ turn 2 ⚠ 🪝 Hook 'plan_completion' (Stop) → deny (Verification required)`。**根因(测试夹具与新展示交互)**:`6b3decd` 在 `conversion.rs` 新增了 `HookFinished` 非 `allow` 结果的 Notice 渲染;而沙箱无 `[hooks]` 配置时内置 `plan_completion` Stop hook 默认启用,每轮否决 3 次并消耗额外 mock 脚本行触发耗尽兜底,多出的 9+ 行警告与兜底文本把 `T3_LINE_ONE` 推出 `pyte.Screen(110, 34)` 可见视口 | CI run 50513316549 jobs `functional suite (ubuntu)`(155862309761) / `(macos)`(155862309765);`crates/zhuye-cli/src/tui/conversion.rs:602-616`;`tests/functional/test_turn.py:68-96` | **已修**(测试设施侧):在 T3 隔离沙箱 `config.toml` 中写入 `[hooks] disabled = ["plan_completion"]`,使三轮与三行 mock 回复一一对应且全部落在视口内;产品侧默认开启契约不变(见 D21) |
| D32 | **`6b3decd` 后 `cargo audit` 报错:`wasmtime@36.0.24` 命中 RUSTSEC-2026-0691 / 0693**(2026-12-19,run 50513316494):两项高危漏洞均已在 `36.0.25` 修复,但根 `Cargo.toml` 与只读 submodule `zhuye-agent/Cargo.toml`(含最新上游 `v0.1.29` `2e438e3a`)均精确锁死 `=36.0.24`,镜像门禁 `check_workspace_mirror.py` 默认拦截单边升级 | CI run 50513316494 job `cargo audit`(155862214479);`.cargo/audit.toml`;`Cargo.toml:191-197`;`scripts/check_workspace_mirror.py` | **已缓解**(根清单先行升级 + 精确豁免):根 `Cargo.toml` 将 `wasmtime` / `wasmtime-wasi` 升至 `=36.0.25` 真正修复二进制漏洞;在 `scripts/check_workspace_mirror.py` 新增 `TEMPORARY_SECURITY_OVERRIDES` 精确放行 `=36.0.24 → =36.0.25`(其余字段仍严格校验)。**待办**:上游 `zhuye-agent` 同步至 `>=36.0.25` 并推进指针后移除豁免 |
| D33 | **`6b3decd` 后 Windows `test (windows)`(experimental,不阻塞合流)新增 7 条 submodule 侧失败**(2026-12-19,run 50513316549):指针 `1f081e46 → 0193235b` 升级后,`goal::controller::tests::custom_goal_verifier_and_workspace_failure_output_injection`、`goal::verifier::tests::run_verify_command_exit_zero`、`pipeline::nodes::shell::tests` ×4、`subagent::factory::tests::full_access_parent_propagates_to_subagent_and_keeps_path_escape` 在 Windows runner 恒红(此前 `cc3b59e` 全绿)。**v0.1.34(`4a37d21c`,run 52655836143)**:`6485 passed / 7 failed` —— `goal::verifier` 与 3 条 `pipeline::nodes::shell` 已转绿,新现 `core::it::thread_settings` ×2、`exec::it::coordinator_smoke::scratchpad_path_matches_documented_format` 与 `task::coordinator::tests::scratchpad_path_empty_session_id`(本仓 `zhuye-cli` 全绿,ConPTY 与覆盖自审通过) | CI run 50513316549 / 52655836143;`zhuye-agent/crates/{runtime/core,runtime/exec,orchestration/goal,orchestration/pipeline,orchestration/subagent,orchestration/task}/` | **未修**(记录):全部位于只读 submodule `zhuye-agent/` 内,不在本仓修改;待上游修复后随指针升级跟进 |
| D34 | **`cargo audit` 命中新编号 `RUSTSEC-2026-0733`(`eventsource-stream@0.2.3`)**(2026-12-29,PR #35 run 52655836071):流以 UTF-8 BOM(`EF BB BF`)开头时 panic,2026-12-29 16:44 UTC 刚在 RustSec DB 分配编号,crates.io 无 `patched` 修复版;由只读 submodule `zhuye-agent/crates/abilities/llm` 四个 provider(`responses`/`google`/`anthropic`/`openai`)直接引入 | CI run 52655836071 job `cargo audit`;`.cargo/audit.toml`;`.github/workflows/audit.yml` | **已缓解**(临时豁免 + 日志增强):`.cargo/audit.toml` 按既有原则豁免 `RUSTSEC-2026-0733` 并注明待上游剥离首块 BOM 或更换 SSE 库后移除;`audit.yml` 在 `Convert JSON to SARIF` 打印命中的 advisory 摘要 |
| D35 | **v0.1.34 `exec::it::coordinator_smoke::scratchpad_path_matches_documented_format` 在 macOS/Windows 恒红**(2026-12-29,PR #35 run 52660102191):上游 `v0.1.34` 将 `build_scratchpad_path` 改为 `scratchpad_base()`(`std::env::temp_dir()`),但测试第 61 行仍硬编码 `starts_with("/tmp/zhuye-")`；Linux `std::env::temp_dir()` 为 `/tmp` 故通过,macOS 为 `/var/folders/.../T/`(6584/6585 通过仅此 1 条失败),Windows 亦命中(同时 `task::coordinator::tests::scratchpad_path_empty_session_id` 在 Windows 硬编码正斜杠) | CI run 52660102191 jobs `ci (macos)` / `ci (windows)`;`zhuye-agent/crates/runtime/exec/tests/it/coordinator_smoke.rs:61`;`zhuye-agent/crates/orchestration/task/src/coordinator.rs:282,544` | **已缓解**(CI 精确排除):`ci-macos` 的 `cargo nextest` 用 `-E 'not (binary_id(exec::it) and test(=coordinator_smoke::scratchpad_path_matches_documented_format))'` 精确排除该 1 条只读 submodule 断言;`ci-windows` 保持 experimental;待上游修复并推进指针后移除排除 |

---

## 7. 用例规模汇总

| 文件 | 规模 |
|---|---|
| `functional/test_slash.py` | 102 条(90 行命令矩阵覆盖 87 条命令 + 12 条独立用例,含 S9 `/compact <focus>`、S10 `/status` routing、S11 `/side` 旁路与 S12 新转正命令带参路径) |
| `functional/test_overlay.py` | 23 条(10 条可达弹层 + 11 条 Phase 3b 转正弹层 + 1 条 `/fork` 历史选择器 + 1 条鼠标反向门禁) |
| `functional/test_boot.py` | 19 条(含 2 条全屏模式 + 3 条 model 解析 + B16 `--full-auto` + B17 `--agent`/`--prompt-profile` + B18 `-i`/`--plugin`) |
| `functional/test_flow.py` | 21 条(审批(含 W16 越界写强制审批 + W17 preference 注入循环,F19)/ AskUser / loop / 恢复边界 / 容错 / 信号 / 热重载 / 子代理(含 v1.12 血缘断言) / 控制序列注入(W15 含 `tool_args.rs::collapse_ws` 剥离回归) / W18 `AGENTS.md` / W19 `.zhuye/commands`) |
| `functional/test_turn.py` | 20 条(T10b 为 v1.12 上下文组成;T12/T13 为 F19 persona 注入 / 关闭;T17–T20 为 d3a8be1 `background-watch` 自动唤醒、`/ps`、`/stop` 与 `background_wait`;T21 为 2e903947 回合交付物摘要) |
| `functional/test_keys.py` | 11 条(键盘交互) |
| `functional/test_cli.py` | 28 条(C11/C12 为 v1.12 子会话血缘;C13–C15 为 F19 preference 审批门;C16 `traces ls [telemetry].dir`;C17–C21 config/task/doctor/secrets/hooks/plugin;C22 `.tar.gz` 归档直装 + `.zip` 拒绝;C23/C24 为 `0193235b` `ZhuYe-Plugins` 浮动 `catalog` + `plugins-index.json` + `SHA256SUMS.txt`/回滚/`hosts` 拒斥;C25 为 `mock-binary-plugin` 夹具目录安装;C26 为 2b723bc2 bundled 插件全周期与 `plugins.profile` 读写;C27 为 `09f58993` `compact.trigger_ratio`、`mcp auth` 与 `--scope project`/`plugin show`;C28 为 `0193235b` `capabilities`/`eval`/`skill lock`/`security audit-verify`/`notes-recall`) |
| `functional/test_render.py` | 10 条(渲染与视觉;V10 为 2e903947 长单行回复回归) |
| `functional/test_pty_helpers.py` | 17 条(U9a–U9c 为 `TuiDriver` 回合收尾判定的离线回归,见 §6 D18;U10–U12 为 `lib.sh` scratchpad 清扫助手的真 bash 行为级用例,见 §6 D20;U3b/U3c 为沙箱工具链 hermetic 回归,见 §6 D21;U15 为 pyte 宽字符 stub 覆写读屏加固,见 §6 D29) |
| `functional/test_session.py` | 9 条 |
| `functional/test_plugin.py` | 10 条(G1–G4 通过本仓 `zhuye-cli` 安装 `plugins/plugin-demo`;G5–G9 测门控插件与 `PluginProfile`;G10 测 `/plugin` 浮层预设与内建插件展示;全 10 条恒跑) |
| `functional/test_coverage_audit.py` | 4 条 |
| `functional/test_http_mock.py` | 10 条(真实 HTTP + SSE + busy + failover + Ctrl+C + 跨 provider + 动态发现 + H8 402 钱包 failover + H9 ModelRoutingPlugin v2 + H10 提醒段不抢占 last-user) |
| `functional/test_differential.py` | 10 条(比较器自测 6 条恒跑;差分场景与跨版本恢复 4 条需 `ZHUYE_DIFF_BASELINE/CANDIDATE`,否则 SKIP) |
| **能力覆盖层合计** | **299 条**(实跑 295 通过,仅 4 条差分跳过) |
| `rust/cli_core.sh` | 120 断言(含退出码;含全 26 组顶层子命令与 TUI 启动参数 `--disable-plugin`/`--plugin-profile` 及互斥;含 `ZhuYe-Plugins` / `plugin install-release` / `mcp serve` / `eval` / `capabilities` / `skill lock\|verify-lock` / `security audit-verify`) |
| `rust/cli_modules.sh` | 71 断言(含退出码;含 `mcp auth --help`、`config ls compact.trigger_ratio`、`capabilities --json`) |
| `rust/build_tooling.sh` | 58 断言(文件系统结果断言 + Cargo.toml 契约 + cargo 桩断言;gc 适配 Cargo 1.100) |
| `crates/zhuye-cli/tests/experimental_surface.rs` | 31 条(指针 `7157b5d2` 起锚定引擎 17 crate / 26 个 experimental 模块 + `ledger`/`prompt_cache`/`reminder`;`2b723bc2` 增 `zhuye_v024_plugin_profile_and_protocol_are_reachable`;`09f58993` 增 `zhuye_v025_wiring_and_ui_hints_are_reachable`;`0193235b` 增 `zhuye_v028_new_surface_and_plugin_release_are_reachable`;`cf32c7a0` 增 `zhuye_v033_contract_surface_is_reachable`;`4a37d21c` 增 `zhuye_v034_contract_surface_is_reachable`;变异验证:摘掉任一 crate 的 `features = ["experimental"]` 即 `E0432` 编译失败) |
| 另有 `cargo test -p zhuye-cli --locked` / clippy / fmt | `zhuye-cli` lib 1675 passed / 19 ignored + bin 1 passed + experimental_surface 31 passed + doctest 2 ignored(本仓唯一集成测试文件即 `tests/experimental_surface.rs`) |

---

## 8. 未覆盖项(诚实清单)

- **真实 LLM provider 的流式 / 重试 / 限流路径**:mock provider 覆盖协议
  语义,真实 provider 行为(429 退避、连接中断重试)需要网络。
- **一次性提交触发多次模型调用的原因**:实测引擎在一次用户提交里调用
  模型 4 次(落盘 4 条 `token_count`),但未定位到是哪几条辅助调用
  (title 生成 / compact 判定 / auto-review?),故未对调用次数做断言。
- **真实 shift+enter 序列**:依赖 kitty 键盘协议(`ESC[13;2u`),哑 pty
  发不出;K7 用 composer 支持的等价路径 alt+enter 锁定多行语义。
- **系统剪贴板真实内容**:K2 只断言 `Copied last reply` 通知,未读回
  系统剪贴板(跨平台剪贴板后端在 CI 哑终端下不可靠)。
- **并行远程工具调用**:TUI 不注册远程工具(仅 serve 模式有)。
- **resize 后的具体版面**:V8 断言锚点仍可见,不断言行列位置。
- **终端能力分支**(kitty 图形协议 / sixel 图片 / OSC 9 通知 / 真实
  alt-screen 语义):依赖真实终端;B11/B12 只验 `ESC[?1049h/l` 序列发出。
- **鼠标正向交互**:鼠标支持为 opt-in(F49,默认关),哑 pty 开启捕获后无法可靠注入交互事件,O12 仅锁定默认态鼠标序列无副作用的反向门禁。
- **不可达上游子系统面**:`tui_core/chatwidget` / `status` / `onboarding` / `debug_config` / `pets` 等运行时不可达模块的上游测试面(原受 `tui-upstream-tests` 门控)已随清理移出编译面;活跃原语(`textarea` / `notifications` / `markdown` / `motion`)单测已并入默认 `cargo test`。
- **LSP 诊断**:需要真实语言服务器(rust-analyzer 等)推送
  `publishDiagnostics`;`/lsp` 的空态路径有用例覆盖。
- **分析遥测(OTLP)**:需要真实的 OTLP 端点;`[analytics]` 段的解析与
  exporter 启动失败降级有 Rust 单测,导出内容未验证。
- **终端通知的开关 / 通道**:策略判定(`enabled` / `on_*` / `channels`)有
  Rust 单测;实际 OSC9 / BEL 序列发出依赖真实终端,pty 环境下不可观测。
- **独立插件 Release(`plugin-<name>-v*`)的真实布局**:C23 的两条校验载体
  路径都只用本地 HTTP server 建模。主 Release(聚合 `SHA256SUMS.txt`)布局已对
  真实 v0.1.23 Release 隔离走查核对(`plugin install kms`);但上游独立插件
  发布流水线至今**未发布过**任何一个 `plugin-<name>-v*` Release,sidecar 回退
  路径的线上契约(校验文件 URL 是否恰为 `<归档 URL>.sha256`)只有 workflow
  定义(`release-plugin.yml` 上传 `artifacts/*`)为据。首个独立插件 Release
  发布后应手动走查一次。
- **清扫助手的跨用户 / 异主目录分支**:`stale_scratchpad_dirs_since` 的
  `[ -O "$d" ]` 归主过滤在单用户环境不可变异(造不出异主 scratchpad 目录),
  U10–U12 未覆盖该分支;`/tmp` sticky 位保证异主目录本来就 `rm` 不掉,故该
  过滤失败只会退化为「清扫报残留失败」,不会越权删除。
- **引擎侧 coordinator 便笺清理**:孤儿根因与产品级修复都在 submodule
  (见 §6 D20),本仓只覆盖套件收尾兜底;引擎自身 `ensure_scratchpad`
  的对称清理面留待上游实现后随升级补断言。

- **插件 `ui_hints`（`ExtensionCenter` / `ComposerMenu` / `TelemetryTab` / `SidebarPanel` / `StatusBar` / `CommandPalette` / `ToolResultCard` / `SettingsPanel` 八槽）**：指针 `b8b12892` 的 `plugins/code-search` 带 `extension_center` 条目，指针 `09f58993` 新增前 3 槽，指针 `a4fee05c`（v0.1.29）再增后 5 槽（`conversion.rs` / `adapter.rs` 已透传进 `state.plugin_capabilities`）。目前 TUI 尚未落地对应扩展面板/菜单/卡片，属**留观不接**（应在对应视图落地时同批接线）。`commands` / `skills` / `mcp_servers` 三槽继续走 `bootstrap_plugins_v2` 通道，不受影响。
- **`v0.1.29` 新增可选控制面与脚手架子命令**：`Op` 新增 7 个 `serve-local` 控制面变体 + `RemoteCommandSpec`（TUI 不发送，`capabilities` 经 `OP_WIRE_NAMES` 自动导出）；上游 `runtime/cli` 新增 `plugin validate` / `plugin new`（尚未镜像至 `zhuye-cli`）。

> 已从本清单移出(2026-10 离线实证可测,已纳入 W 组):审批链路
> `⚠ APPROVAL NEEDED`(W1/W2)、`AskUserQuestion` / `ask_user` 面板
> (W3/W4)—— 此前登记为「离线难稳定触发」,实际 mock 脚本注入小写
> 工具名的 `tool_call` 即可稳定触发。
