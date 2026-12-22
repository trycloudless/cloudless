//! Recovery key reminder on the phone.
//!
//! The phone version of the desktop `RecoveryKeyReminder`: after unlock and
//! the policy gate, accounts without a recovery key are asked to create one
//! before the app opens. It checks with `has_recovery_key` and offers the
//! shared [`RecoveryKeyFlow`] in `Create` mode. "Not now" always continues, a
//! failed check offers Retry and "Continue without checking", and an existing
//! key goes straight to the app. Same commands, same rules and same copy as
//! the desktop. The key is never logged.
//!
//! On a phone the flow is given the platform, so Copy uses the sensitive
//! clipboard, "Save to Files / share" replaces "Download .txt", and the
//! privacy screen is on while the key is shown, as on the setup screen.

use api_types::encryption::RecoveryKeyMode;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::recovery_key_reminder::{
    REMINDER_BODY, REMINDER_CHECKING, REMINDER_CONTINUE_ANYWAY, REMINDER_FAILED_TITLE,
    REMINDER_NOT_NOW, REMINDER_TITLE, RecoveryCheck, check_recovery_reminder, reminder_failed_text,
};
use crate::components::recovery_key_flow::{RecoveryKeyFlow, phone_platform_for};
use crate::mobile::flow::{FlowActions, FlowError, FlowScreen};
use crate::state::*;

/// Title for each check state: the create-key heading while asking and when
/// no key exists, and the desktop's "Unlocked" heading when the check failed
/// (the app is unlocked either way).
pub(crate) fn reminder_title(check: &RecoveryCheck) -> &'static str {
    match check {
        RecoveryCheck::Failed(_) => REMINDER_FAILED_TITLE,
        RecoveryCheck::Checking | RecoveryCheck::Continue | RecoveryCheck::Nudge => REMINDER_TITLE,
    }
}

/// Lead line: why a recovery key matters, shown only once we know there is
/// none (never while asking, so it can't claim a key is missing too early).
pub(crate) fn reminder_lead(check: &RecoveryCheck) -> &'static str {
    match check {
        RecoveryCheck::Nudge => REMINDER_BODY,
        _ => "",
    }
}

/// The phone reminder screen. Shown for `AppPhase::RecoveryKeyReminder` in
/// the `mobile` build.
#[component]
pub fn RecoveryReminderScreen() -> impl IntoView {
    let (Some((_, set_phase)), Some(is_unlocked)) = (
        use_context::<PhaseSignal>(),
        use_context::<IsUnlockedSignal>(),
    ) else {
        leptos::logging::error!("RecoveryReminderScreen: context missing");
        return ().into_any();
    };

    let (check, set_check) = signal(RecoveryCheck::Checking);

    // Ask the app whether the account has a recovery key.
    let run_check = move || {
        set_check.set(RecoveryCheck::Checking);
        spawn_local(async move {
            let _ = set_check.try_set(check_recovery_reminder().await);
        });
    };
    run_check();

    // Leave the reminder for the app ("Not now", key created, or check skipped).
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

    let phone_platform = use_context::<SessionSignal>()
        .and_then(|(s, _)| phone_platform_for(&s.with_untracked(|s| s.device_platform.clone())));
    view! {
        <FlowScreen
            title=Signal::derive(move || check.with(reminder_title).to_string())
            lead=Signal::derive(move || check.with(reminder_lead).to_string())
            testid="mobile-recovery-reminder"
        >
            {move || match check.get() {
                RecoveryCheck::Checking | RecoveryCheck::Continue => view! {
                    <p class="mob-status" role="status">{REMINDER_CHECKING}</p>
                }.into_any(),
                RecoveryCheck::Nudge => view! {
                    <RecoveryKeyFlow
                        mode=RecoveryKeyMode::Create
                        phone_platform=phone_platform.clone()
                        on_done=continue_to_app
                        on_cancel=continue_to_app
                        cancel_label=REMINDER_NOT_NOW
                    />
                }.into_any(),
                RecoveryCheck::Failed(message) => view! {
                    <FlowError
                        message=reminder_failed_text(&message)
                        on_retry=Callback::new(move |()| run_check())
                    />
                }.into_any(),
            }}
            <FlowActions slot>
                {move || matches!(check.get(), RecoveryCheck::Failed(_)).then(|| view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-recovery-reminder-continue"
                        on:click=move |_| continue_to_app.run(())
                    >
                        {REMINDER_CONTINUE_ANYWAY}
                    </button>
                })}
            </FlowActions>
        </FlowScreen>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The heading matches the desktop for every state: "Unlocked" only when
    /// the check failed, the create-key heading otherwise.
    #[test]
    fn title_follows_the_check() {
        assert_eq!(reminder_title(&RecoveryCheck::Checking), REMINDER_TITLE);
        assert_eq!(reminder_title(&RecoveryCheck::Nudge), REMINDER_TITLE);
        assert_eq!(
            reminder_title(&RecoveryCheck::Failed("offline".into())),
            REMINDER_FAILED_TITLE
        );
    }

    /// "Your account has no recovery key" appears only once the app said so;
    /// while checking or after a failed check it would be a guess.
    #[test]
    fn lead_claims_a_missing_key_only_when_known() {
        assert_eq!(reminder_lead(&RecoveryCheck::Nudge), REMINDER_BODY);
        assert_eq!(reminder_lead(&RecoveryCheck::Checking), "");
        assert_eq!(reminder_lead(&RecoveryCheck::Failed("x".into())), "");
    }
}
