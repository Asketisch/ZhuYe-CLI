//! 稳定 ZhuYe 风格 TUI 的 ZhuYe runtime 引导启动。
//!
//! 加载 config,构建 model registry / provider / tools / AgentThread,
//! 然后在 `tui::run_async` 中进入 ZhuYe 风格的聊天循环。
//!
//! 能力面对齐 headless(`zhuye-exec`):M4(agent 定义 / skills / notes /
//! 恢复 / LLM 摘要压缩)、M5(子代理工厂 + runtime registry)、M6(MCP)、
//! LSP、telemetry、quota、sanitizer、hook engine 的装配细节在
//! [`crate::bootstrap_wiring`],本文件只做编排。

use crate::TuiArgs;
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;

use zhuye_core::{AgentConfig, AgentThread};
use zhuye_hooks::builtins::{PlanModeGate, build_read_before_edit};
use zhuye_llm::ModelRegistry;
use zhuye_permissions::{FilePermissionStore, StorePermissionResolver};
use zhuye_tools::ToolRegistry;

/// bootstrap 交给 TUI 主循环的运行时句柄:主循环需要的、但不属于
/// `AgentThread` 公开面的装配产物。
pub struct TuiRuntimeHandles {
    /// MCP / LSP 生命周期事件通道接收端(bootstrap 期起的服务把
    /// `EventMsg::McpServerStarted/Failed` 等发进来,主循环转 UiEvent)。
    pub lifecycle_rx: tokio::sync::mpsc::Receiver<zhuye_protocol::Event>,
    /// 会话取消令牌:主循环退出时级联取消在飞子代理(factory 与 engine 共享)。
    pub cancel: tokio_util::sync::CancellationToken,
    /// 文件权限存储(approvals 选 always-allow 时写规则,跨重启生效)。
    pub persistent_permissions: Option<Arc<dyn zhuye_permissions::PermissionStore>>,
    /// 模型注册表(`/model` 切换前的可用性校验)。
    pub registry: Arc<ModelRegistry>,
    /// 启动期完整 config(`/model` 解析 provider/model、状态展示)。
    pub config: zhuye_config::ZhuyeConfig,
    /// M2:resume 回放出的历史消息(非 resume 启动为空)。主循环据此把
    /// 既往对话回填进 scrollback,让 `-c` / `--resume` 有连续的视觉上下文。
    pub prior_messages: Vec<zhuye_llm::ChatMessage>,
    /// 运行时插件状态(bootstrap 期挂载的 skills / agents / MCP /
    /// shell hooks / slash 命令)。主循环在提交用户输入前用它展开
    /// `/plugin:ns:name` 命令;未装插件时为空句柄。
    pub plugin_runtime: zhuye_plugin::runtime::SharedPluginRuntime,
    /// LSP 连接管理器(LSP server 启动后共享)。`/lsp` 用它读诊断注册表 ——
    /// 此前 manager 被 bootstrap 直接丢弃,诊断数据拿不到。
    pub lsp_manager: Option<Arc<zhuye_lsp::LspConnectionManager>>,
}

/// 加载 config + 构建 ZhuYe runtime,然后进入 TUI 主循环。
pub fn run(args: TuiArgs) -> Result<()> {
    // v1.3 接线:`[analytics]` 段此前是死配置 —— TUI 从不启动 OTLP exporter
    // (headless `zhuye-exec` 有)。这里先读一次配置拿到该段,交给
    // logging::init 决定是否挂 OpenTelemetryLayer。
    let initial_cfg = zhuye_config::load_default();
    crate::logging::init(initial_cfg.analytics.as_ref());

    // M4:v1.4 D1 真实分词器(tokenizer feature)—— 压缩触发阈值与上下文
    // 估算用 tiktoken 替代 len/3.5 启发式。set-once;失败仅 warn,回退
    // 启发式,不阻塞启动(与 headless 同款注册)。
    match zhuye_compact::global_tiktoken_estimator() {
        Ok(est) => {
            if zhuye_compact::set_global_estimator(est) {
                tracing::info!("tiktoken estimator registered (tokenizer feature)");
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "tiktoken estimator init failed; using heuristic");
        }
    }

    // 使用 current_thread runtime，使 TUI 主循环在主线程上运行。
    // 这点很关键：fork 后的 crossterm 的 event::poll/read 使用了一个
    // 绑定到调用线程的内部锁。在 multi_thread runtime 下，async 任务
    // 会被工作线程抢走，导致 poll() 始终返回 false（与另一个线程
    // 产生锁竞争）。使用 current_thread 可以让一切保持在同一线程上。
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move { bootstrap_and_run(args).await })
}

async fn bootstrap_and_run(args: TuiArgs) -> Result<()> {
    use crate::bootstrap_wiring::{
        apply_coordinator_from_config, bootstrap_lsp, bootstrap_mcp, build_m4, build_m5,
        build_quota_tracker, build_sanitizer, build_telemetry_sink,
    };

    // 0. config.toml 语法体检:`load_default` 对解析失败静默回退默认值
    // (内部只记 tracing::debug,被 warn 级过滤器吞掉),用户的 providers /
    // 权限规则 / hooks 会**无声失效**。这里显式探测一次,解析失败立即在
    // 终端上给出可见告警。
    if let Some(path) = zhuye_config::default_config_path()
        && path.exists()
        && let Err(e) = zhuye_config::load_from_file(&path)
    {
        eprintln!(
            "⚠ 警告:{} 解析失败({e}) —— 已回退默认配置,providers/权限规则/hooks 可能未生效!",
            path.display()
        );
    }

    // 1. 加载 config + provider/model。
    let zhuye_cfg = zhuye_config::load_default();
    // `[sandbox].os_level` 的 `Option<bool>` 语义(与 zhuye-exec 对齐):
    // - `None` = 用户未表态 → 不桥接 env,让 `OsSandbox::from_env()` 走核心
    //   基线(env 未设置 = 默认开启);
    // - `Some(true)` = 显式要求开 → 桥接 env=1;
    // - `Some(false)` = 显式关闭 → 尊重表态,不桥接。
    // env 优先于 TOML,让 `ZHUYE_SANDBOX_OS_LEVEL=0` 能临时覆盖配置。
    // SAFETY: 使用 current_thread runtime，此时保证所有代码在单线程中执行，
    // 无并发读取环境变量的可能。set_var 仅在 bootstrap 阶段调用一次。
    if zhuye_cfg.sandbox.os_level == Some(true)
        && std::env::var_os("ZHUYE_SANDBOX_OS_LEVEL").is_none()
    {
        #[allow(unsafe_op_in_unsafe_fn)]
        unsafe {
            std::env::set_var("ZHUYE_SANDBOX_OS_LEVEL", "1");
        }
    }
    let registry = Arc::new(ModelRegistry::new());
    zhuye_cfg
        .apply_to_registry(&registry)
        .map_err(|e| anyhow::anyhow!("provider 构造失败: {e}"))?;
    // v2(上游 8da90e5):`active_provider()` 改名 `active_group()` ——
    // 模型组是唯一接入单元,返回值 = 活跃组 id(registry 池名)。
    let provider = zhuye_cfg.active_group().ok_or_else(|| {
        anyhow::anyhow!(
            "未配置任何可用模型组:请在 ~/.zhuye/config.toml 声明 [[model_group]],\
             或设置 OPENAI_API_KEY / ANTHROPIC_API_KEY 环境变量(组 openai / anthropic 有 env 兜底)"
        )
    })?;
    // v1.3 model 解析诚实化:不再回落内置默认,缺配置时如实报错。
    // v1.5:改走 `resolve_model_spec` —— 它是「静态值 + 动态值」的统一入口:
    // `model = "free"` 这类运行时才知道的值(从 provider 清单里挑一个免费
    // 模型)在此解析成真实 id。此前 TUI 走同步的 `resolve_model`,会把字面量
    // `"free"` 当模型名发给 provider(headless 能用、TUI 不能)。
    // 解析需要 registry(清单发现要打 provider 的 `/models` 端点),故放在
    // `apply_to_registry` 之后。
    let model = zhuye_config::resolve_model_spec(&zhuye_cfg, &registry)
        .await
        .map_err(|e| anyhow::anyhow!("model 解析失败: {e}"))?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "模型组 `{provider}` 未配置 model:请在 [[model_group]] 条目上 \
                 设置 model 字段,或设置 ZHUYE_MODEL 环境变量"
            )
        })?;

    // 1.5 `[sanitize]` 脱敏器 + `[hooks]` hook engine(含 builtin + 插件
    // hook),AgentThread 构造时注入 —— 此前 TUI 传 None,两段配置是死信。
    let sanitizer = build_sanitizer(zhuye_cfg.sanitize.as_ref());
    // 门控型 bundled 插件(上游 8da90e5 基建)的启用 / 禁用列表:enabled
    // 与下方 `bootstrap_plugins` 挂载列表同源(TUI 无 --plugin 显式覆盖
    // 参数,直接用 config `[plugins].enabled_plugins`);disabled 取
    // `[plugins].disabled_plugins`。显式禁用 > 显式启用 > 默认开关表。
    let plugin_enabled_ids = zhuye_cfg.plugins.enabled_plugins.clone();
    let plugin_disabled_ids = zhuye_cfg.plugins.disabled_plugins.clone();
    let mut hooks_cfg = zhuye_hooks::config::HooksConfig::from_zhuye_section(&zhuye_cfg.hooks);
    // verify-hooks 门控插件(默认关,双路径):插件启用 = 显式启用
    // verification / test_runner 两个内置 hook(与 exec 同口径,在
    // build_engine 之前注入;TUI 无 serve 的 explicit-only 收紧步骤)。
    if zhuye_plugin::bundled_plugin_enabled(
        "verify-hooks",
        &plugin_enabled_ids,
        &plugin_disabled_ids,
    ) {
        hooks_cfg.enable_hook_names(&["verification", "test_runner"]);
    }
    let hook_engine: Arc<zhuye_hooks::HookEngine> = Arc::new(hooks_cfg.build_engine());

    // 2. 注册内置工具的 Tool registry(与 zhuye-exec 同集合)。
    // 上游 8da90e5 起改走单一事实源 `register_builtin_tools_with_gates`
    // (exec / lib facade 共用,勿在此内联追加):门控项 web_search /
    // notebook_edit 按 bundled 插件启用状态决定注册与否 —— 显式禁用 =
    // 不进注册表(区别于 `[active].disallowed_tools` 的可见性过滤),
    // 默认全开时空配置行为不变;AskUserQuestion 上限改从
    // `[ask_user_question]` 段注入(此前 TUI 走 protocol 默认)。
    let tools = Arc::new(ToolRegistry::default());
    let gates = zhuye_plugin::bundled_tool_gates(&plugin_enabled_ids, &plugin_disabled_ids);
    let ask_uq_max = zhuye_cfg
        .ask_user_question
        .as_ref()
        .and_then(|s| s.resolved())
        .map(|r| r.max_questions as u32);
    zhuye_tools::register_builtin_tools_with_gates(
        &tools,
        ask_uq_max,
        Arc::new(zhuye_ast::AstTool::new()),
        gates,
    );

    // F01:prompt 注入 guard(与 exec 同口径,默认开启;env
    // `ZHUYE_PROMPT_GUARD` / `[prompt_guard] enabled=false` 可关)。开启后
    // 工具输出进模型上下文前被扫描,外部源(MCP/插件)工具注册定义时扫描;
    // builtin 直通不扫,故挂在 register_builtin_tools_with_gates 之后、
    // 任何外部源注册之前。
    let prompt_guard_enabled = crate::bootstrap_wiring::resolve_prompt_guard_enabled(&zhuye_cfg);
    let prompt_guard = prompt_guard_enabled.then(|| {
        tracing::info!(
            "[prompt_guard] enabled(F01 起默认开启,置 [prompt_guard] enabled=false 或 \
             ZHUYE_PROMPT_GUARD=0 可关闭):工具输出与外部工具定义将做注入扫描"
        );
        Arc::new(zhuye_sanitize::prompt_guard::PromptGuard::new())
    });
    let guard_stats =
        prompt_guard_enabled.then(|| Arc::new(zhuye_sanitize::guard_stats::GuardStats::new()));
    tools.set_prompt_guard(prompt_guard.clone(), guard_stats.clone());

    // 3. Task / team 存储。
    let task_store: Arc<dyn zhuye_task::TaskStore> = if args.ephemeral_tasks {
        Arc::new(zhuye_task::InMemoryTaskStore::default())
    } else {
        match zhuye_task::FileTaskStore::with_default_home() {
            Ok(s) => Arc::new(s),
            Err(e) => {
                tracing::warn!(error = %e, "FileTaskStore 失败,降级 InMemory");
                Arc::new(zhuye_task::InMemoryTaskStore::default())
            }
        }
    };
    let team_store: Arc<dyn zhuye_task::TeamStore> = if args.ephemeral_teams {
        Arc::new(zhuye_task::InMemoryTeamStore::default())
    } else {
        match zhuye_task::FileTeamStore::with_default_home() {
            Ok(s) => Arc::new(s),
            Err(e) => {
                tracing::warn!(error = %e, "FileTeamStore 失败,降级 InMemory");
                Arc::new(zhuye_task::InMemoryTeamStore::default())
            }
        }
    };
    let task_manager = Arc::new(zhuye_task::TaskManager::new(task_store, team_store));
    zhuye_task::register_task_tools(&tools, task_manager.clone());

    // 4. Workspace + permissions。
    let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let workspace = if args.auto_root {
        zhuye_core::detect_project_root(&workspace)
    } else {
        workspace
    };

    // 权限链:config.toml 展平规则(内存)+ 文件 store(持久化,含运行期
    // always-allow 写入)。file_store Arc 保留给 TuiRuntimeHandles,M3 交互
    // 补全用;chained 喂给 resolver。
    let (persistent_permissions, permission_resolver) = match FilePermissionStore::with_default_home(
    ) {
        Ok(file_store) => {
            let file_store: Arc<dyn zhuye_permissions::PermissionStore> = Arc::new(file_store);
            let cfg_store: Arc<dyn zhuye_permissions::PermissionStore> =
                Arc::new(zhuye_permissions::InMemoryPermissionStore::new());
            if let Some(sec) = &zhuye_cfg.permissions {
                // 展平 deny + allow 紧凑数组 + 显式 rules(与 headless 路径对齐)。
                // 必须 `.await` —— `PermissionStore::add` 是 async trait 方法,
                // 不 await 得到的是未 poll 的 Future,规则不会写入 store,
                // 导致 resolver 查到空规则列表 → NoMatch → 审批框误弹。
                // 单条落库失败仅 warn,不阻塞启动(与 zhuye-exec 路径一致)。
                for rule in &sec.expanded_rules() {
                    if let Err(e) = cfg_store.add(rule.clone()).await {
                        tracing::warn!(error = %e, "permission rule from config.toml 落库失败,跳过");
                    }
                }
            }
            let chained: Arc<dyn zhuye_permissions::PermissionStore> =
                Arc::new(zhuye_permissions::ChainedPermissionStore::new(vec![
                    cfg_store,
                    Arc::clone(&file_store),
                ]));
            let resolver: Arc<dyn zhuye_permissions::PermissionResolver> =
                Arc::new(StorePermissionResolver::new(chained));
            (Some(file_store), Some(resolver))
        }
        Err(e) => {
            tracing::warn!(error = %e, "FilePermissionStore 未挂载,/permissions 引导");
            (None, None)
        }
    };

    // 5. Session recorder + M4 + M5。
    // M2 resume 闭环:三选一(`--resume <id>` / `-c` / `-r N`)命中时把
    // session_id 换成目标线程 —— recorder 续写原 JSONL,M4 note store 等
    // per-thread 路径全部随之对齐;历史消息 replay 后经 preload 注入引擎,
    // 并交给 TUI 回填渲染。
    let resume_target = resolve_resume_target(&args)?;
    let prior_messages = match resume_target {
        Some(tid) => {
            // 定位 + 回放(任意日期桶 + 轮转副本 + 双 id 入口)走 submodule
            // 共享 API `reader::replay` —— 此前共享实现只扫近 3 天,本仓库
            // 维护过全盘扫描 workaround,共享 API 补齐后回归共享实现。
            // 见 `crate::resume`。
            let records =
                crate::resume::replay_all(&zhuye_rollout::path::default_base(), &tid).await?;
            let msgs = zhuye_core::resume::records_to_preload(&records);
            tracing::info!(
                thread_id = %tid,
                messages = msgs.len(),
                "resuming session(--resume/-c/-r)"
            );
            msgs
        }
        None => Vec::new(),
    };
    let session_id = resume_target.unwrap_or_else(zhuye_protocol::ThreadId::new);
    // recorder 提前创建：既要进 m4（父 agent 落库），又要 clone 给
    // SubAgentFactory（子 agent 的 Fork 记录 + per-child JSONL）。
    let recorder: Arc<dyn zhuye_protocol::RolloutRecorder> = Arc::new(
        zhuye_rollout::JsonlRolloutWriter::new(zhuye_rollout::path::default_base(), session_id),
    );

    let telemetry = build_telemetry_sink(&zhuye_cfg);
    // M4:agent 定义 / skills / notes / 恢复 / LLM 摘要压缩 / prompt 构建器。
    // memory(Composite:session 内存 + project/user 文件)、skills 工具、
    // note 工具均在此装配进 tools。
    // v1.x:compact 主前缀槽 —— bootstrap 创建,与 AgentConfig 共享(引擎每
    // 步模型调用更新),摘要器经 build_m4 注入只读 provider(摘要请求命中
    // 主前缀缓存,与 exec bootstrap_m4 同口径)。
    let compact_prefix_slot: zhuye_core::config::CompactPrefixSlot =
        Arc::new(parking_lot::RwLock::new(None));
    let m4 = build_m4(
        &workspace,
        "default",
        &model,
        &registry,
        session_id,
        zhuye_cfg.compact.trigger_tokens,
        &zhuye_cfg,
        telemetry.clone(),
        recorder.clone(),
        &tools,
        compact_prefix_slot.clone(),
    );
    // 插件 skills 能力的落点(m4 在下方移入 AgentConfig,先留 clone;
    // 与 exec 的 `skills_for_plugins` 同款)。
    let skills_for_plugins = m4.skills.clone();

    // 会话取消令牌:engine(Interrupt 级联)与 factory(child_token 挂载)
    // 共享同一份;主循环退出时 cancel,TUI 关窗不留下飞子代理。
    let cancel = tokio_util::sync::CancellationToken::new();

    // M5:子代理工厂 + call_<role> 工具(child registry / 父 skills /
    // always-on 可见集在 build_m5 内对齐 exec)。
    let factory = build_m5(
        &workspace,
        "default",
        &model,
        &registry,
        session_id,
        recorder.clone(),
        &m4,
        &zhuye_cfg,
        &tools,
    );
    factory.set_telemetry(telemetry.clone());
    // v1.4 A1:子代理运行注册表 + 会话令牌 —— 同一 Arc 双侧共享
    // (Op::Interrupt { child_id } 路由侧 / 工厂 spawn 登记侧)。
    let subagent_runtime = Arc::new(zhuye_core::SubagentRuntimeRegistry::new());
    factory.set_runtime_registry(subagent_runtime.clone());
    factory.set_cancel(cancel.clone());

    // Coordinator 模式:team spec 注入 factory + prompt section + scratchpad。
    let coord_enabled = zhuye_task::coordinator::CoordinatorConfig::from_env_or_config(
        zhuye_cfg
            .coordinator
            .as_ref()
            .unwrap_or(&zhuye_config::CoordinatorSection::default()),
    )
    .enabled;
    if coord_enabled {
        if let Err(e) = task_manager.sync_team_specs(&factory).await {
            tracing::warn!(error = %e, "coordinator: sync_team_specs 失败");
        }
    }
    apply_coordinator_from_config(&zhuye_cfg, &workspace, Some(&m4), &factory, &tools);

    // 回合级装配:token 预算 / 最大迭代 / 配额跟踪 / 工具级 env。
    let token_budget = zhuye_core::config::token_budget_from_env(
        zhuye_cfg
            .token_budget
            .as_ref()
            .and_then(|s| s.session_total_tokens),
    );
    let max_iterations =
        zhuye_core::config::max_iterations_from_env(zhuye_cfg.active.max_iterations);
    let quota_tracker = build_quota_tracker(&zhuye_cfg);
    // v1.5 R4:恢复上次的配额窗口(重启不静默重置;文件缺失 no-op)。
    if let Some(t) = &quota_tracker {
        t.load_state();
    }
    // web_search 工具级 env:`[web_search].api_key` → BRAVE_API_KEY。
    let mut tool_env = std::collections::HashMap::new();
    if let Some(ws) = &zhuye_cfg.web_search {
        if let Some(key) = &ws.api_key {
            if !key.is_empty() {
                tool_env.insert("BRAVE_API_KEY".to_string(), key.clone());
            }
        }
    }

    // v1.x:`[sandbox]` 段 → AgentConfig 沙箱基线(引擎 exec headless 同口径
    // df4081d 前形态)。此前 TUI 只桥接 `ZHUYE_SANDBOX_OS_LEVEL` env 供
    // /status 展示,`[sandbox]` 的实际执行面(writable_dirs / allow_network
    // → 命令包装)从未进 AgentConfig,是死配置。
    let sandbox_cfg = &zhuye_cfg.sandbox;
    let sandbox_default = (sandbox_cfg.os_level.is_some()
        || !sandbox_cfg.writable_dirs.is_empty()
        || sandbox_cfg.allow_network)
        .then(|| {
            zhuye_sandbox::OsSandbox::resolve(
                sandbox_cfg.os_level,
                sandbox_cfg.writable_dirs.clone(),
                sandbox_cfg.allow_network,
            )
            .enabled
        });
    let sandbox_writable = sandbox_cfg.writable_dirs.clone();
    let sandbox_network = sandbox_cfg.allow_network.then_some(true);
    if let Some(on) = sandbox_default {
        tracing::info!(
            enabled = on,
            writable_dirs = sandbox_cfg.writable_dirs.len(),
            allow_network = sandbox_cfg.allow_network,
            "[sandbox] resolved → AgentConfig.sandbox_default (env 优先)"
        );
    }

    // v1.x:models.dev 目录后台刷新(mock / 显式关闭时跳过;detached,
    // 不阻塞启动;/model 清单的窗口 / 输出上限 / 思考档位自动填充靠它保鲜)。
    {
        let provider = model.split_once('/').map_or(model.as_str(), |(p, _)| p);
        let is_mock = provider == "mock" || model.starts_with("mock");
        if !is_mock && std::env::var("ZHUYE_MODELS_DEV_REFRESH").as_deref() != Ok("0") {
            tokio::spawn(async move {
                match zhuye_llm::refresh_if_stale().await {
                    Ok(true) => tracing::debug!("models.dev 目录已按 TTL 后台刷新"),
                    Ok(false) => {}
                    Err(e) => tracing::debug!(
                        error = %e,
                        "models.dev 目录后台刷新失败(离线可用,沿用快照/磁盘缓存)"
                    ),
                }
            });
        }
    }

    // 6. AgentConfig + AgentThread(注入 sanitizer + hook engine)。
    let cfg = {
        let mut c = AgentConfig::new(model.clone(), workspace.clone())
            .with_approvals(true)
            // v1.x:`[sandbox]` 段 → 沙箱基线(见上方推导;None = 用户未表态,
            // 走 zhuye_sandbox 自身的核心基线)。
            .with_sandbox_default(sandbox_default)
            .with_sandbox_writable(sandbox_writable)
            .with_sandbox_network(sandbox_network)
            .with_m4(m4)
            // v1.10 功能4:`[model].reasoning_effort` 作为会话初始思考强度
            // (运行时仍可经 /effort 覆盖;此前 TUI 未接,该配置是死配置)。
            .with_initial_effort(zhuye_cfg.resolve_reasoning_effort())
            // v1.11 桌面#3:复杂度分级路由 —— `[routing.main.complexity]` 的
            // effort → 模型映射(空表 = 不启用;热重载 routing 段可更新)。
            .with_effort_model_routes(zhuye_cfg.effort_model_routes())
            // v1.5:用**已解析**的 spec 构建 routing(main slot 的 primary
            // 必须等于真实请求的模型)。`routing_policy()` 走同步解析,
            // 在 `model = "free"` 场景下拿到的是占位串 `"openai/free"`,
            // 会盖掉真实 id。
            .with_policy(Arc::new(zhuye_cfg.routing_policy_with(&model)))
            .with_token_budget(token_budget)
            .with_max_iterations(max_iterations)
            .with_quota_tracker(quota_tracker)
            .with_tool_env(tool_env)
            .with_telemetry(telemetry)
            .with_cancel(cancel.clone())
            .with_subagent_runtime(subagent_runtime)
            .with_session_id(session_id)
            .with_context_window_overrides(
                zhuye_cfg
                    .context_windows
                    .as_ref()
                    .map(|c| c.entries.clone())
                    .unwrap_or_default(),
            )
            // v1.x:compact 主前缀槽与摘要器共享(摘要请求命中主前缀缓存;
            // 槽由引擎每步模型调用更新,见上方创建点)。
            .with_compact_main_prefix_slot(compact_prefix_slot);
        // M2:resume 路径的历史预载(非 resume 时为空 Vec,no-op)。
        if !prior_messages.is_empty() {
            c = c.with_preload_messages(prior_messages.clone());
        }
        if let Some(resolver) = permission_resolver {
            c = c.with_permission_resolver(resolver);
        }
        // YOLO 分类器:与 headless 一致,PermissionMode::Bubble/Bypass 下
        // 由启发式判定哪些调用可静默放行。
        c.yolo_classifier = Some(Arc::new(zhuye_permissions::HeuristicYoloClassifier));
        // v1.x:配置段 → 特性开关(与 exec headless 装配同口径),另把
        // guard 句柄挂入(queue 消费:工具输出进上下文前扫描)。
        crate::bootstrap_wiring::apply_feature_sections(&mut c, &zhuye_cfg);
        c.prompt_guard = prompt_guard.clone();
        c.guard_stats = guard_stats.clone();
        // v1.x(tool-defer 门控插件,默认关):MCP 工具按需加载开关 ——
        // 与 exec headless 同口径(此前 TUI 未映射,显式启用是死配置)。
        c.tool_defer_enabled = gates.tool_defer;
        c
    };
    // registry / tools clone：AgentThread 持有 Arc clone。
    let thread = Arc::new(AgentThread::new(
        cfg,
        registry.clone(),
        tools.clone(),
        Some(sanitizer),
        Some(hook_engine),
    ));

    // 7. Plan mode hooks:PlanModeGate + read_before_edit。
    thread.register_hook(PlanModeGate::default_mode());
    let rbe_section = zhuye_cfg.hooks.read_before_edit.as_ref();
    let (_rbe_state, rbe_hook) = build_read_before_edit(
        rbe_section.and_then(|s| s.enabled),
        rbe_section.and_then(|s| s.mtime_drift_tolerance_ms),
    );
    thread.register_hook(rbe_hook);

    // 8. --plan-mode CLI flag。
    if args.plan_mode {
        thread
            .config()
            .set_permission_mode(zhuye_protocol::PermissionMode::Plan);
        tracing::info!("tui started with --plan-mode");
    }

    // 9. MCP / LSP bootstrap(失败仅 warn,不阻塞主流程);生命周期事件经
    // lifecycle channel 进 TUI 事件循环(/mcp overlay 与 Notice 行)。
    let (lifecycle_tx, lifecycle_rx) = tokio::sync::mpsc::channel::<zhuye_protocol::Event>(64);
    let mcp_manager = bootstrap_mcp(&zhuye_cfg, lifecycle_tx.clone(), tools.clone()).await;
    // v1.x:保留 LSP 连接管理器 —— `/lsp` 用它读诊断注册表(此前被丢弃,
    // publishDiagnostics 缓存的数据永远拿不到)。
    let lsp_manager = bootstrap_lsp(
        &zhuye_cfg,
        lifecycle_tx.clone(),
        tools.clone(),
        // lsp 门控插件粗粒度开关(上游 8da90e5,与 exec 同口径):显式禁用
        // 即整体关闭(工具不注册、server 不启动);`[lsp_servers]` config
        // 激活语义不变,插件启用无独立效果。
        zhuye_cfg.plugins.is_disabled("lsp"),
    )
    .await;

    // MCP 资源 / Prompts 读取工具(与 exec 对齐;MCP 未启用时挂空
    // manager,工具自身对空列表返回友好结果)。v1.6 补 Prompts 原语。
    let mcp_for_resources = mcp_manager.clone().unwrap_or_else(|| {
        let (tx, _rx) = tokio::sync::mpsc::channel::<zhuye_mcp::McpLifecycleEvent>(16);
        Arc::new(zhuye_mcp::McpConnectionManager::new(tx))
    });
    tools.register(Arc::new(zhuye_mcp::ListMcpResourcesTool::new(
        mcp_for_resources.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::ReadMcpResourceTool::new(
        mcp_for_resources.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::ListMcpPromptsTool::new(
        mcp_for_resources.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::GetMcpPromptTool::new(
        mcp_for_resources,
    )));

    // 9.5 插件挂载(对齐 headless 的 `bootstrap_plugins`):把启用插件的
    // skills / agents / MCP servers / shell hooks / slash 命令挂进共享
    // registry。HOME 缺失或 plugins 目录不存在时返回空句柄,不阻塞启动。
    // 每个成功挂载的插件 emit `PluginLoaded` 走 lifecycle 通道 → 通知流。
    let mcp_for_plugins = mcp_manager.clone().unwrap_or_else(|| {
        let (tx, _rx) = tokio::sync::mpsc::channel::<zhuye_mcp::McpLifecycleEvent>(16);
        Arc::new(zhuye_mcp::McpConnectionManager::new(tx))
    });
    let plugin_runtime = zhuye_plugin::runtime::bootstrap_plugins(
        tools.clone(),
        thread.hook_engine(),
        mcp_for_plugins,
        skills_for_plugins,
        factory,
        &zhuye_cfg.plugins.enabled_plugins,
        Some(lifecycle_tx),
    )
    .await;

    // 10. 进入 ZhuYe 风格的 TUI 主循环，接入 agent thread。
    crate::tui::run_async(
        args,
        thread,
        TuiRuntimeHandles {
            lifecycle_rx,
            cancel,
            persistent_permissions,
            registry,
            config: zhuye_cfg,
            prior_messages,
            plugin_runtime,
            lsp_manager,
        },
    )
    .await
}

/// M2:resume 三选一解析(`--resume <id>` / `-c` / `-r N`)。
/// 与 exec 的 `resolve_resume_thread_id` 同语义;返回目标线程 id。
fn resolve_resume_target(args: &TuiArgs) -> Result<Option<zhuye_protocol::ThreadId>> {
    if let Some(s) = &args.resume {
        // 支持完整 UUID 或唯一前缀(≥4 位),前缀语义与 headless `session show`
        // 对齐:短前缀直接拒绝,命中多个会话时报错并给出候选数。
        let tid = crate::resume::resolve_thread_id(s)?;
        return Ok(Some(tid));
    }
    if args.continue_last || args.resume_by.is_some() {
        let base = zhuye_rollout::path::default_base();
        let tid =
            zhuye_rollout::index::resolve_session_index(&base, args.continue_last, args.resume_by)?;
        return Ok(Some(tid));
    }
    Ok(None)
}
