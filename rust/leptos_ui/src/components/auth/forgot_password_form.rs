use crate::state::*;
use api_types::password_reset::PasswordResetRequest;
use leptos::prelude::*;
use shared_ui::forms::ForgotPasswordFormView;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

const API_BASE_URL: &str = match option_env!("API_BASE_URL") {
    Some(url) => url,
    None => "http://localhost:9000",
};

/// Text of a browser/JS failure for the log line in `ForgotPasswordForm`. Never
/// shown to the user: `reset_request_feedback` maps every error to fixed text.
fn js_detail(value: &wasm_bindgen::JsValue) -> String {
    value.as_string().unwrap_or_else(|| format!("{value:?}"))
}

/// POSTs the reset request; the `Err` text is for logs only.
async fn request_password_reset(email: &str) -> Result<(), String> {
    let url = format!("{}/password-reset/request", API_BASE_URL);

    let req = PasswordResetRequest {
        email: email.to_string(),
    };
    let body = serde_wasm_bindgen::to_value(&req).map_err(|e| e.to_string())?;
    let body = js_sys::JSON::stringify(&body)
        .map_err(|v| js_detail(&v))?
        .as_string()
        .ok_or("Failed to stringify JSON")?;

    let opts = web_sys::RequestInit::new();
    opts.set_method("POST");
    opts.set_body(&wasm_bindgen::JsValue::from_str(&body));

    let headers = web_sys::Headers::new().map_err(|v| js_detail(&v))?;
    headers
        .set("Content-Type", "application/json")
        .map_err(|v| js_detail(&v))?;
    opts.set_headers(&headers);

    let request =
        web_sys::Request::new_with_str_and_init(&url, &opts).map_err(|v| js_detail(&v))?;

    let window = web_sys::window().ok_or("No window")?;
    let resp_value = wasm_bindgen_futures::JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|v| js_detail(&v))?;

    let resp: web_sys::Response = resp_value.unchecked_into();
    if !resp.ok() {
        return Err("Request failed".to_string());
    }

    Ok(())
}

/// Message after a reset request the server accepted. The server answers the same
/// way whether or not the email has an account, so this reveals nothing.
const RESET_SENT_MESSAGE: &str =
    "If that email exists, a reset link has been sent. Check your inbox.";

/// Message when the request never reached the server or the server failed.
const RESET_FAILED_MESSAGE: &str =
    "Couldn't send the reset request. Check your connection and try again.";

/// Success or error text for a reset request (UX-FAIL-01). The server returns 200
/// for every email (`password_reset::application::request_reset`), so an `Err`
/// here is always a network or server failure and is safe to show: it can't be
/// used to probe which emails have accounts.
fn reset_request_feedback(result: &Result<(), String>) -> Result<&'static str, &'static str> {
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
            let result = request_password_reset(&email).await;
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
        assert_eq!(reset_request_feedback(&Ok(())), Ok(RESET_SENT_MESSAGE));
    }

    /// Network or server failure: say so instead of pretending a link was sent
    /// (the old code showed success either way, so users waited for nothing).
    #[test]
    fn failed_request_shows_error() {
        assert_eq!(
            reset_request_feedback(&Err("offline".into())),
            Err(RESET_FAILED_MESSAGE)
        );
    }
}
