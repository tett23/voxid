//! Non-blocking UI loading tracker with 500 ms threshold and user-consent-only
//! modal blocking state (docs/adr/0018-non-blocking-ui-and-loading-threshold.md).

use super::{ChannelId, GroupId};

/// ローディングアニメーションを表示するまでの経過時間しきい値（ミリ秒）。
pub const LOADING_THRESHOLD_MS: u64 = 500;

/// 進行中操作を一意に識別する ID。
pub type OperationId = u64;

/// UI の操作をモーダルで固めることが許可される唯一の理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiBlockingReason {
    /// 削除、上書き、特権や権限の付与など、利用者の同意を確実に取る必要がある。
    UserConsentRequired,
}

/// 同意確認モーダルが扱う操作の種別。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsentAction {
    DeleteChannel { channel_id: ChannelId, name: String },
    DeleteGroup { group_id: GroupId, name: String },
    OverwritePreset { name: String },
    PrivilegedDriverInstall,
    UninstallDriver,
    UninstallApplication { remove_user_data: bool },
    RequestPermission { target: String },
}

/// ユーザー同意確認モーダルの状態。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentPromptState {
    pub reason: UiBlockingReason,
    pub action: ConsentAction,
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub cancel_label: String,
}

impl ConsentPromptState {
    /// チャンネル削除の同意確認プロンプトを生成する。
    #[must_use]
    pub fn delete_channel(channel_id: ChannelId, name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            reason: UiBlockingReason::UserConsentRequired,
            message: format!("Delete channel \"{name}\"? This removes its routing and sends."),
            action: ConsentAction::DeleteChannel { channel_id, name },
            title: "Delete Channel".to_string(),
            confirm_label: "Delete".to_string(),
            cancel_label: "Cancel".to_string(),
        }
    }

    /// グループ削除の同意確認プロンプトを生成する。
    #[must_use]
    pub fn delete_group(group_id: GroupId, name: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            reason: UiBlockingReason::UserConsentRequired,
            message: format!("Delete group \"{name}\"? Member channels will become ungrouped."),
            action: ConsentAction::DeleteGroup { group_id, name },
            title: "Delete Group".to_string(),
            confirm_label: "Delete".to_string(),
            cancel_label: "Cancel".to_string(),
        }
    }

    /// ドライバ削除の同意確認プロンプトを生成する (ADR 0189)。
    #[must_use]
    pub fn uninstall_driver() -> Self {
        Self::uninstall_driver_for(crate::driver::Platform::MacOs)
    }

    /// プラットフォームに応じたドライバ削除の同意確認プロンプトを生成する (ADR 0189, ADR 0191)。
    #[must_use]
    pub fn uninstall_driver_for(platform: crate::driver::Platform) -> Self {
        let message = match platform {
            crate::driver::Platform::Windows => {
                "Uninstall the Voxid Windows virtual audio driver? Virtual audio devices will stop working until reinstalled."
            }
            crate::driver::Platform::Linux => {
                "Remove the Voxid virtual audio driver integration? Virtual audio devices will stop working until reinstalled."
            }
            crate::driver::Platform::MacOs | crate::driver::Platform::Other => {
                "Remove /Library/Audio/Plug-Ins/HAL/Voxid.driver? coreaudiod will restart, briefly interrupting audio, and virtual audio devices will stop working."
            }
        };
        Self {
            reason: UiBlockingReason::UserConsentRequired,
            action: ConsentAction::UninstallDriver,
            title: "Uninstall Driver".to_string(),
            message: message.to_string(),
            confirm_label: "Uninstall".to_string(),
            cancel_label: "Cancel".to_string(),
        }
    }

    /// 統合アプリケーションアンインストールの同意確認プロンプトを生成する (root ADR 0202)。
    #[must_use]
    pub fn uninstall_application(
        platform: crate::driver::Platform,
        recording_active: bool,
        remove_user_data: bool,
    ) -> Self {
        let recording_note = if recording_active {
            " Active recording will be finalized and stopped before uninstalling."
        } else {
            ""
        };
        let target_summary = match platform {
            crate::driver::Platform::MacOs => {
                "Removes /Applications/Voxid.app, /Library/Audio/Plug-Ins/HAL/Voxid.driver, the user-level LaunchAgent, installer receipts, logs, and runtime files."
            }
            crate::driver::Platform::Windows => {
                "Removes Voxid from Program Files, the virtual audio driver, the VoxidEngine startup task, logs, and runtime files."
            }
            crate::driver::Platform::Linux | crate::driver::Platform::Other => {
                "Removes the Voxid binaries, desktop entry, systemd --user unit, logs, and runtime files."
            }
        };
        let message = format!(
            "{target_summary}{recording_note} Your Downloads folder and custom recording directories are never deleted automatically."
        );
        Self {
            reason: UiBlockingReason::UserConsentRequired,
            action: ConsentAction::UninstallApplication { remove_user_data },
            title: "Uninstall Voxid".to_string(),
            message,
            confirm_label: "Uninstall".to_string(),
            cancel_label: "Cancel".to_string(),
        }
    }
}

/// バックグラウンドで進行中の非ブロッキング操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingOperation {
    pub id: OperationId,
    pub label: String,
    pub started_at_ms: u64,
    pub cancellable: bool,
}

/// 500 ms しきい値でローディングアニメーションの表示可否を判定する追跡器。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadingTracker {
    next_id: OperationId,
    operations: Vec<PendingOperation>,
    animation_frame: u64,
}

impl LoadingTracker {
    /// 新しい非ブロッキング操作を追跡開始し、一意な操作 ID を返す。
    pub fn start(
        &mut self,
        label: impl Into<String>,
        now_ms: u64,
        cancellable: bool,
    ) -> OperationId {
        self.next_id = self.next_id.wrapping_add(1);
        let id = self.next_id;
        self.operations.push(PendingOperation {
            id,
            label: label.into(),
            started_at_ms: now_ms,
            cancellable,
        });
        id
    }

    /// 指定した操作 ID を完了またはキャンセルとして除去する。存在した場合は `true` を返す。
    pub fn finish(&mut self, id: OperationId) -> bool {
        let Some(pos) = self.operations.iter().position(|op| op.id == id) else {
            return false;
        };
        self.operations.remove(pos);
        true
    }

    /// 経過時間が 500 ms 以上の進行中操作が 1 件以上あるとき `true` を返す。
    #[must_use]
    pub fn is_spinner_visible(&self, now_ms: u64) -> bool {
        self.operations
            .iter()
            .any(|op| now_ms.saturating_sub(op.started_at_ms) >= LOADING_THRESHOLD_MS)
    }

    /// 経過時間が 500 ms 以上で表示対象の操作一覧を返す。
    #[must_use]
    pub fn visible_operations(&self, now_ms: u64) -> Vec<&PendingOperation> {
        self.operations
            .iter()
            .filter(|op| now_ms.saturating_sub(op.started_at_ms) >= LOADING_THRESHOLD_MS)
            .collect()
    }

    /// 現在追跡中の操作件数を返す。
    #[must_use]
    pub fn active_count(&self) -> usize {
        self.operations.len()
    }

    /// ローディングアニメーションのフレームを進める。
    pub fn advance_frame(&mut self) {
        self.animation_frame = self.animation_frame.wrapping_add(1);
    }

    /// 現在のアニメーションフレーム番号を返す。
    #[must_use]
    pub fn animation_frame(&self) -> u64 {
        self.animation_frame
    }
}
