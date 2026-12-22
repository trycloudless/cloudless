//! Email verification (02) on the phone. The checks and the sign-in that
//! follows a correct code are the desktop ones
//! ([`verify_code_and_sign_in`], [`resend_code`]).

use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::email_verification::{resend_code, verify_code_and_sign_in};
use crate::mobile::copy::*;
use crate::mobile::flow::{FlowActions, FlowError, FlowField, FlowScreen};
use crate::state::*;

/// Id of the code form, which the action bar's submit button points at.
const VERIFY_FORM: &str = "mobile-verify-form";

/// Number of digits in a verification code.
pub const CODE_LEN: usize = 6;

/// The code with spaces and dashes removed, as pasted from an email. Returns
/// `None` until it is exactly [`CODE_LEN`] digits, so the screen never sends
/// a code the server is sure to reject.
pub fn normalized_code(input: &str) -> Option<String> {
    let code: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (code.len() == CODE_LEN && code.chars().all(|c| c.is_ascii_digit())).then_some(code)
}

/// Email verification screen (02).
#[component]
pub fn VerifyEmailScreen() -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let set_auth_mode = use_context::<AuthModeSignal>().map(|(_, set)| set);

    let code = RwSignal::new(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (notice, set_notice) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (resending, set_resending) = signal(false);
    let email = move || session.with(|s| s.user_email.clone());

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(clean) = code.with_untracked(|c| normalized_code(c)) else {
            return;
        };
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        let address = session.get_untracked().user_email.clone();
        spawn_local(async move {
            if let Some(message) = verify_code_and_sign_in(
                address,
                clean,
                session,
                set_session,
                set_phase,
                set_auth_mode,
            )
            .await
            {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    let on_resend = move |_| {
        set_resending.set(true);
        set_error.set(None);
        set_notice.set(None);
        let address = session.get_untracked().user_email.clone();
        spawn_local(async move {
            match resend_code(address).await {
                Ok(message) => {
                    let _ = set_notice.try_set(Some(message));
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                }
            }
            let _ = set_resending.try_set(false);
        });
    };

    // Back to sign-in drops the password kept for the sign-in after
    // verification, the same as the desktop's back link.
    let back = Callback::new(move |()| {
        set_session.update(|s| s.pending_password = String::new());
        if let Some(set_mode) = set_auth_mode {
            set_mode.set(AuthMode::Login);
        }
        set_phase.set(AppPhase::Auth);
    });

    view! {
        <FlowScreen
            title=VERIFY_TITLE
            lead=Signal::derive(move || format!("{VERIFY_LEAD} {}", email()))
            testid="mobile-verify-email"
            on_back=back
        >
            <form id=VERIFY_FORM class="mob-form" on:submit=on_submit>
                <FlowField
                    id="mobile-verify-code"
                    label=VERIFY_CODE_LABEL
                    value=code
                    inputmode="numeric"
                    autocomplete="one-time-code"
                    placeholder="123456"
                    maxlength=7
                />
            </form>
            {move || notice.get().map(|m| view! { <p class="mob-status" role="status">{m}</p> })}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                <button
                    type="submit"
                    form=VERIFY_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-verify-submit"
                    disabled=move || loading.get() || code.with(|c| normalized_code(c).is_none())
                >
                    {move || if loading.get() { VERIFY_BUSY } else { VERIFY_ACTION }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-verify-resend"
                    disabled=move || resending.get()
                    on:click=on_resend
                >
                    {move || if resending.get() { RESEND_BUSY } else { RESEND_ACTION }}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A code pasted as "123 456" or "123-456" is accepted as "123456".
    #[test]
    fn pasted_codes_are_cleaned() {
        assert_eq!(normalized_code("123456").as_deref(), Some("123456"));
        assert_eq!(normalized_code(" 123 456 ").as_deref(), Some("123456"));
        assert_eq!(normalized_code("123-456").as_deref(), Some("123456"));
    }

    /// Too short, too long or non-digit codes are not sent at all.
    #[test]
    fn wrong_codes_are_held_back() {
        assert_eq!(normalized_code("12345"), None);
        assert_eq!(normalized_code("1234567"), None);
        assert_eq!(normalized_code("12a456"), None);
        assert_eq!(normalized_code(""), None);
    }
}
