//! Full-screen "create a recovery key" reminder for existing accounts (D2b).
//!
//! Shown as its own app phase (`AppPhase::RecoveryKeyReminder`) after unlock and the
//! policy gate, before the dashboard. It is a normal page, not an overlay: the user
//! cannot see or reach the app behind it, but "Not now" always lets them continue,
//! and the screen comes back on every unlock until a key exists.

use api_types::encryption::RecoveryKeyMode;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::tauri_invoke_no_args;
use crate::components::recovery_key_flow::RecoveryKeyFlow;
use crate::state::*;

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
            let result = tauri_invoke_no_args::<bool>("has_recovery_key")
                .await
                .map_err(|e| e.user_message().to_string());
            let _ = set_check.try_set(recovery_check_outcome(result));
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
                        <p role="status" class="text-center text-text-secondary">"Checking your recovery key..."</p>
                    }.into_any(),
                    RecoveryCheck::Nudge => view! {
                        <div>
                            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Create a Recovery Key"</h2>
                            <p class="text-text-secondary mb-6">
                                "Your account has no recovery key. If you forget your encryption password, CloudLess cannot reset it and your backup cannot be unlocked."
                            </p>
                            <RecoveryKeyFlow
                                mode=RecoveryKeyMode::Create
                                on_done=continue_to_app
                                on_cancel=continue_to_app
                                cancel_label="Not now"
                            />
                        </div>
                    }.into_any(),
                    RecoveryCheck::Failed(message) => view! {
                        <div>
                            <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Unlocked"</h2>
                            <div role="alert" class="bg-error-tint border border-error-border text-error rounded-xl px-4 py-3 text-sm mb-5">
                                {format!("Couldn't check your recovery key. {message}")}
                            </div>
                            <div class="flex gap-3">
                                <button
                                    type="button"
                                    class="flex-1 py-3 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all"
                                    on:click=move |_| continue_to_app.run(())
                                >
                                    "Continue without checking"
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
}
