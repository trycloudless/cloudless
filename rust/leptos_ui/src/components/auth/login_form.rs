use crate::components::common::{
    FORM_READ_ERROR, TauriClientError, submitted_form_data, tauri_invoke,
};
use crate::state::*;
use api_types::auth::{LoginRequest, LoginResponse};
use leptos::prelude::*;
use shared_ui::forms::LoginFormView;
use wasm_bindgen_futures::spawn_local;

/// Signs in with `email` and `password` and moves the app to the next step:
/// encryption setup for a new account, the unlock form otherwise, or email
/// verification when the server says the address isn't verified yet (the
/// password is kept for the sign-in that follows verification).
///
/// Returns the message to show when sign-in failed and the form should stay
/// put; `None` means the app has navigated away. Shared by the desktop form and
/// the phone sign-in screen so both follow the same rules.
pub(crate) async fn submit_login(
    email: String,
    password: String,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
    set_auth_mode: WriteSignal<AuthMode>,
) -> Option<String> {
    let password_clone = password.clone();
    let req = LoginRequest {
        email: email.clone(),
        password,
    };

    match tauri_invoke::<_, LoginResponse>("login", "request", req).await {
        Ok(resp) => {
            let needs_setup = resp.encryption_setup_required;
            set_session.update(|s| {
                s.user_id = Some(resp.user_id);
                s.user_name = resp.name.clone();
                s.user_email = resp.email.clone();
            });
            if needs_setup {
                set_phase.set(AppPhase::Setup(SetupStep::EncryptionPassword));
            } else {
                set_auth_mode.set(AuthMode::UnlockEncryption);
            }
            None
        }
        Err(TauriClientError::Validation { .. }) => {
            set_session.update(|s| {
                s.user_email = email.clone();
                s.pending_password = password_clone;
            });
            set_phase.set(AppPhase::EmailVerification);
            None
        }
        Err(e) => Some(login_error_message(&e)),
    }
}

/// The message a failed sign-in shows. Wrong credentials get one neutral line
/// that doesn't say which of the two was wrong; anything else uses the error's
/// own user-facing text.
pub(crate) fn login_error_message(error: &TauriClientError) -> String {
    match error {
        TauriClientError::Unauthorized { .. } => INVALID_CREDENTIALS_MESSAGE.to_string(),
        other => other.user_message().to_string(),
    }
}

/// Shown when the server rejects the email/password pair.
pub(crate) const INVALID_CREDENTIALS_MESSAGE: &str = "Invalid email or password.";

#[component]
pub fn LoginForm() -> impl IntoView {
    let Some((_, set_auth_mode)) = use_context::<AuthModeSignal>() else {
        leptos::logging::error!("LoginForm rendered without AuthModeSignal context");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("LoginForm rendered without PhaseSignal context");
        return ().into_any();
    };
    let Some((_, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("LoginForm rendered without SessionSignal context");
        return ().into_any();
    };

    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        let Some(form_data) = submitted_form_data(&ev) else {
            set_error.set(Some(FORM_READ_ERROR.to_string()));
            set_loading.set(false);
            return;
        };
        let email = form_data.get("email").as_string().unwrap_or_default();
        let password = form_data.get("password").as_string().unwrap_or_default();

        spawn_local(async move {
            if let Some(message) =
                submit_login(email, password, set_session, set_phase, set_auth_mode).await
            {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    let on_forgot = move |_| {
        set_auth_mode.set(AuthMode::ForgotPassword);
    };

    view! {
        <div on:submit=on_submit>
            <LoginFormView
                error=MaybeProp::derive(move || error.get())
                loading=Signal::derive(move || loading.get())
            >
                <div class="mb-5 text-right">
                    <button
                        type="button"
                        class="text-sm text-primary-light hover:underline"
                        on:click=on_forgot
                    >
                        "Forgot your password?"
                    </button>
                </div>
            </LoginFormView>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 401 from login must not reveal whether the email or the password was
    /// wrong; it maps to the one fixed sentence.
    #[test]
    fn unauthorized_shows_the_neutral_credentials_message() {
        let err = TauriClientError::Unauthorized {
            message: "bad password".to_string(),
        };
        assert_eq!(login_error_message(&err), INVALID_CREDENTIALS_MESSAGE);
    }

    /// Other failures (here a network error) show the error's own user text,
    /// not the credentials sentence, so the user isn't told to retype a
    /// correct password when the server is unreachable.
    #[test]
    fn other_errors_use_their_own_user_message() {
        let err = TauriClientError::Network {
            message: "offline".to_string(),
        };
        assert_eq!(login_error_message(&err), err.user_message());
        assert_ne!(login_error_message(&err), INVALID_CREDENTIALS_MESSAGE);
    }
}
