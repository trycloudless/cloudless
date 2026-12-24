//! Commands that change one backup folder, shared by desktop Settings ›
//! Backups and the phone Backups tab.
//!
//! Each helper calls one Tauri command and turns a failure into the sentence
//! both apps show, so the wording and the request shape live in one place.
//! Refreshing the folder list afterwards is left to the caller: each app keeps
//! that list in its own store.

use api_types::backup_config::{
    BackupExclusionConfig, CleanupType, CreateBackupConfigResponse, CreateBackupConfigUiRequest,
    PreviewBackupExclusionsRequest, PreviewBackupExclusionsResponse, RenameBackupConfigRequest,
    RenameBackupConfigResponse, ToggleBackupConfigRequest, ToggleBackupConfigResponse,
    UnreadableBackupConfig, UpdateCleanupTypeRequest, UpdateCleanupTypeResponse,
};
use uuid::Uuid;

use crate::components::common::{TauriClientError, tauri_invoke, tauri_invoke_no_args};

/// How many excluded files a preview lists, on both apps.
pub(crate) const PREVIEW_SAMPLE_LIMIT: usize = 10;

/// Error shown when turning a folder on or off fails. The verb follows the
/// switch so the user knows which way it failed.
pub(crate) fn toggle_error_message(is_active: bool, reason: &str) -> String {
    let action = if is_active { "enable" } else { "disable" };
    format!("Couldn't {action} this backup. {reason}")
}

/// Error shown when saving a new folder fails. A plan limit arrives as the
/// server's plain sentence ("Your plan allows 1 backup folder."), never with
/// purchase wording.
pub(crate) fn save_folder_error(reason: &str) -> String {
    format!("Couldn't save this folder. {reason}")
}

/// Saves a new backup folder (`create_backup_config`) and returns its id.
/// Used by the setup folder step on both apps and the phone's Add folder.
pub(crate) async fn create_backup_config(req: CreateBackupConfigUiRequest) -> Result<Uuid, String> {
    create_backup_config_typed(req)
        .await
        .map_err(|e| save_folder_error(e.user_message()))
}

/// [`create_backup_config`] keeping the error's kind, for callers that must
/// tell the plan's folder limit (`LimitReached`) from other failures (the
/// phone's Photos & videos preset, which stops at the limit).
pub(crate) async fn create_backup_config_typed(
    req: CreateBackupConfigUiRequest,
) -> Result<Uuid, TauriClientError> {
    tauri_invoke::<_, CreateBackupConfigResponse>("create_backup_config", "request", req)
        .await
        .map(|resp| resp.id)
}

/// Turns backup folder `id` on or off (`toggle_backup_config`).
pub(crate) async fn set_backup_config_active(id: Uuid, is_active: bool) -> Result<(), String> {
    let req = ToggleBackupConfigRequest { id, is_active };
    tauri_invoke::<_, ToggleBackupConfigResponse>("toggle_backup_config", "request", req)
        .await
        .map(|_| ())
        .map_err(|e| toggle_error_message(is_active, e.user_message()))
}

/// Renames backup folder `id` (`rename_backup_config`). The caller rejects an
/// empty name before calling.
pub(crate) async fn rename_backup_config(id: Uuid, display_name: String) -> Result<(), String> {
    let req = RenameBackupConfigRequest { id, display_name };
    tauri_invoke::<_, RenameBackupConfigResponse>("rename_backup_config", "request", req)
        .await
        .map(|_| ())
        .map_err(|e| format!("Couldn't rename this backup. {}", e.user_message()))
}

/// Saves the local cleanup policy of backup folder `id` (`update_cleanup_type`).
pub(crate) async fn save_cleanup_type(id: Uuid, cleanup_type: CleanupType) -> Result<(), String> {
    let req = UpdateCleanupTypeRequest { id, cleanup_type };
    tauri_invoke::<_, UpdateCleanupTypeResponse>("update_cleanup_type", "request", req)
        .await
        .map(|_| ())
        .map_err(|e| format!("Couldn't save the cleanup setting. {}", e.user_message()))
}

/// Loads the folders that can't be read with this account's key
/// (`list_unreadable_backup_configs`). `Err` is the technical message: the
/// desktop only logs it, the phone words it for its error box.
pub(crate) async fn list_unreadable_backup_configs() -> Result<Vec<UnreadableBackupConfig>, String>
{
    tauri_invoke_no_args::<Vec<UnreadableBackupConfig>>("list_unreadable_backup_configs")
        .await
        .map_err(|e| e.user_message().to_string())
}

/// Turns an unreadable folder off. Only the id is sent, so nothing needs
/// decrypting.
pub(crate) async fn turn_off_unreadable_config(config_id: Uuid) -> Result<(), String> {
    let req = ToggleBackupConfigRequest {
        id: config_id,
        is_active: false,
    };
    tauri_invoke::<_, ToggleBackupConfigResponse>("toggle_backup_config", "request", req)
        .await
        .map(|_| ())
        .map_err(|e| format!("Couldn't turn off this folder. {}", e.user_message()))
}

/// Counts what the exclusion rules would leave out of `source_directory`
/// (`preview_backup_exclusions`), with a sample of excluded files. `Err` is
/// the reason, shown as is (the desktop wizard shows it the same way).
pub(crate) async fn preview_exclusions(
    source_directory: String,
    exclusions: BackupExclusionConfig,
) -> Result<PreviewBackupExclusionsResponse, String> {
    let req = PreviewBackupExclusionsRequest {
        source_directory,
        exclusions,
        sample_limit: PREVIEW_SAMPLE_LIMIT,
    };
    tauri_invoke::<_, PreviewBackupExclusionsResponse>("preview_backup_exclusions", "request", req)
        .await
        .map_err(|e| e.user_message().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The save error states the reason as given and adds no purchase
    /// wording of its own (decision 13).
    #[test]
    fn save_folder_error_states_the_reason() {
        let text = save_folder_error("Your plan allows 1 backup folder.");
        assert_eq!(
            text,
            "Couldn't save this folder. Your plan allows 1 backup folder."
        );
        for word in ["upgrade", "buy", "purchase", "website"] {
            assert!(!text.to_lowercase().contains(word), "{word}");
        }
    }

    /// The toggle error names the direction the user tried: turning a folder
    /// on says "enable", turning it off says "disable" (desktop wording).
    #[test]
    fn toggle_error_names_the_direction() {
        assert_eq!(
            toggle_error_message(true, "Network error."),
            "Couldn't enable this backup. Network error."
        );
        assert_eq!(
            toggle_error_message(false, "Network error."),
            "Couldn't disable this backup. Network error."
        );
    }
}
