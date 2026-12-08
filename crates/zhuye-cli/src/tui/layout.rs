//! 底部视口叠放布局单一事实源。
//!
//! 统一 `run_async`（inline 视口高度计算）、`draw`、`draw_fullscreen` 与
//! 鼠标审批区命中测试四处的高度与行槽计算，防止渲染与点击区漂移。

use std::rc::Rc;

use ratatui::layout::{Constraint, Direction, Layout, Rect};

use crate::events::UiState;
use crate::history_render::statusline;
use crate::views::interaction_widgets::{
    approval_block_height, ask_user_bar_height, mcp_elicitation_block_height, question_panel_height,
};

/// 底部视口从上到下的各槽行高。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BottomStackLayout {
    pub live_h: u16,
    pub plan_approval_h: u16,
    pub approval_h: u16,
    pub question_h: u16,
    pub ask_user_h: u16,
    pub mcp_elicitation_h: u16,
    pub composer_h: u16,
    pub status_h: u16,
}

impl BottomStackLayout {
    /// 基于当前 `UiState`、终端宽度、屏幕总高与预先算好的 `live_h` 计算各槽高度。
    pub(crate) fn compute(state: &UiState, width: u16, screen_height: u16, live_h: u16) -> Self {
        let plan_approval_h = if state.pending.plan_approval.is_some() {
            3
        } else {
            0
        };
        let approval_h = state
            .pending
            .approval
            .as_ref()
            .map(approval_block_height)
            .unwrap_or(0);
        let question_h = state
            .pending
            .question
            .as_ref()
            .map(question_panel_height)
            .unwrap_or(0);
        let ask_user_h = if state.pending.ask_user.is_some() {
            ask_user_bar_height()
        } else {
            0
        };
        let mcp_elicitation_h = state
            .pending
            .mcp_elicitation
            .as_ref()
            .map(mcp_elicitation_block_height)
            .unwrap_or(0);
        let composer_h = state.composer.desired_height(width);
        let status_h = statusline::hud_height(screen_height);

        Self {
            live_h,
            plan_approval_h,
            approval_h,
            question_h,
            ask_user_h,
            mcp_elicitation_h,
            composer_h,
            status_h,
        }
    }

    /// 所有底部槽之和（未经屏幕高度钳制）。
    pub(crate) fn raw_height(&self) -> u16 {
        self.live_h
            .saturating_add(self.plan_approval_h)
            .saturating_add(self.approval_h)
            .saturating_add(self.question_h)
            .saturating_add(self.ask_user_h)
            .saturating_add(self.mcp_elicitation_h)
            .saturating_add(self.composer_h)
            .saturating_add(self.status_h)
    }

    /// `run_async` 为 inline 视口申请的最终高度（钳制到 `[1, screen_height]`）。
    pub(crate) fn inline_viewport_height(&self, screen_height: u16) -> u16 {
        self.raw_height().min(screen_height).max(1)
    }

    /// 审批条下方全部槽的总高度（供底部锚定反推 hint 行）。
    pub(crate) fn below_approval_height(&self) -> u16 {
        self.status_h
            .saturating_add(self.composer_h)
            .saturating_add(self.mcp_elicitation_h)
            .saturating_add(self.ask_user_h)
            .saturating_add(self.question_h)
    }

    /// inline 模式切分（index 0 为 live 区）。
    pub(crate) fn split_inline(&self, area: Rect) -> Rc<[Rect]> {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(self.live_h),
                Constraint::Length(self.plan_approval_h),
                Constraint::Length(self.approval_h),
                Constraint::Length(self.question_h),
                Constraint::Length(self.ask_user_h),
                Constraint::Length(self.mcp_elicitation_h),
                Constraint::Length(self.composer_h),
                Constraint::Length(self.status_h),
            ])
            .split(area)
    }

    /// 全屏模式切分（index 0 为顶部历史区 `Min(0)`，其余与 inline 相同）。
    pub(crate) fn split_fullscreen(&self, area: Rect) -> Rc<[Rect]> {
        Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(0),
                Constraint::Length(self.live_h),
                Constraint::Length(self.plan_approval_h),
                Constraint::Length(self.approval_h),
                Constraint::Length(self.question_h),
                Constraint::Length(self.ask_user_h),
                Constraint::Length(self.mcp_elicitation_h),
                Constraint::Length(self.composer_h),
                Constraint::Length(self.status_h),
            ])
            .split(area)
    }

    /// 返回审批条内 `[Y]es / [N]o / ...` 提示行的绝对屏幕行号（被裁剪或无审批时返回 `None`）。
    pub(crate) fn approval_hint_row(&self, viewport: Rect) -> Option<u16> {
        if self.approval_h == 0 {
            return None;
        }
        let below = self.below_approval_height();
        // hint 是审批块（带边框）的最后一条内行：块底往上第 2 行。
        let hint_row = viewport.bottom().saturating_sub(below + 2);
        // 极小屏钳制防御：hint 行必须仍在视口内，且审批块未被截断。
        if hint_row < viewport.y + 1 || (below + self.approval_h) > viewport.height {
            return None;
        }
        Some(hint_row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::PendingApproval;

    #[test]
    fn edit_approval_inline_viewport_matches_draw_and_mouse_hit_row() {
        // 回归：run_async 曾硬编码 approval_h = 5，导致 Edit/Write 审批（6-12 行）
        // 在 inline 模式下视口偏矮、diff 预览被裁且鼠标点击审批永久失效。
        let mut state = UiState::default();
        state.pending.approval = Some(PendingApproval {
            id: "edit-1".into(),
            summary: "Edit: src/lib.rs".into(),
            kind: zhuye_protocol::ApprovalKind::Tool {
                tool_name: "edit".into(),
                args: serde_json::json!({
                    "path": "src/lib.rs",
                    "old_string": "a\nb",
                    "new_string": "x\ny\nz",
                }),
            },
            source_role: None,
            source_session_id: None,
        });

        let stack = BottomStackLayout::compute(&state, 80, 34, 0);
        // 3 基础内行 + 2 边框 + 1 路径 + 2 删除 + 3 新增 = 11 行
        assert_eq!(stack.approval_h, 11);
        let vh = stack.inline_viewport_height(34);
        assert_eq!(vh, stack.raw_height());

        let viewport = Rect::new(0, 34 - vh, 80, vh);
        let rects = stack.split_inline(viewport);
        let approval_rect = rects[2];
        assert_eq!(approval_rect.height, 11);

        // approval_hint_row 必须精确落在 approval_rect 底边框上方第 1 行内行。
        let hint_row = stack.approval_hint_row(viewport).expect("必须命中");
        assert_eq!(hint_row, approval_rect.bottom() - 2);
    }
}
