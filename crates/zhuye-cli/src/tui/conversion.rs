//! 事件转换与内容格式化辅助。从 tui/mod.rs 抽出。

use super::*;

/// M4:工具输出流式渲染开关(默认开;`ZHUYE_CLI_TOOL_STREAM=0` 关闭)。
/// 关闭时 ToolCallOutputDelta 保持旧行为(忽略),完整输出仍由 ToolCallEnd
/// 展示,不会缺失内容。
fn tool_stream_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("ZHUYE_CLI_TOOL_STREAM")
            .map(|v| !(v == "0" || v.eq_ignore_ascii_case("false")))
            .unwrap_or(true)
    })
}

/// 压缩策略的人读标签。协议枚举没有 `Display`,集中在这里避免散落 match。
fn compact_strategy_label(s: &zhuye_protocol::ContextCompactedStrategy) -> &'static str {
    use zhuye_protocol::ContextCompactedStrategy as S;
    match s {
        S::Noop => "no-op",
        S::Microcompact => "microcompact",
        S::SmartPrune => "smart prune",
        S::LlMSummarize => "LLM 摘要",
    }
}

/// cooldown 秒数 → `1h 23m 45s` 形式(0 秒时给明确结论,不输出空串)。
fn format_window_secs(secs: u64) -> String {
    if secs == 0 {
        return "已重置".to_string();
    }
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    let mut out = String::new();
    if h > 0 {
        out.push_str(&format!("{h}h "));
    }
    if h > 0 || m > 0 {
        out.push_str(&format!("{m}m "));
    }
    out.push_str(&format!("{s}s"));
    out
}

pub(super) fn convert_event(event: zhuye_protocol::Event) -> Option<UiEvent> {
    use zhuye_protocol::event_msg::EventMsg::*;
    // v1.12:`event.seq` 是会话扇出出口统一赋的单调序号,契约面向「断线
    // 重连的客户端」做缺口检测;TUI 内嵌引擎直连(mpsc 通道不会丢事件),
    // seq 在此无消费面,有意忽略。
    // background-watch 自动唤醒 submission 的 id 固定以 `bg-wake-` 开头,
    // 无对应用户输入条目,需透传给 adapter 以免污染 `user_prompt_turns`。
    let is_background_wake = event.id.starts_with("bg-wake-");
    let kind = match event.msg {
        TurnStarted(ts) => UiEventKind::TurnStarted {
            turn_id: ts.turn_id,
            is_background_wake,
        },
        // v0.1.34 `has_pending_continuation` 供带前端待发队列的宿主延后出队;
        // TUI 活动主循环无自动出队队列,引擎续跑回合由服务端直接驱动,此处有意忽略。
        TurnComplete(_) => UiEventKind::TurnCompleted,
        TurnAborted(ta) => {
            let reason = match ta.reason {
                zhuye_protocol::AbortReason::UserInterrupt => None,
                zhuye_protocol::AbortReason::Error { code, message } => {
                    Some(format!("{code}: {message}"))
                }
                zhuye_protocol::AbortReason::Shutdown => Some("session shutdown".to_string()),
            };
            UiEventKind::TurnAborted { reason }
        }
        AgentMessageDelta(d) => UiEventKind::AgentDelta(d.delta),
        // v1.10:模型调用失败将自动重试 —— 丢弃本轮流式半成品并提示。
        AgentMessageReset(r) => UiEventKind::AgentReset {
            reason_code: r.reason_code,
            retry_in_ms: r.retry_in_ms,
        },
        AgentMessage(msg) => UiEventKind::AgentMessage(msg.text),
        ThinkingDelta(td) => UiEventKind::Thinking(td.delta),
        ToolCallBegin(tb) => UiEventKind::ToolStarted {
            call_id: tb.call_id,
            name: tb.tool_name,
            // v1.5:整包形态 provider 把完整参数放这里(分片形态是 null)。
            args: if tb.args.is_null() {
                None
            } else {
                Some(tb.args)
            },
        },
        ToolCallEnd(te) => UiEventKind::ToolCompleted {
            call_id: te.call_id.clone(),
            output: format_content_blocks(&te.output.content),
            error: te.is_error,
            elapsed_ms: te.elapsed_ms,
            // 旁路保留 unified_diff 原文(不经 format_content_blocks 截断),
            // 供 /diff 全屏视图。多个 Diff 块用 `\n` 拼接。
            diff: extract_diff(&te.output.content),
        },
        Error(e) => UiEventKind::Error(e.message),
        StreamError(e) => UiEventKind::Error(format!("stream error: {}", e.message)),
        PlanReady(pr) => UiEventKind::PlanReady {
            plan_id: pr.plan_id.to_string(),
            markdown: pr.markdown,
            path: pr.path,
        },
        PlanRequest(pr) => UiEventKind::PlanRequest {
            plan_id: pr.plan_id.to_string(),
            task: pr.task,
        },
        PlanApproved(pa) => UiEventKind::PlanApproved {
            plan_id: pa.plan_id.to_string(),
        },
        PlanRejected(pr) => UiEventKind::PlanRejected {
            plan_id: pr.plan_id.to_string(),
            reason: pr.reason,
        },
        // v1.x Plan mode 草稿预览:agent 写盘到 .zhuye/plan/ 后即时推到
        // TUI 对话流,**不**触发 approval modal。多次写盘即多次刷新,
        // 让用户实时看到 plan 演化。
        PlanDraftUpdated(pdu) => UiEventKind::PlanDraftUpdated {
            draft_id: pdu.draft_id,
            markdown: pdu.markdown,
            path: pdu.path,
        },
        PermissionModeChanged(pmce) => UiEventKind::PermissionModeChanged {
            from: pmce.from,
            to: pmce.to,
        },
        ApprovalRequest(ar) => {
            let mut name = match &ar.kind {
                zhuye_protocol::ApprovalKind::Tool { tool_name, .. } => tool_name.clone(),
                zhuye_protocol::ApprovalKind::Hook { hook_name, .. } => hook_name.clone(),
                zhuye_protocol::ApprovalKind::Plan { summary, .. } => summary.clone(),
            };
            // 子代理审批主动广播到父通道时带来源角色。通知只有 summary
            // 一栏，这里把角色写进摘要；弹窗另有来源行（含会话号）。
            if let Some(role) = &ar.source_role {
                name = format!("子代理 {role}: {name}");
            }
            UiEventKind::ApprovalNeeded {
                id: ar.request_id,
                summary: name,
                kind: ar.kind,
                source_role: ar.source_role,
                source_session_id: ar.source_session_id,
            }
        }
        // v1.x:结构化问题不再是 Notice 一行了事 —— agent 阻塞等待回执,
        // 必须打开交互面板让用户作答(Op::AskUserQuestionResponse)。
        AskUserQuestion(aq) => UiEventKind::QuestionAsked {
            request_id: aq.request_id,
            questions: aq.questions,
        },
        // v1.x:自由文本询问同理 —— composer 下一条提交捕获为回答。
        AskUserInput(ai) => UiEventKind::AskUserRequested {
            request_id: ai.request_id,
            prompt: ai.prompt,
            secret: ai.secret.unwrap_or(false),
        },
        // v1.12:挂起交互了结通知 —— 与请求事件按 `request_id` 配对(plan
        // 类别的 request_id 即 plan_id)。TTL 过期 / 取消 / 中断 / 通道关闭
        // 这些路径**没有**对应回执事件,不接这条线,本地挂起的审批弹条 /
        // 问题面板会永远挂着卡键盘。投影给 apply_event 无条件清理挂起态;
        // 非应答结局补 Notice 说明弹条为何消失。
        InteractionResolved(ev) => UiEventKind::InteractionResolved {
            request_id: ev.request_id,
            kind: ev.kind,
            outcome: ev.outcome,
        },
        // v1.12:上下文组成快照(六类估算分解;引擎按类别序列指纹去重,
        // 组成无变化时省略不发)。只存数据面(apply_event 记入
        // `context_usage.composition`,/status 渲染分解),不发 Notice ——
        // 组成随回合增长每回合都变,发通知等于刷屏。
        ContextComposition(ce) => UiEventKind::ContextComposition {
            categories: ce.categories,
        },
        TokenCount(tc) => {
            // v1.x:`turn_total` = 回合收尾补发的**累计**计量(provider /
            // credential_label / model 均 None)。它与逐次快照语义不同:
            // HUD「最近一次调用」、/status 的按模型累计与费用累计若把它
            // 一并计入会翻倍(协议字段文档明示)。TUI 无回合累计视图,
            // 此事件整条忽略,保持逐次快照的既有口径。
            if tc.turn_total {
                return None;
            }
            UiEventKind::TokenCount {
                input_tokens: tc.input_tokens,
                cached_tokens: tc.cached_tokens,
                cost_usd: tc.cost_usd,
                // v1.x:模型级统计 —— 透传实际命中的模型 spec。
                model: tc.model,
            }
        }
        SessionConfigured(sc) => UiEventKind::ContextWindowConfigured {
            window_size: sc.context_window_size,
            // sc.model 已包含完整模型名(如 `minimax/minimax-m3`),直接用。
            model: Some(sc.model.clone()),
        },
        PlanStep(ps) => UiEventKind::PlanStep {
            index: ps.index,
            total: ps.total,
            status: map_plan_step_status(ps.status),
            title: ps.title,
        },
        CollabStarted(cs) => UiEventKind::CollabStarted {
            id: cs.id,
            participants: cs.participants,
        },
        CollabFinished(cf) => UiEventKind::CollabFinished {
            id: cf.id,
            outcome: cf.outcome,
            rounds: cf.rounds,
        },
        // v1.4 子代理可观测(推送通道):父代理转发子代理中间进度。
        // F49:保留结构化投影(child_id / role / text)供 `/split` 快照分屏
        // 按子代理聚合最近输出;apply_event 仍以既有 `[子代理 role] text`
        // Notice 进对话流,主流程显示不变(分组视图留待后续迭代)。
        // Message 直接展示文本;ToolBegin/End 的 text 已是工具名,
        // 补省略号/完成标记区分方向。
        SubagentProgress(sp) => {
            let text = match sp.kind {
                zhuye_protocol::event_msg::SubagentProgressKind::Message => sp.text,
                zhuye_protocol::event_msg::SubagentProgressKind::ToolBegin => {
                    format!("{} …", sp.text)
                }
                zhuye_protocol::event_msg::SubagentProgressKind::ToolEnd => {
                    format!("{} ✓", sp.text)
                }
            };
            UiEventKind::SubagentProgress {
                child_id: sp.child_id,
                role: sp.role,
                text,
            }
        }
        // v1.4 子代理可观测(查询通道):状态快照 → /tasks 面板 agents
        // 列表实时刷新(apply_event 按 child_id upsert)。映射为本地投影。
        SubagentStatus(ev) => UiEventKind::SubagentStatusUpdate {
            children: ev
                .children
                .into_iter()
                .map(|c| crate::adapter::SubagentView {
                    id: c.child_id,
                    role: c.role,
                    running: matches!(c.state, zhuye_protocol::SubagentRunStateMirror::Running),
                    current_tool: c.current_tool,
                    iteration: c.iteration,
                    total_tokens: c.total_tokens,
                })
                .collect(),
        },
        // v1.x side-channel agent(协议三事件):后台旁路 agent 的生命周期
        // 以 Notice 行实时进对话流 —— 启动让用户知道有 agent 在后台跑,
        // 终态(Done / Cancelled / Error)必须可见,否则后台失败无从知晓。
        // 专门分组视图留待后续迭代;Status 查询应答 TUI 不发
        // `Op::QuerySideChannels`,按构造不可能到达,整条忽略。
        SideChannelStarted(e) => UiEventKind::Notice(format_side_channel_event(&e)),
        SideChannelFinished(e) => UiEventKind::Notice(format_side_channel_event(&e)),
        SideChannelStatus(_) => return None,
        // M4:v1.4 工具输出流式增量 → live 区 tail 渲染。开关
        // ZHUYE_CLI_TOOL_STREAM=0 关闭(默认开);关闭时保持旧行为,
        // ToolCallEnd 的完整输出仍是唯一展示路径,不会缺失内容。
        ToolCallOutputDelta(d) => {
            if tool_stream_enabled() {
                UiEventKind::ToolOutputDelta {
                    call_id: d.call_id,
                    delta: d.delta,
                }
            } else {
                return None;
            }
        }
        // v1.5:工具调用参数流式增量 → live 区渐进预览。core 在模型仍在
        // 生成 tool_use 参数时逐片转发,客户端据此渲染「正在写什么」,
        // 不必面对 `ToolCallBegin(args 恒 null)` 的黑盒等待。
        ToolCallArgsDelta(d) => {
            if tool_stream_enabled() {
                UiEventKind::ToolArgsDelta {
                    call_id: d.call_id,
                    delta: d.delta,
                }
            } else {
                return None;
            }
        }
        // MCP / LSP 生命周期事件(bootstrap 接线连接管理器后真实到达):
        // 除 Notice 外,McpServerStarted/Failed 还 upsert `state.mcp_servers`
        // 连接态快照,供 /mcp overlay 展示真实状态(此前 overlay 硬编码假列表)。
        McpServerStarted(e) => UiEventKind::McpServerStarted {
            server: e.server,
            tool_names: e.tool_names,
        },
        // 插件挂载成功(bootstrap_plugins per-plugin emit):与 MCP 上线
        // 同款通知行,让用户看到插件能力面(skills / commands 计数)。
        PluginLoaded(e) => UiEventKind::Notice(format!(
            "Plugin '{}' loaded (v{}, {}, {} skills, {} commands)",
            e.plugin, e.version, e.scope, e.skill_count, e.command_count
        )),
        McpServerFailed(e) => UiEventKind::McpServerFailed {
            server: e.server,
            error: e.error,
            will_retry: e.will_retry,
        },
        LspServerStarted(e) => UiEventKind::Notice(format!(
            "LSP server '{}' started ({})",
            e.server,
            e.language_ids.join(", ")
        )),
        LspServerFailed(e) => UiEventKind::Notice(format!(
            "LSP server '{}' failed: {}{}",
            e.server,
            e.error,
            if e.will_retry { " (will retry)" } else { "" }
        )),
        McpToolInvoked(_) => return None,
        // v1.x MCP elicitation:server 请求宿主用户交互(form 表单 / url 引导)。
        // 本构建暂无交互面(表单 UI 留待后续迭代),宿主装配侧按 fail-closed
        // v1.x MCP elicitation:投递给 TUI 渲染交互式表单或链接确认面板，
        // 用户裁决后通过 Op::McpElicitationResponse 解锁 waiter。
        McpElicitation(me) => UiEventKind::McpElicitationRequested {
            request_id: me.request_id,
            server: me.server,
            message: me.message,
            kind: me.kind,
        },
        // v1.5:`/rewind` 的回执 —— 回报实际截断的记录数,让用户确认
        // 对话回退已生效(会话 JSONL 的 .bak 备份由 writer 侧保证)。
        TurnRewound(e) => UiEventKind::Notice(match e.truncated_after {
            0 => "Rewound: nothing to drop (already at the last turn boundary).".to_string(),
            n => format!("Rewound: dropped {n} conversation record(s). A .bak backup was kept."),
        }),
        PermissionBubble(pb) => UiEventKind::Notice(match pb.args_preview {
            Some(args) if !args.trim().is_empty() => {
                format!("🟢 自动放行 [{:?}] {}({})", pb.risk, pb.tool_name, args)
            }
            _ => format!("🟢 自动放行 [{:?}] {}", pb.risk, pb.tool_name),
        }),
        CollabMessage(cm) => {
            let preview: String = cm.content.split_whitespace().collect::<Vec<_>>().join(" ");
            let short = if preview.chars().count() > 160 {
                let s: String = preview.chars().take(160).collect();
                format!("{s}…")
            } else {
                preview
            };
            UiEventKind::Notice(format!(
                "💬 讨论第 {} 轮 · {} ({}): {short}",
                cm.round, cm.from, cm.kind
            ))
        }
        ToolExecutionRequest(_) | ShutdownComplete => {
            return None;
        }
        // v1.x 流锚点恢复:恢复时发现结果未知的工具执行(进程中断/超时后
        // 无法确认),与 StreamRecovery* 同属恢复过程 —— Notice 提示留痕。
        ToolExecutionUncertain(e) => UiEventKind::Notice(format!(
            "🔄 流恢复 · 工具 `{}`(调用 {})结果未知,已按未结清处理",
            e.tool_name, e.call_id
        )),
        // 任务树预算快照:回合级预算记账遥测,TUI 暂无消费面
        // (token 用量走 TokenCount / StatusUpdate),整条丢弃。
        TaskBudgetSnapshot(_) => return None,
        // v1.x:配置热重载 —— 协议侧事件带「触发的文件 + 变更的段」。
        // 此前整条丢弃,用户改完配置不知道有没有生效。
        ConfigReloaded(cr) => UiEventKind::Notice(format!(
            "🔄 配置已重载({})· 变更段: {}",
            cr.path.display(),
            if cr.sections_changed.is_empty() {
                "(无)".to_string()
            } else {
                cr.sections_changed.join(", ")
            }
        )),
        // v1.0 多 Provider 路由 / v1.7 跨模型降级:换 credential、进冷却、
        // 全部失败、切到 fallback spec。协议侧文档明写「TUI 收到后画一行
        // status」—— 此前整条丢弃,用户配了 `[routing] fallbacks` 后自动
        // 降级却零提示。恢复类信号(冷却解除)不单独打扰。
        Routing(ev) => {
            if crate::views::routing_status::is_noteworthy(&ev) {
                UiEventKind::Notice(crate::views::routing_status::format_routing_event(&ev))
            } else {
                return None;
            }
        }
        // 自动压缩:必须让用户看见。此前整条丢弃,结果就是「上下文突然变短」
        // /「模型突然不记得前面说过什么」在界面上毫无解释,用户只能猜。
        // Claude Code 同样会显示 Compacting conversation…。
        ContextCompacted(cc) => UiEventKind::Notice(format!(
            "🗜 已压缩上下文:{} · 移除 {} 条消息 · {} → {} tokens",
            compact_strategy_label(&cc.strategy),
            cc.removed_messages,
            cc.before_tokens,
            cc.after_tokens
        )),
        // 配额耗尽:窗口上限 + 重置时间是用户唯一能据此决策的信息
        // (等 / 换 provider / 换 credential),整条丢弃等于让回合莫名停住。
        // 钱包余额类或 402 错误触发时 max_tokens/used_tokens 为 0,改用余额文案。
        QuotaExhausted(qe) => {
            let msg = if qe.max_tokens == 0 && qe.used_tokens == 0 {
                format!(
                    "⛔ 配额耗尽:{} credential '{}' · 余额/额度不足 · 窗口 {} 后重置",
                    qe.provider,
                    qe.label,
                    format_window_secs(qe.window_ends_secs)
                )
            } else {
                format!(
                    "⛔ 配额耗尽:{} credential '{}' · 已用 {}/{} tokens · 窗口 {} 后重置",
                    qe.provider,
                    qe.label,
                    qe.used_tokens,
                    qe.max_tokens,
                    format_window_secs(qe.window_ends_secs)
                )
            };
            UiEventKind::Notice(msg)
        }
        // v1.3 SDK:serve 在 per-turn 通道排空后发出的收尾标记,仅存在于
        // serve 模式的 SDK 客户端;TUI 内嵌运行不经 serve,按构造不可能收到。
        SubmissionClosed => return None,
        // v1.6.1 `/prompt list` 的应答:可用提示词层 + 当前模型生效层。
        // active_layers 只记录用户目录层的命中(内嵌层不记录),空 = 全部
        // 走内嵌默认。作为 Notice 进对话流(选择 overlay 留待后续迭代)。
        // v1.7:两级目录分组(工具 → 模型变体)非空时附分组摘要;空清单
        // (旧引擎 / 目录损坏)按 available 平铺,与协议退化口径一致。
        PromptList(pl) => UiEventKind::Notice({
            let groups = if pl.groups.is_empty() {
                String::new()
            } else {
                let summary: Vec<String> = pl
                    .groups
                    .iter()
                    .map(|g| format!("{}({})×{}", g.label, g.id, g.variants.len()))
                    .collect();
                format!(" · 分组: {}", summary.join(", "))
            };
            format!(
                "📋 提示词 · 模型 {} · 选择 {:?} · 方案 {} · 生效层: {} · 可用: {} {}{}",
                pl.current_spec,
                pl.selection,
                pl.profile,
                format_prompt_layers(&pl.active_layers),
                pl.available.join(", "),
                pl.fallback_reason.unwrap_or_default(),
                groups
            )
        }),
        // v1.6.1 `/prompt reload` 的应答:提示词库已重扫,下一 turn 即用
        // 新文案。action 为触发词(`reload`,预留聚焦切换的层名)。
        PromptSwitched(ps) => UiEventKind::Notice(format!(
            "🔄 提示词({}) · 选择 {:?} · 方案 {} · 生效层: {} {}",
            ps.action,
            ps.selection,
            ps.profile,
            format_prompt_layers(&ps.active_layers),
            ps.fallback_reason.unwrap_or_default(),
        )),
        // v1.x `Op::RescanExtensions` 的应答:skills 目录已重扫,回报
        // 重扫后的条目总数;commands 运行时重扫协议侧尚未接线(恒 false)。
        ExtensionsRescanned(er) => UiEventKind::Notice(format!(
            "♻ 扩展已重扫 · skills: {} 条 · commands: {}",
            er.skills,
            if er.commands {
                "已处理"
            } else {
                "未接线"
            },
        )),
        // F01 `Op::QueryGuardStats` 的应答:prompt_guard 裁决统计(安全段)。
        // `/status` 触发后由事件泵送达;guard 关闭时 enabled=false 计数全零。
        GuardStats(gs) => UiEventKind::Notice(format!(
            "🛡 prompt_guard: {} · 定义拦 {}/{} · 输出拦 {}/{}",
            if gs.enabled {
                "已开启(默认)"
            } else {
                "已关闭"
            },
            gs.definitions_blocked,
            gs.definitions_reviewed,
            gs.outputs_blocked,
            gs.outputs_reviewed,
        )),
        // v1.x prompt cache 保温:引擎主动推的诊断事件(无对应 Op),记录
        // 空闲期 / 回合内廉价重放刷新 provider prompt cache TTL 的决策与
        // 结果;与 TokenCount 的 cached_tokens 对照可验证保温收益。
        // 按动作给一行人读结论,`at` / `model` 等审计字段不在 TUI 展开。
        CacheWarming(cw) => UiEventKind::Notice({
            use zhuye_protocol::CacheWarmingAction as A;
            use zhuye_protocol::CacheWarmingPhase as P;
            let phase = match cw.phase {
                P::Turn => "回合内",
                P::Idle => "回合间",
            };
            match cw.action {
                A::Scheduled => format!("🔥 缓存保温周期已建立({phase})"),
                A::Executed => format!(
                    "🔥 缓存保温完成({phase})· 命中 {} tokens · 成本 ${:.6}",
                    cw.warm_cached_tokens.unwrap_or(0),
                    cw.warm_cost_usd.unwrap_or(0.0)
                ),
                A::Skipped => format!(
                    "🔥 缓存保温跳过({phase})· 原因:{}",
                    cw.reason.as_deref().unwrap_or("未知")
                ),
                A::Cancelled => format!(
                    "🔥 缓存保温取消({phase})· 原因:{}",
                    cw.reason.as_deref().unwrap_or("未知")
                ),
            }
        }),
        // v1.x 流锚点恢复(4):SSE 中断越过 provider 层重试边界后的恢复
        // 过程事件化,全部是可观察诊断事件,不改变既有 stream_error /
        // agent_message_reset 的语义与顺序 —— Notice 提示进度即可。
        StreamRecoveryStarted(sr) => UiEventKind::Notice(format!(
            "🔄 流恢复启动 · 第 {} 次尝试(原因:{})",
            sr.attempt, sr.reason_code
        )),
        StreamRecoveryAnchorSelected(sr) => UiEventKind::Notice(format!(
            "🔄 流恢复 · 选定锚点 {}(第 {} 次尝试)",
            sr.anchor.as_deref().unwrap_or("previous_message"),
            sr.attempt
        )),
        StreamRecoveryTailDiscarded(sr) => UiEventKind::Notice(format!(
            "🔄 流恢复 · 丢弃的尾部输出已留痕(正文 {} 字符 / 思考 {} 字符,resume 不回放)",
            sr.discarded_text_chars.unwrap_or(0),
            sr.discarded_thinking_chars.unwrap_or(0)
        )),
        StreamRecoveryRetryStarted(sr) => UiEventKind::Notice(format!(
            "🔄 流恢复 · 已从锚点重开请求{}",
            sr.retry_in_ms
                .map(|ms| format!(",建议等待 {ms} ms"))
                .unwrap_or_default()
        )),
        // v1.x background-watch: 后台任务状态流式上报，upsert 至 state.bg_tasks 并推送 Notice。
        BackgroundTaskUpdated(bg) => UiEventKind::BackgroundTaskUpdated {
            task_id: bg.task_id,
            kind: bg.kind,
            command: bg.command,
            status: match bg.status {
                zhuye_protocol::BackgroundTaskStatusMirror::Pending => {
                    crate::events::BgTaskStatus::Pending
                }
                zhuye_protocol::BackgroundTaskStatusMirror::Running => {
                    crate::events::BgTaskStatus::Running
                }
                zhuye_protocol::BackgroundTaskStatusMirror::Completed => {
                    crate::events::BgTaskStatus::Completed
                }
                zhuye_protocol::BackgroundTaskStatusMirror::Failed => {
                    crate::events::BgTaskStatus::Failed
                }
                zhuye_protocol::BackgroundTaskStatusMirror::Killed => {
                    crate::events::BgTaskStatus::Killed
                }
            },
            exit_code: bg.exit_code,
            elapsed_ms: bg.elapsed_ms,
            output_preview: bg.output_preview,
            auto_wake: bg.auto_wake,
        },
        // v0.1.20 `deliverables` 内建插件:回合收尾的工作区变更 + 显式交付物
        // 聚合摘要。这是用户判断「这一回合实际改了什么」的唯一结构化来源,
        // 必须可见 —— 渲染为一行 Notice;逐文件 diff 预览不在 TUI 展开
        // (巨型文件场景会刷屏),/diff 全屏视图继续走 ToolCallEnd 的 Diff 块旁路。
        WorkspaceChanges(wc) => {
            if wc.files.is_empty() && wc.presented_files.is_empty() {
                return None;
            }
            fn symbol(k: zhuye_protocol::event_msg::WorkspaceChangeKind) -> &'static str {
                use zhuye_protocol::event_msg::WorkspaceChangeKind as K;
                match k {
                    K::Added => "A",
                    K::Modified => "M",
                    K::Deleted => "D",
                    K::Renamed => "R",
                }
            }
            // 单行 Notice 由历史渲染侧自动换行;文件列表超 8 个后折叠计数,
            // 避免一次大改造把对话流顶走。
            const MAX_LISTED: usize = 8;
            let mut line = format!(
                "📦 回合交付物 · {} 个文件 · +{}/-{}",
                wc.files.len(),
                wc.total_added,
                wc.total_deleted,
            );
            for f in wc.files.iter().take(MAX_LISTED) {
                line.push_str(&format!(" · {} {}", symbol(f.kind), f.path));
            }
            if wc.files.len() > MAX_LISTED {
                line.push_str(&format!(" · …等 {} 个", wc.files.len() - MAX_LISTED));
            }
            if !wc.presented_files.is_empty() {
                line.push_str(&format!(" · ★ {}", wc.presented_files.join(", ")));
            }
            UiEventKind::Notice(line)
        }
        PluginsConfigured(pc) => UiEventKind::PluginsConfigured(pc),
        PluginState(ps) => UiEventKind::PluginState(ps),
        // Hook 生命周期事件:高频触发(每次工具调用都会跑),成功/放行不刷屏;
        // 仅在拒绝 / 询问 / 错误等非放行结果时留一行 Notice,便于排障。
        HookStarted(_) => return None,
        HookFinished(hf) => match hf.outcome.as_str() {
            "allow" => return None,
            outcome => UiEventKind::Notice(match hf.reason {
                Some(reason) if !reason.is_empty() => {
                    format!(
                        "🪝 Hook '{}' ({}) → {} ({reason})",
                        hf.hook_name, hf.event_kind, outcome
                    )
                }
                _ => format!(
                    "🪝 Hook '{}' ({}) → {}",
                    hf.hook_name, hf.event_kind, outcome
                ),
            }),
        },
        // 引导队列事件(Pillar 1-B):入队与排空反馈给用户确认注入状态。
        SteerQueued(sq) => UiEventKind::Notice(format!(
            "🧭 引导已入队({:?} · {} 项 · 队列深度 {})",
            sq.priority, sq.item_count, sq.queue_depth
        )),
        SteerDrained(sd) => {
            if sd.dropped_count > 0 {
                UiEventKind::Notice(format!(
                    "🧭 已注入 {} 条引导消息({}, 丢弃 {} 条)",
                    sd.drained_count, sd.boundary, sd.dropped_count
                ))
            } else {
                UiEventKind::Notice(format!(
                    "🧭 已注入 {} 条引导消息({})",
                    sd.drained_count, sd.boundary
                ))
            }
        }
        // 会话标题更新与时间线分叉回执。
        SessionTitleUpdated(st) => UiEventKind::Notice(format!("🏷 会话标题已更新: {}", st.title)),
        SessionForked(sf) => UiEventKind::Notice(match sf.branch_name {
            Some(ref branch) if !branch.is_empty() => format!(
                "🌿 会话已分叉 → {} (分支 {branch}, 还原 {} 个文件)",
                sf.child_session_id, sf.restored_files
            ),
            _ => format!(
                "🌿 会话已分叉 → {} (还原 {} 个文件)",
                sf.child_session_id, sf.restored_files
            ),
        }),
        // 查询应答与 serve 远程控制面事件:TUI 内嵌运行暂不发起对应 Op,有意忽略。
        PendingInteractions(_) | ToolExecutionCancel(_) | HookInvocationRequest(_) => {
            return None;
        }
        // 开放定制控制面事件:未认领的自定义事件以简洁 Notice 透出可见性。
        Custom(c) => UiEventKind::Notice(format!("🧩 Custom event: {}", c.kind)),
    };
    Some(UiEvent { kind })
}

/// 提示词层命中列表的人读形式:空列表 = 全部走内嵌默认层。
fn format_prompt_layers(layers: &[String]) -> String {
    if layers.is_empty() {
        "(内嵌默认)".to_string()
    } else {
        layers.join(", ")
    }
}

/// side-channel 事件载荷 → 人读一行。Started / Finished 两种消息共用
/// 同一载荷枚举,这里对四个变体都给出确定文案,不依赖外层消息判别。
fn format_side_channel_event(e: &zhuye_protocol::event_msg::SideChannelEvent) -> String {
    use zhuye_protocol::event_msg::SideChannelEvent as E;
    match e {
        E::Started {
            id,
            agent_name,
            prompt,
            ..
        } => format!("[旁路 agent 启动] {agent_name}({id}):{prompt}"),
        E::Done {
            id,
            summary: Some(summary),
            ..
        } => format!("[旁路 agent 完成] {id}:{summary}"),
        E::Done { id, .. } => format!("[旁路 agent 完成] {id}"),
        E::Cancelled { id, .. } => format!("[旁路 agent 已取消] {id}"),
        E::Error { id, message, .. } => format!("[旁路 agent 出错] {id}:{message}"),
    }
}

pub(super) fn format_content_blocks(blocks: &[ContentBlock]) -> String {
    let mut out = String::new();
    for block in blocks {
        if !out.is_empty() {
            out.push(' ');
        }
        match block {
            ContentBlock::Text { text } => out.push_str(text),
            ContentBlock::Image { mime_type, .. } => {
                out.push_str(&format!("[image: {mime_type}]"));
            }
            ContentBlock::Diff { unified_diff } => {
                if unified_diff.len() > 500 {
                    // 必须按 UTF-8 字符边界截断,否则多字节码点(CJK/emoji)中间切片会 panic。
                    // 与下方 2000 字节截断保持一致的 floor_char_boundary 模式。
                    let cut = floor_char_boundary(unified_diff, 500);
                    out.push_str(&unified_diff[..cut]);
                    out.push('…');
                } else {
                    out.push_str(unified_diff);
                }
            }
            ContentBlock::ToolUse { name, .. } => {
                out.push_str(&format!("[tool_use: {name}]"));
            }
            ContentBlock::ToolResult { call_id, output } => {
                let inner = format_content_blocks(&output.content);
                out.push_str(&format!("[tool:{call_id}: {inner}]"));
            }
        }
    }
    if out.len() > 2000 {
        let max_len = 2000usize.saturating_sub("…".len());
        let cut = floor_char_boundary(&out, max_len.min(out.len()));
        out.truncate(cut);
        out.push('…');
    }
    out
}

/// 1.89 MSRV 没有 `str::floor_char_boundary`,按字符边界回退。
pub(super) fn floor_char_boundary(value: &str, mut index: usize) -> usize {
    if index >= value.len() {
        return value.len();
    }
    while index > 0 && !value.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// 从工具产出的 content blocks 里抽取 unified_diff 原文(不截断)。
///
/// 与 `format_content_blocks` 不同,这里保留完整 diff(可能跨多个 Diff 块,
/// 用 `\n` 拼接),供 /diff 全屏视图。无 Diff 块 → `None`。
pub(super) fn extract_diff(blocks: &[ContentBlock]) -> Option<String> {
    let mut diffs: Vec<&str> = Vec::new();
    for block in blocks {
        if let ContentBlock::Diff { unified_diff } = block {
            if !unified_diff.trim().is_empty() {
                diffs.push(unified_diff.as_str());
            }
        }
    }
    if diffs.is_empty() {
        None
    } else {
        Some(diffs.join("\n"))
    }
}

/// 协议 PlanStepStatus → 本地 PlanStepStatus(供 /tasks overlay)。
pub(super) fn map_plan_step_status(
    s: zhuye_protocol::PlanStepStatus,
) -> crate::events::PlanStepStatus {
    use zhuye_protocol::PlanStepStatus as P;
    match s {
        P::Pending => crate::events::PlanStepStatus::Pending,
        P::InProgress => crate::events::PlanStepStatus::InProgress,
        P::Done => crate::events::PlanStepStatus::Done,
        P::Skipped => crate::events::PlanStepStatus::Skipped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zhuye_protocol::{ContentBlock, ToolOutput};

    #[test]
    fn format_window_secs_is_human_readable() {
        assert_eq!(format_window_secs(0), "已重置");
        assert_eq!(format_window_secs(45), "45s");
        assert_eq!(format_window_secs(605), "10m 5s");
        assert_eq!(format_window_secs(3725), "1h 2m 5s");
    }

    #[test]
    fn compact_strategy_label_covers_all_variants() {
        use zhuye_protocol::ContextCompactedStrategy as S;
        assert_eq!(compact_strategy_label(&S::Noop), "no-op");
        assert_eq!(compact_strategy_label(&S::Microcompact), "microcompact");
        assert_eq!(compact_strategy_label(&S::SmartPrune), "smart prune");
        assert_eq!(compact_strategy_label(&S::LlMSummarize), "LLM 摘要");
    }

    #[test]
    fn context_compacted_becomes_visible_notice() {
        // 回归:ContextCompacted 曾被整条丢弃 —— 用户看到的是「上下文突然变短」
        // /「模型突然不记得前面的话」,界面上没有任何解释。
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::ContextCompacted(
                zhuye_protocol::ContextCompactedEvent {
                    strategy: zhuye_protocol::ContextCompactedStrategy::SmartPrune,
                    removed_messages: 7,
                    before_tokens: 90_000,
                    after_tokens: 20_000,
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("smart prune"), "{text}");
        assert!(text.contains("7"), "{text}");
        assert!(text.contains("90000"), "{text}");
        assert!(text.contains("20000"), "{text}");
    }

    #[test]
    fn quota_exhausted_becomes_visible_notice() {
        // 同上:配额耗尽被丢弃时,回合只会莫名停住,用户拿不到任何可决策信息。
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::QuotaExhausted(
                zhuye_protocol::QuotaExhaustedEvent {
                    provider: "anthropic".into(),
                    label: "plan-a".into(),
                    used_tokens: 1_000_000,
                    max_tokens: 1_000_000,
                    window_ends_secs: 3_600,
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("anthropic"), "{text}");
        assert!(text.contains("plan-a"), "{text}");
        assert!(text.contains("1h 0m 0s"), "{text}");
    }

    #[test]
    fn quota_exhausted_wallet_mode_omits_zero_token_ratio() {
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::QuotaExhausted(
                zhuye_protocol::QuotaExhaustedEvent {
                    provider: "group-a".into(),
                    label: "wallet-1".into(),
                    used_tokens: 0,
                    max_tokens: 0,
                    window_ends_secs: 3_600,
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("余额/额度不足"), "{text}");
        assert!(!text.contains("0/0"), "{text}");
    }

    #[test]
    fn approval_request_keeps_subagent_source() {
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::ApprovalRequest(
                zhuye_protocol::ApprovalRequestEvent {
                    request_id: "req-1".into(),
                    kind: zhuye_protocol::ApprovalKind::Tool {
                        tool_name: "bash".into(),
                        args: serde_json::json!({"cmd": "ls"}),
                    },
                    risk: zhuye_protocol::RiskLevel::Medium,
                    source_role: Some("explorer".into()),
                    source_session_id: Some("abcdef012345".into()),
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        match out.kind {
            UiEventKind::ApprovalNeeded {
                summary,
                source_role,
                source_session_id,
                ..
            } => {
                assert!(
                    summary.contains("子代理 explorer"),
                    "通知摘要应带来源角色: {summary}"
                );
                assert_eq!(source_role.as_deref(), Some("explorer"));
                assert_eq!(source_session_id.as_deref(), Some("abcdef012345"));
            }
            other => panic!("期望 ApprovalNeeded,得到 {other:?}"),
        }
    }

    #[test]
    fn prompt_list_becomes_visible_notice() {
        // v1.6.1:`/prompt list` 的应答必须可见 —— 可用层 + 生效层是用户
        // 编辑 `.zhuye/prompts/*.md` 时唯一的事实来源。
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::PromptList(zhuye_protocol::PromptListEvent {
                available: vec!["default".into(), "claude".into()],
                current_spec: "anthropic/claude-sonnet-5-5".into(),
                active_layers: vec!["claude".into()],
                selection: zhuye_protocol::PromptSelection::Default,
                profile: "default".into(),
                fallback_reason: None,
                // v1.7 两级目录分组:空 = 按可用层平铺(退化口径)。
                groups: Vec::new(),
            }),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("claude-sonnet-5-5"), "{text}");
        assert!(text.contains("claude"), "{text}");
        assert!(text.contains("default"), "{text}");
    }

    #[test]
    fn prompt_list_empty_active_layers_means_embedded_default() {
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::PromptList(zhuye_protocol::PromptListEvent {
                available: vec!["default".into()],
                current_spec: "openai/gpt-5.6".into(),
                active_layers: vec![],
                selection: zhuye_protocol::PromptSelection::Default,
                profile: "default".into(),
                fallback_reason: None,
                groups: Vec::new(),
            }),
        );
        let out = convert_event(ev).unwrap();
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("(内嵌默认)"), "{text}");
    }

    #[test]
    fn prompt_switched_becomes_visible_notice() {
        // v1.6.1:`/prompt reload` 的应答 —— 用户需要确认重扫已生效。
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::PromptSwitched(
                zhuye_protocol::PromptSwitchedEvent {
                    action: "reload".into(),
                    active_layers: vec!["claude".into()],
                    selection: zhuye_protocol::PromptSelection::Default,
                    profile: "default".into(),
                    fallback_reason: None,
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("reload"), "{text}");
        assert!(text.contains("claude"), "{text}");
    }

    // ── v1.x side-channel 事件转换回归(develop 接线) ────────────────────

    #[test]
    fn side_channel_started_becomes_visible_notice() {
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "id-sc",
            EventMsg::SideChannelStarted(zhuye_protocol::event_msg::SideChannelEvent::Started {
                id: "side-1".into(),
                agent_name: "reviewer".into(),
                prompt: "审查本次改动".into(),
                started_at_ms: 0,
            }),
        );
        let ui = convert_event(ev).expect("SideChannelStarted 不应被丢弃");
        let text = match &ui.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("reviewer"), "{text}");
        assert!(text.contains("side-1"), "{text}");
        assert!(text.contains("审查本次改动"), "{text}");
    }

    #[test]
    fn side_channel_finished_variants_all_carry_detail() {
        use zhuye_protocol::event_msg::{EventMsg, SideChannelEvent};
        // Done 带 summary:必须进 Notice 且含 summary。
        let done = zhuye_protocol::Event::new(
            "id-done",
            EventMsg::SideChannelFinished(SideChannelEvent::Done {
                id: "side-2".into(),
                finished_at_ms: 9,
                summary: Some("通过".into()),
            }),
        );
        let ui = convert_event(done).expect("SideChannelFinished(Done) 不应被丢弃");
        let text = match &ui.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("side-2"), "{text}");
        assert!(text.contains("通过"), "{text}");

        // Error 必须进 Notice 且含错误信息 —— 后台失败不可静默。
        let err = zhuye_protocol::Event::new(
            "id-err",
            EventMsg::SideChannelFinished(SideChannelEvent::Error {
                id: "side-3".into(),
                finished_at_ms: 9,
                message: "boom".into(),
            }),
        );
        let ui = convert_event(err).expect("SideChannelFinished(Error) 不应被丢弃");
        let text = match &ui.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("side-3"), "{text}");
        assert!(text.contains("boom"), "{text}");

        // Cancelled 同理可见。
        let cancelled = zhuye_protocol::Event::new(
            "id-cancel",
            EventMsg::SideChannelFinished(SideChannelEvent::Cancelled {
                id: "side-4".into(),
                finished_at_ms: 9,
            }),
        );
        let ui = convert_event(cancelled).expect("SideChannelFinished(Cancelled) 不应被丢弃");
        assert!(matches!(ui.kind, UiEventKind::Notice(_)));
    }

    #[test]
    fn side_channel_status_query_reply_is_dropped() {
        // Status 是 `Op::QuerySideChannels` 的应答;TUI 不发该 Op,
        // 按构造不可能到达 —— 保持整条丢弃。
        use zhuye_protocol::event_msg::{EventMsg, SideChannelStatusSnapshot};
        let ev = zhuye_protocol::Event::new(
            "id-status",
            EventMsg::SideChannelStatus(SideChannelStatusSnapshot::default()),
        );
        assert!(convert_event(ev).is_none(), "Status 应答应被丢弃");
    }

    fn diff_block(s: &str) -> ContentBlock {
        ContentBlock::Diff {
            unified_diff: s.to_string(),
        }
    }

    #[test]
    fn format_content_blocks_truncates_multibyte_diff_on_char_boundary() {
        // 构造一个长度 > 500 字节、且 500 字节处正好落在多字节 UTF-8 码点
        // (U+4E2D「中」= 0xE4 0xB8 0xAD) 内部的 diff。旧实现按字节切片
        // `&s[..500]` 在此处会 panic;floor_char_boundary 必须回退到字符边界。
        // 前 498 字节为 ASCII('a' * 498),随后「中」占字节 498/499/500,
        // 即 byte 500 是「中」的尾字节(0xAD),切片点落在多字节码点内部。
        let prefix = "a".repeat(498);
        let diff = format!("{prefix}中中");
        assert_eq!(diff.len(), 504, "前置条件:总长 504 字节");
        assert_eq!(
            diff.as_bytes()[500],
            0xAD,
            "前置条件:byte 500 是「中」的尾字节(码点内部)"
        );

        let out = format_content_blocks(&[diff_block(&diff)]);
        assert!(out.ends_with('…'), "截断后应以省略号结尾");
        // 截断点必须回退到 498(最后一个完整 ASCII 字符),保留「a…」而非半个字符。
        assert!(out.ends_with("a…"), "截断应在字符边界,实际结尾:{:?}", out);
        // 且不应 panic(本测试若能跑到断言即说明未 panic)。
    }

    #[test]
    fn format_content_blocks_truncates_pure_ascii_diff() {
        // 纯 ASCII diff 截断点恰好在 500,行为不变(回退到自身)。
        let diff = "a".repeat(600);
        let out = format_content_blocks(&[diff_block(&diff)]);
        assert!(out.ends_with('…'));
        // 纯 ASCII 下截断后长度应为 500 + 1('…')。
        let body = out.strip_suffix('…').unwrap();
        assert_eq!(body.chars().count(), 500);
    }

    #[test]
    fn format_content_blocks_keeps_short_diff_intact() {
        let diff = "--- a/foo\n+++ b/foo\n@@ -1 +1 @@\n-old\n+new";
        let out = format_content_blocks(&[diff_block(diff)]);
        assert_eq!(out, diff);
        assert!(!out.ends_with('…'));
    }

    #[test]
    fn extract_diff_none_when_no_diff_blocks() {
        let blocks = vec![ContentBlock::Text {
            text: "hello".into(),
        }];
        assert_eq!(extract_diff(&blocks), None);
    }

    #[test]
    fn extract_diff_returns_full_unified_diff() {
        let blocks = vec![diff_block("--- a/foo\n+++ b/foo\n@@ -1 +1 @@\n-old\n+new")];
        let out = extract_diff(&blocks).unwrap();
        assert!(out.contains("--- a/foo"));
        assert!(out.contains("+new"));
        assert!(!out.ends_with('…'), "不应截断");
    }

    #[test]
    fn extract_diff_skips_empty_diffs() {
        let blocks = vec![diff_block("   \n  "), diff_block("real diff")];
        let out = extract_diff(&blocks).unwrap();
        assert_eq!(out, "real diff");
    }

    #[test]
    fn extract_diff_joins_multiple_diffs() {
        let blocks = vec![diff_block("diff1"), diff_block("diff2")];
        let out = extract_diff(&blocks).unwrap();
        assert!(out.contains("diff1"));
        assert!(out.contains("diff2"));
    }

    #[test]
    fn toolcallend_diff_preserved_through_convert() {
        // 端到端:ToolCallEnd 带 Diff 块 → UiEventKind::ToolCompleted.diff 有值。
        let te = zhuye_protocol::ToolCallEndEvent {
            call_id: "c1".into(),
            output: ToolOutput {
                content: vec![diff_block("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b")],
                is_error: false,
                metadata: serde_json::Value::Null,
                elapsed_ms: 5,
            },
            is_error: false,
            elapsed_ms: 5,
            child_id: None,
            // Protocol v0 additive:本轮不涉及参数回填,置 None。
            args: None,
        };
        let ev =
            zhuye_protocol::Event::new("id", zhuye_protocol::event_msg::EventMsg::ToolCallEnd(te));
        let ui = convert_event(ev).unwrap();
        match ui.kind {
            UiEventKind::ToolCompleted { diff, .. } => {
                assert!(diff.is_some(), "diff 应被保留");
                assert!(diff.unwrap().contains("+b"));
            }
            _ => panic!("expected ToolCompleted"),
        }
    }

    // ── v1.x Plan mode 事件转换回归 ─────────────────────────────────────

    #[test]
    fn convert_plan_ready_carries_plan_id_and_markdown() {
        use zhuye_protocol::event_msg::EventMsg;
        use zhuye_protocol::{event_msg::PlanReadyEvent, item::PlanId};
        let ev = zhuye_protocol::Event::new(
            "id-pr",
            EventMsg::PlanReady(PlanReadyEvent {
                plan_id: PlanId::default(),
                markdown: "# plan body".into(),
                path: None,
            }),
        );
        let ui = convert_event(ev).unwrap();
        match ui.kind {
            UiEventKind::PlanReady {
                plan_id,
                markdown,
                path: _,
            } => {
                assert!(!plan_id.is_empty(), "plan_id 应非空");
                assert_eq!(markdown, "# plan body");
            }
            other => panic!("expected PlanReady, got {other:?}"),
        }
    }

    #[test]
    fn convert_permission_mode_changed_not_dropped() {
        // 回归:此前 PermissionModeChanged 在 conversion 里 return None(丢弃)。
        use zhuye_protocol::PermissionMode;
        use zhuye_protocol::event_msg::EventMsg;
        use zhuye_protocol::event_msg::PermissionModeChangedEvent;
        let ev = zhuye_protocol::Event::new(
            "id-pmc",
            EventMsg::PermissionModeChanged(PermissionModeChangedEvent {
                from: PermissionMode::Auto,
                to: PermissionMode::Plan,
            }),
        );
        let ui = convert_event(ev).expect("PermissionModeChanged 不应再被丢弃");
        match ui.kind {
            UiEventKind::PermissionModeChanged { from, to } => {
                assert_eq!(from, PermissionMode::Auto);
                assert_eq!(to, PermissionMode::Plan);
            }
            other => panic!("expected PermissionModeChanged, got {other:?}"),
        }
    }

    #[test]
    fn convert_plan_approved_and_rejected_not_dropped() {
        use zhuye_protocol::event_msg::EventMsg;
        use zhuye_protocol::event_msg::{PlanApprovedEvent, PlanRejectedEvent};
        use zhuye_protocol::item::PlanId;

        let ev_a = zhuye_protocol::Event::new(
            "id-pa",
            EventMsg::PlanApproved(PlanApprovedEvent {
                plan_id: PlanId::default(),
            }),
        );
        let ui_a = convert_event(ev_a).expect("PlanApproved 不应被丢弃");
        assert!(matches!(ui_a.kind, UiEventKind::PlanApproved { .. }));

        let ev_r = zhuye_protocol::Event::new(
            "id-pr",
            EventMsg::PlanRejected(PlanRejectedEvent {
                plan_id: PlanId::default(),
                reason: Some("nope".into()),
            }),
        );
        let ui_r = convert_event(ev_r).expect("PlanRejected 不应被丢弃");
        match ui_r.kind {
            UiEventKind::PlanRejected { reason, .. } => assert_eq!(reason.as_deref(), Some("nope")),
            other => panic!("expected PlanRejected, got {other:?}"),
        }
    }

    // ── v1.x 问答事件转换(agent 阻塞等待,必须转交互事件而非 Notice) ──

    fn sample_question(multi: bool) -> zhuye_protocol::Question {
        zhuye_protocol::Question::new(
            "Approach",
            "Use which approach?",
            vec![
                zhuye_protocol::QuestionOption {
                    label: "Fast".into(),
                    description: "quick but rough".into(),
                    preview: None,
                },
                zhuye_protocol::QuestionOption {
                    label: "Thorough".into(),
                    description: "slow but solid".into(),
                    preview: None,
                },
            ],
            multi,
        )
        .unwrap()
    }

    #[test]
    fn convert_ask_user_question_routes_to_panel_event() {
        use zhuye_protocol::event_msg::{AskUserQuestionEvent, EventMsg};
        let ev = zhuye_protocol::Event::new(
            "id-q",
            EventMsg::AskUserQuestion(AskUserQuestionEvent::new(
                "req-1",
                vec![sample_question(false)],
            )),
        );
        let ui = convert_event(ev).expect("AskUserQuestion 不应被丢弃");
        match ui.kind {
            UiEventKind::QuestionAsked {
                request_id,
                questions,
            } => {
                assert_eq!(request_id, "req-1");
                assert_eq!(questions.len(), 1);
                assert_eq!(questions[0].options.len(), 2);
            }
            other => panic!("expected QuestionAsked, got {other:?}"),
        }
    }

    #[test]
    fn convert_ask_user_input_routes_to_composer_capture_event() {
        use zhuye_protocol::event_msg::AskUserInputEvent;
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "id-ai",
            EventMsg::AskUserInput(AskUserInputEvent {
                request_id: "req-2".into(),
                prompt: "paste your token".into(),
                secret: Some(true),
                placeholder: None,
            }),
        );
        let ui = convert_event(ev).expect("AskUserInput 不应被丢弃");
        match ui.kind {
            UiEventKind::AskUserRequested {
                request_id,
                prompt,
                secret,
            } => {
                assert_eq!(request_id, "req-2");
                assert_eq!(prompt, "paste your token");
                assert!(secret, "secret 缺省按 false,显式 Some(true) 应保留");
            }
            other => panic!("expected AskUserRequested, got {other:?}"),
        }
    }

    /// F01:`guard_stats` 应答 → 一行安全段 Notice(开启态 + 四计数)。
    #[test]
    fn guard_stats_becomes_visible_notice() {
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::GuardStats(zhuye_protocol::GuardStatsEvent {
                enabled: true,
                definitions_blocked: 2,
                definitions_reviewed: 1,
                outputs_blocked: 5,
                outputs_reviewed: 3,
            }),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("prompt_guard"), "{text}");
        assert!(text.contains("已开启"), "{text}");
        assert!(text.contains('2') && text.contains('5'), "{text}");
    }

    /// F01:guard 关闭态文案 —— 不能把「关闭」渲染成「已开启」。
    #[test]
    fn guard_stats_disabled_says_so() {
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::GuardStats(
                zhuye_protocol::GuardStatsEvent::default(),
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("已关闭"), "{text}");
    }

    // ── v1.12:挂起交互了结 + 上下文组成(additive 协议变体的投影)──

    #[test]
    fn interaction_resolved_projects_structured_event() {
        // 了结通知必须保留结构化三元组(request_id / kind / outcome),
        // 不能降级成 Notice 文本 —— apply_event 按 id 精确清理挂起投影。
        use zhuye_protocol::{InteractionKind, InteractionOutcome};
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::InteractionResolved(
                zhuye_protocol::InteractionResolvedEvent {
                    request_id: "req-1".into(),
                    kind: InteractionKind::Tool {
                        tool_name: "bash".into(),
                    },
                    outcome: InteractionOutcome::Expired,
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        match out.kind {
            UiEventKind::InteractionResolved {
                request_id,
                kind,
                outcome,
            } => {
                assert_eq!(request_id, "req-1");
                assert_eq!(
                    kind,
                    InteractionKind::Tool {
                        tool_name: "bash".into()
                    }
                );
                assert_eq!(outcome, InteractionOutcome::Expired);
            }
            other => panic!("期望 InteractionResolved,得到 {other:?}"),
        }
    }

    #[test]
    fn context_composition_projects_categories() {
        // 组成快照只投影数据面(apply_event 存 context_usage,/status 渲染),
        // 不在这里降级成 Notice 刷屏。
        use zhuye_protocol::{CompositionCategory, CompositionCategoryId};
        let ev = zhuye_protocol::Event::new(
            "t",
            zhuye_protocol::event_msg::EventMsg::ContextComposition(
                zhuye_protocol::ContextCompositionEvent {
                    categories: vec![
                        CompositionCategory {
                            id: CompositionCategoryId::SystemPrompt,
                            tokens: 1_200,
                        },
                        CompositionCategory {
                            id: CompositionCategoryId::Messages,
                            tokens: 3_400,
                        },
                    ],
                },
            ),
        );
        let out = convert_event(ev).expect("应转换为 UiEvent");
        match out.kind {
            UiEventKind::ContextComposition { categories } => {
                assert_eq!(categories.len(), 2);
                assert_eq!(categories[0].id, CompositionCategoryId::SystemPrompt);
                assert_eq!(categories[0].tokens, 1_200);
                assert_eq!(categories[1].id, CompositionCategoryId::Messages);
                assert_eq!(categories[1].tokens, 3_400);
            }
            other => panic!("期望 ContextComposition,得到 {other:?}"),
        }
    }

    #[test]
    fn convert_mcp_elicitation_form_becomes_interactive_request() {
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::McpElicitation(zhuye_protocol::McpElicitationEvent {
                request_id: "req-1".into(),
                server: "github".into(),
                message: "需要仓库授权".into(),
                kind: zhuye_protocol::McpElicitationKind::Form {
                    fields: vec![
                        zhuye_protocol::McpElicitationField {
                            name: "token".into(),
                            title: None,
                            description: None,
                            required: true,
                            kind: zhuye_protocol::McpElicitationFieldKind::Text { secret: true },
                        },
                        zhuye_protocol::McpElicitationField {
                            name: "ttl".into(),
                            title: None,
                            description: None,
                            required: false,
                            kind: zhuye_protocol::McpElicitationFieldKind::Number { integer: true },
                        },
                    ],
                },
            }),
        );
        let out = convert_event(ev).expect("McpElicitation 不应被丢弃");
        match out.kind {
            UiEventKind::McpElicitationRequested {
                request_id,
                server,
                message,
                kind: zhuye_protocol::McpElicitationKind::Form { fields },
            } => {
                assert_eq!(request_id, "req-1");
                assert_eq!(server, "github");
                assert_eq!(message, "需要仓库授权");
                assert_eq!(fields.len(), 2);
            }
            other => panic!("期望 McpElicitationRequested,得到 {other:?}"),
        }
    }

    #[test]
    fn convert_mcp_elicitation_link_preserves_url() {
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::McpElicitation(zhuye_protocol::McpElicitationEvent {
                request_id: "req-2".into(),
                server: "oauth".into(),
                message: "去浏览器完成登录".into(),
                kind: zhuye_protocol::McpElicitationKind::Link {
                    url: "https://example.com/auth".into(),
                },
            }),
        );
        let out = convert_event(ev).expect("McpElicitation 不应被丢弃");
        match out.kind {
            UiEventKind::McpElicitationRequested {
                kind: zhuye_protocol::McpElicitationKind::Link { url },
                ..
            } => {
                assert_eq!(url, "https://example.com/auth");
            }
            other => panic!("期望 McpElicitationRequested::Link,得到 {other:?}"),
        }
    }

    #[test]
    fn permission_bubble_and_collab_message_render_as_notices() {
        use zhuye_protocol::event_msg::{CollabMessageEvent, EventMsg, PermissionBubbleEvent};
        use zhuye_protocol::item::RiskLevel;
        let pb = zhuye_protocol::Event::new(
            "b",
            EventMsg::PermissionBubble(PermissionBubbleEvent {
                tool_name: "read".into(),
                args_preview: Some("path=src/lib.rs".into()),
                risk: RiskLevel::Low,
            }),
        );
        let pb_ui = convert_event(pb).expect("PermissionBubble 应转为 Notice");
        assert!(matches!(
            pb_ui.kind,
            UiEventKind::Notice(ref t) if t.contains("read") && t.contains("path=src/lib.rs")
        ));

        let cm = zhuye_protocol::Event::new(
            "c",
            EventMsg::CollabMessage(CollabMessageEvent {
                id: "d-1".into(),
                from: "architect".into(),
                kind: "utterance".into(),
                content: "suggest splitting storage module".into(),
                round: 1,
                token_usage: None,
            }),
        );
        let cm_ui = convert_event(cm).expect("CollabMessage 应转为 Notice");
        assert!(matches!(
            cm_ui.kind,
            UiEventKind::Notice(ref t) if t.contains("architect") && t.contains("suggest splitting")
        ));
    }

    #[test]
    fn convert_cache_warming_executed_notice_reports_hit_and_cost() {
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::CacheWarming(zhuye_protocol::CacheWarmingEvent {
                action: zhuye_protocol::CacheWarmingAction::Executed,
                phase: zhuye_protocol::CacheWarmingPhase::Idle,
                reason: None,
                prompt_tokens: Some(12_000),
                warm_cached_tokens: Some(11_500),
                warm_cost_usd: Some(0.001_2),
                expected_savings_usd: None,
                model: None,
                at: std::time::SystemTime::UNIX_EPOCH,
            }),
        );
        let out = convert_event(ev).expect("CacheWarming 不应被丢弃");
        match out.kind {
            UiEventKind::Notice(text) => {
                assert!(text.contains("11500"), "应含命中 tokens:{text}");
                assert!(text.contains("回合间"), "应含保温阶段:{text}");
                assert!(text.contains('$'), "应含成本:{text}");
            }
            other => panic!("期望 Notice,得到 {other:?}"),
        }
    }

    #[test]
    fn convert_cache_warming_skipped_notice_reports_reason() {
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::CacheWarming(zhuye_protocol::CacheWarmingEvent {
                action: zhuye_protocol::CacheWarmingAction::Skipped,
                phase: zhuye_protocol::CacheWarmingPhase::Turn,
                reason: Some("below_threshold".into()),
                prompt_tokens: None,
                warm_cached_tokens: None,
                warm_cost_usd: None,
                expected_savings_usd: None,
                model: None,
                at: std::time::SystemTime::UNIX_EPOCH,
            }),
        );
        let out = convert_event(ev).expect("CacheWarming 不应被丢弃");
        match out.kind {
            UiEventKind::Notice(text) => {
                assert!(text.contains("跳过"), "应说明跳过:{text}");
                assert!(text.contains("below_threshold"), "应含原因码:{text}");
            }
            other => panic!("期望 Notice,得到 {other:?}"),
        }
    }

    #[test]
    fn convert_stream_recovery_family_renders_progress() {
        // 恢复过程 4 事件全部渲染为 Notice 进度行,不丢弃也不改变
        // stream_error / agent_message_reset 的既有语义。
        use zhuye_protocol::event_msg::EventMsg;
        let mk = |attempt: u32| zhuye_protocol::StreamRecoveryEvent {
            attempt,
            reason_code: "provider_stream_error".into(),
            transient: Some("provider_stream_error".into()),
            anchor: Some("previous_message".into()),
            discarded_text_chars: Some(120),
            discarded_thinking_chars: Some(30),
            retry_in_ms: Some(800),
        };
        let cases = [
            (
                EventMsg::StreamRecoveryStarted(mk(1)),
                vec!["流恢复启动", "第 1 次尝试", "provider_stream_error"],
            ),
            (
                EventMsg::StreamRecoveryAnchorSelected(mk(1)),
                vec!["锚点", "previous_message"],
            ),
            (
                EventMsg::StreamRecoveryTailDiscarded(mk(1)),
                vec!["留痕", "120", "30"],
            ),
            (
                EventMsg::StreamRecoveryRetryStarted(mk(1)),
                vec!["重开请求", "800"],
            ),
        ];
        for (msg, expects) in cases {
            let ev = zhuye_protocol::Event::new("t", msg);
            let out = convert_event(ev).expect("流恢复事件不应被丢弃");
            match out.kind {
                UiEventKind::Notice(text) => {
                    for expect in expects {
                        assert!(text.contains(expect), "Notice 应含「{expect}」:{text}");
                    }
                }
                other => panic!("期望 Notice,得到 {other:?}"),
            }
        }
    }

    #[test]
    fn convert_tool_execution_uncertain_renders_notice() {
        // 流恢复时发现结果未知的工具执行:渲染为 Notice 留痕,含工具名与调用 id。
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::ToolExecutionUncertain(zhuye_protocol::ToolExecutionUncertainEvent {
                session_id: zhuye_protocol::ThreadId::new(),
                turn_id: zhuye_protocol::TurnId::new(),
                call_id: "call_42".into(),
                tool_name: "shell".into(),
            }),
        );
        let out = convert_event(ev).expect("ToolExecutionUncertain 不应被丢弃");
        match out.kind {
            UiEventKind::Notice(text) => {
                assert!(text.contains("流恢复"), "应说明场景:{text}");
                assert!(text.contains("shell"), "应含工具名:{text}");
                assert!(text.contains("call_42"), "应含调用 id:{text}");
            }
            other => panic!("期望 Notice,得到 {other:?}"),
        }
    }

    #[test]
    fn convert_task_budget_snapshot_is_dropped() {
        // 任务树预算快照:回合级记账遥测,TUI 无消费面,整条丢弃不进历史。
        use zhuye_protocol::event_msg::EventMsg;
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::TaskBudgetSnapshot(zhuye_protocol::TaskBudgetSnapshotEvent {
                task_id: "task-1".into(),
                turn_id: zhuye_protocol::TurnId::new(),
                estimated_tokens: 100,
                actual_tokens: 90,
                reserved_tokens: 10,
                unknown_estimated_tokens: 0,
                unknown_calls: 0,
                estimate_overrun_tokens: 0,
                dispatched_subagents: 1,
            }),
        );
        assert!(convert_event(ev).is_none(), "预算快照应被丢弃");
    }

    #[test]
    fn background_task_updated_maps_all_statuses_and_fields() {
        // background-watch: 后台任务五种状态与字段应完整透传至 UiEventKind。
        use crate::events::BgTaskStatus;
        use zhuye_protocol::{
            BackgroundTaskEvent, BackgroundTaskStatusMirror, event_msg::EventMsg,
        };

        let cases = [
            (BackgroundTaskStatusMirror::Pending, BgTaskStatus::Pending),
            (BackgroundTaskStatusMirror::Running, BgTaskStatus::Running),
            (
                BackgroundTaskStatusMirror::Completed,
                BgTaskStatus::Completed,
            ),
            (BackgroundTaskStatusMirror::Failed, BgTaskStatus::Failed),
            (BackgroundTaskStatusMirror::Killed, BgTaskStatus::Killed),
        ];
        for (proto_status, expected_status) in cases {
            let ev = zhuye_protocol::Event::new(
                "t",
                EventMsg::BackgroundTaskUpdated(BackgroundTaskEvent {
                    task_id: "bg-1".into(),
                    kind: "bash".into(),
                    command: "echo ok".into(),
                    status: proto_status,
                    exit_code: Some(0),
                    elapsed_ms: 123,
                    output_preview: Some("ok".into()),
                    auto_wake: true,
                }),
            );
            let out = convert_event(ev).expect("BackgroundTaskUpdated 不应被丢弃");
            match out.kind {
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
                    assert_eq!(task_id, "bg-1");
                    assert_eq!(kind, "bash");
                    assert_eq!(command, "echo ok");
                    assert_eq!(status, expected_status);
                    assert_eq!(exit_code, Some(0));
                    assert_eq!(elapsed_ms, 123);
                    assert_eq!(output_preview.as_deref(), Some("ok"));
                    assert!(auto_wake);
                }
                other => panic!("期望 BackgroundTaskUpdated, 得到 {other:?}"),
            }
        }
    }

    #[test]
    fn workspace_changes_renders_summary_notice() {
        // v0.1.20 deliverables:回合收尾工作区变更摘要必须可见 ——
        // 含文件数 / 行数统计 / 逐文件状态符号 / 超 8 个折叠 / 显式交付物标注。
        use zhuye_protocol::event_msg::{
            EventMsg, WorkspaceChangeFile, WorkspaceChangeKind, WorkspaceChangesEvent,
        };
        let files: Vec<WorkspaceChangeFile> = (0..10)
            .map(|i| WorkspaceChangeFile {
                path: format!("src/file{i}.rs"),
                kind: if i % 2 == 0 {
                    WorkspaceChangeKind::Added
                } else {
                    WorkspaceChangeKind::Modified
                },
                added_lines: 3,
                deleted_lines: 1,
                presented: i == 0,
                diff_preview: None,
            })
            .collect();
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::WorkspaceChanges(WorkspaceChangesEvent {
                turn_id: zhuye_protocol::TurnId::new(),
                workspace: "/tmp/ws".into(),
                files,
                total_added: 30,
                total_deleted: 10,
                presented_files: vec!["src/file0.rs".into()],
            }),
        );
        let out = convert_event(ev).expect("WorkspaceChanges 不应被丢弃");
        let text = match &out.kind {
            UiEventKind::Notice(t) => t.clone(),
            other => panic!("期望 Notice,得到 {other:?}"),
        };
        assert!(text.contains("回合交付物"), "{text}");
        assert!(text.contains("10 个文件"), "{text}");
        assert!(text.contains("+30"), "{text}");
        assert!(text.contains("-10"), "{text}");
        assert!(text.contains("A src/file0.rs"), "{text}");
        assert!(
            text.contains("M src/file7.rs"),
            "最后一个列出项(第 8 个):{text}"
        );
        assert!(
            !text.contains("src/file8.rs"),
            "超出上限的文件应折叠不列出:{text}"
        );
        assert!(text.contains("…等 2 个"), "超过 8 个文件后折叠计数:{text}");
        assert!(text.contains("★ src/file0.rs"), "显式交付物应标注:{text}");
    }

    #[test]
    fn workspace_changes_empty_is_dropped() {
        // 无变更且无显式交付物时,插件聚合的空摘要不应进对话流刷屏。
        use zhuye_protocol::event_msg::{EventMsg, WorkspaceChangesEvent};
        let ev = zhuye_protocol::Event::new(
            "t",
            EventMsg::WorkspaceChanges(WorkspaceChangesEvent {
                turn_id: zhuye_protocol::TurnId::new(),
                workspace: "/tmp/ws".into(),
                files: Vec::new(),
                total_added: 0,
                total_deleted: 0,
                presented_files: Vec::new(),
            }),
        );
        assert!(convert_event(ev).is_none(), "空摘要应被丢弃");
    }

    #[test]
    fn turn_aborted_distinguishes_from_turn_complete_and_preserves_error_reason() {
        use zhuye_protocol::{AbortReason, TurnAbortedEvent, TurnId, event_msg::EventMsg};
        let ev_interrupt = zhuye_protocol::Event::new(
            "t1",
            EventMsg::TurnAborted(TurnAbortedEvent {
                turn_id: TurnId::new(),
                reason: AbortReason::UserInterrupt,
            }),
        );
        assert_eq!(
            convert_event(ev_interrupt).unwrap().kind,
            UiEventKind::TurnAborted { reason: None }
        );

        let ev_err = zhuye_protocol::Event::new(
            "t2",
            EventMsg::TurnAborted(TurnAbortedEvent {
                turn_id: TurnId::new(),
                reason: AbortReason::Error {
                    code: "policy_denied".into(),
                    message: "blocked by hook".into(),
                },
            }),
        );
        assert_eq!(
            convert_event(ev_err).unwrap().kind,
            UiEventKind::TurnAborted {
                reason: Some("policy_denied: blocked by hook".into()),
            }
        );
    }

    #[test]
    fn background_wake_turn_started_sets_flag() {
        // bg-wake-* 唤醒回合的 TurnStarted 应标记 is_background_wake = true，
        // 普通用户回合标记为 false。
        use zhuye_protocol::{TurnId, TurnStartedEvent, event_msg::EventMsg};
        let tid = TurnId::new();
        let wake = convert_event(zhuye_protocol::Event::new(
            "bg-wake-abc",
            EventMsg::TurnStarted(TurnStartedEvent {
                turn_id: tid,
                user_message_id: None,
            }),
        ))
        .unwrap();
        assert!(matches!(
            wake.kind,
            UiEventKind::TurnStarted {
                turn_id,
                is_background_wake: true
            } if turn_id == tid
        ));

        let normal = convert_event(zhuye_protocol::Event::new(
            "user-1",
            EventMsg::TurnStarted(TurnStartedEvent {
                turn_id: tid,
                user_message_id: None,
            }),
        ))
        .unwrap();
        assert!(matches!(
            normal.kind,
            UiEventKind::TurnStarted {
                turn_id,
                is_background_wake: false
            } if turn_id == tid
        ));
    }

    #[test]
    fn plugins_configured_and_plugin_state_convert_cleanly() {
        use zhuye_protocol::{BundledPluginStatus, PluginsConfiguredEvent, event_msg::EventMsg};
        let payload = PluginsConfiguredEvent {
            profile: "pure".into(),
            active_plugins: vec!["goal-mode".into()],
            disabled_plugins: vec!["plan-mode".into()],
            bundled_plugins: vec![BundledPluginStatus {
                name: "goal-mode".into(),
                default_enabled: true,
                enabled: true,
                disabled_explicitly: false,
            }],
            ui_hints: vec![],
        };

        let configured = convert_event(zhuye_protocol::Event::new(
            "cfg-1",
            EventMsg::PluginsConfigured(payload.clone()),
        ))
        .unwrap();
        assert_eq!(
            configured.kind,
            UiEventKind::PluginsConfigured(payload.clone())
        );

        let state = convert_event(zhuye_protocol::Event::new(
            "q-1",
            EventMsg::PluginState(payload.clone()),
        ))
        .unwrap();
        assert_eq!(state.kind, UiEventKind::PluginState(payload));
    }

    #[test]
    fn v028_protocol_events_convert_cleanly() {
        use zhuye_protocol::{
            CustomEvent, HookFinishedEvent, HookInvocationRequestEvent, HookStartedEvent,
            PendingInteractionsEvent, SessionForkedEvent, SessionTitleSource,
            SessionTitleUpdatedEvent, SteerDrainedEvent, SteerQueuedEvent, SteeringPriorityMirror,
            ThreadId, ToolExecutionCancelEvent, TurnId, event_msg::EventMsg,
        };
        // HookStarted 静默;HookFinished 仅 allow 静默,deny 输出 Notice。
        assert!(
            convert_event(zhuye_protocol::Event::new(
                "h-1",
                EventMsg::HookStarted(HookStartedEvent {
                    call_id: "c1".into(),
                    hook_name: "guard".into(),
                    event_kind: "PreToolUse".into(),
                    at_ms: 1,
                }),
            ))
            .is_none()
        );
        assert!(
            convert_event(zhuye_protocol::Event::new(
                "h-2",
                EventMsg::HookFinished(HookFinishedEvent {
                    call_id: "c1".into(),
                    hook_name: "guard".into(),
                    event_kind: "PreToolUse".into(),
                    elapsed_ms: 2,
                    outcome: "allow".into(),
                    reason: None,
                }),
            ))
            .is_none()
        );
        let denied = convert_event(zhuye_protocol::Event::new(
            "h-3",
            EventMsg::HookFinished(HookFinishedEvent {
                call_id: "c2".into(),
                hook_name: "guard".into(),
                event_kind: "PreToolUse".into(),
                elapsed_ms: 3,
                outcome: "deny".into(),
                reason: Some("blocked".into()),
            }),
        ))
        .unwrap();
        assert!(matches!(denied.kind, UiEventKind::Notice(msg) if msg.contains("blocked")));

        let queued = convert_event(zhuye_protocol::Event::new(
            "s-1",
            EventMsg::SteerQueued(SteerQueuedEvent {
                priority: SteeringPriorityMirror::Step,
                item_count: 1,
                queue_depth: 2,
            }),
        ))
        .unwrap();
        assert!(matches!(queued.kind, UiEventKind::Notice(msg) if msg.contains("队列深度 2")));

        let drained = convert_event(zhuye_protocol::Event::new(
            "s-2",
            EventMsg::SteerDrained(SteerDrainedEvent {
                turn_id: TurnId::new(),
                boundary: "step_boundary".into(),
                drained_count: 2,
                dropped_count: 1,
            }),
        ))
        .unwrap();
        assert!(
            matches!(drained.kind, UiEventKind::Notice(msg) if msg.contains("2 条") && msg.contains("丢弃 1"))
        );

        let title = convert_event(zhuye_protocol::Event::new(
            "t-1",
            EventMsg::SessionTitleUpdated(SessionTitleUpdatedEvent {
                session_id: ThreadId::new(),
                title: "重构插件安装".into(),
                source: SessionTitleSource::User,
            }),
        ))
        .unwrap();
        assert!(matches!(title.kind, UiEventKind::Notice(msg) if msg.contains("重构插件安装")));

        let forked = convert_event(zhuye_protocol::Event::new(
            "f-1",
            EventMsg::SessionForked(SessionForkedEvent {
                parent_session_id: ThreadId::new(),
                child_session_id: ThreadId::new(),
                fork_turn_id: None,
                branch_name: Some("exp".into()),
                git_commit_sha: None,
                restored_files: 3,
            }),
        ))
        .unwrap();
        assert!(
            matches!(forked.kind, UiEventKind::Notice(msg) if msg.contains("分支 exp") && msg.contains("3 个文件"))
        );

        assert!(
            convert_event(zhuye_protocol::Event::new(
                "p-1",
                EventMsg::PendingInteractions(PendingInteractionsEvent {
                    session_id: ThreadId::new(),
                    interactions: vec![],
                }),
            ))
            .is_none()
        );
        assert!(
            convert_event(zhuye_protocol::Event::new(
                "r-1",
                EventMsg::ToolExecutionCancel(ToolExecutionCancelEvent {
                    call_id: "c1".into(),
                    reason: Some("timeout".into()),
                }),
            ))
            .is_none()
        );
        assert!(
            convert_event(zhuye_protocol::Event::new(
                "r-2",
                EventMsg::HookInvocationRequest(HookInvocationRequestEvent {
                    invocation_id: "inv-1".into(),
                    hook_name: "remote".into(),
                    event_kind: "PreToolUse".into(),
                    payload: serde_json::json!({}),
                }),
            ))
            .is_none()
        );

        let custom = convert_event(zhuye_protocol::Event::new(
            "c-1",
            EventMsg::Custom(CustomEvent {
                kind: "acme.ping".into(),
                payload: serde_json::json!({}),
            }),
        ))
        .unwrap();
        assert!(matches!(custom.kind, UiEventKind::Notice(msg) if msg.contains("acme.ping")));
    }
}
