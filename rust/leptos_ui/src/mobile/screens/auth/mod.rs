//! Phone screens before the tabs: sign-in and sign-up (01), email
//! verification (02), forgot password (03), policies (04) and unlock (05, 06).
//!
//! `App` renders these in place of the desktop auth pages when the `mobile`
//! feature is on. Each one calls the same shared functions as its desktop
//! counterpart in `components::auth`; only the layout differs.

pub mod policy;
pub mod recovery_reminder;
pub mod sign_in;
pub mod unlock;
pub mod verify;

use leptos::prelude::*;

use crate::state::*;

pub use policy::PolicyScreen;
pub use recovery_reminder::RecoveryReminderScreen;
pub use verify::VerifyEmailScreen;

/// The phone version of `AuthPage`: one full screen per [`AuthMode`].
#[component]
pub fn MobileAuthPage() -> impl IntoView {
    let (auth_mode, _) = use_context::<AuthModeSignal>().unwrap();
    move || match auth_mode.get() {
        AuthMode::Login => view! { <sign_in::SignInScreen /> }.into_any(),
        AuthMode::Signup => view! { <sign_in::SignUpScreen /> }.into_any(),
        AuthMode::ForgotPassword => view! { <sign_in::ForgotPasswordScreen /> }.into_any(),
        AuthMode::UnlockEncryption => view! { <unlock::UnlockScreen /> }.into_any(),
    }
}
