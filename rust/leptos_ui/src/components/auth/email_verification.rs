use crate::components::common::tauri_invoke;
use crate::state::*;
use api_types::auth::{LoginRequest, LoginResponse};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shared_ui::display::{ErrorAlert, SuccessAlert, ToastTone};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Serialize)]
struct VerifyEmailRequest {
    pub email: String,
    pub code: String,
}

#[derive(Debug, Clone, Deserialize)]
struct VerifyEmailResponse {
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ResendVerificationRequest {
    pub email: String,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ResendVerificationResponse {
    pub message: String,
}

/// Notice shown on the Login screen when the code was accepted but the automatic
/// sign-in that follows failed.
pub const VERIFIED_PLEASE_SIGN_IN: &str = "Email verified — please sign in";

/// Where the verification screen goes once the code was accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterVerify<T> {
    /// The automatic sign-in worked: continue to policy acceptance and setup.
    Continue(T),
    /// The email is verified but signing in failed (network, server, or the
    /// password was lost on restart). Showing an error here would suggest the code
    /// was wrong and invite another attempt that can't succeed; instead send the
    /// user to Login with this notice.
    SignIn { notice: &'static str },
}

/// Decides the next step after a successful verification from the result of the
/// follow-up login (UX-AUTH-01). Pure so the rule is unit-tested.
pub fn after_verify<T, E>(login: Result<T, E>) -> AfterVerify<T> {
    match login {
        Ok(resp) => AfterVerify::Continue(resp),
        Err(_) => AfterVerify::SignIn {
            notice: VERIFIED_PLEASE_SIGN_IN,
        },
    }
}

/// Email verification screen shown after signup.
///
/// Displays a 6-digit code input field and a resend button. On successful
/// verification, transitions to the Setup phase.
#[component]
pub fn EmailVerification() -> impl IntoView {
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("EmailVerification: PhaseSignal context missing");
        return ().into_any();
    };
    let Some((session, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("EmailVerification: SessionSignal context missing");
        return ().into_any();
    };
    let set_auth_mode = use_context::<AuthModeSignal>().map(|(_, set)| set);

    let (error, set_error) = signal(Option::<String>::None);
    let (success, set_success) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (resending, set_resending) = signal(false);

    // Only render when in EmailVerification phase
    let email = move || session.get().user_email.clone();

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        let Some(code) = ev
            .target()
            .map(|t| t.unchecked_into::<web_sys::HtmlFormElement>())
            .and_then(|form| web_sys::FormData::new_with_form(&form).ok())
            .and_then(|data| data.get("code").as_string())
            .map(|c| c.trim().to_string())
        else {
            set_error.set(Some(
                "Couldn't read the code. Please try again.".to_string(),
            ));
            set_loading.set(false);
            return;
        };

        let user_email = session.get_untracked().user_email.clone();

        spawn_local(async move {
            let req = VerifyEmailRequest {
                email: user_email.clone(),
                code,
            };

            match tauri_invoke::<_, VerifyEmailResponse>("verify_email", "request", req).await {
                Ok(resp) if resp.verified => {
                    let pending_password = session.get_untracked().pending_password.clone();
                    let login_req = LoginRequest {
                        email: user_email,
                        password: pending_password,
                    };
                    let login =
                        tauri_invoke::<_, LoginResponse>("login", "request", login_req).await;
                    if let Err(e) = &login {
                        leptos::logging::warn!("Login after email verification failed: {e:?}");
                    }
                    match after_verify(login) {
                        AfterVerify::Continue(login_resp) => {
                            set_session.update(|s| {
                                s.user_id = Some(login_resp.user_id);
                                s.user_name = login_resp.name.clone();
                                s.is_first_time_setup = true;
                                s.pending_password = String::new();
                            });
                            set_phase.set(AppPhase::PolicyAcceptance);
                        }
                        AfterVerify::SignIn { notice } => {
                            set_session.update(|s| s.pending_password = String::new());
                            if let Some(set_mode) = set_auth_mode {
                                set_mode.set(AuthMode::Login);
                            }
                            set_phase.set(AppPhase::Auth);
                            show_toast(ToastTone::Success, notice);
                        }
                    }
                }
                Ok(_) => {
                    let _ = set_error.try_set(Some("Verification failed. Try again.".to_string()));
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let on_resend = move |_| {
        set_resending.set(true);
        set_error.set(None);
        set_success.set(None);

        let user_email = session.get_untracked().user_email.clone();

        spawn_local(async move {
            let req = ResendVerificationRequest { email: user_email };

            match tauri_invoke::<_, ResendVerificationResponse>(
                "resend_verification",
                "request",
                req,
            )
            .await
            {
                Ok(resp) => {
                    let _ = set_success.try_set(Some(resp.message));
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_resending.try_set(false);
        });
    };

    view! {
        <div class="min-h-screen flex items-center justify-center p-6 bg-bg">
            <div class="w-full max-w-md glass bg-surface border border-border rounded-2xl p-8">
                <div class="text-center mb-6">
                    <div class="w-16 h-16 bg-primary-tint rounded-2xl flex items-center justify-center mx-auto mb-4">
                        <svg class="w-8 h-8 text-primary-light" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M3 8l7.89 5.26a2 2 0 002.22 0L21 8M5 19h14a2 2 0 002-2V7a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z" />
                        </svg>
                    </div>
                    <h2 class="text-3xl font-display font-bold gradient-text mb-2">"Verify Your Email"</h2>
                    <p class="text-text-secondary text-sm">
                        "We sent a 6-digit code to "
                        <span class="text-text-primary font-medium">{email}</span>
                    </p>
                </div>

                {move || error.get().map(|e| view! {
                    <ErrorAlert message=e class="mb-4" />
                })}

                {move || success.get().map(|msg| view! {
                    <SuccessAlert message=msg class="mb-4" />
                })}

                <form on:submit=on_submit class="space-y-5">
                    <div>
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="verification-code">
                            "Verification Code"
                        </label>
                        <input
                            type="text"
                            id="verification-code"
                            name="code"
                            maxlength="6"
                            pattern="[0-9]{6}"
                            inputmode="numeric"
                            autocomplete="one-time-code"
                            placeholder="000000"
                            class="w-full bg-input border border-border rounded-xl px-4 py-4 text-text-primary text-center text-2xl font-mono tracking-[0.5em] focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                            required
                        />
                    </div>

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold shadow-lg shadow-primary-tint hover:shadow-xl hover:-translate-y-0.5 active:translate-y-0 transition-all"
                        disabled=move || loading.get()
                    >
                        {move || if loading.get() { "Verifying..." } else { "Verify Email" }}
                    </button>
                </form>

                <div class="mt-6 text-center">
                    <p class="text-text-secondary text-sm mb-2">"Didn't receive the code?"</p>
                    <button
                        type="button"
                        class="text-primary-light hover:text-text-primary text-sm font-medium transition-colors"
                        disabled=move || resending.get()
                        on:click=on_resend
                    >
                        {move || if resending.get() { "Sending..." } else { "Resend Code" }}
                    </button>
                </div>

                <div class="mt-4 text-center">
                    <button
                        type="button"
                        class="text-text-secondary hover:text-text-primary text-xs transition-colors"
                        on:click=move |_| set_phase.set(AppPhase::Auth)
                    >
                        "Back to Sign In"
                    </button>
                </div>
            </div>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Login after verification worked: carry on into setup with its response.
    #[test]
    fn verified_and_signed_in_continues() {
        assert_eq!(after_verify::<u32, String>(Ok(7)), AfterVerify::Continue(7));
    }

    /// Login after verification failed: the code was right, so no error on the
    /// verification screen; go to Login with "Email verified — please sign in".
    #[test]
    fn verified_but_sign_in_failed_goes_to_login_with_notice() {
        assert_eq!(
            after_verify::<u32, String>(Err("offline".into())),
            AfterVerify::SignIn {
                notice: VERIFIED_PLEASE_SIGN_IN
            }
        );
    }
}
