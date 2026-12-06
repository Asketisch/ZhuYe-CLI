//! 审批相关 app-server 载荷的窄转换辅助函数。
//!
//! TUI 大多保持 app-server 审批类型不变。这些辅助函数覆盖
//! 其余场景：UI 消费私有文件变更显示
//! 模型，或需要把已授予的权限响应转换为出站
//! 提交。

use crate::app_server_protocol::AdditionalNetworkPermissions;
use crate::app_server_protocol::FileUpdateChange;
use crate::app_server_protocol::GrantedPermissionProfile;
use crate::app_server_protocol::PatchChangeKind;
use crate::protocol_compat::request_permissions::RequestPermissionProfile as CoreRequestPermissionProfile;
use crate::tui_core::diff_model::FileChange;
use std::collections::HashMap;
use std::path::PathBuf;

pub(crate) fn granted_permission_profile_from_request(
    value: CoreRequestPermissionProfile,
) -> GrantedPermissionProfile {
    GrantedPermissionProfile {
        network: value.network.map(|network| AdditionalNetworkPermissions {
            enabled: network.enabled,
        }),
        file_system: value.file_system.map(Into::into),
    }
}

pub(crate) fn file_update_changes_to_display(
    changes: Vec<FileUpdateChange>,
) -> HashMap<PathBuf, FileChange> {
    changes
        .into_iter()
        .map(|change| {
            let path = PathBuf::from(change.path);
            let file_change = match change.kind {
                PatchChangeKind::Add => FileChange::Add {
                    content: change.diff,
                },
                PatchChangeKind::Delete => FileChange::Delete {
                    content: change.diff,
                },
                PatchChangeKind::Update { move_path } => FileChange::Update {
                    unified_diff: change.diff,
                    move_path,
                },
            };
            (path, file_change)
        })
        .collect()
}
