//! Google Drive consent copy and the "permission needed" retry notice, shared by
//! the setup wizard and Settings (add storage and Reconnect) so all three say the
//! same thing (ONB-1).
//!
//! Google lets people untick the Drive box on its consent screen. Without that
//! box CloudLess can't save backups, so the hint says so *before* the browser
//! opens, and a "not granted" answer is shown as a calm notice with
//! "Try again" instead of a red error.

use leptos::prelude::*;

use crate::components::common::TauriClientError;

/// What CloudLess can see in the user's Drive. Plain words, no OAuth scope names.
pub const GOOGLE_DRIVE_ACCESS_NOTE: &str = "CloudLess only requests access to files it creates. Your existing Drive files are not accessible.";

/// Asks the user to leave the Drive box ticked on Google's screen.
pub const GOOGLE_DRIVE_CHECKBOX_HINT: &str = "On Google's screen, leave the box ticked that lets \
     CloudLess see, edit, create and delete the files it creates in Google Drive. Without it, \
     CloudLess can't save backups.";

/// The sentences shown before a button that opens Google's consent screen, in
/// order. `button` is the button's label ("Connect" or "Reconnect").
pub fn google_drive_consent_text(button: &str) -> [String; 3] {
    [
        format!("Clicking {button} will open Google's consent screen in your browser."),
        GOOGLE_DRIVE_ACCESS_NOTE.to_string(),
        GOOGLE_DRIVE_CHECKBOX_HINT.to_string(),
    ]
}

/// A Google Drive attempt that ended with the Drive permission not granted:
/// the curated message to show and what to run again on "Try again".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionRetry<T> {
    /// Text from the Tauri side, shown as-is in the notice.
    pub message: String,
    /// The same input as the failed attempt (storage name, or storage id for
    /// Reconnect), so "Try again" never asks the user to retype anything.
    pub input: T,
}

/// How a failed Google Drive connect is shown: a calm retry notice for "Drive
/// permission not granted", the usual red alert text for everything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectFailure<T> {
    PermissionNeeded(PermissionRetry<T>),
    Alert(String),
}

/// Decides between the retry notice and the red alert for a failed attempt
/// that used `input`. `context` prefixes the alert text the same way
/// [`TauriClientError::ui_message`] does (empty for the bare user message).
pub fn connect_failure<T>(e: &TauriClientError, context: &str, input: T) -> ConnectFailure<T> {
    match e {
        TauriClientError::PermissionNotGranted { message } => {
            ConnectFailure::PermissionNeeded(PermissionRetry {
                message: message.clone(),
                input,
            })
        }
        other => ConnectFailure::Alert(other.ui_message(context)),
    }
}

/// The consent hint paragraph shown above Connect / Reconnect.
#[component]
pub fn GoogleDriveConsentHint(
    /// Label of the button that opens Google's screen ("Connect", "Reconnect").
    button: &'static str,
    /// Paragraph classes; the wizard and Settings use different text sizes.
    #[prop(optional, into)]
    class: Option<String>,
) -> impl IntoView {
    let [opening, access, checkbox] = google_drive_consent_text(button);
    let class = class.unwrap_or_else(|| "text-xs text-text-secondary".to_string());
    view! {
        <p class=class data-testid="gdrive-consent-hint">
            {opening}" "{access}" "
            <span class="font-medium text-text-primary">{checkbox}</span>
        </p>
    }
}

/// Calm notice for "Google Drive permission is needed": the message, a
/// "Try again" button that restarts the same attempt at once, and a way to
/// close it. Announced politely (`role="status"`), not as an error.
#[component]
pub fn PermissionNeededNotice(
    /// Curated text from the Tauri side.
    #[prop(into)]
    message: String,
    /// True while an attempt is running; disables "Try again" so a double click
    /// can't start a second flow.
    #[prop(into)]
    busy: Signal<bool>,
    /// Restarts the same attempt (same storage name, or the same Reconnect).
    on_retry: Callback<()>,
    /// Closes the notice without retrying.
    on_dismiss: Callback<()>,
) -> impl IntoView {
    view! {
        <div
            class="flex flex-col gap-3 bg-warning-tint border border-warning-border rounded-xl p-3"
            role="status"
            aria-live="polite"
            data-testid="gdrive-permission-needed"
        >
            <p class="text-sm text-text-primary">{message}</p>
            <div class="flex flex-wrap items-center gap-2">
                <button
                    type="button"
                    class="px-4 py-1.5 text-sm font-medium rounded-lg bg-accent text-white disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                    disabled=move || busy.get()
                    on:click=move |_| {
                        // Checked again here: the button may not have re-rendered yet.
                        if !busy.get_untracked() {
                            on_retry.run(());
                        }
                    }
                >
                    "Try again"
                </button>
                <button
                    type="button"
                    class="px-4 py-1.5 text-sm rounded-lg border border-border text-text-secondary hover:text-text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-border"
                    on:click=move |_| on_dismiss.run(())
                >
                    "Close"
                </button>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::common::GENERIC_ERROR_MESSAGE;

    /// The hint says what to leave ticked and why, before the browser opens,
    /// and keeps the "only files it creates" reassurance without OAuth jargon.
    #[test]
    fn consent_text_names_the_box_without_jargon() {
        let [opening, access, checkbox] = google_drive_consent_text("Connect");
        assert_eq!(
            opening,
            "Clicking Connect will open Google's consent screen in your browser."
        );
        assert!(access.contains("only requests access to files it creates"));
        assert!(checkbox.starts_with("On Google's screen, leave the box ticked"));
        assert!(checkbox.contains("see, edit, create and delete the files it creates"));
        assert!(checkbox.contains("can't save backups"));
        for line in [&opening, &access, &checkbox] {
            assert!(!line.contains("scope"), "jargon in: {line}");
            assert!(!line.contains("drive.file"), "jargon in: {line}");
            assert!(!line.contains("  "), "double space in: {line}");
        }
    }

    /// Reconnect uses the same sentences, only the button name differs, so
    /// the wizard, Settings and Reconnect can't drift apart.
    #[test]
    fn reconnect_text_differs_only_in_the_button_name() {
        let connect = google_drive_consent_text("Connect");
        let reconnect = google_drive_consent_text("Reconnect");
        assert!(reconnect[0].starts_with("Clicking Reconnect "));
        assert_eq!(connect[1..], reconnect[1..]);
    }

    /// "Permission not granted" becomes the retry notice with the curated
    /// message, never the red alert.
    #[test]
    fn permission_not_granted_becomes_the_retry_notice() {
        let e = TauriClientError::PermissionNotGranted {
            message: "Google Drive permission is needed.".to_string(),
        };
        let failure = connect_failure(&e, "Couldn't connect Google Drive", "Work Drive");
        assert_eq!(
            failure,
            ConnectFailure::PermissionNeeded(PermissionRetry {
                message: "Google Drive permission is needed.".to_string(),
                input: "Work Drive",
            })
        );
    }

    /// "Try again" reuses exactly the storage name of the failed attempt, so the
    /// user never retypes it (the bug that triggered ONB-1).
    #[test]
    fn retry_keeps_the_same_storage_name() {
        let e = TauriClientError::PermissionNotGranted {
            message: "m".to_string(),
        };
        let typed = "  My Drive (laptop) ".to_string();
        match connect_failure(&e, "", typed.clone()) {
            ConnectFailure::PermissionNeeded(retry) => assert_eq!(retry.input, typed),
            ConnectFailure::Alert(text) => panic!("expected the retry notice, got alert {text}"),
        }
    }

    /// Every other error keeps today's red alert, with the same text as before
    /// (context + user message, generic text for internal errors).
    #[test]
    fn other_errors_stay_red_alerts() {
        let user_facing = TauriClientError::UserFacing {
            message: "Different Google account.".to_string(),
        };
        assert_eq!(
            connect_failure(&user_facing, "Couldn't connect Google Drive", ()),
            ConnectFailure::Alert(
                "Couldn't connect Google Drive. Different Google account.".into()
            )
        );
        let internal = TauriClientError::Internal {
            message: "Token exchange failed: raw".to_string(),
        };
        assert_eq!(
            connect_failure(&internal, "", ()),
            ConnectFailure::Alert(GENERIC_ERROR_MESSAGE.to_string())
        );
    }
}
