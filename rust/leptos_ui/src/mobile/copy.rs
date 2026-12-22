//! All user-facing text of the phone shell.
//!
//! Decision 9 of the phone design: the phone app talks about "this phone" and
//! "devices", never "this computer". The desktop strings that say "computer"
//! are mapped to phone wording here ([`phone_wording`]), and the lint test
//! (`ux_lint_tests`, rule 13) keeps the word out of every other phone file, so
//! any device wording on the phone has to come through this module.
//!
//! Text marked `proposed copy` is not in the design and waits for Rohit's
//! review; everything else is copied from the phone wireframes.

use api_types::local_device::RETIRED_DEVICE_MESSAGE;

use crate::components::main_layout::main_layout::RESTORE_ONLY_HINT;

// ── Tabs ─────────────────────────────────────────────────────────────

/// Tab bar labels, left to right (wireframes 13, 15, 22, 29).
pub const TAB_LABELS: [&str; 4] = ["Home", "Files", "Backups", "Settings"];
/// Tab bar glyphs, matching [`TAB_LABELS`].
pub const TAB_GLYPHS: [&str; 4] = ["\u{2302}", "\u{1F4C1}", "\u{21BB}", "\u{2699}"];
/// Tab bar `data-testid`s, matching [`TAB_LABELS`].
pub const TAB_TEST_IDS: [&str; 4] = ["tab-home", "tab-files", "tab-backups", "tab-settings"];

// ── Shared ───────────────────────────────────────────────────────────

/// Accessible name of the app-bar back button. proposed copy
pub const BACK_LABEL: &str = "Back";

/// Shown on screens that are still placeholders in this build, so an empty
/// state is never mistaken for the user's real data. proposed copy
pub const PREVIEW_NOTICE: &str = "Preview: this screen doesn't show your data yet.";

// ── Home (13) ────────────────────────────────────────────────────────

/// Home empty state headline (wireframe 13, no folders).
pub const HOME_EMPTY_TITLE: &str = "This device isn't protected yet";
/// Home empty state detail (wireframe 13, no folders).
pub const HOME_EMPTY_DETAIL: &str = "No successful backup yet";

// ── Files (15) ───────────────────────────────────────────────────────

/// Search field placeholder on the folder list (wireframe 15).
pub const FILES_SEARCH_PLACEHOLDER: &str = "Search files...";
/// Folder list empty state (wireframe 15).
pub const FILES_EMPTY: &str = "No folders are being protected yet";
/// Footer under the folder list (wireframe 15). proposed copy
pub const FILES_ALL_DEVICES_NOTE: &str =
    "Folders from all your devices are listed. Each device keeps its own backups.";

// ── Backups (22) ─────────────────────────────────────────────────────

/// Segments of the Backups tab root (wireframe 22).
pub const BACKUPS_SEGMENTS: [&str; 3] = ["Folders", "Backup reports", "Restore reports"];
/// Accessible name of the Backups segmented control. proposed copy
pub const BACKUPS_SEGMENTS_LABEL: &str = "Backups view";
/// Backup folder list empty state (wireframe 22).
pub const BACKUPS_EMPTY: &str = "No folders are being protected yet.";
/// Footer under this phone's folders (wireframe 22). proposed copy
pub const BACKUPS_OTHER_DEVICES_NOTE: &str = "Folders on other devices are listed in Files. They can be restored here but only back up from their own device.";

// ── Settings (29) ────────────────────────────────────────────────────

/// Group headings of the Settings tab root (wireframe 29).
pub const SETTINGS_GROUP_BACKUP: &str = "Backup";
/// See [`SETTINGS_GROUP_BACKUP`].
pub const SETTINGS_GROUP_ACCOUNT: &str = "Account";
/// See [`SETTINGS_GROUP_BACKUP`].
pub const SETTINGS_GROUP_APP: &str = "App";

// ── Restore-only (decision 9) ────────────────────────────────────────

/// Headline of the restore-only state on a replaced phone (wireframe 22).
/// proposed copy
pub const PHONE_RETIRED_TITLE: &str = "Phone replaced \u{2014} restore only";
/// Phone version of [`RETIRED_DEVICE_MESSAGE`] (wireframe 22). proposed copy
pub const PHONE_RETIRED_MESSAGE: &str = "This phone was replaced by another device, so it can't back up any more. Its backups are kept and can still be restored.";
/// Phone version of the desktop restore-only hint. Devices sits under
/// Settings › Backup on the phone (wireframe 29). proposed copy
pub const PHONE_RESTORE_ONLY_HINT: &str = "To back up this phone again, open Settings \u{203a} Devices and replace the device that replaced it.";

/// Phone wording for a desktop string that talks about "this computer".
///
/// Returns `None` for any other text, which the caller shows unchanged. The
/// match is on the desktop constants themselves, so if one of them changes the
/// unit test below fails and the phone text gets reviewed with it.
pub fn phone_wording(desktop: &str) -> Option<&'static str> {
    if desktop == RETIRED_DEVICE_MESSAGE {
        Some(PHONE_RETIRED_MESSAGE)
    } else if desktop == RESTORE_ONLY_HINT {
        Some(PHONE_RESTORE_ONLY_HINT)
    } else {
        None
    }
}

/// `text` with any desktop device wording replaced by its phone version.
pub fn for_phone(text: &str) -> String {
    phone_wording(text).map_or_else(|| text.to_string(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the desktop strings this module maps. If this fails, a desktop
    /// device message changed: update the phone version next to it (and this
    /// test) so the phone doesn't fall back to "computer" wording.
    #[test]
    fn desktop_strings_are_the_ones_mapped() {
        assert_eq!(
            RETIRED_DEVICE_MESSAGE,
            "This computer was replaced by another computer, so it can't back up any more. Its backups are kept and can still be restored."
        );
        assert_eq!(
            RESTORE_ONLY_HINT,
            "To back up this computer again, open Settings \u{203a} Storage \u{203a} Devices and replace the computer that replaced it."
        );
    }

    /// Both desktop device messages map to phone wording without "computer".
    #[test]
    fn device_messages_map_to_phone_wording() {
        assert_eq!(
            phone_wording(RETIRED_DEVICE_MESSAGE),
            Some(PHONE_RETIRED_MESSAGE)
        );
        assert_eq!(
            phone_wording(RESTORE_ONLY_HINT),
            Some(PHONE_RESTORE_ONLY_HINT)
        );
        for text in [
            PHONE_RETIRED_MESSAGE,
            PHONE_RESTORE_ONLY_HINT,
            PHONE_RETIRED_TITLE,
        ] {
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
    }

    /// Other text passes through unchanged.
    #[test]
    fn other_text_is_unchanged() {
        assert_eq!(phone_wording("Couldn't load your backups."), None);
        assert_eq!(
            for_phone("Couldn't load your backups."),
            "Couldn't load your backups."
        );
        assert_eq!(for_phone(RETIRED_DEVICE_MESSAGE), PHONE_RETIRED_MESSAGE);
    }

    /// The tab tables line up: one glyph and one test id per label, in the
    /// wireframe order.
    #[test]
    fn tab_tables_line_up() {
        assert_eq!(TAB_LABELS, ["Home", "Files", "Backups", "Settings"]);
        assert_eq!(TAB_GLYPHS.len(), TAB_LABELS.len());
        for (id, label) in TAB_TEST_IDS.iter().zip(TAB_LABELS) {
            assert_eq!(*id, format!("tab-{}", label.to_lowercase()));
        }
    }

    /// No phone copy talks about a computer (decision 9).
    #[test]
    fn no_phone_copy_mentions_a_computer() {
        let all = [
            BACK_LABEL,
            PREVIEW_NOTICE,
            HOME_EMPTY_TITLE,
            HOME_EMPTY_DETAIL,
            FILES_SEARCH_PLACEHOLDER,
            FILES_EMPTY,
            FILES_ALL_DEVICES_NOTE,
            BACKUPS_SEGMENTS_LABEL,
            BACKUPS_EMPTY,
            BACKUPS_OTHER_DEVICES_NOTE,
            SETTINGS_GROUP_BACKUP,
            SETTINGS_GROUP_ACCOUNT,
            SETTINGS_GROUP_APP,
        ];
        for text in all.iter().chain(&BACKUPS_SEGMENTS).chain(&TAB_LABELS) {
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
    }
}
