//! 引擎「实验性能力面」可达性回归门禁。
//!
//! ## 为什么有这个文件
//!
//! 引擎(submodule `zhuye-agent/`)自 v0.1.19-18(`7157b5d2`)起,把一批能力模块
//! 统一门控在 `[features] experimental` 下 —— 共 17 个 crate:
//!
//! | crate | experimental 模块 | 能力 |
//! |---|---|---|
//! | `zhuye-compact` | `context_gov` | 上下文治理(溢出句柄 / 输出预算自适应 / 缓存友好度) |
//! | `zhuye-hooks` | `extended` / `reviewer` | hook 体系扩展 + LLM 审批评审器 |
//! | `zhuye-memory` | `insight::longtail` / `lifecycle::{evolution,extract}` / `retrieval::hybrid` | 长尾事实 / 候选抽取 / 混合检索 |
//! | `zhuye-prompt` | `mentions` / `rules` | `@file` 提及解析 + 提示词规则引擎 |
//! | `zhuye-tools` | `execution::code_mode` | 代码模式调用计划 |
//! | `zhuye-llm` | `routing::{RoleBinding,CapabilitySlots}` | 实验性角色 / 能力槽位绑定 |
//! | `zhuye-config` | `flags` | feature flag 注册表(阶段 + env/config 覆盖) |
//! | `zhuye-permissions` | `safety` | live policy 热切换 / 提权票据 / 子代理只读降级 |
//! | `zhuye-rollout` | `artifacts` / `session_store` | GenUI 产物仓 + 会话索引与血缘 |
//! | `zhuye-sandbox` | `cow` / `egress` / `windows` / `windows_ffi` | CoW 隔离 / 网络出口管控 / Windows 沙箱与 FFI |
//! | `zhuye-stream` | `postgres_session` / `sse_redis` | PostgreSQL 会话后端 / SSE Redis 回放 |
//! | `zhuye-core` | `misc` | 引擎杂项(F63/F64/F65) |
//! | `zhuye-task` | `task_graph` | 任务依赖图 + 重复检测 |
//! | `zhuye-pipeline` | `durable` / `flow` | 持久执行(断点续跑)+ 动态工作流控制流 |
//! | `zhuye-goal` | `autonomy` | 长程自治(Ralph 循环 + 舰队看门狗 + ship gate) |
//! | `zhuye-subagent` | `external` / `governance` | 外部 agent 编排 + 子代理治理 |
//!
//! 本仓库的硬要求是**「submodule 的所有功能都能在当前项目内使用」**。因此根
//! `[workspace.dependencies]` 对上述 16 个引擎 crate 统一带 `features = ["experimental"]`,
//! `crates/zhuye-cli/Cargo.toml` 也声明同名 feature 且 `default = ["experimental"]`。
//!
//! **本文件是这条要求的可执行断言**:任一 experimental 模块未在本仓开启,或引擎
//! 把它挪了位置 / 改了公开路径,本文件都**编译不过**(而不是等到某天某个功能
//! 悄悄不可用)。同时对若干纯函数做运行时行为断言,确认「可达」不等于「空壳」。
//!
//! ## 维护口径
//!
//! - 引擎新增 experimental 模块 → 在本文件补一行断言(否则等于默认放弃该能力);
//! - 引擎把 experimental 模块提升为稳定面 → 本文件对应行删除,并在
//!   `AGENTS.md` 关键约束 3 记录 feature 策略变更。

use std::any::type_name;

// ── abilities 层 ──────────────────────────────────────────────────────────

/// `zhuye-compact::context_gov` —— 上下文治理(溢出句柄 / 输出预算 / 缓存友好度)。
#[test]
fn zhuye_compact_context_gov_is_reachable() {
    // 输出预算自适应:剩余 token 越少,建议上限越小(不得反向放大)。
    let (cap, _) = zhuye_compact::context_gov::adaptive_output_cap(1024, 4096, 8192);
    let (tight, _) = zhuye_compact::context_gov::adaptive_output_cap(1024, 512, 8192);
    assert!(cap > 0, "基础输出预算上限必须为正");
    assert!(
        tight <= cap,
        "剩余 token 收紧时输出预算上限不得放大(cap={cap} tight={tight})"
    );
    // 稳定前缀长度:相同前缀应被识别为可复用段。
    // 语义:返回公共前缀的**字节**长度(逐 char 比较,按 `len_utf8()` 累加),
    // 便于直接与缓存分片的字节偏移对齐。
    let shared = "系统提示词公共前缀";
    assert_eq!(
        zhuye_compact::context_gov::stable_prefix_len(shared, shared),
        shared.len(),
        "完全相同的串其稳定前缀长度应等于其字节长度"
    );
    assert_eq!(
        zhuye_compact::context_gov::stable_prefix_len("abc", "xyz"),
        0,
        "无公共前缀时长度必须为 0"
    );
    assert_eq!(
        zhuye_compact::context_gov::stable_prefix_len("prefix-suffix", "prefix-other"),
        "prefix-".len(),
        "公共前缀应截到第一个差异字符处"
    );
}

/// `zhuye-hooks::extended` —— hook 体系扩展(新钩点 + HTTP/prompt-judge 形态)。
#[test]
fn zhuye_hooks_extended_is_reachable() {
    let prompt = zhuye_hooks::extended::render_judge_prompt("是否安全", "rm -rf /tmp/x");
    assert!(
        prompt.contains("是否安全") && prompt.contains("rm -rf /tmp/x"),
        "judge prompt 必须同时含判据与待审对象"
    );
    // 类型可达性(编译期断言)。
    let _ = type_name::<zhuye_hooks::extended::HookRegistry>();
    let _ = type_name::<zhuye_hooks::extended::HookDecl>();
}

/// `zhuye-hooks::reviewer` —— LLM 审批评审器 + 不变地板 + 连续拒绝熔断。
#[test]
fn zhuye_hooks_reviewer_is_reachable() {
    let _ = type_name::<zhuye_hooks::reviewer::ModelReviewer>();
    let _ = type_name::<zhuye_hooks::reviewer::ReviewerConfig>();
    let _ = type_name::<zhuye_hooks::reviewer::InvariantFloor>();
}

/// `zhuye-memory` 长尾事实 —— `insight::longtail`。
#[test]
fn zhuye_memory_longtail_is_reachable() {
    let _ = type_name::<zhuye_memory::insight::longtail::GroundedFact>();
    let _ = type_name::<zhuye_memory::insight::longtail::LongTailStore>();
    let _ = type_name::<zhuye_memory::insight::longtail::TemporalEdge>();
}

/// `zhuye-memory` 混合检索 —— `retrieval::hybrid`(RRF 融合 + 余弦相似度)。
#[test]
fn zhuye_memory_hybrid_retrieval_is_reachable() {
    let keyword = vec!["rust".to_string(), "tui".to_string()];
    let semantic = vec!["tui".to_string()];
    let hits = zhuye_memory::retrieval::hybrid::fuse_rrf(&keyword, &semantic, 10);
    assert!(!hits.is_empty(), "两侧都有命中时 RRF 融合不得返回空");
    assert!(
        hits.iter().any(|h| h.id == "tui"),
        "双侧命中的文档必须出现在融合结果里"
    );
    let sim = zhuye_memory::retrieval::hybrid::cosine_similarity(&[1.0, 0.0], &[1.0, 0.0]);
    assert!((sim - 1.0).abs() < 1e-6, "同向量余弦相似度必须为 1");
}

/// `zhuye-memory` 候选抽取 / 演化 —— `lifecycle::{extract,evolution}`。
#[test]
fn zhuye_memory_lifecycle_experimental_is_reachable() {
    let _ = type_name::<zhuye_memory::lifecycle::extract::MemoryFact>();
    let _ = type_name::<zhuye_memory::lifecycle::extract::LayerPolicy>();
    let _ = type_name::<zhuye_memory::lifecycle::evolution::SkillCandidate>();
    let _ = type_name::<zhuye_memory::lifecycle::evolution::CandidateStatus>();
}

/// `zhuye-prompt::mentions` —— `@file` / `#issue` / `!PR` 提及解析 + picker 候选。
#[test]
fn zhuye_prompt_mentions_is_reachable() {
    let mentions = zhuye_prompt::mentions::parse_mentions("看 @src/lib.rs 与 #12");
    assert!(
        mentions
            .iter()
            .any(|m| matches!(m.kind, zhuye_prompt::mentions::MentionKind::File)),
        "@file 提及必须被解析出来"
    );
    let candidates = zhuye_prompt::mentions::file_candidates(&["src/lib.rs".into()], 10);
    assert!(!candidates.is_empty(), "文件候选不得为空");
}

/// `zhuye-prompt::rules` —— 提示词规则引擎(条件注入 + 就近优先 + 版本实验)。
#[test]
fn zhuye_prompt_rules_is_reachable() {
    assert!(zhuye_prompt::rules::glob_match("**/*.rs", "src/a/b.rs"));
    assert!(!zhuye_prompt::rules::glob_match("**/*.rs", "src/a/b.md"));
    let _ = type_name::<zhuye_prompt::rules::RuleSet>();
    let _ = type_name::<zhuye_prompt::rules::PromptVersionStore>();
}

/// `zhuye-tools::execution::code_mode` —— 代码模式调用计划。
#[test]
fn zhuye_tools_code_mode_is_reachable() {
    let _ = type_name::<zhuye_tools::execution::code_mode::CallPlan>();
    let _ = type_name::<zhuye_tools::execution::code_mode::PlanStep>();
    let _ = type_name::<zhuye_tools::execution::code_mode::PlanReceipt>();
}

/// `zhuye-llm::routing` 实验性槽位 —— `RoleBinding` / `CapabilitySlots`。
#[test]
fn zhuye_llm_experimental_slots_are_reachable() {
    let _ = type_name::<zhuye_llm::routing::RoleBinding>();
    let _ = type_name::<zhuye_llm::routing::CapabilitySlots>();
}

// ── resources 层 ──────────────────────────────────────────────────────────

/// `zhuye-config::flags` —— feature flag 注册表(阶段 + env/config 覆盖 + 锁定)。
#[test]
fn zhuye_config_flags_is_reachable() {
    let reg = zhuye_config::flags::FlagRegistry::new();
    assert!(reg.names().is_empty(), "新建注册表不得有内置 flag");
    let _ = type_name::<zhuye_config::flags::FlagDecl>();
    let _ = type_name::<zhuye_config::flags::FlagState>();
    let _ = type_name::<zhuye_config::flags::ReleaseStage>();
}

/// `zhuye-permissions::safety` —— live policy 热切换 / 提权票据 / 子代理只读降级。
#[test]
fn zhuye_permissions_safety_is_reachable() {
    let _ = type_name::<zhuye_permissions::safety::EscalationTickets>();
    let _ = type_name::<zhuye_permissions::safety::SubagentReadonly>();
}

/// `zhuye-rollout::artifacts` —— GenUI 产物(内容寻址 + 可见性 + 沙箱渲染策略)。
#[test]
fn zhuye_rollout_artifacts_is_reachable() {
    let _ = type_name::<zhuye_rollout::artifacts::ArtifactStore>();
    let _ = type_name::<zhuye_rollout::artifacts::Artifact>();
    let _ = type_name::<zhuye_rollout::artifacts::RenderPolicy>();
}

/// `zhuye-rollout::session_store` —— 会话索引 + 血缘 + 变更捕获。
#[test]
fn zhuye_rollout_session_store_is_reachable() {
    let _ = type_name::<zhuye_rollout::session_store::SessionIndex>();
    let _ = type_name::<zhuye_rollout::session_store::SessionEntry>();
    let _ = type_name::<zhuye_rollout::session_store::Lineage>();
    let _ = type_name::<zhuye_rollout::session_store::ChangeEvent>();
}

/// `zhuye-sandbox::egress` —— 网络出口管控(域名白名单 / 默认全禁 / 子域匹配)。
#[test]
fn zhuye_sandbox_egress_is_reachable() {
    // 语义:轻量主机名抽取(不引 url crate)—— 去 scheme / userinfo / 端口,
    // 截到第一个 `/`、`?`、`#`;authority 为空才算解析失败。
    assert_eq!(
        zhuye_sandbox::egress::host_of("https://api.example.com/v1").as_deref(),
        Some("api.example.com")
    );
    assert_eq!(
        zhuye_sandbox::egress::host_of("http://user:pass@api.example.com:8443/v1").as_deref(),
        Some("api.example.com"),
        "userinfo 与端口必须被剥掉"
    );
    assert_eq!(
        zhuye_sandbox::egress::host_of("api.example.com:443").as_deref(),
        Some("api.example.com"),
        "无 scheme 时也必须剥掉端口"
    );
    assert_eq!(
        zhuye_sandbox::egress::host_of(""),
        None,
        "空串 authority 为空,解析失败必须返回 None"
    );
    let _ = type_name::<zhuye_sandbox::egress::EgressPolicy>();
    let _ = type_name::<zhuye_sandbox::egress::EgressDecision>();
}

/// `zhuye-sandbox::cow` —— CoW 隔离后端(平台选择 + 差异契约 + 合回策略)。
#[test]
fn zhuye_sandbox_cow_is_reachable() {
    let _ = type_name::<zhuye_sandbox::cow::CowBackend>();
    let _ = type_name::<zhuye_sandbox::cow::CowWorkspace>();
    let _ = type_name::<zhuye_sandbox::cow::ChangeSet>();
}

/// `zhuye-sandbox::windows` / `windows_ffi` —— Windows 沙箱策略层与 FFI 执行层。
#[test]
fn zhuye_sandbox_windows_is_reachable() {
    let _ = type_name::<zhuye_sandbox::windows::WindowsSandbox>();
    let _ = type_name::<zhuye_sandbox::windows::WindowsSandboxConfig>();
    let _ = type_name::<zhuye_sandbox::windows::JobLimits>();
    let _ = type_name::<zhuye_sandbox::windows_ffi::Spawned>();
    let _ = type_name::<zhuye_sandbox::windows_ffi::SpawnError>();
}

// ── integrations 层 ───────────────────────────────────────────────────────

/// `zhuye-stream::postgres_session` —— PostgreSQL 会话后端 contract + stub。
///
/// 这条同时是本仓 `cli/doctor.rs` 的 postgres 诊断分支依赖的公开面
/// (`zhuye_stream::postgres_session::status_line`)—— 门控没开时 doctor 分支
/// 会退化成 "experimental feature disabled" 占位文案。
#[test]
fn zhuye_stream_postgres_session_is_reachable() {
    let line = zhuye_stream::postgres_session::status_line(None);
    assert!(
        line.contains("postgres-session"),
        "postgres 未配置时应给出 postgres-session 占位文案,实际:{line}"
    );
    let _ = type_name::<zhuye_stream::postgres_session::PostgresSessionConfig>();
    let _ = type_name::<zhuye_stream::postgres_session::StubPostgresSessionStore>();
}

/// `zhuye-stream::sse_redis` —— SSE Redis 回放 stub(多实例 Event 流共享)。
#[test]
fn zhuye_stream_sse_redis_is_reachable() {
    let _ = type_name::<zhuye_stream::sse_redis::SseRedisBackend>();
    let _ = type_name::<zhuye_stream::sse_redis::SseRedisConfig>();
    let _ = type_name::<zhuye_stream::sse_redis::SseRedisStubStatus>();
}

// ── orchestration 层 ──────────────────────────────────────────────────────

/// `zhuye-task::task_graph` —— 任务依赖图 + 重复检测 + 项目容器。
#[test]
fn zhuye_task_task_graph_is_reachable() {
    let _ = type_name::<zhuye_task::task_graph::TaskGraph>();
    let _ = type_name::<zhuye_task::task_graph::TaskNode>();
    let _ = type_name::<zhuye_task::task_graph::DuplicateDetector>();
}

/// `zhuye-pipeline::durable` / `flow` —— 持久执行(断点续跑)+ 动态工作流控制流。
#[test]
fn zhuye_pipeline_experimental_is_reachable() {
    let _ = type_name::<zhuye_pipeline::durable::RunJournal>();
    let _ = type_name::<zhuye_pipeline::durable::RecoveryPlan>();
    let _ = type_name::<zhuye_pipeline::flow::FlowSpec>();
    let _ = type_name::<zhuye_pipeline::flow::FlowEdge>();
}

/// `zhuye-goal::autonomy` —— 长程自治(Ralph 循环 + 多目标账本 + 舰队看门狗)。
#[test]
fn zhuye_goal_autonomy_is_reachable() {
    let _ = type_name::<zhuye_goal::autonomy::RalphConfig>();
    let _ = type_name::<zhuye_goal::autonomy::RalphLoop>();
    let _ = type_name::<zhuye_goal::autonomy::ShipGate>();
}

/// `zhuye-subagent::external` / `governance` —— 外部 agent 编排 + 子代理治理。
#[test]
fn zhuye_subagent_experimental_is_reachable() {
    let _ = type_name::<zhuye_subagent::external::CapabilitySet>();
    let _ = type_name::<zhuye_subagent::external::PermissionMediator>();
    let _ = type_name::<zhuye_subagent::governance::JobLedger>();
    let _ = type_name::<zhuye_subagent::governance::AimdController>();
}

// ── runtime 层 ────────────────────────────────────────────────────────────

/// `zhuye-core::misc` —— 引擎杂项(F63/F64/F65:干跑预览 / 截止时间 / 通知栈)。
#[test]
fn zhuye_core_misc_is_reachable() {
    let _ = type_name::<zhuye_core::misc::f63::DryRunPlan>();
    let _ = type_name::<zhuye_core::misc::f63::PlannedAction>();
    let _ = type_name::<zhuye_core::misc::f64::PermissionPrompt>();
    let _ = type_name::<zhuye_core::misc::f64::NotificationDelivery>();
    let _ = type_name::<zhuye_core::misc::f65::AdrEntry>();
    let _ = type_name::<zhuye_core::misc::f65::UserFacingError>();
    let _ = type_name::<zhuye_core::misc::f65::ParityDisclosure>();
}

/// 引擎新引入的三个稳定模块(非 experimental 但同批落地)——
/// 会话账本 / 前缀缓存 / 提醒信封,确认本仓消费面同样可达。
#[test]
fn zhuye_core_new_modules_are_reachable() {
    let _ = type_name::<zhuye_core::ledger::SessionLedger>();
    let _ = type_name::<zhuye_core::ledger::HydratedSession>();
    let _ = type_name::<zhuye_core::prompt_cache::PromptPrefixCache>();
    // 提醒信封:`wrap` 幂等 —— 已是 `<system-reminder>` 开头的内容不得二次包裹。
    let once = zhuye_core::reminder::wrap("内容");
    assert!(once.starts_with("<system-reminder>"));
    assert_eq!(
        zhuye_core::reminder::wrap(&once),
        once,
        "已包裹的提醒不得二次嵌套"
    );
}

/// v0.1.20(2e903947)Stage 2 新稳定面(非 experimental,但本仓 bootstrap
/// 直接消费)——默认内建插件套件单一事实源(`zhuye_session::default_runtime_plugins`
/// / `thread_plugin_sinks`)、插件宿主新内置插件、S3 SpillLocator 溢出定位、
/// pipeline `flow_runner` 检查点执行、记忆租约溯源与 `zhuye_prompt::sections`。
/// 同批升级把 `code_mode` / pipeline `durable`+`flow` / sandbox 段的
/// experimental 门控移除(提升为稳定),上方既有断言保持不变。
#[test]
fn zhuye_stage2_default_plugin_suite_is_reachable() {
    // zhuye-session:默认运行时插件清单单一事实源(bootstrap.rs 9.5 段消费)。
    let _ = type_name::<zhuye_session::DefaultRuntimePluginContext<'_>>();
    let _ = type_name::<zhuye_session::bundled_plugins::DeliverablesPlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::ArenaPlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::BtwPlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::MemoryCuratorPlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::WorkflowDagPlugin>();
    // zhuye-plugin:Stage 2 内置插件宿主面(随默认清单挂载)。
    let _ = type_name::<zhuye_plugin::PrivacyMaskingPlugin>();
    let _ = type_name::<zhuye_plugin::SpillLocatorPlugin>();
    let _ = type_name::<zhuye_plugin::SkillCuratorPlugin>();
    let _ = type_name::<zhuye_plugin::TurnMeterPlugin>();
    let _ = type_name::<zhuye_plugin::HarnessProfilePlugin>();
    let _ = type_name::<zhuye_plugin::CodeModePlugin>();
    // S3 溢出定位:结果预算超限落盘的线程隔离句柄(本仓 [tool_results]
    // 段 `emit_locator` 透传,见 zhuye_session::apply_zhuye_config)。
    let _ = type_name::<zhuye_tools::SpillLocator>();
    // pipeline `flow_runner`:DAG 统一执行 + JSON checkpoint 断点恢复。
    let _ = type_name::<zhuye_pipeline::FlowCheckpointState>();
    let _ = type_name::<zhuye_pipeline::FlowRunReport>();
    // 记忆租约溯源(S3):并发巩固的租约守卫与信息句柄。
    let _ = type_name::<zhuye_memory::ClaimLeaseGuard>();
    let _ = type_name::<zhuye_memory::ClaimLeaseInfo>();
    // prompt `sections`:插件提示词段贡献者契约与 FrozenHeader 指纹
    // (PromptSnapshotSlot.frozen_sections_fingerprint 的计算源)。
    // 指纹只承诺「内容敏感 + 稳定」:同输入同值、增删段变值(不锚定具体数值)。
    let _ = type_name::<dyn zhuye_prompt::sections::PromptSectionContributor>();
    let empty_fp = zhuye_prompt::sections::compute_sections_fingerprint(&[]);
    let one_fp = zhuye_prompt::sections::compute_sections_fingerprint(&[(
        "seg".to_string(),
        "正文".to_string(),
    )]);
    assert_eq!(
        empty_fp,
        zhuye_prompt::sections::compute_sections_fingerprint(&[]),
        "同输入指纹必须稳定"
    );
    assert_ne!(empty_fp, one_fp, "段列表变化必须改变指纹");
}

/// v0.1.24(`2b723bc2`)插件化抽离与 `PluginProfile` / 协议握手扩展可达性断言。
#[test]
fn zhuye_v024_plugin_profile_and_protocol_are_reachable() {
    let _ = type_name::<zhuye_session::bundled_plugins::PlanModePlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::GoalModePlugin>();
    let _ = type_name::<zhuye_session::bundled_plugins::SmartPromptPlugin>();
    let _ = type_name::<zhuye_plugin::native::ActivePromptPolicySnapshot>();
    let _ = type_name::<zhuye_protocol::PluginProfile>();
    let _ = type_name::<zhuye_protocol::PluginsConfiguredEvent>();
    let _ = type_name::<zhuye_protocol::BundledPluginStatus>();
    assert_eq!(
        zhuye_tools::BUILTIN_TOOL_COUNT,
        25,
        "plan-mode 三件套迁出后纯内核工具基数应为 25"
    );
    assert!(zhuye_plugin::is_bundled_plugin("plan-mode"));
    assert!(zhuye_plugin::is_bundled_plugin("goal-mode"));
    assert!(zhuye_plugin::is_bundled_plugin("smart-prompt"));
    assert!(!zhuye_plugin::bundled_plugin_enabled_with_profile(
        "plan-mode",
        zhuye_protocol::PluginProfile::Pure,
        &[],
        &[],
    ));
    assert!(zhuye_plugin::bundled_plugin_enabled_with_profile(
        "plan-mode",
        zhuye_protocol::PluginProfile::Pure,
        &["plan-mode".to_string()],
        &[],
    ));
}

/// v0.1.25(`09f58993`)运行时接线与受控 UI 插槽提示消费面断言。
#[test]
fn zhuye_v025_wiring_and_ui_hints_are_reachable() {
    let _ = type_name::<zhuye_protocol::PluginUiSlot>();
    let _ = type_name::<zhuye_protocol::PluginUiHintEntry>();
    let _ = type_name::<zhuye_protocol::PluginUiHints>();
    let _ = type_name::<zhuye_protocol::PluginUiHintContribution>();
    let ev = zhuye_protocol::PluginsConfiguredEvent::default();
    assert!(ev.ui_hints.is_empty());

    let _ = type_name::<zhuye_mcp::McpRuntimeSyncOptions>();
    let _ = zhuye_mcp::McpConnectionManager::with_runtime_sync;
    let _ = zhuye_session::wire_plugin_runtime_session;
    let _ = zhuye_session::register_context_injection_hooks;
    let tools = zhuye_session::default_tool_registry_with_options(
        Some(2),
        Some(3),
        zhuye_tools::BundledToolGates::default(),
    );
    let schema = tools
        .get("ask_user_question")
        .expect("ask_user_question")
        .parameters_schema();
    assert_eq!(schema["properties"]["questions"]["maxItems"], 2);
    assert_eq!(
        schema["properties"]["questions"]["items"]["properties"]["options"]["maxItems"],
        3
    );

    let pipe_tools = zhuye_exec::pipeline_default_tools(&zhuye_config::ZhuyeConfig::default());
    assert!(pipe_tools.get("read").is_some());
}

/// v0.1.28(`0193235b`)仓外插件迁移(`ZhuYe-Plugins`)、`notes-recall` 门控插件与
/// 新稳定消费面可达性断言。
#[test]
fn zhuye_v028_new_surface_and_plugin_release_are_reachable() {
    // 插件仓外迁移:Release 直装与 catalog 索引解析单一事实源。
    assert_eq!(zhuye_plugin::DEFAULT_PLUGIN_REPO, "Asketisch/ZhuYe-Plugins");
    assert_eq!(zhuye_plugin::CATALOG_RELEASE_TAG, "catalog");
    assert_eq!(zhuye_plugin::PLUGIN_INDEX_FILE, "plugins-index.json");
    assert_eq!(zhuye_plugin::CHECKSUM_FILE, "SHA256SUMS.txt");
    let _ = type_name::<zhuye_plugin::ReleaseLocator>();
    let _ = type_name::<zhuye_plugin::ReleaseInstall>();
    let _ = zhuye_plugin::install_from_release;
    let _ = zhuye_plugin::host_target_triple;

    // 新增门控插件 notes-recall（默认开，Pure 档位默认关）。
    assert!(zhuye_plugin::is_bundled_plugin("notes-recall"));
    assert!(zhuye_plugin::bundled_plugin_default_on("notes-recall"));
    assert!(!zhuye_plugin::bundled_plugin_enabled_with_profile(
        "notes-recall",
        zhuye_protocol::PluginProfile::Pure,
        &[],
        &[],
    ));

    // 新稳定能力面:无损 Rollout / 防篡改审计链 / 评测 / VCR / MCP 自暴露 / PolicyEngine / 协议 wire。
    let _ = type_name::<zhuye_rollout::SqliteRolloutStore>();
    let _ = type_name::<zhuye_rollout::HybridRolloutRecorder>();
    let _ = type_name::<zhuye_rollout::BlobStore>();
    let _ = zhuye_rollout::resolve_session_index_any;
    let _ = |p: &std::path::Path| zhuye_audit::AuditLog::verify_chain(p);
    let _ = type_name::<zhuye_audit::AuditChainReport>();
    let _ = type_name::<zhuye_eval::EvalRunner>();
    let _ = type_name::<zhuye_core::eval::EvalScenario>();
    let _ = type_name::<zhuye_llm::VcrCassette>();
    let _ = type_name::<zhuye_mcp::ZhuyeMcpServer>();
    let _ = type_name::<zhuye_permissions::PolicyEngine>();
    let _ = type_name::<zhuye_permissions::RiskAwareYoloClassifier>();
    let _ = type_name::<zhuye_hooks::RemoteHookBridge>();
    assert!(!zhuye_protocol::wire::OP_WIRE_NAMES.is_empty());
    assert!(!zhuye_protocol::wire::EVENT_MSG_WIRE_NAMES.is_empty());
    assert!(!zhuye_protocol::wire::ROLLOUT_RECORD_WIRE_NAMES.is_empty());
    assert_eq!(zhuye_config::schema::diff::ConfigSection::ALL.len(), 41);
    let _ = zhuye_session::bootstrap_mcp;
    let _ = zhuye_session::bootstrap_lsp;
    let _ = zhuye_session::spawn_memory_consolidation_task;
}

/// v0.1.33(`cf32c7a0`)新增协议变体、侧通道安全边界、fail-closed 入口与回合监听器可达性断言。
#[test]
fn zhuye_v033_contract_surface_is_reachable() {
    // 协议新增 InteractionKind::McpElicitation { server }。
    let kind = zhuye_protocol::InteractionKind::McpElicitation {
        server: "demo".into(),
    };
    assert!(matches!(
        kind,
        zhuye_protocol::InteractionKind::McpElicitation { server } if server == "demo"
    ));

    // SideChannelSecurity 实现 Default 并携带安全治理与预算字段。
    let sec = zhuye_session::SideChannelSecurity::default();
    assert!(!sec.approvals);
    assert!(sec.audit_log.is_none());
    assert!(sec.provenance_tracker.is_none());
    assert!(sec.spend_ledger.is_none());
    assert!(sec.max_cost_usd.is_none());

    // fail-closed 启动入口与严格配置加载、回合监听器句柄。
    let _ = zhuye_session::bootstrap_mcp_with_pending;
    let _ = zhuye_session::try_open_session_audit_log;
    let _ = zhuye_plugin::runtime::try_bootstrap_plugins_v2;
    let _ = zhuye_config::load_default_strict;
    let _ = zhuye_core::AgentThread::plugin_turn_listeners_handle;
}

/// v0.1.34(`4a37d21c`)新增协议字段、会话隔离选项、快照共享入口与安全/策划器/评测原语可达性断言。
#[test]
fn zhuye_v034_contract_surface_is_reachable() {
    // TurnCompleteEvent 新增 has_pending_continuation（false 时 wire 上省略）。
    let plain = zhuye_protocol::TurnCompleteEvent {
        turn_id: zhuye_protocol::TurnId::new(),
        usage: zhuye_protocol::TokenUsage::default(),
        status: zhuye_protocol::TurnStatus::Success,
        has_pending_continuation: false,
    };
    let val = serde_json::to_value(&plain).unwrap();
    assert!(val.get("has_pending_continuation").is_none());

    // 会话快照恢复共享入口与 M4BootstrapOptions.isolate_skills 字段类型可达。
    let _ = zhuye_core::ledger::restore_prompt_snapshot_slot;
    let _ = type_name::<zhuye_session::M4BootstrapOptions<'_>>();
    let _ = zhuye_session::bundled_plugins::memory_curator::guard_memory_review_batch;

    // 策划器文字体系/容量守卫、正向恢复追踪、回归门禁、提示词增量准入、讨论工具接线与安全原语。
    let _ = zhuye_skills::detect_unexpected_script_drift;
    let _ = zhuye_skills::check_skill_capacity_for_stage;
    let _ = type_name::<zhuye_model_routing::PositiveRecoveryTracker>();
    let _ = type_name::<zhuye_eval::RegressionGate>();
    let _ = type_name::<zhuye_eval::EarlyStopper>();
    let _ = zhuye_prompt::render_section_deltas;
    let _ = zhuye_discussion::wire_participant_tools;
    let _ = type_name::<zhuye_discussion::TerminationPolicy>();
    let _ = zhuye_permissions::is_banned_prefix_suggestion;
    let _ = zhuye_permissions::canonical_trust_scope_len;
    let _ = zhuye_sandbox::is_dangerous_spawn_env_key;
    let _ = zhuye_sandbox::is_blocked_ip;
}
