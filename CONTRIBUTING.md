# 贡献指南

<p align="center">  <b>中文</b> · <a href="CONTRIBUTING.en.md">English</a>  </p>

感谢关注 ZhuYe-CLI！本仓库只包含 **TUI 表现层**（`crates/zhuye-cli`）；
核心引擎由 [ZhuYe](https://github.com/Asketisch/ZhuYe) 通过
git submodule 复用。请先读 [README](README.md) 的架构说明。

## 开发环境

```bash
git clone --recursive https://github.com/Asketisch/ZhuYe-CLI.git
cd ZhuYe-CLI
cargo build --release          # 产物在 target/release/zhuye-cli
cargo test -p zhuye-cli      # TUI 侧测试
```

配置：`~/.zhuye/config.toml`（provider / MCP / LSP / hooks / permissions），
或 `OPENAI_API_KEY` / `ANTHROPIC_API_KEY` 环境变量。离线体验可用
`ZHUYE_MODEL=mock/mock-1`（内置 mock provider，零网络）。

## 提交前检查

CI（ubuntu + macOS）会跑以下几项，请本地先过：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
./tests/run_all.sh functional     # 能力覆盖层（真二进制 + pty 行为断言）
python3 tests/tools/coverage_audit.py --strict   # 覆盖自审
```

> **新功能或行为修改必须与测试脚本一起提交。** 改了 TUI 对外可见的行为
> （渲染文本 / 按键路由 / 弹层 / slash 命令 / 对话轮次 / 会话落盘 /
> CLI 输出），必须在 `tests/functional/` 有对应用例，且断言到**行为级**
> （屏幕可见文本 / 落盘文件内容 / 退出码），不接受「退出码 0」「不崩」
> 这类伪断言。新增 slash 命令还要在 `tests/functional/test_slash.py` 的
> `MATRIX` 补一行，否则覆盖自审直接失败。完整检查表（改动面 → 用例落点）
> 见 [AGENTS.md](AGENTS.md) 的「开发流程检查表」。

后两项是**功能面**的门禁，与前两项的**编译面**互补：

- `./tests/run_all.sh functional` 起真实的 `zhuye-cli` 进程，用 pty +
  屏幕快照断言「用户真的看到了什么、真的落了什么盘」，并覆盖全部
  87 条声明的 slash 命令的运行时结局。详见 [tests/README.md](tests/README.md)。
- `coverage_audit.py` 从 Rust 源码解析出声明的 slash 命令，与测试矩阵做
  差集 —— **新增命令忘了加用例，这里直接失败**。改 slash 命令时，
  `tests/functional/test_slash.py` 的 `MATRIX` 要同步补一行。

> 前置：`cargo build --release -p zhuye-cli`（入口脚本会自动补建）、
> Python 3 + `pytest` + `pyte`（`pip install pytest pyte`）。
> 缺 pytest / pyte 等必测依赖时判基础设施错误，不算通过。
>
> 本地想缩短「改码 → 跑功能测试」回路时,用
> `ZHUYE_TEST_PROFILE=release-fast ./tests/run_all.sh functional`(无 LTO、
> 仅 `zhuye-cli` 开增量);默认与 `make release-check` 固定 `release`,发布门禁
> 不受影响。入口脚本每次按选定 profile 带 `--locked` 重新校验二进制新鲜度。

注意：不同 rustc 版本的 clippy lint 集有差异，若你的工具链比 CI 新，
以 `cargo check` 无错误 + 不新增警告为底线。

## 代码约定

- **分层**：本 crate 只负责表现层 —— 事件循环、布局、渲染、协议事件适配
  （`tui/conversion.rs` 是协议事件 → UI 事件的唯一转换边界）。引擎能力
  通过子模块库 crate 调用，不在 TUI 里重新实现引擎逻辑。
- **接线对齐**：bootstrap 的能力装配以 `zhuye-exec/src/bootstrap.rs`
  （headless）为参照物；给 TUI 加引擎能力时先看那边怎么接。
- **注释**：解释「为什么」，不复述「是什么」。本项目注释密度偏高是有意
  为之（记录踩坑与设计取舍），但只写有信息量的。
- **协议演进**：wire 协议（Submission / Op / EventMsg）的变更属于
  ZhuYe 仓库；本仓库只做消费端适配。
- **slash 命令**：所有内置 slash 命令声明、别名、可见性与状态统一定义在
  `src/slash/registry.rs` 的 `SLASH_REGISTRY`，经 `crate::slash::parse_slash`
  唯一解析并在 `tui/slash_exec.rs::execute_slash` 单一穷举分发 —— 改命令时同步
  `SLASH_REGISTRY`、`execute_slash` 与 `tests/functional/test_slash.py` 的
  `MATRIX`，并在 [tests/COVERAGE.md](tests/COVERAGE.md) §S 组登记。
- **文档双语**：用户可见文档（README / docs/ / SECURITY /
  CODE_OF_CONDUCT / 本文件）为中英分文件成对（`x.md` + `x.en.md`，顶部
  语言切换条互指）；改了中文版须**同步更新对应 `.en.md`** —— 英文版不在
  CI 门禁范围，但必须一起维护，不允许长期漂移。AGENTS.md 体系与 tests
  内部文档保持纯中文，不做双语。

## Submodule 工作流

核心引擎（ZhuYe）以 git submodule 形式引入 `zhuye-agent/`，
本仓库只做消费端适配。升级 submodule 的标准流程：

```bash
git submodule update --remote zhuye-agent   # 拉取最新指针
git -C zhuye-agent log --oneline <旧指针>..HEAD   # 逐条读变更
cargo check -p zhuye-cli --all-targets       # 确认编译面
cargo test -p zhuye-cli && cargo clippy -p zhuye-cli --all-targets -- -D warnings
git add zhuye-agent && git commit            # 指针与代码适配一起提交
```

要点：

- **指针变更必须与代码适配一起提交** —— 只改指针不改代码会留下编译不过的仓库。
- 升级后逐条核对新增 / 变更的公开 API：本仓库的直接依赖是 `zhuye-core`、
  `zhuye-protocol`、`zhuye-rollout`、`zhuye-telemetry`、`zhuye-config`、
  `zhuye-compact` 等，这些 crate 的 API 变更需要在本仓库有对应消费点。
- **消费点优先走共享 API**：submodule 提供的读取 / 聚合能力（如
  `zhuye_rollout::session_stats`），不要在本仓库复刻一份聚合逻辑，
  否则两边会漂移。
- 本仓库的 `AGENTS.md` 记录本项目的架构与约束,submodule 侧的说明见
  `zhuye-agent/AGENTS.md`。
- **升级指针或工具链后跑一次 `make gc`**:Cargo 不回收构建目录,升级会让依赖单元
  与 `zhuye-cli` 的增量单元换 hash、留下孤儿;`make gc` 把增量目录压回
  `GC_INC_MAX_MB` 上限(默认 2000MB、LRU)并清掉过期构建单元。
- **日常内循环用 `cargo test -p zhuye-cli`**:`cargo test --workspace` 会连带构建
  并运行引擎 crate 的全部测试目标(引擎 crate 被 Cargo 自动吸收为 workspace
  成员),体积与耗时都高一个量级;发布前门禁仍跑全量。

### 接线记录

| submodule 指针 | 接线内容 |
| --- | --- |
| `5f45f0a` | v0.1.12 指针适配:根 Cargo.toml 镜像 `[workspace.lints]`(核心 crate 自 v0.1.9 起以 `[lints] workspace = true` 继承,跨 workspace 解析落到外层根清单,缺定义即 manifest 加载失败);补声明 zhuye-kms / zhuye-audit / zhuye-secrets / zhuye-fs / zhuye-git / zhuye-wasm / facade `zhuye`,移除已更名消亡的 `zhuye` 死路径;外部依赖版本对齐(pyo3 0.23→0.30、reqwest 补 gzip、新增 rusqlite / sha2 / aes-gcm / hkdf / wasmtime(-wasi) 30.0.1 / proptest);代码适配三处 —— `M4Deps` 新字段 `skill_dirs` / `bundled_skills`(TUI 与 exec 同口径:内置 skill 包默认关闭,`[active] bundled_skills = true` 显式开启),`PermissionRule.resource_glob`(TUI always-allow 不带资源上下文,填 `None`),`convert_event` 补 `SideChannelStarted/Finished/Status` + `ExtensionsRescanned` 分支(Notice 行透出,交互式频道视图留待后续) |
| `34238dd` | CI 修复批次:zhuye-sandbox 的 seatbelt 相关代码(`seatbelt_argv` / `seatbelt_profile` / 原子序号常量)补 `#[cfg(target_os = "macos")]` 门控,`seatbelt_argv` 另补非 macOS 占位实现(调用方按 status 运行时分派,占位实现运行时不可达),修复 Windows 编译失败(`std::os::unix` 不存在);macOS/Linux 行为不变,本仓库无消费点适配。该修复已以 `e7bbb4b` 并入 zhuye-agent main(烛夜更名后路径为 `crates/resources/zhuye-sandbox/`);本仓库指针暂留 `34238dd` —— 更名后结构本仓库尚不能消费,指针随外层更名适配一并前移,临时分支已删除 |
| `e4560bc` | 修复批次(D1–D7 收口):会话恢复回放换 submodule 共享 API —— `reader::replay` 升级后支持任意日期桶 + 轮转副本合并 + 文件名/内部 id 双入口,删除本仓库此前维护的全盘扫描 workaround(`resume.rs::collect_session_files`);`JsonlRolloutWriter` 恢复后续写原日期目录的原文件(会话不再被拆成两份);「会话不存在」仍显式报错(共享 API 返回空 Vec,包装层兜底) |
| `7912323` | **未接线 submodule 能力全量接线**(v1.5 / v1.7):`EventMsg::ToolCallArgsDelta` 流式工具参数(live 区渐进预览 + 参数摘要进调用行)、`EventMsg::Routing` 路由事件(failover / 冷却 / `SpecFallback` 跨模型降级)、`zhuye_rollout::search_sessions` 跨会话全文搜索(新增 `session search`)、`zhuye_config::resolve_model_spec` + `[model_discovery]`(`model = "free"` 运行时解析,配 `routing_policy_with` 传真实 spec)、`zhuye_llm::model_catalog` provider 模型清单 + 免费判定(`/model` 无参列出)、`zhuye_goal::GoalState` 权威读口(`/goal` 无参显示状态 + `--verify` / `--budget` 选项)、`zhuye_config::init_exporter` OTLP 分析遥测、`zhuye_config::ConfigWatcher` 配置热重载、`zhuye_mcp::curated_catalog` MCP 精选目录(`/mcp` overlay)、`zhuye_lsp::DiagnosticRegistry` 诊断(`/lsp`)、`AgentConfig::todos_slot` 待办清单(`/todo`)、`zhuye_sandbox::OsSandbox::status_line` 沙箱状态(`/status`)、`zhuye_stream::workspace_sync` 工作区克隆(新增 `workspace clone`)、`zhuye_discussion::cli::run` 多 agent 讨论(新增 `discussion run`)、`zhuye_integration::security_scan` 安全扫描(新增 `security audit`)、`zhuye_config::TuiNotificationsSection` 终端通知开关与通道(`[notifications.tui]` 真正生效);同时修 `[sandbox].os_level` 改 `Option<bool>` 带来的编译断点 |
| `d771c9e` | 动态 model 解析接线(`model = "free"` → 启动期经 `zhuye_config::resolve_model_spec` 从 provider 清单挑出真实 id,不再拿占位串 `provider/free` 去打请求)+ routing policy 改用 `routing_policy_with(已解析 spec)`(同步版 `routing_policy()` 会让占位串盖掉真实 id)。`SpecSlot.fallbacks` 跨模型降级链由引擎侧接通,TUI 沿用 `EventMsg::Routing` 兜底分支不新增 UI |
| `e4bc182` | 模型级 token 统计（`TokenCountEvent.model` → HUD / `/status` 按模型用量）、`zhuye_rollout::session_stats` / `all_model_usage` 接入 `session show` / 新增 `session stats`、`[telemetry].redact` / `max_bytes` / `record_tool_schemas` 真正生效、span 日志读取侧（新增 `traces spans`）、会话文件定位改走共享 API（文件名 thread id 与内部 `session_id` 可能不同） |
| `46dc156` | 提示词分层库接入 + `/prompt` 运行时管理 |
| `3cb791f` | `fetch_update` 弃用告警收口 + CI 编译修复 |
| `8564f66` | 安全边界与正确性收口（沙箱逃逸 / 路径穿越 / Plan mode） |
| `af0483b` | 持久 shell 状态 + `exec --image` 多模态 + `web_fetch` DNS rebinding 防护 |
| `bb2eaeb` | Linux CI 全绿（landlock 降级重试 + 环境自适应测试） |
| `d9b88de` | `/permissions` 弹窗修复 + MCP Prompts 工具接入 |
| `b625b5e` | `/rewind` 弹窗补齐 + clippy 门槛修复 |
| `ce57d48` | 核心审批设置用例改用无副作用 Prompt 探针,消除 Windows 无 OS 沙箱后端时的平台耦合;TUI 公开 API 与行为零变更,仅接线测试修复 |
| `e383206` | 核心文件任务存储的 Windows 文件锁修复:锁文件原以 `append(true)` 打开,Rust std 会刻意剔除 `FILE_WRITE_DATA`,句柄不带 `GENERIC_READ`,而 Windows 的 `LockFileEx` 要求句柄具备读权限 —— 加锁直接返回 `ACCESS_DENIED`(code 5),表现为文件任务后端在 Windows 上完全不可用。改为 `read + write` 打开后跨进程串行化恢复正常;TUI 公开 API 与行为零变更,仅接线上游 bug 修复 |
| `c728da8` | 上游补充:锁文件打开方式显式声明 `truncate(false)`(消除 `clippy::suspicious_open_options`,行为不变);本仓库无适配 |
| `9332aa9` | develop 分支接线(v0.1.8-39,**重叠功能全面改用 submodule**):①`/checkpoint` 的 git 实现收编 —— 删除本地 `git_checkpoint.rs`,改调 `zhuye_git::{create,list,rewind}`(前缀更名 `zhuye-checkpoint:`→`zhuye-checkpoint:`、`zhuye-cp/`→`zhuye-cp/`,见 COVERAGE.md D15);②分支 / PR 探测收编 —— 删除本地 `branch_summary.rs`(499 行),`zhuye_git::branch` 跑在 `CommandRunnerBridge` 上(本地 `WorkspaceCommandExecutor` app-server 传输边界保留,孤儿规则经借用型 newtype 桥接);③assistant git 指令解析收编 —— 删除本地 `git_action_directives.rs`,改用 `zhuye_git::parse_assistant_markdown`;④home 解析收编 —— 删除 `utils_home_dir.rs`,`find_zhuye_home()` 五处消费点改 `zhuye_config::data_dir()` 单一事实源(多 getpwuid 兜底);⑤原子写收编 —— 导出落盘 / 提示词历史 / 主题持久化 / sixel 缓存四处手写 temp+rename 改 `zhuye_fs::write_atomic`(失败保全 + symlink 穿透);⑥协议三事件接线 —— `SideChannelStarted/Finished` 以 Notice 进对话流,`SideChannelStatus` 查询应答丢弃;⑦根 `[workspace.dependencies]` 补 `zhuye-fs`/`zhuye-git` 镜像声明,删除已不存在的 `zhuye` crate 声明;新增 side-channel ×3 + 桥接 ×2 Rust 单测 |
| `411e282` | 核心 zhuye-git 命令超时 Windows 整树终止(Job Object,KILL_ON_JOB_CLOSE):孙进程不再逃逸,与 Unix `setpgid`+`kill(-pgid)` 对等;`timed_out_process_cannot_write_after_return` 的 Windows 恒红根因,本仓库无适配 |
| `cd4ad54` | 核心 zhuye-lsp / zhuye-mcp stdio 子进程 `env_clear` 后透传 Windows 运行时候选变量(SystemRoot/windir/ComSpec/PATHEXT 等):缺 SystemRoot 时 node.exe 等 CRT 程序在输出任何字节前崩溃,表现为连接 EOF/Cancelled 而非 spawn 错误;本仓库无适配 |
| `8e72bc4` | 核心 zhuye-shell 会话 kill Windows 整树终止(Job Object)+ env_clear 分支同补运行时变量;`zhuye exec`/常驻 shell 池在 Windows 上 kill 语义与 Unix 对齐;本仓库无适配 |
| `0cca4c6` | 核心 zhuye-telemetry / zhuye-audit 文件锁与追加句柄带读权限:Windows `LockFileEx` 要求 GENERIC_READ/GENERIC_WRITE,纯 append 句柄加锁直接 ACCESS_DENIED(code 5),`activity.rs` 5 个落盘单测的 Windows 恒红根因(此前被 zhuye-git 树杀卡死掩盖,从未跑到该二进制);与 `1c09f6a4→c728da8e` 的 zhuye-task 等三处同一口径的补漏;本仓库无适配 |
| `8abd4ed` | 核心 zhuye-tools safe_write 原子改名切到 FileRenameInformationEx(类 3 拒绝句柄根→Windows code 87,write/edit/plan_write 落盘恒红)+ plan_write 绝对路径按分量判定;本仓库无适配 |
| `770087c` | 指针 883a581 → 770087c:上游 `fix(ci)` 修 `zhuye-core/tests/single_turn.rs:1527` 的 redundant clone(本仓库 `cargo clippy --workspace --all-targets` 因 cargo 自动成员吸收把 submodule 测试目标纳入 lint 面而挂红)+ 覆盖计数刷新;区间内另含 56f8836(审批等待可被回合取消 / 审批落盘 / headless 自动应答)、9aa360f + ce57058(工具×模式×阻塞组合穷举修复与回归测试)、19321c5(Cargo.lock 补录)、4b5f384(docs i18n);协议层(`crates/protocol`)零变更,本仓库无代码适配 |
| `2fb502f` | 指针 770087c → 2fb502f:区间含四项引擎侧新增 —— ① `[[provider_group]]` 模型组(zhuye-config schema + builder,池名 = 组 id,热重载 / failover / `model = "free"` 清单发现自动兼容);② zhuye-llm models.dev 目录(`enrich_model_info` 内嵌快照,未知模型窗口 / 输出上限 / 思考档位自动填充,零接线收益);③ zhuye-skills skills.sh 目录发现(`fetch_index` / `search_entries`,本仓库暂未接线,留待 `/skills` picker 改造);④ zhuye-browser 新 crate(CDP 受控浏览器 + 8 个 browser_* 工具,经 `plugins/browser` 插件安装路径启用,不在本仓库依赖图,根 Cargo.toml 无需镜像)。本仓库代码适配四处:根 `[workspace.dependencies]` 补 `tar`/`flate2` 镜像声明(zhuye-skills 的 skills.sh tarball 解包以 `workspace = true` 继承,跨 workspace 解析落到本根清单,缺声明即 manifest 加载失败)+ `ZhuyeConfig::active_provider()` 返回类型由 `Option<&'static str>` 改 `Option<String>`(模型组 id 为动态值)→ `/model` 清单路径 `fetch_catalog` / `format_catalog` 调用点改传引用(tui/mod.rs)+ `config_reload::diff_sections` 补 `provider_group` 段比(此前改组配置后热重载 Notice 报「变更段: (无)」;引擎 exec 的 diff_sections 同样漏本段,submodule 只读,TUI 侧先行补上)+ `build_quota_tracker` 遍历 `[[provider_group]]` 显式枚举凭据的 quota 声明(provider 名 = 组 id;组级 api_key wrap 出的 default 凭据 quota 恒 None,无需处理);新增 config_reload ×1 + bootstrap_wiring ×3 Rust 单测;协议层(`crates/protocol`)零变更 |
| `8da90e5` | 指针 2fb502f → 8da90e5(v0.1.15-68):**配置模型 v2 大版本** —— `[[provider_group]]` 更名 `[[model_group]]` 并成为唯一接入单元(固定段 `[anthropic]` / `[openai]` / `[ollama]` 移除,v1 旧配置由 `load` 的迁移逻辑就地转成等价模型组,`[active].provider` → `[active].group`,`[subagent_providers]` → `[subagent_models]`,新增 `config_version` 字段);引擎 exec 的 diff_sections 自本版起已覆盖 `model_group`(2fb502f 行「TUI 先行补」的口径归位)。本仓库代码适配六处:① `build_quota_tracker` 改遍历 `cfg.model_group`(内置三段字段已不存在,组级 base_url 回退逻辑保留,`ProviderGroupSection` → `ModelGroupSection`);② `config_reload::diff_sections` 去 anthropic/openai/ollama 段比、`provider_group` → `model_group`、`subagent_providers` → `subagent_models`,并补 v2 新增段(ask_user_question / prompt_guard / subagents / postgres_session / sse_redis / bridge / voice / dap / acp),保持 TUI 补全版口径;③ bootstrap.rs + tui/mod.rs 共三处 `active_provider()` 改名 `active_group()`(签名不变 `Option<String>`),启动报错文案改「模型组」语汇;④ 根 `[workspace.dependencies]` 的 zhuye-kms 镜像路径跟移(abilities → integrations,上游 `6704a11` 归位);⑤ **门控型 bundled 插件接线**(上游 `7b4230c` 基建):工具注册从手工清单切到单一事实源 `zhuye_tools::register_builtin_tools_with_gates`(TUI 工具面由 17 → 27,补 BackgroundStatus / Worktree ×2 / RequestHumanInput / ToolSearch / NotebookEdit / Brief / GetContextRemaining / Checkpoint / Rewind;web_search / notebook_edit 按 `zhuye_plugin::bundled_tool_gates` 门控注册,`[plugins].disabled_plugins` 显式禁用 = 不进注册表),AskUserQuestion 上限改从 `[ask_user_question]` 段注入,verify-hooks 插件启用 = hooks 注入 `verification` / `test_runner`(build_engine 前),bootstrap_lsp 增 `lsp_plugin_disabled` 参数(`plugins.is_disabled("lsp")`,config 激活语义不变);⑥ 死文件 `cli/models.rs`(未在 cli/mod.rs 声明)同步 `active_group()` 防腐。功能用例:B10 / W10 断言口径改 v2 文案(错误含 `模型组` / `[[model_group]]`),新增 G5(门控默认态零变化)/ G6(`disabled_plugins` 注册门控行为级断言)×2;新增 config_reload ×1(subagent_models 段比)Rust 单测;协议层零变更 |
| `65c9e8e` | wasmtime 36.0.22 + xcb 1.7.1 安全升级(cargo audit 归零);本仓库无代码适配 |
| `c34c5a1f` | 指针 65c9e8e → c34c5a1f(v0.1.15-72 → -81;引擎 9 提交先落在 Desktop 侧本地克隆,远端 main/develop 暂仍在 65c9e8e,经本地路径互取):**v1.12 挂起交互 + 子代理会话血缘**。引擎侧:① `Event.seq` 会话扇出单调序号(additive,断线重连客户端做缺口检测用);② 协议新变体 `ContextComposition`(上下文组成六类估算,指纹去重)与 `InteractionResolved`(挂起交互任意路径了结通知);③ 挂起交互注册表(`ApprovalContext.pending`,`AgentThread::pending_interactions()` 查询面,plan 审批同表);④ 子代理落独立 JSONL(`SubAgentFactory::set_rollout_base` / `set_workspace`;`SessionMeta` 增 `parent_session_id`、`Fork` 增 `child_session_id`);⑤ zhuye-tools 新依赖 chrono(已在本根清单,无镜像补声明)。本仓库接线五处:`conversion.rs` 两新事件臂(seq 注释声明内嵌直连无缺口面、有意忽略)+ `adapter.rs` 新投影 `InteractionResolved`(五类挂起态按 id 精确清理 —— 审批 / plan 审批 / plan 进入确认 / 问答 / 询问;非 `Answered` 结局补 Notice 说明弹条去向)与 `ContextComposition`(纯数据面入 `context_usage.composition`,不刷屏)+ `/status` 两处实现(枚举通道 `SlashCommand::Status` 与 `SlashOutcome::ShowStatus`)经 `statusline::format_composition` 渲染组成分解 + `bootstrap_wiring::build_m5` 装配点补 `set_rollout_base(default_base())` / `set_workspace`(对齐 exec `bootstrap_m5`,开启子代理会话落盘与 workspace 继承)+ `session ls` 子会话 `↳` 血缘标注 / `session show` 补 `Parent:` 行。测试:conversion ×2 / adapter ×4 / statusline ×1 Rust 单测;功能用例 C11 / C12(血缘标注与 Parent 行)/ T10b(`/status` 组成分解)/ W14 扩展断言(子会话 JSONL 带 parent_session_id 与继承 workspace、父 Fork 回填 child_session_id) |
| `478deb6` | 指针 c34c5a1f → 478deb6(v0.1.16;引擎 4 提交):① `83875a8` **父上下文交接回归修复** —— 子线程落独立 rollout 后 submission_loop 历史装配走 replay 分支,首回合 replay 只有 SessionMeta,`preload_messages`(`context_tail` / pass_context_messages 父上下文交接)被整体丢弃 —— 修复为 rollout 无对话记录时用 preload 作种子历史;测试适配:子/孙会话落独立 JSONL 后 sessions 多文件,parallel / subagent_failure / nested 三文件按场景标记与 Fork 血缘定位父会话文件、resume 目标同步修正;② `e3e92e5` rust stable 1.100 起 `map_unwrap_or` 进默认告警组,四处机械改写(zhuye-tools approval/gate + plan_approval 的 now_ms / created_at_ms、zhuye-core model_call 上下文组成计量)—— 本仓 `-D warnings` clippy 面同样中招,子模块带入即愈;另上游清理 12 个零引用 workspace 依赖声明(上游根清单,本仓镜像面不受影响);③ `467607c` plan 草稿测试夹具写前兜底重建目录(macOS runner 实测 create_dir_all 成功后数微秒内 fs::write ENOENT,疑与并行 Drop 的 remove_dir_all 竞态相关);④ `478deb67` v0.1.16 版本 bump。本仓库代码适配:无(引擎侧自愈);子模块指针即本仓 release 内容)
| `e246299` | 指针 478deb6 → e246299(**main 历史改写后的强制前移**:478deb6 不在新 main 历史中,v0.1.16 的 4 提交以新 SHA 重放(86c35a9 等价),新 main = 86c35a9 + 24 提交,合入 develop 的 v1.x 能力面与 gated-bundled-plugins 分支)。引擎侧关键变化:① 协议新增 6 个 `EventMsg` 变体 —— 流锚点恢复 `StreamRecovery{Started,AnchorSelected,TailDiscarded,RetryStarted}`(additive 诊断族,不改 stream_error / agent_message_reset 语义)、`CacheWarming`(保温诊断推送,无对应 Op)、`McpElicitation`(server 请求宿主用户交互,回执 `Op::McpElicitationResponse`);② `TokenCountEvent` 增 `turn_total` 标记回合累计(与逐次快照一并累计会翻倍,协议文档明示);③ `PromptListEvent` 增 `groups` 两级目录分组(空 = 按 available 平铺退化);④ `zhuye_mcp::McpLifecycleEvent` 增 `Elicitation { event, respond }` 与 `ToolsChanged { server, tools }` 两变体(exec `bootstrap_m6` 有参考接线:waiter 表登记先于发事件 + 300s TTL fail-closed);⑤ S2 `/tasks` 反射路径不再经 `pollster::block_on`。本仓库接线六处:① `conversion.rs` 补 6 新事件臂(StreamRecovery×4 / CacheWarming → Notice 进度行;McpElicitation → Notice 说明已取消)+ `TokenCount` 臂增 `turn_total` 丢弃(HUD 最近一次调用与 /status 按模型·费用累计防翻倍)+ `PromptList` 臂附分组摘要;② `bootstrap_wiring.rs` MCP 转发 task 补双臂 —— `ToolsChanged` 按注册表现状差集反注册消失工具、新工具绑活连接重挂(提取纯函数 `removed_mcp_tools`),`Elicitation` 因本构建无交互面按 fail-closed 立即 cancel 回执(不登记 waiter 不等 TTL,事件仍转发保证可见性;已知限制见 COVERAGE.md D16);③ 移除零引用依赖 `pollster`(本仓 crate + 根声明);④ `[workspace.dependencies]` 无需补声明 —— 新增引擎成员(zhuye-eval / zhuye-computer-use / zhuye-browser / zhuye-shell / zhuye-git-tools / runtime/zhuye / runtime/zhuye-py)均不在本仓消费闭包,既有镜像清单解析通过;⑤ 测试:conversion ×6(McpElicitation form/link / CacheWarming executed·skipped / StreamRecovery 四事件族)+ bootstrap_wiring ×2(差集)+ mod.rs ×1(turn_total 丢弃)+ 既有 5 处构造字面量补新字段(PromptListEvent.groups ×2、TokenCountEvent.turn_total ×3);⑥ 文档同步:crate 篇契约 11、tui 篇契约 7、COVERAGE.md §1 矩阵行 + D16 |
| `e52bfda` | 指针 e246299 → e52bfda(v0.1.17;引擎 138 提交,含 main 强制前移后的能力面合流)。引擎侧关键变化:① `refactor(naming)` **全量更名 ZhuYe → Zhuye** —— 配置类型 `ZhuyeConfig` → `ZhuyeConfig`、`HooksConfig::from_zhuye_section` → `from_zhuye_section`(纯更名,签名未变);② 协议 `Op::Compact` 增 `instructions: Option<String>` 字段(v1.x `/compact <focus>` 附加指示,`None` = 普通压缩,wire 兼容);③ 协议新增 2 个 `EventMsg` 变体 —— `ToolExecutionUncertain`(恢复时发现结果未知的工具执行)与 `TaskBudgetSnapshot`(任务树预算快照);④ browser 后端改用 `agent-browser` **嵌套 submodule**(`third_party/agent-browser`,替换手写 CDP;JS 工具面,不入 cargo 依赖图);⑤ 修复类:rapid-refill 熔断失效与手动强制压缩静默失效、Seatbelt 放行 Mach IPC、subagent 支持续派已完成子代理、KMS/LSP/MCP/shell Windows 整批修复;⑥ 引擎侧重组(能力覆盖层测试分六子目录、zhuye-core misc.rs 拆分、model_discovery 归位、能力覆盖矩阵 401 → 432),本仓消费面不受影响。本仓库接线四处:① 全仓标识符随更名(`ZhuyeConfig` → `ZhuyeConfig` ×5 文件、`from_zhuye_section` ×1;bootstrap_wiring 两处 `&!`/`len on !` 系该类型解析失败的级联推断错误,随更名自愈,无独立适配);② `Op::Compact` 两处 emit(tui/mod.rs 枚举通道与 legacy `SlashOutcome::Compact` 路径)补 `instructions: None`(本构建 `/compact` 无参数解析,普通压缩语义不变,`<focus>` 附加指示留待后续);③ `conversion.rs` 补两新事件臂 —— `ToolExecutionUncertain` → Notice(与 StreamRecovery 同族,流恢复留痕)/ `TaskBudgetSnapshot` → 有意丢弃(回合级预算遥测,TUI 无消费面,token 用量走 TokenCount);④ `config_reload::diff_sections` 补 `cache_warming` 段比(引擎 exec 名单已有、本仓漏,改 `[cache_warming]` 后热重载 Notice 报「变更段: (无)」)。测试:conversion ×2 + config_reload ×1 Rust 单测;能力覆盖层(run_all functional)与覆盖自审全绿。嵌套 submodule 落地后消费需 `git submodule update --init --recursive`。文档同步:tui 篇契约 7、COVERAGE.md §1 诊断事件族行。跟进接线(submodule 更新审计二批):① `bootstrap_wiring::apply_feature_sections`(新纯函数 + 单测 ×3)把 `[tool_journal].strict` / `[turn_scheduling].serial` / `[task_budget].limits()` / `[dynamic_context].enabled` / `[provenance].mode` 五个区间新段映射进 `AgentConfig`,并补齐此前 TUI 一直未接的 `[cache_warming]` 保温调度器与 `[tool_results]` 结果预算(exec 同口径;此前 CacheWarming 事件投影是死接线 —— 调度器从未开启,事件恒不触发);② F01 prompt 注入 guard 挂 `tools.set_prompt_guard` + `cfg.prompt_guard/guard_stats`(env `ZHUYE_PROMPT_GUARD` > `[prompt_guard] enabled` > 默认开,与 exec 同口径;新增 crate 依赖 `zhuye-sanitize`,根清单原已镜像);③ `diff_sections` 补五新段 + 存量 `tool_results` 段比(单测 ×1);④ `/effort` 本地枚举补 XHigh / Max 两档(镜像五档早已在引擎,此前 `/effort xhigh|max` 被拒),单测扩展;⑤ 文档:crate 篇契约 12(特性段装配单点 + 新增段两处同步门)、COVERAGE.md §1 特性段装配行。未接线留观(exec 有、本仓无,改动面较深不随本批):`tool_defer_enabled`(MCP 按需加载,依赖插件门控 machinery)、`with_compact_main_prefix_slot`(compactor 前缀槽,需动 M4 构造签名)。 |
| `31aeaba` | 指针 e52bfda → 31aeaba(v0.1.17-55 → -67;引擎 12 提交,修复与测试基建批次)。引擎侧关键变化:① `ca7cc68` **safe_write 越界写改走强制审批** —— 写类工具(write/edit/delete_file/notebook_edit)经 `resolve_writable_path_with_approval` 接入:写根之外不再 `PathEscape` 硬拒,改走 `ApprovalGate::ask_tool_forced`(never-auto:压过回合策略/模式/分类器直通,权限规则与会话拒绝档仍生效;headless 无审批通道维持 PathEscape);工具错误 metadata 结构化(`error: {type, message}` + `kind` 向后兼容,新增 `ToolError::kind()`)—— 本仓只消费 `is_error` 布尔与文本,metadata 透明;② `686636a` rollout 增量回放(writer 内 `ReplayCache` + 字节偏移/行对齐指纹,cache 复用免全量重读)并收紧会话搜索边界(`search_sessions` 流式读 + `max_hits` 提前退出 + 大小写折叠偏移修复,公开签名不变)—— 本仓消费点(`resume.rs:33` 的 `reader::replay`、`cli/session.rs:452` 的 `search_sessions`、`list_sessions`)零适配,CJK 搜索正确性受益;`list_sessions` 改单次解析聚合标题/用量/消息数(公开结构不变);③ `gate.rs` 新增公开方法 `ask_tool_forced`(additive),`ask_tool_with_policy` 增 `pub(crate) forced` 参数(对外不可见);④ 其余:0f46449(BM25 搜索预算)、1e3ec91(shell 会话输出缓冲)、9af93b0(python/ts SDK 磁盘缓冲,本仓不消费)、dec0ada(品牌残留/fmt)、测试基建四提交(d45e2ab 共享脚本化假 LLM 网关 wire 级 + 5de8cf1 plan 会话 68 条 + 60d3295 网关能力 + 31aeaba/7a89764 网关 CI 门禁)。本仓库代码适配:**无**(公开 API 面全部增量式);行为验证:新增功能用例 W16(`tests/functional/test_flow.py` 越界写强制审批 —— `$HOME` 探针目标弹 `APPROVAL NEEDED` + `[y/n]`,批准后落盘工作区外,旧行为 PathEscape 硬拒不可能落盘),COVERAGE.md §1 W 组行 + §7 计数同步。验证:`make check` / `cargo test --workspace` / fmt / clippy `-D warnings` 全绿;功能覆盖层唯一失败面即 D17(banner 视口存量,新旧指针 A/B 同样失败,与本批无关);覆盖自审通过。文档同步:COVERAGE.md §6 新增 D17(resume 回填历史被 banner 点阵画挤出 34 行视口,`test_session.py` P3/P4/P8/P9 假红 —— 76667d4 提交信息已承认但未入册,本批补记) |
| `2eb2937` | 指针 31aeaba → 2eb2937(v0.1.17-67 → -77;**main force-push 重写**:31aeaba 等价重放为 9992df9 一线 + 6 个新功能/修复提交,共 18 提交)。引擎侧关键变化:① `3a7a493` **F19 Persona / 用户偏好接线** —— zhuye-memory 增 `persona.toml` 档案解析与 `PreferenceStore`(`$ZHUYE_HOME/preferences.json`,pending/active/rejected 状态机);zhuye-core `M4Deps` 增三字段 `persona_enabled` / `persona_paths`(工作区在前、用户级在后取第一个存在者)/ `preferences_path`(pre_loop 每 turn 注入,仅 active 参与;`AgentState` 每 turn 新建使缓存天然 turn 作用域);`AgentConfig` 增 `subagent_scope` 标记与 `PromptSnapshotSlot.mutable_memory` / `mutable_persona` 可变注入段新鲜度校验(内容变化 → 快照判失效 → 按新值重渲染一次);exec 新增 `tools/preference.rs` 工具(observe 走审批门记 pending / list 只读)与引擎 CLI `preference` 子命令(ls/accept/reject/forget,审批门用户侧);② `d9fc197` 子代理角色提示词与工具变体按模型智能切换(subagent 工厂 spawn 时按子代理实际模型解析 `subagent.explorer` 等 section,explorer 兜底 `system_prompt` 改**空串** —— 启动期焊死文案即失去按模型切换能力);③ `d5fc97f` Google AI(Gemini)线格式(`endpoint = "google"`,zhuye-llm `providers/google.rs` +1471,additive;本仓 ModelRegistry 消费点零适配);④ `2eb2937` **子代理越界写恒为硬拒** —— `ToolContext.subagent_scope` 置位时 sandbox 的 AskApproval 分支直接 PathEscape,堵住「父级 `tool = "write" allow` 权限规则把强制询问静默直通」的逃逸向量;主线程「越界写经审批」语义不变(W16 不受影响);⑤ 其余:CI 方案两提交(仅 develop/tag)、品牌门禁脚本解析收窄、测试基建三提交(gateway runner 补拷 / 计数 518→520 / CI 接入)。本仓库接线四处:① `build_m4` 补 `M4Deps` 三新字段(`persona_enabled = cfg.active.persona.unwrap_or(true)`、`persona_paths` 同 exec 口径、`preferences_path = $ZHUYE_HOME/preferences.json`);② 注册 `zhuye_exec::PreferenceTool`(crates/zhuye-cli **新增 zhuye-exec path 依赖** —— 该 crate 是工具唯一导出源,workspace 镜像声明原有);③ 新增 headless 子命令 `preference`(cli/preference.rs 照搬引擎 `runtime/zhuye-cli/src/commands/preference.rs`;没有它 pending 永远无法转 active,注入循环断链);④ `build_m5` explorer 兜底 `system_prompt` 改空串(与 exec bootstrap_m5 对齐)。协议层零变更(TUI 适配面不受影响);`PromptSnapshotSlot` 两新字段由引擎 resume 路径自填,本仓 resume.rs 不直接构造。测试:功能用例 ×6 —— T12 / T13(persona 注入与显式关闭,以 `/status` 组成计量 `system_prompt` token 做同沙箱基线对照:注入严格增大 / 关闭相等;system prompt 不上屏,echo 回显远超视口滚出,组成计量是屏上唯一稳定锚)、W17(preference 全链路:observe 走审批门 → pending 落盘且不注入 → `zhuye-cli preference accept` → 同会话下一 turn 注入;注入断言以 model-io trace 请求 `system` 为锚 —— `/status` 是历史行,旧面板拷贝会被 wait_text 误配不可二次读数;trace 异步刷写需轮询)、C13–C15(preference CLI:空库占位 / 未知 key no-op 不写盘 / reject-forget 状态机循环);cli_core.sh 补 preference 参数面 6 断言;COVERAGE.md §1 矩阵三行 + F19 装配行 + §2 明细 6 行 + §3 CLI 清单 14→15 + §4 接线面行 + §7 计数(227→233,cli_core 45→74)。文档同步:crate 篇契约 13(F19 四件同步门)、cli 篇契约 7 + 导航行、根导航表 headless 行、README / README.en CLI 章节、docs/architecture.md 双语分层表 |
| `9d7def3` | 指针 2eb2937 → 9d7def3(引擎 1 提交,**上游 Windows 用例门控**;同批附本仓 D17 修复,见下)。`fix(hooks)`:zhuye-hooks `shell.rs` 的 `matcher_does_not_skip_non_tool_events` 回归用例按 `cfg(unix)` 门控 —— 该用例以真 `sh` 往返(`printf ran >> marker`)断言非工具事件不被 matcher 跳过,Windows 无 `sh`(ShellHook spawn 恒败、marker 不存在)断言 NotFound panic,被本仓 Windows `cargo test --workspace` 判红(本仓 cargo 自动成员吸收 submodule 测试目标;引擎自有 CI 不跑 Windows 故上游未拦住)。与 `hook_subprocess_cannot_see_secret_env` 的宽断言不同,这条硬依赖 sh 语义,门控写法沿 `metadata.rs` `copy_xattrs_individually` 修复字条先例。本仓同批 D17 修复(`tui/mod.rs`):resume 场景(`prior_messages` 非空)收起 banner 点阵画 —— 恢复屏幕总高 34 行视口装不下回填历史,顶部用户消息滚出屏顶致 P3/P4/P8/P9 恒红;恢复屏幕属于历史,点阵画是首屏装饰,全新启动 banner 照常(B1/B2/B2a 不受影响)。P3/P4/P8/P9 转绿,功能覆盖层自 76667d4 起首次全绿 |
| `df4081d` | 指针 9d7def3 → df4081d(引擎 4 提交:修复与测试基建批次)。引擎侧:① `e5079d9` **MCP 工具注册表竞态** —— bootstrap_m6 启动期注册从并发 spawn 任务收拢进 internal_rx 串行循环(`Started` 与 `ToolsChanged` 共用 `sync_mcp_server_tools`,按 manager 权威快照对账并先于 McpServerStarted 发出),manager.rs 快照版本校验与写入合并单次写锁,消除「ToolsChanged 刚反注册旧工具、迟到的启动任务拿陈旧快照又插回」;② `df4081d` **配置监听虚假热重载** —— `ConfigWatcher::try_reload` 的 Debug 串哈希去重对含多键 HashMap 的配置半数概率误触发空 diff 重载,改结构相等比较(引擎侧,本仓经 ConfigWatcher 透明受益);exec `handle_reload` 仅在模型/端点/窗口覆盖相关段变化时才 `apply_to_registry` 重建连接池;③ `0b69d12` 回归修复 —— `ToolError` serde 内部标签枚举拒绝字符串 newtype 变体导致 ShellHook/WasmHook 在 PostToolUseFailure 序列化阶段静默失效(私有 `ToolErrorWire` 线格式代理,Rust 签名零破坏,本仓透明)、plugin `CommandRegistry::register_user_dirs` 多目录合并(此前 `~/.zhuye/commands` 空目录会整体覆盖工作区命令;本仓经 `bootstrap_plugins` 门面透明受益);④ `331a54e` 能力覆盖计数 520→522 + shell 钩子测试补 unix 门控。本仓库接线两处镜像 + 七处缺口补齐(对表 exec headless 审计):**镜像** ① `bootstrap_mcp` 启动注册收拢进串行循环(提取 `sync_mcp_server_tools`,复用本仓单测锚定的 `removed_mcp_tools` 求差集,spawn 任务只留 start_server);② `config_reload::handle_reload` 补 `registry_cfg_changed` 守卫(纯函数 + 单测:仅 `model_group`/`active`/`model`/`context_windows`/`model_discovery` 五段变化才重建池)。**缺口** ③ `MemoryTool` 注册(exec bootstrap_m4 有、本仓漏 —— 模型侧只有 `/memory` slash 的 UI 面,agent 自身读写不了记忆;随 `zhuye_memory::bootstrap_stack` 切换,兼容 `ZHUYE_MEMORY_BACKEND=sqlite`);④ compact **主前缀槽**(`CompactPrefixSlot` 经 build_m4 新参传入,摘要器 `with_main_prefix_provider` 复用主循环前缀命中主缓存,AgentConfig `with_compact_main_prefix_slot` 共享 —— e52bfda 行「未接线留观」清账);⑤ 压缩触发阈值窗口联动(`compactor_config_with_window`,每模型窗口 × `[compact].trigger_ratio`,替换一刀切旧默认);⑥ `[sandbox]` 段执行面(`with_sandbox_default/writable/network`,经 `OsSandbox::resolve`;此前只桥接 env 供 /status 展示,执行面是死配置);⑦ `[model].reasoning_effort` 初始思考强度(`with_initial_effort`)+ ⑧ `[routing.main.complexity]` effort→模型分级路由(`with_effort_model_routes`)—— 两者此前均为死配置;⑨ `tool_defer_enabled`(tool-defer 门控插件映射,默认关,此前显式启用是死配置);⑩ models.dev 目录后台刷新(`zhuye_llm::refresh_if_stale`,mock / `ZHUYE_MODELS_DEV_REFRESH=0` 跳过)。测试:config_reload ×1(`registry_rebuild_gated_on_model_related_sections_only`);`make check` / `cargo test --workspace`(153 二进制全绿)/ fmt / clippy `-D warnings` / 功能覆盖层全绿。文档:crate 篇契约 14(装配对表单点)、COVERAGE.md §4 接线面扩行 |
| `e8b04b3` | 指针 df4081d → e8b04b3(引擎 27 提交:**Model Routing Plugin v2 + Smart Switch 钱包配额 + 后台驱动/热重载全面对齐**)。① **Plugin v2 与模型路由迁移**:引入 `zhuye-model-routing` 依赖及根 `[workspace.dependencies]` 镜像,`bootstrap` / `config_reload` 切换至 `bootstrap_plugins_v2` / `reload_plugins_v2`,挂载 `ModelRoutingPlugin::from_zhuye_config`(接管复杂度/fallback/冷却与 `models.dev` 刷新,移除 `with_effort_model_routes` 与手动刷新)及 `register_user_commands`(`.zhuye/commands` + `$ZHUYE_HOME/commands`);`ChatComposer::set_plugin_commands` 补 `sync_popups()`,热重载经 `ConfigReloaded { plugin_commands }` 刷新弹窗命令;`/status` 增 `routing: model-routing=… · smart-switch=… · coordinator=…`。② **Smart Switch 9 类钱包配额与组耗尽告警**:`build_quota_tracker` 映射 DeepSeek / Moonshot / SiliconFlow / StepFun / OpenRouter / Novita / ZhipuBalance / AiHubMix / NewAPI 凭据并接 `SmartSwitchController`(门控于 `bundled_plugin_enabled("smart-switch")`)及 `tui/mod.rs` 后台轮询(`ZHUYE_SMART_SWITCH_POLL_SECS`);`views/routing_status.rs` 补 `GroupDrained` 格式化与 `update_drained_groups` 恢复重告警;`tui/conversion.rs` `QuotaExhausted` 在 `max_tokens == 0 && used_tokens == 0` 钱包模式改余额不足文案。③ **启动/参数/热重载与驱动对齐**:`TuiArgs` 增 `--full-auto`(别名 `--yolo`,与 `--plan-mode` 互斥 → `PermissionMode::Bubble`);`SlashCommand::Compact` 开启 `supports_inline_args`,经 `SlashOutcome::Compact { instructions }` 与 `submit_compact` 支持 `/compact <focus>`;`bootstrap` / `bootstrap_wiring` 对齐 `TaskManager::with_hook_engine`、`<workspace>/.zhuye/permissions.toml` `project_store`、`default_skill_dirs`(`.agents/skills`)、`data_path_or_relative`、`apply_active_tool_filter`(`tools`/`disabled_tools`)、`effective_context_window_overrides` + `zhuye_llm::set_context_window_overrides`、`factory.set_parent_config`、`ActivityLogger` `pump_events`、`AgentsMdHook`、`CrossSessionRecallHook`、`CronTool` + `spawn_cron_driver`、`wire_goal_queue_plugin`、`spawn_memory_consolidation_task`、`spawn_autopilot_driver`、`compactor_base.set_trigger_policy`、`apply_hook_toggles`;`config_reload.rs`(`ConfigReloadDeps` + `CancellationToken`)完整对齐 `zhuye-exec/src/reload.rs`(含 `mcp_manager.reload`、`apply_coordinator_from_config`、`set_token_budget` / `set_max_iterations` / `set_child_registry` / `enable_cache_warming`、async `resolve_model_spec` + `SessionConfigured` 等)。④ **CLI 与并发锁**:`cli/preference.rs` 改 `zhuye_memory::update_preferences` 跨进程文件锁;`cli/traces.rs` 与 `picker/traces_overlay.rs` 遵循 `[telemetry].dir`。测试:新增 Rust 单测 10 条 + 功能用例 8 条(B16 `--full-auto` / S9 `/compact <focus>` / S10 `/status` routing / W18 `AGENTS.md` / W19 `.zhuye/commands` / H8 402 钱包 failover / H9 `model-routing` 分级路由与禁用门控 / C16 `traces ls [telemetry].dir`)+ `cli_core.sh` 参数断言 |
| `d3a8be1` | 指针 e8b04b3 → d3a8be1(v0.1.19-4,**Background Watch 后台任务监控 + 执行面残留对账全收口**)。引擎侧:新增默认开启 bundled 插件 `background-watch`(`BackgroundWatchPlugin::with_policy`,暴露 `background_wait` / `background_kill` 工具与防轮询 hook、开启空闲自动唤醒 `bg-wake-*`)、协议 `EventMsg::BackgroundTaskUpdated(BackgroundTaskEvent)` 与 `Op::KillBackgroundTask { task_id }`。本仓库接线:① `conversion.rs` + `adapter.rs` + `events.rs` 补 `BackgroundTaskUpdated` 全状态映射与 `state.bg_tasks` upsert + Notice 行,并识别 `bg-wake-*` `TurnStarted` 不污染 `user_prompt_turns`;② `bootstrap.rs` 挂载 `BackgroundWatchPlugin::with_policy(thread.background_watch_policy())`,补齐 `with_approval_context(factory.approval_context())`、resume 恢复 `last_prompt_snapshot` + `recovered_tool_executions` + `unsettled_inputs` 启动告警;③ `bootstrap_wiring.rs` + `bootstrap.rs` 装配 `SideChannelDriver`(`build_side_channel_factory`,隔离工具并摘除 `recorder`)并打通 `/side <msg>` / `/btw <msg>`(`Op::StartSideChannel`)与 autopilot 旁路;④ `/ps` 列实时 `BackgroundTaskQueue` 快照、`/stop [id]` 与 `/clean` 派发 `Op::KillBackgroundTask`、`/tasks` overlay 增 `Background` 分区、`/status` 增 `background: watch=on/off · active=N`、`help_lines()` 同步。测试:Rust 单测(conversion ×2 / adapter ×2 / tasks_pager ×1 / tui ×1 / bootstrap_wiring ×1)+ 功能用例(S11 `/side` / T17 后台自动唤醒+`/ps`+`/tasks` / T18 `/stop` 强杀 / T19 `disabled_plugins=["background-watch"]` 禁用门控 / T20 `background_wait` 工具) |
| `b65a330` | 指针 d3a8be1 → b65a330(v0.1.19-7,**CI 门禁事故修复批次**;引擎侧 3 提交:`8025be9` 上游 develop 三处门禁修复 + `95307a8` Windows unused_mut 修复 + 合并提交)。**① Windows 编译面**:`zhuye-recovery` 的 `active_files.rs` 符号链接逃逸用例把 `#[cfg(unix)]` 门控打在 `msgs.push(...)` 语句上,Windows 侧该语句消失后 `let mut msgs` 再无写入点,`-D warnings` 把 unused_mut 升为硬错误 —— 本仓 `cargo test --workspace --all-targets` 在 Windows 上编译失败(本仓 cargo 自动成员吸收 submodule 测试目标;引擎自有 CI 的 Windows job 只跑 `-p zhuye-tools -p zhuye-config -p zhuye-core -p zhuye-rollout --lib`,不含 zhuye-recovery,故上游未拦住)。上游修法:门控从语句移到 **vec 元素**上,`mut` 整个去掉,两个平台都不再有未使用绑定。本仓无消费点适配。**② 本仓 Windows-only clippy**:`windows_sandbox_prompts.rs` 的 `AskForApproval::from(p.approval)` 命中 blanket `From<T> for T` 恒等实现,被判 useless_conversion —— 该文件是 `#[cfg(target_os = "windows")]`,故只在 Windows 编译面出现;改为直接取 `p.approval`(`AskForApproval` 是 Copy)。**③ macOS runner 标签**:见「CI 修复记录」小节。验证:本地交叉 `cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu` 从 3 错误降到 0(需 mingw-w64:`brew install mingw-w64`);`cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets --locked -- -D warnings` / `cargo test --workspace --locked --all-targets` 全绿 |
| `611b20c` | 指针 b65a330 → 611b20c(**submodule 全功能同步与接线批次**)。① **依赖镜像与引导收口**：`Cargo.toml` 镜像 `zhuye-session`/`zhuye-secrets`/`zhuye-pipeline`（`make check-mirror` 85 项同步）；`bootstrap`/`bootstrap_wiring` 将遥测、脱敏、M4/coordinator、配额、活动日志与 plan/edit hook 委托 `zhuye_session`，`config_reload` 收口用 `old.diff(new).affects_model_registry()` / `section_names()`。② **Headless CLI 23 子命令齐备**：补齐 `exec`、`serve`、`login`、`init`、`mcp`、`config`、`secrets`、`doctor`、`models`、`plugin`（含 `marketplace`）、`skill`、`lsp`、`hooks`、`task`（含 `team`）、`pipeline`、`update`、`version` 以及 `discussion ls` / `workspace ls`。③ **TUI 启动参数与 slash / picker 转正**：`TuiArgs` 补 `--agent`/`--prompt-profile`/`-i|--image`/`--plugin` 并精确保持 `--plan-mode` 与 `--full-auto`/`--fullscreen`、`-c`/`-r`/`--resume` 互斥；转正 `/memories`、`/agent`、`/debug-config`（`popup_visible: false`）、`/title`、`/hooks [ls|enable|disable]`、`/skills reload`、`/side [ls|cancel]`、`/fork <name>`、`/rewind`（传精确 `to_turn_id`）；`skills_hub` 改接真实 `SkillsCatalog` + `bundled_skills()`。④ **MCP elicitation 与事件面**：`bootstrap_mcp` 登记 `factory.approval_context().mcp_elicitations`（先于发事件）+ `ZHUYE_MCP_ELICITATION_TTL_SECS` 超时 `cancel` 保底；TUI 渲染交互式 `Link`/`Form` 弹窗并回执 `Op::McpElicitationResponse`；`PermissionBubble`/`CollabMessage` 渲染为 Notice。⑤ **测试与自审**：`coverage_audit.py --strict`（77 唯一命令 / 87 全名+别名 / 11 picker 零差集）、`cli_core.sh`、`cli_modules.sh`、`test_cli.py`（C17–C21）、`test_boot.py`（B17–B18）、`test_slash.py`（S12）与 `test_plugin.py` 示例插件路径修正（G1–G4 恢复真跑）全部通过 |
| `7157b5d2` | 指针 611b20c → 7157b5d2(v0.1.19-18,**引擎架构深化 + `experimental` 特性门控批次**)。引擎侧:① 新增 `zhuye-session` 共享装配层(`extensions` / `queue_driver` / `tools` 五件会话工具实体),`zhuye-exec` 的 `CronTool`/`GoalTool`/`MemoryTool`/`PreferenceTool`/`QueueTool` 改由 `zhuye_session` re-export;② `zhuye-core` 新增 `ledger`(会话账本与恢复水合唯一事实源)/ `prompt_cache`(请求级系统提示词前缀缓存与原子失效)/ `reminder`(统一 `<system-reminder>` 信封)三个模块,`AgentConfig` 增 `inheritable_policy()` 子代理统一策略继承、`pre_hydrated` 预水合投影与 `loop_guard` 会话级循环失控守卫;③ `zhuye-exec` stdout 写入收口到 `SessionEventBus` 单写线程(activity 审计由总线 tee,不再双写);④ 17 个 crate 的实验性能力模块统一门控到 `[features] experimental`(postgres 会话后端 / SSE Redis / CoW 沙箱 / egress 白名单 / Windows 沙箱 FFI / 上下文治理 / LLM 审批评审器 / 长尾记忆 / 混合检索 / 特征位注册表 / 提示词 mentions+rules / code_mode / 任务图 / 流水线动态流 / 长程自治 / 外部 agent 编排 / 子代理治理 / `RoleBinding`+`CapabilitySlots` 等)。本仓库代码适配五处:① 根 `[workspace.dependencies]` 对 16 个引擎 crate 加 `features = ["experimental"]` 镜像声明 + `crates/zhuye-cli/Cargo.toml` 新增同名 feature(`default = ["experimental"]`),**保证「submodule 的所有功能都能在当前项目内使用」**;② `zhuye_stream::GoalProbe` / `GoalProbeSnapshot` / `GoalProbeStatus` / `with_goal_probe` 已从引擎删除(目标多轮编排收敛到 runtime 层 `zhuye_session::start_queue_driver`,`zhuye-stream` 只做持久化 FIFO + 原子认领/结清),`bootstrap_wiring::wire_goal_queue_plugin` 改为委托 `zhuye_session::wire_goal_queue_plugin`(与 `zhuye-exec` / `ZhuyeBuilder` 同口径,跨层 150ms 轮询探针彻底移除);③ `spawn_cron_driver` 改委托 `zhuye_session::wire_cron_scheduler`、`register_tui_m4_tools` 改委托 `zhuye_session::register_session_m4_tools`(消除 TUI 侧与引擎侧各写一份的装配漂移),五件会话工具改用新归属 `zhuye_session::*`;④ `zhuye_core::config::PromptSnapshotSlot` 新增 `permission_mode` / `tools_fingerprint` 两字段,`bootstrap.rs::restore_prompt_snapshot_if_matching` 补齐并改用共享 API `zhuye_core::ledger::extract_mutable_sections_from_system_json` 还原 `mutable_memory` / `mutable_persona`(修跨重启前缀缓存打不中);⑤ `cli/doctor.rs` 的 postgres 会话后端随引擎门控改为 `#[cfg(feature = "experimental")]` 双分支(同引擎 `zhuye-cli` 口径)。依赖面:`wasmtime` / `wasmtime-wasi` 36.0.22 → **36.0.24**(对齐引擎 RustSec 批次 RUSTSEC-2026-0633/0634/0637/0638/0639/0640/0642/0646/0648),`url` 2.5.8 → 2.5.9;`make check-mirror` 通过(85 项镜像 + lints 规则) |
| `e790f44c` | 指针 7157b5d2 → e790f44c(v0.1.19-30,**沙箱 `.git` 保护 + Goal 停机语义 + 子代理审批来源**;引擎 12 提交)。引擎侧:① `[sandbox].protect_git` 三态(`None` 默认保护且 `FullAccess` 回合放开,`Some(true)` 始终只读,`Some(false)` 允许写工作区 `.git`,`.agents`/`.aws`/`.zhuye` 仍硬拒);② Goal 未设 `token_budget` 不再套 `DEFAULT_TOKEN_BUDGET` 误停,新增 `GoalStopReason::{BudgetLimited,RepeatedBlocker,NoProgress}` 与 `NO_PROGRESS_THRESHOLD`,停机发明确 `ErrorEvent`;`[goal].max_turns` 经 `apply_zhuye_config` 写入 `with_goal_max_turns`;③ `ApprovalRequestEvent` 增 `source_role` / `source_session_id`,子代理转发时标注来源;④ 子代理继承父审批/沙箱/`Compactor`(`set_parent_config` 已接);⑤ dev/test profile 改 `line-tables-only` + 包级 `debug=0`,`make gc` 适配 Cargo 1.100。本仓库接线:① `resolve_sandbox_baseline` 返回 `protect_git`,任一沙箱字段(含仅 `protect_git`)都解析 os 沙箱开关,主会话与 `SideChannelSecurity` 调 `with_sandbox_protect_git`(避免 `with_sandbox_default(None)` 盖掉共享层);② 审批弹窗来源行 + 通知摘要「子代理 <role>:」;③ `/goal` 无参显示「不设上限」与无进展计数;停机错误沿既有 `EventMsg::Error`。本批无新增 experimental 模块,feature 面不扩。测试:Rust 单测(sandbox 基线 / side-channel protect_git / conversion 来源 / 审批条来源 / goal 预算与停滞)+ `build_tooling.sh` 断言 18→24 |
| `038b4e47` | 指针 e790f44c → 038b4e47(v0.1.19-31,引擎 1 提交,**上游测试锁**)。`zhuye-tools` 的 `untrusted_force_sandbox_preserves_allow_git_write` 是同文件沙箱测试族里唯一没持 `SANDBOX_ENV_LOCK` 的:并发跑时其它用例 `unsafe` 改 `ZHUYE_SANDBOX_OS_LEVEL`,与本次 `sandbox-exec` 交错会打穿 `.agents` 的 Seatbelt deny(macOS CI flaky,单跑必过)。补全程持锁并 `#[allow(clippy::await_holding_lock)]`。改动只在 `mod tests`,公开 API / 协议 / 配置 / experimental 模块零变化。本仓库代码适配:**无**(e790f44c 的 `protect_git` / Goal 停机 / 审批来源接线继续覆盖全部消费点;feature 面不扩,「submodule 的所有功能都能在当前项目内使用」仍由既有 `experimental` 镜像 + `experimental_surface` 门禁保证)。 |
| `2e903947` | 指针 038b4e47 → 2e903947(v0.1.20,引擎 15 提交,**Stage 2 默认内建插件套件 + OAuth 凭据池 + S1–S4 里程碑批次**)。引擎侧:① OAuth 凭据面(`zhuye-secrets` 加密负载与 `secret://` 引用、`zhuye-config` 凭据池挂 OAuth 解析器与 cursor endpoint、`zhuye-llm` 动态凭据解析 + 401 单次强刷续期 + 供应商配额适配、`CredentialConfig` 增 `auth_mode` / `extra_headers`);② S1–S4(插件基础设施收敛、模型三元组冷却/熔断器/免费池合规、SpillLocator 隔离定位/记忆租约/技能候选区/TurnMeterSnapshot、沙箱出口白名单/ApproveEdited 重验/执行引擎就绪);③ Stage 2 默认插件套件:`zhuye-session` 新增 `bundled_plugins`(arena / btw / deliverables / memory_curator / workflow_dag)与 `plugins.rs` **单一事实源** `default_runtime_plugins`(13 件内置)+ `thread_plugin_sinks` + `reload_runtime_plugins`,`PluginBootstrapOptions` 增 `prompt_sections_sink` / `traffic_transforms_sink`;④ 协议 additive:`EventMsg::WorkspaceChanges`(回合收尾工作区变更聚合,`deliverables` 插件产出)与 `ReviewDecision::ApproveEdited { edited_args }`;⑤ 门控收缩:`code_mode`(zhuye-tools)/ pipeline `durable`+`flow`(zhuye-pipeline)/ sandbox 多段(zhuye-sandbox)的 `#[cfg(feature = "experimental")]` **移除**(提升为稳定),无新增门控。本仓库接线(编译错误驱动的 8 处 + 1 处对齐):① `bootstrap.rs` 9.5 段插件挂载从手工两件(ModelRouting + BackgroundWatch)收口到 `zhuye_session::default_runtime_plugins` + `thread_plugin_sinks`(对齐 c4fee41b 的 Stage 2 同步挂载语义);② `bootstrap.rs::restore_prompt_snapshot_if_matching` 补 `frozen_sections_fingerprint: None`(磁盘恢复兼容口径);③ `bootstrap_wiring.rs::apply_feature_sections` 透传 `[tool_results].emit_locator`;④ `tui/conversion.rs` 新增 `WorkspaceChanges` → 「📦 回合交付物」Notice 投影(>8 文件折叠、`★` 标注 presented、空摘要丢弃);⑤ `tui/key_router.rs` 审批标签补 `ApproveEdited` 穷尽分支(TUI 暂无参数编辑入口,桌面端专用);⑥ 三处测试构造点补 `CredentialConfig.auth_mode`/`extra_headers`、`config_reload.rs` 测试补双 sink 字段;⑦ `experimental_surface.rs` 补 `zhuye_stage2_default_plugin_suite_is_reachable`(25→26 项断言,锚定 Stage 2 稳定消费面)。依赖镜像:`make check-mirror` 一次通过(86 项,`zhuye-audit` / `sha2` 等先前批次已备)。测试:Rust 单测(conversion `workspace_changes_*` ×2 + experimental_surface +1 + adapter live 上限 + bootstrap turn-meter 禁用)+ 功能用例 T21(git 工作区回合交付物摘要上屏)、V10(长单行回复不顶掉用户消息行);`cargo fmt` / `clippy -D warnings` / `make check` / 全 functional 套件全绿。**连带修复三处 TUI 侧问题**(接 Stage 2 套件后由功能层回归暴露,根因不在引擎契约而在渲染层与插件语义):① **滚动区兼容实现**(`term/viewport.rs`):ratatui `scroll_region_up/down` 发 `CSI S`/`CSI T`,**pyte 完全不支持这两个序列**(其 CSI 分派表无 `SU`/`SD`,也无任何 scroll 方法)→ 同一串字节在真实终端会滚、在 pyte 里被静默忽略,屏幕状态分叉 → 视口增高时清屏把刚插入 scrollback 的**用户消息行**清掉(一度 16 例回归);改用 `CSI M`(DL)+ `CSI L`(IL)组合实现等效滚动语义,pyte 与真实终端一致。② **live 区未提交上限**(`adapter.rs` `MAX_UNCOMMITTED_LIVE_BYTES`=256):流式提交以换行为边界,不含换行的长行会一直留在 live 区,回合中途堆积让 live 区高度突增 → 视口突增 → 同样把用户消息行卷走;超限时补一个软换行让稳定行及时提交(`state.live` 与流收集器同步补,否则 `committed_live_len` 字节偏移错位会 panic)。③ **`turn-meter` 默认禁用**(`bootstrap.rs` `tui_disabled_plugins`):该插件按 `DynamicReminder` 槽注入「当前回合计量」段,而引擎把 DynamicReminder 段作为**一条新的 User 消息**注入上下文 —— 每轮迭代的最后一条 user message 变成 `<plugin-reminder>` 提醒段而非用户输入(对真实 provider 是语义污染,对本地 mock server 直接回显提醒,H4/H7 断言的 `MOCK REPLY: <用户输入>` 变成 `MOCK REPLY: <system-reminder>`);该计量信息 TUI 侧无独立消费面(`/status` 已展示),故默认不挂载(`tui_disabled_plugins` 追加禁用项);用户经 `[plugins].enabled_plugins` 显式启用时不追加禁用项(禁用清单优先级高于启用清单) |
| `e10ad34e` | 指针 2e903947 → e10ad34e(v0.1.23,引擎 25 提交 = 17 提交能力批次 + 8 提交尾段,**插件分发平台化 + 请求级动态提醒批次**;协议层零变更,experimental 门控零增删,`zhuye-config` 与 `zhuye-exec/src` 零变更,`cargo check` / 镜像校验 86 项零漂移)。引擎侧:① `zhuye-plugin` 支持独立插件 `.tar.gz`/`.tgz` 归档直装(防 zip-slip / 拒绝软硬链接 / 恢复 `bin/` 可执行位 / 归档内定位唯一插件根)与多架构二进制探测(`${PLUGIN_TARGET}`/`${PLUGIN_PLATFORM}`/`${PLUGIN_OS}`/`${PLUGIN_ARCH}`/`${PLUGIN_EXE}` 占位符 + `bin/<target-triple>/` 优先、平台 slug 次之、扁平回退);② 插件托管的 MCP Server 透传 `ZHUYE_PLUGIN_CONFIG_JSON` 与宿主 `ZHUYE_HOME`/`ZHUYE_MEMORY_BACKEND`/`ZHUYE_ROLLOUT_BASE`(显式声明优先,防 Windows MCP 子进程落到 `%TEMP%`);③ privacy-masking 把 `[sanitize].marker` 纳入「已脱敏」识别(`safe_markers`,自定义标记不被赋值形态正则二次掩码)—— 经 `zhuye_session::default_runtime_plugins` 自动生效,本仓 bootstrap 零改动;④ turn-meter 等 `DynamicReminder` 改**请求级**尾部注入(`AgentState::pending_plugin_reminder`,不写历史 / rollout;修掉逐迭代持久化撑爆上下文与 rapid-refill 误熔断),提示词缓存锚点跳过 `<system-reminder>` user 消息;⑤ hooks Windows 直执行解析(整条命令是磁盘可执行文件时不再硬跑 `sh -c`)与 ComSpec 回退;⑥ 新增 `zhuye-memory-distill` 端侧 GGUF 记忆沉淀独立插件 crate —— 按其自身 AGENTS 禁止事项**不进**本仓 `[workspace.dependencies]`(与 `zhuye-browser` 同类,不在依赖图,`cargo metadata` 已验证);⑦ `zhuye-plugin` 新依赖 `tar`/`flate2`(workspace 继承,根清单原已镜像)+ `tempfile = "3"`(直声明,无需镜像);⑧ 尾段 8 提交(62ddd352..e10ad34e):版本 bump 0.1.22 / 0.1.23、README 徽章、CI 拆分常驻 `docs-gate` 与文档变更跳过重型流水线、release workflow 加 `paths-ignore`、SDK 官网地址、差分测试 flaky 修复 —— **零 `.rs` 变更**,`plugins/` / 打包脚本 / catalog 零变更。另:引擎各 crate 的 `version.workspace = true` 在本仓解析为**父仓库**根 `[workspace.package]`(0.1.5,与依赖继承同一机制),上游版本 bump 对本仓构建图不可见,`Cargo.lock` 无需跟随。本仓接线:① `plugin install` 帮助文案与 `cli/plugin/mod.rs` 契约注释补归档直装(C22 行为锚点:归档直装 + `.zip` 拒绝);② `mock_anthropic_server.py` 按上游契约跳过 `<system-reminder>` user 消息并新增 `recorded_last_users` / `reminder_skips` 记录通道(H10 行为锚点:显式启用 turn-meter 后回复仍回显真实输入、提醒确实上 wire 且被跳过、会话 JSONL 不含 `plugin-reminders`);③ `tui_disabled_plugins` 注释与 crate 篇契约 ③ 随新机制更新 —— **默认禁用决策不变**(提醒仍占据请求尾部 user 槽位,真实 provider 侧语义污染仍在);④ `tests/COVERAGE.md` 新增批次行 + C22/H10 条目;⑤ **裸名 Release 平台下载**(新增 `cli/plugin/release.rs`,C23):`plugin install <name>` 对不含路径分隔符且本地不存在的输入,读内嵌 submodule `plugins/catalog.toml` SSOT → 按本机 target triple 挑资产 → sha256 fail-closed → 交给引擎 `install_local` 归档直装;Rust 侧 dev-deps 新增 wiremock / tar / flate2(仅测试面,主依赖零新增);⑥ **接线审计修复 —— 校验和载体**(指针前移到 e10ad34e 时对真实 Release 核对才发现):主 `v*` Release(`release.yml`)把逐资产 `.sha256` 合并为一份 `SHA256SUMS.txt` 后 `rm -f *.sha256`,附件里**没有** sidecar;逐资产 sidecar 只见于 `plugin-<name>-v*` 独立插件 Release(且至今未发布过)。而 catalog 全部 `release_tag = "latest"` 落在主 Release,原实现只认 `<资产 URL>.sha256`,对线上恒 404 —— 单测与 C23 的 mock 自洽,把缺口遮住了。改为聚合清单优先(**存在即权威**,缺条目不降级去猜 sidecar)、sidecar 回退、皆无即 fail-closed,且先取期望校验和再下载归档(缺载体不浪费流量)。教训:**凡消费上游发布产物的接线(资产命名 / 校验载体 / 平台矩阵),升级指针时都应对真实 Release 核对一次,mock 自洽不等于线上可用**。测试:`cargo test -p zhuye-cli` 全绿(lib 1651 passed / 19 ignored,26 项 experimental 断言不变);release.rs 单测 8 → 15 项(聚合清单解析 ×3 + 聚合清单真装 / 清单篡改 / 缺条目不降级 / 无载体不下载归档),变异验证:摘掉聚合清单分支即 3 项全链路单测翻红而原 8 项照常通过(旧套件抓不到此缺陷);功能层 C23 扩为三种真实布局(主 Release 聚合清单 / 独立插件 sidecar / 无载体)并断言实际请求的端点;对真实 v0.1.23 Release 隔离走查 `plugin install kms` 成功,校验和与 `SHA256SUMS.txt` 逐字符一致;`cargo fmt` / `clippy -D warnings` / `make check` / `make check-mirror`(86 项)/ `cargo build --release --locked` 全过;能力覆盖层 275 通过(4 条差分需双二进制跳过)+ cli_core 99 + cli_modules 65 + build_tooling 24、覆盖自审零差集、e2e-gateway 136 断言全绿 |
| `b8b12892` | 指针 e10ad34e → b8b12892(引擎 2 提交 = `355cb459` 新增 `zhuye-code-search` 插件 crate + `b8b12892` 补其能力覆盖测试与 CI 构建;**零 `.rs` 变更于既有 crate**,协议层 / experimental 门控 / `zhuye-config` / `zhuye-exec/src` 全零变更,镜像 86 项零漂移)。引擎侧:① 新增 `crates/integrations/zhuye-code-search`(代码索引检索 shim,`plugins/code-search` 的能力本体,二进制 `zhuye-code-search-server`):Remote(直连 `coidx-http-server` REST)/ Local(自动建 `$ZHUYE_HOME/code-search/index` 并双向代理本机 `coidx-mcp-server`,注入 `readOnlyHint`、隐藏无 `gitserver` 的 `file_log`/`diff`、括号包裹默认 `repo`/`branch` 过滤)/ Degraded(标准 `isError: true` + 修复指引,不阻断宿主)三态;显式 `mode = "remote"` 缺 `base_url` 或显式 `bin_dir` 找不到二进制必须报错进降级态,不得静默切换;URL 禁内嵌明文凭据,`admin_token` 仅对 `/api/admin/*` 携带且脱敏。② `plugins/code-search`(plugin.toml + `.mcp.json` + commands + skills,含 `ui_hints` 的 `extension_center` 条目)登记进 `plugins/catalog.toml`,**`kind = "binary-local"`**(与 `browser` 同类:只出 `scripts/build_code_search_plugin.sh`,不产出 Release 资产);③ `scripts/package_plugin.sh` 内置 `code-search` 默认值,且可选资产目录扩到 `commands hooks skills agents`;④ 引擎 CI / `tests/run_all.sh` 构建面加 `-p zhuye-code-search`,新增 `tests/functional/runtime/test_code_search_plugin.py`(546 行)。本仓接线:① **不进依赖图** —— 按上游该 crate 的禁止事项(与 `zhuye-browser` / `zhuye-memory-distill` 同类),根 `[workspace.dependencies]` 不镜像,`cargo metadata` 已验证不在构建图,`make check-mirror` 86 项零漂移;② **裸名安装拒绝口径锚定** —— `cli/plugin/release.rs` 只放行 `kind == "binary-release"`,`code-search` 天然被拒;补模块注释与单测排除名单(判定只看 `kind`,不猜目录名),并新增 C24 行为锚点(注入必连不上的 `ZHUYE_PLUGIN_RELEASE_API`,错误仍必须是 catalog 本地拒绝文案而非 HTTP 失败 —— 若按目录名误判成分发型,会打到 `releases/latest` 找一个永不存在的资产,报成误导性的「平台缺失」);③ **目录安装路径锚定** —— 新增 C25:`plugin install <plugins/code-search>` 经引擎 `install_local` 成功、可 list / enable(写隔离 HOME 的 config.toml)/ uninstall,这是该插件在本仓唯一的可安装形态。④ `ui_hints` 本仓无消费面(`grep` 确认 `all_ui_hints` / `extension_center` 在 `crates/` 零引用),**留观不接** —— 记入 COVERAGE §未覆盖项,待 TUI 扩展中心落地后同批接线。验证:`cargo check -p zhuye-cli --all-targets` / `make check-mirror`(86 项)/ `cargo test -p zhuye-cli`(lib 1651 passed / 19 ignored,experimental 26 项断言不变) / `cargo fmt --all -- --check` / `cargo clippy -p zhuye-cli --all-targets --locked -- -D warnings` 全过;功能层 C22–C25 + cli_core / cli_modules 全绿、覆盖自审零差集 |
| `2b723bc2` | 指针 b8b12892 → 2b723bc2(**post-v0.1.24 架构收敛 + 插件 preset / 目录去前缀批次**,引擎 7 提交)。引擎侧:① 39 个 workspace crate 目录与 `package.name` 统一去掉 `zhuye-` 前缀(lib 保持 `zhuye_*`);② 引入 `PluginProfile::{Standard, Pure}` 与 `plan-mode` / `goal-mode` / `smart-prompt` 插件化(`default_runtime_plugins` 经 `zhuye_session::plugins` 单一事实源装配);③ 协议新增 `EventMsg::{PluginsConfigured, PluginState}`,工具层移除 `[tool_defer]` 静态门控(归入插件控制);④ `[goal]` config 段移除,`wire_goal_queue_plugin` 按 `PluginProfile` 门控,`zhuye_session::build_side_channel_factory` 收口旁路装配(支持 `session_side_channel_post_m4_hook`)。本仓接线七处:① **双层包名镜像与脚本适配** —— 根 `Cargo.toml` 镜像 39 个无前缀包路径(16 个实验性 crate 维持 `features = ["experimental"]`)并保留 `zhuye-* = { package = "...", ... }` 兼容别名;`scripts/check_workspace_mirror.py` 双向校验别名与路径;`scripts/create_tag.sh` 锁文件检查改按 `zhuye-agent/Cargo.toml` 成员列表判定;② **`TuiArgs` 与插件门控** —— `lib.rs` 增 `--disable-plugin` 与 `--plugin-profile`(`--profile`);`bootstrap.rs` 按 `bundled_plugin_enabled_with_profile` 对齐 `--plan-mode` fail-closed、hook / tool / lsp 门控、`initial_prompt_selection` + `thread_runtime_plugin_extras_with_selection` 与 `wire_goal_queue_plugin`,并抽出 `CliPluginOverrides` + `watcher_seed_config` 传给 `tui/mod.rs` / `config_reload.rs`,防止 `~/.zhuye/` 运行时写盘触发 `ConfigWatcher` 虚假重载冲掉 CLI 覆盖;③ **旁路装配收口** —— `bootstrap_wiring::build_side_channel_factory` 委托 `zhuye_session::build_side_channel_factory(..., session_side_channel_post_m4_hook(true))` 并在外层保留 `prompt_guard`/`guard_stats` 设置;④ **协议事件与浮层** —— `events.rs`/`adapter.rs`/`conversion.rs` 接入 `PluginsConfigured`(静默更新 `plugin_capabilities`)与 `PluginState`(更新状态 + `🔌 插件状态` Notice);`tui/overlay.rs` `open_prompt_picker` 改读 `thread.plugin_snapshot_provider("smart-prompt")` 的 `ActivePromptPolicySnapshot`;`picker/plugin_overlay.rs` 新增 `load_plugins_with_profile` 同时列 `Installed Plugins` 与 `Builtin Bundled Plugins` + 生效 profile;`/status` 展示 `plugins: profile=...`;`/goal` 在 `goal-mode` 未启用时抑制乐观提示;⑤ **CLI 同步** —— `cli/plugin/mod.rs` 支持 `@builtin` 与裸名及 `Pure` 白名单,`cli/config.rs` 与 `cli/doctor.rs` 补 `plugins.profile`;⑥ **可达门禁** —— `experimental_surface.rs` 增 `zhuye_v024_plugin_profile_and_protocol_are_reachable`(26 → 27 项);⑦ **实测排障经验**:发现 `ConfigWatcher` 以 CLI 覆写后的 `runtime.config` 起跑时,任何 `~/.zhuye/` 写盘均会导致读取磁盘原始 `config.toml` 后误报 `变更段: plugins` 并抹除 CLI `--disable-plugin`/`--plugin-profile`,由 `watcher_seed_config` + `CliPluginOverrides` 根治。验证:`make check-mirror`(86 项)/ `cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets --locked -- -D warnings` / `cargo test --workspace --locked`(`zhuye-cli` lib 1658 passed / 19 ignored + bin 1 passed + experimental_surface 27 passed)/ `coverage_audit.py --strict`(77 命令 / 11 picker 零差集)/ `./tests/run_all.sh functional`(pytest 285 passed, 4 skipped + cli_core 103 + cli_modules 65 + build_tooling 24)/ `./tests/run_all.sh e2e-gateway`(140 passed)全绿 |
| `bb118374` | 指针 2b723bc2 → bb118374(v0.1.24-16,**引擎性能与安全加固批次**;引擎 8 提交,含 `perf-security-hardening` 分支合流)。引擎侧:① `perf(engine)` —— 引擎运行时、脱敏正则集、WASM 预链接与 AST 解析性能优化;② `fix(security)` —— 沙箱 / FFI 内存安全 / WASM 与传输层 P0 隐患修复,`zhuye-sandbox` 接线 AppContainer 属性列表(Windows 拒编与合并格式漂移);③ `fix(tools)` —— 输出截断用例按平台分叉断言(修 Windows CI 失败);④ `fix(ci)` —— nightly 下载发布基线只匹配主运行时归档;⑤ `fix(config)` —— 热重载套用 CLI 覆盖层(避免 `--disable-plugin` 被磁盘配置冲掉)。本仓接线:① **依赖镜像** —— 根 `[workspace.dependencies]` 补 `zeroize = "1.8"`(引擎 `zhuye-secrets` 新增:机器密钥 / 派生密钥 / salt 落盘前清零,`Zeroize` / `Zeroizing`;`fs2 = "0.4"` 为 crate 内直声明无需镜像),`make check-mirror` 通过(87 项);`Cargo.lock` 随新增依赖更新;② **CI 编译面改 nextest** —— `test` job 由 `cargo test` 改 `cargo nextest run --profile ci --workspace --locked --all-targets --no-fail-fast` + 补 `cargo test --doc`(nextest 不跑 doctest),新增根 `.config/nextest.toml`(`[profile.ci]`: `retries = 2` + `final-status = "pass"`),兜住 submodule 侧纯时序敏感 flaky(COVERAGE D23: `core` 的 `session_stream_events_have_monotonic_seq` 在 CI 负载下偶发只收到 1 条赋号事件)—— submodule 是只读消费边界不能在其内改,**恒定失败的用例三次全红仍判红**,重试只兜时序抖动;③ **Windows panic 恢复序列修复**(COVERAGE D24)—— `term/terminal.rs::write_panic_restore_sequences` 原用 `crossterm::queue!`,而 crossterm 在 Windows 上对 `DisableMouseCapture` 走 WinAPI 分支并要求「原始控制台模式」已被 `EnableMouseCapture` 初始化,恢复路径常发生在鼠标捕获从未启用的场景 → crossterm 报 `Initial console modes not set` 且 `?` 传播导致**整条恢复序列写不出去**(`test (windows)` 恒红);改为手写 ANSI 字节(备屏 `?1049l` / 鼠标 `?1006l ?1015l ?1003l ?1002l ?1000l` / 粘贴 `?2004l` / 光标 `?25h` / 滚动区 `?r`),语义仍为「尽力复位」,回归单测 ×3;④ **Windows ConPTY 步骤挂死修复**(COVERAGE D25)—— `tests/conpty.py` 的 `PtyProcess.read()` 是阻塞调用(底层 socket 无超时),调用方写在 `while time.monotonic() < deadline:` 里的超时判断**永远轮不到执行**,`functional suite (windows)` 在 ConPTY 步骤挂死 3 小时导致 workflow 判红;新增 `_read_nonblocking(process, timeout)` 直接对 `process.fileobj` 设 socket 超时后 `recv`,三处读点全改;⑤ **文档** —— `tests/COVERAGE.md` 增 D24 / D25 两行并更新 D23 状态;`tests/AGENTS.md` 增「CI 编译面用 nextest(带失败重试)」小节;`crates/zhuye-cli/src/tui/AGENTS.md` 契约 ③ 补「panic 恢复序列必须手写 ANSI」条目。验证:`make check-mirror`(87 项)/ `cargo fmt --all -- --check` / `cargo clippy --workspace --all-targets --locked -- -D warnings`(0 错)/ `cargo nextest run --profile ci --workspace --locked --all-targets --no-fail-fast`(6209 passed / 21 skipped)/ `cargo test --workspace --locked --doc`(全绿)/ `coverage_audit.py --strict`(77 命令 / 11 picker 零差集)/ `./tests/run_all.sh functional`(pytest + cli_core + cli_modules + build_tooling 全绿)/ `./tests/run_all.sh e2e-gateway`(140 passed)/ Windows 交叉编译 `cargo build -p zhuye-cli --target x86_64-pc-windows-gnu` 通过。**已知未修**:引擎侧 `zhuye-sandbox` 的 `windows_ffi.rs:316` 在 Windows target 下命中 clippy `map_unwrap_or`(引擎只读边界,不在本仓改;且 CI clippy 矩阵仅 ubuntu + macos,不阻塞门禁) |

## CI 修复记录

### macOS runner 标签钉到 x64(2026-12)

`ci.yml` 此前四个 job(clippy / test / functional-suite / nightly-quality)都用
`macos-latest`。该标签解析到 `macos-26-arm64`,而 **arm64 池在高峰期会被占满**:
2026-12-03 那次运行,三个 macOS job 排队 15 分钟仍拿不到 runner,被 GitHub 以
「The job was not acquired by Runner of type hosted」取消 —— 整条 workflow 判红,
**而代码本身没问题**(同一次运行的 ubuntu 门禁全绿)。

同批实测(临时探针工作流,五个标签同时投):

| 标签 | 架构 | 排队 | 结果 |
| --- | --- | --- | --- |
| `macos-26-intel` | x64 | 26s | ✅ |
| `macos-15-intel` | x64 | 43s | ✅ |
| `macos-latest` | arm64 | 35s | ✅(本次侥幸拿到) |
| `macos-15` | arm64 | 732s | ⚠️ 等了 12 分钟 |
| `macos-26` | arm64 | — | ❌ 17 分钟仍未拿到 |

结论:arm64 池是瓶颈,x64 池稳定且快。本仓库 macOS 上**无架构相关代码**
(唯一的 `target_arch` 分支在 zhuye-agent 的 seccomp/BPF 里,被
`#[cfg(target_os = "linux")]` 门控,macOS 不编译),x64 与 arm64 行为等价 ——
因此 macOS job 统一改用 x64 标签。

实现:`ci.yml` 顶层加一个锚点 `x-macos-runner: &macos-runner macos-15-intel`,
四个 job 的矩阵统一写 `runner: *macos-runner`,换池只改这一处。

> **注意**:GitHub 的 `runs-on` 数组是「全部标签都要匹配」(官方文档:
> "your workflow will execute on any runner that matches **all** of the
> specified `runs-on` values"),**不能**靠写多个标签做 fallback。要换池
> 只能整体改这一个标签 —— 自托管 runner 同理(标签数组是合取匹配)。

### 本地验证 Windows 编译面

Windows 编译面可以在 macOS 上交叉验证(需要 mingw-w64:`brew install mingw-w64`):

```bash
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
cargo test  --workspace --all-targets --target x86_64-pc-windows-gnu --no-run
```

这条路径能在提交前发现 `#[cfg(target_os = "windows")]` 代码里的 lint 问题
(unused_mut / useless_conversion 这类只在 Windows 编译面出现的告警),
不必等 CI 才发现。

### 哑 pty 夹具的裸 ESC 竞态(2026-12)

`functional suite (ubuntu)` 的 e2e-gateway 门禁曾报
`plugin_slash_and_gates · 场景在时限内跑完` → `提示词未被提交(25s 内无输入
回显或回合活动)`,屏幕尾部全空(COVERAGE D26)。

根因在**测试设施**:`tests/functional/tui_pty.py` 的 `KEY_SEQS["esc"]` 发的是
裸 `ESC` 单字节。crossterm(`event/sys/unix/parse.rs`)的 ESC 分支里,
`buffer[0] == ESC` 且 `buffer.len() >= 2` 时会把 `buffer[1]` 按 **`Alt+<key>`**
解析 —— **ESC 本身被吞**,后继字节的首字符也变成 Alt+字符。

哑 pty 下「按 Esc」与「后续输入」是否落在**同一次 read** 取决于 app 当时的
调度:CI 负载高时 app 未被及时调度 → 二者合并成一次 read → 竞态必现
(本地快机几乎撞不上,故「本地 0/4 复现、CI 必现」)。后果:浮层没关掉、
紧随其后的提示词被浮层吞掉、回合永不开始。

修法:`KEY_SEQS["esc"]` 改用 **`ESC ESC`** —— 终端的**字面 Escape 约定**,
crossterm 遇 `buffer[1] == ESC` 直接产出**单个** `KeyCode::Esc`,既不吞 ESC
也不改写后继字节。真实终端同样接受该约定,**产品侧不改**。

复现与回归:
- 复现:把「Esc + 提示词」强制合并成一次 `os.write`,用场景真实代码路径跑出
  **逐字一致**的报错(裸 ESC 复现 / `ESC ESC` 全绿);
- 回归:`test_pty_helpers.py` U13 / U14(设施层字节序列)+
  `test_overlay.py` O6b(**行为层**:一次 write 发出 `ESC ESC` + 文本,断言
  浮层确实关闭且文本完整回显);变异验证:改回裸 `ESC` 三条全红。

同批把 `tests/live/cli_e2e_lib.py` 的「无回合活动」快速失败阈值 25s → 60s
(`_NO_ACTIVITY_FASTFAIL_SECONDS`):该阈值是**快速失败通道**(提示词压根没进
app 时早失败并打出屏幕尾部),不是场景墙钟;25s 在 CI 高负载下会把真问题
误判成超时,60s 既覆盖负载抖动又远小于场景墙钟(网关模式 180s)。

## 提交 / PR

- commit message 用简洁的 `type: 摘要`（feat / fix / docs / test / chore / refactor）。
- PR 请描述动机、改动点和验证方式（跑了哪些测试 / 手工冒烟步骤）。
- 涉及 submodule 指针变更的 PR 请单独说明。

## 发布前审查

发版前跑一次全量审查，覆盖**编译面 + 行为面 + 全链路网关 + 覆盖自审**：

```bash
make release-check
```

它依次执行：

1. `./tests/run_all.sh` —— Rust 编译面（`cargo test` / `clippy -D warnings` /
   `fmt` / `doc`）+ 能力覆盖层（真二进制 + pty 的 289 条收集用例，其中 4 条差分场景默认 SKIP，+ CLI 参数矩阵）；
2. `./tests/run_all.sh e2e-gateway` —— 真实 HTTP/SSE 全链路网关门禁（本地假 provider，8 组 21 场景，零 token）；
3. `tests/tools/coverage_audit.py --strict` —— 确认「声明的 slash 命令」
   全部有行为级用例。

三者任一失败即**不应发版**。功能覆盖矩阵（含已知产品限制、已知缺陷、
未覆盖项的诚实清单）见 [tests/COVERAGE.md](tests/COVERAGE.md)。

> 发布用的是 `./scripts/build.sh --dist`，它只负责构建与打包，**不含**测试。
> 审查与打包是两步：先 `make release-check`，再 `make dist`。

## 报告问题

- 开 issue 时附：操作系统、终端（iTerm/tmux/...）、复现步骤、
  `~/.zhuye/logs/tui-<日期>.log` 的相关片段（注意脱敏）。
- 渲染类问题请附截图或屏幕文本 dump；崩溃类附 panic 全文。

## 行为准则

参与本项目即表示同意 [行为准则](CODE_OF_CONDUCT.md)。
