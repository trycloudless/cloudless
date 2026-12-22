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

// ── Sign-in, sign-up and unlock (01–07) ─────────────────────────────
//
// Wording follows the desktop forms so both apps say the same thing; only the
// phone-only lines are marked proposed copy.

/// Retry button on every phone screen that failed to load.
pub const RETRY_LABEL: &str = "Retry";
/// Sign-out button on the sign-in gates and the setup screens.
pub const SIGN_OUT_LABEL: &str = "Sign out";
/// Banner shown while the phone has no network. proposed copy
pub const OFFLINE_NOTICE: &str = "You're offline. Connect to Wi-Fi or mobile data to continue.";

/// Sign-in screen (01).
pub const SIGN_IN_TITLE: &str = "Welcome Back";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_LEAD: &str = "Log in to manage your private backups";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_ACTION: &str = "Log In";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_BUSY: &str = "Logging in...";
/// Link from sign-in to the reset screen (03).
pub const FORGOT_LINK: &str = "Forgot your password?";
/// Link from sign-in to sign-up.
pub const TO_SIGN_UP: &str = "Don't have an account? Sign Up";

/// Sign-up variant of 01.
pub const SIGN_UP_TITLE: &str = "Create Account";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_LEAD: &str = "Create your account to start private backup";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_ACTION: &str = "Sign Up";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_BUSY: &str = "Creating...";
/// Link from sign-up back to sign-in.
pub const TO_SIGN_IN: &str = "Already have an account? Log In";
/// Hint under the sign-up password field.
pub const SIGN_UP_PASSWORD_HINT: &str = "Use at least 8 characters";

/// Email verification (02).
pub const VERIFY_TITLE: &str = "Verify Your Email";
/// See [`VERIFY_TITLE`]. Followed by the address.
pub const VERIFY_LEAD: &str = "We sent a 6-digit code to";
/// See [`VERIFY_TITLE`].
pub const VERIFY_CODE_LABEL: &str = "Verification Code";
/// See [`VERIFY_TITLE`].
pub const VERIFY_ACTION: &str = "Verify Email";
/// See [`VERIFY_TITLE`].
pub const VERIFY_BUSY: &str = "Verifying...";
/// See [`VERIFY_TITLE`].
pub const RESEND_ACTION: &str = "Resend Code";
/// See [`VERIFY_TITLE`].
pub const RESEND_BUSY: &str = "Sending...";
/// Back link of the verification and reset screens.
pub const BACK_TO_SIGN_IN: &str = "Back to Sign In";

/// Forgot password (03).
pub const FORGOT_TITLE: &str = "Forgot Password";
/// See [`FORGOT_TITLE`].
pub const FORGOT_LEAD: &str = "Enter your email and we'll send you a reset link.";
/// See [`FORGOT_TITLE`].
pub const FORGOT_ACTION: &str = "Send Reset Link";
/// See [`FORGOT_TITLE`].
pub const FORGOT_BUSY: &str = "Sending...";

/// Policy acceptance (04).
pub const POLICY_TITLE: &str = "Before you continue";
/// Lead for a new account.
pub const POLICY_LEAD_NEW: &str =
    "To complete your account setup, please review and accept the following policies.";
/// Lead after a policy update.
pub const POLICY_LEAD_UPDATED: &str =
    "Our policies have been updated. Please review and accept them to continue using CloudLess.";
/// See [`POLICY_TITLE`].
pub const POLICY_ACCEPT: &str = "I Accept";
/// See [`POLICY_TITLE`].
pub const POLICY_LOADING: &str = "Loading policies...";
/// See [`POLICY_TITLE`].
pub const POLICY_FULL_TEXT: &str = "View full policy \u{2197}";

/// Unlock (05).
pub const UNLOCK_TITLE: &str = "Unlock Encryption";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_LEAD: &str = "Enter your encryption password to access your data";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BIOMETRIC: &str = "Unlock with Biometrics";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BIOMETRIC_BUSY: &str = "Authenticating...";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_PASSWORD_LABEL: &str = "Encryption Password";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_ACTION: &str = "Unlock";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BUSY: &str = "Unlocking...";
/// Link from unlock to the recovery key screen (06).
pub const USE_RECOVERY_KEY: &str = "Forgot password? Use Recovery Key";
/// Way out of the unlock screen.
pub const OTHER_ACCOUNT: &str = "Sign in with a different account";

/// Recovery key unlock (06).
pub const RECOVERY_TITLE: &str = "Recovery Key";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_LEAD: &str = "Enter your recovery key to unlock your encryption";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_ACTION: &str = "Recover";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_BUSY: &str = "Recovering...";
/// See [`RECOVERY_TITLE`].
pub const BACK_TO_PASSWORD: &str = "Back to password unlock";
/// New-password step after a recovery-key unlock (06).
pub const NEW_PASSWORD_TITLE: &str = "Set New Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_LEAD: &str = "Recovery successful. Please set a new encryption password.";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_LABEL: &str = "New Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const CONFIRM_PASSWORD_LABEL: &str = "Confirm Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_ACTION: &str = "Set Password & Continue";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_BUSY: &str = "Setting password...";

/// Enable-biometrics sheet over Home (07). proposed copy
pub const BIOMETRIC_OFFER_TITLE: &str = "Unlock with biometrics?";
/// See [`BIOMETRIC_OFFER_TITLE`]. Says where the key goes and that the
/// password keeps working, so the trade-off is stated honestly. proposed copy
pub const BIOMETRIC_OFFER_BODY: &str = "Unlock CloudLess with your face or fingerprint instead of typing your encryption password. On this phone your encryption key is locked with a key from the phone's secure storage, which is released only after a biometric check. Your password keeps working.";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_ACCEPT: &str = "Turn On";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_BUSY: &str = "Turning on...";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_DECLINE: &str = "Not Now";
/// Toast after biometrics were turned on from the offer. proposed copy
pub const BIOMETRIC_OFFER_DONE: &str = "Biometric unlock is on.";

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
            RETRY_LABEL,
            SIGN_OUT_LABEL,
            OFFLINE_NOTICE,
            SIGN_IN_TITLE,
            SIGN_IN_LEAD,
            SIGN_IN_ACTION,
            SIGN_IN_BUSY,
            FORGOT_LINK,
            TO_SIGN_UP,
            SIGN_UP_TITLE,
            SIGN_UP_LEAD,
            SIGN_UP_ACTION,
            SIGN_UP_BUSY,
            TO_SIGN_IN,
            SIGN_UP_PASSWORD_HINT,
            VERIFY_TITLE,
            VERIFY_LEAD,
            VERIFY_CODE_LABEL,
            VERIFY_ACTION,
            VERIFY_BUSY,
            RESEND_ACTION,
            RESEND_BUSY,
            BACK_TO_SIGN_IN,
            FORGOT_TITLE,
            FORGOT_LEAD,
            FORGOT_ACTION,
            FORGOT_BUSY,
            POLICY_TITLE,
            POLICY_LEAD_NEW,
            POLICY_LEAD_UPDATED,
            POLICY_ACCEPT,
            POLICY_LOADING,
            POLICY_FULL_TEXT,
            UNLOCK_TITLE,
            UNLOCK_LEAD,
            UNLOCK_BIOMETRIC,
            UNLOCK_BIOMETRIC_BUSY,
            UNLOCK_PASSWORD_LABEL,
            UNLOCK_ACTION,
            UNLOCK_BUSY,
            USE_RECOVERY_KEY,
            OTHER_ACCOUNT,
            RECOVERY_TITLE,
            RECOVERY_LEAD,
            RECOVERY_ACTION,
            RECOVERY_BUSY,
            BACK_TO_PASSWORD,
            NEW_PASSWORD_TITLE,
            NEW_PASSWORD_LEAD,
            NEW_PASSWORD_LABEL,
            CONFIRM_PASSWORD_LABEL,
            NEW_PASSWORD_ACTION,
            NEW_PASSWORD_BUSY,
            BIOMETRIC_OFFER_TITLE,
            BIOMETRIC_OFFER_BODY,
            BIOMETRIC_OFFER_ACCEPT,
            BIOMETRIC_OFFER_BUSY,
            BIOMETRIC_OFFER_DECLINE,
            BIOMETRIC_OFFER_DONE,
        ];
        for text in all.iter().chain(&BACKUPS_SEGMENTS).chain(&TAB_LABELS) {
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
    }
}
