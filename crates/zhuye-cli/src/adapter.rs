use crate::events::{PendingApproval, UiState};
use crate::history_render;
use crate::tui_core::custom_terminal::Terminal as ZhuyeTerminal;
use crate::tui_core::history_cell::HistoryCell;
use crate::tui_core::insert_history::insert_history_lines;
use ratatui::backend::Backend;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct UiEvent {
    pub kind: UiEventKind,
}

#[derive(Debug, Clone)]
pub enum UiHistoryItem {
    User(String),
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
            replies
                .last_mut()
                .expect("prev_was_streamed 为 true 时必有上一条")
                .push_str(text);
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

/// 把 `state.history` 钳到 [`MAX_HISTORY_ENTRIES`],丢弃最旧的条目。
///
/// `history_tail` 是主循环的「已刷进 scrollback 的游标」,按 `history` 下标
/// 寻址 —— 从前端裁剪必须同步下调它,否则游标会指向错位的条目(表现为
/// scrollback 重复渲染或漏渲染)。
pub fn trim_history(history: &mut Vec<UiHistoryItem>, history_tail: &mut usize) {
    let excess = history.len().saturating_sub(MAX_HISTORY_ENTRIES);
    if excess == 0 {
        return;
    }
    history.drain(..excess);
    *history_tail = history_tail.saturating_sub(excess);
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
            // 新回合开始，清除上回合残留的审批 banner，避免跨回合 stale state。
            state.pending_approval = None;
            // 同理清理过期的问答状态(正常情况下 gate 阻塞期间回合不会结束,
            // 这里兜底 abort/超时路径,避免残留面板卡住键盘)。
            state.pending_question = None;
            state.pending_ask_user = None;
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
            state.busy = false;
            // ── reasoning flush：回合结束时若仍有累积的思考，整段落进 scrollback。
            // 通常 reasoning 在 AgentDelta/ToolStarted 边界已 flush，此处仅兜底。
            extra.extend(flush_thinking(state));
            // ── 流式引擎终结：把整段未落 scrollback 的文字（稳定行 + 可变 tail）
            // 全部渲染成行返回。不再把整段塞回 history 作为一条 Agent，避免
            // 「所有文字排在所有 tool 之后」的非顺序结果 + 与流式行双份。
            if let Some(stream) = state.stream.as_mut() {
                let (lines, _source) = stream.finalize_to_lines(state.last_stream_width);
                extra.extend(lines);
                // finalize 已把剩余行交付滚屏；记录最后一段原文（自上个边界起）为
                // StreamedAgent，供 overlay。finalize 后整段 source 即 state.live。
                push_segment(state, state.segment_start, state.live.len());
            } else if !state.live.is_empty() {
                // 无 stream（罕见，如旧路径）：整段 live 作为最后一段 StreamedAgent。
                push_segment(state, state.segment_start, state.live.len());
            }
            state.clear_stream();
            // 回合分隔符：仅在本回合做过实际工具调用时画，避免纯对话回合空分隔。
            if state.had_tool_this_turn {
                let elapsed_secs = state
                    .turn_started_at
                    .map(|t| t.elapsed().as_secs())
                    .filter(|s| *s > 0);
                // 回合小结成本 = 回合结束总成本 - 回合开始基线;无基线时退化为总成本。
                let turn_cost = match (state.context_usage.total_cost_usd, state.turn_cost_baseline)
                {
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
            // 回合收尾(TurnCompleted 兼收 TurnAborted):中断请求已落地,复位标记。
            state.interrupt_requested = false;
            state.seen_tool_calls.clear();
            // 回合结束，清除残留的审批 banner，避免显示已过时的审批提示。
            state.pending_approval = None;
            state.pending_question = None;
            state.pending_ask_user = None;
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
                .and_then(crate::tool_args::preview_from_complete_args)
                && !state.tool_args.iter().any(|s| s.call_id == call_id)
            {
                state.tool_args.push(crate::events::ToolArgsStream {
                    call_id,
                    tool: name,
                    raw: String::new(),
                    preview,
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
                .iter()
                .find(|s| s.call_id == call_id)
                .and_then(|s| crate::tool_args::format_args_summary(&s.preview));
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
                let overflow = tl.tail.len().saturating_sub(4096);
                if overflow > 0 {
                    // 按字符边界截掉头部(尾部才是当前输出)。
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
                            preview: crate::tool_args::ToolArgsPreview::default(),
                        });
                        state.tool_args.len() - 1
                    });
                let entry = &mut state.tool_args[idx];
                entry.raw.push_str(&delta);
                // 原始片段上限 ~64KiB:超长参数(write 大文件)不再继续累积,
                // 预览仍靠已累积部分渲染,不会把内存吃穿。
                const MAX_RAW: usize = 64 * 1024;
                if entry.raw.len() > MAX_RAW {
                    let cut = entry.raw.len() - MAX_RAW;
                    let boundary = (cut..entry.raw.len())
                        .find(|i| entry.raw.is_char_boundary(*i))
                        .unwrap_or(entry.raw.len());
                    entry.raw.replace_range(..boundary, "");
                }
                let tool_name = entry.tool.clone();
                entry.preview = crate::tool_args::preview_from_partial_json(&entry.raw, &tool_name);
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
            state.plan_approval = Some(crate::events::PlanApprovalState::new(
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
            state.plan_enter_request = Some(crate::events::PlanEnterRequestState { plan_id, task });
        }
        UiEventKind::PlanApproved { plan_id: _ } => {
            state.plan_approval = None;
            state.history.push(UiHistoryItem::Notice(
                "✓ Plan approved — switching to execution mode.".into(),
            ));
        }
        UiEventKind::PlanRejected { plan_id: _, reason } => {
            state.plan_approval = None;
            // 进入确认条也可能因 Revise 被回退 —— 同步清掉,避免残留。
            state.plan_enter_request = None;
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
            // 进入 plan 模式后,plan_enter_request 的使命已完成,清掉确认条。
            state.plan_enter_request = None;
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
        UiEventKind::ApprovalNeeded { id, summary, kind } => {
            state.pending_approval = Some(PendingApproval { id, summary, kind });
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
            state.pending_question = Some(crate::events::QuestionPromptState::new(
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
            state.pending_ask_user = Some(crate::events::AskUserPendingState {
                request_id,
                prompt,
                secret,
            });
        }
        UiEventKind::InteractionResolved {
            request_id,
            kind,
            outcome,
        } => {
            // v1.12:挂起交互已了结 —— 无条件清理本地挂起投影(引擎是权威
            // 事实)。五类挂起态全部按 id 配对:plan 类别的 request_id 即
            // plan_id(plan 审批条与进入确认条共用),其余用各自 request_id。
            // 用户自己应答(Answered)的路径弹条已由 handle_key 清理,这里
            // 再清一次是幂等兜底,不会误伤别的待办交互(按 id 精确匹配)。
            if state
                .pending_approval
                .as_ref()
                .is_some_and(|p| p.id == request_id)
            {
                state.pending_approval = None;
            }
            if state
                .plan_approval
                .as_ref()
                .is_some_and(|p| p.plan_id == request_id)
            {
                state.plan_approval = None;
            }
            if state
                .plan_enter_request
                .as_ref()
                .is_some_and(|p| p.plan_id == request_id)
            {
                state.plan_enter_request = None;
            }
            if state
                .pending_question
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            {
                state.pending_question = None;
            }
            if state
                .pending_ask_user
                .as_ref()
                .is_some_and(|p| p.request_id == request_id)
            {
                state.pending_ask_user = None;
            }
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
    }
    extra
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
    let cmd_short = truncate_line(&command.replace('\n', " "), 80);
    let exit_str = exit_code.map(|c| format!("exit={c}, ")).unwrap_or_default();
    let wake_note = if auto_wake { " · 将自动唤醒" } else { "" };
    let preview_note = output_preview
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
        .map(|s| format!(" | {}", truncate_line(&s, 100)))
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

/// 据审批 `kind` 生成内容行预览文本（用于 `approval_block` 的第二行）。
///
/// - 工具 → `Tool: {name}({args 简写})`
/// - 钩子 → `Hook: {name}: {decision_preview}`
/// - 计划 → `Plan: {summary}`
/// `args` 可能是任意 JSON,这里用 `truncate` 截断到 80 字符避免撑爆边框。
fn approval_content_preview(pending: &PendingApproval) -> String {
    match &pending.kind {
        zhuye_protocol::ApprovalKind::Tool { tool_name, args } => {
            let args_preview = truncate_json_preview(args, 80);
            if args_preview.is_empty() {
                format!("Tool: {tool_name}")
            } else {
                format!("Tool: {tool_name}({args_preview})")
            }
        }
        zhuye_protocol::ApprovalKind::Hook {
            hook_name,
            decision_preview,
        } => format!("Hook: {hook_name}: {decision_preview}"),
        zhuye_protocol::ApprovalKind::Plan { summary, .. } => {
            format!("Plan: {summary}")
        }
    }
}

/// 把任意 JSON 值压成一行短预览:对象/数组取紧凑序列化,标量取 to_string,
/// 超过 `max` 个**字符**则截断加 `…`。按字符(非字节)切,避免在 UTF-8
/// 边界 panic(对齐本分支 UTF-8 安全主题)。
fn truncate_json_preview(v: &serde_json::Value, max: usize) -> String {
    let s = match v {
        serde_json::Value::String(s) => s.clone(),
        _ => serde_json::to_string(v).unwrap_or_default(),
    };
    if s.chars().count() <= max {
        s
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

/// 审批模态块（带边框,3 行:标题行 + 内容行 + 按键提示）。
///
/// 对齐老 TUI `widgets/approval_modal.rs` 的视觉风格:`⚠ APPROVAL NEEDED`
/// 黄底粗体标题,白字内容,灰字按键提示(`[Y]es/[N]o/[A]lways`)。
/// 用 `Block` 包裹,与周围内容区明显分离。
pub fn approval_block(pending: &PendingApproval) -> ratatui::widgets::Paragraph<'static> {
    use ratatui::widgets::{Block, Borders};

    let title = Line::from(Span::styled(
        " ⚠ APPROVAL NEEDED ",
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let content = Line::from(Span::styled(
        format!("  {}", approval_content_preview(pending)),
        Style::default().fg(Color::White),
    ));

    // bash 审批额外给出 `[S]cope`(只放行本次这类命令),避免用户按 `a`
    // 时在不知情的情况下放行所有 shell 命令。
    let hint =
        crate::approval_scope::approval_hint(crate::approval_scope::is_bash_approval(pending));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow));

    let mut lines = vec![title, content];
    // Edit / Write 审批补 diff 预览:原实现只有一行 80 字符 JSON 摘要,
    // 用户看不到自己即将批准什么改动。
    lines.extend(approval_diff_preview(pending));
    lines.push(hint);
    Paragraph::new(lines).block(block)
}

/// Edit / Write 审批的 diff 预览行(最多 6 行 +/- 摘要)。
///
/// 从工具参数里取 `old_string` / `new_string`(edit)或 `content`(write),
/// 渲染成紧凑的 `+/-` 预览。取不到就返回空 —— 不编造内容。
fn approval_diff_preview(pending: &PendingApproval) -> Vec<Line<'static>> {
    let zhuye_protocol::ApprovalKind::Tool { tool_name, args } = &pending.kind else {
        return Vec::new();
    };
    let name = tool_name.to_ascii_lowercase();
    if name != "edit" && name != "write" && name != "multiedit" {
        return Vec::new();
    }
    let path = args
        .get("path")
        .or_else(|| args.get("file_path"))
        .and_then(|v| v.as_str())
        .unwrap_or("(unknown path)");

    let mut lines = vec![Line::from(Span::styled(
        format!("  {}", path),
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ))];

    // edit: old_string → new_string;write: 整份 content。
    let (old, new): (&str, &str) = if name == "write" {
        (
            "",
            args.get("content").and_then(|v| v.as_str()).unwrap_or(""),
        )
    } else {
        (
            args.get("old_string")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
            args.get("new_string")
                .and_then(|v| v.as_str())
                .unwrap_or(""),
        )
    };

    let mut shown = 0usize;
    for l in old.lines().take(3) {
        lines.push(Line::from(Span::styled(
            format!("  - {}", truncate_line(l, 60)),
            Style::default().fg(Color::Red),
        )));
        shown += 1;
    }
    for l in new.lines().take(3) {
        lines.push(Line::from(Span::styled(
            format!("  + {}", truncate_line(l, 60)),
            Style::default().fg(Color::Green),
        )));
        shown += 1;
    }
    if shown == 0 {
        // 参数里没有可取的内容(例如 edit 只给了行号范围)。
        lines.push(Line::from(Span::styled(
            "  (no inline preview available)",
            Style::default().fg(Color::DarkGray),
        )));
    }
    lines
}

/// 按字符截断到 `max`(非字节),避免 CJK 内容在字节边界 panic。
fn truncate_line(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let head: String = s.chars().take(max).collect();
        format!("{head}…")
    }
}

/// 审批弹窗高度(带边框)。
///
/// 不能再硬编码 5:Edit / Write 审批带 diff 预览,行数随参数内容变化
/// (路径行 + 最多 3 行 `-` + 最多 3 行 `+`)。高度算少了 ratatui 会把
/// 预览行裁掉,用户还是看不到自己批准什么。
pub fn approval_block_height(pending: &PendingApproval) -> u16 {
    // 标题 + 内容 + 按键提示 = 3 行,加边框 2 行。
    let mut rows = 3u16 + 2;
    rows += approval_diff_preview(pending).len() as u16;
    rows
}

/// v1.x:问题面板高度(带边框) = 标题 + 题干 + 选项数 + 按键提示 + 边框 2。
pub fn question_panel_height(q: &crate::events::QuestionPromptState) -> u16 {
    let Some(cur) = q.questions.get(q.current) else {
        return 4; // 不应发生(协议保证 ≥1 题);防御式给最小高度
    };
    cur.options.len() as u16 + 5
}

/// v1.x:结构化问题面板(带边框,渲染在 composer 上方)。
///
/// 标题 `❓ QUESTION n/m` 青色;题干白字;选项列表逐行渲染
/// `[ ]/[x] label — description`(高亮行反白标记 `>`);底部按键提示。
pub fn question_block(q: &crate::events::QuestionPromptState) -> Paragraph<'static> {
    use ratatui::widgets::{Block, Borders};

    let Some(cur) = q.questions.get(q.current) else {
        return Paragraph::new("");
    };
    let multi_tag = if cur.multi_select { "多选" } else { "单选" };
    let title = Line::from(Span::styled(
        format!(
            " ❓ QUESTION {}/{} · {} · {} ",
            q.current + 1,
            q.questions.len(),
            cur.header,
            multi_tag
        ),
        Style::default()
            .fg(Color::Cyan)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let mut lines = vec![
        title,
        Line::from(Span::styled(
            format!("  {}", cur.question),
            Style::default().fg(Color::White),
        )),
    ];
    for (i, opt) in cur.options.iter().enumerate() {
        let checked = q.selections[q.current].contains(&i);
        let marker = if checked { "[x]" } else { "[ ]" };
        let style = if i == q.highlight {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else if checked {
            Style::default().fg(Color::Green)
        } else {
            Style::default().fg(Color::White)
        };
        let desc = if opt.description.is_empty() {
            String::new()
        } else {
            format!(" — {}", opt.description)
        };
        lines.push(Line::from(vec![
            Span::styled(format!(" {marker} {label}", label = opt.label), style),
            Span::styled(desc, Style::default().fg(Color::DarkGray)),
        ]));
    }
    lines.push(Line::from(Span::styled(
        " ↑/↓ 移动 · 空格/数字勾选 · Enter 确认 · Esc 取消 ",
        Style::default().fg(Color::DarkGray),
    )));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    Paragraph::new(lines).block(block)
}

/// v1.x:自由文本询问提示条高度(无边框 2 行)。
pub fn ask_user_bar_height() -> u16 {
    2
}

/// v1.x:自由文本询问提示条(无边框 2 行,渲染在 composer 上方)。
/// composer 的下一条提交即回答;Esc 取消。
pub fn ask_user_block(a: &crate::events::AskUserPendingState) -> Paragraph<'static> {
    let title = Line::from(Span::styled(
        " ❓ AGENT 等待你的回答 ",
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    ));
    let shown = if a.secret {
        "<敏感信息,输入将以普通回显提交>".to_string()
    } else {
        a.prompt.clone()
    };
    let hint = Line::from(vec![
        Span::styled(format!(" {shown} "), Style::default().fg(Color::White)),
        Span::styled(
            "(回车=回答 · Esc=取消)",
            Style::default().fg(Color::DarkGray),
        ),
    ]);
    Paragraph::new(vec![title, hint])
}

/// Plan 审批提示条块（3 行,无边框,渲染在 composer 正上方）。
///
/// plan 展示后,在底部内联提示用户确认:plan 正文已在 scrollback 里完整
/// 展示(`ProposedPlanCell`),这里只用一行标题 + 一行按键说明,不占用
/// 屏宽,避免模态弹窗遮挡正文。
///
/// 行结构:
/// - 行1(黄底粗体):` ⚠ PLAN APPROVAL: <task> `
/// - 行2(灰):` Plan written to <path> `(path 为 None 时退化为“in memory”)
/// - 行3(彩色按键):`[1] Auto  [2] Manual  [3]/[Esc] Revise`
pub fn plan_approval_prompt(
    plan: &crate::events::PlanApprovalState,
) -> ratatui::widgets::Paragraph<'static> {
    let title = Line::from(Span::styled(
        format!(" ⚠ PLAN APPROVAL: {} ", plan.task),
        Style::default()
            .fg(Color::Yellow)
            .bg(Color::Black)
            .add_modifier(Modifier::BOLD),
    ));

    let source = match plan.path.as_ref() {
        Some(p) => format!(" Plan written to {}", p.display()),
        None => " Plan stored in memory".to_string(),
    };
    let source_line = Line::from(Span::styled(source, Style::default().fg(Color::DarkGray)));

    let hint = Line::from(vec![
        Span::styled(
            " [1] Auto ",
            Style::default()
                .fg(Color::Green)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("/ ", Style::default().fg(Color::DarkGray)),
        Span::styled(
            " [2] Manual ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled("/ ", Style::default().fg(Color::DarkGray)),
        Span::styled(" [3]/[Esc] Revise ", Style::default().fg(Color::DarkGray)),
    ]);

    Paragraph::new(vec![title, source_line, hint])
}

/// 审批提示行（向后兼容:旧调用点可能还在用,保留单行版）。
#[allow(dead_code)]
pub fn approval_banner(pending: &PendingApproval) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            "⚠ Approval: ",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(pending.summary.clone(), Style::default().fg(Color::White)),
        Span::styled(
            "  [y/Y]  [n/N]  [a/A]",
            Style::default().fg(Color::DarkGray),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// 把审批弹窗渲染成纯文本(Paragraph 不暴露内部行,只能经 buffer 渲染)。
    fn approval_block_text(pending: &PendingApproval) -> String {
        use ratatui::widgets::Widget;
        let area = ratatui::layout::Rect::new(0, 0, 100, 30);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        approval_block(pending).render(area, &mut buf);
        (0..area.height)
            .flat_map(|y| (0..area.width).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol().to_string())
            .collect::<Vec<_>>()
            .join("")
    }

    #[test]
    fn approval_block_shows_diff_preview_for_edit() {
        // 回归:Edit / Write 审批此前只有一行 80 字符 JSON 摘要,用户看不到
        // 自己即将批准什么改动。
        let pending = PendingApproval {
            id: "e1".into(),
            summary: "Edit: src/main.rs".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "edit".into(),
                args: serde_json::json!({
                    "path": "src/main.rs",
                    "old_string": "let x = 1;",
                    "new_string": "let x = compute();",
                }),
            },
        };
        let text = approval_block_text(&pending);
        assert!(text.contains("src/main.rs"), "应显示目标路径: {text}");
        assert!(text.contains("- let x = 1;"), "应显示删除行: {text}");
        assert!(
            text.contains("+ let x = compute();"),
            "应显示新增行: {text}"
        );
        // 高度必须覆盖预览行,否则 ratatui 会把它们裁掉。
        assert!(
            approval_block_height(&pending) >= 3 + 2 + 3,
            "高度应含 路径 + 1 删 + 1 增: {}",
            approval_block_height(&pending)
        );
    }

    #[test]
    fn approval_block_diff_preview_handles_cjk_without_panic() {
        // 预览按字符截断(非字节),CJK 内容不得在字节边界 panic。
        let long_cjk = "中文".repeat(100);
        let pending = PendingApproval {
            id: "e2".into(),
            summary: "Write: 说明.md".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "write".into(),
                args: serde_json::json!({
                    "path": "说明.md",
                    "content": long_cjk,
                }),
            },
        };
        // 渲染本身不得 panic,且路径与 +/- 标记都在。
        let text = approval_block_text(&pending);
        assert!(text.contains("说"), "路径应渲染: {text}");
        assert!(text.contains('+'), "应有新增行标记: {text}");
        // 截断按字符而非字节:CJK 内容不得 panic,且必须真的截断。
        let long = "中文".repeat(100);
        let out = truncate_line(&long, 10);
        assert!(
            out.chars().count() <= 11,
            "应按字符截断: {}",
            out.chars().count()
        );
        assert!(out.ends_with('…'), "{out}");
    }

    #[test]
    fn approval_block_non_edit_tool_has_no_diff_preview() {
        let pending = PendingApproval {
            id: "r1".into(),
            summary: "Read: foo.txt".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "read".into(),
                args: serde_json::json!({ "path": "foo.txt" }),
            },
        };
        assert!(approval_diff_preview(&pending).is_empty());
        assert_eq!(approval_block_height(&pending), 5, "无预览时保持原 5 行");
    }

    #[test]
    fn approval_banner_contains_summary_and_hints() {
        let pending = PendingApproval {
            id: "test-456".to_string(),
            summary: "Read: file.txt".to_string(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "read".to_string(),
                args: serde_json::json!({ "path": "file.txt" }),
            },
        };
        let line = approval_banner(&pending);
        let text: String = line.spans.iter().map(|s| s.content.clone()).collect();
        assert!(
            text.contains("Read: file.txt"),
            "banner should contain summary: {text}"
        );
        assert!(
            text.contains("[Y]es") || text.contains("[y/Y]"),
            "banner should contain yes hint: {text}"
        );
        assert!(
            text.contains("[N]o") || text.contains("[n/N]"),
            "banner should contain no hint: {text}"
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
            state.plan_approval.is_none(),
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
        state.pending_approval = Some(PendingApproval {
            id: "req-a".into(),
            summary: "bash".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "bash".into(),
                args: serde_json::json!({"cmd": "ls"}),
            },
        });
        state.pending_question = Some(crate::events::QuestionPromptState::new(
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
            state.pending_approval.is_none(),
            "配对 id 的审批弹条必须清理"
        );
        assert!(state.pending_question.is_some(), "不配对的问答面板不得误伤");
    }

    /// plan 类别的 request_id 即 plan_id:plan 审批条与进入确认条同清。
    #[test]
    fn interaction_resolved_plan_clears_both_plan_states() {
        let mut state = UiState::default();
        state.plan_approval = Some(crate::events::PlanApprovalState::new(
            "plan-1".into(),
            "task".into(),
            "# plan".into(),
            None,
        ));
        state.plan_enter_request = Some(crate::events::PlanEnterRequestState {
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
        assert!(state.plan_approval.is_none(), "plan 审批条应清理");
        assert!(state.plan_enter_request.is_none(), "plan 进入确认条应清理");
    }

    /// 非应答结局补 Notice 解释弹条去向;Answered(用户显式决策)静默。
    #[test]
    fn interaction_resolved_expired_emits_notice_answered_stays_silent() {
        let mut state = UiState::default();
        state.pending_ask_user = Some(crate::events::AskUserPendingState {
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
        assert!(state.pending_ask_user.is_none(), "过期的询问态应清理");
        let last = state.history.last().expect("应有 Notice");
        let text = match last {
            UiHistoryItem::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("自由文本询问"), "{text}");
        assert!(text.contains("已过期"), "{text}");

        // Answered:用户刚显式作答,清理幂等兜底但不发新 Notice。
        state.pending_ask_user = Some(crate::events::AskUserPendingState {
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
        assert!(state.pending_ask_user.is_none());
        assert_eq!(
            state.history.len(),
            notices_mid,
            "Answered 结局不得产生新 Notice"
        );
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
