use crate::components::common::{FORM_READ_ERROR, submitted_form_data, tauri_invoke};
use crate::state::*;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shared_ui::forms::SignupFormView;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Serialize)]
struct SignupAndLoginRequest {
    pub name: String,
    pub email: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
struct SignupAndLoginResponse {
    pub user_id: Uuid,
    pub email_verified: bool,
}

/// Creates the account and signs in. A verified address goes on to the policy
/// step as a first-time setup; an unverified one goes to email verification and
/// keeps the password for the sign-in after the code is entered.
///
/// Returns the message to show when sign-up failed; `None` means the app has
/// navigated. Shared by the desktop form and the phone sign-up screen.
pub(crate) async fn submit_signup(
    name: String,
    email: String,
    password: String,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
) -> Option<String> {
    let req = SignupAndLoginRequest {
        name: name.clone(),
        email: email.clone(),
        password: password.clone(),
    };

    match tauri_invoke::<_, SignupAndLoginResponse>("signup_and_login", "request", req).await {
        Ok(resp) => {
            set_session.update(|s| {
                s.user_id = Some(resp.user_id);
                s.user_name = name;
                s.user_email = email;
                s.is_first_time_setup = resp.email_verified;
                s.pending_password = if resp.email_verified {
                    String::new()
                } else {
                    password
                };
            });
            set_phase.set(phase_after_signup(resp.email_verified));
            None
        }
        Err(e) => Some(e.user_message().to_string()),
    }
}

/// Where a successful sign-up goes: straight to the policies when the address
/// is already verified, otherwise to the verification code screen.
pub(crate) fn phase_after_signup(email_verified: bool) -> AppPhase {
    if email_verified {
        AppPhase::PolicyAcceptance
    } else {
        AppPhase::EmailVerification
    }
}

#[component]
pub fn SignupForm() -> impl IntoView {
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("SignupForm rendered without PhaseSignal context");
        return ().into_any();
    };
    let Some((_, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("SignupForm rendered without SessionSignal context");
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
        let name_val = form_data.get("name").as_string().unwrap_or_default();
        let email_val = form_data.get("email").as_string().unwrap_or_default();
        let password = form_data.get("password").as_string().unwrap_or_default();

        spawn_local(async move {
            if let Some(message) =
                submit_signup(name_val, email_val, password, set_session, set_phase).await
            {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    view! {
        <div on:submit=on_submit>
            <SignupFormView
                error=MaybeProp::derive(move || error.get())
                loading=Signal::derive(move || loading.get())
            />
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A verified address skips the code screen; an unverified one must see it
    /// before anything else, so no setup step runs on an unverified account.
    #[test]
    fn signup_goes_to_verification_only_when_unverified() {
        assert_eq!(phase_after_signup(true), AppPhase::PolicyAcceptance);
        assert_eq!(phase_after_signup(false), AppPhase::EmailVerification);
    }
}
