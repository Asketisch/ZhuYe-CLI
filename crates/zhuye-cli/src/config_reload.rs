//! 配置热重载接线(v1.x `ConfigWatcher`)。
//!
//! 背景:submodule 的 `zhuye_config::ConfigWatcher` 会监听
//! `~/.zhuye/config.toml` 的变更并把新配置推给订阅者;headless
//! (`zhuye-exec`)据此重建 provider client、切换 model、推
//! `EventMsg::ConfigReloaded`。TUI 此前**完全没有**这个 watcher ——
//! 改配置后必须重启 TUI 才生效,`[routing] fallbacks`、`[model]` 之类
//! 的改动统统不认。
//!
//! 本模块负责:
//! - `diff_sections` —— 纯函数,算出本轮变更了哪些配置段;
//! - `spawn_config_reload_task` —— 后台任务:应用新 provider client →
//!   必要时切 model → 推一条 Notice 回界面。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use zhuye_config::ZhuyeConfig;
use zhuye_core::AgentConfig;
use zhuye_llm::ModelRegistry;
use zhuye_mcp::{McpConnectionManager, McpServerConfig};
use zhuye_plugin::runtime::{PluginReloadOptions, SharedPluginRuntime, reload_plugins_v2};
use zhuye_subagent::SubAgentFactory;
use zhuye_tools::ToolRegistry;

use crate::bootstrap_wiring::{apply_coordinator_from_config, apply_hook_toggles};

/// TUI 热重载期间需要同步刷新的运行时句柄集合。
pub(crate) struct ConfigReloadDeps {
    pub factory: Option<Arc<SubAgentFactory>>,
    pub mcp_manager: Option<Arc<McpConnectionManager>>,
    pub tools: Arc<ToolRegistry>,
    pub plugin_runtime: Option<SharedPluginRuntime>,
    pub hook_engine: Option<Arc<zhuye_hooks::HookEngine>>,
    pub lifecycle_tx: tokio::sync::mpsc::Sender<zhuye_protocol::Event>,
    pub cancel: CancellationToken,
}

fn provider_of_spec(spec: &str) -> String {
    spec.split_once('/')
        .map(|(p, _)| p)
        .unwrap_or("openai")
        .to_string()
}

/// 算出两份配置之间变更了哪些段(段名列表)。
///
/// 段名与 `zhuye-exec` 的 `diff_sections` 对齐,便于两边行为一致。
pub fn diff_sections(old: &ZhuyeConfig, new: &ZhuyeConfig) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    macro_rules! cmp_section {
        ($field:ident, $name:literal) => {
            if old.$field != new.$field {
                out.push($name.to_string());
            }
        };
    }
    cmp_section!(active, "active");
    cmp_section!(prompts, "prompts");
    // 模型组(`[[model_group]]`)是 v2 唯一的模型接入单元 —— 组增删改
    // (端点 / 凭据 / 默认 model)统一报 "model_group",与引擎 exec 的
    // diff_sections 同名对齐(上游 8da90e5 起)。registry 侧经
    // `apply_to_registry` 已生效,此处只补段名报告。
    cmp_section!(model_group, "model_group");
    cmp_section!(compact, "compact");
    cmp_section!(token_budget, "token_budget");
    cmp_section!(sandbox, "sandbox");
    cmp_section!(hooks, "hooks");
    cmp_section!(mcp_servers, "mcp_servers");
    cmp_section!(lsp_servers, "lsp_servers");
    cmp_section!(plugins, "plugins");
    cmp_section!(routing, "routing");
    cmp_section!(subagent_models, "subagent_models");
    cmp_section!(coordinator, "coordinator");
    cmp_section!(sanitize, "sanitize");
    cmp_section!(model, "model");
    cmp_section!(model_discovery, "model_discovery");
    cmp_section!(context_windows, "context_windows");
    cmp_section!(goal, "goal");
    cmp_section!(telemetry, "telemetry");
    cmp_section!(analytics, "analytics");
    cmp_section!(notifications, "notifications");
    // v1.x:`[cache_warming]` 段变更 → reload 报告(与引擎 exec 的
    // diff_sections 名单对齐;关闭即取消在飞保温任务,用户应看到反馈)。
    cmp_section!(cache_warming, "cache_warming");
    cmp_section!(web_search, "web_search");
    // v1.x(e52bfda 起)新增段:与 bootstrap_wiring::apply_feature_sections
    // 的装配面同批 —— 段改了热重载要如实报告(实际生效发生在下一进程
    // 实例或下一回合,视段而定)。
    cmp_section!(task_budget, "task_budget");
    cmp_section!(provenance, "provenance");
    cmp_section!(dynamic_context, "dynamic_context");
    cmp_section!(tool_journal, "tool_journal");
    cmp_section!(turn_scheduling, "turn_scheduling");
    // 存量补漏:`[tool_results]` 段(e246299 起已在 schema,名单一直没跟上)。
    cmp_section!(tool_results, "tool_results");
    cmp_section!(permissions, "permissions");
    // v2 新增段:TUI 补全版比引擎 exec 的名单更全(exec 只报常用段),
    // 这里保持「能 diff 的段都报」口径,Notice 不漏变更。
    cmp_section!(ask_user_question, "ask_user_question");
    cmp_section!(prompt_guard, "prompt_guard");
    cmp_section!(subagents, "subagents");
    cmp_section!(postgres_session, "postgres_session");
    cmp_section!(sse_redis, "sse_redis");
    cmp_section!(bridge, "bridge");
    cmp_section!(voice, "voice");
    cmp_section!(dap, "dap");
    cmp_section!(acp, "acp");
    out
}

/// 启动配置热重载后台任务。
///
/// 每次配置变更与 headless `zhuye-exec` 对齐:重建 provider client、同步
/// model / context window / plugin v2 (`model-routing`)/ MCP / coordinator /
/// hooks / token_budget / active.max_iterations / subagent_models /
/// cache_warming / compact 策略 / 用户命令弹窗快照,并推送 Notice。
pub(crate) fn spawn_config_reload_task(
    watcher: zhuye_config::ConfigWatcher,
    registry: Arc<ModelRegistry>,
    agent_cfg: AgentConfig,
    path: std::path::PathBuf,
    previous_cfg: ZhuyeConfig,
    ui_tx: tokio::sync::mpsc::UnboundedSender<crate::adapter::UiEvent>,
    deps: ConfigReloadDeps,
) {
    tokio::spawn(async move {
        let mut rx = watcher.subscribe();
        // 不要在循环前预调 `rx.changed()`「跳过初始值」—— watch::Receiver
        // 新订阅时已把当前值视为已见,那次预调会吞掉启动后第一次真实变更。
        let mut prev = previous_cfg;
        loop {
            let changed = tokio::select! {
                _ = deps.cancel.cancelled() => break,
                res = rx.changed() => res,
            };
            if changed.is_err() {
                break;
            }
            let new_cfg = rx.borrow().clone();
            match handle_reload(&prev, &new_cfg, &registry, &agent_cfg, &path, &ui_tx, &deps).await
            {
                Ok(()) => {}
                Err(e) => tracing::warn!(error = %e, "config reload failed"),
            }
            prev = new_cfg;
        }
        tracing::debug!("config reload task exiting");
    });
}

/// 模型 / 端点 / 窗口覆盖相关段是否变化(决定是否重建 ModelRegistry 池)。
///
/// 引擎 df4081d 镜像:仅这五段变化时才值得重建 —— 无关段(`[mcp_servers]`
/// / `[hooks]` 等)变更或空重载时无条件 `apply_to_registry` 会重建全部
/// 连接池,并把在飞 mock 会话的脚本游标顶掉。
fn registry_cfg_changed(old: &ZhuyeConfig, new: &ZhuyeConfig) -> bool {
    old.model_group != new.model_group
        || old.active != new.active
        || old.model != new.model
        || old.context_windows != new.context_windows
        || old.model_discovery != new.model_discovery
}

/// 应用一次配置变更。返回 `Ok(())` 表示已生效并已推事件。
async fn handle_reload(
    old_cfg: &ZhuyeConfig,
    new_cfg: &ZhuyeConfig,
    registry: &Arc<ModelRegistry>,
    agent_cfg: &AgentConfig,
    path: &std::path::Path,
    ui_tx: &tokio::sync::mpsc::UnboundedSender<crate::adapter::UiEvent>,
    deps: &ConfigReloadDeps,
) -> Result<(), String> {
    if registry_cfg_changed(old_cfg, new_cfg) {
        new_cfg
            .apply_to_registry(registry)
            .map_err(|e| format!("apply_to_registry failed: {e}"))?;
    }
    let sections_changed = diff_sections(old_cfg, new_cfg);
    if old_cfg.prompts != new_cfg.prompts {
        *agent_cfg.prompt_default.write() = new_cfg.prompts.clone();
    }

    let old_spec = zhuye_config::resolve_model_spec(old_cfg, registry)
        .await
        .map_err(|e| format!("resolve old model failed: {e}"))?;
    let new_spec = zhuye_config::resolve_model_spec(new_cfg, registry)
        .await
        .map_err(|e| format!("resolve new model failed: {e}"))?;

    if let Some(m4) = agent_cfg.m4.as_ref() {
        m4.compactor
            .set_trigger_policy(zhuye_core::config::compact_trigger_policy(
                new_cfg.compact.trigger_tokens,
                new_cfg.compact.trigger_ratio,
            ));
    }

    let effective_model = new_spec
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| agent_cfg.current_model());
    let window_overrides = new_cfg.effective_context_window_overrides(&effective_model);
    agent_cfg.set_context_window_overrides(window_overrides.clone());
    zhuye_llm::set_context_window_overrides(&window_overrides);

    let model_changed = old_spec != new_spec && new_spec.is_some();
    if let Some(new_model) = new_spec.as_ref()
        && model_changed
    {
        agent_cfg.set_model(new_model.clone());
        if let Some(f) = deps.factory.as_deref() {
            f.set_default_model(new_model.clone());
        }
        tracing::info!(
            old = old_spec.as_deref().unwrap_or("<none>"),
            new = %new_model,
            "config reload: model swapped"
        );
        let mut sc = zhuye_protocol::SessionConfiguredEvent::new(
            new_model.clone(),
            provider_of_spec(new_model),
        );
        let window_size = agent_cfg
            .context_window_override_for(new_model)
            .or_else(|| zhuye_llm::context_window_for(new_model));
        sc.context_window_size = window_size;
        *agent_cfg.context_window_size.write() = window_size;
        let _ = deps
            .lifecycle_tx
            .send(zhuye_protocol::Event::new(
                zhuye_protocol::EVENT_ID_NONE,
                zhuye_protocol::EventMsg::SessionConfigured(sc),
            ))
            .await;
    }

    // MCP server 热重载(校验失败仅 warn 保留旧连接)。
    if old_cfg.mcp_servers != new_cfg.mcp_servers
        && let Some(manager) = deps.mcp_manager.as_deref()
    {
        match new_cfg.mcp_server_configs() {
            Ok(new_shapes) => {
                let new_configs: Vec<McpServerConfig> =
                    new_shapes.into_iter().map(McpServerConfig::from).collect();
                manager
                    .reload(new_configs, |_name, tool_names| {
                        for tn in tool_names {
                            deps.tools.unregister(tn);
                        }
                    })
                    .await
                    .map_err(|e| format!("mcp reload: {e}"))?;
            }
            Err(e) => {
                tracing::warn!(
                    error = %e,
                    "MCP config invalid on reload; existing servers kept running"
                );
            }
        }
    }

    // Coordinator 热重载。
    if sections_changed.iter().any(|s| s == "coordinator")
        && let Some(f) = deps.factory.as_deref()
    {
        apply_coordinator_from_config(
            new_cfg,
            agent_cfg.current_workspace().as_path(),
            agent_cfg.m4.as_ref(),
            f,
            &deps.tools,
        );
    }

    // Plugin v2: `[plugins]` / `[routing]` 热重载 + 命令弹窗快照刷新。
    let mut updated_commands: Option<Vec<(String, String)>> = None;
    if sections_changed
        .iter()
        .any(|s| s == "plugins" || s == "routing")
        && let Some(rt) = deps.plugin_runtime.as_ref()
    {
        let routing_changed = sections_changed.iter().any(|s| s == "routing");
        let updated_runtime_plugins: Vec<Arc<dyn zhuye_plugin::RuntimePlugin>> = if routing_changed
        {
            vec![Arc::new(
                zhuye_model_routing::ModelRoutingPlugin::from_zhuye_config(
                    new_cfg,
                    Some(&agent_cfg.current_model()),
                    agent_cfg.quota_tracker.clone(),
                ),
            )]
        } else {
            Vec::new()
        };
        reload_plugins_v2(
            rt,
            PluginReloadOptions {
                enabled_plugins: new_cfg.plugins.enabled_plugins.clone(),
                disabled_plugins: new_cfg.plugins.disabled_plugins.clone(),
                plugin_configs: new_cfg.plugins.config.clone(),
                updated_runtime_plugins,
            },
        )
        .await;
        let user_cmd_dirs = vec![
            agent_cfg
                .current_workspace()
                .join(".zhuye")
                .join("commands"),
            zhuye_config::data_path_or_relative(&["commands"]),
        ];
        let entries = {
            let guard = rt.lock().await;
            if let Some(inner) = guard.as_ref() {
                inner.register_user_commands(&user_cmd_dirs);
                inner
                    .commands()
                    .list()
                    .into_iter()
                    .map(|cmd| (cmd.name, cmd.description.unwrap_or_default()))
                    .collect()
            } else {
                Vec::new()
            }
        };
        updated_commands = Some(entries);
    }

    // `[hooks]` enable/disable 差集。
    if sections_changed.iter().any(|s| s == "hooks")
        && let Some(engine) = deps.hook_engine.as_ref()
    {
        apply_hook_toggles(engine, &old_cfg.hooks, &new_cfg.hooks);
    }

    // `[token_budget]`。
    if sections_changed.iter().any(|s| s == "token_budget") {
        let budget = zhuye_core::config::token_budget_from_env(
            new_cfg
                .token_budget
                .as_ref()
                .and_then(|s| s.session_total_tokens),
        );
        agent_cfg.set_token_budget(budget);
    }

    // `active.max_iterations`。
    if sections_changed.iter().any(|s| s == "active") {
        let max_iter = zhuye_core::config::max_iterations_from_env(new_cfg.active.max_iterations);
        agent_cfg.set_max_iterations(max_iter);
    }

    // `[subagent_models]`。
    if sections_changed.iter().any(|s| s == "subagent_models")
        && let Some(f) = deps.factory.as_deref()
    {
        f.set_child_registry(new_cfg.to_child_registry().map(Arc::new));
    }

    // `[cache_warming]` + 缓存代际失效。
    if sections_changed.iter().any(|s| s == "cache_warming") {
        let settings = new_cfg
            .cache_warming
            .as_ref()
            .map_or_else(zhuye_llm::CacheWarmingSettings::default, |s| s.resolved());
        agent_cfg.enable_cache_warming(settings);
    }
    if !sections_changed.is_empty() {
        agent_cfg.bump_cache_generation();
    }

    tracing::info!(path = %path.display(), "config reload applied");
    let _ = ui_tx.send(crate::adapter::UiEvent {
        kind: crate::adapter::UiEventKind::ConfigReloaded {
            config: Box::new(new_cfg.clone()),
            sections_changed,
            plugin_commands: updated_commands,
        },
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_with_model(model: &str) -> ZhuyeConfig {
        ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "openai".into(),
                endpoint: "openai".into(),
                api_key: Some("k".into()),
                model: Some(model.into()),
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn no_change_yields_empty_diff() {
        let a = cfg_with_model("gpt-4o");
        let b = cfg_with_model("gpt-4o");
        assert!(diff_sections(&a, &b).is_empty());
    }

    #[test]
    fn registry_rebuild_gated_on_model_related_sections_only() {
        // 引擎 df4081d 镜像:仅模型/端点/窗口覆盖五段变化才重建 ModelRegistry
        // 池;无关段(此处以 [hooks] 为例)变更与空重载都不得触发重建。
        let base = ZhuyeConfig::default();
        assert!(!registry_cfg_changed(&base, &base), "空重载不得触发重建");
        let mut hooks_changed = base.clone();
        hooks_changed.hooks = zhuye_config::schema::HooksSection::default();
        assert!(
            !registry_cfg_changed(&base, &hooks_changed),
            "无关段变更不得触发重建"
        );
        // 五段逐项:任一变化都要触发。
        let mut group_changed = base.clone();
        group_changed.model_group = vec![zhuye_config::ModelGroupSection {
            id: "g".into(),
            endpoint: "openai".into(),
            ..Default::default()
        }];
        assert!(registry_cfg_changed(&base, &group_changed));
        let mut active_changed = base.clone();
        active_changed.active.group = Some("g".into());
        assert!(registry_cfg_changed(&base, &active_changed));
        let mut model_changed = base.clone();
        model_changed.model = Some(zhuye_config::schema::ModelSection::default());
        assert!(registry_cfg_changed(&base, &model_changed));
        let mut windows_changed = base.clone();
        windows_changed.context_windows =
            Some(zhuye_config::schema::ContextWindowsSection::default());
        assert!(registry_cfg_changed(&base, &windows_changed));
        let mut discovery_changed = base.clone();
        discovery_changed.model_discovery =
            Some(zhuye_config::schema::ModelDiscoverySection::default());
        assert!(registry_cfg_changed(&base, &discovery_changed));
    }

    #[test]
    fn model_change_is_reported() {
        let a = cfg_with_model("gpt-4o");
        let b = cfg_with_model("gpt-4o-mini");
        let d = diff_sections(&a, &b);
        // v2:model 挂在模型组(`[[model_group]]` 条目的 `model` 字段),
        // `[active]` 只剩 group / credential / max_iterations 等 —— 组没变
        // 则 active 不变。
        assert!(d.iter().any(|s| s == "model_group"), "{d:?}");
        assert!(!d.iter().any(|s| s == "active"), "{d:?}");
    }

    #[test]
    fn routing_change_is_reported() {
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.routing = Some(zhuye_config::RoutingSection::default());
        let d = diff_sections(&a, &b);
        assert!(d.iter().any(|s| s == "routing"), "{d:?}");
    }

    #[test]
    fn model_discovery_change_is_reported() {
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.model_discovery = Some(zhuye_config::ModelDiscoverySection::default());
        let d = diff_sections(&a, &b);
        assert!(d.iter().any(|s| s == "model_discovery"), "{d:?}");
    }

    #[test]
    fn model_group_change_is_reported() {
        // `[[model_group]]` 段增删改都要进热重载 Notice 的变更段列表。
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.model_group = vec![zhuye_config::ModelGroupSection {
            id: "bigmodel".into(),
            endpoint: "openai".into(),
            api_key: Some("k".into()),
            ..Default::default()
        }];
        let d = diff_sections(&a, &b);
        assert!(d.iter().any(|s| s == "model_group"), "{d:?}");
    }

    #[test]
    fn subagent_models_change_is_reported() {
        // v2 段名 `[subagent_models]`(v1 旧名 `[subagent_providers]` 由
        // 引擎 load 迁移接管)—— 段变更要进 Notice 列表。
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.subagent_models = Some(zhuye_config::schema::SubagentModelsSection::default());
        let d = diff_sections(&a, &b);
        assert!(d.iter().any(|s| s == "subagent_models"), "{d:?}");
    }

    #[test]
    fn cache_warming_change_is_reported() {
        // v1.x:`[cache_warming]` 段变更要进 Notice 列表(与引擎 exec 的
        // diff_sections 名单对齐;此前漏段比,Notice 报「变更段: (无)」)。
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.cache_warming = Some(zhuye_config::schema::CacheWarmingSection {
            enabled: Some(false),
            ..Default::default()
        });
        let d = diff_sections(&a, &b);
        assert!(d.iter().any(|s| s == "cache_warming"), "{d:?}");
    }

    #[test]
    fn v1x_feature_sections_change_is_reported() {
        // v1.x(e52bfda 起)新增的五个特性段 + 存量 `[tool_results]`,
        // 段变更都要进热重载 Notice 列表(与 apply_feature_sections
        // 装配面同批,名单与 schema 顶层段对齐)。
        let a = ZhuyeConfig::default();
        let mut b = ZhuyeConfig::default();
        b.task_budget = Some(zhuye_config::schema::TaskBudgetSection::default());
        b.provenance = Some(zhuye_config::schema::ProvenanceSection::default());
        b.dynamic_context = Some(zhuye_config::schema::DynamicContextSection::default());
        b.tool_journal = Some(zhuye_config::schema::ToolJournalSection::default());
        b.turn_scheduling = Some(zhuye_config::schema::TurnSchedulingSection::default());
        b.tool_results = Some(zhuye_config::schema::ToolResultsSection::default());
        let d = diff_sections(&a, &b);
        for name in [
            "task_budget",
            "provenance",
            "dynamic_context",
            "tool_journal",
            "turn_scheduling",
            "tool_results",
        ] {
            assert!(d.iter().any(|s| s == name), "缺 {name}:{d:?}");
        }
    }

    #[tokio::test]
    async fn handle_reload_resyncs_model_routing_plugin_budget_and_iterations() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Arc::new(ToolRegistry::new());
        let hooks = Arc::new(zhuye_hooks::HookEngine::new());
        let (mcp_tx, _mcp_rx) = tokio::sync::mpsc::channel(8);
        let mcp = Arc::new(McpConnectionManager::new(mcp_tx));
        let skills = Arc::new(zhuye_skills::SkillsCatalog::new());
        let registry = Arc::new(ModelRegistry::new());
        let factory = Arc::new(SubAgentFactory::new(
            zhuye_protocol::ThreadId::new(),
            "mock/mock-1",
            registry.clone(),
            None,
            tools.clone(),
            CancellationToken::new(),
            None,
        ));
        let (lifecycle_tx, _lifecycle_rx) = tokio::sync::mpsc::channel(16);

        let mut old_cfg = cfg_with_model("mock-1");
        old_cfg.active.group = Some("openai".into());
        old_cfg.plugins.config.insert(
            "model-routing".into(),
            serde_json::json!({ "models_dev_refresh": false }),
        );
        let routing_plugin: Arc<dyn zhuye_plugin::RuntimePlugin> =
            Arc::new(zhuye_model_routing::ModelRoutingPlugin::from_zhuye_config(
                &old_cfg,
                Some("openai/mock-1"),
                None,
            ));
        let plugin_rt = zhuye_plugin::runtime::bootstrap_plugins_v2(
            tools.clone(),
            hooks.clone(),
            mcp.clone(),
            skills,
            factory.clone(),
            zhuye_plugin::runtime::PluginBootstrapOptions {
                workspace: dir.path().to_path_buf(),
                session_id: zhuye_protocol::ThreadId::new(),
                model_registry: registry.clone(),
                enabled_plugins: Vec::new(),
                disabled_plugins: Vec::new(),
                plugin_configs: old_cfg.plugins.config.clone(),
                event_tx: Some(lifecycle_tx.clone()),
                runtime_plugins: vec![routing_plugin],
            },
        )
        .await;
        assert!(
            plugin_rt
                .lock()
                .await
                .as_ref()
                .unwrap()
                .is_runtime_mounted("model-routing")
        );

        let agent_cfg = AgentConfig::new("openai/mock-1", dir.path().to_path_buf());
        let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
        let deps = ConfigReloadDeps {
            factory: Some(factory),
            mcp_manager: Some(mcp),
            tools,
            plugin_runtime: Some(plugin_rt.clone()),
            hook_engine: Some(hooks),
            lifecycle_tx,
            cancel: CancellationToken::new(),
        };

        let mut new_cfg = old_cfg.clone();
        new_cfg.plugins.disabled_plugins = vec!["model-routing".into()];
        new_cfg.active.max_iterations = Some(9);
        new_cfg.token_budget = Some(zhuye_config::schema::TokenBudgetSection {
            session_total_tokens: Some(42_000),
            ..Default::default()
        });
        handle_reload(
            &old_cfg,
            &new_cfg,
            &registry,
            &agent_cfg,
            &dir.path().join("config.toml"),
            &ui_tx,
            &deps,
        )
        .await
        .expect("handle_reload 应成功");

        assert!(
            !plugin_rt
                .lock()
                .await
                .as_ref()
                .unwrap()
                .is_runtime_mounted("model-routing"),
            "热重载禁用 model-routing 后应立即卸载"
        );
        assert_eq!(*agent_cfg.max_iterations.read(), 9);
        assert_eq!(*agent_cfg.token_budget.read(), Some(42_000));
        let ev = ui_rx.recv().await.expect("应收到 ConfigReloaded UiEvent");
        match ev.kind {
            crate::adapter::UiEventKind::ConfigReloaded {
                sections_changed,
                plugin_commands,
                ..
            } => {
                assert!(sections_changed.contains(&"plugins".to_string()));
                assert!(plugin_commands.is_some());
            }
            other => panic!("期望 ConfigReloaded, 实际 {other:?}"),
        }
    }
}
