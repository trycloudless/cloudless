//! Wording and pure decisions for "Recovery without CloudLess": the Settings
//! card, the one-time notice and the setup line.
//!
//! Everything here is plain functions and constants so every decision (which
//! badge, which buttons, what a result means, when the notice shows) is unit
//! tested without a browser. The components only render what these return.
//!
//! Copy rules: describe what the app does, never promise protection before the
//! status is `ready`, and explain "index" at first use.

use api_types::recovery_export::{
    RecoveryExportStatus, RecoveryExportStatusResponse, RemoveRecoveryDataResponse,
};

/// Name of the feature, used as card, notice and toggle title.
pub const FEATURE_TITLE: &str = "Recovery without CloudLess";

/// What is written, where and why. Shown in the notice and the "Learn more"
/// guide; the first use of "index" says what it is.
pub const WHAT_IS_WRITTEN: &str = "CloudLess writes an encrypted index (a list of your backed-up files and where their pieces are) to your own storage, next to your backups. It also writes a copy of your encryption key, locked with your recovery key, and a short HOW-TO-RECOVER.txt file.";

/// Why the files are written.
pub const WHY_IT_IS_WRITTEN: &str = "With them, you can restore your files using your recovery key and the CloudLess recovery tool, even if CloudLess is gone.";

/// What the storage provider can learn from the files.
pub const WHAT_IT_REVEALS: &str = "The index and the key copy are encrypted. Your storage provider can still see their size and when they change, which shows roughly how many file versions you have and when backups run.";

/// When protection starts; the app never claims it before the status is Ready.
pub const WHEN_IT_STARTS: &str = "It protects a storage only after its first successful update.";

/// Where the per-storage status is shown. Only used outside Settings ›
/// Security (the notice): on that page the sentence would point at itself.
pub const WHERE_TO_SEE_STATUS: &str =
    "Settings \u{203a} Security shows the status of each storage.";

/// The setup wizard's info line next to the recovery key (two sentences).
pub const SETUP_INFO: &str = "CloudLess also writes an encrypted index of your backups and a copy of your encryption key, locked with this recovery key, to your own storage, so you can restore with this key even if CloudLess is gone. Your storage provider can see the size of these files and when they change, which shows roughly how many file versions you have and when backups run.";

/// Where to keep the recovery key. Shown with the key wherever it is
/// displayed (setup and the Create/Replace recovery key modal).
pub const KEY_LOCATION_ADVICE: &str = "Keep your recovery key somewhere other than the storage account that holds your backups, for example in a password manager or on a printed copy.";

/// The limits, for the "Learn more" guide.
pub const LIMITS: &[&str] = &[
    "It protects a storage only after its first successful update.",
    "It needs your recovery key. Without it, nothing in your storage can be opened.",
    "The index is only as fresh as its last update. Files backed up after that are not in it.",
    "It restores files, not permissions, file times, symbolic links or empty folders.",
];

/// How to turn it off and remove the files, for the "Learn more" guide.
pub const HOW_TO_TURN_OFF: &str = "To stop it, turn it off in Settings \u{203a} Security. Files already written stay in your storage until you remove them there with \u{201c}Remove recovery data from storage\u{201d}.";

/// How to restore, for the "Learn more" guide.
pub const HOW_TO_RESTORE: &str = "To restore without CloudLess, download your backup folder from your storage, then run the CloudLess recovery tool (cloudless-recover) on it with your recovery key. The HOW-TO-RECOVER.txt file in your storage says where to get it.";

/// Colour of a status badge. Only [`BadgeTone::Success`] is green, and only
/// `ready` gets it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadgeTone {
    Success,
    Warning,
    Error,
    Neutral,
}

impl BadgeTone {
    /// Theme classes of the badge (tokens, not raw palette colours).
    pub fn badge_class(self) -> &'static str {
        match self {
            BadgeTone::Success => "bg-success-tint text-success",
            BadgeTone::Warning => "bg-warning-tint text-warning",
            BadgeTone::Error => "bg-error-tint text-error",
            BadgeTone::Neutral => "bg-bg text-text-secondary",
        }
    }

    /// Theme class of a plain result line in this tone.
    pub fn text_class(self) -> &'static str {
        match self {
            BadgeTone::Success => "text-success",
            BadgeTone::Warning => "text-warning",
            BadgeTone::Error => "text-error",
            BadgeTone::Neutral => "text-text-secondary",
        }
    }
}

/// How one storage's status is shown and which actions it offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusView {
    /// Badge text.
    pub label: &'static str,
    pub tone: BadgeTone,
    /// One plain sentence under the storage name.
    pub explanation: &'static str,
    /// Offer "Create recovery key" (only when the index needs one).
    pub offer_create_key: bool,
}

/// The badge, sentence and key action for a recorded status. `None` means
/// nothing was ever attempted for this storage on this computer.
///
/// "Ready" (green) is returned only for `Ready`; every other status, including
/// `None`, is neutral, warning or error, so the card never shows an OK state
/// the writer did not record.
pub fn status_view(status: Option<RecoveryExportStatus>) -> StatusView {
    match status {
        Some(RecoveryExportStatus::Ready) => StatusView {
            label: "Ready",
            tone: BadgeTone::Success,
            explanation: "This storage can be restored without CloudLess, with your recovery key, as of the last update.",
            offer_create_key: false,
        },
        Some(RecoveryExportStatus::OutOfDate) => StatusView {
            label: "Out of date",
            tone: BadgeTone::Warning,
            explanation: "The last update did not finish. The copy in your storage may miss your latest backups.",
            offer_create_key: false,
        },
        Some(RecoveryExportStatus::Failed) => StatusView {
            label: "Failed",
            tone: BadgeTone::Error,
            explanation: "Nothing usable was written to this storage yet, so recovery without CloudLess does not work for it.",
            offer_create_key: false,
        },
        Some(RecoveryExportStatus::NeedsRecoveryKey) => StatusView {
            label: "Needs a recovery key",
            tone: BadgeTone::Warning,
            explanation: "The index was written, but it can't be opened until you create a recovery key.",
            offer_create_key: true,
        },
        Some(RecoveryExportStatus::NotSupported) => StatusView {
            label: "Not supported",
            tone: BadgeTone::Neutral,
            explanation: "Your CloudLess server does not support this yet.",
            offer_create_key: false,
        },
        Some(RecoveryExportStatus::Disabled) => StatusView {
            label: "Off",
            tone: BadgeTone::Neutral,
            explanation: "Recovery without CloudLess is turned off, so this storage is not updated.",
            offer_create_key: false,
        },
        None => StatusView {
            label: "Not written yet",
            tone: BadgeTone::Neutral,
            explanation: "Nothing has been written to this storage from this computer yet. Protection starts after the first successful update.",
            offer_create_key: false,
        },
    }
}

/// Whether "Update now" can be pressed: the setting is on and no update of
/// this storage is running from this card.
pub fn can_update_now(enabled: bool, running: bool) -> bool {
    enabled && !running
}

/// Whether a result keeps "Update now" disabled: `already_running` means an
/// update is in progress and one more run is queued, so pressing again does
/// nothing useful.
pub fn result_blocks_update(label: &str) -> bool {
    label == "already_running"
}

/// The "last updated" line, without the date (the caller adds the relative
/// time and an absolute tooltip). `None` = never updated.
pub fn last_updated_prefix(has_success: bool) -> &'static str {
    if has_success {
        "Last updated"
    } else {
        "Never updated"
    }
}

/// The warning for versions the server could not put in the index, or `None`
/// when every version is included.
pub fn skipped_versions_warning(skipped: u64) -> Option<String> {
    match skipped {
        0 => None,
        1 => Some("1 file version is not included yet.".to_string()),
        n => Some(format!("{n} file versions are not included yet.")),
    }
}

/// The user-facing meaning of an `export_recovery_index_now` label (see the
/// Tauri command). Unknown labels are shown as such, never as success.
pub fn export_result_message(label: &str) -> (BadgeTone, String) {
    if let Some(message) = label.strip_prefix("failed: ") {
        return (BadgeTone::Error, format!("Update failed: {message}"));
    }
    match label {
        "written" => (BadgeTone::Success, "Updated.".to_string()),
        "needs_recovery_key" => (
            BadgeTone::Warning,
            "Updated, but it can't be opened until you create a recovery key.".to_string(),
        ),
        "unchanged" => (
            BadgeTone::Neutral,
            "Nothing changed since the last update.".to_string(),
        ),
        "disabled" => (
            BadgeTone::Neutral,
            "Not updated: recovery without CloudLess is turned off.".to_string(),
        ),
        "not_supported" => (
            BadgeTone::Neutral,
            "Not updated: your CloudLess server does not support this yet.".to_string(),
        ),
        "already_running" => (
            BadgeTone::Neutral,
            "An update is already running. It will run once more when it finishes.".to_string(),
        ),
        "account_changed" => (
            BadgeTone::Warning,
            "Stopped because the signed-in account changed.".to_string(),
        ),
        other => (
            BadgeTone::Warning,
            format!(
                "The update ended with an unexpected result ({other}). Refresh to see the status."
            ),
        ),
    }
}

/// Body of the "Remove recovery data from storage?" confirmation for the
/// storage named `storage_name`, as separate short paragraphs (one dense
/// block was hard to read in the dialog). `enabled` is the account setting:
/// while it is on, the files would be written again, so a last paragraph says
/// to turn it off first (the dialog then offers "Turn off and remove").
pub fn remove_confirm_body(storage_name: &str, enabled: bool) -> Vec<String> {
    let mut body = vec![
        format!(
            "This deletes only CloudLess's recovery files from \u{201c}{storage_name}\u{201d}: the encrypted index, the copy of your key and HOW-TO-RECOVER.txt. Your backups are not touched."
        ),
        "Recovery without CloudLess stops working for this storage. Google Drive, OneDrive and Dropbox may keep old versions of these files for a while.".to_string(),
    ];
    if enabled {
        body.push("Recovery without CloudLess is still on, so CloudLess will write these files again, for example after the next backup. To keep them removed, turn it off first.".to_string());
    }
    body
}

/// The result line after a removal, and whether anything failed.
pub fn remove_result_message(
    storage_name: &str,
    resp: &RemoveRecoveryDataResponse,
) -> (BadgeTone, String) {
    let removed = resp.removed.len();
    let failed = resp.failed.len();
    let files = |n: usize| {
        if n == 1 {
            "1 file".to_string()
        } else {
            format!("{n} files")
        }
    };
    if failed == 0 {
        (
            BadgeTone::Success,
            format!(
                "Removed the recovery files from \u{201c}{storage_name}\u{201d} ({} deleted). Your backups were not touched.",
                files(removed)
            ),
        )
    } else {
        (
            BadgeTone::Error,
            format!(
                "Couldn't remove {} from \u{201c}{storage_name}\u{201d} ({} deleted). See Details, then try again.",
                files(failed),
                files(removed)
            ),
        )
    }
}

/// The storage's display name from the storage list, or a plain fallback.
/// Never the bare id: an unknown storage reads "A storage no longer in your
/// list".
pub fn storage_display_name(name: Option<&str>) -> String {
    match name {
        Some(n) if !n.trim().is_empty() => n.to_string(),
        _ => "A storage no longer in your list".to_string(),
    }
}

/// Whether the one-time notice is shown now.
///
/// - `unlocked`: the session is unlocked and on a main screen (not signing in,
///   locked or in setup).
/// - `seen`: the per-account flag; `None` while unknown or unreadable.
/// - `status`: the export status; `None` while unknown or failed.
///
/// Shown only when the account has not seen it, the server supports the
/// setting and it is on (a notice that says "it is on" must be true). Brand-new
/// accounts are marked as seen in the setup wizard, so they never get it.
pub fn should_show_notice(
    unlocked: bool,
    seen: Option<bool>,
    status: Option<&RecoveryExportStatusResponse>,
) -> bool {
    unlocked && seen == Some(false) && status.is_some_and(|s| s.setting_supported && s.enabled)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    /// Every status (and `None`) maps to the expected badge, colour and key
    /// action. Only `Ready` is green; `None`, out of date, failed and needs a
    /// key are never green.
    #[test]
    fn status_table() {
        use RecoveryExportStatus::*;
        let table: &[(Option<RecoveryExportStatus>, &str, BadgeTone, bool)] = &[
            (Some(Ready), "Ready", BadgeTone::Success, false),
            (Some(OutOfDate), "Out of date", BadgeTone::Warning, false),
            (Some(Failed), "Failed", BadgeTone::Error, false),
            (
                Some(NeedsRecoveryKey),
                "Needs a recovery key",
                BadgeTone::Warning,
                true,
            ),
            (
                Some(NotSupported),
                "Not supported",
                BadgeTone::Neutral,
                false,
            ),
            (Some(Disabled), "Off", BadgeTone::Neutral, false),
            (None, "Not written yet", BadgeTone::Neutral, false),
        ];
        for (status, label, tone, create) in table {
            let view = status_view(*status);
            assert_eq!(view.label, *label, "{status:?}");
            assert_eq!(view.tone, *tone, "{status:?}");
            assert_eq!(view.offer_create_key, *create, "{status:?}");
            assert!(!view.explanation.is_empty());
            if *status != Some(Ready) {
                assert_ne!(view.tone, BadgeTone::Success, "{status:?} must not look OK");
                assert!(!view.label.contains("Ready"), "{status:?}");
            }
        }
    }

    /// Only a Ready storage claims it can be restored without CloudLess.
    #[test]
    fn only_ready_claims_protection() {
        use RecoveryExportStatus::*;
        for status in [
            None,
            Some(OutOfDate),
            Some(Failed),
            Some(NeedsRecoveryKey),
            Some(NotSupported),
            Some(Disabled),
        ] {
            assert!(
                !status_view(status).explanation.contains("can be restored"),
                "{status:?}"
            );
        }
        assert!(
            status_view(Some(Ready))
                .explanation
                .contains("can be restored")
        );
    }

    /// "Update now" needs the setting on and no update running.
    #[test]
    fn update_button_enabled_only_when_on_and_idle() {
        assert!(can_update_now(true, false));
        assert!(!can_update_now(true, true));
        assert!(!can_update_now(false, false));
        assert!(!can_update_now(false, true));
    }

    /// Only an "already running" result keeps the button disabled.
    #[test]
    fn already_running_blocks_update() {
        assert!(result_blocks_update("already_running"));
        for label in [
            "written",
            "unchanged",
            "failed: x",
            "needs_recovery_key",
            "disabled",
        ] {
            assert!(!result_blocks_update(label), "{label}");
        }
    }

    /// The last-updated prefix says "Never updated" when there was no success.
    #[test]
    fn last_updated_prefix_for_never_and_some() {
        assert_eq!(last_updated_prefix(false), "Never updated");
        assert_eq!(last_updated_prefix(true), "Last updated");
    }

    /// No warning at 0, singular at 1, plural above.
    #[test]
    fn skipped_versions_wording() {
        assert_eq!(skipped_versions_warning(0), None);
        assert_eq!(
            skipped_versions_warning(1).as_deref(),
            Some("1 file version is not included yet.")
        );
        assert_eq!(
            skipped_versions_warning(42).as_deref(),
            Some("42 file versions are not included yet.")
        );
    }

    /// Every label the Tauri command returns maps to a message; only "written"
    /// is a success, failures keep their message, unknown labels are not OK.
    #[test]
    fn export_result_labels() {
        let table: &[(&str, BadgeTone, &str)] = &[
            ("written", BadgeTone::Success, "Updated."),
            (
                "needs_recovery_key",
                BadgeTone::Warning,
                "create a recovery key",
            ),
            ("unchanged", BadgeTone::Neutral, "Nothing changed"),
            ("disabled", BadgeTone::Neutral, "turned off"),
            ("not_supported", BadgeTone::Neutral, "does not support"),
            ("already_running", BadgeTone::Neutral, "already running"),
            ("account_changed", BadgeTone::Warning, "account changed"),
            (
                "failed: storage offline",
                BadgeTone::Error,
                "Update failed: storage offline",
            ),
            (
                "something_new",
                BadgeTone::Warning,
                "unexpected result (something_new)",
            ),
        ];
        for (label, tone, needle) in table {
            let (got_tone, text) = export_result_message(label);
            assert_eq!(got_tone, *tone, "{label}");
            assert!(text.contains(needle), "{label}: {text}");
        }
    }

    /// The remove confirmation says what it deletes, that backups stay, that
    /// Drive/OneDrive may keep revisions and that recovery stops working; and,
    /// only while the setting is on, that the files come back unless it is
    /// turned off first. It is split into short paragraphs: the visual review
    /// found the single block too dense to read in the dialog.
    #[test]
    fn remove_confirm_copy() {
        let off = remove_confirm_body("My Drive", false);
        // Two paragraphs while the setting is off, none of them empty.
        assert_eq!(off.len(), 2);
        assert!(off.iter().all(|p| !p.trim().is_empty()));
        let off_text = off.join(" ");
        for needle in [
            "only CloudLess's recovery files",
            "\u{201c}My Drive\u{201d}",
            "Your backups are not touched",
            "Google Drive, OneDrive and Dropbox may keep old versions",
            "stops working for this storage",
        ] {
            assert!(
                off_text.contains(needle),
                "missing {needle:?} in {off_text}"
            );
        }
        assert!(!off_text.contains("turn it off first"));

        // Setting on: the same paragraphs plus one about turning it off.
        let on = remove_confirm_body("My Drive", true);
        assert_eq!(on.len(), 3);
        assert_eq!(&on[..2], &off[..]);
        assert!(on[2].contains("write these files again"));
        assert!(on[2].contains("turn it off first"));
    }

    /// Removal results: all removed is a success that says backups stayed;
    /// any failure is an error with the counts.
    #[test]
    fn remove_result_copy() {
        let id = Uuid::now_v7();
        let ok = RemoveRecoveryDataResponse {
            storage_id: id,
            removed: vec!["a".into(), "b".into()],
            failed: vec![],
        };
        let (tone, text) = remove_result_message("S3", &ok);
        assert_eq!(tone, BadgeTone::Success);
        assert!(text.contains("2 files deleted"), "{text}");
        assert!(text.contains("backups were not touched"));

        let partial = RemoveRecoveryDataResponse {
            storage_id: id,
            removed: vec!["a".into()],
            failed: vec![("b".into(), "timeout".into())],
        };
        let (tone, text) = remove_result_message("S3", &partial);
        assert_eq!(tone, BadgeTone::Error);
        assert!(text.contains("Couldn't remove 1 file"), "{text}");
        assert!(text.contains("1 file deleted"), "{text}");
    }

    /// The storage list name is used; a missing or blank one never falls back
    /// to the id.
    #[test]
    fn storage_name_fallback() {
        assert_eq!(storage_display_name(Some("Work S3")), "Work S3");
        assert_eq!(
            storage_display_name(Some("  ")),
            "A storage no longer in your list"
        );
        assert_eq!(
            storage_display_name(None),
            "A storage no longer in your list"
        );
    }

    /// A status response with the given setting flags.
    fn status(enabled: bool, supported: bool) -> RecoveryExportStatusResponse {
        RecoveryExportStatusResponse {
            enabled,
            setting_supported: supported,
            storages: vec![],
        }
    }

    /// The notice shows only for an unlocked account that has not seen it
    /// (existing account after upgrade) with the setting supported and on.
    /// Locked/signing in, already seen (including new accounts marked in
    /// setup), unknown flag, unknown status, old server or setting off: hidden.
    #[test]
    fn notice_visibility_rules() {
        let on = status(true, true);
        // Existing account after the upgrade: shown.
        assert!(should_show_notice(true, Some(false), Some(&on)));
        // Locked or signing in.
        assert!(!should_show_notice(false, Some(false), Some(&on)));
        // Seen already: dismissed before, or a new account that went through setup.
        assert!(!should_show_notice(true, Some(true), Some(&on)));
        // Flag not known yet or unreadable.
        assert!(!should_show_notice(true, None, Some(&on)));
        // Status not loaded or failed.
        assert!(!should_show_notice(true, Some(false), None));
        // Old server: nothing is written, so nothing to announce.
        assert!(!should_show_notice(
            true,
            Some(false),
            Some(&status(true, false))
        ));
        // Turned off already (for example on another computer).
        assert!(!should_show_notice(
            true,
            Some(false),
            Some(&status(false, true))
        ));
    }

    /// The copy keeps the hard rules: brand spelled CloudLess, no promises.
    #[test]
    fn copy_has_no_promises() {
        let all = [
            WHAT_IS_WRITTEN,
            WHY_IT_IS_WRITTEN,
            WHAT_IT_REVEALS,
            WHEN_IT_STARTS,
            WHERE_TO_SEE_STATUS,
            SETUP_INFO,
            KEY_LOCATION_ADVICE,
            HOW_TO_TURN_OFF,
            HOW_TO_RESTORE,
        ]
        .join(" ")
            + &LIMITS.join(" ");
        for banned in ["guarantee", "unbreakable", "always safe", "cannot see"] {
            assert!(!all.to_lowercase().contains(banned), "{banned}");
        }
        assert!(!all.contains("Cloudless"));
        // The setup line is the two sentences the brief asks for.
        assert_eq!(SETUP_INFO.matches(". ").count() + 1, 2);
    }
}
