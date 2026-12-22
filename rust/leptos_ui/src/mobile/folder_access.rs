//! Choosing a phone folder to back up: the storage permission and the
//! validated folder pick (wireframe 23, design decision 4).
//!
//! This is a seam for native code. On Android, backing up a folder needs
//! "All files access"; the app must explain why before it sends the user to
//! the system screen, check the permission again when the user comes back,
//! and never open the picker while access is denied. The picker can also
//! return a `content://` document URI (a cloud app's folder) that the backup
//! engine cannot read; such a pick is refused with a clear message.
//!
//! There is no permission-status or validated-pick command yet (plan S7).
//! Until there is, [`folder_access_status`] answers [`FolderAccess::Allowed`],
//! so the screens open the existing `pick_directory` picker as before, and
//! [`validate_picked_path`] checks the result here in the UI. Every decision
//! is a plain function so the rules are unit tested without a phone.

use super::copy::{FOLDER_ACCESS_SETTINGS_UNAVAILABLE, FOLDER_UNUSABLE};
use crate::components::setup::backup_config::pick_folder_path;

/// Whether this phone lets the app read the folders the user picks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderAccess {
    /// Access is granted, or the platform needs no extra permission (iOS,
    /// where each pick carries its own access, and every platform until the
    /// native status check exists).
    Allowed,
    /// Android has not been asked yet: explain, then open the system screen.
    NotAsked,
    /// The user turned "All files access" down: no picker, restore still works.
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

/// The permission state of this phone.
///
/// Fallback until S7 adds the native check: always [`FolderAccess::Allowed`],
/// which keeps today's behaviour (the picker opens directly).
pub async fn folder_access_status() -> FolderAccess {
    FolderAccess::Allowed
}

/// Opens the system "All files access" screen for CloudLess.
///
/// Fallback until S7: there is no command, so this says where to find the
/// setting instead. Unreachable while [`folder_access_status`] answers
/// `Allowed`, but kept so the screens are already wired for the native code.
pub async fn open_folder_access_settings() -> Result<(), String> {
    Err(FOLDER_ACCESS_SETTINGS_UNAVAILABLE.to_string())
}

/// Whether to check the permission again after a visibility change: only when
/// the user was sent to the system screen and the app is visible again.
pub fn should_recheck_access(awaiting_settings: bool, visibility_state: &str) -> bool {
    awaiting_settings && visibility_state == "visible"
}

/// Checks a picked folder: it must be a path on the phone's own storage.
/// Document URIs (`content://`, or any other `scheme://`) come from cloud
/// apps or the storage framework and can't be read by the backup engine.
/// Returns the trimmed path, or the message to show.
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

/// Turns a picker result into a [`PickOutcome`], validating the path.
pub fn pick_outcome(result: Result<Option<String>, String>) -> PickOutcome {
    match result {
        Ok(Some(path)) => match validate_picked_path(&path) {
            Ok(path) => PickOutcome::Picked(path),
            Err(message) => PickOutcome::Failed(message.to_string()),
        },
        Ok(None) => PickOutcome::Cancelled,
        Err(message) => PickOutcome::Failed(message),
    }
}

/// Checks the permission and, only when access is allowed, opens the picker
/// and validates what it returns. Used by setup (12) and Add folder (23).
pub async fn pick_phone_folder() -> PickOutcome {
    match pick_gate(folder_access_status().await) {
        PickGate::OpenPicker => pick_outcome(pick_folder_path().await),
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

    /// The picker result maps to the outcome the screens show: closing the
    /// picker keeps the old choice, errors and unusable folders are shown.
    #[test]
    fn picker_results_map_to_outcomes() {
        assert_eq!(pick_outcome(Ok(None)), PickOutcome::Cancelled);
        assert_eq!(
            pick_outcome(Ok(Some("/storage/emulated/0/DCIM".into()))),
            PickOutcome::Picked("/storage/emulated/0/DCIM".into())
        );
        assert_eq!(
            pick_outcome(Ok(Some("content://x".into()))),
            PickOutcome::Failed(FOLDER_UNUSABLE.into())
        );
        assert_eq!(
            pick_outcome(Err("Couldn't open the folder picker.".into())),
            PickOutcome::Failed("Couldn't open the folder picker.".into())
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
