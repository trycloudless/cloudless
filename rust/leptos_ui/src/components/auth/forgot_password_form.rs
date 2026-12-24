use crate::components::common::{TauriClientError, tauri_invoke};
use crate::state::*;
use leptos::prelude::*;
use shared_ui::forms::ForgotPasswordFormView;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

/// Asks the app to request a reset link (MOB-DEV-1). The request goes
/// through the Rust API client and the app's base URL, so it works in the
/// phone apps too; the WebView `fetch` with a build-time URL did not. The
/// `Err` is for logs only.
pub(crate) async fn request_password_reset(email: String) -> Result<(), TauriClientError> {
    tauri_invoke::<_, ()>("request_password_reset", "email", email).await
}

/// Message after a reset request the server accepted. The server answers the same
/// way whether or not the email has an account, so this reveals nothing.
const RESET_SENT_MESSAGE: &str =
    "If that email exists, a reset link has been sent. Check your inbox.";

/// Message when the request never reached the server or the server failed.
const RESET_FAILED_MESSAGE: &str =
    "Couldn't send the reset request. Check your connection and try again.";

/// Success or error text for a reset request (UX-FAIL-01). The server returns 200
/// for every email (`password_reset::application::request_reset`) and the app
/// command returns `Ok(())` for every accepted request, so an `Err` here is
/// always a network or server failure and is safe to show: it can't be used to
/// probe which emails have accounts. The error's own text is never shown.
pub(crate) fn reset_request_feedback<E>(
    result: &Result<(), E>,
) -> Result<&'static str, &'static str> {
    match result {
        Ok(()) => Ok(RESET_SENT_MESSAGE),
        Err(_) => Err(RESET_FAILED_MESSAGE),
    }
}

#[component]
pub fn ForgotPasswordForm() -> impl IntoView {
    let Some((_, set_auth_mode)) = use_context::<AuthModeSignal>() else {
        leptos::logging::error!("ForgotPasswordForm rendered without AuthModeSignal context");
        return ().into_any();
    };

    let (error, set_error) = signal(Option::<String>::None);
    let (success, set_success) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);
        set_success.set(None);

        let Some(email) = ev
            .target()
            .map(|t| t.unchecked_into::<web_sys::HtmlFormElement>())
            .and_then(|form| web_sys::FormData::new_with_form(&form).ok())
            .and_then(|data| data.get("email").as_string())
        else {
            set_error.set(Some(
                "Couldn't read the email. Please try again.".to_string(),
            ));
            set_loading.set(false);
            return;
        };

        spawn_local(async move {
            let result = request_password_reset(email).await;
            if let Err(e) = &result {
                leptos::logging::warn!("Password reset request failed: {e}");
            }
            match reset_request_feedback(&result) {
                Ok(msg) => {
                    let _ = set_success.try_set(Some(msg.to_string()));
                }
                Err(msg) => {
                    let _ = set_error.try_set(Some(msg.to_string()));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let on_back = move |_| {
        set_auth_mode.set(AuthMode::Login);
    };

    view! {
        <div on:submit=on_submit>
            <ForgotPasswordFormView
                error=MaybeProp::derive(move || error.get())
                success=MaybeProp::derive(move || success.get())
                loading=Signal::derive(move || loading.get())
            >
                <div class="mt-6 text-center">
                    <button
                        type="button"
                        class="text-sm text-primary-light hover:underline"
                        on:click=on_back
                    >
                        "Back to login"
                    </button>
                </div>
            </ForgotPasswordFormView>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Accepted request: the neutral "if that email exists" message, never an error.
    #[test]
    fn accepted_request_shows_neutral_success() {
        assert_eq!(
            reset_request_feedback(&Ok::<(), TauriClientError>(())),
            Ok(RESET_SENT_MESSAGE)
        );
    }

    /// Network or server failure: say so instead of pretending a link was sent
    /// (the old code showed success either way, so users waited for nothing).
    /// Whatever the error says, only the fixed text is shown.
    #[test]
    fn failed_request_shows_error() {
        let errors = [
            TauriClientError::Network {
                message: "offline".into(),
            },
            TauriClientError::Internal {
                message: "500 from server".into(),
            },
        ];
        for e in errors {
            assert_eq!(reset_request_feedback(&Err(e)), Err(RESET_FAILED_MESSAGE));
        }
    }
}
