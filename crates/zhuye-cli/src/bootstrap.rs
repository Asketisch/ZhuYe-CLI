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
    /// 启动期未合并 CLI 覆盖前的磁盘基线配置（供 `ConfigWatcher` 作初始比较基线，避免首次读写 `~/.zhuye/` 触发虚假插件重载）。
    pub watcher_seed_config: zhuye_config::ZhuyeConfig,
    /// CLI 启动参数对 `[plugins]` 段的进程级覆盖（热重载期间持续保留，防止被磁盘配置冲掉）。
    pub(crate) plugin_overrides: CliPluginOverrides,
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
    /// v1.12 智能切换主动轮询编排器(`smart-switch` 默认开且声明了 quota 时 `Some`)。
    pub smart_switch: Option<Arc<zhuye_llm::SmartSwitchController>>,
    /// MCP 连接管理器(供配置热重载重建/下线 server)。
    pub mcp_manager: Option<Arc<zhuye_mcp::McpConnectionManager>>,
    /// 子代理工厂(供热重载更新默认模型 / child_registry / coordinator)。
    pub factory: Arc<zhuye_subagent::SubAgentFactory>,
    /// 共享工具注册表(供热重载增删 MCP / coordinator 工具)。
    pub tools: Arc<ToolRegistry>,
    /// 共享 Hook 引擎(供热重载切换内置/配置 hook)。
    pub hook_engine: Arc<zhuye_hooks::HookEngine>,
    /// 生命周期事件发送端(smart-switch / config reload 的 SessionConfigured 共用)。
    pub lifecycle_tx: tokio::sync::mpsc::Sender<zhuye_protocol::Event>,
    /// resume 时探测到的未完成输入数（上次崩溃/强退遗留，TUI 启动时仅提示、不重放）。
    pub unsettled_inputs: usize,
    /// 当前激活的 agent 定义名（默认 `"default"`，或由 `--agent` 指定）。
    pub agent_name: String,
    /// 共享 skills 目录（bootstrap 期扫描，供 `/skills` overlay 展示与重载）。
    pub skills_catalog: Arc<zhuye_skills::SkillsCatalog>,
    /// 共享记忆 store（供 `/memories` 查看与管理）。
    pub memory_store: Arc<dyn zhuye_memory::MemoryStore>,
    /// 启动期 `-i/--image` 已校验通过的图片路径，交给 TUI 主循环提交或预挂载到 composer。
    pub initial_images: Vec<PathBuf>,
}

/// CLI 启动参数对 `[plugins]` 段的进程级覆盖（热重载期间需持续合并，避免被磁盘 `config.toml` 冲掉）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CliPluginOverrides {
    pub plugin_profile: Option<zhuye_protocol::PluginProfile>,
    pub plugins: Option<Vec<String>>,
    pub disable_plugins: Vec<String>,
}

impl CliPluginOverrides {
    pub(crate) fn from_args(args: &TuiArgs) -> Self {
        let plugins = args
            .plugins
            .as_ref()
            .map(|list| {
                list.iter()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .filter(|v| !v.is_empty());
        Self {
            plugin_profile: args.plugin_profile.map(Into::into),
            plugins,
            disable_plugins: args
                .disable_plugins
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub(crate) fn apply(&self, cfg: &mut zhuye_config::ZhuyeConfig) {
        if let Some(profile) = self.plugin_profile {
            cfg.plugins.profile = profile;
        }
        if let Some(list) = &self.plugins {
            cfg.plugins.enabled_plugins = list.clone();
        }
        for id in &self.disable_plugins {
            if !cfg
                .plugins
                .disabled_plugins
                .iter()
                .any(|existing| existing == id)
            {
                cfg.plugins.disabled_plugins.push(id.clone());
            }
        }
    }
}

/// 将 `--prompt-profile` 字符串解析为协议层的 `PromptSelection`。
pub(crate) fn parse_prompt_selection(profile: &str) -> zhuye_protocol::PromptSelection {
    match profile {
        "default" => zhuye_protocol::PromptSelection::Default,
        "auto" => zhuye_protocol::PromptSelection::Auto,
        other => zhuye_protocol::PromptSelection::Manual {
            profile: other.to_string(),
        },
    }
}

/// 校验 `--image` 传入的图片路径（检查扩展名 png/jpeg/gif/webp/bmp、可读性与 10MiB 上限），
/// 使非法图片在进入 raw mode 前即 fail-fast 报错退出。
pub(crate) fn resolve_initial_images(paths: &[String]) -> Result<Vec<PathBuf>> {
    const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
    let mut resolved = Vec::with_capacity(paths.len());
    for raw in paths {
        let p = PathBuf::from(raw);
        let ext_ok = p.extension().and_then(|e| e.to_str()).is_some_and(|e| {
            matches!(
                e.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
            )
        });
        if !ext_ok {
            anyhow::bail!("不支持的图片格式(仅 png/jpeg/gif/webp/bmp): {raw}");
        }
        let meta = std::fs::metadata(&p).map_err(|e| anyhow::anyhow!("读取图片失败 {raw}: {e}"))?;
        if !meta.is_file() {
            anyhow::bail!("图片路径不是普通文件: {raw}");
        }
        if meta.len() > MAX_IMAGE_BYTES {
            anyhow::bail!("图片超过 10MiB 上限({} bytes): {raw}", meta.len());
        }
        resolved.push(p);
    }
    Ok(resolved)
}

/// 若指定 `--prompt-profile`，在进 TUI 前应用并校验证明方案存在；
/// 方案不存在时消费 `EventMsg::Error` 并 fail-fast。
async fn apply_prompt_profile(thread: &AgentThread, profile: Option<&str>) -> Result<()> {
    let Some(profile) = profile else {
        return Ok(());
    };
    let selection = parse_prompt_selection(profile);
    let sub = zhuye_protocol::Submission::with_id(
        uuid::Uuid::new_v4().to_string(),
        zhuye_protocol::Op::PromptCommand {
            action: zhuye_protocol::PromptAction::Select {
                selection: Some(selection),
            },
        },
    );
    let mut handle = thread.submit(sub).await;
    while let Some(ev) = handle.next().await {
        if let zhuye_protocol::EventMsg::Error(err) = ev.msg {
            anyhow::bail!("{}", err.message);
        }
    }
    Ok(())
}

/// 加载 config + 构建 ZhuYe runtime,然后进入 TUI 主循环。
pub fn run(args: TuiArgs) -> Result<()> {
    // 0. 单次读取并解析 config.toml：解析失败时向终端输出可见告警后回退默认配置
    // （此前先 warn_if_config_malformed 再 load_default 会对 config.toml 读盘并解析两次）。
    let zhuye_cfg = load_default_with_warning();
    crate::logging::init(zhuye_cfg.analytics.as_ref());

    // 在构造 tokio runtime 之前的纯单线程期桥接 `[sandbox].os_level` env，
    // 彻底消除异步多线程窗口内 `unsafe set_var` 的并发读取风险。
    maybe_bridge_sandbox_os_level(&zhuye_cfg);

    // 使用 current_thread runtime，使 TUI 主循环在主线程上运行。
    // 这点很关键：fork 后的 crossterm 的 event::poll/read 使用了一个
    // 绑定到调用线程的内部锁。在 multi_thread runtime 下，async 任务
    // 会被工作线程抢走，导致 poll() 始终返回 false（与另一个线程
    // 产生锁竞争）。使用 current_thread 可以让一切保持在同一线程上。
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;

    runtime.block_on(async move { bootstrap_and_run(args, zhuye_cfg).await })
}

fn load_default_with_warning() -> zhuye_config::ZhuyeConfig {
    let Some(path) = zhuye_config::default_config_path() else {
        return zhuye_config::ZhuyeConfig::default();
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return zhuye_config::ZhuyeConfig::default();
        }
        Err(e) => {
            eprintln!(
                "⚠ 警告:{} 读取失败({e}) —— 已回退默认配置,providers/权限规则/hooks 可能未生效!",
                path.display()
            );
            return zhuye_config::ZhuyeConfig::default();
        }
    };
    match zhuye_config::load_from_str(&text) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!(
                "⚠ 警告:{} 解析失败({e}) —— 已回退默认配置,providers/权限规则/hooks 可能未生效!",
                path.display()
            );
            zhuye_config::ZhuyeConfig::default()
        }
    }
}

/// `[sandbox].os_level` 的 `Option<bool>` 语义(与 zhuye-exec 对齐):
/// - `None` = 用户未表态 → 不桥接 env,让 `OsSandbox::from_env()` 走核心
///   基线(env 未设置 = 默认开启);
/// - `Some(true)` = 显式要求开 → 桥接 env=1;
/// - `Some(false)` = 显式关闭 → 尊重表态,不桥接。
/// env 优先于 TOML,让 `ZHUYE_SANDBOX_OS_LEVEL=0` 能临时覆盖配置。
///
/// # Safety
/// 仅在 `run()` 构造 tokio runtime 之前的纯单线程启动期调用一次，此时无任何并发读 env 线程。
fn maybe_bridge_sandbox_os_level(zhuye_cfg: &zhuye_config::ZhuyeConfig) {
    if zhuye_cfg.sandbox.os_level == Some(true)
        && std::env::var_os("ZHUYE_SANDBOX_OS_LEVEL").is_none()
    {
        #[allow(unsafe_op_in_unsafe_fn)]
        unsafe {
            std::env::set_var("ZHUYE_SANDBOX_OS_LEVEL", "1");
        }
    }
}

/// 纯 helper：按 CLI 启动参数解析初始工作区路径。
pub(crate) fn resolve_workspace(args: &TuiArgs, cwd: PathBuf) -> PathBuf {
    if args.auto_root {
        zhuye_core::detect_project_root(&cwd)
    } else {
        cwd
    }
}

/// 纯 helper：按 CLI 参数解析初始权限模式。
pub(crate) fn resolve_initial_permission_mode(args: &TuiArgs) -> zhuye_protocol::PermissionMode {
    if args.plan_mode {
        zhuye_protocol::PermissionMode::Plan
    } else if args.full_auto {
        zhuye_protocol::PermissionMode::Bubble
    } else {
        zhuye_protocol::PermissionMode::Auto
    }
}

/// TUI 侧的插件禁用清单 = 用户配置 + 本仓默认禁用的内建插件。
///
/// `turn-meter` 在 TUI 侧默认关闭:该插件按 `DynamicReminder` 槽注入「当前回合
/// 计量」提示段,引擎在 `model_call` 组装请求时把它作为**尾部** user
/// `<system-reminder>` 消息追加(指针 62ddd352 / v0.1.21 起:请求级临时注入,
/// 不再写入历史与 rollout —— 此前逐迭代持久化一条会让长工具回路上下文膨胀)。
/// 但提醒仍占据请求尾部 user 槽位:每轮迭代的最后一条 user message 依然是
/// `<plugin-reminder>` 提醒段,而不是用户的真实输入。对真实 provider 这是
/// 语义污染(模型看到的「最后一条用户消息」是自省提醒);本地 mock 网关已按
/// 上游契约跳过 `<system-reminder>` user 消息(`mock_anthropic_server.py`,
/// H10 锚点),显式启用不会再破坏 H4/H7 的 `MOCK REPLY: <用户输入>` 断言。
///
/// 该计量信息对 TUI 用户无独立价值(`/status` 已展示上下文组成与用量),
/// 故本仓默认不挂载;用户可在 `[plugins].enabled_plugins` 里显式启用 —— 此时
/// 本仓**不**追加禁用项(禁用清单优先级高于启用清单,不追加才尊重显式意图)。
pub(crate) fn tui_disabled_plugins(
    user_disabled: Vec<String>,
    user_enabled: &[String],
) -> Vec<String> {
    let mut ids = user_disabled;
    let explicitly_enabled = user_enabled
        .iter()
        .any(|id| id.split('@').next() == Some("turn-meter"));
    if !explicitly_enabled && !ids.iter().any(|id| id == "turn-meter") {
        ids.push("turn-meter".to_string());
    }
    ids
}

/// 纯 helper：构造 HookEngine 并根据 `verify-hooks` 门控插件状态注入内置 verification hooks。
pub(crate) fn build_hook_engine(
    hooks_section: &zhuye_config::HooksSection,
    profile: zhuye_protocol::PluginProfile,
    enabled_plugins: &[String],
    disabled_plugins: &[String],
) -> Arc<zhuye_hooks::HookEngine> {
    let mut hooks_cfg = zhuye_hooks::config::HooksConfig::from_zhuye_section(hooks_section);
    // verify-hooks 门控插件(默认关,双路径):插件启用 = 显式启用
    // verification / test_runner 两个内置 hook(与 exec 同口径,在
    // build_engine 之前注入;TUI 无 serve 的 explicit-only 收紧步骤)。
    if zhuye_plugin::bundled_plugin_enabled_with_profile(
        "verify-hooks",
        profile,
        enabled_plugins,
        disabled_plugins,
    ) {
        hooks_cfg.enable_hook_names(&["verification", "test_runner"]);
    }
    Arc::new(hooks_cfg.build_engine())
}

/// `build_tool_registry` 的结构化产物。
pub(crate) struct BuiltToolRegistry {
    pub tools: Arc<ToolRegistry>,
    pub prompt_guard: Option<Arc<zhuye_sanitize::prompt_guard::PromptGuard>>,
    pub guard_stats: Option<Arc<zhuye_sanitize::guard_stats::GuardStats>>,
    pub gates: zhuye_tools::BundledToolGates,
}

/// 纯 helper：注册内置工具（单一事实源 `zhuye_session::default_tool_registry_with_options`）并挂载 prompt guard。
pub(crate) fn build_tool_registry(
    zhuye_cfg: &zhuye_config::ZhuyeConfig,
    profile: zhuye_protocol::PluginProfile,
    enabled_plugins: &[String],
    disabled_plugins: &[String],
) -> BuiltToolRegistry {
    let gates =
        zhuye_plugin::bundled_tool_gates_with_profile(profile, enabled_plugins, disabled_plugins);
    let ask_uq_resolved = zhuye_cfg
        .ask_user_question
        .as_ref()
        .and_then(|s| s.resolved());
    let ask_uq_max = ask_uq_resolved.as_ref().map(|r| r.max_questions as u32);
    let ask_uq_max_options = ask_uq_resolved.as_ref().map(|r| r.max_options);
    let tools =
        zhuye_session::default_tool_registry_with_options(ask_uq_max, ask_uq_max_options, gates);

    let prompt_guard_enabled = crate::bootstrap_wiring::resolve_prompt_guard_enabled(zhuye_cfg);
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
    BuiltToolRegistry {
        tools,
        prompt_guard,
        guard_stats,
        gates,
    }
}

/// 纯 helper：解析 `[web_search].api_key` 等工具环境变量映射。
pub(crate) fn build_tool_env(
    zhuye_cfg: &zhuye_config::ZhuyeConfig,
) -> std::collections::HashMap<String, String> {
    let mut tool_env = std::collections::HashMap::new();
    if let Some(ws) = &zhuye_cfg.web_search
        && let Some(key) = &ws.api_key
        && !key.is_empty()
    {
        tool_env.insert("BRAVE_API_KEY".to_string(), key.clone());
    }
    tool_env
}

/// 纯 helper：从 `[sandbox]` 段推导 AgentConfig 沙箱基线。
///
/// 返回 `(os 沙箱开关, 额外可写目录, 网络开关, protect_git)`。
/// `protect_git` 原样透传三态：`None` 默认保护（`FullAccess` 回合放开），
/// `Some(true)` 始终只读，`Some(false)` 允许写工作区 `.git`。
/// 任一字段显式配置（含仅 `protect_git`）即解析 os 沙箱开关，与
/// `zhuye_session::apply_sandbox_config` 同口径 —— 否则后面的
/// `with_sandbox_default` 会把共享层刚打开的开关盖回 `None`。
pub(crate) fn resolve_sandbox_baseline(
    sandbox_cfg: &zhuye_config::SandboxSection,
) -> (Option<bool>, Vec<PathBuf>, Option<bool>, Option<bool>) {
    let configured = sandbox_cfg.os_level.is_some()
        || !sandbox_cfg.writable_dirs.is_empty()
        || sandbox_cfg.allow_network
        || sandbox_cfg.protect_git.is_some();
    let sandbox_default = configured.then(|| {
        zhuye_sandbox::OsSandbox::resolve(
            sandbox_cfg.os_level,
            sandbox_cfg.writable_dirs.clone(),
            sandbox_cfg.allow_network,
        )
        .enabled
    });
    (
        sandbox_default,
        sandbox_cfg.writable_dirs.clone(),
        sandbox_cfg.allow_network.then_some(true),
        sandbox_cfg.protect_git,
    )
}

/// 纯 helper：当恢复会话的 Prompt Snapshot 模型与当前一致时写入 `AgentConfig` 缓存槽。
///
/// 与引擎侧 `zhuye-exec` 的恢复路径同口径（`crates/runtime/exec/src/headless.rs`）：
/// - `mutable_memory` / `mutable_persona` 经共享 API
///   `zhuye_core::ledger::extract_mutable_sections_from_system_json` 从快照正文还原，
///   否则恢复后首轮必然判失效、跨重启前缀缓存打不中；
/// - `permission_mode` / `tools_fingerprint` 置 `None` —— 快照来自磁盘旧版记录，
///   引擎侧按 `## Active Mode` 段头做模式边界校验、工具指纹按通配处理。
pub(crate) fn restore_prompt_snapshot_if_matching(
    c: &mut AgentConfig,
    model: &str,
    prompt_snapshot: Option<&(String, serde_json::Value)>,
) {
    if let Some((snap_model, snap_system)) = prompt_snapshot
        && snap_model == model
    {
        let (mutable_memory, mutable_persona) =
            zhuye_core::ledger::extract_mutable_sections_from_system_json(snap_system);
        c.prompt_snapshot
            .write()
            .replace(zhuye_core::config::PromptSnapshotSlot {
                model: snap_model.clone(),
                system_json: snap_system.clone(),
                generation: c.current_cache_generation(),
                mutable_memory,
                mutable_persona,
                permission_mode: None,
                tools_fingerprint: None,
                // 磁盘恢复旧记录:插件 FrozenHeader 指纹未知,置 None 兼容
                // (首次命中后引擎按实时值重捕获,与 tools_fingerprint 同口径)。
                frozen_sections_fingerprint: None,
            });
    }
}

async fn bootstrap_and_run(args: TuiArgs, zhuye_cfg: zhuye_config::ZhuyeConfig) -> Result<()> {
    // 在后台阻塞线程池并发预热 tiktoken BPE 分词器，避免同步阻塞首帧进入 TUI。
    tokio::task::spawn_blocking(|| match zhuye_compact::global_tiktoken_estimator() {
        Ok(est) => {
            if zhuye_compact::set_global_estimator(est) {
                tracing::info!("tiktoken estimator registered (tokenizer feature)");
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "tiktoken estimator init failed; using heuristic");
        }
    });
    let workspace = resolve_workspace(
        &args,
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    );
    let (thread, handles) = assemble_runtime(&args, zhuye_cfg, workspace).await?;
    crate::tui::run_async(args, thread, handles).await
}

/// 无 PTY 可直接调用的运行时装配边界，返回就绪的 `AgentThread` 与 [`TuiRuntimeHandles`]。
pub(crate) async fn assemble_runtime(
    args: &TuiArgs,
    mut zhuye_cfg: zhuye_config::ZhuyeConfig,
    workspace: PathBuf,
) -> Result<(Arc<AgentThread>, TuiRuntimeHandles)> {
    use crate::bootstrap_wiring::{
        SideChannelSecurity, bootstrap_lsp, bootstrap_mcp, build_m5, build_side_channel_factory,
        register_tui_m4_tools, spawn_autopilot_driver, spawn_cron_driver,
        spawn_memory_consolidation_task, wire_goal_queue_plugin,
    };

    // 0. 启动期参数前置解析与校验（在进 TUI 前对非法图片路径 fail-fast）。
    let initial_images = resolve_initial_images(&args.images)?;
    let agent_name = args
        .agent
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("default")
        .to_string();

    // 1. 解析 registry + model。
    let registry = Arc::new(ModelRegistry::new());
    zhuye_cfg
        .apply_to_registry(&registry)
        .map_err(|e| anyhow::anyhow!("provider 构造失败: {e}"))?;
    let provider = zhuye_cfg.active_group().ok_or_else(|| {
        anyhow::anyhow!(
            "未配置任何可用模型组:请在 ~/.zhuye/config.toml 声明 [[model_group]],\
             或设置 OPENAI_API_KEY / ANTHROPIC_API_KEY 环境变量(组 openai / anthropic 有 env 兜底)"
        )
    })?;
    let model = zhuye_config::resolve_model_spec(&zhuye_cfg, &registry)
        .await
        .map_err(|e| anyhow::anyhow!("model 解析失败: {e}"))?
        .ok_or_else(|| {
            anyhow::anyhow!(
                "模型组 `{provider}` 未配置 model:请在 [[model_group]] 条目上 \
                 设置 model 字段,或设置 ZHUYE_MODEL 环境变量"
            )
        })?;
    zhuye_llm::set_context_window_overrides(&zhuye_cfg.effective_context_window_overrides(&model));

    // 1.5 sanitizer + 插件开关解析（合并 CLI `--plugin-profile` / `--disable-plugin`）+ hook + builtin tools。
    // 先保存未含 CLI 覆盖的磁盘基线供 ConfigWatcher 比对，防止启动后首次读写 `~/.zhuye/` 触发虚假重载并冲掉 CLI 覆盖。
    let watcher_seed_config = zhuye_cfg.clone();
    let plugin_overrides = CliPluginOverrides::from_args(args);
    plugin_overrides.apply(&mut zhuye_cfg);
    let effective_profile = zhuye_cfg.plugins.profile;
    let sanitizer = zhuye_session::build_sanitizer(zhuye_cfg.sanitize.as_ref());
    let plugin_enabled_ids = match args.plugins.as_deref() {
        Some(list) if !list.is_empty() => list.to_vec(),
        _ => zhuye_cfg.plugins.enabled_plugins.clone(),
    };
    let plugin_disabled_ids = tui_disabled_plugins(
        zhuye_cfg.plugins.disabled_plugins.clone(),
        &plugin_enabled_ids,
    );
    // `plan-mode` 已抽为可关闭插件：若显式传 `--plan-mode` 但插件已禁用或处于 `pure` 未放行，
    // 启动期 fail-closed 拒启，避免进入无 `PlanModeGate` 约束的伪只读状态。
    if args.plan_mode
        && !zhuye_plugin::bundled_plugin_enabled_with_profile(
            "plan-mode",
            effective_profile,
            &plugin_enabled_ids,
            &plugin_disabled_ids,
        )
    {
        anyhow::bail!(
            "--plan-mode 要求启用 'plan-mode' 插件，但当前配置（disabled_plugins 或 pure profile）已将其禁用"
        );
    }
    let hook_engine = build_hook_engine(
        &zhuye_cfg.hooks,
        effective_profile,
        &plugin_enabled_ids,
        &plugin_disabled_ids,
    );

    // 2. 内置工具注册与 PromptGuard。
    let BuiltToolRegistry {
        tools,
        prompt_guard,
        guard_stats,
        gates,
    } = build_tool_registry(
        &zhuye_cfg,
        effective_profile,
        &plugin_enabled_ids,
        &plugin_disabled_ids,
    );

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
    let task_manager = Arc::new(
        zhuye_task::TaskManager::new(task_store, team_store).with_hook_engine(hook_engine.clone()),
    );
    zhuye_task::register_task_tools(&tools, task_manager.clone());

    // 4. Permissions 链（接入 [permissions] PolicyEngine，与 zhuye_session::apply_permission_layers 同口径）。
    let (persistent_permissions, permission_resolver) = {
        let cfg_store: Arc<dyn zhuye_permissions::PermissionStore> =
            Arc::new(zhuye_permissions::InMemoryPermissionStore::new());
        if let Some(sec) = &zhuye_cfg.permissions {
            for rule in &sec.expanded_rules() {
                if let Err(e) = cfg_store.add(rule.clone()).await {
                    tracing::warn!(error = %e, "permission rule from config.toml 落库失败,跳过");
                }
            }
        }
        let policy_cfg = zhuye_cfg
            .permissions
            .as_ref()
            .map_or_else(zhuye_permissions::PolicyConfig::default, |p| {
                p.policy_config()
            });
        let project_path = workspace.join(".zhuye").join("permissions.toml");
        let project_store: Arc<dyn zhuye_permissions::PermissionStore> = Arc::new(
            zhuye_permissions::FilePermissionStore::with_path(project_path.clone()),
        );
        if let Ok(rules) = project_store.list().await
            && !rules.is_empty()
        {
            tracing::info!(
                rules = rules.len(),
                path = %project_path.display(),
                "loaded project permissions from .zhuye/permissions.toml"
            );
        }
        match FilePermissionStore::with_default_home() {
            Ok(file_store) => {
                let file_store: Arc<dyn zhuye_permissions::PermissionStore> = Arc::new(file_store);
                let chained: Arc<dyn zhuye_permissions::PermissionStore> =
                    Arc::new(zhuye_permissions::ChainedPermissionStore::new(vec![
                        cfg_store,
                        project_store,
                        Arc::clone(&file_store),
                    ]));
                let engine = zhuye_permissions::PolicyEngine::new(policy_cfg);
                let resolver: Arc<dyn zhuye_permissions::PermissionResolver> =
                    Arc::new(StorePermissionResolver::with_engine(chained, engine));
                (Some(file_store), Some(resolver))
            }
            Err(e) => {
                tracing::warn!(error = %e, "FilePermissionStore 未挂载,/permissions 引导");
                let chained: Arc<dyn zhuye_permissions::PermissionStore> =
                    Arc::new(zhuye_permissions::ChainedPermissionStore::new(vec![
                        cfg_store,
                        project_store,
                    ]));
                let engine = zhuye_permissions::PolicyEngine::new(policy_cfg);
                let resolver: Arc<dyn zhuye_permissions::PermissionResolver> =
                    Arc::new(StorePermissionResolver::with_engine(chained, engine));
                (None, Some(resolver))
            }
        }
    };

    // 5. Session recorder + M4 + M5。
    let resume_target = resolve_resume_target(args)?;
    let (prior_messages, prompt_snapshot, unsettled_inputs, unsettled_tools) = match resume_target {
        Some(tid) => {
            let records =
                crate::resume::replay_all(&zhuye_rollout::path::default_base(), &tid).await?;
            let msgs = zhuye_core::resume::records_to_preload(&records);
            let prompt_snapshot = zhuye_core::resume::last_prompt_snapshot(&records);
            let unsettled_inputs = zhuye_core::resume::unsettled_input_turns(&records);
            let unsettled_tools = zhuye_core::resume::unsettled_tool_executions(&records);
            tracing::info!(
                thread_id = %tid,
                messages = msgs.len(),
                unsettled_inputs = unsettled_inputs.len(),
                unsettled_tools = unsettled_tools.len(),
                "resuming session(--resume/-c/-r)"
            );
            (msgs, prompt_snapshot, unsettled_inputs, unsettled_tools)
        }
        None => (Vec::new(), None, Vec::new(), Vec::new()),
    };
    let session_id = resume_target.unwrap_or_else(zhuye_protocol::ThreadId::new);
    let rollout_base = zhuye_rollout::path::default_base();

    let telemetry = zhuye_session::build_telemetry_sink(&zhuye_cfg, None);
    let audit_dir = zhuye_config::data_path_or_relative(&[]);
    let audit_log = zhuye_session::try_open_session_audit_log(Some(&audit_dir)).map_err(|e| {
        anyhow::anyhow!(
            "无法打开持久化审计日志目录 {}（fail-closed，拒绝启动会话）: {e}",
            audit_dir.display()
        )
    })?;
    let compact_prefix_slot: zhuye_core::config::CompactPrefixSlot =
        Arc::new(parking_lot::RwLock::new(None));
    let m4_out = zhuye_session::bootstrap_m4(zhuye_session::M4BootstrapOptions {
        workspace: &workspace,
        agent_name: &agent_name,
        model: &model,
        registry: &registry,
        thread_id: session_id,
        cfg: &zhuye_cfg,
        extra_prompt_dirs: &[],
        extra_skill_dirs: &[],
        // 委托 bootstrap_m4 按 [rollout] 段装配 recorder（默认 Hybrid 无损 SQLite+BlobStore + JSONL 镜像）。
        rollout_base: Some(&rollout_base),
        rollout_enabled: true,
        toml_trigger_tokens: zhuye_cfg.compact.trigger_tokens,
        telemetry: telemetry.clone(),
        compact_prefix_slot: Some(compact_prefix_slot.clone()),
        tools: Some(&tools),
    });
    let recorder: Arc<dyn zhuye_protocol::RolloutRecorder> =
        m4_out.deps.recorder.clone().unwrap_or_else(|| {
            Arc::new(zhuye_rollout::JsonlRolloutWriter::new(
                rollout_base,
                session_id,
            ))
        });
    register_tui_m4_tools(&tools, &m4_out, &agent_name, session_id);
    let skills_catalog = m4_out.deps.skills.clone();
    let memory_store = m4_out.deps.memory.clone();
    let m4 = m4_out.deps;
    let skills_for_plugins = m4.skills.clone();

    let cancel = tokio_util::sync::CancellationToken::new();

    let factory = build_m5(
        &workspace,
        &agent_name,
        &model,
        &registry,
        session_id,
        recorder.clone(),
        &m4,
        &zhuye_cfg,
        &tools,
    );
    factory.set_telemetry(telemetry.clone());
    let subagent_runtime = Arc::new(zhuye_core::SubagentRuntimeRegistry::new());
    factory.set_runtime_registry(subagent_runtime.clone());
    factory.set_cancel(cancel.clone());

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
    zhuye_session::apply_coordinator_from_config(
        &zhuye_cfg,
        &workspace,
        Some(&m4),
        &factory,
        &tools,
    );

    // 回合级装配:token 预算 / 最大迭代 / 配额跟踪 / 工具级 env / sandbox。
    let token_budget = zhuye_core::config::token_budget_from_env(
        zhuye_cfg
            .token_budget
            .as_ref()
            .and_then(|s| s.session_total_tokens),
    );
    let max_iterations =
        zhuye_core::config::max_iterations_from_env(zhuye_cfg.active.max_iterations);
    let quota_tracker = zhuye_cfg.build_quota_tracker();
    if let Some(t) = &quota_tracker {
        t.load_state();
    }
    let smart_switch = quota_tracker.as_ref().and_then(|t| {
        zhuye_plugin::bundled_plugin_enabled_with_profile(
            "smart-switch",
            effective_profile,
            &plugin_enabled_ids,
            &plugin_disabled_ids,
        )
        .then(|| {
            Arc::new(zhuye_llm::SmartSwitchController::new(
                registry.clone(),
                t.clone(),
            ))
        })
    });
    // `[web_search]`（多后端故障切换 / Tavily / SearXNG / proxy / secret:// 引用）由
    // `zhuye_session::apply_zhuye_config` 统一解析并写入 `tool_env`，不再用局部字段覆写。
    let (sandbox_default, sandbox_writable, sandbox_network, sandbox_protect_git) =
        resolve_sandbox_baseline(&zhuye_cfg.sandbox);
    if sandbox_default.is_some() || sandbox_protect_git.is_some() {
        tracing::info!(
            enabled = sandbox_default.unwrap_or(false),
            writable_dirs = sandbox_writable.len(),
            allow_network = sandbox_network.unwrap_or(false),
            protect_git = ?sandbox_protect_git,
            "[sandbox] resolved → AgentConfig.sandbox_default (env 优先)"
        );
    }

    // 6. AgentConfig + AgentThread。
    let initial_mode = resolve_initial_permission_mode(args);
    let cfg = {
        let mut c = zhuye_session::apply_zhuye_config(
            AgentConfig::new(model.clone(), workspace.clone()),
            &zhuye_cfg,
            zhuye_session::AgentConfigOptions {
                initial_permission_mode: Some(initial_mode),
                approvals: Some(true),
                cancel: Some(cancel.clone()),
                session_id: Some(session_id),
                telemetry: telemetry.clone(),
                audit_log: Some(audit_log),
                quota_tracker: quota_tracker.clone(),
                token_budget,
                max_iterations: Some(max_iterations),
                compact_prefix_slot: Some(compact_prefix_slot),
                policy: Some(Arc::new(zhuye_cfg.routing_policy_with(&model))),
                tool_defer_enabled: gates.tool_defer,
                prompt_guard: prompt_guard.clone(),
                guard_stats: guard_stats.clone(),
                subagent_runtime: Some(subagent_runtime),
                approval_context: Some(factory.approval_context()),
                m4: Some(m4),
                ..Default::default()
            },
        )
        .with_sandbox_default(sandbox_default)
        .with_sandbox_writable(sandbox_writable.clone())
        .with_sandbox_network(sandbox_network)
        .with_sandbox_protect_git(sandbox_protect_git);
        if !prior_messages.is_empty() {
            c = c.with_preload_messages(prior_messages.clone());
        }
        restore_prompt_snapshot_if_matching(&mut c, &model, prompt_snapshot.as_ref());
        *c.recovered_tool_executions.lock() = unsettled_tools;
        if let Some(resolver) = permission_resolver {
            c = c.with_permission_resolver(resolver);
        }
        c.yolo_classifier = Some(Arc::new(
            zhuye_permissions::RiskAwareYoloClassifier::default(),
        ));
        let side_channel_driver = zhuye_core::side_channel::SideChannelDriver::new_with_context(
            zhuye_core::side_channel::SideChannelRegistry::new(),
            c.workspace.clone(),
            c.model.clone(),
            build_side_channel_factory(
                registry.clone(),
                tools.clone(),
                zhuye_cfg.clone(),
                telemetry.clone(),
                SideChannelSecurity {
                    permission_resolver: c.permission_resolver.clone(),
                    yolo_classifier: c.yolo_classifier.clone(),
                    async_yolo_classifier: c.async_yolo_classifier.clone(),
                    yolo_threshold: c.yolo_threshold,
                    parent_mode: c.permission_mode.clone(),
                    approvals: c.approvals,
                    sandbox_default,
                    sandbox_writable: sandbox_writable.clone(),
                    sandbox_network,
                    sandbox_protect_git: c.sandbox_protect_git,
                    prompt_guard: c.prompt_guard.clone(),
                    guard_stats: c.guard_stats.clone(),
                    audit_log: c.audit_log.clone(),
                    provenance_tracker: Some(c.provenance_tracker.clone()),
                    provenance_mode: c.provenance_mode,
                    git_protection: c.git_protection.clone(),
                    spend_ledger: Some(c.spend_ledger.clone()),
                    max_cost_usd: Some(c.max_cost_usd.clone()),
                },
            ),
        );
        c = c.with_side_channel_driver(side_channel_driver);
        c
    };
    factory.set_parent_config(cfg.clone());
    let thread = Arc::new(AgentThread::new(
        cfg,
        registry.clone(),
        tools.clone(),
        Some(sanitizer),
        Some(hook_engine.clone()),
    ));

    zhuye_session::maybe_spawn_activity_logger(&thread, &zhuye_cfg);

    spawn_cron_driver(&tools, &thread, session_id);
    spawn_autopilot_driver(&thread, cancel.clone());

    // 7. 内置 hooks（Plan / ReadBeforeEdit / 上下文注入委托 zhuye_session 共享装配；
    // 跨会话召回受门控插件 `notes-recall` 管控）。
    zhuye_session::register_plan_and_edit_hooks(&thread, &zhuye_cfg);
    zhuye_session::register_context_injection_hooks(
        &thread,
        &zhuye_cfg,
        &workspace,
        session_id,
        &plugin_enabled_ids,
        &plugin_disabled_ids,
    );

    // 8. CLI 启动模式日志。
    if args.plan_mode {
        tracing::info!("tui started with --plan-mode");
    } else if args.full_auto {
        tracing::info!("tui started with --full-auto (Bubble mode)");
    }

    // 9. MCP / LSP bootstrap（始终构造挂载 `with_runtime_sync` 的 MCP 管理器供工具、插件与热重载共用）。
    let (lifecycle_tx, lifecycle_rx) = tokio::sync::mpsc::channel::<zhuye_protocol::Event>(64);
    let mcp_cache_cfg = thread.config().clone();
    let mcp_manager = bootstrap_mcp(
        &zhuye_cfg,
        lifecycle_tx.clone(),
        tools.clone(),
        factory.approval_context().mcp_elicitations.clone(),
        Some(factory.approval_context().pending.clone()),
        Some(Arc::new(move || {
            let _ = mcp_cache_cfg.bump_cache_generation();
        })),
    )
    .await;
    let lsp_disabled = zhuye_cfg.plugins.is_disabled("lsp")
        || (effective_profile == zhuye_protocol::PluginProfile::Pure
            && !plugin_enabled_ids
                .iter()
                .any(|e| e.split('@').next() == Some("lsp")));
    let lsp_manager = bootstrap_lsp(
        &zhuye_cfg,
        lifecycle_tx.clone(),
        tools.clone(),
        lsp_disabled,
    )
    .await;

    tools.register(Arc::new(zhuye_mcp::ListMcpResourcesTool::new(
        mcp_manager.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::ReadMcpResourceTool::new(
        mcp_manager.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::ListMcpPromptsTool::new(
        mcp_manager.clone(),
    )));
    tools.register(Arc::new(zhuye_mcp::GetMcpPromptTool::new(
        mcp_manager.clone(),
    )));

    // 9.5 Plugin v2 挂载(默认内建插件套件经 `zhuye_session` 单一事实源装配):
    // 含抽离出的 `plan-mode` / `goal-mode` / `smart-prompt` 与既有默认内置插件,
    // 并通过 `thread_runtime_plugin_extras_with_selection` 接通宿主桥接、SPI 写入槽与预设选择。
    let initial_prompt_selection = args.prompt_profile.as_deref().map(parse_prompt_selection);
    let (prompt_sections_sink, traffic_transforms_sink) =
        zhuye_session::thread_plugin_sinks(&thread);
    let plugin_extras = zhuye_session::thread_runtime_plugin_extras_with_selection(
        &thread,
        &zhuye_cfg,
        initial_prompt_selection.clone(),
    );
    let runtime_plugins =
        zhuye_session::default_runtime_plugins(zhuye_session::DefaultRuntimePluginContext {
            cfg: &zhuye_cfg,
            model: Some(&model),
            quota_tracker,
            enabled_plugins: &plugin_enabled_ids,
            background_watch_policy: Some(thread.background_watch_policy()),
            side_channel_driver: thread.config().side_channel_driver.clone().map(Arc::new),
            spill_registry: Some(thread.spill_registry()),
            nested_executor: Some(thread.nested_tool_executor()),
            memory_editor: None,
            initial_prompt_selection,
        });
    let plugin_runtime = zhuye_plugin::runtime::try_bootstrap_plugins_v2(
        tools.clone(),
        thread.hook_engine(),
        mcp_manager.clone(),
        skills_for_plugins,
        factory.clone(),
        zhuye_plugin::runtime::PluginBootstrapOptions {
            workspace: workspace.clone(),
            session_id,
            model_registry: registry.clone(),
            enabled_plugins: plugin_enabled_ids.clone(),
            disabled_plugins: plugin_disabled_ids.clone(),
            plugin_configs: zhuye_cfg.plugins.config.clone(),
            event_tx: Some(lifecycle_tx.clone()),
            runtime_plugins,
            prompt_sections_sink: Some(prompt_sections_sink),
            traffic_transforms_sink: Some(traffic_transforms_sink),
            extra: plugin_extras,
        },
    )
    .await
    .map_err(|e| anyhow::anyhow!("插件运行时启动失败（fail-closed）: {e}"))?;
    let user_cmds = zhuye_session::wire_plugin_runtime_session(&thread, &plugin_runtime).await;
    if user_cmds > 0 {
        tracing::info!(count = user_cmds, "user slash commands mounted");
    }

    wire_goal_queue_plugin(
        effective_profile,
        &plugin_enabled_ids,
        &plugin_disabled_ids,
        &tools,
        &thread,
        session_id,
    );
    spawn_memory_consolidation_task(&workspace, &agent_name, cancel.clone());
    apply_prompt_profile(&thread, args.prompt_profile.as_deref()).await?;

    let handles = TuiRuntimeHandles {
        lifecycle_rx,
        cancel,
        persistent_permissions,
        registry,
        config: zhuye_cfg,
        watcher_seed_config,
        plugin_overrides,
        prior_messages,
        plugin_runtime,
        lsp_manager,
        smart_switch,
        mcp_manager: Some(mcp_manager),
        factory,
        tools,
        hook_engine,
        lifecycle_tx,
        unsettled_inputs: unsettled_inputs.len(),
        agent_name,
        skills_catalog,
        memory_store,
        initial_images,
    };
    Ok((thread, handles))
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
            zhuye_rollout::resolve_session_index_any(&base, args.continue_last, args.resume_by)?;
        return Ok(Some(tid));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_initial_permission_mode_respects_flags() {
        assert_eq!(
            resolve_initial_permission_mode(&TuiArgs::default()),
            zhuye_protocol::PermissionMode::Auto
        );
        assert_eq!(
            resolve_initial_permission_mode(&TuiArgs {
                plan_mode: true,
                ..Default::default()
            }),
            zhuye_protocol::PermissionMode::Plan
        );
        assert_eq!(
            resolve_initial_permission_mode(&TuiArgs {
                full_auto: true,
                ..Default::default()
            }),
            zhuye_protocol::PermissionMode::Bubble
        );
    }

    #[test]
    fn resolve_workspace_detects_root_only_when_auto_root_enabled() {
        let dir = tempfile::tempdir().unwrap();
        let sub = dir.path().join("nested").join("dir");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();

        assert_eq!(
            resolve_workspace(&TuiArgs::default(), sub.clone()),
            sub,
            "关闭 --auto-root 时应保留原始 cwd"
        );
        assert_eq!(
            resolve_workspace(
                &TuiArgs {
                    auto_root: true,
                    ..Default::default()
                },
                sub
            ),
            dir.path(),
            "启用 --auto-root 时应向上发现 git 根"
        );
    }

    #[test]
    fn build_tool_env_extracts_web_search_key_when_non_empty() {
        let mut cfg = zhuye_config::ZhuyeConfig::default();
        assert!(build_tool_env(&cfg).is_empty());

        cfg.web_search = Some(zhuye_config::schema::WebSearchSection {
            api_key: Some(String::new()),
            ..Default::default()
        });
        assert!(build_tool_env(&cfg).is_empty());

        cfg.web_search = Some(zhuye_config::schema::WebSearchSection {
            api_key: Some("brave-secret".into()),
            ..Default::default()
        });
        assert_eq!(
            build_tool_env(&cfg)
                .get("BRAVE_API_KEY")
                .map(String::as_str),
            Some("brave-secret")
        );
    }

    #[test]
    fn resolve_sandbox_baseline_reflects_configured_fields() {
        let mut sec = zhuye_config::SandboxSection::default();
        assert_eq!(
            resolve_sandbox_baseline(&sec),
            (None, Vec::new(), None, None)
        );

        sec.writable_dirs = vec![PathBuf::from("/tmp/w")];
        sec.allow_network = true;
        let (enabled, dirs, net, protect) = resolve_sandbox_baseline(&sec);
        assert!(enabled.is_some());
        assert_eq!(dirs, vec![PathBuf::from("/tmp/w")]);
        assert_eq!(net, Some(true));
        assert_eq!(protect, None);

        // 只表态 protect_git 也必须解析 os 沙箱开关，否则
        // with_sandbox_default(None) 会盖掉 apply_zhuye_config 刚打开的开关。
        let only_git = zhuye_config::SandboxSection {
            protect_git: Some(true),
            ..zhuye_config::SandboxSection::default()
        };
        let (enabled, dirs, net, protect) = resolve_sandbox_baseline(&only_git);
        assert!(enabled.is_some(), "仅 protect_git 也应解析 os 沙箱开关");
        assert!(dirs.is_empty());
        assert_eq!(net, None);
        assert_eq!(protect, Some(true));

        sec.protect_git = Some(false);
        let (_, _, _, protect) = resolve_sandbox_baseline(&sec);
        assert_eq!(protect, Some(false));
    }

    /// v0.1.20 回归(v0.1.21 注释随引擎机制更新):`turn-meter` 必须留在 TUI
    /// 侧禁用清单里。
    ///
    /// 该插件的 DynamicReminder 段自指针 62ddd352 起改为请求级尾部注入(不写
    /// 历史 / rollout),但仍占据请求尾部 user 槽位 —— 每轮迭代的最后一条
    /// user message 依然是提醒段而非用户输入(真实 provider 的语义污染;
    /// mock 网关已按上游契约跳过 `<system-reminder>`,H10 锚点)。
    #[test]
    fn turn_meter_is_disabled_for_tui() {
        let ids = tui_disabled_plugins(Vec::new(), &[]);
        assert!(
            ids.iter().any(|id| id == "turn-meter"),
            "turn-meter 应默认禁用,实际:{ids:?}"
        );

        // 用户已显式禁用别的插件时,清单应保留用户项并追加 turn-meter。
        let ids = tui_disabled_plugins(vec!["web-search".to_string()], &[]);
        assert!(ids.iter().any(|id| id == "web-search"), "用户禁用项应保留");
        assert!(
            ids.iter().any(|id| id == "turn-meter"),
            "turn-meter 应被追加"
        );

        // 重复禁用不应产生重复项。
        let ids = tui_disabled_plugins(vec!["turn-meter".to_string()], &[]);
        assert_eq!(
            ids.iter().filter(|id| *id == "turn-meter").count(),
            1,
            "turn-meter 不应重复:{ids:?}"
        );

        // 用户显式启用时不再追加禁用项(禁用清单优先级高于启用清单)。
        let ids = tui_disabled_plugins(Vec::new(), &["turn-meter".to_string()]);
        assert!(
            !ids.iter().any(|id| id == "turn-meter"),
            "用户显式启用 turn-meter 时不应追加禁用项,实际:{ids:?}"
        );
        // 带 `@scope` 后缀的启用项同样算显式启用。
        let ids = tui_disabled_plugins(Vec::new(), &["turn-meter@session".to_string()]);
        assert!(
            !ids.iter().any(|id| id == "turn-meter"),
            "带 scope 的显式启用同样应生效,实际:{ids:?}"
        );
    }

    #[test]
    fn build_hook_engine_applies_verify_hooks_plugin_gate() {
        let hooks = zhuye_config::HooksSection::default();
        let profile = zhuye_protocol::PluginProfile::Standard;
        let base_engine = build_hook_engine(&hooks, profile, &[], &[]);
        let enabled_engine = build_hook_engine(&hooks, profile, &["verify-hooks".to_string()], &[]);
        assert!(
            enabled_engine.hook_names().len() >= base_engine.hook_names().len(),
            "启用 verify-hooks 后应注入内置验证 hooks"
        );
    }

    #[test]
    fn build_tool_registry_and_prompt_snapshot_helper_work() {
        let cfg = zhuye_config::ZhuyeConfig::default();
        let BuiltToolRegistry { tools, gates, .. } = build_tool_registry(
            &cfg,
            zhuye_protocol::PluginProfile::Standard,
            &[],
            &["web-search".to_string()],
        );
        assert!(!gates.web_search);
        // plan-mode 已抽离为内置插件，纯内核工具表不应直接注册 PlanWrite 三件套。
        assert!(tools.get("PlanWrite").is_none());
        assert!(tools.get("EnterPlanMode").is_none());
        assert!(tools.get("ExitPlanMode").is_none());

        let mut agent_cfg = AgentConfig::new("mock/mock-1", PathBuf::from("."));
        let snap_val = serde_json::json!({ "role": "system" });
        restore_prompt_snapshot_if_matching(
            &mut agent_cfg,
            "mock/mock-1",
            Some(&("other/model".into(), snap_val.clone())),
        );
        assert!(agent_cfg.prompt_snapshot.read().is_none());

        restore_prompt_snapshot_if_matching(
            &mut agent_cfg,
            "mock/mock-1",
            Some(&("mock/mock-1".into(), snap_val.clone())),
        );
        assert_eq!(
            agent_cfg
                .prompt_snapshot
                .read()
                .as_ref()
                .map(|s| &s.system_json),
            Some(&snap_val)
        );
    }

    #[tokio::test]
    async fn assemble_runtime_integrates_planwrite_trio_gates_shared_approval_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "mock".into(),
                endpoint: "mock".into(),
                model: Some("mock-1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        cfg.active.group = Some("mock".into());
        cfg.plugins.disabled_plugins = vec!["web-search".into()];
        // 单测不隔离 HOME，显式用 Jsonl（惰性落盘）避免创建真实 ~/.zhuye/sessions/rollout.db。
        cfg.rollout = Some(zhuye_config::RolloutSection {
            backend: zhuye_config::RolloutBackendKind::Jsonl,
            blob_threshold_bytes: None,
        });
        let args = TuiArgs {
            plan_mode: true,
            ephemeral_tasks: true,
            ephemeral_teams: true,
            ..Default::default()
        };

        let (thread, handles) = assemble_runtime(&args, cfg, dir.path().to_path_buf())
            .await
            .expect("assemble_runtime 非 PTY 集成装配应成功");

        // 1. PlanWrite 三件套必存在 + 门控禁用工具未注册。
        assert!(handles.tools.get("EnterPlanMode").is_some());
        assert!(handles.tools.get("ExitPlanMode").is_some());
        assert!(handles.tools.get("PlanWrite").is_some());
        assert!(
            handles.tools.get("WebSearch").is_none(),
            "禁用 web-search 插件后不应注册 WebSearch"
        );

        // 2. 父子共享同一个 ApprovalContext 实例 + 初始 Plan 模式生效。
        assert!(Arc::ptr_eq(
            &thread.config().approval_context.session_allow,
            &handles.factory.approval_context().session_allow,
        ));
        assert_eq!(
            thread.config().permission_mode(),
            zhuye_protocol::PermissionMode::Plan
        );

        // 3. side-channel driver 已装配，且 cancel 令牌向 AgentConfig 级联。
        assert!(thread.config().side_channel_driver.is_some());
        let child_token = thread.config().cancel.child_token();
        assert!(!child_token.is_cancelled());
        handles.cancel.cancel();
        assert!(
            child_token.is_cancelled(),
            "handles.cancel 须级联取消子令牌"
        );
    }

    #[test]
    fn resolve_initial_images_and_prompt_selection_validate_inputs() {
        assert_eq!(
            parse_prompt_selection("default"),
            zhuye_protocol::PromptSelection::Default
        );
        assert_eq!(
            parse_prompt_selection("auto"),
            zhuye_protocol::PromptSelection::Auto
        );
        assert_eq!(
            parse_prompt_selection("coding"),
            zhuye_protocol::PromptSelection::Manual {
                profile: "coding".into()
            }
        );

        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("sample.png");
        std::fs::write(&img, b"\x89PNG\r\n\x1a\n").unwrap();
        let txt = dir.path().join("note.txt");
        std::fs::write(&txt, b"hello").unwrap();

        let ok = resolve_initial_images(&[img.display().to_string()]).expect("合法 png 应通过");
        assert_eq!(ok, vec![img]);
        assert!(resolve_initial_images(&[txt.display().to_string()]).is_err());
        assert!(resolve_initial_images(&["/nonexistent/missing.png".into()]).is_err());
    }

    #[tokio::test]
    async fn assemble_runtime_respects_agent_and_prompt_profile() {
        let dir = tempfile::tempdir().unwrap();
        let mut cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "mock".into(),
                endpoint: "mock".into(),
                model: Some("mock-1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        cfg.active.group = Some("mock".into());
        cfg.rollout = Some(zhuye_config::RolloutSection {
            backend: zhuye_config::RolloutBackendKind::Jsonl,
            blob_threshold_bytes: None,
        });
        let args = TuiArgs {
            agent: Some("reviewer".into()),
            prompt_profile: Some("auto".into()),
            ephemeral_tasks: true,
            ephemeral_teams: true,
            ..Default::default()
        };

        let (thread, handles) = assemble_runtime(&args, cfg, dir.path().to_path_buf())
            .await
            .expect("--agent + --prompt-profile 应成功装配");
        assert_eq!(handles.agent_name, "reviewer");
        let snap_any = thread
            .plugin_snapshot_provider("smart-prompt")
            .and_then(|p| p.snapshot_any())
            .expect("smart-prompt 应挂载 ActivePromptPolicySnapshot");
        let snap = snap_any
            .downcast_ref::<zhuye_plugin::native::ActivePromptPolicySnapshot>()
            .expect("快照类型应为 ActivePromptPolicySnapshot");
        assert_eq!(snap.selection, zhuye_protocol::PromptSelection::Auto);
    }

    fn mock_test_config() -> zhuye_config::ZhuyeConfig {
        let mut cfg = zhuye_config::ZhuyeConfig {
            model_group: vec![zhuye_config::ModelGroupSection {
                id: "mock".into(),
                endpoint: "mock".into(),
                model: Some("mock-1".into()),
                ..Default::default()
            }],
            ..Default::default()
        };
        cfg.active.group = Some("mock".into());
        // 单测不隔离 HOME，显式用 Jsonl（惰性落盘）避免污染真实 ~/.zhuye/sessions/rollout.db。
        cfg.rollout = Some(zhuye_config::RolloutSection {
            backend: zhuye_config::RolloutBackendKind::Jsonl,
            blob_threshold_bytes: None,
        });
        cfg
    }

    #[tokio::test]
    async fn assemble_runtime_respects_plugin_profile_and_plan_mode_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        // 1. `--plan-mode` 与 `--disable-plugin plan-mode` 冲突，必须 fail-closed。
        let args_disabled = TuiArgs {
            plan_mode: true,
            disable_plugins: vec!["plan-mode".into()],
            ephemeral_tasks: true,
            ephemeral_teams: true,
            ..Default::default()
        };
        assert!(
            assemble_runtime(&args_disabled, mock_test_config(), dir.path().to_path_buf())
                .await
                .is_err(),
            "禁用 plan-mode 时启用 --plan-mode 必须失败"
        );

        // 2. `--plan-mode` 与 `--plugin-profile pure`（未放行 plan-mode）冲突，必须 fail-closed。
        let args_pure_plan = TuiArgs {
            plan_mode: true,
            plugin_profile: Some(crate::TuiPluginProfile::Pure),
            ephemeral_tasks: true,
            ephemeral_teams: true,
            ..Default::default()
        };
        assert!(
            assemble_runtime(
                &args_pure_plan,
                mock_test_config(),
                dir.path().to_path_buf()
            )
            .await
            .is_err(),
            "pure 预设关闭 plan-mode 时启用 --plan-mode 必须失败"
        );

        // 3. Pure 预设下仅显式放行 goal-mode：goal 注册而 plan-mode 不注册。
        let args_pure_whitelist = TuiArgs {
            plugin_profile: Some(crate::TuiPluginProfile::Pure),
            plugins: Some(vec!["goal-mode".into()]),
            ephemeral_tasks: true,
            ephemeral_teams: true,
            ..Default::default()
        };
        let (thread, handles) = assemble_runtime(
            &args_pure_whitelist,
            mock_test_config(),
            dir.path().to_path_buf(),
        )
        .await
        .expect("pure + goal-mode 白名单应成功装配");
        let caps = thread.plugin_capabilities();
        assert_eq!(caps.profile, "pure");
        assert!(handles.tools.get("goal").is_some());
        assert!(handles.tools.get("EnterPlanMode").is_none());
        assert!(thread.plugin_snapshot_provider("smart-prompt").is_none());
        assert!(
            handles.mcp_manager.is_some(),
            "空 [mcp_servers] 启动也应持有带 runtime_sync 的 mcp_manager"
        );
        assert!(
            thread.commands_rescanner_handle().read().is_some(),
            "wire_plugin_runtime_session 必须注入 CommandsRescanner"
        );
        assert!(
            !thread.turn_lifecycle_hooks_handle().read().is_empty(),
            "wire_plugin_runtime_session 必须注入回合生命周期守卫"
        );
    }

    #[test]
    fn build_tool_registry_forwards_ask_user_question_max_options() {
        let mut cfg = zhuye_config::ZhuyeConfig::default();
        cfg.ask_user_question = Some(zhuye_config::schema::AskUserQuestionSection {
            max_questions: Some(3),
            max_options: Some(2),
            ..Default::default()
        });
        let built = build_tool_registry(&cfg, zhuye_protocol::PluginProfile::Standard, &[], &[]);
        let schema = built
            .tools
            .get("ask_user_question")
            .expect("ask_user_question registered")
            .parameters_schema();
        assert_eq!(schema["properties"]["questions"]["maxItems"], 3);
        assert_eq!(
            schema["properties"]["questions"]["items"]["properties"]["options"]["maxItems"],
            2
        );
    }
}
