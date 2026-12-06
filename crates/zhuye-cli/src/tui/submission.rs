//! AgentThread 提交与事件流泵收敛边界。
//!
//! 除 `Op::PromptCommand` 外，其余全部向引擎提交指令与用户消息的路径共用
//! [`spawn_submission`] / [`spawn_user_text_submission`] / [`emit_op`]，
//! 统一在 TUI 退出时通过 `tx.send().is_err()` 退出，避免多处复制泵循环。

use std::sync::Arc;

use tokio::sync::mpsc;
use zhuye_core::AgentThread;
use zhuye_plugin::runtime::SharedPluginRuntime;
use zhuye_protocol::{Op, PromptAction, Submission};

use super::conversion;
use crate::adapter::UiEvent;

async fn drain_submission(
    thread: Arc<AgentThread>,
    tx: mpsc::UnboundedSender<UiEvent>,
    sub: Submission,
) {
    let mut handle = thread.submit(sub).await;
    while let Some(protocol_event) = handle.next().await {
        if let Some(ui_event) = conversion::convert_event(protocol_event) {
            if tx.send(ui_event).is_err() {
                break;
            }
        }
    }
}

/// 将 `Submission` 派发给 `AgentThread` 并将响应事件流泵回 `event_tx`。
///
/// 采用 `tokio::spawn` fire-and-forget：当 TUI 退出时 `event_tx` 接收端被 drop，
/// 所有派生任务通过 `tx.send().is_err()` 自然退出，无需等待完成。
pub(crate) fn spawn_submission(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    sub: Submission,
) {
    let thread = Arc::clone(thread);
    let tx = event_tx.clone();
    tokio::spawn(drain_submission(thread, tx, sub));
}

/// 派发单条协议操作 `Op`（生成唯一 submission id 后复用 [`spawn_submission`]）。
pub(crate) fn emit_op(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    op: Op,
) {
    let sub = Submission::with_id(uuid::Uuid::new_v4().to_string(), op);
    spawn_submission(thread, event_tx, sub);
}

/// 插件 slash 命令展开（镜像 zhuye-exec serve 的 `expand_plugin_submission`）：
/// 仅处理以 `/` 开头的文本 —— 命中已挂载插件命令时替换为命令 md 正文并
/// 标注 `source_command`；未命中任何命令原样提交；命中但命令文件不可读时
/// warn 后原样提交（交互式 TUI 不吞用户输入，与 serve 的降级语义一致）。
async fn expand_plugin_submission(
    plugin_runtime: &SharedPluginRuntime,
    text: String,
) -> Submission {
    if !text.starts_with('/') {
        return Submission::user_input(text);
    }
    // 先快照命令注册表并尽快释放 runtime 锁 —— 展开期间的文件 IO 不占锁。
    let registry = {
        let guard = plugin_runtime.lock().await;
        match guard.as_ref() {
            Some(rt) => rt.commands(),
            None => return Submission::user_input(text),
        }
    };
    match zhuye_plugin::expand_user_input(&text, &registry) {
        None => Submission::user_input(text),
        Some(Ok(expanded)) => {
            tracing::info!(command = %expanded.name, "tui: plugin command expanded");
            Submission::user_input(expanded.body).with_source_command(expanded.name)
        }
        Some(Err(e)) => {
            tracing::warn!(error = %e, "tui: 插件命令展开失败,原样提交");
            Submission::user_input(text)
        }
    }
}

/// 异步展开可能的插件 slash 命令并将用户文本提交给 `AgentThread`。
pub(crate) fn spawn_user_text_submission(
    thread: &Arc<AgentThread>,
    event_tx: &mpsc::UnboundedSender<UiEvent>,
    plugin_runtime: &SharedPluginRuntime,
    text: String,
) {
    let thread = Arc::clone(thread);
    let tx = event_tx.clone();
    let plugin_runtime = Arc::clone(plugin_runtime);
    tokio::spawn(async move {
        let sub = expand_plugin_submission(&plugin_runtime, text).await;
        drain_submission(thread, tx, sub).await;
    });
}

/// 提交 `Op::PromptCommand` 并立即 `drop(handle)`。
///
/// 不可复用 [`spawn_submission`] 排空 per-submission 通道：引擎会把 `PromptList` /
/// `PromptSwitched` 同时发往 per-submission 通道与会话扇出，主循环的 `subscribe_session`
/// 已在消费；若此处再排空会导致每条 Notice 重复入列两次。
pub(crate) fn submit_prompt_action(thread: &Arc<AgentThread>, action: PromptAction) {
    let thread = Arc::clone(thread);
    tokio::spawn(async move {
        let sub = Submission::with_id(
            uuid::Uuid::new_v4().to_string(),
            Op::PromptCommand { action },
        );
        drop(thread.submit(sub).await);
    });
}
