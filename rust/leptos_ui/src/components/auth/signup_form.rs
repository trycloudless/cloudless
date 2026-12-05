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

        let name_clone = name_val.clone();
        let email_clone = email_val.clone();

        spawn_local(async move {
            let password_clone = password.clone();
            let req = SignupAndLoginRequest {
                name: name_val,
                email: email_val,
                password,
            };

            match tauri_invoke::<_, SignupAndLoginResponse>("signup_and_login", "request", req)
                .await
            {
                Ok(resp) => {
                    set_session.update(|s| {
                        s.user_id = Some(resp.user_id);
                        s.user_name = name_clone;
                        s.user_email = email_clone;
                        s.is_first_time_setup = resp.email_verified;
                        s.pending_password = if resp.email_verified {
                            String::new()
                        } else {
                            password_clone
                        };
                    });
                    if resp.email_verified {
                        set_phase.set(AppPhase::PolicyAcceptance);
                    } else {
                        set_phase.set(AppPhase::EmailVerification);
                    }
                    return;
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_loading.try_set(false);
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
