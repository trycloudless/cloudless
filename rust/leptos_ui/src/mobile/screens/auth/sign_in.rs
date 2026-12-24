//! Sign-in (01), its sign-up variant and forgot password (03) on the phone.
//!
//! The rules (what a failed sign-in says, where a new account goes, what the
//! reset request may reveal) are the desktop ones, called through the shared
//! functions in `components::auth`; only the layout is the phone's.

use leptos::prelude::*;
use shared_ui::forms::RESET_SCOPE_NOTE;
use wasm_bindgen_futures::spawn_local;

use crate::components::auth::forgot_password_form::{
    request_password_reset, reset_request_feedback,
};
use crate::components::auth::login_form::submit_login;
use crate::components::auth::signup_form::submit_signup;
use crate::mobile::copy::*;
use crate::mobile::flow::{
    FlowActions, FlowError, FlowField, FlowScreen, SecretField, clear_secrets_when_hidden,
};
use crate::state::*;

/// Id of the sign-in form, which the action bar's submit button points at.
const SIGN_IN_FORM: &str = "mobile-sign-in-form";
/// Id of the sign-up form.
const SIGN_UP_FORM: &str = "mobile-sign-up-form";
/// Id of the reset form.
const FORGOT_FORM: &str = "mobile-forgot-form";

/// Shortest password the sign-up form lets through, as the desktop hint says.
/// The server checks again.
pub const MIN_ACCOUNT_PASSWORD_LEN: usize = 8;

/// Whether the sign-up fields are filled well enough to send: a name, an
/// address with an `@`, and a password of at least
/// [`MIN_ACCOUNT_PASSWORD_LEN`] characters. The server has the final say.
pub fn sign_up_ready(name: &str, email: &str, password: &str) -> bool {
    !name.trim().is_empty()
        && email.trim().contains('@')
        && password.chars().count() >= MIN_ACCOUNT_PASSWORD_LEN
}

/// Sign-in screen (01).
#[component]
pub fn SignInScreen() -> impl IntoView {
    let (_, set_auth_mode) = use_context::<AuthModeSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (session, set_session) = use_context::<SessionSignal>().unwrap();

    // Prefill the address after verification or sign-out sent the user here.
    let email = RwSignal::new(session.get_untracked().user_email.clone());
    let password = RwSignal::new(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    clear_secrets_when_hidden(vec![password]);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        let (email, pw) = (email.get_untracked(), password.get_untracked());
        spawn_local(async move {
            if let Some(message) =
                submit_login(email, pw, set_session, set_phase, set_auth_mode).await
            {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    view! {
        <FlowScreen title=SIGN_IN_TITLE lead=SIGN_IN_LEAD testid="mobile-sign-in">
            <form id=SIGN_IN_FORM class="mob-form" on:submit=on_submit>
                <FlowField
                    id="mobile-login-email"
                    label="Email"
                    value=email
                    input_type="email"
                    inputmode="email"
                    autocomplete="email"
                    placeholder="john@example.com"
                />
                <SecretField
                    id="mobile-login-password"
                    label="Password"
                    value=password
                    testid="mobile-login-password"
                />
            </form>
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <button
                type="button"
                class="mob-btn mob-btn-link mob-kb-hide"
                data-testid="mobile-forgot-link"
                on:click=move |_| set_auth_mode.set(AuthMode::ForgotPassword)
            >
                {FORGOT_LINK}
            </button>
            <FlowActions slot>
                <button
                    type="submit"
                    form=SIGN_IN_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-login-submit"
                    disabled=move || loading.get()
                >
                    {move || if loading.get() { SIGN_IN_BUSY } else { SIGN_IN_ACTION }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-link"
                    data-testid="mobile-to-sign-up"
                    on:click=move |_| set_auth_mode.set(AuthMode::Signup)
                >
                    {TO_SIGN_UP}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

/// Sign-up variant of the sign-in screen (01).
#[component]
pub fn SignUpScreen() -> impl IntoView {
    let (_, set_auth_mode) = use_context::<AuthModeSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (_, set_session) = use_context::<SessionSignal>().unwrap();

    let name = RwSignal::new(String::new());
    let email = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    clear_secrets_when_hidden(vec![password]);

    let ready = move || name.with(|n| email.with(|e| password.with(|p| sign_up_ready(n, e, p))));

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() || !ready() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        let (n, e, p) = (
            name.get_untracked().trim().to_string(),
            email.get_untracked().trim().to_string(),
            password.get_untracked(),
        );
        spawn_local(async move {
            if let Some(message) = submit_signup(n, e, p, set_session, set_phase).await {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    view! {
        <FlowScreen
            title=SIGN_UP_TITLE
            lead=SIGN_UP_LEAD
            testid="mobile-sign-up"
            on_back=Callback::new(move |()| set_auth_mode.set(AuthMode::Login))
        >
            <form id=SIGN_UP_FORM class="mob-form" on:submit=on_submit>
                <FlowField
                    id="mobile-signup-name"
                    label="Name"
                    value=name
                    autocomplete="name"
                    placeholder="John Doe"
                />
                <FlowField
                    id="mobile-signup-email"
                    label="Email"
                    value=email
                    input_type="email"
                    inputmode="email"
                    autocomplete="email"
                    placeholder="john@example.com"
                />
                <SecretField
                    id="mobile-signup-password"
                    label="Password"
                    value=password
                    autocomplete="new-password"
                    hint=SIGN_UP_PASSWORD_HINT
                />
            </form>
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                <button
                    type="submit"
                    form=SIGN_UP_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-signup-submit"
                    disabled=move || loading.get() || !ready()
                >
                    {move || if loading.get() { SIGN_UP_BUSY } else { SIGN_UP_ACTION }}
                </button>
                <button
                    type="button"
                    class="mob-btn mob-btn-link"
                    on:click=move |_| set_auth_mode.set(AuthMode::Login)
                >
                    {TO_SIGN_IN}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

/// Forgot password (03): asks for a reset link for the account password. The
/// note under the field says plainly that this does not touch the encryption
/// password.
#[component]
pub fn ForgotPasswordScreen() -> impl IntoView {
    let (_, set_auth_mode) = use_context::<AuthModeSignal>().unwrap();
    let (session, _) = use_context::<SessionSignal>().unwrap();

    let email = RwSignal::new(session.get_untracked().user_email.clone());
    let (error, set_error) = signal(Option::<String>::None);
    let (sent, set_sent) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if loading.get_untracked() {
            return;
        }
        set_loading.set(true);
        set_error.set(None);
        set_sent.set(None);
        let address = email.get_untracked().trim().to_string();
        spawn_local(async move {
            let result = request_password_reset(address).await;
            if let Err(e) = &result {
                leptos::logging::warn!("Password reset request failed: {e}");
            }
            match reset_request_feedback(&result) {
                Ok(message) => {
                    let _ = set_sent.try_set(Some(message.to_string()));
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message.to_string()));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let back = Callback::new(move |()| set_auth_mode.set(AuthMode::Login));

    view! {
        <FlowScreen title=FORGOT_TITLE lead=FORGOT_LEAD testid="mobile-forgot" on_back=back>
            <form id=FORGOT_FORM class="mob-form" on:submit=on_submit>
                <FlowField
                    id="mobile-forgot-email"
                    label="Email"
                    value=email
                    input_type="email"
                    inputmode="email"
                    autocomplete="email"
                    placeholder="john@example.com"
                />
            </form>
            <p class="mob-hint">{RESET_SCOPE_NOTE}</p>
            {move || sent.get().map(|m| view! {
                <p class="mob-status" role="status" data-testid="mobile-forgot-sent">{m}</p>
            })}
            {move || error.get().map(|m| view! { <FlowError message=m /> })}
            <FlowActions slot>
                <button
                    type="submit"
                    form=FORGOT_FORM
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-forgot-submit"
                    disabled=move || loading.get()
                >
                    {move || if loading.get() { FORGOT_BUSY } else { FORGOT_ACTION }}
                </button>
                <button type="button" class="mob-btn mob-btn-link" on:click=move |_| back.run(())>
                    {BACK_TO_SIGN_IN}
                </button>
            </FlowActions>
        </FlowScreen>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sign-up stays disabled until every field is plausibly filled: a blank
    /// name, an address without "@" or a 7-character password all block it.
    #[test]
    fn sign_up_needs_all_three_fields() {
        assert!(sign_up_ready("Ann", "ann@example.com", "12345678"));
        assert!(!sign_up_ready("  ", "ann@example.com", "12345678"));
        assert!(!sign_up_ready("Ann", "ann.example.com", "12345678"));
        assert!(!sign_up_ready("Ann", "ann@example.com", "1234567"));
    }

    /// The length counts characters, not bytes, so 8 accented letters pass.
    #[test]
    fn password_length_counts_characters() {
        assert!(sign_up_ready("Ann", "a@b", "éééééééé"));
        assert!(!sign_up_ready("Ann", "a@b", "éééé"));
    }
}
