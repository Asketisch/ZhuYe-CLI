//! `zhuye-cli discussion ...` —— 多 agent 讨论（`run` 执行与 `ls` 历史列表）。
//!
//! v1.x 接线：submodule 的 `zhuye_discussion::cli::run` 与
//! `zhuye_rollout::index::list_sessions_with_discussion` 为共享库入口，
//! 本模块只做参数转发与列表展示，不复刻 orchestrator。

use std::path::PathBuf;

use super::util::truncate_chars;

/// `zhuye-cli discussion run --config <path> [--out <path>]`。
///
/// 未配置 provider 时共享 API 降级跑 `run_noop`（状态机跑通、transcript 为空）
/// —— 离线 / CI 友好，不报错。
pub async fn run(config: PathBuf, output: Option<PathBuf>) -> anyhow::Result<()> {
    zhuye_discussion::cli::run(&config, output.as_deref()).await?;
    Ok(())
}

/// `zhuye-cli discussion ls [--discussion-id <UUID>]` —— 列出含讨论记录的会话。
pub fn ls(discussion_id: Option<&str>) -> anyhow::Result<()> {
    let base = zhuye_rollout::path::default_base();
    let sessions = if let Some(id) = discussion_id {
        zhuye_rollout::index::list_sessions_with_discussion(&base, id)?
    } else {
        zhuye_rollout::index::list_sessions(&base)?
    };
    if sessions.is_empty() {
        println!("(no sessions found under {})", base.display());
        return Ok(());
    }
    println!(
        "{:<36}  {:<32}  {:<12}  {:>6}",
        "session_id", "model", "started", "msgs"
    );
    for s in &sessions {
        let model = truncate_chars(&s.model, 32);
        println!(
            "{:<36}  {:<32}  {:<12}  {:>6}",
            s.session_id,
            model,
            s.started_at.format("%Y-%m-%d"),
            s.message_count,
        );
    }
    Ok(())
}
