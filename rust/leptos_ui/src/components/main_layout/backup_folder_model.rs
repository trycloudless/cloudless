//! Backup folder view model, shared by the desktop folder cards and the phone
//! Backups tab: which action a folder offers (Run Now, restore only, off),
//! why Run Now is greyed out, and the protected-file count.

use crate::components::common::tauri_invoke;
use crate::state::*;
use uuid::Uuid;

/// Why a folder card's "Run Now" is disabled, if it is: another backup is
/// running (only one runs at a time). `None` when the card can start or when
/// its own backup is the running one (the card shows "Running" then). A run
/// that did not say which config it is (a scheduled run) may be this folder's,
/// so the caption then just says a backup is running.
pub(crate) fn run_now_blocked_reason(bp: &BackupProgress, config_id: Uuid) -> Option<&'static str> {
    if !bp.is_running {
        return None;
    }
    match bp.active_config_id {
        Some(id) if id == config_id => None,
        Some(_) => Some("Another backup is running"),
        None => Some("A backup is running"),
    }
}

/// What the action area of a folder card in the Backup view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BackupCardAction {
    /// "Run Now" (this computer, folder on, computer not replaced).
    RunNow,
    /// The folder's computer was replaced: restore only (DEV-1).
    Replaced,
    /// The folder is paused.
    Disabled,
    /// Another computer's folder.
    NotThisDevice,
}

/// Picks the folder card's action. A replaced computer never offers "Run Now",
/// even if a folder still shows as on (the server would refuse the backup), and
/// says why instead of just "Config disabled".
pub(crate) fn backup_card_action(
    is_current_device: bool,
    is_active: bool,
    restore_only: bool,
    device_replaced: bool,
) -> BackupCardAction {
    if device_replaced || (is_current_device && restore_only) {
        BackupCardAction::Replaced
    } else if !is_active {
        BackupCardAction::Disabled
    } else if is_current_device {
        BackupCardAction::RunNow
    } else {
        BackupCardAction::NotThisDevice
    }
}

/// Short reason shown on a replaced computer's folder card (the full sentence
/// is in the restore-only banner).
pub(crate) const REPLACED_FOLDER_REASON: &str = "Computer replaced \u{2014} restore only";

/// Asks the app how many files of a folder are protected on this device (the
/// local index, no server call). `None` when the lookup fails; the failure is
/// logged and the caller shows nothing rather than a wrong count.
pub(crate) async fn fetch_protected_count(config_id: Uuid) -> Option<u64> {
    match tauri_invoke::<_, u64>("count_protected_files", "backup_config_id", config_id).await {
        Ok(count) => Some(count),
        Err(e) => {
            leptos::logging::warn!(
                "Couldn't count the protected files of folder {config_id}: {}",
                e.user_message()
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DEV-1: a replaced computer's folders never offer "Run Now" and say why;
    /// everything else keeps its old behaviour.
    #[test]
    fn backup_card_action_for_each_case() {
        use BackupCardAction::*;
        // (is_current_device, is_active, restore_only, device_replaced)
        assert_eq!(backup_card_action(true, true, false, false), RunNow);
        assert_eq!(backup_card_action(true, true, true, false), Replaced);
        assert_eq!(backup_card_action(true, false, false, true), Replaced);
        assert_eq!(backup_card_action(false, false, false, true), Replaced);
        assert_eq!(backup_card_action(true, false, false, false), Disabled);
        assert_eq!(backup_card_action(false, true, false, false), NotThisDevice);
        assert_eq!(backup_card_action(false, false, false, false), Disabled);
    }

    /// "Run Now" says why it is greyed out only when another backup runs.
    #[test]
    fn run_now_is_explained_only_when_another_backup_runs() {
        let mine = Uuid::now_v7();
        let idle = BackupProgress::default();
        assert_eq!(run_now_blocked_reason(&idle, mine), None);

        let running_mine = BackupProgress {
            is_running: true,
            active_config_id: Some(mine),
            ..BackupProgress::default()
        };
        assert_eq!(run_now_blocked_reason(&running_mine, mine), None);

        let running_other = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        assert_eq!(
            run_now_blocked_reason(&running_other, mine),
            Some("Another backup is running")
        );

        let scheduled = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        assert_eq!(
            run_now_blocked_reason(&scheduled, mine),
            Some("A backup is running")
        );
    }
}
