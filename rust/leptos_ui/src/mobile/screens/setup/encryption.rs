//! Encryption password (09).
//!
//! The same rules and the same call as the desktop step: the two fields must
//! match and pass the shared length rule ([`check_setup_password`]), and
//! [`submit_encryption_setup`] creates the key and moves on to the recovery
//! key (or, when the account already has a key, sends the user to unlock
//! instead of making a second one). Both fields are cleared when the app goes
//! to the background.

use api_types::encryption::MIN_ENCRYPTION_PASSWORD_CHARS;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::{setup_step_text, sign_out_action};
use crate::components::setup::encryption_setup::{
    MIN_LEN_LABEL, RECOMMENDED_LABEL, check_setup_password, recommended_checks,
    submit_encryption_setup,
};
use crate::mobile::copy::*;
use crate::mobile::flow::{
    FlowActions, FlowError, FlowScreen, SecretField, clear_secrets_when_hidden,
};
use crate::state::*;

/// Id of the form, so the submit button in the action bar can submit it.
const FORM_ID: &str = "mobile-setup-encryption-form";

/// Whether `password` meets the required length (characters, not bytes).
pub fn meets_min_len(password: &str) -> bool {
    password.chars().count() >= MIN_ENCRYPTION_PASSWORD_CHARS
}

/// The line under the confirm field: nothing until something is typed, then
/// whether the two fields match.
pub fn match_hint(password: &str, confirm: &str) -> Option<&'static str> {
    if confirm.is_empty() {
        None
    } else if password == confirm {
        Some(ENCRYPTION_MATCH)
    } else {
        Some(ENCRYPTION_MISMATCH)
    }
}

/// Class of a check row: met or not yet met (never shown as an error; only
/// the length is required).
fn check_class(met: bool) -> &'static str {
    if met {
        "mob-check mob-check-met"
    } else {
        "mob-check"
    }
}

/// The encryption password screen.
#[component]
pub fn EncryptionScreen() -> impl IntoView {
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let set_auth_mode = use_context::<AuthModeSignal>().map(|(_, set)| set);

    let password = RwSignal::new(String::new());
    let confirm = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let loading = RwSignal::new(false);
    clear_secrets_when_hidden(vec![password, confirm]);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        let new_password = password.get_untracked();
        if let Err(message) = check_setup_password(&new_password, &confirm.get_untracked()) {
            error.set(Some(message));
            return;
        }
        error.set(None);
        loading.set(true);
        spawn_local(async move {
            let failed =
                submit_encryption_setup(new_password, set_session, set_phase, set_auth_mode).await;
            // `None` means the app moved on; otherwise stay and show why.
            let _ = error.try_set(failed);
            let _ = loading.try_set(false);
        });
    };

    view! {
        <FlowScreen
            title=ENCRYPTION_TITLE
            lead=ENCRYPTION_LEAD
            step=setup_step_text(SetupStep::EncryptionPassword)
            testid="mobile-setup-encryption"
            trailing=sign_out_action()
        >
            <p class="mob-hint">{ENCRYPTION_NOT_SENT}</p>
            <form id=FORM_ID class="mob-form" on:submit=on_submit>
                <SecretField
                    id="mobile-setup-password"
                    label=ENCRYPTION_PASSWORD_LABEL
                    value=password
                    autocomplete="new-password"
                    placeholder=MIN_LEN_LABEL
                    testid="mobile-setup-password"
                />
                <ul class="mob-checks" aria-label=RECOMMENDED_LABEL>
                    <li class=move || check_class(meets_min_len(&password.get()))>{MIN_LEN_LABEL}</li>
                    {move || recommended_checks(&password.get()).into_iter().map(|(label, met)| view! {
                        <li class=check_class(met)>{format!("{RECOMMENDED_LABEL}: {label}")}</li>
                    }).collect_view()}
                </ul>
                <SecretField
                    id="mobile-setup-confirm"
                    label=CONFIRM_PASSWORD_LABEL
                    value=confirm
                    autocomplete="new-password"
                    testid="mobile-setup-confirm"
                />
                {move || match_hint(&password.get(), &confirm.get()).map(|h| view! {
                    <p class="mob-hint" role="status">{h}</p>
                })}
            </form>
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                <button
                    type="submit"
                    form=FORM_ID
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-setup-encryption-submit"
                    disabled=move || loading.get()
                >
                    {move || if loading.get() { ENCRYPTION_BUSY } else { CONTINUE_LABEL }}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The length rule counts characters, so a password of multi-byte
    /// characters isn't accepted early.
    #[test]
    fn min_len_counts_characters() {
        let short = "é".repeat(MIN_ENCRYPTION_PASSWORD_CHARS - 1);
        assert!(!meets_min_len(&short));
        assert!(meets_min_len(&"é".repeat(MIN_ENCRYPTION_PASSWORD_CHARS)));
        // The label states the same number.
        assert!(MIN_LEN_LABEL.contains(&MIN_ENCRYPTION_PASSWORD_CHARS.to_string()));
    }

    /// Nothing is said about matching until the confirm field has text.
    #[test]
    fn match_hint_waits_for_the_confirm_field() {
        assert_eq!(match_hint("abc", ""), None);
        assert_eq!(match_hint("abc", "ab"), Some(ENCRYPTION_MISMATCH));
        assert_eq!(match_hint("abc", "abc"), Some(ENCRYPTION_MATCH));
    }

    /// A met row gets the "met" style; an unmet one stays neutral.
    #[test]
    fn check_rows_are_neutral_until_met() {
        assert_eq!(check_class(false), "mob-check");
        assert!(check_class(true).contains("mob-check-met"));
    }
}
