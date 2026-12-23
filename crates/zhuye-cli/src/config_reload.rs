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
//! - `spawn_config_reload_task` —— 后台任务:应用新 provider client →
//!   必要时切 model → 推一条 Notice 回界面（变更段名单以引擎
//!   `ZhuyeConfig::diff().section_names()` 为生产 SSOT）；
//! - `diff_sections` —— 仅 `#[cfg(test)]` 保留的段名对照镜像。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use zhuye_config::ZhuyeConfig;
use zhuye_core::AgentConfig;
use zhuye_llm::ModelRegistry;
use zhuye_mcp::McpConnectionManager;
use zhuye_plugin::runtime::SharedPluginRuntime;
use zhuye_subagent::SubAgentFactory;
use zhuye_tools::ToolRegistry;

/// TUI 热重载期间需要同步刷新的运行时句柄集合。
pub(crate) struct ConfigReloadDeps {
    pub factory: Option<Arc<SubAgentFactory>>,
    pub mcp_manager: Option<Arc<McpConnectionManager>>,
    pub lsp_manager: Option<Arc<zhuye_lsp::LspConnectionManager>>,
    pub tools: Arc<ToolRegistry>,
    pub plugin_runtime: Option<SharedPluginRuntime>,
    pub hook_engine: Option<Arc<zhuye_hooks::HookEngine>>,
    pub lifecycle_tx: tokio::sync::mpsc::Sender<zhuye_protocol::Event>,
    pub plugin_overrides: crate::bootstrap::CliPluginOverrides,
    pub cancel: CancellationToken,
}

/// 仅测试用镜像：算出两份配置之间变更了哪些段，用于与 `ZhuyeConfig::diff().section_names()` 做对等核对。
#[cfg(test)]
pub(crate) fn diff_sections(old: &ZhuyeConfig, new: &ZhuyeConfig) -> Vec<String> {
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
    cmp_section!(secrets, "secrets");
    cmp_section!(rollout, "rollout");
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
            let mut new_cfg = rx.borrow().clone();
            deps.plugin_overrides.apply(&mut new_cfg);
            if prev == new_cfg {
                continue;
            }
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

/// 应用一次配置变更（核心装配热重载委托给 `zhuye_exec::handle_reload_with_lsp`，
/// 再补充 TUI 独占的 global context window 同步、`SessionConfigured` 窗口字段填充、
/// `user_commands` 刷新与完整段 diff）。返回 `Ok(())` 表示已生效并已推事件。
async fn handle_reload(
    old_cfg: &ZhuyeConfig,
    new_cfg: &ZhuyeConfig,
    registry: &Arc<ModelRegistry>,
    agent_cfg: &AgentConfig,
    path: &std::path::Path,
    ui_tx: &tokio::sync::mpsc::UnboundedSender<crate::adapter::UiEvent>,
    deps: &ConfigReloadDeps,
) -> Result<(), String> {
    let sections_changed = old_cfg.diff(new_cfg).section_names();
    // 拦截渠道容量为 4：`zhuye_exec::handle_reload_with_lsp` 单轮最多发送 SessionConfigured + ConfigReloaded 两帧，
    // 有界缓冲可防止在函数返回前阻塞；待其返回后立即在当前函数全量排空。
    let (intercept_tx, mut intercept_rx) = tokio::sync::mpsc::channel(4);

    zhuye_exec::handle_reload_with_lsp(
        old_cfg,
        new_cfg,
        registry,
        agent_cfg,
        deps.factory.as_deref(),
        None,
        path,
        &intercept_tx,
        deps.mcp_manager.as_deref(),
        deps.lsp_manager.as_deref(),
        &deps.tools,
        deps.plugin_runtime.as_ref(),
        deps.hook_engine.as_ref(),
    )
    .await?;

    // 1. `zhuye_exec` 不刷新进程级全局 context window 覆盖表，此处补充同步供 TUI HUD 读取。
    let effective_model = agent_cfg.current_model();
    let window_overrides = new_cfg.effective_context_window_overrides(&effective_model);
    zhuye_llm::set_context_window_overrides(&window_overrides);

    // 2. 拦截并增强 `SessionConfigured`（补充 `context_window_size` 供 HUD 保留上下文条），
    //    丢弃 `zhuye_exec` 发出的窄版 `ConfigReloaded` 以免触发双份 Notice。
    while let Ok(ev) = intercept_rx.try_recv() {
        match ev.msg {
            zhuye_protocol::EventMsg::SessionConfigured(mut sc) => {
                let window_size = agent_cfg
                    .context_window_override_for(&sc.model)
                    .or_else(|| zhuye_llm::context_window_for(&sc.model));
                sc.context_window_size = window_size;
                *agent_cfg.context_window_size.write() = window_size;
                let _ = deps
                    .lifecycle_tx
                    .send(zhuye_protocol::Event::new(
                        ev.id,
                        zhuye_protocol::EventMsg::SessionConfigured(sc),
                    ))
                    .await;
            }
            zhuye_protocol::EventMsg::ConfigReloaded(_) => {}
            other => {
                let _ = deps
                    .lifecycle_tx
                    .send(zhuye_protocol::Event::new(ev.id, other))
                    .await;
            }
        }
    }

    // 3. `zhuye_exec::reload_plugins_v2` 不重扫用户命令目录，此处刷新并收集 `plugin_commands`。
    let mut updated_commands: Option<Vec<(String, String)>> = None;
    if sections_changed
        .iter()
        .any(|s| s == "plugins" || s == "routing")
        && let Some(rt) = deps.plugin_runtime.as_ref()
    {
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

    // 4. 若仅 TUI 独占扩展段（exec 窄版 diff 未涵盖）变化，仍推进缓存代际。
    if !sections_changed.is_empty()
        && zhuye_exec::diff_sections_for_test(old_cfg, new_cfg).is_empty()
    {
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

    /// 与 `zhuye_exec::handle_reload` 保持同一 5 段模型池重建门控契约（供回归单测校验）。
    /// 热重载判断是否需要重建 `ModelRegistry`(委托上游 `ZhuyeConfig::diff`)。
    pub(crate) fn registry_cfg_changed(old: &ZhuyeConfig, new: &ZhuyeConfig) -> bool {
        old.diff(new).affects_model_registry()
    }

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
        b.secrets = Some(zhuye_config::SecretsSection::default());
        b.rollout = Some(zhuye_config::RolloutSection::default());
        let d = diff_sections(&a, &b);
        for name in [
            "task_budget",
            "provenance",
            "dynamic_context",
            "tool_journal",
            "turn_scheduling",
            "tool_results",
            "secrets",
            "rollout",
        ] {
            assert!(d.iter().any(|s| s == name), "缺 {name}:{d:?}");
        }
        // 与引擎生产 SSOT `ZhuyeConfig::diff().section_names()` 机械对等核对。
        let mut local_sorted = d;
        local_sorted.sort();
        let mut engine_sorted = a.diff(&b).section_names();
        engine_sorted.sort();
        assert_eq!(
            local_sorted, engine_sorted,
            "本地 diff_sections 镜像与引擎 section_names() 漂移"
        );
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
                // 测试装配不涉及插件提示词段与流量变换,sink 置 None。
                prompt_sections_sink: None,
                traffic_transforms_sink: None,
                extra: Default::default(),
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
            lsp_manager: None,
            tools,
            plugin_runtime: Some(plugin_rt.clone()),
            hook_engine: Some(hooks),
            lifecycle_tx,
            plugin_overrides: Default::default(),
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

    #[tokio::test]
    async fn handle_reload_model_swap_preserves_context_window_size_for_hud() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Arc::new(ToolRegistry::new());
        let hooks = Arc::new(zhuye_hooks::HookEngine::new());
        let registry = Arc::new(ModelRegistry::new());
        let (lifecycle_tx, mut lifecycle_rx) = tokio::sync::mpsc::channel(8);

        let mut old_cfg = cfg_with_model("mock-1");
        old_cfg.active.group = Some("openai".into());
        old_cfg.apply_to_registry(&registry).unwrap();

        let mut new_cfg = old_cfg.clone();
        new_cfg.model_group[0].model = Some("gpt-4o".into());
        new_cfg.context_windows = Some(zhuye_config::schema::ContextWindowsSection {
            entries: std::collections::HashMap::from([("openai/gpt-4o".into(), 64_000)]),
        });

        let agent_cfg = AgentConfig::new("openai/mock-1", dir.path().to_path_buf());
        let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
        let deps = ConfigReloadDeps {
            factory: None,
            mcp_manager: None,
            lsp_manager: None,
            tools,
            plugin_runtime: None,
            hook_engine: Some(hooks),
            lifecycle_tx,
            plugin_overrides: Default::default(),
            cancel: CancellationToken::new(),
        };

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
        .expect("handle_reload 切换模型应成功");

        assert_eq!(*agent_cfg.context_window_size.read(), Some(64_000));
        let mut saw_session_configured = false;
        while let Ok(ev) = lifecycle_rx.try_recv() {
            match ev.msg {
                zhuye_protocol::EventMsg::SessionConfigured(sc) => {
                    assert_eq!(sc.context_window_size, Some(64_000));
                    saw_session_configured = true;
                }
                zhuye_protocol::EventMsg::ConfigReloaded(_) => {
                    panic!("exec 窄版 ConfigReloaded 不应透传到 lifecycle_tx 造成双 Notice");
                }
                _ => {}
            }
        }
        assert!(
            saw_session_configured,
            "模型变更后必须经拦截器补齐 window_size 并转发 SessionConfigured"
        );
        let ui_ev = ui_rx.recv().await.expect("应收到唯一 TUI ConfigReloaded");
        assert!(matches!(
            ui_ev.kind,
            crate::adapter::UiEventKind::ConfigReloaded { .. }
        ));
    }

    #[test]
    fn cli_plugin_overrides_survive_disk_reload_merge() {
        let overrides = crate::bootstrap::CliPluginOverrides {
            plugin_profile: Some(zhuye_protocol::PluginProfile::Pure),
            plugins: Some(vec!["goal-mode".into()]),
            disable_plugins: vec!["plan-mode".into()],
        };
        let mut disk_cfg = ZhuyeConfig::default();
        overrides.apply(&mut disk_cfg);
        assert_eq!(
            disk_cfg.plugins.profile,
            zhuye_protocol::PluginProfile::Pure
        );
        assert_eq!(
            disk_cfg.plugins.enabled_plugins,
            vec!["goal-mode".to_string()]
        );
        assert_eq!(
            disk_cfg.plugins.disabled_plugins,
            vec!["plan-mode".to_string()]
        );
        // 幂等再应用不重复追加。
        overrides.apply(&mut disk_cfg);
        assert_eq!(
            disk_cfg.plugins.enabled_plugins,
            vec!["goal-mode".to_string()]
        );
        assert_eq!(
            disk_cfg.plugins.disabled_plugins,
            vec!["plan-mode".to_string()]
        );
    }

    #[tokio::test]
    async fn handle_reload_forwards_lsp_manager_and_tracks_lsp_section_change() {
        let dir = tempfile::tempdir().unwrap();
        let tools = Arc::new(ToolRegistry::new());
        let hooks = Arc::new(zhuye_hooks::HookEngine::new());
        let registry = Arc::new(ModelRegistry::new());
        let (lifecycle_tx, mut lifecycle_rx) = tokio::sync::mpsc::channel(8);
        let (lsp_tx, _lsp_rx) = tokio::sync::mpsc::channel(8);
        let lsp = Arc::new(zhuye_lsp::LspConnectionManager::new(lsp_tx));

        let old_cfg = cfg_with_model("mock-1");
        let mut new_cfg = old_cfg.clone();
        new_cfg.lsp_servers.servers.insert(
            "rust".into(),
            zhuye_config::LspServerEntry {
                command: "true".into(),
                timeout_ms: Some(1_000),
                ..Default::default()
            },
        );

        let agent_cfg = AgentConfig::new("openai/mock-1", dir.path().to_path_buf());
        let (ui_tx, mut ui_rx) = tokio::sync::mpsc::unbounded_channel();
        let deps = ConfigReloadDeps {
            factory: None,
            mcp_manager: None,
            lsp_manager: Some(lsp.clone()),
            tools,
            plugin_runtime: None,
            hook_engine: Some(hooks),
            lifecycle_tx,
            plugin_overrides: Default::default(),
            cancel: CancellationToken::new(),
        };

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
        .expect("lsp 热重载应成功");

        lsp.shutdown().await;
        while lifecycle_rx.try_recv().is_ok() {}
        let ui_ev = ui_rx.recv().await.expect("应收到 ConfigReloaded");
        match ui_ev.kind {
            crate::adapter::UiEventKind::ConfigReloaded {
                sections_changed, ..
            } => assert!(sections_changed.contains(&"lsp_servers".to_string())),
            other => panic!("期望 ConfigReloaded, 实际 {other:?}"),
        }
    }
}
