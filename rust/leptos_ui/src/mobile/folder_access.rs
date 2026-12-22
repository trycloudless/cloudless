//! Choosing a phone folder to back up: the storage permission and the
//! validated folder pick (wireframe 23, design decision 4).
//!
//! On Android, backing up a folder needs "All files access"; the app must
//! explain why before it sends the user to the system screen, check the
//! permission again when the user comes back, and never open the picker
//! while access is denied. A picked folder that has no path on the phone (a
//! cloud app's folder, a `content://` document URI) is refused with a clear
//! message.
//!
//! The native side answers through three Tauri commands:
//! `folder_access_status`, `open_folder_access_settings` and
//! `pick_phone_folder` (which re-checks access, maps the picked folder to a
//! path and checks it can be read). Every decision here is a plain function
//! so the rules are unit tested without a phone.

use api_types::folder_access::{
    FolderAccessStatusResponse, PickFolderProblem, PickPhoneFolderResponse,
};

use super::copy::{
    FOLDER_ACCESS_NOT_KEPT, FOLDER_ACCESS_SETTINGS_UNAVAILABLE, FOLDER_PICKER_ERROR,
    FOLDER_UNREADABLE, FOLDER_UNUSABLE,
};
use crate::components::common::tauri_invoke_no_args;

/// Whether this phone lets the app read the folders the user picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderAccess {
    /// Access is granted, or the platform needs no extra permission (iOS,
    /// where each pick carries its own access).
    Allowed,
    /// Android access is off and the user has not just come back from the
    /// system screen: explain, then open it.
    NotAsked,
    /// The user came back from the system screen without turning "All files
    /// access" on: no picker, restore still works.
    Denied,
}

/// What tapping "Choose a folder" does for a given [`FolderAccess`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickGate {
    /// Open the system folder picker.
    OpenPicker,
    /// Show the explainer sheet first ("Allow access to your files").
    Explain,
    /// Show the "can't back up without access" note with Open settings.
    Denied,
}

/// The gate in front of the picker: the picker only opens when access is
/// allowed; denied access never reaches it.
pub fn pick_gate(access: FolderAccess) -> PickGate {
    match access {
        FolderAccess::Allowed => PickGate::OpenPicker,
        FolderAccess::NotAsked => PickGate::Explain,
        FolderAccess::Denied => PickGate::Denied,
    }
}

/// Maps the native status to a [`FolderAccess`]. `after_settings` is true
/// when the user is back from the system screen: still not granted then
/// means they declined, so the denied note shows instead of the explainer.
///
/// A failed status check answers [`FolderAccess::Allowed`] on purpose: the
/// `pick_phone_folder` command checks access again natively and refuses a
/// denied pick, which the UI then shows as the explainer. Blocking the
/// picker on a broken check would leave no way forward.
pub fn access_from_status(
    status: Result<FolderAccessStatusResponse, String>,
    after_settings: bool,
) -> FolderAccess {
    match status {
        Ok(FolderAccessStatusResponse { granted: true }) | Err(_) => FolderAccess::Allowed,
        Ok(_) if after_settings => FolderAccess::Denied,
        Ok(_) => FolderAccess::NotAsked,
    }
}

/// Asks the native side for the permission state of this phone.
/// `after_settings`: see [`access_from_status`].
pub async fn folder_access_status(after_settings: bool) -> FolderAccess {
    let status = tauri_invoke_no_args::<FolderAccessStatusResponse>("folder_access_status")
        .await
        .map_err(|e| e.user_message().to_string());
    if let Err(message) = &status {
        leptos::logging::warn!("folder_access_status failed: {message}");
    }
    access_from_status(status, after_settings)
}

/// Opens the system "All files access" screen for CloudLess. When it can't
/// be opened (or the phone has no such screen) the error says where to find
/// the setting.
pub async fn open_folder_access_settings() -> Result<(), String> {
    tauri_invoke_no_args::<()>("open_folder_access_settings")
        .await
        .map_err(|e| {
            leptos::logging::warn!("open_folder_access_settings failed: {}", e.user_message());
            FOLDER_ACCESS_SETTINGS_UNAVAILABLE.to_string()
        })
}

/// Whether to check the permission again after a visibility change: only when
/// the user was sent to the system screen and the app is visible again.
pub fn should_recheck_access(awaiting_settings: bool, visibility_state: &str) -> bool {
    awaiting_settings && visibility_state == "visible"
}

/// Checks a picked folder: it must be a path on the phone's own storage.
/// Document URIs (`content://`, or any other `scheme://`) come from cloud
/// apps or the storage framework and can't be read by the backup engine.
/// Returns the trimmed path, or the message to show. The native side checks
/// the same; this keeps the rule even if a reply ever slips through.
pub fn validate_picked_path(path: &str) -> Result<String, &'static str> {
    let path = path.trim();
    if path.is_empty() || path.contains("://") {
        return Err(FOLDER_UNUSABLE);
    }
    Ok(path.to_string())
}

/// What a pick ended with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickOutcome {
    /// A usable folder path.
    Picked(String),
    /// The user closed the picker without choosing.
    Cancelled,
    /// The picker was not opened: access must be granted first.
    NeedsAccess(PickGate),
    /// The picker failed, or returned a folder that can't be backed up.
    Failed(String),
}

/// Turns the `pick_phone_folder` answer into a [`PickOutcome`]. A path is
/// validated again; each native problem gets its message; a native
/// "denied" (access changed after the status check) shows the explainer.
pub fn pick_outcome(result: Result<PickPhoneFolderResponse, String>) -> PickOutcome {
    let response = match result {
        Ok(response) => response,
        Err(message) => return PickOutcome::Failed(format!("{FOLDER_PICKER_ERROR} {message}")),
    };
    match (response.problem, response.path) {
        (Some(PickFolderProblem::Denied), _) => PickOutcome::NeedsAccess(PickGate::Explain),
        (Some(PickFolderProblem::UnsupportedProvider), _) => {
            PickOutcome::Failed(FOLDER_UNUSABLE.to_string())
        }
        (Some(PickFolderProblem::NotAFilesystemPath), _) => {
            PickOutcome::Failed(FOLDER_UNREADABLE.to_string())
        }
        (Some(PickFolderProblem::AccessNotKept), _) => {
            PickOutcome::Failed(FOLDER_ACCESS_NOT_KEPT.to_string())
        }
        (None, Some(path)) => match validate_picked_path(&path) {
            Ok(path) => PickOutcome::Picked(path),
            Err(message) => PickOutcome::Failed(message.to_string()),
        },
        (None, None) => PickOutcome::Cancelled,
    }
}

/// Checks the permission and, only when access is allowed, opens the picker
/// and validates what it returns. Used by setup (12) and Add folder (23).
pub async fn pick_phone_folder() -> PickOutcome {
    match pick_gate(folder_access_status(false).await) {
        PickGate::OpenPicker => pick_outcome(
            tauri_invoke_no_args::<PickPhoneFolderResponse>("pick_phone_folder")
                .await
                .map_err(|e| e.user_message().to_string()),
        ),
        gate => PickOutcome::NeedsAccess(gate),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The picker opens only when access is allowed. Not asked yet shows the
    /// explainer first, and denied access never opens the picker (decision 4).
    #[test]
    fn picker_opens_only_with_access() {
        assert_eq!(pick_gate(FolderAccess::Allowed), PickGate::OpenPicker);
        assert_eq!(pick_gate(FolderAccess::NotAsked), PickGate::Explain);
        assert_eq!(pick_gate(FolderAccess::Denied), PickGate::Denied);
    }

    /// A `content://` result (a cloud app's folder) is refused with the
    /// "can't be backed up" message instead of being saved as a folder.
    #[test]
    fn content_uris_are_rejected() {
        assert_eq!(
            validate_picked_path("content://com.android.externalstorage.documents/tree/x"),
            Err(FOLDER_UNUSABLE)
        );
        assert_eq!(
            validate_picked_path("file:///storage/x"),
            Err(FOLDER_UNUSABLE)
        );
        assert_eq!(validate_picked_path("   "), Err(FOLDER_UNUSABLE));
    }

    /// Plain paths on the phone pass, trimmed.
    #[test]
    fn phone_paths_pass() {
        assert_eq!(
            validate_picked_path(" /storage/emulated/0/Download/Receipts "),
            Ok("/storage/emulated/0/Download/Receipts".to_string())
        );
        assert_eq!(
            validate_picked_path("/var/mobile/Containers/Shared/Scans"),
            Ok("/var/mobile/Containers/Shared/Scans".to_string())
        );
    }

    /// A picked path is used; no path and no problem is a cancel; a picker
    /// error is shown with the "couldn't open" lead.
    #[test]
    fn picker_results_map_to_outcomes() {
        let ok = |path: Option<&str>, problem| {
            Ok(PickPhoneFolderResponse {
                path: path.map(str::to_string),
                problem,
            })
        };
        assert_eq!(pick_outcome(ok(None, None)), PickOutcome::Cancelled);
        assert_eq!(
            pick_outcome(ok(Some("/storage/emulated/0/DCIM"), None)),
            PickOutcome::Picked("/storage/emulated/0/DCIM".into())
        );
        // A URI that slipped through is still refused here.
        assert_eq!(
            pick_outcome(ok(Some("content://x"), None)),
            PickOutcome::Failed(FOLDER_UNUSABLE.into())
        );
        assert_eq!(
            pick_outcome(Err("Try again.".into())),
            PickOutcome::Failed(format!("{FOLDER_PICKER_ERROR} Try again."))
        );
    }

    /// Each native problem gets its own message; a native "denied" (access
    /// was turned off after the status check) shows the explainer instead.
    #[test]
    fn native_problems_map_to_messages() {
        let problem = |p| {
            pick_outcome(Ok(PickPhoneFolderResponse {
                path: None,
                problem: Some(p),
            }))
        };
        assert_eq!(
            problem(PickFolderProblem::Denied),
            PickOutcome::NeedsAccess(PickGate::Explain)
        );
        assert_eq!(
            problem(PickFolderProblem::UnsupportedProvider),
            PickOutcome::Failed(FOLDER_UNUSABLE.into())
        );
        assert_eq!(
            problem(PickFolderProblem::NotAFilesystemPath),
            PickOutcome::Failed(FOLDER_UNREADABLE.into())
        );
        assert_eq!(
            problem(PickFolderProblem::AccessNotKept),
            PickOutcome::Failed(FOLDER_ACCESS_NOT_KEPT.into())
        );
    }

    /// Granted opens the picker. Not granted explains first, and after a
    /// visit to the system screen it is the denied note. A failed check
    /// lets the picker open, because the native pick checks again.
    #[test]
    fn native_status_maps_to_access() {
        let status = |granted| Ok(FolderAccessStatusResponse { granted });
        assert_eq!(
            access_from_status(status(true), false),
            FolderAccess::Allowed
        );
        assert_eq!(
            access_from_status(status(true), true),
            FolderAccess::Allowed
        );
        assert_eq!(
            access_from_status(status(false), false),
            FolderAccess::NotAsked
        );
        assert_eq!(
            access_from_status(status(false), true),
            FolderAccess::Denied
        );
        assert_eq!(
            access_from_status(Err("no plugin".into()), false),
            FolderAccess::Allowed
        );
    }

    /// The permission is checked again only after coming back from the
    /// system screen, not on every visibility change.
    #[test]
    fn access_is_rechecked_on_return_from_settings() {
        assert!(should_recheck_access(true, "visible"));
        assert!(!should_recheck_access(true, "hidden"));
        assert!(!should_recheck_access(false, "visible"));
    }
}
