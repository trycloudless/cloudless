//! Unlock (05) and recovery-key unlock with a new password (06) on the phone.
//!
//! Biometrics come first when they are set up: the biometric button is the
//! primary action and the password form stays below it as the fallback. The
//! prompt only opens when the user taps the button, never by itself on
//! arrival. Every unlock path is the desktop one (`unlock_with_password`,
//! `unlock_with_biometrics`, `recover_with_key`,
//! `set_password_after_recovery`), so key handling is unchanged.
//!
//! The password, the recovery key and the new password are cleared when the
//! app goes to the background.

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::unlock_form::{
    NO_RECOVERY_KEY_WARNING, UnlockMode, UnlockSignals, biometric_ready_now, check_new_password,
    recover_with_key, set_password_after_recovery, unlock_with_biometrics, unlock_with_password,
};
use crate::components::recovery_key_flow::{privacy_screen_while, session_phone_platform};
use crate::mobile::copy::*;
use crate::mobile::flow::{
    FlowActions, FlowError, FlowScreen, SecretField, clear_secrets_when_hidden,
};
use crate::state::*;

/// Id of the password form.
const UNLOCK_FORM: &str = "mobile-unlock-form";
/// Id of the recovery key form.
const RECOVERY_FORM: &str = "mobile-recovery-form";
/// Id of the new-password form.
const NEW_PASSWORD_FORM: &str = "mobile-new-password-form";

/// Title and lead of each unlock step.
pub(crate) fn unlock_heading(mode: UnlockMode) -> (&'static str, &'static str) {
    match mode {
        UnlockMode::Password => (UNLOCK_TITLE, UNLOCK_LEAD),
        UnlockMode::RecoveryKey => (RECOVERY_TITLE, RECOVERY_LEAD),
        UnlockMode::ChangePassword => (NEW_PASSWORD_TITLE, NEW_PASSWORD_LEAD),
    }
}

/// Whether the privacy screen should be on in this unlock step: only while
/// the recovery key is typed. The password and new-password steps are
/// ordinary password fields, which the OS already masks.
fn unlock_privacy_wanted(mode: UnlockMode) -> bool {
    mode == UnlockMode::RecoveryKey
}

/// Unlock screen (05, 06).
#[component]
pub fn UnlockScreen() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let session_controls = SessionControls::from_context();

    let (mode, set_mode) = signal(UnlockMode::Password);
    let password = RwSignal::new(String::new());
    let recovery_key = RwSignal::new(String::new());
    let new_password = RwSignal::new(String::new());
    let confirm_password = RwSignal::new(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (biometric_ready, set_biometric_ready) = signal(false);
    let (biometric_busy, set_biometric_busy) = signal(false);
    clear_secrets_when_hidden(vec![password, recovery_key, new_password, confirm_password]);
    // The recovery key is typed on the recovery step: keep it out of the app
    // switcher and screenshots there, like every other recovery key screen.
    privacy_screen_while(
        session_phone_platform().is_some(),
        Signal::derive(move || unlock_privacy_wanted(mode.get())),
    );

    let signals = UnlockSignals {
        session,
        set_session,
        set_phase,
        set_error,
        set_loading,
    };

    // One-shot notice left by another screen (e.g. setup found encryption
    // already set up). Shown once, then cleared from the session.
    let notice = session.get_untracked().unlock_notice;
    if notice.is_some() {
        set_session.update(|s| s.unlock_notice = None);
    }

    spawn_local(async move {
        let _ = set_biometric_ready.try_set(biometric_ready_now().await);
    });

    let on_password = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        spawn_local(unlock_with_password(password.get_untracked(), signals));
    };

    let on_biometric = move |_| {
        if biometric_busy.get_untracked() {
            return;
        }
        set_biometric_busy.set(true);
        set_error.set(None);
        spawn_local(async move {
            if let Some(still_enabled) = unlock_with_biometrics(signals).await {
                let _ = set_biometric_ready.try_set(still_enabled);
            }
            let _ = set_biometric_busy.try_set(false);
        });
    };

    let on_recovery = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        // Sent as typed, as on the desktop: the key parser ignores spaces,
        // line breaks and dashes itself.
        let key = recovery_key.get_untracked();
        spawn_local(async move {
            match recover_with_key(key).await {
                Ok(()) => {
                    // The key has done its job; don't keep it in memory.
                    let _ = recovery_key.try_set(String::new());
                    let _ = set_loading.try_set(false);
                    let _ = set_mode.try_set(UnlockMode::ChangePassword);
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };

    let on_new_password = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        let (new_pw, confirm) = (
            new_password.get_untracked(),
            confirm_password.get_untracked(),
        );
        if let Err(message) = check_new_password(&new_pw, &confirm) {
            set_error.set(Some(message));
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        spawn_local(set_password_after_recovery(new_pw, signals));
    };

    let switch_to = move |next: UnlockMode| {
        set_error.set(None);
        set_mode.set(next);
    };

    let title = Signal::derive(move || unlock_heading(mode.get()).0.to_string());
    let lead = Signal::derive(move || unlock_heading(mode.get()).1.to_string());
    // Leaving the recovery step goes back to the password; the new-password
    // step has no way back, because the key has already been used.
    let on_back = Callback::new(move |()| {
        if mode.get_untracked() == UnlockMode::RecoveryKey {
            switch_to(UnlockMode::Password);
        }
    });
    let sign_out = Callback::new(move |()| session_controls.sign_out());

    let body = move || match mode.get() {
        UnlockMode::Password => view! {
            <form id=UNLOCK_FORM class="mob-form" on:submit=on_password>
                <SecretField
                    id="mobile-unlock-password"
                    label=UNLOCK_PASSWORD_LABEL
                    value=password
                    placeholder="Enter your encryption password"
                    testid="mobile-unlock-password"
                />
            </form>
            <button
                type="button"
                class="mob-btn mob-btn-link mob-kb-hide"
                data-testid="mobile-use-recovery-key"
                on:click=move |_| switch_to(UnlockMode::RecoveryKey)
            >
                {USE_RECOVERY_KEY}
            </button>
            <p class="mob-hint" data-testid="no-recovery-key-warning">{NO_RECOVERY_KEY_WARNING}</p>
            <button
                type="button"
                class="mob-btn mob-btn-link mob-kb-hide"
                data-testid="mobile-other-account"
                on:click=move |_| sign_out.run(())
            >
                {OTHER_ACCOUNT}
            </button>
        }
        .into_any(),
        UnlockMode::RecoveryKey => view! {
            <p class="mob-hint" data-testid="no-recovery-key-warning">{NO_RECOVERY_KEY_WARNING}</p>
            <form id=RECOVERY_FORM class="mob-form" on:submit=on_recovery>
                <SecretField
                    id="mobile-recovery-key"
                    label=RECOVERY_TITLE
                    value=recovery_key
                    autocomplete="off"
                    placeholder="CLRK-XXXX-XXXX-XXXX-..."
                    testid="mobile-recovery-key"
                />
            </form>
        }
        .into_any(),
        UnlockMode::ChangePassword => view! {
            <form id=NEW_PASSWORD_FORM class="mob-form" on:submit=on_new_password>
                <SecretField
                    id="mobile-new-password"
                    label=NEW_PASSWORD_LABEL
                    value=new_password
                    autocomplete="new-password"
                    placeholder="Enter new encryption password"
                />
                <SecretField
                    id="mobile-confirm-password"
                    label=CONFIRM_PASSWORD_LABEL
                    value=confirm_password
                    autocomplete="new-password"
                    placeholder="Confirm new encryption password"
                />
            </form>
        }
        .into_any(),
    };

    let actions = move || {
        let busy = move || loading.get();
        match mode.get() {
            UnlockMode::Password => {
                // With biometrics set up, the biometric button is the primary
                // action and the password submit drops to secondary.
                let bio = biometric_ready.get();
                let submit_class = if bio {
                    "mob-btn mob-btn-secondary"
                } else {
                    "mob-btn mob-btn-primary"
                };
                view! {
                    {bio.then(|| view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-primary"
                            data-testid="mobile-biometric-unlock"
                            disabled=move || biometric_busy.get() || busy()
                            on:click=on_biometric
                        >
                            {move || if biometric_busy.get() { UNLOCK_BIOMETRIC_BUSY } else { UNLOCK_BIOMETRIC }}
                        </button>
                    })}
                    <button
                        type="submit"
                        form=UNLOCK_FORM
                        class=submit_class
                        data-testid="mobile-unlock-submit"
                        disabled=move || busy() || biometric_busy.get()
                    >
                        {move || if busy() { UNLOCK_BUSY } else { UNLOCK_ACTION }}
                    </button>
                }
                .into_any()
            }
            UnlockMode::RecoveryKey => view! {
                <button
                    type="submit"
                    form=RECOVERY_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-recovery-submit"
                    disabled=busy
                >
                    {move || if busy() { RECOVERY_BUSY } else { RECOVERY_ACTION }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-link"
                    on:click=move |_| switch_to(UnlockMode::Password)
                >
                    {BACK_TO_PASSWORD}
                </button>
            }
            .into_any(),
            UnlockMode::ChangePassword => view! {
                <button
                    type="submit"
                    form=NEW_PASSWORD_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-new-password-submit"
                    disabled=busy
                >
                    {move || if busy() { NEW_PASSWORD_BUSY } else { NEW_PASSWORD_ACTION }}
                </button>
            }
            .into_any(),
        }
    };

    view! {
        <FlowScreen
            title=title
            lead=lead
            testid="mobile-unlock"
            on_back=on_back
            show_back=Signal::derive(move || mode.get() == UnlockMode::RecoveryKey)
        >
            {notice.map(|n| view! { <p class="mob-status" role="status">{n}</p> })}
            {body}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>{actions}</FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The privacy screen is on only while the recovery key is typed
    /// (forgot password > use recovery key), not on the password steps.
    #[test]
    fn privacy_screen_is_on_only_while_the_recovery_key_is_typed() {
        assert!(unlock_privacy_wanted(UnlockMode::RecoveryKey));
        assert!(!unlock_privacy_wanted(UnlockMode::Password));
        assert!(!unlock_privacy_wanted(UnlockMode::ChangePassword));
    }

    /// Each step has its own heading; the new-password step says that the
    /// recovery worked, so the user knows the key was accepted.
    #[test]
    fn each_step_has_its_heading() {
        assert_eq!(unlock_heading(UnlockMode::Password).0, UNLOCK_TITLE);
        assert_eq!(unlock_heading(UnlockMode::RecoveryKey).0, RECOVERY_TITLE);
        assert!(
            unlock_heading(UnlockMode::ChangePassword)
                .1
                .starts_with("Recovery successful")
        );
    }
}
