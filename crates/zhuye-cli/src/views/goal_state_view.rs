//! 目标模式状态的人读渲染(v1.5 目标状态快照读口接线)。
//!
//! 背景:submodule 的 `AgentThread::goal_snapshot()` 返回
//! `zhuye_goal::GoalState` —— 目标文本、状态、累计 token、goal turn 数、
//! 连续 blocked 计数、每轮 LLM 判定历史。协议侧文档明写这是给 GUI 用的
//! 「权威读口」:此前 GUI 只能靠前端投影猜「目标模式是否活跃」,答不出
//! 「跑到第几轮 / LM 判定是什么 / 累计多少 token / 被什么卡住」。
//!
//! 本模块只做纯格式化(无 IO、无全局状态),便于单测覆盖。

use zhuye_goal::{GoalState, GoalStatus, GoalTurnRecord, GoalVerdict};

/// `/goal` 的用法提示(两条分发通道共用)。
pub const GOAL_USAGE: &str =
    "/goal: 用法 /goal <objective> [--verify <cmd>] [--budget <tokens>]  (如 /goal 重构鉴权模块)";

/// 把目标状态快照格式化成给人看的多行文本。
///
/// 形态示例:
/// ```text
/// /goal: 目标模式 · active
///   目标: refactor auth module
///   进度: 3 turn(s) · 12.4k tokens
///   校验: 未达成(剩 2 项待办)
///   阻塞: 连 2 回合受阻(阈值 3)
/// ```
///
/// 无活跃目标时返回一句明确的说明(而不是空串)。
pub fn format_goal_state(state: &GoalState) -> String {
    let mut out = format!("/goal: 目标模式 · {}\n", status_label(state.status));
    out.push_str(&format!("  目标: {}\n", state.goal));
    out.push_str(&format!(
        "  进度: {} turn(s) · {} tokens",
        state.turn_count, state.tokens_used
    ));
    if let Some(cmd) = &state.verify_command {
        out.push_str(&format!("\n  校验命令: {cmd}"));
    }
    if let Some(budget) = state.token_budget {
        out.push_str(&format!(
            "\n  token 预算: {} / {}",
            state.tokens_used, budget
        ));
    } else {
        // 引擎自 e790f44c 起：未设预算不再套用 DEFAULT_TOKEN_BUDGET 误停。
        out.push_str("\n  token 预算: 不设上限");
    }
    // 3-strike 计数:未达阈值时也要显示(让用户知道还差几次)。
    if state.consecutive_blocked_turns > 0 {
        out.push_str(&format!(
            "\n  阻塞: 连 {} 回合受阻(阈值 {})",
            state.consecutive_blocked_turns,
            zhuye_goal::BLOCKED_THRESHOLD
        ));
    }
    if state.consecutive_no_progress_turns > 0 {
        out.push_str(&format!(
            "\n  停滞: 连 {} 回合无工具进展(阈值 {})",
            state.consecutive_no_progress_turns,
            zhuye_goal::NO_PROGRESS_THRESHOLD
        ));
    }
    // 最近一轮判定:给出「LM 认为还差什么」。
    if let Some(last) = state.turns.last() {
        out.push_str(&format!("\n  最近判定: {}", format_verdict(&last.verdict)));
        if let Some(passed) = last.command_passed {
            out.push_str(&format!(
                " · 校验命令 {}",
                if passed { "通过" } else { "未通过" }
            ));
        }
    }
    out
}

/// 目标状态的人读标签。
pub fn status_label(status: GoalStatus) -> &'static str {
    match status {
        GoalStatus::Active => "进行中",
        GoalStatus::Paused => "已暂停",
        GoalStatus::Blocked => "受阻",
        GoalStatus::BudgetLimited => "预算耗尽",
        GoalStatus::Complete => "已完成",
    }
}

/// LLM 判定的人读形式。
pub fn format_verdict(v: &GoalVerdict) -> String {
    match v {
        GoalVerdict::Met { evidence } => {
            if evidence.is_empty() {
                "已达成".to_string()
            } else {
                format!("已达成({} 条证据)", evidence.len())
            }
        }
        GoalVerdict::Unmet { remaining } => {
            if remaining.is_empty() {
                "未达成".to_string()
            } else {
                format!("未达成(剩 {} 项)", remaining.len())
            }
        }
        GoalVerdict::Blocked { reason } => format!("受阻({reason})"),
    }
}

/// 单轮 goal 记录的一行摘要(供历史面板 / 日志)。
pub fn format_turn_record(r: &GoalTurnRecord) -> String {
    format!(
        "turn {} · {} · {}",
        r.turn_index,
        status_label(r.status_after),
        format_verdict(&r.verdict)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn state() -> GoalState {
        GoalState::new(
            "refactor auth module",
            Some("cargo test".into()),
            Some(50_000),
        )
    }

    #[test]
    fn active_state_shows_goal_and_progress() {
        let s = state();
        let out = format_goal_state(&s);
        assert!(out.contains("目标模式 · 进行中"));
        assert!(out.contains("refactor auth module"));
        assert!(out.contains("0 turn(s)"));
        assert!(out.contains("cargo test"));
        assert!(out.contains("token 预算: 0 / 50000"));
    }

    #[test]
    fn blocked_counter_is_shown_even_below_threshold() {
        let mut s = state();
        s.consecutive_blocked_turns = 2;
        let out = format_goal_state(&s);
        assert!(out.contains("连 2 回合受阻"));
        assert!(out.contains("阈值 3"));
    }

    #[test]
    fn unset_budget_is_called_out_as_unlimited() {
        let mut s = state();
        s.token_budget = None;
        let out = format_goal_state(&s);
        assert!(out.contains("token 预算: 不设上限"), "{out}");
        assert!(!out.contains("500000"), "未设预算不得套用默认上限: {out}");
    }

    #[test]
    fn no_progress_counter_is_shown() {
        let mut s = state();
        s.consecutive_no_progress_turns = 2;
        let out = format_goal_state(&s);
        assert!(out.contains("连 2 回合无工具进展"), "{out}");
        assert!(out.contains("阈值 3"), "{out}");
    }

    #[test]
    fn last_verdict_is_surfaced() {
        let mut s = state();
        s.turns.push(GoalTurnRecord {
            turn_index: 1,
            status_after: GoalStatus::Active,
            verdict: GoalVerdict::Unmet {
                remaining: vec!["a".into(), "b".into()],
            },
            command_passed: Some(false),
            tokens_used_this_turn: 1234,
            at: Utc::now(),
        });
        let out = format_goal_state(&s);
        assert!(out.contains("最近判定: 未达成(剩 2 项)"));
        assert!(out.contains("校验命令 未通过"));
    }

    #[test]
    fn met_verdict_with_evidence_counts_items() {
        let v = GoalVerdict::Met {
            evidence: vec!["e1".into()],
        };
        assert_eq!(format_verdict(&v), "已达成(1 条证据)");
    }

    #[test]
    fn empty_evidence_renders_plain_met() {
        let v = GoalVerdict::Met { evidence: vec![] };
        assert_eq!(format_verdict(&v), "已达成");
    }

    #[test]
    fn blocked_verdict_includes_reason() {
        let v = GoalVerdict::Blocked {
            reason: "缺依赖".into(),
        };
        assert_eq!(format_verdict(&v), "受阻(缺依赖)");
    }

    #[test]
    fn status_labels_cover_all_variants() {
        assert_eq!(status_label(GoalStatus::Active), "进行中");
        assert_eq!(status_label(GoalStatus::Paused), "已暂停");
        assert_eq!(status_label(GoalStatus::Blocked), "受阻");
        assert_eq!(status_label(GoalStatus::BudgetLimited), "预算耗尽");
        assert_eq!(status_label(GoalStatus::Complete), "已完成");
    }

    #[test]
    fn turn_record_line_is_stable() {
        let r = GoalTurnRecord {
            turn_index: 2,
            status_after: GoalStatus::Blocked,
            verdict: GoalVerdict::Blocked { reason: "x".into() },
            command_passed: None,
            tokens_used_this_turn: 0,
            at: Utc::now(),
        };
        assert_eq!(format_turn_record(&r), "turn 2 · 受阻 · 受阻(x)");
    }
}
