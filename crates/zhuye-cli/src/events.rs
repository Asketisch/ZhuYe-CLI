use crate::adapter::UiHistoryItem;
use crate::history_render::statusline::ContextUsage;
use crate::tui_core::clipboard_copy::ClipboardLease;
use crate::tui_core::history_cell::HistoryRenderMode;
use crate::tui_core::public_widgets::composer_input::ComposerInput;
use crate::tui_core::streaming::controller::StreamController;
use crate::views::tasks_pager::TasksPager;
use crate::views::transcript_pager::TranscriptPager;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use tokio::task::JoinSet;

/// 待用户确认的审批请求（对齐 ZhuYe approval overlay 的最小交互）。
///
/// `kind` 保留原始 `ApprovalKind`（Tool/Hook/Plan），让 `handle_key` 在
/// 用户按 y/n/a 时知道该回送 `Op::ToolApproval` 还是 `Op::HookApproval`；
/// `summary` 仅用于展示。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub id: String,
    pub summary: String,
    pub kind: zhuye_protocol::ApprovalKind,
    /// 发起方子代理角色；主线程审批为 `None`。
    pub source_role: Option<String>,
    /// 发起方子代理会话 ID；主线程审批为 `None`。
    pub source_session_id: Option<String>,
}

/// v1.x Plan mode：agent 产出 plan markdown 后请求用户审批。
///
/// 由 `EventMsg::PlanReady` 填入 `UiState.plan_approval`，在 composer 上方
/// 显示内联审批提示条。用户按 `1/2/3/Esc` 后，调用方据此发
/// `Op::PlanApproval { id, choice }`。plan 正文在 scrollback 中完整展示，
/// 因此这里不需要保存滚动状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanApprovalState {
    /// 与 `PlanReadyEvent.plan_id` 配对；`Op::PlanApproval.id` 必须回填这个值。
    pub plan_id: String,
    /// 规划任务摘要（来自最早一条 `PlanRequest.task` 或 plan markdown 首行）。
    pub task: String,
    /// 完整 plan markdown（供 history 兜底与 transcript overlay 取用）。
    pub markdown: String,
    /// plan markdown 落盘路径（`<workspace>/.zhuye/plan/<plan_id>.md`）。
    /// 让 plan 成为可引用的持久产物；core 写盘失败时为 `None`。
    pub path: Option<std::path::PathBuf>,
}

impl PlanApprovalState {
    /// 构造一个新的 plan approval 状态。
    pub fn new(
        plan_id: String,
        task: String,
        markdown: String,
        path: Option<std::path::PathBuf>,
    ) -> Self {
        Self {
            plan_id,
            task,
            markdown,
            path,
        }
    }
}

/// v1.x Plan mode：进入 plan 模式的确认弹窗状态。
///
/// 由 `EventMsg::PlanRequest` 填入 `UiState.plan_enter_request`，打开一个
/// 轻量确认条（「要为 <task> 进入 plan 模式吗？1=进入 3/Esc=取消」）。
/// 用户按 `1` → 发 `Op::PlanApproval { id, AutoMode }` 切到 Plan 模式；
/// 按 `3`/`Esc` → 发 `Revise` 取消（留在当前模式）。core 的
/// `spawn_plan_enter_waiter` 阻塞在对应的 oneshot 上，必须回送 choice 才解锁。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanEnterRequestState {
    /// 与 `PlanRequestEvent` 携带的 `plan_id` 配对（core 生成、等待回送）。
    pub plan_id: String,
    /// 用户要规划的任务文本（`/plan <task>` 或 LLM EnterPlanModeTool 的参数）。
    pub task: String,
}

/// v1.x:结构化问题面板状态(`ask_user_question` 工具触发)。
///
/// 由 `EventMsg::AskUserQuestion` 填入 `UiState.pending_question`,在
/// composer 上方渲染问题面板;用户逐题作答后回送
/// `Op::AskUserQuestionResponse { id, answers }`(agent 阻塞等待,必须回送)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPromptState {
    /// 与 `AskUserQuestionEvent.request_id` 配对;`Op::AskUserQuestionResponse.id`
    /// 必须回填这个值。
    pub request_id: String,
    /// 问题列表(1-4 题,协议校验过 options 2-4 个)。
    pub questions: Vec<zhuye_protocol::Question>,
    /// 当前作答的题号(逐题作答,Enter 前进)。
    pub current: usize,
    /// 每题已勾选的 option 下标(与 questions 等长;单选至多 1 个,多选任意)。
    pub selections: Vec<Vec<usize>>,
    /// 当前题的高亮 option 下标(↑/↓ 移动)。
    pub highlight: usize,
}

impl QuestionPromptState {
    /// 构造一个新问题面板状态(全部题未作答、高亮第 0 项)。
    pub fn new(request_id: String, questions: Vec<zhuye_protocol::Question>) -> Self {
        let n = questions.len();
        Self {
            request_id,
            questions,
            current: 0,
            selections: vec![Vec::new(); n],
            highlight: 0,
        }
    }
}

/// v1.x:自由文本询问状态(`ask_user` 工具触发)。
///
/// 由 `EventMsg::AskUserInput` 填入 `UiState.pending_ask_user`:composer
/// 的下一条提交被捕获为回答(`Op::AskUserInputResponse { id, text }`);
/// Esc 回送空文本(协议语义 = 用户取消)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskUserPendingState {
    /// 与 `AskUserInputEvent.request_id` 配对。
    pub request_id: String,
    /// agent 的问题文本(渲染在 composer 上方提示条)。
    pub prompt: String,
    /// 敏感输入(回显掩码提示;composer 本身不做掩码,只影响提示文案)。
    pub secret: bool,
}

/// v0.4+ `/loop <secs> <cmd>` 的本地调度状态。
///
/// `/loop` 把一个 slash 命令或自由文本作为「每 N 秒自动提交一次」的循环挂到
/// TUI 主循环上（不向 agent 发额外请求；agent 只看到循环提交的 user input）。
/// 任一时刻最多一个 loop —— 再次 `/loop` 会替换（并通知旧的被替换）。`/loop
/// stop` 或 `/loop 0` 清空它。
///
/// 调度由主循环的每帧 tick 推进：到 `next_fire` 时刻就提交 `command`，并把
/// `next_fire` 推后一个 `interval_secs`。`interval_secs == 0` 的 LoopState 不
/// 会被创建（`/loop stop` 直接 `take()` 掉已有 loop）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopState {
    /// 循环间隔（秒）。>= 1。
    pub interval_secs: u64,
    /// 每次触发要提交的命令/文本（原样作为 user input 提交；可以是 `/status`
    /// 这样的 slash，也可以是普通文本）。
    pub command: String,
    /// 下一次触发的时刻。主循环对比 `Instant::now()` 判定是否到点。
    pub next_fire: Instant,
}

/// v1.x:MCP Elicitation 挂起交互态（服务端表单填写或 URL 授权引导）。
///
/// 由 `EventMsg::McpElicitation` 写入 `PendingInteractions::mcp_elicitation`，
/// 用户按 y/Enter/d/Esc 或逐字段提交后回送 `Op::McpElicitationResponse`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpElicitationPendingState {
    pub request_id: String,
    pub server: String,
    pub message: String,
    pub kind: zhuye_protocol::McpElicitationKind,
    /// `Form` 模式下当前正在填写的字段下标。
    pub current_field: usize,
    /// `Form` 模式下已采集到的 `{field.name: Value}` 映射。
    pub answers: serde_json::Map<String, serde_json::Value>,
}

/// 引擎驱动的六类挂起交互态（层 C）。
///
/// 与本地互斥浮层 [`LocalOverlay`] 正交并存：审批/plan 请求挂起期间，
/// 用户仍可按 `Ctrl+T` 打开只读 transcript 查上下文再做决策。
#[derive(Debug, Clone, Default)]
pub struct PendingInteractions {
    /// 待用户确认的工具 / hook 审批请求（y/n/a/s）。
    pub approval: Option<PendingApproval>,
    /// Plan mode：agent 提交 plan markdown 后等待用户 1/2/3/Esc 审批。
    pub plan_approval: Option<PlanApprovalState>,
    /// Plan mode：进入 plan 模式前的前置确认条（1=进入 / 3/Esc=取消）。
    pub plan_enter_request: Option<PlanEnterRequestState>,
    /// 结构化多题问答面板（`ask_user_question`）。
    pub question: Option<QuestionPromptState>,
    /// 自由文本询问输入捕获状态（`ask_user`）。
    pub ask_user: Option<AskUserPendingState>,
    /// MCP server 发起的交互式表单 / 链接请求（`mcp_elicitation`）。
    pub mcp_elicitation: Option<McpElicitationPendingState>,
}

impl PendingInteractions {
    /// 按协议 `request_id`（plan 类为 `plan_id`）幂等清理匹配的挂起交互态。
    pub fn resolve_by_id(&mut self, request_id: &str) {
        if self.approval.as_ref().is_some_and(|p| p.id == request_id) {
            self.approval = None;
        }
        if self
            .plan_approval
            .as_ref()
            .is_some_and(|p| p.plan_id == request_id)
        {
            self.plan_approval = None;
        }
        if self
            .plan_enter_request
            .as_ref()
            .is_some_and(|p| p.plan_id == request_id)
        {
            self.plan_enter_request = None;
        }
        if self
            .question
            .as_ref()
            .is_some_and(|p| p.request_id == request_id)
        {
            self.question = None;
        }
        if self
            .ask_user
            .as_ref()
            .is_some_and(|p| p.request_id == request_id)
        {
            self.ask_user = None;
        }
        if self
            .mcp_elicitation
            .as_ref()
            .is_some_and(|p| p.request_id == request_id)
        {
            self.mcp_elicitation = None;
        }
    }

    /// 正常回合边界（非后台自动唤醒）：清回合内单步挂起态（approval / question / ask_user），
    /// 保留可能跨回合挂起的 `plan_approval` / `plan_enter_request` 与后台 `mcp_elicitation`。
    pub fn clear_turn_scoped(&mut self) {
        self.approval = None;
        self.question = None;
        self.ask_user = None;
    }

    /// 回合中止（`TurnAborted`）：无条件清全部挂起态。
    ///
    /// 上游 `PlanApprovalGate::cancel` / `cancel_all` 不会补发 `InteractionResolved`，
    /// 若只清三项会导致 `plan_approval` / `plan_enter_request` 永久孤悬。
    pub fn clear_on_turn_aborted(&mut self) {
        self.clear_turn_scoped();
        self.plan_approval = None;
        self.plan_enter_request = None;
        self.mcp_elicitation = None;
    }

    /// 权限模式切换（`PermissionModeChanged`）：同步清理进入 plan 与退出 plan 的待决条。
    pub fn clear_on_mode_change(&mut self) {
        self.plan_enter_request = None;
        self.plan_approval = None;
    }

    /// 是否存在审批类底部/居中拦截条（工具/hook 审批或 plan 审批）。
    pub fn has_blocking_approval_bar(&self) -> bool {
        self.approval.is_some() || self.plan_approval.is_some()
    }
}

/// 严格互斥的本地浮层状态（层 A 备屏分页器 + 层 B 居中选择器/确认框）。
///
/// 同一时刻最多只能打开一个浮层，从类型层消除多槽共存引发的 Z-order 与输入优先级倒挂，
/// 同时以独立变体 `Split` 消除独立布尔字段 `split_view_active`。
#[derive(Debug)]
pub enum LocalOverlay {
    /// Alt-screen：`/transcript`（Ctrl+T）、`/help`、`/plugin`、`/traces`、`/mcp`。
    Transcript(TranscriptPager),
    /// Alt-screen：`/split` 子代理最近输出双栏快照。
    Split(TranscriptPager),
    /// Alt-screen：`/diff` unified diff 视图。
    Diff(TranscriptPager),
    /// Alt-screen：`/tasks` / `/agents` 任务与子代理双栏视图。
    Tasks(TasksPager),
    /// Alt-screen：`/resume` / `/new` / `/fork <name>` / `/rename` 会话双栏视图。
    Sessions {
        pager: TasksPager,
        entries: Vec<SessionEntry>,
    },
    /// 居中：`/prompt` 提示词层选择器。
    PromptPicker {
        selected: usize,
        profiles: Vec<String>,
    },
    /// 居中：`/checkpoint` git 快照列表。
    Checkpoint(crate::picker::checkpoint_overlay::CheckpointOverlayState),
    /// 居中：`/checkpoint` rewind 高危操作二次确认框。
    CheckpointRewindConfirm { sha: String },
    /// 居中：`/fork` / `/rewind` 历史 user prompt 选择器。
    ForkRewind(crate::picker::fork_rewind::ForkRewindState),
    /// 居中：`/copy` 回复历史选择器。
    CopyHistory(crate::picker::copy_history::CopyHistoryState),
    /// 居中：`/skills` 技能中心选择器。
    SkillsHub(crate::picker::skills_hub::SkillsHubState),
    /// 居中：`/image` 图片附件选择器。
    ImagePicker(ImagePickerState),
    /// 居中：`/keymap` 快捷键只读预览选择器。
    KeymapPicker(KeymapPickerState),
    /// 居中：`/statusline` 状态栏开关配置选择器。
    StatuslinePicker(StatuslinePickerState),
    /// 居中：`/theme` 调色板选择器。
    ThemePicker(ThemePickerState),
}

impl LocalOverlay {
    /// 是否需要切换至终端备屏（alt-screen）绘制。
    pub fn is_alt_screen(&self) -> bool {
        matches!(
            self,
            Self::Transcript(_)
                | Self::Split(_)
                | Self::Diff(_)
                | Self::Tasks(_)
                | Self::Sessions { .. }
        )
    }

    /// 是否为居中覆盖式 picker / modal（非全备屏分页器）。
    pub fn is_centered_picker(&self) -> bool {
        !self.is_alt_screen()
    }

    /// 当前是否打开了 checkpoint rewind 确认框。
    pub fn is_rewind_confirm(&self) -> bool {
        matches!(self, Self::CheckpointRewindConfirm { .. })
    }

    /// 取可变的 `TranscriptPager` 引用（Transcript / Split / Diff 共用）。
    pub fn transcript_pager_mut(&mut self) -> Option<&mut TranscriptPager> {
        match self {
            Self::Transcript(p) | Self::Split(p) | Self::Diff(p) => Some(p),
            _ => None,
        }
    }

    /// 取可变的 `TasksPager` 引用（Tasks / Sessions 共用）。
    pub fn tasks_pager_mut(&mut self) -> Option<&mut TasksPager> {
        match self {
            Self::Tasks(p) | Self::Sessions { pager: p, .. } => Some(p),
            _ => None,
        }
    }
}

/// 本地破坏性操作的 `y/n` 二次确认槽（层 D）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalConfirm {
    Clear,
    Archive,
    Delete,
}

/// 稳定版 TUI 事件循环的顶级 UI 状态。
///
/// `composer` 替换了原来的纯 `String` 输入，提供了多行
/// 编辑、光标定位、斜杠命令弹出窗口和底部提示，与
/// 上游 ZhuYe-CLI 体验保持一致。
pub struct UiState {
    pub history: Vec<UiHistoryItem>,
    /// 流式增量原文（与 StreamController 同步，供 live 区高度估算）。
    pub live: String,
    /// reasoning（LLM 思考）流式累积缓冲。
    ///
    /// 每个 `ThinkingDelta` 累积到这里，**不**直接 push history。live 区每帧
    /// 据 `live_thinking` 实时渲染思考过程；在边界（agent 正文 / 工具调用 /
    /// 回合结束）flush 成一条 `UiHistoryItem::Thinking` 落进 scrollback，
    /// 保证整段思考显示为一条消息，而非每个 delta 碎片化成独立 `… ` 行。
    pub live_thinking: String,
    /// ZhuYe 流式控制器：stable 行刷入 scrollback，tail 留在 viewport。
    pub(crate) stream: Option<StreamController>,
    /// 最近一次创建/调整 StreamController 时用的内容宽度（`终端宽度 - 2`）。
    ///
    /// 流式文本在 `display_lines(width)` 折行时必须与控制器渲染宽度一致，否则
    /// 行长错位。主循环在 `term_size` 变化时更新它，并 `set_width` 同步控制器。
    pub(crate) last_stream_width: u16,
    /// `state.live` 中**已流式提交进 scrollback** 的字节长度。
    ///
    /// live 区只显示 `state.live[committed_live_len..]`（尚未提交的部分，通常是
    /// 「正在输入的当前行」）。`drain_committed`/`finalize` 推进它；`clear_stream`
    /// /新回合重置。这样无论 live 如何被填充（流式增量 / 直接赋值），live 区都不与
    /// 已进滚屏的内容重复。
    pub(crate) committed_live_len: usize,
    /// 当前文字片段的起点（上一个 tool/turn 边界处的 `committed_live_len`）。
    ///
    /// 逐行增量提交时不动它；只在边界（tool begin / turn end）处把
    /// `live[segment_start..committed_live_len]` 记成一条 `StreamedAgent`（供
    /// overlay），再推进到 `committed_live_len`。从而 overlay 看到的是按 tool 切片
    /// 的完整原文，与滚屏的逐行交错一致。
    pub(crate) segment_start: usize,
    pub composer: ComposerInput,
    pub busy: bool,
    /// 当前活跃回合是否来自 `bg-wake-*` 后台任务自动唤醒，用于在
    /// `TurnCompleted` 收尾时保护主会话尚未应答的挂起交互不被误清。
    pub(crate) current_turn_is_bg_wake: bool,
    pub status_line: Option<ratatui::text::Line<'static>>,
    /// HUD 第 2 行(metrics:工具调用统计)。
    pub metrics_line: Option<ratatui::text::Line<'static>>,
    /// 引擎驱动的五类挂起交互态（approval / plan / question / ask_user）。
    pub pending: PendingInteractions,
    /// 严格互斥的本地浮层（alt-screen 分页器 / 居中 picker / rewind 确认框）。
    pub overlay: Option<LocalOverlay>,
    /// 本地破坏性操作的 `y/n` 二次确认状态（clear / archive / delete）。
    pub confirm: Option<LocalConfirm>,
    pub(crate) cwd: PathBuf,
    /// 当前回合开始时刻（用于回合分隔符的 "Worked for Nm"）。
    pub(crate) turn_started_at: Option<Instant>,
    /// 本回合开始时的累计成本基线（回合小结 = 回合结束时总成本 - 此值）。
    pub(crate) turn_cost_baseline: Option<f64>,
    /// 本回合是否出现过工具调用（决定是否画分隔符）。
    pub(crate) had_tool_this_turn: bool,
    /// 已发出 `Op::Interrupt` 且尚未收到回合收尾事件。
    ///
    /// 防止 busy 期间连按 Esc 重复发中断请求 + 刷屏;回合开始 / 收尾时复位。
    pub(crate) interrupt_requested: bool,
    /// 已写入 history 的工具调用 call_id（去重：begin/end 只写一条 end）。
    pub(crate) seen_tool_calls: HashSet<String>,
    /// begin 携带 tool_name、end 只带 call_id:用 call_id→name 映射补名。
    pub(crate) tool_names: HashMap<String, String>,
    /// 上下文用量(供 HUD identity 行的 Context █░░ 进度条)。
    pub(crate) context_usage: ContextUsage,
    /// 计划步骤(供 /tasks overlay 的 checkbox 列表)。
    pub(crate) plan_steps: Vec<PlanStep>,
    /// 子 agent / 协作参与者(供 /tasks overlay 的 agent 面板)。
    pub(crate) agents: Vec<AgentEntry>,
    /// MCP 服务器连接态快照(由 McpServerStarted / McpServerFailed upsert,
    /// 供 `/mcp` overlay 展示真实状态)。
    pub(crate) mcp_servers: Vec<crate::adapter::McpServerView>,
    /// 当前主题调色板(`/theme` 切换后实时生效,渲染层引用语义角色而非硬编码颜色)。
    pub(crate) palette: crate::term::theme::Palette,
    /// Vim 模式开关(底部状态行右侧显示 `INSERT` / `NORMAL`)。
    /// 与 `composer.toggle_vim_enabled()` 同步,启动期默认 off。
    pub vim_enabled: bool,
    /// M2:确认后置位,主循环退出时执行归档(recorder 已停写,文件可安全改名)。
    pub archive_session_on_exit: bool,
    /// M2:确认后置位,主循环退出时执行删除(同上,退出后动手避免写竞争)。
    pub delete_session_on_exit: bool,
    /// M3:`/model` 切换前的可用性校验(run_async 启动期注入)。
    pub model_registry: Option<std::sync::Arc<zhuye_llm::ModelRegistry>>,
    /// M3:启动期完整 config(`/model <name>` 缺 provider 时按 active 拼接)。
    pub zhuye_config: Option<zhuye_config::ZhuyeConfig>,
    /// M3:文件权限存储(审批选 always-allow 时写 Allow 规则,跨重启生效)。
    pub persistent_permissions: Option<std::sync::Arc<dyn zhuye_permissions::PermissionStore>>,
    /// 插件运行时句柄(run_async 启动期注入)。SubmitAsUser / /loop 提交
    /// 前用它展开 `/plugin:ns:name` 形式的插件 slash 命令;未装插件时为
    /// 空句柄(展开恒未命中,行为等同直通)。
    pub plugin_runtime: zhuye_plugin::runtime::SharedPluginRuntime,
    /// M4:正在运行的工具的输出流(v1.4 `ToolCallOutputDelta`)。live 区
    /// 实时显示其 tail;`ToolCompleted` / 新回合时清空(完整输出走既有
    /// ToolCompleted 落 scrollback 路径)。
    pub tool_live: Option<ToolLiveStream>,
    /// v1.5:进行中的工具调用参数流(`ToolCallArgsDelta`)。按 call_id
    /// 累积原始 JSON 片段,live 区据此渐进渲染「正在写什么」。
    /// 用 Vec 而非 HashMap:并行多工具时渲染顺序必须稳定(按首次出现序)。
    /// `ToolCompleted` / 新回合时清空对应条目。
    pub tool_args: Vec<ToolArgsStream>,
    /// v1.x:LSP 诊断注册表(bootstrap 期连上语言服务后注入)。`/lsp` 用它
    /// 展示「几个文档 / 几条诊断」—— 此前 manager 被直接丢弃,server 推的
    /// `publishDiagnostics` 缓存永远读不到。
    pub lsp_diagnostics: Option<std::sync::Arc<zhuye_lsp::DiagnosticRegistry>>,
    /// v1.x:`[notifications.tui]` 段(终端通知开关 + 通道)。
    /// 此前 TUI 不读该段 —— 四个开关与 `channels` 全是死配置。
    pub notify_section: Option<zhuye_config::TuiNotificationsSection>,
    /// 从 SessionConfigured 获取的模型名,显示在状态栏。
    /// `None` 时 fallback 到环境变量(ZHUYE_MODEL_DISPLAY / OPENAI_MODEL / ANTHROPIC_MODEL)。
    pub status_model: Option<String>,
    /// v1.x:当前会话级 `PermissionMode`(Plan / Auto / Prompt / AcceptEdits …)。
    /// 启动期从 `thread.config().permission_mode()` 读初值,后续由
    /// `PermissionModeChanged` 事件回流更新。驱动 HUD mode 段与 composer 占位符。
    pub permission_mode: zhuye_protocol::PermissionMode,
    /// v1.x `/raw [on|off]`：切换 raw scrollback 模式（绕过 markdown / glyph 改写）。
    pub raw_output: bool,
    /// 全屏模式：`history` 区距底部的滚动偏移（0 = 贴底，新消息可见）。
    /// 仅全屏 alt-screen 模式使用；inline 模式靠终端原生 scrollback，此值恒为 0。
    pub history_scroll_offset: u16,
    /// v1.x `/think`：切换 thinking 块显示（控制是否在 history 里画 thinking 行）。
    pub show_thinking: bool,
    /// 活跃的剪贴板所有权 lease(Linux/X11 与部分 Wayland 需要写进程保持 handle)。
    ///
    /// `copy_to_clipboard` 在这些后端返回 `Some(ClipboardLease)`;若被立即丢弃,
    /// 剪贴板内容会在用户粘贴前消失(模块文档明确警告)。这里存住最近一次 copy
    /// 的 lease,下次 copy 时覆盖并 drop 旧的,让 lease 活到下一次复制或会话结束。
    /// 非 Linux 平台 lease 恒为 `None`,零成本。
    pub(crate) clipboard_lease: Option<ClipboardLease>,
    /// 后台长驻/IO 任务追踪：session_rx / lifecycle_rx / smart_switch 轮询 /
    /// 输入阻塞读取 / always-allow 权限落盘，在 TUI 退出时统一 `abort_all`
    /// 收尾。（注：短生命期 `spawn_submission` 任务不入此表，靠 `event_tx` drop 退出。）
    pub(crate) background_tasks: Arc<Mutex<JoinSet<()>>>,
    /// v1.x fork 接线:当前会话的 ThreadId(从 `thread.config().session_id`
    /// 读初值)。fork overlay 用它作 `fork_with_history` 的 parent_id。
    pub session_id: Option<zhuye_protocol::ThreadId>,
    /// v1.x fork 接线:最近一次 `TurnStarted` 的 turn_id。fork overlay 选定
    /// user prompt 后,据此查 `user_prompt_turns` 得到截断 turn。
    pub(crate) current_turn_id: Option<zhuye_protocol::TurnId>,
    /// v1.x fork 接线:每条 user prompt 对应的 turn_id(与 history 中
    /// `UiHistoryItem::User` 项同序)。fork overlay 用 `user_prompt_turns[selected]`
    /// 作 `fork_with_history` 的 `up_to_turn_id`(在该 turn 含处截断)。
    pub(crate) user_prompt_turns: Vec<zhuye_protocol::TurnId>,
    /// 最近一次「picker/overlay 打开时」按下的 Ctrl+C 时刻。
    ///
    /// 因为 9 个 picker 打开时第一次 Ctrl+C 只关 picker(走各自 handle_key),
    /// 用户难以一次退出。记录该时刻后,若 1.5s 内第二次 Ctrl+C 仍命中 picker 分支,
    /// 直接退出 TUI —— 实现「按一次关 picker,紧接再按一次退出」。普通(无 picker)
    /// Ctrl+C 仍经 keymap 一次退出,不受此字段影响。
    /// 终端窗口大小变化时设为 true,让下一帧在主循环里:
    /// 1. 清空 scrollback + 可见屏(`clear_scrollback_and_visible_screen_ansi`),
    ///    消除已入 scrollback 的旧宽度历史行的错位/重叠/重复;
    /// 2. 重置 `history_tail = 0`,让 `state.history` 以**新宽度**重新走一遍
    ///    `history_item_to_lines → pending → insert_history_lines`,重建 scrollback;
    /// 3. 视口 buffer 在 `set_viewport_area` 已被 reset(单独的修复),下一帧
    ///    `draw` 用新宽度完整渲染,无 diff 损坏。
    /// 不修的话:旧宽度历史行永久错位 + 新宽度 viewport 内容与 scrollback 宽度不一,
    /// 出现重叠/残影/重复显示,且永远不会自动恢复(只能重启 TUI)。
    pub(crate) needs_terminal_reflow: bool,
    /// inline 模式下已刷新进原生 scrollback 的 `state.history` 尾部游标。
    pub(crate) history_tail: usize,
    pub(crate) last_quit_press: Option<Instant>,
    /// v0.4+ `/loop <secs> <cmd>` 的本地调度状态。`None` 表示无活跃 loop。
    /// 由文本提交路径的 `ParsedSlashDetail::Loop` 分支设置/清空，主循环每帧检查
    /// `next_fire` 到点则提交 `command`。
    pub(crate) loop_state: Option<LoopState>,
    /// F49:`/split` 快照分屏 —— 子代理最近输出注册表(subagent_registry
    /// 快照的 CLI 侧等价物)。`SubagentProgress` 推送与 `SubagentStatus`
    /// (QuerySubagents 应答)投影在此按 child_id upsert。
    pub(crate) split_feeds: crate::views::split_view::SplitFeedRegistry,
    /// F49:`/split` 当前快照注册表；是否展示由 `overlay: Some(LocalOverlay::Split(_))` 单一决定。
    pub(crate) bg_tasks: Vec<BackgroundTaskView>,
    /// 当前会话激活的 agent 定义名（默认 `"default"`，或由 `--agent` 指定）。
    pub agent_name: String,
    /// 共享 skills 目录（bootstrap 期扫描，供 `/skills` overlay 与重载读取）。
    pub skills_catalog: Option<std::sync::Arc<zhuye_skills::SkillsCatalog>>,
    /// 共享记忆 store（供 `/memories` 命令查看各 scope 与条目）。
    pub memory_store: Option<std::sync::Arc<dyn zhuye_memory::MemoryStore>>,
    /// 共享 Hook 引擎（供 `/hooks` 查看活跃状态与开关控制）。
    pub hook_engine: Option<std::sync::Arc<zhuye_hooks::HookEngine>>,
    /// `/title` 设置的自定义终端窗口标题（`None` 时按 model/mode/git 自动生成）。
    pub custom_title: Option<String>,
    /// 当前会话生效的插件预设与启用/禁用能力快照（启动期读取并在 `PluginsConfigured`/`PluginState` 到达时更新）。
    pub plugin_capabilities: Option<zhuye_protocol::PluginsConfiguredEvent>,
    /// 非追加式历史变更世代号（清空 / 原地更新 Plan 时递增，用于精确使增量渲染缓存失效）。
    pub(crate) history_epoch: u64,
    /// 通过 `trim_history` 从前端累计裁剪掉的历史条目数（用于缓存同步前端弹出）。
    pub(crate) history_trimmed_total: u64,
    /// 最近一次同步进 composer 的权限模式（避免每帧无变更重设占位符）。
    pub(crate) last_placeholder_mode: Option<zhuye_protocol::PermissionMode>,
    /// HUD 第 2 行（工具调用统计）的增量缓存。
    pub(crate) metrics_cache: MetricsLineCache,
    /// 全屏模式历史区的增量渲染缓存。
    pub(crate) fullscreen_cache: FullscreenRenderCache,
    /// 进行中工具输出流最近一次转义解析的行缓存。
    pub(crate) tool_live_cache: ToolLiveRenderCache,
}

/// HUD 第 2 行增量缓存：仅当新增 `ToolCall`、历史重置/裁剪或主题变更时重算。
#[derive(Debug, Default)]
pub(crate) struct MetricsLineCache {
    pub(crate) palette: Option<crate::term::theme::Palette>,
    pub(crate) scanned_len: usize,
    pub(crate) epoch: u64,
    pub(crate) trimmed_total: u64,
}

/// 工具输出流（`tool_live`）尾部行的增量缓存，避免静止时每帧重复跑 ANSI 转义解析。
#[derive(Debug, Default)]
pub(crate) struct ToolLiveRenderCache {
    pub(crate) call_id: String,
    pub(crate) tail_len: usize,
    pub(crate) tail_hash: u64,
    pub(crate) lines: Vec<ratatui::text::Line<'static>>,
}

/// 全屏模式历史区的增量渲染缓存，按条维护渲染产物并在新消息到达时 O(Δ) 追加。
#[derive(Debug, Default)]
pub(crate) struct FullscreenRenderCache {
    pub(crate) width: u16,
    pub(crate) theme_revision: u64,
    pub(crate) screen_reader: bool,
    pub(crate) epoch: u64,
    pub(crate) trimmed_total: u64,
    pub(crate) item_line_counts: VecDeque<usize>,
    pub(crate) lines: Vec<ratatui::text::Line<'static>>,
    pub(crate) total_rows: usize,
    pub(crate) overwide_count: usize,
}

/// 后台任务运行态（镜像 `zhuye_protocol::BackgroundTaskStatusMirror`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgTaskStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Killed,
}

impl BgTaskStatus {
    /// 与 agent 状态同款进度字形,便于在 `/ps` / `/tasks` 一眼区分活跃与终态。
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Pending => "○",
            Self::Running => "◐",
            Self::Completed => "●",
            Self::Failed => "✗",
            Self::Killed => "■",
        }
    }

    /// 返回简洁的 ASCII 状态名。
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Killed => "killed",
        }
    }

    /// 是否已到达终态(不可再被 kill)。
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Pending | Self::Running)
    }
}

/// 单个后台任务在 TUI 状态层中的轻量投影。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundTaskView {
    pub task_id: String,
    pub kind: String,
    pub command: String,
    pub status: BgTaskStatus,
    pub exit_code: Option<i32>,
    pub elapsed_ms: u64,
    pub output_preview: Option<String>,
    pub auto_wake: bool,
}

/// M4:正在运行的工具的输出流状态(v1.4 `ToolCallOutputDelta` 增量渲染)。
/// `tail` 只保留最近 ~4KiB —— live 区只显示尾部若干行,完整输出仍由
/// `ToolCompleted` 一次性落 scrollback。
#[derive(Debug, Clone)]
pub struct ToolLiveStream {
    pub call_id: String,
    pub tool: String,
    pub tail: String,
}

/// v1.5:单个工具调用的参数累积状态(`ToolCallArgsDelta` 增量渲染)。
///
/// `raw` 是模型已生成的**原始 JSON 片段**拼接(可能是不完整 JSON),
/// `preview` 是从中提取的人读预览。
#[derive(Debug, Clone)]
pub struct ToolArgsStream {
    pub call_id: String,
    /// 工具名(来自先于参数增量到达的 `ToolCallBegin`)。
    pub tool: String,
    /// 累积的原始 JSON 片段(按上限截断,防止超长参数吃内存)。
    pub raw: String,
    /// 人读预览。
    pub preview: crate::views::tool_args::ToolArgsPreview,
    /// 标记 `raw` 自上次提取 `preview` 后是否已变更（将解析延迟到渲染/完成时刻）。
    pub preview_dirty: bool,
}

impl ToolArgsStream {
    /// 若自上次计算后有新增量，立即刷新人读预览；否则零成本返回。
    pub fn ensure_preview_fresh(&mut self) {
        if self.preview_dirty {
            self.preview =
                crate::views::tool_args::preview_from_partial_json(&self.raw, &self.tool);
            self.preview_dirty = false;
        }
    }
}

/// v1.x Tier 4.5:一条 session 记录（用于 `/resume` / `/fork` 等 overlay 列表）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionEntry {
    /// session id（UUID / 短 id）。
    pub id: String,
    /// 人类可读名（用户通过 `/rename` 设置）。
    pub name: String,
    /// 创建时间(ISO 8601 / Unix 时间戳字符串)。
    pub created_at: String,
    /// last activity hint（"today" / "3d ago" / "2026-07-25"）。
    pub last_active: String,
    /// 当前 session 高亮。
    pub is_current: bool,
}

impl SessionEntry {
    pub fn checkbox(&self) -> &'static str {
        if self.is_current { "●" } else { "○" }
    }
}

/// v1.x Tier 4.5:`/image` picker 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePickerState {
    pub cwd: std::path::PathBuf,
    pub files: Vec<ImageFileEntry>,
    pub selected: usize,
    /// `[1..=10]` MiB 体积上限。
    pub max_size_mib: u64,
}

impl Default for ImagePickerState {
    fn default() -> Self {
        Self {
            cwd: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
            files: Vec::new(),
            selected: 0,
            max_size_mib: 10,
        }
    }
}

/// v1.x Tier 4.5:image picker 中的一行（一个 png/jpg/gif/webp 文件）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageFileEntry {
    pub path: std::path::PathBuf,
    pub size_bytes: u64,
    pub mime: String,
}

/// v1.x Tier 4.5:`/keymap` picker 状态。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KeymapPickerState {
    /// 当前快捷键(action) → 绑定键 的可读摘要。
    pub bindings: Vec<KeymapBinding>,
    pub selected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapBinding {
    pub context: String, // "App" / "Composer" / "Pager" …
    pub action: String,  // "CycleMode" / "CopyLastReply" …
    pub key: String,     // "Shift+Tab" / "Ctrl+O" …
}

/// v1.x Tier 4.5:`/statusline` picker 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatuslinePickerState {
    pub identity_items: Vec<StatuslineItem>,
    pub metrics_items: Vec<StatuslineItem>,
    pub selected_section: StatuslineSection,
    pub selected_index: usize,
}

impl Default for StatuslinePickerState {
    fn default() -> Self {
        Self {
            identity_items: vec![
                StatuslineItem {
                    name: "model".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "workspace".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "branch".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "mode".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "theme".into(),
                    enabled: false,
                },
            ],
            metrics_items: vec![
                StatuslineItem {
                    name: "context-bar".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "tool-count".into(),
                    enabled: true,
                },
                StatuslineItem {
                    name: "tokens".into(),
                    enabled: false,
                },
                StatuslineItem {
                    name: "cost".into(),
                    enabled: false,
                },
                StatuslineItem {
                    name: "status".into(),
                    enabled: false,
                },
            ],
            selected_section: StatuslineSection::Identity,
            selected_index: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatuslineSection {
    Identity,
    Metrics,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatuslineItem {
    pub name: String,
    pub enabled: bool,
}

/// v1.x Tier 4.5:`/theme` picker 状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemePickerState {
    pub themes: Vec<ThemeEntry>,
    pub selected: usize,
    /// 当前应用的主题名（与 `state.permission_mode` 旁的 mode 段类似）。
    pub current: String,
}

impl Default for ThemePickerState {
    fn default() -> Self {
        let themes = vec![
            ("dark", "Dark (default)"),
            ("light", "Light"),
            ("no-color", "No color (raw)"),
        ]
        .into_iter()
        .map(|(id, label)| ThemeEntry {
            id: id.to_string(),
            label: label.to_string(),
        })
        .collect();
        Self {
            themes,
            selected: 0,
            current: "dark".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: String,
    pub label: String,
}

/// 一个计划步骤(`/tasks` overlay 渲染 `[ ]/[~]/[x]/[-]` checkbox)。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanStep {
    pub index: usize,
    pub status: PlanStepStatus,
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanStepStatus {
    Pending,
    InProgress,
    Done,
    Skipped,
}

impl PlanStepStatus {
    /// checkbox 字形:Pending `[ ]`、InProgress `[~]`、Done `[x]`、Skipped `[-]`。
    pub fn checkbox(self) -> &'static str {
        match self {
            PlanStepStatus::Pending => "[ ]",
            PlanStepStatus::InProgress => "[~]",
            PlanStepStatus::Done => "[x]",
            PlanStepStatus::Skipped => "[-]",
        }
    }
}

/// 子 agent / 协作参与者。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEntry {
    pub id: String,
    pub status: AgentStatus,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    Idle,
    Running,
    Done,
}

impl AgentStatus {
    pub fn glyph(self) -> &'static str {
        match self {
            AgentStatus::Idle => "○",
            AgentStatus::Running => "◐",
            AgentStatus::Done => "●",
        }
    }
}

impl Default for UiState {
    fn default() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            history: Vec::new(),
            live: String::new(),
            live_thinking: String::new(),
            stream: None,
            last_stream_width: 120,
            committed_live_len: 0,
            segment_start: 0,
            history_scroll_offset: 0,
            composer: ComposerInput::new_with_config(
                "Send a message… (shift+enter for newline)".to_string(),
                /*disable_paste_burst*/ false,
            ),
            busy: false,
            current_turn_is_bg_wake: false,
            status_line: None,
            metrics_line: None,
            pending: PendingInteractions::default(),
            overlay: None,
            confirm: None,
            cwd,
            turn_started_at: None,
            turn_cost_baseline: None,
            had_tool_this_turn: false,
            interrupt_requested: false,
            seen_tool_calls: HashSet::new(),
            tool_names: HashMap::new(),
            context_usage: ContextUsage::default(),
            plan_steps: Vec::new(),
            agents: Vec::new(),
            mcp_servers: Vec::new(),
            palette: crate::term::theme::Palette::DARK,
            vim_enabled: false,
            archive_session_on_exit: false,
            delete_session_on_exit: false,
            model_registry: None,
            zhuye_config: None,
            persistent_permissions: None,
            plugin_runtime: zhuye_plugin::runtime::empty_plugin_runtime(),
            tool_live: None,
            tool_args: Vec::new(),
            lsp_diagnostics: None,
            notify_section: None,
            status_model: None,
            permission_mode: zhuye_protocol::PermissionMode::default(),
            raw_output: false,
            show_thinking: true,
            clipboard_lease: None,
            background_tasks: Arc::new(Mutex::new(JoinSet::new())),
            session_id: None,
            current_turn_id: None,
            user_prompt_turns: Vec::new(),
            last_quit_press: None,
            needs_terminal_reflow: false,
            history_tail: 0,
            loop_state: None,
            split_feeds: crate::views::split_view::SplitFeedRegistry::default(),
            bg_tasks: Vec::new(),
            agent_name: "default".to_string(),
            skills_catalog: None,
            memory_store: None,
            hook_engine: None,
            custom_title: None,
            plugin_capabilities: None,
            history_epoch: 0,
            history_trimmed_total: 0,
            last_placeholder_mode: None,
            metrics_cache: MetricsLineCache::default(),
            fullscreen_cache: FullscreenRenderCache::default(),
            tool_live_cache: ToolLiveRenderCache::default(),
        }
    }
}

impl UiState {
    /// 确保 StreamController 已按当前宽度创建。
    pub fn ensure_stream(&mut self, width: u16) {
        let content_width = width.max(2).saturating_sub(2);
        if self.stream.is_none() {
            self.stream = Some(StreamController::new_with_inline_visualizations(
                Some(usize::from(content_width)),
                &self.cwd,
                HistoryRenderMode::Rich,
                None,
            ));
        }
        // 记录本次内容宽度，供 adapter 边界 flush 时 display_lines 折行使用。
        self.last_stream_width = content_width.max(1);
    }

    /// 终端宽度变化时同步控制器渲染宽度（重新渲染已稳定区，保持行长一致）。
    pub fn sync_stream_width(&mut self, width: u16) {
        let content_width = width.max(2).saturating_sub(2);
        self.last_stream_width = content_width.max(1);
        if let Some(stream) = self.stream.as_mut() {
            stream.set_width(Some(usize::from(content_width)));
        }
    }

    pub fn clear_stream(&mut self) {
        self.stream = None;
        self.live.clear();
        self.live_thinking.clear();
        self.committed_live_len = 0;
        self.segment_start = 0;
    }
}
