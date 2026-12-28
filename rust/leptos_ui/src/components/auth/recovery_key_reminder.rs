//! Full-screen "create a recovery key" reminder for existing accounts (D2b).
//!
//! Shown as its own app phase (`AppPhase::RecoveryKeyReminder`) after unlock and the
//! policy gate, before the dashboard. It is a normal page, not an overlay: the user
//! cannot see or reach the app behind it, but "Not now" always lets them continue,
//! and the screen comes back on every unlock until a key exists.

use api_types::encryption::RecoveryKeyMode;
use leptos::prelude::*;
use shared_ui::display::ErrorAlert;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::components::recovery_key_flow::RecoveryKeyFlow;
use crate::state::*;

/// Shown while `has_recovery_key` runs. Shared with the phone reminder.
pub(crate) const REMINDER_CHECKING: &str = "Checking your recovery key...";
/// Heading when the account has no recovery key.
pub(crate) const REMINDER_TITLE: &str = "Create a Recovery Key";
/// Why a recovery key matters, under [`REMINDER_TITLE`].
pub(crate) const REMINDER_BODY: &str = "Your account has no recovery key. If you forget your encryption password, CloudLess cannot reset it and your backup cannot be unlocked.";
/// Cancel label of the create flow: the reminder can always be skipped.
pub(crate) const REMINDER_NOT_NOW: &str = "Not now";
/// Heading when the check failed: the app is unlocked either way.
pub(crate) const REMINDER_FAILED_TITLE: &str = "Unlocked";
/// Skips the reminder after a failed check.
pub(crate) const REMINDER_CONTINUE_ANYWAY: &str = "Continue without checking";

/// The failed-check line, with the reason from the app.
pub(crate) fn reminder_failed_text(message: &str) -> String {
    format!("Couldn't check your recovery key. {message}")
}

/// Asks the app whether the account has a recovery key and maps the answer
/// with [`recovery_check_outcome`]. Shared with the phone reminder.
pub(crate) async fn check_recovery_reminder() -> RecoveryCheck {
    let result = tauri_invoke_no_args::<bool>("has_recovery_key")
        .await
        .map_err(|e| e.user_message().to_string());
    recovery_check_outcome(result)
}

/// What to do given the result of `has_recovery_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecoveryCheck {
    /// Still asking the desktop app.
    Checking,
    /// A recovery key exists: continue to the app.
    Continue,
    /// No recovery key: show the create-key screen.
    Nudge,
    /// The check failed: show the reason with Retry and "Continue without checking".
    Failed(String),
}

/// Map the `has_recovery_key` result onto the next step. An error never counts as
/// "no key" (that would nag wrongly) or as "has a key" (that would hide the risk).
pub(crate) fn recovery_check_outcome(result: Result<bool, String>) -> RecoveryCheck {
    match result {
        Ok(true) => RecoveryCheck::Continue,
        Ok(false) => RecoveryCheck::Nudge,
        Err(message) => RecoveryCheck::Failed(message),
    }
}

/// Full-screen reminder page. Checks for a recovery key on mount; goes straight to
/// the dashboard when one exists, otherwise offers [`RecoveryKeyFlow`] in `Create`
/// mode with a "Not now" escape.
#[component]
pub fn RecoveryKeyReminder() -> impl IntoView {
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("RecoveryKeyReminder rendered without PhaseSignal context");
        return ().into_any();
    };
    let Some(is_unlocked) = use_context::<IsUnlockedSignal>() else {
        leptos::logging::error!("RecoveryKeyReminder rendered without IsUnlockedSignal context");
        return ().into_any();
    };

    let (check, set_check) = signal(RecoveryCheck::Checking);

    // Ask the desktop app whether the account has a recovery key.
    let run_check = move || {
        set_check.set(RecoveryCheck::Checking);
        spawn_local(async move {
            let _ = set_check.try_set(check_recovery_reminder().await);
        });
    };
    run_check();

    // Leave the reminder for the dashboard ("Not now", key created, or check skipped).
    let continue_to_app = Callback::new(move |_: ()| {
        is_unlocked.set(true);
        set_phase.set(AppPhase::Main(MainView::Dashboard));
    });

    // A key already exists: nothing to show.
    Effect::new(move || {
        if check.get() == RecoveryCheck::Continue {
            continue_to_app.run(());
        }
    });

    view! {
        <div class="min-h-screen flex items-center justify-center bg-bg p-6">
            <div class="w-full max-w-xl bg-surface border border-border rounded-2xl p-6 md:p-8">
                {move || match check.get() {
                    RecoveryCheck::Checking | RecoveryCheck::Continue => view! {
                        <p role="status" class="text-center text-text-secondary">{REMINDER_CHECKING}</p>
                    }.into_any(),
                    RecoveryCheck::Nudge => view! {
                        <div>
                            <h2 class="text-3xl font-display font-bold gradient-text mb-2">{REMINDER_TITLE}</h2>
                            <p class="text-text-secondary mb-6">{REMINDER_BODY}</p>
                            <RecoveryKeyFlow
                                mode=RecoveryKeyMode::Create
                                on_done=continue_to_app
                                on_cancel=continue_to_app
                                cancel_label=REMINDER_NOT_NOW
                            />
                        </div>
                    }.into_any(),
                    RecoveryCheck::Failed(message) => view! {
                        <div>
                            <h2 class="text-3xl font-display font-bold gradient-text mb-2">{REMINDER_FAILED_TITLE}</h2>
                            <ErrorAlert message=reminder_failed_text(&message) />
                            <div class="flex gap-3">
                                <button
                                    type="button"
                                    class="flex-1 py-3 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                                    on:click=move |_| continue_to_app.run(())
                                >
                                    {REMINDER_CONTINUE_ANYWAY}
                                </button>
                                <button
                                    type="button"
                                    class="flex-1 btn-gradient text-white py-3 rounded-xl font-semibold text-sm"
                                    on:click=move |_| run_check()
                                >
                                    "Retry"
                                </button>
                            </div>
                        </div>
                    }.into_any(),
                }}
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// D2b: an existing key continues, a missing key shows the create screen, and a
    /// failed check shows the Retry banner with the reason. An error must never be
    /// read as "no key" or "has a key".
    #[test]
    fn recovery_check_outcome_never_guesses() {
        assert_eq!(recovery_check_outcome(Ok(true)), RecoveryCheck::Continue);
        assert_eq!(recovery_check_outcome(Ok(false)), RecoveryCheck::Nudge);
        assert_eq!(
            recovery_check_outcome(Err("offline".to_string())),
            RecoveryCheck::Failed("offline".to_string())
        );
    }

    /// The failed-check line keeps the app's reason after the fixed lead, so
    /// the desktop and the phone show the same sentence.
    #[test]
    fn failed_text_appends_the_reason() {
        assert_eq!(
            reminder_failed_text("offline"),
            "Couldn't check your recovery key. offline"
        );
    }
}
