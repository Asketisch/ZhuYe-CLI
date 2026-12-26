use crate::events::{PendingApproval, UiState};
use crate::history_render;
use crate::tui_core::custom_terminal::Terminal as ZhuyeTerminal;
use crate::tui_core::history_cell::HistoryCell;
use crate::tui_core::insert_history::insert_history_lines;
use ratatui::backend::Backend;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use std::io::Write;

/// v1.4 子代理状态快照的 TUI 本地投影(UiEventKind 要求 PartialEq,
/// protocol 的 `SubagentStatusSnapshot` 未实现,故不直接携带)。
#[derive(Debug, Clone, PartialEq)]
pub struct SubagentView {
    /// 子代理 id(`CallSubAgentTool` spawn 时的 child_id)。
    pub id: String,
    pub role: String,
    /// true = Running;false = 终态(Completed / Failed / Cancelled)。
    pub running: bool,
    pub current_tool: Option<String>,
    pub iteration: u32,
    pub total_tokens: u64,
}

/// MCP 服务器连接态投影(供 `/mcp` overlay 展示真实状态)。
///
/// 由 `McpServerStarted` / `McpServerFailed` 生命周期事件 upsert 累积 ——
/// bootstrap 的连接管理器真实发这两个事件,overlay 只读快照,不再自行编造。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerView {
    pub name: String,
    /// true = 已连接;false = 启动失败。
    pub connected: bool,
    /// 连接成功时的工具全名列表(`server__tool`);失败时为空。
    pub tool_names: Vec<String>,
    /// 失败原因(连接成功时为 `None`)。
    pub error: Option<String>,
    /// 失败是否还会重连(HTTP 重连循环;stdio 恒 false)。
    pub will_retry: bool,
}

impl McpServerView {
    /// 覆盖式 upsert:同名 server 的后到事件替换先到状态。重连成功的 server
    /// 会清掉此前的 failed 状态,反之亦然。
    pub fn upsert(list: &mut Vec<McpServerView>, view: McpServerView) {
        if let Some(slot) = list.iter_mut().find(|s| s.name == view.name) {
            *slot = view;
        } else {
            list.push(view);
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UiEventKind {
    /// 回合开始。携带 `turn_id`,供 fork overlay 建立 user prompt → turn 映射；
    /// `is_background_wake` 为真时表示由后台任务结束自动唤醒的内部回合,
    /// 不追加入 `user_prompt_turns` 以免与 `UiHistoryItem::User` 错位。
    TurnStarted {
        turn_id: zhuye_protocol::TurnId,
        is_background_wake: bool,
    },
    TurnCompleted,
    /// 回合被中止（`EventMsg::TurnAborted`）：携带中止原因，清理包含 plan 在内的全部挂起交互并写可见提示。
    TurnAborted {
        reason: Option<String>,
    },
    AgentDelta(String),
    AgentMessage(String),
    Thinking(String),
    ToolStarted {
        call_id: String,
        name: String,
        /// v1.5:整包形态 provider(Ollama 等)把**完整**参数放在
        /// `ToolCallBeginEvent.args` 里 —— 这类 provider 不发
        /// `ToolCallArgsDelta`,故用 begin 携带的 args 兜底参数预览。
        /// 分片形态 provider 这里是 `null`。
        args: Option<serde_json::Value>,
    },
    ToolCompleted {
        call_id: String,
        output: String,
        error: bool,
        elapsed_ms: u64,
        /// 工具产出里的 unified_diff 原文(若有,供 /diff 全屏视图)。
        diff: Option<String>,
    },
    Error(String),
    /// v1.x Plan mode：plan markdown 已生成，等待用户审批。
    /// 调用方据此打开 plan approval 弹窗（携带 `plan_id`）。
    PlanReady {
        plan_id: String,
        markdown: String,
        /// plan markdown 落盘路径（`<workspace>/.zhuye/plan/<plan_id>.md`）；
        /// core 写盘失败时为 `None`。
        path: Option<std::path::PathBuf>,
    },
    /// v1.x Plan mode 草稿预览:agent 写盘到 `.zhuye/plan/<draft_id>.md`
    /// 后即时推到对话流。**不**触发 approval modal —— 用户做 1/2/3 决策
    /// 仍走 `PlanReady`。多次写盘触发多次事件,可覆盖式刷新。
    PlanDraftUpdated {
        /// 草稿源文件名(不含扩展名),用于辨识同一草稿的迭代。
        draft_id: String,
        markdown: String,
        path: Option<std::path::PathBuf>,
    },
    /// v1.x Plan mode：进入 plan 模式的确认请求(`/plan <task>` 或 LLM
    /// `EnterPlanModeTool`)。调用方据此打开进入确认条;用户 `1/3/Esc` 后
    /// 回送 `Op::PlanApproval { id, choice }` 解锁 core 的 enter waiter。
    PlanRequest {
        plan_id: String,
        task: String,
    },
    /// v1.x：用户 approve plan 后 runtime 回流。
    PlanApproved {
        plan_id: String,
    },
    /// v1.x：用户 reject plan 后 runtime 回流（携带可选反馈 reason）。
    PlanRejected {
        plan_id: String,
        reason: Option<String>,
    },
    /// v1.x：`PermissionMode` 切换通知（`/mode`、Shift+Tab、plan 批准后）。
    PermissionModeChanged {
        from: zhuye_protocol::PermissionMode,
        to: zhuye_protocol::PermissionMode,
    },
    Notice(String),
    /// v1.4 子代理可观测(查询通道):引擎子代理状态中心的快照投影,
    /// 用于 /tasks 面板 agents 列表的实时刷新(upsert by child_id)。
    /// (本地投影 struct 而非 protocol 类型:UiEventKind 要求 PartialEq。)
    SubagentStatusUpdate {
        children: Vec<SubagentView>,
    },
    /// F49:子代理进度推送的**结构化**保留(`SubagentProgress` 原件投影)。
    /// 此前被扁平化成 Notice 文本,child_id 丢失,`/split` 快照分屏无法
    /// 按子代理聚合最近输出。apply_event 同时做两件事:① 写入
    /// `state.split_feeds` 注册表(child_id 聚合);② 仍以既有
    /// `[子代理 role] text` Notice 进对话流(主流程显示不变)。
    SubagentProgress {
        child_id: String,
        role: String,
        text: String,
    },
    /// v1.10:本 turn 流式输出被重置(模型调用失败将自动重试)。TUI 丢弃
    /// 尚未落 scrollback 的半成品(live / stream / thinking 缓冲),并提示
    /// 正在重试;已 drain 进滚屏的行无法撤回,由 Notice 说明作废。
    AgentReset {
        reason_code: String,
        retry_in_ms: u64,
    },
    /// M4:v1.4 工具输出流式增量(单工具的进行中输出)。live 区渲染 tail,
    /// 完整输出仍由 ToolCompleted 落 scrollback,二者互补不重复。
    ToolOutputDelta {
        call_id: String,
        delta: String,
    },
    /// v1.5:工具调用参数的流式增量(`ToolCallArgsDelta`)。模型仍在生成
    /// tool_use 参数时逐片到达 —— 用于在 live 区渐进展示「正在写什么」,
    /// 消除 `ToolCallBegin(args 恒 null)` 造成的黑盒等待。
    ToolArgsDelta {
        call_id: String,
        delta: String,
    },
    /// v1.x:配置文件热重载 —— 新的完整配置 + 本轮变更的段名。
    /// 消费方据此刷新 `state.zhuye_config`(否则 `/model` 之类的命令
    /// 仍按旧配置解析)并向对话流推一条变更提示。
    ConfigReloaded {
        // Box:`ZhuyeConfig` 是个大结构,直接内联会让本枚举的各变体
        // 大小差异悬殊(clippy::large_enum_variant)。
        config: Box<zhuye_config::ZhuyeConfig>,
        sections_changed: Vec<String>,
        /// 插件/路由段热重载后的命令弹窗快照 `(name, description)`(`None` = 未触碰命令注册表)。
        plugin_commands: Option<Vec<(String, String)>>,
    },
    /// 工具/Hook 审批请求。`kind` 保留原始 `ApprovalKind`，
    /// 回执时据此选 `Op::ToolApproval` / `Op::HookApproval`。
    ApprovalNeeded {
        id: String,
        summary: String,
        kind: zhuye_protocol::ApprovalKind,
        /// 发起方子代理角色（主线程为 `None`）。
        source_role: Option<String>,
        /// 发起方子代理会话 ID（主线程为 `None`）。
        source_session_id: Option<String>,
    },
    /// v1.x:LLM 主动询问的结构化问题(`ask_user_question` 工具)。调用方
    /// 据此打开问题面板;用户作答/取消后回送
    /// `Op::AskUserQuestionResponse { id, answers }` 解锁阻塞中的 agent。
    QuestionAsked {
        request_id: String,
        questions: Vec<zhuye_protocol::Question>,
    },
    /// v1.x:LLM 自由文本询问(`ask_user` 工具)。composer 的下一条提交被
    /// 捕获为回答(`Op::AskUserInputResponse { id, text }`);Esc 回送空文本。
    AskUserRequested {
        request_id: String,
        prompt: String,
        secret: bool,
    },
    /// v1.x:MCP server 交互请求（form 表单 / url 引导）。TUI 渲染底部提示/表单面板，
    /// 用户完成/拒绝/取消后回送 `Op::McpElicitationResponse`。
    McpElicitationRequested {
        request_id: String,
        server: String,
        message: String,
        kind: zhuye_protocol::McpElicitationKind,
    },
    /// v1.12:一个挂起交互(审批 / 问答 / 询问 / plan)已按**任意路径**
    /// 了结,与请求事件按 `request_id` 配对(plan 类别的 request_id 即
    /// plan_id)。挂起态的权威事实在引擎侧,本地弹条只是投影 —— TTL 过期 /
    /// 取消 / 中断 / 通道关闭没有别的回执事件,apply_event 据此无条件清理
    /// 对应挂起投影;非 `Answered` 结局补 Notice 说明弹条为何消失。
    InteractionResolved {
        request_id: String,
        kind: zhuye_protocol::InteractionKind,
        outcome: zhuye_protocol::InteractionOutcome,
    },
    /// v1.12:上下文组成快照(六类估算分解)。引擎按类别序列指纹去重,
    /// 组成无变化时省略不发;apply_event 只存数据面(`context_usage`
    /// 的 `composition`),`/status` 渲染分解,不发 Notice(组成随回合
    /// 增长每回合都变,发通知等于刷屏)。
    ContextComposition {
        categories: Vec<zhuye_protocol::CompositionCategory>,
    },
    /// 上下文窗口配置(SessionConfigured 携带的 context_window_size)。
    ContextWindowConfigured {
        window_size: Option<u32>,
        /// 模型名(来自 SessionConfiguredEvent,供状态栏显示)。
        model: Option<String>,
    },
    /// MCP 服务器上线:initialize + list_tools 成功。upsert `state.mcp_servers`,
    /// 供 `/mcp` overlay 展示真实连接态(此前 overlay 硬编码了一份假列表)。
    McpServerStarted {
        server: String,
        /// 该 server 暴露的工具全名(`server__tool`)。
        tool_names: Vec<String>,
    },
    /// MCP 服务器启动失败(spawn / initialize / list_tools 任一阶段)。
    McpServerFailed {
        server: String,
        error: String,
        /// HTTP 重连循环是否还会继续尝试。
        will_retry: bool,
    },
    /// 最近一次 token 用量(TokenCount 事件,供 HUD context bar)。
    TokenCount {
        input_tokens: u32,
        cached_tokens: u32,
        /// 最近一次调用成本(USD),若有。
        cost_usd: Option<f64>,
        /// v1.x:本次调用实际命中的模型 spec(如 `"openai/gpt-4o"`)。
        /// 多 provider 路由 / 故障转移时可能不同于配置模型 —— HUD 与
        /// `/status` 据此展示「按模型用量」。
        model: Option<String>,
    },
    /// 计划步骤进度(PlanStep 事件,供 /tasks overlay)。
    PlanStep {
        index: usize,
        total: usize,
        status: crate::events::PlanStepStatus,
        title: Option<String>,
    },
    /// 子 agent 协作开始(CollabStarted,供 /tasks overlay agent 面板)。
    CollabStarted {
        id: String,
        participants: Vec<String>,
    },
    /// 子 agent 协作结束(CollabFinished,标记对应 agent Done)。
    CollabFinished {
        id: String,
        outcome: String,
        rounds: u32,
    },
    /// v1.x background-watch: 后台任务状态更新（`BackgroundTaskUpdated` 事件）。
    BackgroundTaskUpdated {
        task_id: String,
        kind: String,
        command: String,
        status: crate::events::BgTaskStatus,
        exit_code: Option<i32>,
        elapsed_ms: u64,
        output_preview: Option<String>,
        auto_wake: bool,
    },
    /// 插件能力装配快照（握手广播 `EventMsg::PluginsConfigured`）。
    PluginsConfigured(zhuye_protocol::PluginsConfiguredEvent),
    /// 插件状态查询应答（`Op::QueryPlugins` 返回 `EventMsg::PluginState`）。
    PluginState(zhuye_protocol::PluginsConfiguredEvent),
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiEvent {
    pub kind: UiEventKind,
}

#[derive(Debug, Clone)]
pub enum UiHistoryItem {
    User(String),
    /// `ask_user` 工具的自由文本回答：渲染外观与 `User` 一致（`▶ (回答) ...`），
    /// 但不触发 `TurnStarted`，因此单独区分以免破坏 `User` ↔ `user_prompt_turns` 计数对齐。
    UserAnswer(String),
    Agent(String),
    /// 已**逐行流式进 scrollback** 的 agent 文本片段。
    ///
    /// 流式接线后，agent 文字不再作为一条整段 `Agent` 落滚屏（那样会把所有文字排到
    /// 所有 tool 之后、且与流式行重复）；改为逐行流进滚屏的同时，把每段原文以本变体
    /// 记入 `history`，**仅供 transcript / `/copy` 等 overlay 取用**。`history_tail`
    /// 的滚屏渲染会跳过它（行已流式插入），避免双份。
    StreamedAgent(String),
    /// 已**整段 flush 进 scrollback** 的 reasoning（LLM 思考）片段。
    ///
    /// reasoning 流式累积到 `state.live_thinking`，在边界（agent 正文 / 工具调用 /
    /// 回合结束）整段渲染成 thinking 行经 `apply_event` 返回值写进 scrollback；
    /// 同时把原文以本变体记入 `history`，**仅供 transcript overlay 取用**。
    /// `history_tail` 的滚屏渲染会跳过它（行已通过返回值插入），避免双份。
    StreamedThinking(String),
    Thinking(String),
    /// 工具调用:首行 `✓/✗ name (Nms)` + 截断输出(见 ToolCallCell)。
    ToolCall {
        name: String,
        output: String,
        error: bool,
        elapsed_ms: u64,
        /// 工具产出里的 unified_diff 原文(若有,供 /diff 全屏视图)。
        diff: Option<String>,
        /// v1.5:本次调用的参数摘要(path / command / 正文长度等),由
        /// `ToolCallArgsDelta` 累积而来。此前参数在 `ToolCallBegin` 里恒为
        /// `null`,工具执行完就彻底看不到「它到底动了哪个文件」。
        args: Option<String>,
    },
    /// 回合分隔:`─ ─ ─`(有实际工作时附 `Worked for Nm`)。
    Separator {
        elapsed_secs: Option<u64>,
        had_work: bool,
        /// 本回合成本(美元):回合结束时的总成本减去回合开始时的基线。
        turn_cost: Option<f64>,
    },
    Plan(String),
    Error(String),
    Notice(String),
    /// 启动 Logo / 欢迎横幅(双轴渐变 ZHUYE 字形 + 版本/提示语)。
    /// 仅在 `run_async` 启动时 push 一条,跟随 scrollback 自然滚出。
    Banner(Vec<Line<'static>>),
}

/// 按时间顺序收集 agent 回复:整段 `Agent` 与流式 `StreamedAgent` 片段都算。
///
/// 流式接线后,agent 正文以 `StreamedAgent` 片段入 history(整段 `Agent` 只出现在
/// 非流式场景),且同一条回复常被边界 flush 拆成多个**连续的 StreamedAgent** 片段
/// —— 连续的流式片段合并为一条回复,中间隔了 tool/user/notice 等其它条目则视为
/// 新回复;整段 `Agent` 项各自独立(一条即一条回复)。
/// `/copy`、Ctrl+O、copy-history overlay 都从这里取数据;若只匹配 `Agent`,
/// 流式场景(正常路径)会永远报「no agent reply yet」。
pub fn agent_replies_in_order(history: &[UiHistoryItem]) -> Vec<String> {
    let mut replies: Vec<String> = Vec::new();
    // 上一条是否为 StreamedAgent(只有「流式片段 + 流式片段」才合并)。
    let mut prev_was_streamed = false;
    for item in history {
        let (text, is_streamed): (Option<&String>, bool) = match item {
            UiHistoryItem::Agent(t) => (Some(t), false),
            UiHistoryItem::StreamedAgent(t) => (Some(t), true),
            _ => (None, false),
        };
        let Some(text) = text else {
            prev_was_streamed = false;
            continue;
        };
        if prev_was_streamed && is_streamed {
            if let Some(last) = replies.last_mut() {
                last.push_str(text);
            } else {
                replies.push(text.clone());
            }
        } else {
            replies.push(text.clone());
        }
        prev_was_streamed = is_streamed;
    }
    replies
}

/// `state.history` 的内存上限(条目数)。
///
/// 此前无上限:每个 `StreamedAgent` 片段、每条 `Notice` 都永久留在内存里供
/// overlay 读取,长会话会一直涨。完整内容本来就在 rollout JSONL 里
/// (`/resume` 与 CLI `session show` 可读),所以内存里只需保留一个够用的窗口。
pub const MAX_HISTORY_ENTRIES: usize = 5_000;

/// 未提交流式文本(live 区)的字节上限。
///
/// 流式提交以换行为边界：不含换行的长行(单行超长回复、模型把多段正文挤成
/// 一行)会一直留在 live 区，直到回合收尾才被 flush。回合中途堆积会让 live 区
/// 高度突增 → 底部锚定视口突增 → 视口上滚把刚插入 scrollback 的用户消息行
/// 卷出可见区（表现为「用户消息没上屏」）。
///
/// 超过该上限时补一个软换行，让稳定行能被及时提交。取值远大于常见单行长度，
/// 只为兜住「一整轮正文挤成一行」的极端情形。
pub const MAX_UNCOMMITTED_LIVE_BYTES: usize = 256;

/// 把 `state.history` 钳到 [`MAX_HISTORY_ENTRIES`],丢弃最旧的条目,并返回实际裁剪条数。
///
/// `history_tail` 是主循环的「已刷进 scrollback 的游标」,按 `history` 下标
/// 寻址 —— 从前端裁剪必须同步下调它,否则游标会指向错位的条目(表现为
/// scrollback 重复渲染或漏渲染)。
pub fn trim_history_with_count(
    history: &mut Vec<UiHistoryItem>,
    history_tail: &mut usize,
) -> usize {
    let excess = history.len().saturating_sub(MAX_HISTORY_ENTRIES);
    if excess == 0 {
        return 0;
    }
    history.drain(..excess);
    *history_tail = history_tail.saturating_sub(excess);
    excess
}

/// 把 `state.history` 钳到 [`MAX_HISTORY_ENTRIES`],丢弃最旧的条目。
pub fn trim_history(history: &mut Vec<UiHistoryItem>, history_tail: &mut usize) {
    let _ = trim_history_with_count(history, history_tail);
}

/// 应用 UI 事件。
///
/// 流式引擎接线：`AgentDelta` 一方面 push 进 `StreamController`（保持与 ZhuYe
/// 同源的 markdown 解析 / 表格 holdback），另一方面**立即把已稳定行 drain 成
/// 行返回**——主循环据此逐行写进 scrollback，文字边到边流式进入滚屏；live 区
/// 只剩可变 tail（见 `draw`）。这样文字与工具调用在同一条 scrollback 流里**按
/// 真实发生顺序交错**，不再割裂成「上半工具 / 下半文字」两块。
///
/// 工具调用按 call_id 去重写入 history（begin 记名、end 落定，只写一条），并在
/// begin 前做一次边界 flush，确保 tool 前的文字已落 scrollback；TurnCompleted
/// 在本回合有工具调用时追加一条 Separator。返回值 `extra` 即本事件让出的待写行。
pub fn apply_event(state: &mut UiState, event: UiEvent) -> Vec<Line<'static>> {
    // 边界 flush 累积的「已稳定」文字行：在 tool 调用前 / 回合结束时 drain 出来，
    // 直接返回给主循环的 pending_history_lines，让文字逐行流进 scrollback，
    // 与工具调用按真实发生顺序交错（修掉「文字 / 工具割裂成两块」的体验问题）。
    let mut extra: Vec<Line<'static>> = Vec::new();
    match event.kind {
        UiEventKind::TurnStarted {
            turn_id,
            is_background_wake,
        } => {
            state.busy = true;
            state.current_turn_is_bg_wake = is_background_wake;
            state.clear_stream();
            state.turn_started_at = Some(std::time::Instant::now());
            // 回合成本基线:回合结束时取总成本差值,写入分隔符小结。
            state.turn_cost_baseline = state.context_usage.total_cost_usd;
            state.had_tool_this_turn = false;
            // 新回合开始:中断请求已失效,允许再次按 Esc 中断。
            state.interrupt_requested = false;
            state.seen_tool_calls.clear();
            state.segment_start = 0;
            // M4:新回合开始,清掉上回合残留的工具输出流。
            state.tool_live = None;
            // v1.5:同理清掉残留的工具参数流(跨回合不该有未完成的参数预览)。
            state.tool_args.clear();
            // 正常回合清上回合残留的回合内挂起交互（approval / question / ask_user）；
            // 后台自动唤醒回合不得误杀主会话正在等待用户确认的交互条。
            if !is_background_wake {
                state.pending.clear_turn_scoped();
            }
            // v1.x fork 接线:记录本回合 turn_id。user prompt 在 emit_op 前
            // 已 push 进 history,TurnStarted 回流时二者配对,追加进
            // user_prompt_turns(与 fork_rewind overlay 的 user_prompt_indices
            // 同序,供 fork_with_history 的 up_to_turn_id 截断)。
            // background-watch 自动唤醒回合在 history 中无对应 User 项，不追加，
            // 否则后续 fork/rewind 的序号与 turn_id 会整体错位。
            state.current_turn_id = Some(turn_id);
            if !is_background_wake {
                state.user_prompt_turns.push(turn_id);
            }
        }
        UiEventKind::TurnCompleted => {
            finalize_turn(state, &mut extra);
            if !state.current_turn_is_bg_wake {
                state.pending.clear_turn_scoped();
            }
            state.current_turn_is_bg_wake = false;
        }
        UiEventKind::TurnAborted { reason } => {
            finalize_turn(state, &mut extra);
            // 中止回合无条件清全部五类挂起态（包含 plan_approval / plan_enter_request），
            // 因上游 PlanApprovalGate::cancel 不发 InteractionResolved。
            state.pending.clear_on_turn_aborted();
            state.current_turn_is_bg_wake = false;
            let notice = match reason {
                Some(r) if !r.trim().is_empty() => format!("⏹ 回合已中止: {r}"),
                _ => "⏹ 回合已中止".to_string(),
            };
            state.history.push(UiHistoryItem::Notice(notice));
        }
        UiEventKind::AgentReset {
            reason_code,
            retry_in_ms,
        } => {
            // v1.10:模型调用失败将自动重试 —— 丢弃尚未落 scrollback 的
            // 半成品(live 文本 / 流式控制器 / 思考缓冲),避免重试输出与
            // 旧输出拼接。已 drain 进滚屏的行无法撤回,用 Notice 说明作废。
            state.clear_stream();
            extra.push(Line::from(Span::styled(
                format!("⚠ 流式输出中断({reason_code}),{retry_in_ms}ms 后自动重试…"),
                Style::default().fg(Color::Yellow),
            )));
        }
        UiEventKind::AgentDelta(delta) => {
            // ── reasoning → agent 正文边界：先 flush 累积的思考成一条消息，
            // 再处理 agent delta，保证 thinking 行先于 agent 文字进 scrollback。
            extra.extend(flush_thinking(state));
            state.live.push_str(&delta);
            // 用最近一次记录的内容宽度建流（主循环宽度变化时会 sync_stream_width）。
            state.ensure_stream(state.last_stream_width.max(2) + 2);
            if let Some(stream) = state.stream.as_mut() {
                let _ = stream.push(&delta);
                // ── 逐行流式：把本次 delta 让出的「已稳定行」立刻 drain 进 scrollback。
                // 这样文字边到边显示在滚屏，而非整段堆在 live 区；live 区只剩可变 tail。
                extra.extend(stream.drain_committed_to_lines(state.last_stream_width));
                state.committed_live_len = stream.committed_source_len();
                // ── 长单行兜底：流式提交以换行为边界，不含换行的长行会一直留在
                // live 区，直到回合收尾才被 flush。回合中途堆积会让 live 区高度
                // 突增 → 底部锚定视口突增 → 上滚把刚插入 scrollback 的用户消息行
                // 卷出可见区（表现为「用户消息没上屏」）。超过阈值时补一个软换行：
                // 终端本来就会把长行按宽度折行显示，补的软换行不改可见内容，
                // 只是让稳定行能被及时提交。
                // `state.live` 与流收集器缓冲的是同一串文本，必须**同步**补，
                // 否则 `committed_live_len` 与 `state.live` 的字节偏移会错位。
                let uncommitted = state.live.len().saturating_sub(state.committed_live_len);
                if uncommitted > MAX_UNCOMMITTED_LIVE_BYTES {
                    state.live.push('\n');
                    let _ = stream.push("\n");
                    extra.extend(stream.drain_committed_to_lines(state.last_stream_width));
                    state.committed_live_len = stream.committed_source_len();
                }
            }
        }
        UiEventKind::AgentMessage(text) => {
            // 完整最终消息：先把流里已稳定的行刷进 scrollback，再落一条完整消息。
            // 非流式场景下 stream 多半为空，flush_committed 返回空数组。
            // reasoning 边界：若有累积思考，先 flush 成一条消息。
            extra.extend(flush_thinking(state));
            extra.extend(flush_committed(state));
            state.clear_stream();
            state.history.push(UiHistoryItem::Agent(text));
        }
        UiEventKind::Thinking(text) => state.live_thinking.push_str(&text),
        UiEventKind::ToolStarted {
            call_id,
            name,
            args,
        } => {
            // ── 边界 flush：工具调用开始前，把已流式稳定的文字先落 scrollback。
            // 这样 text1 → toolA → text2 在滚屏里天然按序交错，不再割裂成两块。
            // reasoning 边界：若有累积思考，先 flush 成一条消息，再 flush agent 文字。
            extra.extend(flush_thinking(state));
            extra.extend(flush_committed(state));
            state.had_tool_this_turn = true;
            // 记 call_id→name:end 事件只带 call_id，靠这里补名。
            state.tool_names.insert(call_id.clone(), name.clone());
            state.seen_tool_calls.insert(call_id.clone());
            // v1.5:整包形态兜底 —— begin 带了完整参数就先种下预览,
            // 后续若收到分片增量则以增量累积为准(分片形态的 begin 是 null)。
            if let Some(preview) = args
                .as_ref()
                .and_then(crate::views::tool_args::preview_from_complete_args)
                && !state.tool_args.iter().any(|s| s.call_id == call_id)
            {
                state.tool_args.push(crate::events::ToolArgsStream {
                    call_id,
                    tool: name,
                    raw: String::new(),
                    preview,
                    preview_dirty: false,
                });
            }
        }
        UiEventKind::ToolCompleted {
            call_id,
            output,
            error,
            elapsed_ms,
            diff,
        } => {
            state.had_tool_this_turn = true;
            // M4:该工具的 live 输出流收尾(完整输出由本条 ToolCompleted 落 scrollback)。
            if state
                .tool_live
                .as_ref()
                .is_some_and(|t| t.call_id == call_id)
            {
                state.tool_live = None;
            }
            // v1.5:该工具的参数流收尾 —— 但先把摘要取出来放进历史行
            // (live 预览此后不再需要,完整参数已随本次工具调用落 scrollback)。
            let args_summary = state
                .tool_args
                .iter_mut()
                .find(|s| s.call_id == call_id)
                .and_then(|s| {
                    s.ensure_preview_fresh();
                    crate::views::tool_args::format_args_summary(&s.preview)
                });
            state.tool_args.retain(|s| s.call_id != call_id);
            // 优先用 begin 记下的 tool_name；取不到就退化为 call_id。
            let name = state
                .tool_names
                .remove(&call_id)
                .unwrap_or_else(|| call_id.clone());
            state.seen_tool_calls.insert(call_id.clone());
            state.history.push(UiHistoryItem::ToolCall {
                name,
                output,
                error,
                elapsed_ms,
                diff,
                // v1.5:参数摘要在工具完成瞬间取快照(此刻累积的片段最全),
                // 之后 `state.tool_args` 清空,历史行仍留着这条摘要。
                args: args_summary,
            });
        }
        UiEventKind::ToolOutputDelta { call_id, delta } => {
            // M4:v1.4 工具输出流式增量 —— live 区 tail 渲染。工具名取
            // begin 记录的映射(取不到退化 call_id);tail 截到 ~4KiB。
            if !delta.is_empty()
                && let Some(tl) = state.tool_live.as_mut()
                && tl.call_id == call_id
            {
                tl.tail.push_str(&delta);
                // 摊销头部裁剪成本:超过 8KiB 高水位时一次裁回 4KiB 窗口,避免每次增量搬移字节。
                const KEEP_TAIL_BYTES: usize = 4096;
                const HIGH_WATER_BYTES: usize = 8192;
                if tl.tail.len() > HIGH_WATER_BYTES {
                    let overflow = tl.tail.len() - KEEP_TAIL_BYTES;
                    let boundary = (overflow..tl.tail.len())
                        .find(|i| tl.tail.is_char_boundary(*i))
                        .unwrap_or(tl.tail.len());
                    tl.tail.replace_range(..boundary, "");
                }
            } else if !delta.is_empty() {
                let tool = state
                    .tool_names
                    .get(&call_id)
                    .cloned()
                    .unwrap_or_else(|| call_id.clone());
                state.tool_live = Some(crate::events::ToolLiveStream {
                    call_id,
                    tool,
                    tail: delta,
                });
            }
        }
        UiEventKind::ToolArgsDelta { call_id, delta } => {
            // v1.5:工具参数流式增量 —— 模型仍在生成 tool_use 参数时逐片到达。
            // 累积原始 JSON 片段并提取人读预览,供 live 区渐进渲染。
            if !delta.is_empty() {
                // 工具名由先于参数增量到达的 ToolCallBegin 记录;
                // 取不到(理论上不会)时退化用 call_id。
                let tool = state
                    .tool_names
                    .get(&call_id)
                    .cloned()
                    .unwrap_or_else(|| call_id.clone());
                // 线性查找(call_id 已在列表里就续写,否则按首次出现序追加)。
                let idx = state
                    .tool_args
                    .iter()
                    .position(|s| s.call_id == call_id)
                    .unwrap_or_else(|| {
                        state.tool_args.push(crate::events::ToolArgsStream {
                            call_id: call_id.clone(),
                            tool,
                            raw: String::new(),
                            preview: crate::views::tool_args::ToolArgsPreview::default(),
                            preview_dirty: false,
                        });
                        state.tool_args.len() - 1
                    });
                let entry = &mut state.tool_args[idx];
                entry.raw.push_str(&delta);
                // 原始片段上限 ~64KiB,高水位 +8KiB 摊销前端 replace_range 搬移开销;
                // 并把部分 JSON 解析延迟到渲染/ToolCompleted 瞬间按需计算。
                const MAX_RAW: usize = 64 * 1024;
                const HIGH_WATER_RAW: usize = MAX_RAW + 8192;
                if entry.raw.len() > HIGH_WATER_RAW {
                    let cut = entry.raw.len() - MAX_RAW;
                    let boundary = (cut..entry.raw.len())
                        .find(|i| entry.raw.is_char_boundary(*i))
                        .unwrap_or(entry.raw.len());
                    entry.raw.replace_range(..boundary, "");
                }
                entry.preview_dirty = true;
            }
        }
        UiEventKind::ConfigReloaded {
            config,
            sections_changed,
            plugin_commands,
        } => {
            // 热重载后界面持有的 config 必须一起换掉 —— 否则 `/model` 等
            // 依赖配置的路径仍按旧值解析(「已重载」只是提示,行为没变)。
            state.zhuye_config = Some(*config);
            crate::term::terminal::refresh_screen_reader_cache();
            if let Some(cmds) = plugin_commands {
                let entries = cmds
                    .into_iter()
                    .map(|(name, description)| {
                        crate::tui_core::bottom_pane::slash_commands::PluginCommandEntry {
                            name,
                            description,
                        }
                    })
                    .collect();
                state.composer.set_plugin_commands(entries);
            }
            let changed = if sections_changed.is_empty() {
                "(无)".to_string()
            } else {
                sections_changed.join(", ")
            };
            state.history.push(UiHistoryItem::Notice(format!(
                "🔄 配置已重载· 变更段: {changed}"
            )));
        }
        UiEventKind::Error(text) => state.history.push(UiHistoryItem::Error(text)),
        UiEventKind::PlanReady {
            plan_id,
            markdown,
            path,
        } => {
            // PlanReady 不能重复 push:plan 正文已由 PlanDraftUpdated 进入对话流。
            // 用 upsert 就地更新最近一条 Plan(若最后一条恰是 Plan),否则追加。
            upsert_plan_history(state, markdown.clone());
            // 任务摘要：优先沿用之前 PlanRequest 留下的 task；取不到就退化为 plan 首行。
            let task = markdown
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("(plan)")
                .trim()
                .to_string();
            state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
                plan_id, task, markdown, path,
            ));
        }
        UiEventKind::PlanRequest { plan_id, task } => {
            // 进入 plan 模式的确认条:记录 task 供 PlanReady 摘要复用,
            // 并打开 plan_enter_request 让用户 1/3/Esc 确认。同时给一条
            // notice 让 scrollback 也有记录(overlay 关闭后仍可回看)。
            state
                .history
                .push(UiHistoryItem::Notice(format!("Plan request: {task}")));
            state.pending.plan_enter_request =
                Some(crate::events::PlanEnterRequestState { plan_id, task });
        }
        UiEventKind::PlanApproved { plan_id: _ } => {
            state.pending.plan_approval = None;
            state.history.push(UiHistoryItem::Notice(
                "✓ Plan approved — switching to execution mode.".into(),
            ));
        }
        UiEventKind::PlanRejected { plan_id: _, reason } => {
            state.pending.plan_approval = None;
            // 进入确认条也可能因 Revise 被回退 —— 同步清掉,避免残留。
            state.pending.plan_enter_request = None;
            let msg = match reason {
                Some(r) if !r.trim().is_empty() => {
                    format!("↻ Plan needs revision: {r}")
                }
                _ => "↻ Plan revised — staying in plan mode.".to_string(),
            };
            state.history.push(UiHistoryItem::Notice(msg));
        }
        // v1.x Plan mode 草稿预览:agent 写盘 plan markdown 后即时推到对话流,
        // **不**触发 approval modal。多次事件即多次覆盖式刷新。
        // 复用 UiHistoryItem::Plan 让 ProposedPlanCell 渲染(与 PlanReady 一致),
        // 但通过 Notice 前缀标识"草稿"以区分最终审批版。
        UiEventKind::PlanDraftUpdated {
            markdown,
            path: _,
            draft_id: _,
        } => {
            // 实时草稿预览:每次写盘就地更新最近一条 Plan,避免堆积重复条目。
            upsert_plan_history(state, markdown);
        }
        UiEventKind::PermissionModeChanged { from: _, to } => {
            state.permission_mode = to;
            // 模式切换后清理进/出 plan 的待决确认条与审批条，避免残留。
            state.pending.clear_on_mode_change();
            // 模式变化已由 statusline 的 render_identity_line 实时显示，
            // 不再向聊天记录推送 "Mode: X → Y" 通知，避免消息堆积。
        }
        UiEventKind::Notice(text) => state.history.push(UiHistoryItem::Notice(text)),
        UiEventKind::SubagentProgress {
            child_id,
            role,
            text,
        } => {
            // F49:① 按子代理聚合最近输出(/split 快照分屏数据源)。
            state.split_feeds.push_progress(&child_id, &role, &text);
            // ② 主流程显示保持不变:仍以 Notice 行进对话流(此前
            // SubagentProgress 在 conversion 层直接扁平化为同款文本)。
            state
                .history
                .push(UiHistoryItem::Notice(format!("[子代理 {role}] {text}")));
        }
        UiEventKind::ApprovalNeeded {
            id,
            summary,
            kind,
            source_role,
            source_session_id,
        } => {
            state.pending.approval = Some(PendingApproval {
                id,
                summary,
                kind,
                source_role,
                source_session_id,
            });
        }
        UiEventKind::QuestionAsked {
            request_id,
            questions,
        } => {
            // 问题进对话流留痕(纯文本),面板状态另存(agent 阻塞等待回执)。
            let n = questions.len();
            let preview = questions
                .first()
                .map(|q| q.question.clone())
                .unwrap_or_default();
            state.history.push(UiHistoryItem::Notice(if n == 1 {
                format!("❓ {preview}")
            } else {
                format!("❓ agent 提了 {n} 个问题: {preview}")
            }));
            state.pending.question = Some(crate::events::QuestionPromptState::new(
                request_id, questions,
            ));
        }
        UiEventKind::AskUserRequested {
            request_id,
            prompt,
            secret,
        } => {
            state.history.push(UiHistoryItem::Notice(format!(
                "❓ agent 等待输入:{}(在下方输入后回车回答,Esc 取消)",
                if secret {
                    "<敏感信息已隐藏>"
                } else {
                    &prompt
                }
            )));
            state.pending.ask_user = Some(crate::events::AskUserPendingState {
                request_id,
                prompt,
                secret,
            });
        }
        UiEventKind::McpElicitationRequested {
            request_id,
            server,
            message,
            kind,
        } => {
            let notice = match &kind {
                zhuye_protocol::McpElicitationKind::Form { fields } => format!(
                    "🔌 MCP「{server}」请求填写表单: {message}（{} 项，按 Esc 取消）",
                    fields.len()
                ),
                zhuye_protocol::McpElicitationKind::Link { url } => format!(
                    "🔌 MCP「{server}」请求链接授权: {message}（{url}；y/Enter 接受，d 拒绝，Esc 取消）"
                ),
            };
            state.history.push(UiHistoryItem::Notice(notice));
            state.pending.mcp_elicitation = Some(crate::events::McpElicitationPendingState {
                request_id,
                server,
                message,
                kind,
                current_field: 0,
                answers: serde_json::Map::new(),
            });
        }
        UiEventKind::InteractionResolved {
            request_id,
            kind,
            outcome,
        } => {
            // v1.12:挂起交互已了结 —— 无条件清理本地挂起投影(引擎是权威事实)。
            state.pending.resolve_by_id(&request_id);
            // 非应答结局:引擎 fail-closed 或通道级了结,用户需要知道弹条
            // 为何消失(否则「没批准怎么继续跑了」无从解释)。Answered 是
            // 用户显式决策,对话流里已有结果,静默即可。
            if outcome != zhuye_protocol::InteractionOutcome::Answered {
                let reason = match outcome {
                    zhuye_protocol::InteractionOutcome::Expired => "已过期(fail-closed 拒绝)",
                    zhuye_protocol::InteractionOutcome::Cancelled => "已取消",
                    zhuye_protocol::InteractionOutcome::Interrupted => "已随回合中断",
                    zhuye_protocol::InteractionOutcome::ChannelClosed => "因通道关闭被丢弃",
                    // 上方已排除;match 需穷尽。
                    zhuye_protocol::InteractionOutcome::Answered => "已应答",
                };
                let what = match &kind {
                    zhuye_protocol::InteractionKind::Tool { tool_name } => {
                        format!("工具审批({tool_name})")
                    }
                    zhuye_protocol::InteractionKind::Hook { hook_name } => {
                        format!("hook 审批({hook_name})")
                    }
                    zhuye_protocol::InteractionKind::Question => "结构化问答".to_string(),
                    zhuye_protocol::InteractionKind::AskUser => "自由文本询问".to_string(),
                    zhuye_protocol::InteractionKind::Plan { .. } => "plan 审批".to_string(),
                    zhuye_protocol::InteractionKind::McpElicitation { server } => {
                        format!("MCP 交互({server})")
                    }
                };
                state
                    .history
                    .push(UiHistoryItem::Notice(format!("⚠ {what}{reason}")));
            }
        }
        UiEventKind::ContextComposition { categories } => {
            // v1.12:只存数据面,/status 渲染分解;不发 Notice(见变体注释)。
            state.context_usage.composition = categories;
        }
        UiEventKind::ContextWindowConfigured { window_size, model } => {
            state.context_usage.window_size = window_size;
            // 从 SessionConfigured 提取的模型名优先于环境变量。
            if let Some(m) = model {
                state.status_model = Some(m);
            }
        }
        UiEventKind::TokenCount {
            input_tokens,
            cached_tokens,
            cost_usd,
            model,
        } => {
            state.context_usage.last_input_tokens = Some(input_tokens);
            state.context_usage.last_cached_tokens = Some(cached_tokens);
            // v1.x:模型级统计 —— 记录实际命中的模型 spec,并按模型累计
            // 调用次数与 input token(供 HUD 与 `/status` 展示用量分布)。
            if let Some(spec) = model.as_deref() {
                state.context_usage.last_model = Some(spec.to_string());
                state
                    .context_usage
                    .record_model_call(Some(spec), input_tokens);
            }
            // 累加 cost:把最近一次调用成本叠加到总成本。
            if let Some(cost) = cost_usd {
                let total = state.context_usage.total_cost_usd.unwrap_or(0.0) + cost;
                state.context_usage.total_cost_usd = Some(total);
            }
        }
        UiEventKind::PlanStep {
            index,
            total,
            status,
            title,
        } => {
            // 按 index 就地更新或追加;total 仅用于裁剪过长(通常不裁)。
            let title = title.unwrap_or_else(|| format!("step {}", index + 1));
            let _ = total;
            if let Some(slot) = state.plan_steps.iter_mut().find(|s| s.index == index) {
                slot.status = status;
                slot.title = title;
            } else {
                state.plan_steps.push(crate::events::PlanStep {
                    index,
                    status,
                    title,
                });
                state.plan_steps.sort_by_key(|s| s.index);
            }
        }
        UiEventKind::CollabStarted { id, participants } => {
            // 每个参与者记一个 Running agent(id 用 collab id + 名)。
            for p in &participants {
                let aid = format!("{}::{}", id, p);
                if let Some(a) = state.agents.iter_mut().find(|a| a.id == aid) {
                    a.status = crate::events::AgentStatus::Running;
                } else {
                    state.agents.push(crate::events::AgentEntry {
                        id: aid,
                        status: crate::events::AgentStatus::Running,
                        label: p.clone(),
                    });
                }
            }
        }
        UiEventKind::CollabFinished { id, outcome, .. } => {
            let _ = outcome;
            // 把该 collab 的所有 agent 标 Done。
            for a in state.agents.iter_mut() {
                if a.id.starts_with(&format!("{id}::")) {
                    a.status = crate::events::AgentStatus::Done;
                }
            }
        }
        // MCP 生命周期:upsert 连接态快照供 /mcp overlay,同时推 Notice 让用户
        // 在对话流里看到外部服务上线/失败。二者互补,不重复渲染。
        UiEventKind::McpServerStarted { server, tool_names } => {
            McpServerView::upsert(
                &mut state.mcp_servers,
                McpServerView {
                    name: server.clone(),
                    connected: true,
                    tool_names: tool_names.clone(),
                    error: None,
                    will_retry: false,
                },
            );
            state.history.push(UiHistoryItem::Notice(format!(
                "MCP server '{}' started ({} tools)",
                server,
                tool_names.len()
            )));
        }
        UiEventKind::McpServerFailed {
            server,
            error,
            will_retry,
        } => {
            McpServerView::upsert(
                &mut state.mcp_servers,
                McpServerView {
                    name: server.clone(),
                    connected: false,
                    tool_names: Vec::new(),
                    error: Some(error.clone()),
                    will_retry,
                },
            );
            state.history.push(UiHistoryItem::Notice(format!(
                "MCP server '{}' failed: {}{}",
                server,
                error,
                if will_retry { " (will retry)" } else { "" }
            )));
        }
        UiEventKind::SubagentStatusUpdate { children } => {
            // v1.4 查询通道:按 child_id upsert /tasks 的 agents 列表。
            // label 汇总 role / 在跑工具 / 迭代数 / token,终态标 Done。
            // F49:同步 upsert /split 快照分屏的子代理注册表(QuerySubagents
            // 应答投影 —— subagent_registry 快照的 CLI 消费处)。
            state.split_feeds.apply_status(&children);
            for c in &children {
                let status = if c.running {
                    crate::events::AgentStatus::Running
                } else {
                    crate::events::AgentStatus::Done
                };
                let label = match &c.current_tool {
                    Some(tool) => format!(
                        "{} · {tool} · {} iters · {} tok",
                        c.role, c.iteration, c.total_tokens
                    ),
                    None => format!(
                        "{} · {} iters · {} tok",
                        c.role, c.iteration, c.total_tokens
                    ),
                };
                if let Some(a) = state.agents.iter_mut().find(|a| a.id == c.id) {
                    a.status = status;
                    a.label = label;
                } else {
                    state.agents.push(crate::events::AgentEntry {
                        id: c.id.clone(),
                        status,
                        label,
                    });
                }
            }
        }
        UiEventKind::BackgroundTaskUpdated {
            task_id,
            kind,
            command,
            status,
            exit_code,
            elapsed_ms,
            output_preview,
            auto_wake,
        } => {
            if let Some(notice) = format_background_task_notice(
                &task_id,
                &kind,
                &command,
                status,
                exit_code,
                elapsed_ms,
                output_preview.as_deref(),
                auto_wake,
            ) {
                state.history.push(UiHistoryItem::Notice(notice));
            }
            let view = crate::events::BackgroundTaskView {
                task_id: task_id.clone(),
                kind,
                command,
                status,
                exit_code,
                elapsed_ms,
                output_preview,
                auto_wake,
            };
            if let Some(slot) = state.bg_tasks.iter_mut().find(|t| t.task_id == task_id) {
                *slot = view;
            } else {
                state.bg_tasks.push(view);
            }
        }
        UiEventKind::PluginsConfigured(caps) => {
            // 握手/重载态插件快照仅刷新 UiState，避免启动首屏刷入冗余 Notice。
            state.plugin_capabilities = Some(caps);
        }
        UiEventKind::PluginState(caps) => {
            let active = if caps.active_plugins.is_empty() {
                "(none)".to_string()
            } else {
                caps.active_plugins.join(", ")
            };
            let disabled = if caps.disabled_plugins.is_empty() {
                "(none)".to_string()
            } else {
                caps.disabled_plugins.join(", ")
            };
            let profile = if caps.profile.is_empty() {
                "standard"
            } else {
                caps.profile.as_str()
            };
            state.history.push(UiHistoryItem::Notice(format!(
                "🔌 插件状态 · profile={profile} · active: {active} · disabled: {disabled}"
            )));
            state.plugin_capabilities = Some(caps);
        }
    }
    extra
}

/// 回合收尾共用归约：flush 未落滚屏的流式思考/正文、记入分隔符并重置回合内字段。
fn finalize_turn(state: &mut UiState, extra: &mut Vec<Line<'static>>) {
    state.busy = false;
    extra.extend(flush_thinking(state));
    if let Some(stream) = state.stream.as_mut() {
        let (lines, _source) = stream.finalize_to_lines(state.last_stream_width);
        extra.extend(lines);
        push_segment(state, state.segment_start, state.live.len());
    } else if !state.live.is_empty() {
        push_segment(state, state.segment_start, state.live.len());
    }
    state.clear_stream();
    if state.had_tool_this_turn {
        let elapsed_secs = state
            .turn_started_at
            .map(|t| t.elapsed().as_secs())
            .filter(|s| *s > 0);
        let turn_cost = match (state.context_usage.total_cost_usd, state.turn_cost_baseline) {
            (Some(total), Some(base)) if total >= base => Some(total - base),
            (Some(total), None) => Some(total),
            _ => None,
        };
        state.history.push(UiHistoryItem::Separator {
            elapsed_secs,
            had_work: true,
            turn_cost,
        });
    }
    state.turn_started_at = None;
    state.turn_cost_baseline = None;
    state.had_tool_this_turn = false;
    state.interrupt_requested = false;
    state.seen_tool_calls.clear();
}

/// 将后台任务状态更新格式化为人读 Notice（`Pending` 瞬态静默，避免与紧随的 `Running` 重复）。
#[allow(clippy::too_many_arguments)]
fn format_background_task_notice(
    task_id: &str,
    kind: &str,
    command: &str,
    status: crate::events::BgTaskStatus,
    exit_code: Option<i32>,
    elapsed_ms: u64,
    output_preview: Option<&str>,
    auto_wake: bool,
) -> Option<String> {
    use crate::events::BgTaskStatus;
    let cmd_short =
        crate::views::interaction_widgets::truncate_line(&command.replace('\n', " "), 80);
    let exit_str = exit_code.map(|c| format!("exit={c}, ")).unwrap_or_default();
    let wake_note = if auto_wake { " · 将自动唤醒" } else { "" };
    let preview_note = output_preview
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .map(|s| {
            format!(
                " | {}",
                crate::views::interaction_widgets::truncate_line(&s, 100)
            )
        })
        .unwrap_or_default();
    match status {
        BgTaskStatus::Pending => None,
        BgTaskStatus::Running => Some(format!(
            "⏳ 后台任务启动 [{task_id}] ({kind}) · {cmd_short}"
        )),
        BgTaskStatus::Completed => Some(format!(
            "✓ 后台任务完成 [{task_id}] ({exit_str}{elapsed_ms}ms{wake_note}): {cmd_short}{preview_note}"
        )),
        BgTaskStatus::Failed => Some(format!(
            "✗ 后台任务失败 [{task_id}] ({exit_str}{elapsed_ms}ms{wake_note}): {cmd_short}{preview_note}"
        )),
        BgTaskStatus::Killed => Some(format!(
            "🛑 后台任务已终止 [{task_id}] ({elapsed_ms}ms): {cmd_short}"
        )),
    }
}

/// 把 plan markdown upsert 进对话流：若历史中已存在 `Plan` 条目（来自
/// 草稿写盘或早先的 PlanReady），则就地覆盖**最近一条**，避免同一 plan
/// 在 scrollback 中重复显示；否则（LLM 跳过 PlanWrite 直接 ExitPlanMode）
/// 追加新条目兜底。
///
/// 空 markdown 直接忽略，不产生空条目。
fn upsert_plan_history(state: &mut UiState, markdown: String) {
    if markdown.trim().is_empty() {
        return;
    }
    if let Some(slot) = state
        .history
        .iter_mut()
        .rev()
        .find(|h| matches!(h, UiHistoryItem::Plan(_)))
    {
        *slot = UiHistoryItem::Plan(markdown);
        state.history_epoch = state.history_epoch.wrapping_add(1);
    } else {
        state.history.push(UiHistoryItem::Plan(markdown));
    }
}

/// 在边界（agent 正文 / 工具调用 / 回合结束）flush 累积的 reasoning。
///
/// 把 `state.live_thinking` 整段渲染成 thinking 行返回（供主循环写进 scrollback），
/// 同时把原文记成一条 `StreamedThinking` 入 `history` 供 transcript overlay 取用。
/// `history_tail` 渲染滚屏时跳过 `StreamedThinking`（行已通过返回值插入），避免双份。
///
/// 与 `flush_committed` 对称：前者处理 reasoning 的整段 flush，后者处理 agent 文字
/// 的逐行 drain。两者在同一个边界事件里按 `flush_thinking → flush_committed` 顺序
/// 调用，保证 thinking 行先于 agent 文字进 scrollback。
///
/// `show_thinking == false` 时（`/think` 关闭思考显示），不渲染行也不入 history，
/// 仅清空 buffer —— 修复 `/think` 命令长期只切字段不生效的问题。
fn flush_thinking(state: &mut UiState) -> Vec<Line<'static>> {
    if state.live_thinking.is_empty() {
        return Vec::new();
    }
    let text = std::mem::take(&mut state.live_thinking);
    if !state.show_thinking {
        return Vec::new();
    }
    state
        .history
        .push(UiHistoryItem::StreamedThinking(text.clone()));
    let cell = crate::history_render::cells::thinking_cell(text);
    cell.display_lines(state.last_stream_width)
}

/// 在 tool 调用边界 flush 流式：把已稳定行 drain 成 `Vec<Line>`（返回给主循环写进
/// scrollback），并**把上一个边界以来累积的原文记成一条 `StreamedAgent`** 入
/// `history`，供 transcript / `/copy` 等 overlay 取用，再把片段起点推进到当前提交边界。
///
/// 滚屏里文字逐行插入、与工具按真实顺序交错；overlay 拿到的是按 tool 切片的完整原文。
/// `history_tail` 渲染滚屏时跳过 `StreamedAgent`（行已流式插入），避免双份。
/// 无 stream 或本段无内容时返回空数组、不 push。
fn flush_committed(state: &mut UiState) -> Vec<Line<'static>> {
    let start = state.segment_start;
    if let Some(stream) = state.stream.as_mut() {
        let lines = stream.drain_committed_to_lines(state.last_stream_width);
        let new_committed = stream.committed_source_len();
        state.committed_live_len = new_committed;
        // 记录本段（上一个边界 → 当前提交边界）原文为 StreamedAgent。
        push_segment(state, start, new_committed);
        lines
    } else {
        // 无 stream：仍尝试把直接赋值的 live 整段记一条（兼容旧路径）。
        push_segment(state, start, state.live.len());
        Vec::new()
    }
}

/// 把 `state.live[start..end]` 作为一条 `StreamedAgent` 入 history（非空才 push），
/// 并把 `segment_start` 推进到 `end`。
fn push_segment(state: &mut UiState, start: usize, end: usize) {
    if end <= start {
        state.segment_start = end;
        return;
    }
    if let Some(seg) = state.live.get(start..end)
        && !seg.trim().is_empty()
    {
        state
            .history
            .push(UiHistoryItem::StreamedAgent(seg.to_string()));
    }
    state.segment_start = end;
}

pub fn render_history_item(item: &UiHistoryItem, width: u16) -> Vec<Line<'static>> {
    history_render::render_history_item(item, width)
}

/// 将额外行写入 scrollback（预留 stream stable 扩展点）。
pub fn flush_stream_lines<B: Backend + Write>(
    terminal: &mut ZhuyeTerminal<B>,
    lines: Vec<Line<'static>>,
) -> std::io::Result<()> {
    if lines.is_empty() {
        return Ok(());
    }
    insert_history_lines(terminal, lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// v0.1.20 回归:长单行(无换行)回复不应一直留在 live 区。
    ///
    /// 流式提交以换行为边界,不含换行的长行会堆在 live 区直到回合收尾。
    /// 回合中途堆积 → live 区高度突增 → 底部锚定视口突增 → 上滚把刚插入
    /// scrollback 的用户消息行卷出可见区(功能层表现为「用户消息没上屏」)。
    /// 超过 `MAX_UNCOMMITTED_LIVE_BYTES` 时补软换行让稳定行及时提交。
    #[test]
    fn long_single_line_delta_is_committed_instead_of_piling_up_in_live_region() {
        let mut state = UiState::default();
        state.last_stream_width = 80;
        // 一条 4KB 的单行回复(分多次 delta 到达,与真实流式一致)。
        let chunk = "x".repeat(512);
        for _ in 0..8 {
            let _ = apply_event(
                &mut state,
                UiEvent {
                    kind: UiEventKind::AgentDelta(chunk.clone()),
                },
            );
        }
        let uncommitted = state.live.len().saturating_sub(state.committed_live_len);
        assert!(
            uncommitted <= MAX_UNCOMMITTED_LIVE_BYTES,
            "未提交的 live 尾巴应被上限约束,实际 {uncommitted} 字节"
        );
        assert!(
            state.committed_live_len > 0,
            "长单行应被切成稳定行提交进 scrollback"
        );
    }

    #[test]
    fn trim_history_keeps_tail_cursor_consistent() {
        // history_tail 是主循环「已刷进 scrollback 的游标」,按 history 下标
        // 寻址。从前端裁剪必须同步下调它,否则游标指错位 —— 表现为 scrollback
        // 重复渲染或漏渲染。
        let mut history: Vec<UiHistoryItem> = (0..MAX_HISTORY_ENTRIES + 100)
            .map(|i| UiHistoryItem::Notice(format!("n{i}")))
            .collect();
        let mut tail = history.len(); // 全部已刷
        trim_history(&mut history, &mut tail);
        assert_eq!(history.len(), MAX_HISTORY_ENTRIES);
        assert_eq!(tail, MAX_HISTORY_ENTRIES, "游标应同步下调");
        // 游标不得越过末尾(否则 while 循环会立刻越界)。
        assert!(tail <= history.len());

        // 未刷完的部分也要正确保留相对位置。
        let mut history2: Vec<UiHistoryItem> = (0..MAX_HISTORY_ENTRIES + 100)
            .map(|i| UiHistoryItem::Notice(format!("n{i}")))
            .collect();
        let mut tail2 = 10usize;
        trim_history(&mut history2, &mut tail2);
        assert_eq!(tail2, 0, "丢弃 100 条后原第 10 项已不在窗口内");
        assert_eq!(history2.len(), MAX_HISTORY_ENTRIES);
        // 保留的是最新的窗口。
        assert!(
            matches!(&history2[MAX_HISTORY_ENTRIES - 1], UiHistoryItem::Notice(t) if t == "n5099")
        );
    }

    #[test]
    fn trim_history_is_noop_below_cap() {
        let mut history = vec![UiHistoryItem::Notice("a".into())];
        let mut tail = 1usize;
        trim_history(&mut history, &mut tail);
        assert_eq!(history.len(), 1);
        assert_eq!(tail, 1, "未超上限时不得动游标");
    }

    #[test]
    fn agent_replies_in_order_merges_consecutive_streamed_segments() {
        // 正常(流式)路径:一条回复被边界 flush 拆成多个连续 StreamedAgent 片段,
        // 必须合并为一条;中间隔了别的条目则视为新回复。
        let history = vec![
            UiHistoryItem::User("q1".into()),
            UiHistoryItem::StreamedAgent("hello ".into()),
            UiHistoryItem::StreamedAgent("world".into()),
            UiHistoryItem::ToolCall {
                name: "read".into(),
                output: "ok".into(),
                error: false,
                elapsed_ms: 12,
                diff: None,
                args: None,
            },
            UiHistoryItem::StreamedAgent("after tool".into()),
            UiHistoryItem::User("q2".into()),
            UiHistoryItem::Agent("resumed reply".into()),
        ];
        assert_eq!(
            agent_replies_in_order(&history),
            vec![
                "hello world".to_string(),
                "after tool".to_string(),
                "resumed reply".to_string(),
            ]
        );
    }

    #[test]
    fn mcp_lifecycle_upserts_connection_snapshot() {
        // 回归:/mcp overlay 曾硬编码一份假服务器列表。现在它读 state.mcp_servers,
        // 由这两个事件真实 upsert 而成 —— 没连上就必须是空的。
        let mut state = UiState::default();
        assert!(state.mcp_servers.is_empty(), "初始无 MCP 连接");

        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::McpServerStarted {
                    server: "ctx7".into(),
                    tool_names: vec!["ctx7__search".into()],
                },
            },
        );
        assert_eq!(state.mcp_servers.len(), 1);
        assert!(state.mcp_servers[0].connected);
        assert_eq!(state.mcp_servers[0].tool_names, vec!["ctx7__search"]);

        // 同名 server 的失败事件覆盖先前的成功态(重连失败场景)。
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::McpServerFailed {
                    server: "ctx7".into(),
                    error: "connection refused".into(),
                    will_retry: true,
                },
            },
        );
        assert_eq!(state.mcp_servers.len(), 1);
        assert!(!state.mcp_servers[0].connected);
        assert!(state.mcp_servers[0].will_retry);
        assert_eq!(
            state.mcp_servers[0].error.as_deref(),
            Some("connection refused")
        );
    }

    // ── reasoning 流式累积测试 ──────────────────────────────────────────

    /// 辅助：构造 UiEvent。
    fn ev(kind: UiEventKind) -> UiEvent {
        UiEvent { kind }
    }

    /// 辅助：提取 history 中所有 StreamedThinking 的原文。
    fn streamed_thinking_segments(state: &UiState) -> Vec<String> {
        state
            .history
            .iter()
            .filter_map(|h| match h {
                UiHistoryItem::StreamedThinking(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn thinking_delta_accumulates_into_single_cell() {
        let mut state = UiState::default();
        // 三个 reasoning delta 累积，不直接 push history
        apply_event(&mut state, ev(UiEventKind::Thinking("The ".into())));
        apply_event(&mut state, ev(UiEventKind::Thinking("user ".into())));
        apply_event(&mut state, ev(UiEventKind::Thinking("wants".into())));

        // 累积期间 history 不应有任何 Thinking/StreamedThinking
        assert!(
            state.history.iter().all(|h| !matches!(
                h,
                UiHistoryItem::Thinking(_) | UiHistoryItem::StreamedThinking(_)
            )),
            "累积期间不应 push thinking cell"
        );
        assert_eq!(state.live_thinking, "The user wants");

        // TurnCompleted 触发 flush
        apply_event(&mut state, ev(UiEventKind::TurnCompleted));

        // 应恰好一条 StreamedThinking，内容是拼接全文
        let segments = streamed_thinking_segments(&state);
        assert_eq!(segments, vec!["The user wants".to_string()]);
        // buffer 已清空
        assert!(state.live_thinking.is_empty());
    }

    #[test]
    fn thinking_flushes_at_agent_delta_boundary() {
        let mut state = UiState::default();
        apply_event(&mut state, ev(UiEventKind::Thinking("a".into())));
        apply_event(&mut state, ev(UiEventKind::Thinking("b".into())));

        // AgentDelta 触发 thinking flush（返回 thinking 行），再处理 agent delta
        let lines = apply_event(&mut state, ev(UiEventKind::AgentDelta("x".into())));

        // 返回的行应包含 thinking 渲染（… ab）
        let text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.as_ref().to_string())
            .collect();
        assert!(
            text.contains("… ab"),
            "thinking 行应在 AgentDelta 返回值中（顺序保证）: {text}"
        );

        // history 应有一条 StreamedThinking("ab")
        assert_eq!(streamed_thinking_segments(&state), vec!["ab".to_string()]);
        // agent delta 已累积到 live
        assert_eq!(state.live, "x");
        // thinking buffer 已清空
        assert!(state.live_thinking.is_empty());
    }

    #[test]
    fn thinking_flushes_at_tool_started_boundary() {
        let mut state = UiState::default();
        // 第一段 reasoning
        apply_event(&mut state, ev(UiEventKind::Thinking("first".into())));
        apply_event(
            &mut state,
            ev(UiEventKind::ToolStarted {
                call_id: "c1".into(),
                name: "Bash".into(),
                args: None,
            }),
        );
        // 第二段 reasoning
        apply_event(&mut state, ev(UiEventKind::Thinking("second".into())));
        apply_event(&mut state, ev(UiEventKind::TurnCompleted));

        // 应两条独立 StreamedThinking（每段独立成条）
        assert_eq!(
            streamed_thinking_segments(&state),
            vec!["first".to_string(), "second".to_string()]
        );
    }

    #[test]
    fn show_thinking_false_drops_thinking() {
        let mut state = UiState::default();
        state.show_thinking = false;

        apply_event(&mut state, ev(UiEventKind::Thinking("hidden".into())));
        let lines = apply_event(&mut state, ev(UiEventKind::TurnCompleted));

        // 不 push history
        assert!(
            state
                .history
                .iter()
                .all(|h| !matches!(h, UiHistoryItem::StreamedThinking(_))),
            "show_thinking=false 时不应 push StreamedThinking"
        );
        // 返回空行（flush_thinking 返回空 Vec）
        assert!(
            lines.is_empty(),
            "show_thinking=false 时不应返回 thinking 行"
        );
        // buffer 仍清空（即使不渲染也清空，避免下一段混入）
        assert!(state.live_thinking.is_empty());
    }

    // ── v1.x Plan mode 草稿预览 ──────────────────────────────────────────

    #[test]
    fn plan_draft_updated_pushes_plan_to_history() {
        let mut state = UiState::default();

        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanDraftUpdated {
                    draft_id: "refactor".into(),
                    markdown: "# Plan\n1. step one\n2. step two".into(),
                    path: None,
                },
            },
        );

        // PlanDraftUpdated 应把 plan markdown 推到 history 的 Plan item 里。
        let plan_items: Vec<_> = state
            .history
            .iter()
            .filter_map(|h| match h {
                UiHistoryItem::Plan(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(plan_items.len(), 1, "应有 1 条 Plan history");
        assert!(
            plan_items[0].contains("step one"),
            "plan 内容应包含 step one: {:?}",
            plan_items[0]
        );

        // PlanDraftUpdated **不**应打开 approval modal —— 与 PlanReady 区分。
        assert!(
            state.pending.plan_approval.is_none(),
            "PlanDraftUpdated 不应打开 approval modal"
        );
    }

    #[test]
    fn plan_draft_updated_empty_markdown_pushes_nothing() {
        let mut state = UiState::default();

        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanDraftUpdated {
                    draft_id: "x".into(),
                    markdown: "  \n  ".into(),
                    path: None,
                },
            },
        );

        // 空白 markdown 不应 push 到 history。
        let plan_items: usize = state
            .history
            .iter()
            .filter(|h| matches!(h, UiHistoryItem::Plan(_)))
            .count();
        assert_eq!(plan_items, 0, "空白 markdown 不应生成 Plan item");
    }

    #[test]
    fn plan_draft_updated_upserts_single_plan_item() {
        let mut state = UiState::default();

        // 第一次草稿
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanDraftUpdated {
                    draft_id: "refactor".into(),
                    markdown: "# Plan\n1. step one".into(),
                    path: None,
                },
            },
        );

        // 第二次迭代(覆盖式更新,同 draft_id)
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::PlanDraftUpdated {
                    draft_id: "refactor".into(),
                    markdown: "# Plan\n1. step one\n2. step two".into(),
                    path: None,
                },
            },
        );

        // 多次写盘应**就地覆盖**最近一条 Plan,避免同一 plan 在 scrollback 重复。
        let plan_items: usize = state
            .history
            .iter()
            .filter(|h| matches!(h, UiHistoryItem::Plan(_)))
            .count();
        assert_eq!(plan_items, 1, "多次 PlanDraftUpdated 应保持单条 Plan item");
        // 内容应是最新一次写盘的版本。
        let last = state
            .history
            .iter()
            .find(|h| matches!(h, UiHistoryItem::Plan(_)));
        assert_eq!(
            last.map(|h| match h {
                UiHistoryItem::Plan(m) => m.clone(),
                _ => String::new(),
            }),
            Some("# Plan\n1. step one\n2. step two".to_string()),
            "Plan 内容应是最新草稿版"
        );
    }

    #[test]
    fn interrupt_requested_resets_on_turn_boundaries() {
        let mut state = UiState::default();

        // 回合开始:标记应复位(允许首次中断)。
        state.interrupt_requested = true;
        apply_event(
            &mut state,
            ev(UiEventKind::TurnStarted {
                turn_id: zhuye_protocol::TurnId::new(),
                is_background_wake: false,
            }),
        );
        assert!(
            !state.interrupt_requested,
            "回合开始应复位中断标记,允许再次按 Esc 中断"
        );

        // 发出中断请求(键位处理置位)后,回合收尾应复位。
        state.interrupt_requested = true;
        apply_event(&mut state, ev(UiEventKind::TurnCompleted));
        assert!(
            !state.interrupt_requested,
            "回合收尾(TurnCompleted 兼收 TurnAborted)应复位中断标记"
        );
    }

    // ── v1.12:挂起交互了结(InteractionResolved)与上下文组成 ──

    use zhuye_protocol::{InteractionKind, InteractionOutcome};

    /// 挂起交互按 id 精确清理:只清配对的那一个,其余挂起态不受牵连。
    #[test]
    fn interaction_resolved_clears_only_matching_pending_states() {
        let mut state = UiState::default();
        state.pending.approval = Some(PendingApproval {
            id: "req-a".into(),
            summary: "bash".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "bash".into(),
                args: serde_json::json!({"cmd": "ls"}),
            },
            source_role: None,
            source_session_id: None,
        });
        state.pending.question = Some(crate::events::QuestionPromptState::new(
            "req-b".into(),
            vec![zhuye_protocol::Question {
                header: "Q".into(),
                question: "q?".into(),
                options: vec![],
                multi_select: false,
            }],
        ));

        apply_event(
            &mut state,
            ev(UiEventKind::InteractionResolved {
                request_id: "req-a".into(),
                kind: InteractionKind::Tool {
                    tool_name: "bash".into(),
                },
                outcome: InteractionOutcome::Expired,
            }),
        );
        assert!(
            state.pending.approval.is_none(),
            "配对 id 的审批弹条必须清理"
        );
        assert!(state.pending.question.is_some(), "不配对的问答面板不得误伤");
    }

    /// plan 类别的 request_id 即 plan_id:plan 审批条与进入确认条同清。
    #[test]
    fn interaction_resolved_plan_clears_both_plan_states() {
        let mut state = UiState::default();
        state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
            "plan-1".into(),
            "task".into(),
            "# plan".into(),
            None,
        ));
        state.pending.plan_enter_request = Some(crate::events::PlanEnterRequestState {
            plan_id: "plan-1".into(),
            task: "task".into(),
        });

        apply_event(
            &mut state,
            ev(UiEventKind::InteractionResolved {
                request_id: "plan-1".into(),
                kind: InteractionKind::Plan {
                    plan_id: "plan-1".into(),
                },
                outcome: InteractionOutcome::Cancelled,
            }),
        );
        assert!(state.pending.plan_approval.is_none(), "plan 审批条应清理");
        assert!(
            state.pending.plan_enter_request.is_none(),
            "plan 进入确认条应清理"
        );
    }

    /// 非应答结局补 Notice 解释弹条去向;Answered(用户显式决策)静默。
    #[test]
    fn interaction_resolved_expired_emits_notice_answered_stays_silent() {
        let mut state = UiState::default();
        state.pending.ask_user = Some(crate::events::AskUserPendingState {
            request_id: "req-9".into(),
            prompt: "输入路径".into(),
            secret: false,
        });

        // TTL 过期:弹条清理 + Notice 说明(fail-closed 拒绝必须可见)。
        apply_event(
            &mut state,
            ev(UiEventKind::InteractionResolved {
                request_id: "req-9".into(),
                kind: InteractionKind::AskUser,
                outcome: InteractionOutcome::Expired,
            }),
        );
        assert!(state.pending.ask_user.is_none(), "过期的询问态应清理");
        let last = state.history.last().expect("应有 Notice");
        let text = match last {
            UiHistoryItem::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("自由文本询问"), "{text}");
        assert!(text.contains("已过期"), "{text}");

        // Answered:用户刚显式作答,清理幂等兜底但不发新 Notice。
        state.pending.ask_user = Some(crate::events::AskUserPendingState {
            request_id: "req-10".into(),
            prompt: "再来".into(),
            secret: false,
        });
        let notices_mid = state.history.len();
        apply_event(
            &mut state,
            ev(UiEventKind::InteractionResolved {
                request_id: "req-10".into(),
                kind: InteractionKind::AskUser,
                outcome: InteractionOutcome::Answered,
            }),
        );
        assert!(state.pending.ask_user.is_none());
        assert_eq!(
            state.history.len(),
            notices_mid,
            "Answered 结局不得产生新 Notice"
        );
    }

    /// MCP Elicitation 了结时清理对应挂起态，非 Answered 结局输出含服务名的 Notice。
    #[test]
    fn interaction_resolved_mcp_elicitation_clears_state_and_emits_notice() {
        let mut state = UiState::default();
        state.pending.mcp_elicitation = Some(crate::events::McpElicitationPendingState {
            request_id: "elic-1".into(),
            server: "github".into(),
            message: "需要登录".into(),
            kind: zhuye_protocol::McpElicitationKind::Link {
                url: "https://example.com".into(),
            },
            current_field: 0,
            answers: serde_json::Map::new(),
        });

        apply_event(
            &mut state,
            ev(UiEventKind::InteractionResolved {
                request_id: "elic-1".into(),
                kind: InteractionKind::McpElicitation {
                    server: "github".into(),
                },
                outcome: InteractionOutcome::Expired,
            }),
        );
        assert!(
            state.pending.mcp_elicitation.is_none(),
            "过期的 MCP Elicitation 挂起态应清理"
        );
        let text = match state.history.last().expect("应有 Notice") {
            UiHistoryItem::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("MCP 交互(github)"), "{text}");
        assert!(text.contains("已过期"), "{text}");
    }

    /// 组成快照存数据面(/status 渲染),不产生 Notice。
    #[test]
    fn context_composition_stored_in_context_usage_without_notice() {
        use zhuye_protocol::{CompositionCategory, CompositionCategoryId};
        let mut state = UiState::default();
        let notices_before = state.history.len();
        apply_event(
            &mut state,
            ev(UiEventKind::ContextComposition {
                categories: vec![CompositionCategory {
                    id: CompositionCategoryId::ToolSchemas,
                    tokens: 2_000,
                }],
            }),
        );
        assert_eq!(state.context_usage.composition.len(), 1);
        assert_eq!(
            state.context_usage.composition[0].id,
            CompositionCategoryId::ToolSchemas
        );
        assert_eq!(
            state.history.len(),
            notices_before,
            "组成快照是数据面事件,不应刷屏"
        );
    }
}

#[cfg(test)]
mod split_feed_tests {
    use super::*;

    /// F49:SubagentProgress → 注册表按 child_id 聚合 + 主流程 Notice 不变。
    #[test]
    fn subagent_progress_feeds_split_registry_and_keeps_notice_flow() {
        let mut state = UiState::default();
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::SubagentProgress {
                    child_id: "c1".into(),
                    role: "explorer".into(),
                    text: "reading src/lib.rs".into(),
                },
            },
        );
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::SubagentProgress {
                    child_id: "c1".into(),
                    role: "explorer".into(),
                    text: "found the bug".into(),
                },
            },
        );
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::SubagentProgress {
                    child_id: "c2".into(),
                    role: "tester".into(),
                    text: "cargo test …".into(),
                },
            },
        );
        // 注册表:两个 feed,c1 聚合两行。
        assert_eq!(state.split_feeds.len(), 2);
        let feeds = state.split_feeds.recent_active(8);
        let c1 = feeds.iter().find(|f| f.id == "c1").unwrap();
        assert_eq!(c1.lines, vec!["reading src/lib.rs", "found the bug"]);
        assert_eq!(c1.role, "explorer");
        // 主流程:每条进度仍以 [子代理 role] Notice 进对话流。
        assert_eq!(state.history.len(), 3);
        assert!(matches!(
            &state.history[0],
            UiHistoryItem::Notice(t) if t.contains("[子代理 explorer] reading src/lib.rs")
        ));
    }

    /// F49:QuerySubagents 快照投影(SubagentStatusUpdate)upsert 注册表状态。
    #[test]
    fn subagent_status_upserts_split_registry_state() {
        let mut state = UiState::default();
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::SubagentProgress {
                    child_id: "c1".into(),
                    role: "explorer".into(),
                    text: "old line".into(),
                },
            },
        );
        apply_event(
            &mut state,
            UiEvent {
                kind: UiEventKind::SubagentStatusUpdate {
                    children: vec![SubagentView {
                        id: "c1".into(),
                        role: "explorer".into(),
                        running: true,
                        current_tool: Some("Grep".into()),
                        iteration: 4,
                        total_tokens: 42,
                    }],
                },
            },
        );
        let feeds = state.split_feeds.recent_active(1);
        assert_eq!(feeds.len(), 1);
        assert!(feeds[0].running);
        assert_eq!(feeds[0].current_tool.as_deref(), Some("Grep"));
        assert_eq!(feeds[0].iteration, 4);
        // 输出缓冲不被状态快照清掉。
        assert_eq!(feeds[0].lines, vec!["old line"]);
    }
}

/// v1.10:模型流式调用失败将自动重试 —— `AgentReset` 必须丢弃未落屏的
/// 半成品(live / 思考缓冲),并提示用户正在重试(否则重试输出会与
/// 半截文本拼接)。
#[test]
fn agent_reset_discards_pending_stream_and_notifies() {
    let ev = |kind: UiEventKind| UiEvent { kind };
    let mut state = UiState::default();
    apply_event(
        &mut state,
        ev(UiEventKind::TurnStarted {
            turn_id: zhuye_protocol::TurnId::default(),
            is_background_wake: false,
        }),
    );
    apply_event(&mut state, ev(UiEventKind::AgentDelta("半截回答".into())));
    apply_event(&mut state, ev(UiEventKind::Thinking("思考中".into())));
    assert!(!state.live.is_empty());

    let lines = apply_event(
        &mut state,
        ev(UiEventKind::AgentReset {
            reason_code: "SSE_PARSE_ERROR".into(),
            retry_in_ms: 500,
        }),
    );

    assert!(state.live.is_empty(), "live 半成品必须清空");
    assert!(state.live_thinking.is_empty(), "thinking 缓冲必须清空");
    assert!(state.stream.is_none(), "流式控制器必须释放");
    let text: String = lines
        .iter()
        .flat_map(|l| l.spans.iter())
        .map(|s| s.content.as_ref().to_string())
        .collect();
    assert!(
        text.contains("SSE_PARSE_ERROR"),
        "提示行应包含错误码:{text}"
    );
    assert!(text.contains("重试"), "提示行应说明正在重试:{text}");
}

#[test]
fn background_task_updated_upserts_and_emits_notices() {
    // 后台任务状态流式到达：Pending 不发 Notice，Running/Completed 推送 Notice
    // 且按 task_id 就地 upsert state.bg_tasks（不重复追加条目）。
    let ev = |kind: UiEventKind| UiEvent { kind };
    let mut state = UiState::default();

    apply_event(
        &mut state,
        ev(UiEventKind::BackgroundTaskUpdated {
            task_id: "bg-7".into(),
            kind: "bash".into(),
            command: "sleep 1 && echo hi".into(),
            status: crate::events::BgTaskStatus::Pending,
            exit_code: None,
            elapsed_ms: 0,
            output_preview: None,
            auto_wake: false,
        }),
    );
    assert_eq!(state.bg_tasks.len(), 1);
    assert!(
        state.history.is_empty(),
        "Pending 瞬态不推 Notice，避免刷屏"
    );

    apply_event(
        &mut state,
        ev(UiEventKind::BackgroundTaskUpdated {
            task_id: "bg-7".into(),
            kind: "bash".into(),
            command: "sleep 1 && echo hi".into(),
            status: crate::events::BgTaskStatus::Running,
            exit_code: None,
            elapsed_ms: 10,
            output_preview: None,
            auto_wake: false,
        }),
    );
    assert_eq!(state.bg_tasks.len(), 1);
    assert_eq!(
        state.bg_tasks[0].status,
        crate::events::BgTaskStatus::Running
    );
    assert_eq!(state.history.len(), 1);

    apply_event(
        &mut state,
        ev(UiEventKind::BackgroundTaskUpdated {
            task_id: "bg-7".into(),
            kind: "bash".into(),
            command: "sleep 1 && echo hi".into(),
            status: crate::events::BgTaskStatus::Completed,
            exit_code: Some(0),
            elapsed_ms: 1010,
            output_preview: Some("hi".into()),
            auto_wake: true,
        }),
    );
    assert_eq!(state.bg_tasks.len(), 1);
    assert_eq!(
        state.bg_tasks[0].status,
        crate::events::BgTaskStatus::Completed
    );
    assert_eq!(state.history.len(), 2);
    match &state.history[1] {
        UiHistoryItem::Notice(msg) => {
            assert!(msg.contains("bg-7"), "Notice 应含 task_id: {msg}");
            assert!(msg.contains("将自动唤醒"), "应提示 auto_wake: {msg}");
            assert!(msg.contains("exit=0"), "应含退出码: {msg}");
        }
        other => panic!("期望 Notice, 得到 {other:?}"),
    }
}

#[test]
fn background_wake_turn_started_does_not_pollute_user_prompt_turns() {
    // 后台唤醒回合（is_background_wake = true）设置 busy / current_turn_id，
    // 但不能追加进 user_prompt_turns（否则与 fork_rewind 的 User 项索引错位）。
    let ev = |kind: UiEventKind| UiEvent { kind };
    let mut state = UiState::default();
    let user_tid = zhuye_protocol::TurnId::new();
    let wake_tid = zhuye_protocol::TurnId::new();

    apply_event(
        &mut state,
        ev(UiEventKind::TurnStarted {
            turn_id: user_tid,
            is_background_wake: false,
        }),
    );
    apply_event(&mut state, ev(UiEventKind::TurnCompleted));

    apply_event(
        &mut state,
        ev(UiEventKind::TurnStarted {
            turn_id: wake_tid,
            is_background_wake: true,
        }),
    );
    assert!(state.busy);
    assert_eq!(state.current_turn_id, Some(wake_tid));
    assert_eq!(state.user_prompt_turns, vec![user_tid]);
}

#[test]
fn turn_aborted_clears_all_pending_including_plan_and_emits_notice() {
    // 回归 T2/D3：TurnAborted 必须清空全部五类挂起态（包含 plan_approval / plan_enter_request）
    // 且产出与 TurnCompleted 区分的可见 Notice。
    let ev = |kind: UiEventKind| UiEvent { kind };
    let mut state = UiState::default();
    state.busy = true;
    state.interrupt_requested = true;
    state.pending.approval = Some(PendingApproval {
        id: "ap".into(),
        summary: "bash".into(),
        kind: zhuye_protocol::ApprovalKind::Tool {
            tool_name: "bash".into(),
            args: serde_json::json!({}),
        },
        source_role: None,
        source_session_id: None,
    });
    state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
        "plan-1".into(),
        "t".into(),
        "m".into(),
        None,
    ));
    state.pending.plan_enter_request = Some(crate::events::PlanEnterRequestState {
        plan_id: "plan-2".into(),
        task: "t2".into(),
    });

    apply_event(
        &mut state,
        ev(UiEventKind::TurnAborted {
            reason: Some("policy_denied: blocked".into()),
        }),
    );
    assert!(!state.busy);
    assert!(!state.interrupt_requested);
    assert!(state.pending.approval.is_none());
    assert!(state.pending.plan_approval.is_none());
    assert!(state.pending.plan_enter_request.is_none());
    assert!(
        state.history.iter().any(|h| matches!(
            h,
            UiHistoryItem::Notice(n) if n.contains("回合已中止") && n.contains("policy_denied: blocked")
        )),
        "TurnAborted 必须写入明显不同于正常结束的中止 Notice"
    );
}

#[test]
fn permission_mode_changed_clears_both_plan_enter_and_plan_approval() {
    // 回归 T2：权限模式变更时除 plan_enter_request 外也必须同步清掉残留 plan_approval。
    let mut state = UiState::default();
    state.pending.plan_enter_request = Some(crate::events::PlanEnterRequestState {
        plan_id: "p1".into(),
        task: "t".into(),
    });
    state.pending.plan_approval = Some(crate::events::PlanApprovalState::new(
        "p2".into(),
        "t2".into(),
        "# plan".into(),
        None,
    ));

    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::PermissionModeChanged {
                from: zhuye_protocol::PermissionMode::Plan,
                to: zhuye_protocol::PermissionMode::Auto,
            },
        },
    );
    assert!(state.pending.plan_enter_request.is_none());
    assert!(state.pending.plan_approval.is_none());
}

#[test]
fn bg_wake_turn_preserves_pending_approval() {
    // 回归 T2：后台唤醒回合开始/结束不得误清主会话正在等待确认的审批弹窗。
    let ev = |kind: UiEventKind| UiEvent { kind };
    let mut state = UiState::default();
    state.pending.approval = Some(PendingApproval {
        id: "ap-main".into(),
        summary: "edit".into(),
        kind: zhuye_protocol::ApprovalKind::Tool {
            tool_name: "edit".into(),
            args: serde_json::json!({}),
        },
        source_role: None,
        source_session_id: None,
    });
    apply_event(
        &mut state,
        ev(UiEventKind::TurnStarted {
            turn_id: zhuye_protocol::TurnId::new(),
            is_background_wake: true,
        }),
    );
    assert!(state.pending.approval.is_some());
    apply_event(&mut state, ev(UiEventKind::TurnCompleted));
    assert!(
        state.pending.approval.is_some(),
        "bg-wake 回合结束不得清主会话挂起审批"
    );
}

#[test]
fn mcp_elicitation_sets_pending_and_turn_aborted_clears_it() {
    let mut state = UiState::default();
    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::McpElicitationRequested {
                request_id: "el-1".into(),
                server: "github".into(),
                message: "authorize".into(),
                kind: zhuye_protocol::McpElicitationKind::Link {
                    url: "https://example.com".into(),
                },
            },
        },
    );
    let p = state
        .pending
        .mcp_elicitation
        .as_ref()
        .expect("应设置 mcp_elicitation 挂起态");
    assert_eq!(p.request_id, "el-1");
    assert!(state.history.iter().any(|h| matches!(
        h,
        UiHistoryItem::Notice(t) if t.contains("https://example.com")
    )));

    state.pending.resolve_by_id("el-1");
    assert!(state.pending.mcp_elicitation.is_none());

    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::McpElicitationRequested {
                request_id: "el-2".into(),
                server: "db".into(),
                message: "credentials".into(),
                kind: zhuye_protocol::McpElicitationKind::Form { fields: vec![] },
            },
        },
    );
    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::TurnAborted { reason: None },
        },
    );
    assert!(
        state.pending.mcp_elicitation.is_none(),
        "TurnAborted 应清空挂起 mcp_elicitation"
    );
}

#[test]
fn apply_event_updates_plugin_capabilities_and_formats_plugin_state_notice() {
    let mut state = UiState::default();
    let cfg_caps = zhuye_protocol::PluginsConfiguredEvent {
        profile: "standard".into(),
        active_plugins: vec!["plan-mode".into(), "goal-mode".into()],
        disabled_plugins: vec![],
        bundled_plugins: vec![],
        ui_hints: vec![],
    };
    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::PluginsConfigured(cfg_caps.clone()),
        },
    );
    assert_eq!(state.plugin_capabilities, Some(cfg_caps));
    assert!(
        state.history.is_empty(),
        "PluginsConfigured 应静默更新状态，不刷屏"
    );

    let state_caps = zhuye_protocol::PluginsConfiguredEvent {
        profile: "pure".into(),
        active_plugins: vec!["goal-mode".into()],
        disabled_plugins: vec!["plan-mode".into()],
        bundled_plugins: vec![],
        ui_hints: vec![],
    };
    apply_event(
        &mut state,
        UiEvent {
            kind: UiEventKind::PluginState(state_caps.clone()),
        },
    );
    assert_eq!(state.plugin_capabilities, Some(state_caps));
    assert!(matches!(
        state.history.last(),
        Some(UiHistoryItem::Notice(msg))
            if msg.contains("profile=pure") && msg.contains("goal-mode") && msg.contains("plan-mode")
    ));
}
