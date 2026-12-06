//! TUI 侧运行时装配:对齐 headless(`zhuye-exec`)的 M4/M5/M6/LSP 能力。
//!
//! 不能直接复用 `zhuye-exec` 的 `bootstrap_m4` —— 它依赖该 bin crate 的
//! thread-local `TOOLS` 句柄。本模块按同一逻辑移植为纯参数式函数,直接调用
//! 相同的 submodule 库 crate,让 TUI 进程获得与无头模式一致的能力面:
//! agent 定义、skills、session notes、post-compact 恢复、LLM 摘要压缩、
//! coordinator、MCP、LSP、telemetry、quota、sanitizer。

#![allow(dead_code)]

use std::path::Path;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio_util::sync::CancellationToken;
use zhuye_agent_def::AgentDefinition;
use zhuye_compact::{Compactor, LlmSummarizer, Summarizer, SummarizerError};
use zhuye_llm::{ChatMessage, SharedModelRegistry};
use zhuye_lsp::{LspConnectionManager, LspLifecycleEvent, LspTool};
use zhuye_mcp::{McpConnectionManager, McpLifecycleEvent, McpServerConfig, McpToolAdapter};
use zhuye_memory::MemoryStore;
use zhuye_prompt::PromptBuilder;
use zhuye_protocol::{EVENT_ID_NONE, Event, ThreadId};
use zhuye_skills::SkillsCatalog;
use zhuye_subagent::SubAgentFactory;
use zhuye_task::coordinator::{CoordinatorConfig, build_scratchpad_path, ensure_scratchpad};
use zhuye_tools::{SanitizeConfig, Sanitizer, ToolRegistry, ToolSource};

// v1.6 起 `DEFAULT_SYSTEM_PROMPT` 本地副本删除:默认 agent 不再携带固定
// 文案,`SystemPromptSource::BuiltinDefault` 标记让 pre_loop 按当前模型
// spec 从提示词库(`zhuye_prompt::library()`)解析 `system.main`,
// 与 headless(`zhuye-exec` bootstrap_m4)同款。

// ── 无 LLM 客户端时的 fallback 摘要器 ──────────────────────────────────

/// 始终报错,让 compactor 退回 smart_prune(与 exec 的 `NoopSummarizer` 同语义)。
pub(crate) struct NoopSummarizer;

#[async_trait::async_trait]
impl Summarizer for NoopSummarizer {
    async fn summarize_full(&self, _: &[ChatMessage]) -> Result<String, SummarizerError> {
        Err(SummarizerError::Cancelled)
    }
    async fn summarize_recent(
        &self,
        _: &[ChatMessage],
        _: Option<&str>,
    ) -> Result<String, SummarizerError> {
        Err(SummarizerError::Cancelled)
    }
}

// ── 配置整形构建器(移植自 exec/runtime_config.rs)───────────────────────

/// 把 `~/.zhuye/config.toml [sanitize]` 段接到 queue 的脱敏 pass。
/// 用户写错 `extra_patterns[i]` 时 warn 后 fallback 默认 10-pattern,不阻塞启动。
pub(crate) fn build_sanitizer(section: Option<&zhuye_config::SanitizeSection>) -> Arc<Sanitizer> {
    let cfg = SanitizeConfig {
        enabled: section.and_then(|s| s.enabled),
        marker: section.and_then(|s| s.marker.clone()),
        disable_default_patterns: section.and_then(|s| s.disable_default_patterns),
        extra_patterns: section.and_then(|s| s.extra_patterns.clone()),
        // F03:PII 档位透传(缺省由 from_config 落 Observe)。
        pii: section.and_then(|s| s.pii.clone()),
    };
    match Sanitizer::from_config(&cfg) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            tracing::warn!(error = %e, "[sanitize] 配置解析失败,fallback 到默认 10-pattern");
            Arc::new(Sanitizer::with_defaults())
        }
    }
}

/// 从 `[telemetry]` 配置构造本地 trace sink(P2 `langfuse` 云端并行投递)。
/// `enabled = false`(显式)→ `None`;缺省 → 启用,目录默认 `~/.zhuye/traces`。
pub(crate) fn build_telemetry_sink(
    cfg: &zhuye_config::ZhuyeConfig,
) -> Option<Arc<zhuye_telemetry::TelemetrySink>> {
    let default_section = zhuye_config::TelemetrySection::default();
    let section = cfg.telemetry.as_ref().unwrap_or(&default_section);
    if !section.is_enabled() {
        return None;
    }
    let base_dir = section
        .dir
        .clone()
        .unwrap_or_else(|| zhuye_telemetry::resolve_traces_dir(None));
    let session_id = uuid::Uuid::new_v4().to_string();
    // v1.x:`redact` / `max_bytes` / `record_tool_schemas` 三个配置项此前在
    // schema 里定义了但从未被读取 —— 现在经 `new_with_config` 真正生效
    // (与 headless `zhuye-exec` 的 `runtime_config::build_telemetry_sink`
    // 同款逻辑,避免 TUI 与 headless 行为漂移)。
    let write_cfg = zhuye_telemetry::TelemetryWriteConfig {
        redact: section.should_redact(),
        max_bytes: section
            .max_bytes
            .map(|n| n as usize)
            .unwrap_or(zhuye_telemetry::model::MAX_FIELD_CHARS),
    };
    let sink = zhuye_telemetry::TelemetrySink::new_with_config(
        base_dir,
        session_id,
        write_cfg,
        section.should_record_tool_schemas(),
    );

    if let Some(lf) = cfg.hooks.langfuse_tracker.as_ref() {
        if lf.enabled.unwrap_or(false) {
            if let (Some(endpoint), Some(pk), Some(sk)) = (
                lf.endpoint.as_ref(),
                lf.public_key.as_ref(),
                lf.secret_key.as_ref(),
            ) {
                if !endpoint.is_empty() && !pk.is_empty() && !sk.is_empty() {
                    let lf_cfg = zhuye_telemetry::LangfuseConfig {
                        endpoint: endpoint.clone(),
                        public_key: pk.clone(),
                        secret_key: sk.clone(),
                        batch_size: 64,
                    };
                    let exporter = zhuye_telemetry::LangfuseExporter::start(Some(lf_cfg));
                    sink.set_langfuse(exporter);
                    tracing::info!(endpoint = %endpoint, "langfuse cloud exporter 已启用");
                }
            }
        }
    }

    Some(sink)
}

/// 遍历 config 所有模型组(`[[model_group]]`,v2 唯一的模型接入单元;
/// 上游 8da90e5 起内置三段移除,旧配置经 load 迁移就地转成等价模型组)的
/// credentials,收集声明了 `quota` 的条目,注册到 `QuotaTracker`。
/// 任一组有 quota 声明 → `Some(tracker)`;全无 → `None`(向后兼容)。
///
/// 模型组只注册**显式枚举**的 `credentials`:引擎 builder 从组级 `api_key`
/// wrap 出的 default 凭据 `quota` 恒 `None`(见 `build_group_pool`),
/// 组级字段无需处理。provider 名取组 id,与 `apply_to_registry` 的池名一致。
pub(crate) fn build_quota_tracker(
    cfg: &zhuye_config::ZhuyeConfig,
) -> Option<zhuye_llm::SharedQuotaTracker> {
    use std::sync::Arc as StdArc;
    use zhuye_config::QuotaSource;
    use zhuye_llm::{
        AihubmixQuotaProvider, DeepseekQuotaProvider, KimiQuotaProvider, MinimaxQuotaProvider,
        MoonshotQuotaProvider, NewapiQuotaProvider, NovitaQuotaProvider, OpenrouterQuotaProvider,
        SiliconflowQuotaProvider, StepfunQuotaProvider, ZenmuxQuotaProvider,
        ZhipuBalanceQuotaProvider, ZhipuQuotaProvider,
    };

    let tracker = Arc::new(zhuye_llm::QuotaTracker::new());
    let mut any = false;

    fn make_provider(src: &QuotaSource) -> Option<Arc<dyn zhuye_llm::QuotaProvider>> {
        match src {
            QuotaSource::Kimi => {
                Some(StdArc::new(KimiQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Zhipu => {
                Some(StdArc::new(ZhipuQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Minimax => {
                Some(StdArc::new(MinimaxQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Zenmux => {
                Some(StdArc::new(ZenmuxQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            // v1.12 智能切换:钱包余额类九家。
            QuotaSource::Deepseek => {
                Some(StdArc::new(DeepseekQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Moonshot => {
                Some(StdArc::new(MoonshotQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Siliconflow => {
                Some(StdArc::new(SiliconflowQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Stepfun => {
                Some(StdArc::new(StepfunQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Openrouter => {
                Some(StdArc::new(OpenrouterQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Novita => {
                Some(StdArc::new(NovitaQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::ZhipuBalance => {
                Some(StdArc::new(ZhipuBalanceQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Aihubmix => {
                Some(StdArc::new(AihubmixQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Newapi => {
                Some(StdArc::new(NewapiQuotaProvider) as Arc<dyn zhuye_llm::QuotaProvider>)
            }
            QuotaSource::Volcengine | QuotaSource::AnthropicUsage | QuotaSource::OpenAIUsage => {
                None
            }
        }
    }

    // `base_url_fallback`:凭据自身未写 base_url 时的回退值(模型组为
    // 组级 base_url,再退到占位域名)。
    let mut register_provider =
        |provider: &str, creds: &[zhuye_config::CredentialConfig], base_url_fallback: String| {
            for c in creds {
                if let Some(q) = &c.quota {
                    let rt_source = q.check_via.as_ref().map(|s| match s {
                        QuotaSource::Kimi => zhuye_llm::QuotaSource::Kimi,
                        QuotaSource::Zhipu => zhuye_llm::QuotaSource::Zhipu,
                        QuotaSource::Minimax => zhuye_llm::QuotaSource::Minimax,
                        QuotaSource::Zenmux => zhuye_llm::QuotaSource::Zenmux,
                        QuotaSource::Volcengine => zhuye_llm::QuotaSource::Volcengine,
                        QuotaSource::AnthropicUsage => zhuye_llm::QuotaSource::AnthropicUsage,
                        QuotaSource::OpenAIUsage => zhuye_llm::QuotaSource::OpenAIUsage,
                        QuotaSource::Deepseek => zhuye_llm::QuotaSource::Deepseek,
                        QuotaSource::Moonshot => zhuye_llm::QuotaSource::Moonshot,
                        QuotaSource::Siliconflow => zhuye_llm::QuotaSource::Siliconflow,
                        QuotaSource::Stepfun => zhuye_llm::QuotaSource::Stepfun,
                        QuotaSource::Openrouter => zhuye_llm::QuotaSource::Openrouter,
                        QuotaSource::Novita => zhuye_llm::QuotaSource::Novita,
                        QuotaSource::ZhipuBalance => zhuye_llm::QuotaSource::ZhipuBalance,
                        QuotaSource::Aihubmix => zhuye_llm::QuotaSource::Aihubmix,
                        QuotaSource::Newapi => zhuye_llm::QuotaSource::Newapi,
                    });
                    let rt = zhuye_llm::QuotaConfig {
                        window_secs: q.window_secs,
                        max_tokens: q.max_tokens,
                        check_via: rt_source,
                    };
                    tracker.register(provider, &c.label, rt);
                    let base_url = c
                        .base_url
                        .clone()
                        .unwrap_or_else(|| base_url_fallback.clone());
                    tracker.register_credential(provider, &c.label, &base_url, &c.api_key);
                    if let Some(src) = &q.check_via {
                        if let Some(p) = make_provider(src) {
                            tracker.register_provider(provider, &c.label, p);
                        }
                    }
                    tracing::info!(
                        provider,
                        label = %c.label,
                        window_secs = q.window_secs,
                        max_tokens = q.max_tokens,
                        has_api = q.check_via.is_some(),
                        "registered token plan quota for credential"
                    );
                    any = true;
                }
            }
        };
    // 模型组(`[[model_group]]`):provider 名 = 组 id(池名即组 id,
    // 与热重载 / failover 归因维度一致)。非法 id 静默跳过 —— builder 在
    // `apply_to_registry` 期已 warn,此处不重复报。
    for group in &cfg.model_group {
        let id = group.id.trim();
        if !zhuye_config::ModelGroupSection::is_valid_id(id) {
            continue;
        }
        let fallback = group
            .base_url
            .clone()
            .filter(|b| !b.trim().is_empty())
            .unwrap_or_else(|| format!("https://{id}"));
        register_provider(id, &group.credentials, fallback);
    }
    if any { Some(tracker) } else { None }
}

// ── M4:agent 定义 / skills / notes / recovery / 压缩器 ─────────────────

/// `$ZHUYE_HOME/session-notes/<thread_id>.jsonl` 上的 note store。
/// 任何一步失败返回 `None`,caller fallback 纯内存 store,不阻塞启动。
fn build_note_store(thread_id: ThreadId) -> Option<Arc<dyn zhuye_notes::NoteStore>> {
    let home = zhuye_notes::resolve_notes_home()?;
    let dir = home.join("session-notes");
    let path = dir.join(format!("{}.jsonl", thread_id));
    match zhuye_notes::FileBackedNoteStore::open_or_create_default(&path) {
        Ok(s) => {
            tracing::info!(
                thread_id = %thread_id,
                path = %path.display(),
                "session notes 落盘已启用"
            );
            Some(Arc::new(s))
        }
        Err(e) => {
            tracing::warn!(
                thread_id = %thread_id,
                path = %path.display(),
                error = %e,
                "session notes JSONL 初始化失败;fallback 纯 RAM"
            );
            None
        }
    }
}

/// `[active] tools` / `[active] disallowed_tools` → 主 agent 定义的工具过滤字段。
/// - `tools` 非空: `def.tools` 为空 → 直接采用;否则求交(两边都列才保留);
/// - `disallowed_tools` 非空: 并集(排除是叠加语义)。
pub(crate) fn apply_active_tool_filter(
    mut def: AgentDefinition,
    cfg: &zhuye_config::ZhuyeConfig,
) -> AgentDefinition {
    let allow = &cfg.active.tools;
    let deny = &cfg.active.disallowed_tools;
    if !allow.is_empty() {
        if def.tools.is_empty() {
            def.tools = allow.clone();
        } else {
            def.tools.retain(|t| allow.iter().any(|x| x == t));
        }
    }
    if !deny.is_empty() {
        for t in deny {
            if !def.disallowed_tools.iter().any(|x| x == t) {
                def.disallowed_tools.push(t.clone());
            }
        }
    }
    if !allow.is_empty() || !deny.is_empty() {
        tracing::info!(
            allow = ?allow,
            deny = ?deny,
            "[active] 工具裁切已应用(白名单 ∩ / 黑名单 ∪)"
        );
    }
    def
}

/// 为当前 session 构造 M4 依赖项:agent 定义、skills、压缩器(LLM 摘要)、
/// 记忆、prompt 构建器、session notes、post-compact 恢复、子代理调用注册表。
///
/// 与 exec 的 `bootstrap_m4` 同逻辑;差异仅两点:`recorder` 由 caller 注入
/// (TUI 在更早处创建,需与 SubAgentFactory 共享同一 Arc),`tools` 走参数
/// (exec 用 bin crate 的 thread_local 句柄)。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_m4(
    workspace: &Path,
    agent_name: &str,
    model: &str,
    registry: &SharedModelRegistry,
    thread_id: ThreadId,
    toml_trigger_tokens: Option<u32>,
    cfg: &zhuye_config::ZhuyeConfig,
    telemetry: Option<Arc<zhuye_telemetry::TelemetrySink>>,
    recorder: Option<Arc<dyn zhuye_protocol::RolloutRecorder>>,
    tools: &Arc<ToolRegistry>,
    compact_prefix_slot: zhuye_core::config::CompactPrefixSlot,
) -> zhuye_core::config::M4Deps {
    let data_dir = zhuye_config::data_path_or_relative(&[]);

    // v1.6:按模型匹配的外置提示词库(对齐 exec bootstrap_m4)。home 在前、
    // workspace 在后(workspace 同名层优先),另兼容旧版 `~/.zhuye/prompts.md`
    // 降级为 default 层。进程级全局句柄,pre_loop 每轮 resolve。
    let ws_prompts = workspace.join(".zhuye").join("prompts");
    let home_prompts = data_dir.join("prompts");
    let legacy_prompts_md = data_dir.join("prompts.md");
    let legacy = std::fs::read_to_string(&legacy_prompts_md).ok();
    if legacy.is_some() {
        tracing::warn!(
            path = %legacy_prompts_md.display(),
            "~/.zhuye/prompts.md is deprecated; migrate to ~/.zhuye/prompts/default.md"
        );
    }
    zhuye_prompt::init_library(&[&home_prompts, &ws_prompts], legacy.as_deref());

    let ws_agents = workspace.join(".zhuye").join("agents");
    let home_agents = data_dir.join("agents");
    let mut agents = zhuye_agent_def::load_agents_dir(&ws_agents).unwrap_or_default();
    agents.extend(zhuye_agent_def::load_agents_dir(&home_agents).unwrap_or_default());
    #[allow(clippy::field_reassign_with_default)] // 与 exec 同款,耐字段增减
    let active_def = agents.remove(agent_name).unwrap_or_else(|| {
        // v1.6:默认 agent 不再携带固定文案 —— `BuiltinDefault` 来源标记让
        // pre_loop 按当前模型 spec 从提示词库解析 `system.main`(用户自定义
        // `.zhuye/agents/<name>.md` 的 `Custom` 来源则原文不动)。
        let mut d = AgentDefinition::default();
        d.name = agent_name.to_string();
        d.description = "default agent".into();
        d.system_prompt = String::new();
        d.source = zhuye_agent_def::SystemPromptSource::BuiltinDefault;
        d
    });
    let active_def = Arc::new(apply_active_tool_filter(active_def, cfg));

    // Skills:扫描默认目录清单(workspace × {.zhuye,.agents} + home × 同),
    // 顺序即同名优先级;内置 skill 包默认关闭,`[active] bundled_skills = true`
    // 显式开启,同名 skill 以文件目录扫描结果优先(`merge_bundled` 内部守卫)。
    let skill_dirs_owned = zhuye_config::default_skill_dirs(workspace);
    let skill_dirs: Vec<&std::path::Path> = skill_dirs_owned
        .iter()
        .map(std::convert::AsRef::as_ref)
        .collect();
    let skills_catalog = SkillsCatalog::new();
    skills_catalog.scan(&skill_dirs);
    if cfg.active.bundled_skills {
        zhuye_skills::merge_bundled(&skills_catalog);
    }
    let skills_catalog = Arc::new(skills_catalog);

    // 注册 `load_skill` + `read_skill_resource`(渐进披露第三级)。
    // 走 `register_runtime_tool` 应用 Runtime 源的 `Prompt` 安全 floor。
    let load_skill = Arc::new(zhuye_skills::LoadSkillTool::new(skills_catalog.clone()));
    tools.register_runtime_tool(load_skill);
    let read_skill_resource = Arc::new(zhuye_skills::ReadSkillResourceTool::new(
        skills_catalog.clone(),
    ));
    tools.register_runtime_tool(read_skill_resource);

    // Memory:经引擎 `bootstrap_stack` 装配(v1.11 M5a:`ZHUYE_MEMORY_BACKEND=
    // sqlite` 切 SQLite 条目版本库,默认保持 Markdown 旧路径;两种模式共享
    // 同一检索路由与编辑端口)。project + user 走文件,session scope 走内存
    // (进程退出即丢,对话历史已在 rollout JSONL)。
    let memory_stack = zhuye_memory::bootstrap_stack(workspace, &data_dir);
    let memory: Arc<dyn MemoryStore> = memory_stack.store.clone();
    // v1.x:memory 读写工具(引擎 exec bootstrap_m4 同口径,本仓此前漏接
    // —— 模型侧只有 /memory slash 的 UI 面,agent 自身读写不了 MEMORY.md)。
    // 写侧与 pre_loop 注入读侧共用同一 store;agent_type 取活跃 agent 名;
    // session 检索经 rollout 会话库(`with_session`)。
    let memory_tool: Arc<dyn zhuye_tools::Tool> = Arc::new(
        zhuye_exec::MemoryTool::with_editor(
            memory_stack.file.clone(),
            memory_stack.editor(),
            agent_name.to_string(),
        )
        .with_session(zhuye_rollout::path::default_base(), thread_id),
    );
    tools.register_runtime_tool(memory_tool);

    // Session notes:FIFO 30 条 + JSONL 落盘,工具写入与 pre_loop 注入读同一 Arc。
    let note_store: Arc<dyn zhuye_notes::NoteStore> = match build_note_store(thread_id) {
        Some(store) => store,
        None => Arc::new(zhuye_notes::InMemoryNoteStore::new()),
    };
    let note_tool: Arc<dyn zhuye_tools::Tool> =
        Arc::new(zhuye_notes::AddSessionNoteTool::new(note_store.clone()));
    tools.register_runtime_tool(note_tool);

    // v1.x F19:用户偏好观察工具 —— 与 pre_loop 注入侧共用
    // `$ZHUYE_HOME/preferences.json`(工具 observe 写、注入每 turn 读,
    // CLI `zhuye-cli preference accept` 在另一进程改状态)。审批门在用户侧:
    // 工具只能记 pending,模型不能自我确认(与 exec bootstrap_m4 同口径)。
    let preferences_path = data_dir.join("preferences.json");
    let preference_tool: Arc<dyn zhuye_tools::Tool> =
        Arc::new(zhuye_exec::PreferenceTool::new(&preferences_path));
    tools.register_runtime_tool(preference_tool);

    // post-compact 活跃文件恢复 + 已完成子代理调用注册表(防 LLM 重复 spawn)。
    let file_recovery = Arc::new(zhuye_recovery::ActiveFileRecovery::new(Arc::from(
        workspace.to_path_buf(),
    )));
    let subagent_registry = zhuye_recovery::SubagentRegistry::shared();

    // 压缩器:接 LLM 摘要器(Router::Compact slot,失败跨 credential failover),
    // 无可用客户端时退回 Noop(compactor 降级 smart_prune)。
    let summarizer: Arc<dyn Summarizer> = {
        // v1.5:用**已解析**的 spec 构建 routing(compact slot 的 primary
        // 必须等于真实模型)。`routing_policy()` 走同步解析,在
        // `model = "free"` 场景下拿到的是占位串,会盖掉真实 id。
        let policy = cfg.routing_policy_with(model);
        let spec = {
            let p = policy.resolve(zhuye_llm::Role::Compact).primary.clone();
            if p.is_empty() { model.to_string() } else { p }
        };
        if registry.next_for(&spec, &[]).is_some() {
            Arc::new(
                LlmSummarizer::new(registry.clone(), Arc::new(policy), spec)
                    .with_telemetry(telemetry.clone())
                    // v1.x 引擎同口径:compact 摘要请求复用主循环前缀(命中主
                    // 缓存)。槽由 bootstrap 创建并与 AgentConfig 共享(引擎每
                    // 步模型调用更新槽内容,摘要器只读)。
                    .with_main_prefix_provider({
                        let slot = compact_prefix_slot;
                        Arc::new(move || slot.read().clone())
                    }),
            )
        } else {
            tracing::info!("compact slot 无可用模型,LLM 摘要压缩不可用(smart_prune 仍生效)");
            Arc::new(NoopSummarizer)
        }
    };
    // 触发阈值:v1.x 窗口联动 —— env `ZHUYE_AUTO_COMPACT_INPUT_TOKENS` >
    // TOML(`trigger_tokens` / `trigger_ratio`)> 每模型窗口 × 比率推导,
    // 不再有一刀切默认值(1M 窗口模型在旧默认阈值下过早触发压缩)。
    let compactor_cfg = zhuye_core::config::compactor_config_with_window(
        toml_trigger_tokens,
        cfg.compact.trigger_ratio,
        cfg.configured_context_window_for(model),
        model,
    );
    // v1.4 D2 记忆固化门控(ZHUYE_MEMORY_CONSOLIDATION):默认关闭;
    // LLM 摘要器在位时才接线(Noop 提取不出内容)。
    let consolidation_scope = match std::env::var("ZHUYE_MEMORY_CONSOLIDATION")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "1" | "true" | "session" => Some(zhuye_memory::MemoryScope::Session),
        "project" => Some(zhuye_memory::MemoryScope::Project),
        "user" => Some(zhuye_memory::MemoryScope::User),
        _ => None,
    };
    // sqlite 后端下 compact 固化(append_memories 文件旁路)在统一写入端口接管前保持禁用。
    let consolidation_scope = match (consolidation_scope, memory_stack.backend) {
        (Some(_), zhuye_memory::MemoryBackend::Sqlite) => {
            tracing::info!("sqlite 记忆后端:compact 固化未接入统一变更端口,新模式下禁用");
            None
        }
        (scope, _) => scope,
    };
    let compactor_base = Compactor::new(compactor_cfg, summarizer);
    compactor_base.set_trigger_policy(zhuye_core::config::compact_trigger_policy(
        toml_trigger_tokens,
        cfg.compact.trigger_ratio,
    ));
    let compactor = match consolidation_scope {
        Some(scope) if registry.next_for(model, &[]).is_some() => {
            tracing::info!(?scope, "memory consolidation enabled");
            Arc::new(compactor_base.with_memory_consolidation(
                memory.clone(),
                scope,
                agent_name.to_string(),
            ))
        }
        _ => Arc::new(compactor_base),
    };

    // Prompt 构建器:coordinator 启用时注入命名 section(build_request 拼到 core 末尾)。
    let prompt_builder = Arc::new(Mutex::new(PromptBuilder::new()));
    let coord_cfg = CoordinatorConfig::from_env_or_config(
        cfg.coordinator
            .as_ref()
            .unwrap_or(&zhuye_config::CoordinatorSection::default()),
    );
    if coord_cfg.enabled {
        prompt_builder
            .lock()
            .upsert_section("Coordinator", coord_cfg.system_prompt.clone());
        tracing::info!(
            max_workers = coord_cfg.max_workers,
            "coordinator mode enabled; system prompt 注入到 prompt_builder"
        );
    }

    zhuye_core::config::M4Deps {
        compactor,
        memory,
        skills: skills_catalog,
        prompt_builder,
        active_agent_def: active_def,
        recorder,
        note_store,
        file_recovery,
        subagent_registry,
        // v1.6.1:`/prompt` Switch 重扫用的目录序(home 在前、workspace 在后,
        // 与启动时 init_library 同序)。
        prompt_dirs: vec![home_prompts, ws_prompts],
        // v1.x:skills 重扫目录序(workspace → home)与 bundled 表态,
        // 与 exec bootstrap 同口径注入。
        skill_dirs: skill_dirs_owned,
        bundled_skills: cfg.active.bundled_skills,
        // v1.x F19:Persona / 偏好注入源。persona.toml 工作区在前、用户级
        // 在后(取第一个存在者 —— 工作区是更具体的局,局部覆盖全局);
        // `[active].persona` 未表态默认开启(文件不存在零变化)。
        persona_enabled: cfg.active.persona.unwrap_or(true),
        persona_paths: vec![
            workspace.join(".zhuye").join("persona.toml"),
            data_dir.join("persona.toml"),
        ],
        preferences_path: Some(preferences_path),
    }
}

// ── M5:子代理工厂(call_<role>)─────────────────────────────────────────

/// 在 M4 之上构建 M5:`SubAgentFactory` + 为每个声明的 subagent spec 注册
/// `call_<role>` 工具,并补入 always-on 可见集(否则模型看不到 schema,
/// 永远无法委派)。返回 factory 供 caller 注入 runtime registry / cancel /
/// telemetry。与 exec 的 `bootstrap_m5` 同逻辑,`tools` 走参数。
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_m5(
    workspace: &Path,
    agent_name: &str,
    model: &str,
    registry: &SharedModelRegistry,
    thread_id: ThreadId,
    parent_recorder: Arc<dyn zhuye_protocol::RolloutRecorder>,
    m4: &zhuye_core::config::M4Deps,
    initial_cfg: &zhuye_config::ZhuyeConfig,
    tools: &Arc<ToolRegistry>,
) -> Arc<SubAgentFactory> {
    let _ = agent_name;
    // v1.x 功能 1:`[subagent_models]`(v2 段名,旧名 `[subagent_providers]`
    // 由引擎 load 迁移接管)独立 child registry(独立
    // base_url + api_key + model);`None` = 父子共享。
    let child_registry: Option<SharedModelRegistry> = initial_cfg.to_child_registry().map(Arc::new);
    let factory = Arc::new(SubAgentFactory::new(
        thread_id,
        model.to_string(),
        registry.clone(),
        child_registry,
        tools.clone(),
        CancellationToken::new(),
        Some(parent_recorder),
    ));
    // v1.12:子代理会话落盘 + workspace 继承(引擎 c34c5a1 的装配点契约,
    // 与 exec bootstrap_m5 同口径):子会话落**独立 JSONL**(<sessions 根>/
    // <child_id>.jsonl,SessionMeta 带 parent_session_id 与父 workspace),
    // `zhuye-cli session ls` 据血缘标注子会话。未装配时旧行为 = 内存即丢,
    // 只在父 rollout 记 Fork 血缘。
    factory.set_rollout_base(zhuye_rollout::path::default_base());
    factory.set_workspace(workspace.to_path_buf());
    factory.set_subagent_registry(m4.subagent_registry.clone());
    // 注入父 skills catalog,让 subagent 也能 LoadSkill。
    factory.set_parent_skills(m4.skills.clone());

    // 合并 subagent spec:优先级 TOML `[[subagents]]` > workspace
    // `.zhuye/subagents/*.md` > home `~/.zhuye/subagents/*.md` >
    // 硬编码 explorer(仅当全部为空时)。
    let home_subagents = zhuye_config::data_path_or_relative(&["subagents"]);
    let home_md = zhuye_subagent::load_subagents_dir(&home_subagents).unwrap_or_default();
    let ws_md = zhuye_subagent::load_subagents_dir(&workspace.join(".zhuye").join("subagents"))
        .unwrap_or_default();
    let toml_specs = initial_cfg.subagents.clone();
    let mut configs = zhuye_subagent::merge_by_priority(vec![home_md, ws_md, toml_specs]);
    if configs.is_empty() {
        configs.push(zhuye_config::SubagentSpecConfig {
            name: "Explorer".into(),
            role: "explorer".into(),
            model: None,
            // v1.13:system_prompt 留空,由 subagent 工厂在 spawn 时按
            // **子代理实际模型**从提示词库解析 `subagent.explorer`(换模型
            // 角色提示词跟随);section 缺失时工厂回落通用兜底句。与 exec
            // bootstrap_m5 同口径 —— 空串让工厂接管,不再启动期焊死文案。
            system_prompt: String::new(),
            allowed_tools: vec!["bash".into(), "read".into(), "grep".into(), "glob".into()],
            allowed_skills: vec![],
            max_turns: None,
        });
    }

    let call_tool_names: Vec<String> = configs
        .iter()
        .map(|sc| format!("call_{}", sc.role))
        .collect();

    for sc in configs {
        let spec = zhuye_subagent::SubAgentSpec {
            name: sc.name,
            role: sc.role.clone(),
            model: sc.model,
            system_prompt: sc.system_prompt,
            allowed_tools: sc.allowed_tools,
            data_transfer: Default::default(),
            max_turns: sc.max_turns,
            allowed_skills: sc.allowed_skills,
        };
        let role = sc.role;
        let tool: Arc<dyn zhuye_tools::Tool> =
            Arc::new(zhuye_subagent::CallSubAgentTool::new(factory.clone(), spec));
        // 走 `register_runtime_tool` 应用 Runtime 源安全 floor。
        tools.register_runtime_tool(tool);
        tracing::debug!(role = %role, "registered subagent spec");
    }

    // 补入 always-on 可见集:`call_<role>` 是运行时动态注册工具,不在静态
    // ALWAYS_ON_TOOLS 里;pre_loop 按 skills 计算 effective_tools,不补则
    // 模型永远看不到子代理工具 schema。
    m4.skills.add_always_on_tools(call_tool_names);

    factory
}

// ── M6:MCP ─────────────────────────────────────────────────────────────

/// 求「注册表里该 server 已注册、但新清单消失」的工具名差集。
/// `registered` 是注册表现状(权威面),`new_names` 是刷新后的完整清单,
/// `prefix` 是该 server 的工具全名前缀(`mcp__<server>__`)。
/// 事件里不带 removed:刷新与启动注册的先后不可预知,以注册表为准
/// (与 zhuye-exec bootstrap_m6 的求差集口径一致)。
fn removed_mcp_tools(
    registered: &[(String, ToolSource)],
    new_names: &std::collections::HashSet<String>,
    prefix: &str,
) -> Vec<String> {
    registered
        .iter()
        .map(|(name, _)| name)
        .filter(|name| name.starts_with(prefix) && !new_names.contains(*name))
        .cloned()
        .collect()
}

/// MCP elicitation 等待宿主裁决的默认超时（秒，可通过 `ZHUYE_MCP_ELICITATION_TTL_SECS` 覆盖）。
const MCP_ELICITATION_TTL_SECS: u64 = 300;

fn mcp_elicitation_ttl() -> std::time::Duration {
    let secs = std::env::var("ZHUYE_MCP_ELICITATION_TTL_SECS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .unwrap_or(MCP_ELICITATION_TTL_SECS);
    std::time::Duration::from_secs(secs)
}

/// 启动 `[mcp_servers]` 配置的 MCP server 集合(与 exec 的 `bootstrap_m6`
/// 同逻辑;差异:`tools` 走参数,生命周期事件发到 caller 给的 channel，
/// elicitation 回执 waiter 登记进父子共享的 `elicitation_waiters`)。
///
/// 单 server 启动失败仅 warn,不阻塞其它 server 与 agent 启动。
/// 返回 `Arc<McpConnectionManager>` 供插件层复用(资源读取工具)。
pub(crate) async fn bootstrap_mcp(
    initial_cfg: &zhuye_config::ZhuyeConfig,
    event_tx: tokio::sync::mpsc::Sender<Event>,
    tools: Arc<ToolRegistry>,
    elicitation_waiters: zhuye_tools::McpElicitationWaiters,
) -> Option<Arc<McpConnectionManager>> {
    let configs = match initial_cfg.mcp_server_configs() {
        Ok(c) if c.is_empty() => return None,
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "MCP config invalid; skipping all MCP servers");
            return None;
        }
    };
    let (internal_tx, mut internal_rx) = tokio::sync::mpsc::channel::<McpLifecycleEvent>(32);
    let manager = Arc::new(McpConnectionManager::new(internal_tx));

    // 后台 task:MCP 生命周期事件 → protocol Event → TUI 事件循环。
    let event_tx_clone = event_tx.clone();
    let elicitations = elicitation_waiters;
    // ToolsChanged 刷新需要:注册表(权威面,求「消失的工具」差集)与
    // 活连接句柄(新工具必须绑到该 server 的现有 peer,不能新建连接)。
    let registry_for_task = tools.clone();
    let manager_for_task = manager.clone();
    tokio::spawn(async move {
        while let Some(evt) = internal_rx.recv().await {
            let msg = match evt {
                McpLifecycleEvent::Started {
                    server,
                    mut tools,
                    mut tool_names,
                    transport,
                } => {
                    // 引擎 e5079d9 镜像:启动期工具注册收拢到本**单一串行循环**
                    // —— 此前由 start_server 的并发 spawn 任务拿启动快照各自
                    // register_if_absent,与本循环内 ToolsChanged 的反注册存在
                    // 竞态:ToolsChanged 刚把旧工具反注册,迟到的启动任务拿陈旧
                    // 快照又把它插回(已下线工具复活)。现改为 Started 时按
                    // manager 的权威快照对账(差集反注册 + 补齐新增,先于
                    // McpServerStarted 发出),与 ToolsChanged 共用同一同步函数。
                    if let Some(descriptors) = manager_for_task.server_tool_snapshot(&server).await
                    {
                        tools = descriptors.len();
                        tool_names = descriptors.iter().map(|d| d.full_name.clone()).collect();
                        sync_mcp_server_tools(
                            &registry_for_task,
                            &manager_for_task,
                            &server,
                            &descriptors,
                            &event_tx_clone,
                        )
                        .await;
                    }
                    zhuye_protocol::event_msg::EventMsg::McpServerStarted(
                        zhuye_protocol::McpServerStartedEvent {
                            server,
                            tool_count: tools,
                            tool_names,
                            transport: transport_mirror_from_runtime(transport),
                        },
                    )
                }
                McpLifecycleEvent::Failed {
                    server,
                    error,
                    will_retry,
                } => zhuye_protocol::event_msg::EventMsg::McpServerFailed(
                    zhuye_protocol::McpServerFailedEvent {
                        server,
                        error,
                        will_retry,
                    },
                ),
                McpLifecycleEvent::Stopped { server: _ } => continue,
                // v1.x:服务端通知 `notifications/tools/list_changed` 后重拉的
                // 完整清单 —— 注册表是 LLM 可见面的唯一真相,不同步会让模型
                // 调用已下线的工具(报错)或看不见新工具。与 Started 共用同一
                // 同步函数(引擎 e5079d9 起,消除启动注册并发竞态)。
                McpLifecycleEvent::ToolsChanged { server, tools } => {
                    sync_mcp_server_tools(
                        &registry_for_task,
                        &manager_for_task,
                        &server,
                        &tools,
                        &event_tx_clone,
                    )
                    .await;
                    continue;
                }
                // v1.x MCP elicitation:先登记回执 waiter 再推事件给 TUI 渲染交互面板；
                // TUI 回送 `Op::McpElicitationResponse` 解锁，超时则 fail-closed cancel。
                McpLifecycleEvent::Elicitation { event, respond } => {
                    let request_id = event.request_id.clone();
                    let server = event.server.clone();
                    elicitations.lock().insert(request_id.clone(), respond);
                    let ev = Event::new(
                        EVENT_ID_NONE,
                        zhuye_protocol::event_msg::EventMsg::McpElicitation(event),
                    );
                    if event_tx_clone.send(ev).await.is_err() {
                        if let Some(tx) = elicitations.lock().remove(&request_id) {
                            let _ = tx.send(zhuye_protocol::McpElicitationResponse {
                                id: request_id,
                                action: "cancel".into(),
                                content: None,
                            });
                        }
                        break;
                    }
                    let waiters = elicitations.clone();
                    let ttl = mcp_elicitation_ttl();
                    tokio::spawn(async move {
                        tokio::time::sleep(ttl).await;
                        if let Some(tx) = waiters.lock().remove(&request_id) {
                            tracing::warn!(
                                server = %server,
                                request_id = %request_id,
                                "MCP elicitation 未在 TTL 内获用户应答；按 cancel 了结"
                            );
                            let _ = tx.send(zhuye_protocol::McpElicitationResponse {
                                id: request_id,
                                action: "cancel".into(),
                                content: None,
                            });
                        }
                    });
                    continue;
                }
            };
            if event_tx_clone
                .send(Event::new(EVENT_ID_NONE, msg))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // 并发启动每个 server —— stdio spawn + initialize 网络 I/O 受限于
    // server 数通常 <10,tokio::spawn 足够轻量;工具注册统一收拢到上方的
    // internal_rx 串行循环(Started / ToolsChanged 共用 sync_mcp_server_tools),
    // 避免启动注册与 list_changed 刷新并发互踩(引擎 e5079d9 同口径)。
    for cfg_shape in &configs {
        let cfg: McpServerConfig = McpServerConfig::from(cfg_shape.clone());
        let manager_clone = manager.clone();
        tokio::spawn(async move {
            if let Err(e) = manager_clone.start_server(cfg.clone()).await {
                tracing::warn!(server = %cfg.name, error = %e, "MCP server failed to start");
            }
        });
    }
    tracing::info!(
        mcp_servers = configs.len(),
        "MCP bootstrap: spawning start tasks"
    );
    Some(manager)
}

/// 在单一事件循环内按快照差集同步某个 MCP server 的工具注册表(移除已下线
/// + 补齐新增)。引擎 e5079d9 镜像:Started 与 ToolsChanged 共用本函数,
/// 注册只发生在串行循环内,消除「启动任务拿陈旧快照把已反注册工具插回」
/// 的竞态。「消失的」求差集复用本仓单测锚定的 `removed_mcp_tools`。
async fn sync_mcp_server_tools(
    registry: &Arc<ToolRegistry>,
    manager: &Arc<McpConnectionManager>,
    server: &str,
    tools: &[zhuye_mcp::McpToolDescriptor],
    event_tx: &tokio::sync::mpsc::Sender<Event>,
) {
    let prefix = format!("mcp__{server}__");
    let new_names: std::collections::HashSet<String> =
        tools.iter().map(|d| d.full_name.clone()).collect();
    let registered = registry.list_with_source();
    for name in removed_mcp_tools(&registered, &new_names, &prefix) {
        if registry.unregister(&name) {
            tracing::info!(server = %server, tool = %name, "MCP 工具已下线,反注册");
        }
    }
    let Some((client, timeout)) = manager.server_client(server).await else {
        tracing::warn!(server = %server, "同步工具清单时找不到活连接,跳过注册");
        return;
    };
    for desc in tools {
        let adapter = McpToolAdapter::from_descriptor(
            client.clone(),
            desc,
            server,
            timeout,
            Some(event_tx.clone()),
        );
        let arc: Arc<dyn zhuye_tools::Tool> = Arc::new(adapter);
        // 与启动注册同口径:`ToolSource::Mcp` 安全 floor,重名不覆盖。
        registry.register_if_absent_with_floor(ToolSource::Mcp, arc);
    }
    tracing::info!(
        server = %server,
        current = tools.len(),
        "MCP 工具清单已同步"
    );
}

/// `zhuye_mcp::McpTransport` → `zhuye_protocol::McpTransportMirror`。
fn transport_mirror_from_runtime(t: zhuye_mcp::McpTransport) -> zhuye_protocol::McpTransportMirror {
    match t {
        zhuye_mcp::McpTransport::Stdio => zhuye_protocol::McpTransportMirror::Stdio,
        zhuye_mcp::McpTransport::Http => zhuye_protocol::McpTransportMirror::Http,
        zhuye_mcp::McpTransport::Sse => zhuye_protocol::McpTransportMirror::Sse,
    }
}

// ── LSP ────────────────────────────────────────────────────────────────

/// 启动 `[lsp_servers]` 配置的 LSP server 集合并注册单例 `lsp` 工具
/// (与 exec 的 `bootstrap_lsp` 同逻辑)。单 server 失败仅 warn。
///
/// `lsp_plugin_disabled`(上游 8da90e5):lsp 门控插件的粗粒度开关 ——
/// `[plugins].disabled_plugins` 含 "lsp" 时即使有配置也整体关闭(lsp 工具
/// 不注册、server 不启动);激活仍始终需要 `[lsp_servers]` 定义,config
/// 激活语义不变,插件启用无独立效果。
pub(crate) async fn bootstrap_lsp(
    initial_cfg: &zhuye_config::ZhuyeConfig,
    event_tx: tokio::sync::mpsc::Sender<Event>,
    tools: Arc<ToolRegistry>,
    lsp_plugin_disabled: bool,
) -> Option<Arc<LspConnectionManager>> {
    if lsp_plugin_disabled {
        tracing::info!("lsp plugin explicitly disabled; skipping LSP bootstrap");
        return None;
    }
    let configs = match initial_cfg.lsp_server_configs() {
        Ok(c) if c.is_empty() => return None,
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(error = %e, "LSP config invalid; skipping all LSP servers");
            return None;
        }
    };
    let (internal_tx, mut internal_rx) = tokio::sync::mpsc::channel::<LspLifecycleEvent>(32);
    let manager = Arc::new(LspConnectionManager::new(internal_tx));

    let event_tx_clone = event_tx.clone();
    tokio::spawn(async move {
        while let Some(evt) = internal_rx.recv().await {
            let msg = match evt {
                LspLifecycleEvent::Started {
                    server,
                    methods,
                    language_ids,
                } => zhuye_protocol::event_msg::EventMsg::LspServerStarted(
                    zhuye_protocol::LspServerStartedEvent {
                        server,
                        methods,
                        language_ids,
                    },
                ),
                LspLifecycleEvent::Failed {
                    server,
                    error,
                    will_retry,
                } => zhuye_protocol::event_msg::EventMsg::LspServerFailed(
                    zhuye_protocol::LspServerFailedEvent {
                        server,
                        error,
                        will_retry,
                    },
                ),
                LspLifecycleEvent::Stopped { server: _ } => continue,
            };
            if event_tx_clone
                .send(Event::new(EVENT_ID_NONE, msg))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    // 单例 LspTool(action enum 分派,不需要 per-method 注册)。
    let tool = Arc::new(LspTool::new(manager.clone()));
    tools.register_runtime_tool(tool);

    for cfg_shape in &configs {
        let cfg: zhuye_lsp::LspServerConfig = match cfg_shape.clone().try_into() {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!(error = %e, "LSP config shape→strong-type conversion failed");
                continue;
            }
        };
        let mgr = manager.clone();
        tokio::spawn(async move {
            if let Err(e) = mgr.start_server(cfg).await {
                tracing::warn!(error = %e, "LSP server failed to start");
            }
        });
    }
    tracing::info!(
        lsp_servers = configs.len(),
        "LSP bootstrap: spawning start tasks"
    );
    Some(manager)
}

// ── coordinator 启停 ───────────────────────────────────────────────────

/// 根据 `[coordinator]` 配置启用/关闭 coordinator 模式(与 exec 的
/// `apply_coordinator_from_config` 同逻辑)。
pub(crate) fn apply_coordinator_from_config(
    cfg: &zhuye_config::ZhuyeConfig,
    workspace: &Path,
    m4: Option<&zhuye_core::config::M4Deps>,
    factory: &SubAgentFactory,
    tools: &ToolRegistry,
) {
    let default_section = zhuye_config::CoordinatorSection::default();
    let section = cfg.coordinator.as_ref().unwrap_or(&default_section);
    let coord_cfg = CoordinatorConfig::from_env_or_config(section);

    if let Some(m4) = m4 {
        let mut pb = m4.prompt_builder.lock();
        if coord_cfg.enabled {
            pb.upsert_section("Coordinator", coord_cfg.system_prompt.clone());
        } else {
            pb.remove_section("Coordinator");
        }
    }

    if coord_cfg.enabled {
        let thread_id = factory.parent_session_id();
        ensure_scratchpad(&coord_cfg, workspace, &thread_id.to_string());
        let scratchpad = build_scratchpad_path(workspace, &thread_id.to_string());
        let footer: String = coordinator_footer(&coord_cfg.system_prompt);
        factory.set_coordinator_mode(true, Some(footer));
        // P2 `git-worktree-auto`:coordinator 启用时,worker spawn 自动隔离到
        // 独立 worktree;非 git 仓库仅 warn 跳过,不阻断 coordinator。
        match zhuye_tools::git_root(std::path::Path::new(workspace)) {
            Ok(root) => {
                let coord = Arc::new(zhuye_tools::WorktreeCoordinator::new(root));
                factory.set_worktree_coordinator(Some(coord));
                tracing::info!("coordinator worktree 隔离已启用");
            }
            Err(e) => {
                factory.set_worktree_isolation_error(format!(
                    "无法确定工作区 {} 的 Git 根目录: {e}",
                    workspace.display()
                ));
                tracing::warn!(
                    error = %e,
                    "coordinator worktree 隔离跳过(非 git 仓库或 git_root 解析失败)"
                );
            }
        }
        tools.register_with_source(
            ToolSource::Builtin,
            Arc::new(zhuye_task::tools::WriteNoteTool::new(Arc::new(
                scratchpad.clone(),
            ))),
        );
        tools.register_with_source(
            ToolSource::Builtin,
            Arc::new(zhuye_task::tools::ReadNotesTool::new(Arc::new(
                scratchpad.clone(),
            ))),
        );
        tracing::info!(
            scratchpad = %scratchpad.display(),
            max_workers = coord_cfg.max_workers,
            "coordinator mode active"
        );
    } else {
        factory.set_coordinator_mode(false, None);
        factory.set_worktree_coordinator(None);
        tools.unregister("WriteNote");
        tools.unregister("ReadNotes");
        tracing::info!("coordinator mode disabled");
    }
}

/// 取 coordinator system_prompt 的末尾 200 个**字符**作为 footer。
/// 按字符边界截取,避免多字节中文 prompt 触发 `byte index is not a char
/// boundary` panic(exec 侧同款回归)。
fn coordinator_footer(prompt: &str) -> String {
    prompt
        .chars()
        .rev()
        .take(200)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// v1.x:配置段 → `AgentConfig` 特性开关映射(指针 e52bfda 起,与 exec
/// `headless` 装配同口径)。覆盖 `[tool_journal]` / `[turn_scheduling]` /
/// `[task_budget]` / `[dynamic_context]` / `[provenance]` 五个新段,以及
/// 此前 TUI 未接的 `[cache_warming]` 保温调度器与 `[tool_results]` 结果预算。
/// 提取成纯函数以便单测锚定段名与语义,调用点在 `bootstrap.rs` 装配块。
pub(crate) fn apply_feature_sections(
    cfg: &mut zhuye_core::config::AgentConfig,
    zhuye: &zhuye_config::ZhuyeConfig,
) {
    cfg.strict_tool_journal = zhuye.tool_journal.as_ref().is_some_and(|s| s.strict);
    cfg.serial_turns = zhuye.turn_scheduling.as_ref().is_some_and(|s| s.serial);
    cfg.task_budget_limits = zhuye.task_budget.as_ref().map(|s| s.limits());
    cfg.dynamic_context = zhuye.dynamic_context.as_ref().is_some_and(|s| s.enabled);
    cfg.provenance_mode = zhuye
        .provenance
        .as_ref()
        .and_then(|s| s.mode.as_deref())
        .and_then(zhuye_tools::sanitize::provenance::ProvenanceMode::parse)
        .unwrap_or_default();
    // v1.x:`[cache_warming]` 段 → 保温调度器设置(默认关闭,显式 opt-in;
    // 此前 TUI 只接了 CacheWarming 事件投影,调度器从未开启,事件恒不触发)。
    if let Some(section) = &zhuye.cache_warming {
        cfg.enable_cache_warming(section.resolved());
    }
    // v1.x:`[tool_results]` 段 → 工具结果预算(超长输出落盘 + 信封)。
    if let Some(section) = &zhuye.tool_results {
        let resolved = section.resolved();
        cfg.result_budget = Some(Arc::new(zhuye_tools::result_budget::ResultBudget {
            enabled: true,
            max_inline_bytes: resolved.max_inline_bytes,
            preview_chars: resolved.preview_chars,
            persist: resolved.persist,
        }));
    }
}

/// 侧通道与主会话共享的安全边界快照（与 exec `SideChannelSecurity` 同口径）。
pub(crate) struct SideChannelSecurity {
    pub permission_resolver: Option<Arc<dyn zhuye_permissions::PermissionResolver>>,
    pub yolo_classifier: Option<Arc<dyn zhuye_permissions::YoloClassifier>>,
    pub yolo_threshold: f32,
    pub parent_mode: Arc<parking_lot::RwLock<zhuye_protocol::PermissionMode>>,
    pub approvals: bool,
    pub sandbox_default: Option<bool>,
    pub sandbox_writable: Vec<std::path::PathBuf>,
    pub sandbox_network: Option<bool>,
    pub prompt_guard: Option<Arc<zhuye_sanitize::prompt_guard::PromptGuard>>,
    pub guard_stats: Option<Arc<zhuye_sanitize::guard_stats::GuardStats>>,
    pub tool_defer_enabled: bool,
}

/// 构造 side-channel(`Op::StartSideChannel` / `/side` / autopilot 旁路)用的
/// `AgentThread` 工厂，与 `zhuye-exec::headless::build_side_channel_factory` 对齐：
/// - 独立工具注册表副本（避免侧通道 session 工具反向污染主会话）；
/// - `recorder = None`（旁路对话不落主会话 rollout）；
/// - 继承主会话权限解析器、YOLO 分类器、sandbox 与 Plan 模式门控钩子。
/// 在 `ToolRegistry` 上挂载 TUI / exec 共享的 M4 工具（`MemoryTool` 与 `PreferenceTool`）。
pub(crate) fn register_tui_m4_tools(
    tools: &ToolRegistry,
    out: &zhuye_session::M4BootstrapOutput,
    agent_name: &str,
    thread_id: ThreadId,
) {
    tools.register_runtime_tool(Arc::new(
        zhuye_exec::MemoryTool::with_editor(
            out.memory_stack.file.clone(),
            out.memory_stack.editor(),
            agent_name.to_string(),
        )
        .with_session(zhuye_rollout::path::default_base(), thread_id),
    ));
    tools.register_runtime_tool(Arc::new(zhuye_exec::PreferenceTool::new(
        &out.preferences_path,
    )));
}

pub(crate) fn build_side_channel_factory(
    registry: SharedModelRegistry,
    tools: Arc<ToolRegistry>,
    cfg: zhuye_config::ZhuyeConfig,
    telemetry: Option<Arc<zhuye_telemetry::TelemetrySink>>,
    security: SideChannelSecurity,
) -> zhuye_core::side_channel::SideContextThreadFactory {
    Arc::new(
        move |agent_name: &str,
              cancel: CancellationToken,
              context: zhuye_core::side_channel::SideChannelContext| {
            let workspace = context.workspace;
            let model = context.model;
            let side_tools = Arc::new(ToolRegistry::new());
            for (name, source) in tools.list_with_source() {
                if let Some(tool) = tools.get(&name) {
                    side_tools.register_with_source(source, tool);
                }
            }
            side_tools
                .set_prompt_guard(security.prompt_guard.clone(), security.guard_stats.clone());
            let side_tid = ThreadId::new();
            let m4_out = zhuye_session::bootstrap_m4(zhuye_session::M4BootstrapOptions {
                workspace: &workspace,
                agent_name,
                model: &model,
                registry: &registry,
                thread_id: side_tid,
                cfg: &cfg,
                extra_prompt_dirs: &[],
                extra_skill_dirs: &[],
                rollout_base: None,
                rollout_enabled: false,
                toml_trigger_tokens: cfg.compact.trigger_tokens,
                telemetry: telemetry.clone(),
                compact_prefix_slot: None,
                tools: Some(&side_tools),
            });
            register_tui_m4_tools(&side_tools, &m4_out, agent_name, side_tid);
            let mut thread_cfg = zhuye_session::apply_zhuye_config(
                zhuye_core::AgentConfig::new(model.clone(), workspace),
                &cfg,
                zhuye_session::AgentConfigOptions {
                    m4: Some(m4_out.deps),
                    approvals: Some(security.approvals),
                    cancel: Some(cancel),
                    telemetry: telemetry.clone(),
                    policy: Some(Arc::new(cfg.routing_policy_with(&model))),
                    tool_defer_enabled: security.tool_defer_enabled,
                    prompt_guard: security.prompt_guard.clone(),
                    guard_stats: security.guard_stats.clone(),
                    ..Default::default()
                },
            )
            .with_sandbox_default(security.sandbox_default)
            .with_sandbox_writable(security.sandbox_writable.clone())
            .with_sandbox_network(security.sandbox_network);
            thread_cfg.inherited_approval_mode = Some(security.parent_mode.clone());
            thread_cfg.yolo_classifier = security.yolo_classifier.clone();
            thread_cfg.yolo_threshold = security.yolo_threshold;
            if let Some(resolver) = &security.permission_resolver {
                thread_cfg = thread_cfg.with_permission_resolver(resolver.clone());
            }
            let thread = zhuye_core::AgentThread::new(
                thread_cfg,
                registry.clone(),
                side_tools,
                Some(zhuye_session::build_sanitizer(cfg.sanitize.as_ref())),
                None,
            );
            thread.register_hook(zhuye_core::side_channel::InheritedPlanGate::new(
                security.parent_mode.clone(),
            ));
            Ok(thread)
        },
    )
}

/// F01:`[prompt_guard]` 开关解析(与 exec 同口径)—— env
/// `ZHUYE_PROMPT_GUARD`(1/true/yes 压开,0/false/no 压关)>
/// `[prompt_guard] enabled` > 默认开启。
pub(crate) fn resolve_prompt_guard_enabled(zhuye: &zhuye_config::ZhuyeConfig) -> bool {
    let env = std::env::var("ZHUYE_PROMPT_GUARD")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase());
    match env.as_deref() {
        Some("1") | Some("true") | Some("yes") => true,
        Some("0") | Some("false") | Some("no") => false,
        _ => zhuye
            .prompt_guard
            .as_ref()
            .and_then(|s| s.enabled)
            .unwrap_or(true),
    }
}

/// `[hooks]` 段的 `enabled` / `disabled` 差集 → 引擎级 enable/disable。
pub(crate) fn apply_hook_toggles(
    engine: &Arc<zhuye_hooks::HookEngine>,
    old: &zhuye_config::HooksSection,
    new: &zhuye_config::HooksSection,
) {
    let set = |opt: &Option<Vec<String>>| -> std::collections::HashSet<String> {
        opt.as_deref().unwrap_or_default().iter().cloned().collect()
    };
    let (old_enabled, new_enabled) = (set(&old.enabled), set(&new.enabled));
    let (old_disabled, new_disabled) = (set(&old.disabled), set(&new.disabled));
    let mut toggles: Vec<(bool, String)> = Vec::new();
    for name in new_disabled.difference(&old_disabled) {
        toggles.push((false, name.clone()));
    }
    for name in old_disabled.difference(&new_disabled) {
        toggles.push((true, name.clone()));
    }
    for name in old_enabled.difference(&new_enabled) {
        toggles.push((false, name.clone()));
    }
    for name in new_enabled.difference(&old_enabled) {
        toggles.push((true, name.clone()));
    }
    for (enable, name) in toggles {
        let applied = if enable {
            engine.enable(&name)
        } else {
            engine.disable(&name)
        };
        tracing::info!(hook = %name, enable, applied, "config reload: hook toggle");
    }
}

/// 解析 cron/autopilot tick 间隔(秒),允许 env 在 `[1, 3600]` 范围覆盖。
fn tick_secs_from_env(var: &str, default: u64) -> u64 {
    std::env::var(var)
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(default, |secs: u64| secs.clamp(1, 3600))
}

/// 注册内置 `cron` 工具并启动受取消令牌托管的 session cron 调度器。
pub(crate) fn spawn_cron_driver(
    tools: &Arc<ToolRegistry>,
    thread: &Arc<zhuye_core::AgentThread>,
    thread_id: ThreadId,
    cancel: CancellationToken,
) {
    let scheduler = {
        let mut s = zhuye_stream::CronScheduler::new(Some(thread.submission_sender()), thread_id);
        if let Some(base) = zhuye_stream::default_cron_base() {
            s = s.with_store(zhuye_stream::store_path_for(&base, &thread_id));
        }
        Arc::new(s)
    };
    tools.register_with_source(
        ToolSource::Builtin,
        Arc::new(zhuye_exec::CronTool::new(scheduler.clone())),
    );
    let tick_secs = tick_secs_from_env("ZHUYE_CRON_TICK_SECS", 30);
    let driver = (*scheduler).clone().start(tick_secs);
    tokio::spawn(async move {
        let _handle = driver;
        cancel.cancelled().await;
    });
    tracing::info!(session_id = %thread_id, tick_secs, "cron scheduler started");
}

/// `goal-queue` 插件启用时注册 `goal` / `queue` 工具并启动队列调度 driver(默认关)。
pub(crate) fn wire_goal_queue_plugin(
    enabled: &[String],
    disabled: &[String],
    tools: &Arc<ToolRegistry>,
    thread: &Arc<zhuye_core::AgentThread>,
    goal_slot: Arc<parking_lot::RwLock<Option<Arc<zhuye_goal::GoalController>>>>,
    thread_id: ThreadId,
    cancel: CancellationToken,
) {
    if !zhuye_plugin::bundled_plugin_enabled("goal-queue", enabled, disabled) {
        return;
    }
    let goal_status_to_probe = |status: zhuye_goal::GoalStatus| match status {
        zhuye_goal::GoalStatus::Active => zhuye_stream::GoalProbeStatus::Active,
        zhuye_goal::GoalStatus::Paused => zhuye_stream::GoalProbeStatus::Paused,
        zhuye_goal::GoalStatus::Blocked => zhuye_stream::GoalProbeStatus::Blocked,
        zhuye_goal::GoalStatus::BudgetLimited => zhuye_stream::GoalProbeStatus::BudgetLimited,
        zhuye_goal::GoalStatus::Complete => zhuye_stream::GoalProbeStatus::Complete,
    };
    let scheduler = {
        let thread_for_queue = Arc::clone(thread);
        let submitter: zhuye_stream::TurnSubmitter = Arc::new(move |sub| {
            let t = Arc::clone(&thread_for_queue);
            Box::pin(async move { Some(t.submit(sub).await.into_receiver()) })
        });
        let probe_slot = goal_slot.clone();
        let probe: zhuye_stream::GoalProbe = Arc::new(move || {
            let controller = probe_slot.read().clone();
            match controller.as_ref().and_then(|c| c.snapshot()) {
                Some(state) => zhuye_stream::GoalProbeSnapshot {
                    status: goal_status_to_probe(state.status),
                    turns: state.turn_count,
                },
                None => {
                    let controller = controller.as_ref();
                    zhuye_stream::GoalProbeSnapshot {
                        status: controller
                            .and_then(|c| c.outcome())
                            .map_or(zhuye_stream::GoalProbeStatus::None, goal_status_to_probe),
                        turns: 0,
                    }
                }
            }
        });
        let mut s = zhuye_stream::QueueScheduler::new(Some(thread.submission_sender()), thread_id)
            .with_turn_submitter(submitter)
            .with_goal_probe(probe);
        if let Some(base) = zhuye_stream::default_queue_base() {
            s = s.with_store(zhuye_stream::queue_store_path_for(&base, &thread_id));
        }
        Arc::new(s)
    };
    tools.register_with_source(
        ToolSource::Builtin,
        Arc::new(zhuye_exec::QueueTool::new(scheduler.clone())),
    );
    let queue_driver = (*scheduler).clone().start(2);
    tokio::spawn(async move {
        let _handle = queue_driver;
        cancel.cancelled().await;
    });
    tools.register_with_source(
        ToolSource::Builtin,
        Arc::new(zhuye_exec::GoalTool::new(
            thread.submission_sender(),
            goal_slot,
        )),
    );
    tracing::info!(session_id = %thread_id, "goal-queue plugin wired (queue + goal tools)");
}

/// 后台定期记忆整理任务(Markdown 后端启用;Sqlite 或 interval=0 时跳过)。
pub(crate) fn spawn_memory_consolidation_task(
    workspace: &Path,
    agent_name: &str,
    cancel: CancellationToken,
) {
    if zhuye_memory::backend_from_env() == zhuye_memory::MemoryBackend::Sqlite {
        tracing::info!("sqlite 记忆后端:后台文件整理任务禁用");
        return;
    }
    let secs = match std::env::var("ZHUYE_MEMORY_CONSOLIDATE_SECS") {
        Ok(v) => v.trim().parse::<u64>().unwrap_or(300).min(86_400),
        Err(_) => 300,
    };
    if secs == 0 {
        return;
    }
    let user_data_dir = zhuye_config::data_path_or_relative(&[]);
    let consolidator = Arc::new(zhuye_memory::Consolidator::new(
        Arc::new(zhuye_memory::FileMemoryStore::with_user_data_dir(
            workspace,
            &user_data_dir,
        )),
        agent_name,
    ));
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(secs));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = interval.tick() => {}
        }
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = interval.tick() => {
                    let c = consolidator.clone();
                    let _ = tokio::task::spawn_blocking(move || c.run()).await;
                }
            }
        }
    });
    tracing::info!(secs, agent = %agent_name, "memory consolidation task spawned");
}

#[derive(Default)]
struct AutopilotInFlight {
    turn_runs: std::collections::VecDeque<String>,
    pending_side_subs: std::collections::HashMap<String, String>,
    active_side_channels: std::collections::HashMap<String, String>,
}

/// 处理单条会话事件以推进 autopilot 在飞运行对账。
fn process_autopilot_event(
    ev: &zhuye_protocol::Event,
    watcher_manager: &zhuye_stream::autopilot::AutopilotManager,
    watcher_in_flight: &std::sync::Mutex<AutopilotInFlight>,
    failure: &mut Option<String>,
) {
    use zhuye_protocol::{EventMsg, SideChannelEvent};
    use zhuye_stream::autopilot::AutopilotRunStatus;

    match &ev.msg {
        EventMsg::TurnComplete(_) => {
            let run_id = watcher_in_flight
                .lock()
                .expect("in_flight lock poisoned")
                .turn_runs
                .pop_front();
            let Some(run_id) = run_id else {
                let _ = failure.take();
                return;
            };
            let _ = watcher_manager.finalize_run(
                &run_id,
                if failure.is_none() {
                    AutopilotRunStatus::Success
                } else {
                    AutopilotRunStatus::Failed
                },
                failure.take(),
            );
        }
        EventMsg::TurnAborted(_) => {
            // 与上游 headless.rs 对齐：回合被中断后清空残留错误，避免污染下一轮。
            *failure = None;
            let run_id = watcher_in_flight
                .lock()
                .expect("in_flight lock poisoned")
                .turn_runs
                .pop_front();
            let Some(run_id) = run_id else {
                return;
            };
            let _ = watcher_manager.finalize_run(
                &run_id,
                AutopilotRunStatus::Failed,
                Some("autopilot turn aborted".into()),
            );
        }
        EventMsg::Error(e) => {
            *failure = Some(e.message.clone());
        }
        EventMsg::SideChannelStarted(SideChannelEvent::Started { id: side_id, .. }) => {
            let mut guard = watcher_in_flight.lock().expect("in_flight lock poisoned");
            if let Some(run_id) = guard.pending_side_subs.remove(&ev.id) {
                guard.active_side_channels.insert(side_id.clone(), run_id);
            }
        }
        EventMsg::SideChannelFinished(sc) => {
            let side_id = match sc {
                SideChannelEvent::Started { id, .. }
                | SideChannelEvent::Done { id, .. }
                | SideChannelEvent::Cancelled { id, .. }
                | SideChannelEvent::Error { id, .. } => id,
            };
            let run_id = {
                let mut guard = watcher_in_flight.lock().expect("in_flight lock poisoned");
                guard
                    .active_side_channels
                    .remove(side_id)
                    .or_else(|| guard.pending_side_subs.remove(&ev.id))
            };
            let Some(run_id) = run_id else {
                return;
            };
            let (status, err) = match sc {
                SideChannelEvent::Done { .. } => (AutopilotRunStatus::Success, None),
                SideChannelEvent::Cancelled { .. } => (
                    AutopilotRunStatus::Failed,
                    Some("autopilot side-channel cancelled".into()),
                ),
                SideChannelEvent::Error { message, .. } => {
                    (AutopilotRunStatus::Failed, Some(message.clone()))
                }
                SideChannelEvent::Started { .. } => return,
            };
            let _ = watcher_manager.finalize_run(&run_id, status, err);
        }
        _ => {}
    }
}

/// Autopilot 常驻调度 driver(`~/.zhuye/autopilot/config.json` opt-in),到期注入回合并按 turn/side-channel 终态回填。
pub(crate) fn spawn_autopilot_driver(
    thread: &Arc<zhuye_core::AgentThread>,
    cancel: CancellationToken,
) {
    use zhuye_stream::autopilot::AutopilotRunStatus;

    let manager = zhuye_stream::autopilot::shared_manager(zhuye_config::data_path_or_relative(&[
        "autopilot",
    ]));
    let tx = thread.submission_sender();
    let mut session_rx = thread.subscribe_session();
    let tick = tick_secs_from_env("ZHUYE_AUTOPILOT_TICK_SECS", 30);

    let in_flight = Arc::new(std::sync::Mutex::new(AutopilotInFlight::default()));
    let fire_manager = manager.clone();
    let fire_in_flight = in_flight.clone();
    let fire_cancel = cancel.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = fire_cancel.cancelled() => return,
            _ = tokio::time::sleep(std::time::Duration::from_secs(tick)) => {}
        }
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(tick));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = fire_cancel.cancelled() => break,
                _ = interval.tick() => {}
            }
            let Ok(Some((config, run))) = fire_manager.reserve_due_run() else {
                continue;
            };
            if run.status != AutopilotRunStatus::InProgress {
                continue;
            }
            let (sub, is_side_channel) = zhuye_stream::autopilot::submission_for_config(&config);
            let sub_id = sub.id.clone();
            {
                let mut guard = fire_in_flight.lock().expect("in_flight lock poisoned");
                if is_side_channel {
                    guard
                        .pending_side_subs
                        .insert(sub_id.clone(), run.id.clone());
                } else {
                    guard.turn_runs.push_back(run.id.clone());
                }
            }
            if tx.send(sub).await.is_err() {
                let mut guard = fire_in_flight.lock().expect("in_flight lock poisoned");
                if is_side_channel {
                    guard.pending_side_subs.remove(&sub_id);
                } else {
                    guard.turn_runs.retain(|id| id != &run.id);
                }
                drop(guard);
                let _ = fire_manager.finalize_run(
                    &run.id,
                    AutopilotRunStatus::Failed,
                    Some("autopilot submission channel unavailable".into()),
                );
            }
        }
    });

    let watcher_manager = manager;
    let watcher_in_flight = in_flight;
    tokio::spawn(async move {
        let mut failure: Option<String> = None;
        loop {
            let ev = tokio::select! {
                _ = cancel.cancelled() => break,
                res = session_rx.recv() => match res {
                    Some(ev) => ev,
                    None => break,
                }
            };
            process_autopilot_event(&ev, &watcher_manager, &watcher_in_flight, &mut failure);
        }
    });
    tracing::info!(tick_secs = tick, "autopilot driver started");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinator_footer_handles_multibyte_without_panic() {
        // 回归:中文 prompt 长度 > 200 字节,字节切片实现会 panic。
        let prompt: String = "中".repeat(300);
        let footer = coordinator_footer(&prompt);
        assert_eq!(footer.chars().count(), 200);
        assert!(footer.chars().all(|c| c == '中'));
    }

    #[test]
    fn coordinator_footer_short_prompt_returned_verbatim() {
        let prompt = "你好,这是一个很短的 coordinator prompt。";
        let footer = coordinator_footer(prompt);
        assert_eq!(footer, prompt);
    }

    #[test]
    fn apply_feature_sections_maps_all_v1x_sections() {
        // v1.x(e52bfda 起)五个特性段 + cache_warming / tool_results
        // 的装配映射:段存在 → 开关打开 / 预算就位;段缺省 → 默认关。
        let mut zhuye = zhuye_config::ZhuyeConfig::default();
        zhuye.tool_journal = Some(zhuye_config::schema::ToolJournalSection { strict: true });
        zhuye.turn_scheduling = Some(zhuye_config::schema::TurnSchedulingSection { serial: true });
        zhuye.task_budget = Some(zhuye_config::schema::TaskBudgetSection {
            total_tokens: Some(123_456),
            ..Default::default()
        });
        zhuye.dynamic_context = Some(zhuye_config::schema::DynamicContextSection { enabled: true });
        zhuye.provenance = Some(zhuye_config::schema::ProvenanceSection {
            mode: Some("enforce".into()),
        });
        zhuye.cache_warming = Some(zhuye_config::schema::CacheWarmingSection {
            enabled: Some(true),
            ..Default::default()
        });
        zhuye.tool_results = Some(zhuye_config::schema::ToolResultsSection::default());

        let mut cfg = zhuye_core::config::AgentConfig::new(
            "mock/mock-1".to_string(),
            std::path::PathBuf::from("."),
        );
        apply_feature_sections(&mut cfg, &zhuye);
        assert!(cfg.strict_tool_journal);
        assert!(cfg.serial_turns);
        let limits = cfg.task_budget_limits.expect("预算应就位");
        assert_eq!(limits.total_tokens, Some(123_456));
        assert!(cfg.dynamic_context);
        assert_eq!(
            cfg.provenance_mode,
            zhuye_tools::sanitize::provenance::ProvenanceMode::Enforce
        );
        assert!(cfg.result_budget.is_some(), "结果预算应就位");
    }

    #[test]
    fn apply_feature_sections_defaults_when_sections_absent() {
        // 空配置:五个开关全默认关、预算 None、provenance 默认 Observe、
        // 结果预算 None —— 与 exec 空配置行为一致。
        let zhuye = zhuye_config::ZhuyeConfig::default();
        let mut cfg = zhuye_core::config::AgentConfig::new(
            "mock/mock-1".to_string(),
            std::path::PathBuf::from("."),
        );
        apply_feature_sections(&mut cfg, &zhuye);
        assert!(!cfg.strict_tool_journal);
        assert!(!cfg.serial_turns);
        assert!(cfg.task_budget_limits.is_none());
        assert!(!cfg.dynamic_context);
        assert_eq!(
            cfg.provenance_mode,
            zhuye_tools::sanitize::provenance::ProvenanceMode::default()
        );
        assert!(cfg.result_budget.is_none());
    }

    #[test]
    fn provenance_mode_parses_off_and_observe() {
        // provenance mode 词表(off/observe/enforce)解析对齐引擎 parse。
        let mut zhuye = zhuye_config::ZhuyeConfig::default();
        let mut cfg = zhuye_core::config::AgentConfig::new(
            "mock/mock-1".to_string(),
            std::path::PathBuf::from("."),
        );
        zhuye.provenance = Some(zhuye_config::schema::ProvenanceSection {
            mode: Some("off".into()),
        });
        apply_feature_sections(&mut cfg, &zhuye);
        assert_eq!(
            cfg.provenance_mode,
            zhuye_tools::sanitize::provenance::ProvenanceMode::Off
        );
        // 未知词 → 默认 Observe(与 exec 的 unwrap_or_default 同口径)。
        zhuye.provenance = Some(zhuye_config::schema::ProvenanceSection {
            mode: Some("bogus".into()),
        });
        apply_feature_sections(&mut cfg, &zhuye);
        assert_eq!(
            cfg.provenance_mode,
            zhuye_tools::sanitize::provenance::ProvenanceMode::Observe
        );
    }

    #[test]
    fn coordinator_footer_preserves_order() {
        let mut prompt = String::new();
        for i in 0..250u8 {
            prompt.push((b'a' + (i % 26)) as char);
            prompt.push(char::from_digit((i / 26) as u32, 10).unwrap_or('0'));
        }
        let footer = coordinator_footer(&prompt);
        assert!(footer.chars().count() == 200);
        assert!(
            prompt.ends_with(&footer),
            "footer must be an ordered suffix"
        );
    }

    #[test]
    fn noop_summarizer_always_errors() {
        // NoopSummarizer 语义:恒报错,让 compactor 退回 smart_prune。
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let s = NoopSummarizer;
            assert!(s.summarize_full(&[]).await.is_err());
            assert!(s.summarize_recent(&[], None).await.is_err());
        });
    }

    #[test]
    fn build_sanitizer_defaults_on_bad_patterns() {
        // 非法 regex 的 extra_patterns 应 warn + fallback 默认,不 panic。
        let section = zhuye_config::SanitizeSection {
            enabled: Some(true),
            marker: None,
            disable_default_patterns: None,
            extra_patterns: Some(vec!["(unclosed".to_string()]),
            // F03 起 SanitizeSection 增加 `pii` 档位(子模块 86f75e3),
            // 此处只测非法 regex 回退,显式 None 即关闭 PII 脱敏。
            pii: None,
        };
        let _ = build_sanitizer(Some(&section));
    }

    /// 构造一条声明了 quota 的凭据(模型组 quota 测试共用)。
    fn quota_cred(label: &str) -> zhuye_config::CredentialConfig {
        zhuye_config::CredentialConfig {
            label: label.to_string(),
            api_key: "k".to_string(),
            base_url: None,
            model: None,
            weight: 1,
            cooldown_override_secs: None,
            quota: Some(zhuye_config::QuotaConfig {
                window_secs: 3600,
                max_tokens: 1000,
                check_via: None,
            }),
        }
    }

    #[test]
    fn build_quota_tracker_registers_group_credential_quota() {
        // `[[model_group]]` 显式枚举、声明 quota 的凭据,
        // 应以组 id 为 provider 名注册进 tracker。
        let cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "bigmodel".into(),
                endpoint: "openai".into(),
                credentials: vec![quota_cred("plan-a")],
                ..Default::default()
            }],
            ..Default::default()
        };
        let tracker = build_quota_tracker(&cfg).expect("组内显式凭据声明 quota 应产生 tracker");
        assert!(tracker.is_tracked("bigmodel", "plan-a"));
    }

    #[test]
    fn build_quota_tracker_ignores_group_level_api_key() {
        // 组只有组级 api_key(未显式列 credentials)时,builder wrap 出的
        // default 凭据 quota 恒 None,不该产生 tracker。
        let cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "bigmodel".into(),
                endpoint: "openai".into(),
                api_key: Some("k".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(build_quota_tracker(&cfg).is_none());
    }

    #[test]
    fn build_quota_tracker_skips_invalid_group_id() {
        // 非法组 id(含 '/')跳过,且不影响其余合法组的注册。
        let cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![
                zhuye_config::ModelGroupSection {
                    id: "bad/id".into(),
                    endpoint: "openai".into(),
                    credentials: vec![quota_cred("x")],
                    ..Default::default()
                },
                zhuye_config::ModelGroupSection {
                    id: "good".into(),
                    endpoint: "openai".into(),
                    credentials: vec![quota_cred("plan-a")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let tracker = build_quota_tracker(&cfg).expect("合法组仍应产生 tracker");
        assert!(!tracker.is_tracked("bad/id", "x"));
        assert!(tracker.is_tracked("good", "plan-a"));
    }

    #[test]
    fn removed_mcp_tools_diffs_by_server_prefix() {
        // 「消失了哪些」按注册表现状求差集:该 server 前缀下、新清单没有
        // 的全名;其它 server 的工具与新清单共有的工具都不动。
        let registered = vec![
            ("mcp__a__keep".to_string(), ToolSource::Mcp),
            ("mcp__a__gone".to_string(), ToolSource::Mcp),
            ("mcp__b__other_server".to_string(), ToolSource::Mcp),
            ("bash".to_string(), ToolSource::Builtin),
        ];
        let new_names: std::collections::HashSet<String> =
            ["mcp__a__keep".to_string(), "mcp__a__fresh".to_string()].into();
        assert_eq!(
            removed_mcp_tools(&registered, &new_names, "mcp__a__"),
            vec!["mcp__a__gone".to_string()]
        );
    }

    #[test]
    fn removed_mcp_tools_empty_new_list_unregisters_all_of_server() {
        // server 清单刷新为空(服务端下线全部工具)→ 该前缀下全部反注册,
        // 别的 server 与内置工具不受影响。
        let registered = vec![
            ("mcp__a__t1".to_string(), ToolSource::Mcp),
            ("mcp__b__t2".to_string(), ToolSource::Mcp),
        ];
        let new_names: std::collections::HashSet<String> = std::collections::HashSet::new();
        assert_eq!(
            removed_mcp_tools(&registered, &new_names, "mcp__a__"),
            vec!["mcp__a__t1".to_string()]
        );
    }

    #[test]
    fn build_quota_tracker_accepts_all_nine_wallet_sources() {
        use zhuye_config::QuotaSource;
        let sources = [
            ("deepseek", QuotaSource::Deepseek),
            ("moonshot", QuotaSource::Moonshot),
            ("siliconflow", QuotaSource::Siliconflow),
            ("stepfun", QuotaSource::Stepfun),
            ("openrouter", QuotaSource::Openrouter),
            ("novita", QuotaSource::Novita),
            ("zhipu_balance", QuotaSource::ZhipuBalance),
            ("aihubmix", QuotaSource::Aihubmix),
            ("newapi", QuotaSource::Newapi),
        ];
        let groups = sources
            .iter()
            .map(|(id, src)| zhuye_config::ModelGroupSection {
                id: (*id).into(),
                endpoint: "openai".into(),
                credentials: vec![zhuye_config::CredentialConfig {
                    label: "wallet".into(),
                    api_key: "sk-test".into(),
                    base_url: Some("https://api.example.com/v1".into()),
                    model: None,
                    weight: 1,
                    cooldown_override_secs: None,
                    quota: Some(zhuye_config::QuotaConfig {
                        window_secs: 300,
                        max_tokens: 0,
                        check_via: Some(*src),
                    }),
                }],
                ..Default::default()
            })
            .collect();
        let cfg = zhuye_config::ZhuyeConfig {
            model_group: groups,
            ..Default::default()
        };
        let tracker = build_quota_tracker(&cfg).expect("九家钱包数据源均应创建 tracker");
        for (id, _) in sources {
            assert!(tracker.is_tracked(id, "wallet"), "{id} 未登记到 tracker");
        }
    }

    #[test]
    fn apply_active_tool_filter_intersects_allow_and_unions_deny() {
        let mut def = AgentDefinition::default();
        def.tools = vec!["read".into(), "write".into(), "bash".into()];
        def.disallowed_tools = vec!["rm".into()];
        let mut cfg = zhuye_config::ZhuyeConfig::default();
        cfg.active.tools = vec!["read".into(), "bash".into()];
        cfg.active.disallowed_tools = vec!["bash".into(), "rm".into()];
        let filtered = apply_active_tool_filter(def, &cfg);
        assert_eq!(filtered.tools, vec!["read".to_string(), "bash".to_string()]);
        assert_eq!(
            filtered.disallowed_tools,
            vec!["rm".to_string(), "bash".to_string()]
        );
    }

    #[test]
    fn apply_hook_toggles_updates_engine_enabled_state() {
        struct DummyHook(&'static str);
        #[async_trait::async_trait]
        impl zhuye_hooks::Hook for DummyHook {
            fn name(&self) -> &str {
                self.0
            }
            fn events(&self) -> &[zhuye_hooks::HookEventKind] {
                &[zhuye_hooks::HookEventKind::PreToolUse]
            }
            async fn handle(
                &self,
                _: &zhuye_hooks::HookEvent,
            ) -> Result<zhuye_hooks::HookDecision, zhuye_hooks::HookError> {
                Ok(zhuye_hooks::HookDecision::Allow)
            }
        }
        let engine = Arc::new(zhuye_hooks::HookEngine::new());
        engine.register(DummyHook("verification"));
        assert!(!engine.is_disabled("verification"));

        let old = zhuye_config::HooksSection::default();
        let mut new = zhuye_config::HooksSection::default();
        new.disabled = Some(vec!["verification".into()]);
        apply_hook_toggles(&engine, &old, &new);
        assert!(engine.is_disabled("verification"));

        apply_hook_toggles(&engine, &new, &old);
        assert!(!engine.is_disabled("verification"));
    }

    #[tokio::test]
    async fn side_channel_factory_isolates_tools_and_omits_recorder() {
        // side-channel 工厂创建的子线程必须摘除 recorder（不写主 rollout），
        // 且继承主会话权限模式共享槽。
        let dir = tempfile::tempdir().unwrap();
        let reg = Arc::new(zhuye_llm::ModelRegistry::new());
        let tools = Arc::new(ToolRegistry::new());
        let cfg = zhuye_config::ZhuyeConfig::default();
        let parent_mode = Arc::new(parking_lot::RwLock::new(
            zhuye_protocol::PermissionMode::Plan,
        ));
        let factory = build_side_channel_factory(
            reg,
            tools,
            cfg,
            None,
            SideChannelSecurity {
                permission_resolver: None,
                yolo_classifier: None,
                yolo_threshold: 0.7,
                parent_mode,
                approvals: true,
                sandbox_default: None,
                sandbox_writable: Vec::new(),
                sandbox_network: None,
                prompt_guard: None,
                guard_stats: None,
                tool_defer_enabled: false,
            },
        );
        let thread = factory(
            "default",
            CancellationToken::new(),
            zhuye_core::side_channel::SideChannelContext {
                workspace: dir.path().to_path_buf(),
                model: "mock/mock-1".into(),
            },
        )
        .expect("side-channel factory 应成功构造线程");
        assert!(
            thread
                .config()
                .m4
                .as_ref()
                .expect("m4 应就位")
                .recorder
                .is_none(),
            "side-channel 不得写主会话 rollout"
        );
        assert!(
            thread.config().inherited_approval_mode.is_some(),
            "side-channel 应继承主会话权限模式槽"
        );
    }

    #[test]
    fn apply_coordinator_from_config_sets_error_and_clears_on_disable() {
        let dir = tempfile::tempdir().unwrap();
        let factory = zhuye_subagent::SubAgentFactory::new(
            zhuye_protocol::ThreadId::new(),
            "mock/mock-1",
            Arc::new(zhuye_llm::ModelRegistry::new()),
            None,
            Arc::new(ToolRegistry::new()),
            CancellationToken::new(),
            None,
        );
        // 预先注入 coordinator，模拟先启用后禁用/失败的热重载切换。
        factory.set_worktree_coordinator(Some(Arc::new(zhuye_tools::WorktreeCoordinator::new(
            dir.path().to_path_buf(),
        ))));
        assert!(factory.worktree_coordinator().is_some());

        let tools = ToolRegistry::new();
        // 非 git 目录启用 coordinator：必须写入 isolation error 并清掉旧 coordinator。
        let mut enabled_cfg = zhuye_config::ZhuyeConfig::default();
        enabled_cfg.coordinator = Some(zhuye_config::CoordinatorSection {
            enabled: Some(true),
            ..Default::default()
        });
        apply_coordinator_from_config(&enabled_cfg, dir.path(), None, &factory, &tools);
        assert!(
            factory.worktree_coordinator().is_none(),
            "git_root 失败时应记录 isolation error 而非保留旧 coordinator"
        );

        // 切回禁用状态：必须显式重置 worktree_coordinator(None)。
        factory.set_worktree_coordinator(Some(Arc::new(zhuye_tools::WorktreeCoordinator::new(
            dir.path().to_path_buf(),
        ))));
        let mut disabled_cfg = zhuye_config::ZhuyeConfig::default();
        disabled_cfg.coordinator = Some(zhuye_config::CoordinatorSection {
            enabled: Some(false),
            ..Default::default()
        });
        apply_coordinator_from_config(&disabled_cfg, dir.path(), None, &factory, &tools);
        assert!(
            factory.worktree_coordinator().is_none(),
            "禁用 coordinator 时必须清零 worktree_coordinator"
        );
    }

    #[test]
    fn autopilot_turn_aborted_clears_stale_failure_before_next_turn() {
        use zhuye_protocol::{
            AbortReason, ErrorEvent, Event, EventMsg, TokenUsage, TurnAbortedEvent,
            TurnCompleteEvent, TurnId, TurnStatus,
        };
        use zhuye_stream::autopilot::{AutopilotManager, AutopilotRun, AutopilotRunStatus};

        let dir = tempfile::tempdir().unwrap();
        let manager = AutopilotManager::new_with_root(dir.path().to_path_buf());
        let in_flight = std::sync::Mutex::new(AutopilotInFlight::default());
        let mut failure: Option<String> = None;

        // 先模拟一轮出错，再模拟回合被中断。
        let ev_err = Event {
            id: "1".into(),
            seq: 1,
            msg: EventMsg::Error(ErrorEvent {
                code: "ERR".into(),
                message: "transient error".into(),
                details: None,
            }),
        };
        process_autopilot_event(&ev_err, &manager, &in_flight, &mut failure);
        assert_eq!(failure.as_deref(), Some("transient error"));

        let ev_abort = Event {
            id: "2".into(),
            seq: 2,
            msg: EventMsg::TurnAborted(TurnAbortedEvent {
                turn_id: TurnId::new(),
                reason: AbortReason::UserInterrupt,
            }),
        };
        process_autopilot_event(&ev_abort, &manager, &in_flight, &mut failure);
        assert!(
            failure.is_none(),
            "TurnAborted 必须清空上一轮残留 failure: {failure:?}"
        );

        // 后续一次正常 autopilot run 不应被先前 failure 污染为 Failed。
        manager
            .add_run(AutopilotRun {
                id: "run-2".into(),
                executed_at_ms: 1000,
                task_id: None,
                status: AutopilotRunStatus::InProgress,
                error: None,
            })
            .unwrap();
        in_flight
            .lock()
            .unwrap()
            .turn_runs
            .push_back("run-2".into());

        let ev_done = Event {
            id: "3".into(),
            seq: 3,
            msg: EventMsg::TurnComplete(TurnCompleteEvent {
                turn_id: TurnId::new(),
                usage: TokenUsage::default(),
                status: TurnStatus::Success,
            }),
        };
        process_autopilot_event(&ev_done, &manager, &in_flight, &mut failure);

        let history = manager.load_history().unwrap();
        let run2 = history.into_iter().find(|r| r.id == "run-2").unwrap();
        assert_eq!(run2.status, AutopilotRunStatus::Success);
        assert_eq!(run2.error, None);
    }
}
