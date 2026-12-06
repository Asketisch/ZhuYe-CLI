//! v1.x Tier 4.5: 各种 picker overlay widgets。
//!
//! 所有 picker 复用 `plan_approval_block` 的居中覆盖层布局(由各文件内
//! `centered_rect` helper 实现),由 `tui/overlay.rs` 在主布局之上调用。

pub mod checkpoint_overlay;
pub mod copy_history;
pub mod fork_rewind;
pub mod image_picker;
pub mod keymap_picker;
pub mod mcp_overlay;
pub mod plugin_overlay;
pub mod skills_hub;
pub mod statusline_picker;
pub mod theme_picker;
pub mod traces_overlay;

/// `--dump-slash-registry` 审计使用的 picker 标题清单条目。
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct PickerManifestEntry {
    pub module: &'static str,
    pub title: &'static str,
}

/// 11 个 picker 的权威标题清单（直接引用各模块导出的 `OVERLAY_TITLE` 常量）。
pub const PICKER_MANIFEST: &[PickerManifestEntry] = &[
    PickerManifestEntry {
        module: "checkpoint_overlay",
        title: checkpoint_overlay::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "copy_history",
        title: copy_history::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "fork_rewind",
        title: fork_rewind::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "image_picker",
        title: image_picker::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "keymap_picker",
        title: keymap_picker::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "mcp_overlay",
        title: mcp_overlay::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "plugin_overlay",
        title: plugin_overlay::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "skills_hub",
        title: skills_hub::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "statusline_picker",
        title: statusline_picker::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "theme_picker",
        title: theme_picker::OVERLAY_TITLE,
    },
    PickerManifestEntry {
        module: "traces_overlay",
        title: traces_overlay::OVERLAY_TITLE,
    },
];
