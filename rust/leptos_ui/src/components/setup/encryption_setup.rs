use crate::components::common::{TauriClientError, tauri_invoke};
use crate::state::*;
use api_types::encryption::{MIN_ENCRYPTION_PASSWORD_CHARS, validate_new_encryption_password};
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::display::ErrorAlert;
use shared_ui::forms::password_toggle_label;
use wasm_bindgen_futures::spawn_local;

/// Shared minimum (characters, not bytes) for a new encryption password.
const MIN_PASSWORD_LEN: usize = MIN_ENCRYPTION_PASSWORD_CHARS;

#[derive(Debug, Clone, Serialize)]
struct SetupEncryptionRequest {
    pub password: String,
}

/// Checks the two fields of a new encryption password before it is sent: they
/// must match and pass the shared length rule. `Err` is the message to show.
pub(crate) fn check_setup_password(password: &str, confirm: &str) -> Result<(), String> {
    if password != confirm {
        return Err(SETUP_PASSWORDS_DIFFER.to_string());
    }
    validate_new_encryption_password(password).map_err(|rule| rule.to_string())
}

/// Shown on submit when the two password fields differ.
pub(crate) const SETUP_PASSWORDS_DIFFER: &str = "Passwords do not match";

/// The advisory character-class rows under the password field, each with
/// whether `password` meets it. None of them is required (only the length is,
/// D4), so the UI shows an unmet one as a neutral dot.
pub(crate) fn recommended_checks(password: &str) -> [(&'static str, bool); 4] {
    [
        (
            "One upper-case letter",
            password.chars().any(|c| c.is_uppercase()),
        ),
        (
            "One lower-case letter",
            password.chars().any(|c| c.is_lowercase()),
        ),
        ("One number", password.chars().any(|c| c.is_ascii_digit())),
        (
            "One symbol",
            password
                .chars()
                .any(|c| !c.is_alphanumeric() && !c.is_whitespace()),
        ),
    ]
}

/// Creates the encryption key from `password` and moves on to the recovery key
/// step, which cannot be skipped. When the account already has a key, never
/// creates a second one: sends the user to unlock with the server's message.
///
/// Returns the message to show when setup failed and the form stays; `None`
/// means the app navigated. Shared by the desktop and phone setup screens.
pub(crate) async fn submit_encryption_setup(
    password: String,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
    set_auth_mode: Option<WriteSignal<AuthMode>>,
) -> Option<String> {
    let req = SetupEncryptionRequest { password };

    match tauri_invoke::<_, ()>("setup_encryption", "request", req).await {
        Ok(()) => {
            let _ = set_session.try_update(|s| {
                s.encryption_ready_banner = true;
            });
            // The recovery key step is next and cannot be skipped.
            let _ = set_phase.try_set(AppPhase::Setup(SetupStep::RecoveryKey));
            None
        }
        Err(e) if setup_conflict_routes_to_unlock(&e) => {
            // Encryption already exists for this account: never create a second
            // key. Send the user to unlock and show the message there.
            let message = e.user_message().to_string();
            let _ = set_session.try_update(|s| s.unlock_notice = Some(message));
            if let Some(set_auth_mode) = set_auth_mode {
                let _ = set_auth_mode.try_set(AuthMode::UnlockEncryption);
            }
            let _ = set_phase.try_set(AppPhase::Auth);
            None
        }
        Err(e) => Some(e.ui_message("Couldn't set up encryption")),
    }
}

#[component]
pub fn EncryptionSetup() -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (_, set_session) = use_context::<SessionSignal>().unwrap();
    let auth_mode = use_context::<AuthModeSignal>();

    let (password, set_password) = signal(String::new());
    let (confirm, set_confirm) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (show_password, set_show_password) = signal(false);
    let (show_confirm, set_show_confirm) = signal(false);
    let (show_recovery_info, set_show_recovery_info) = signal(false);

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();

        let pw = password.get_untracked();
        let cf = confirm.get_untracked();

        if let Err(message) = check_setup_password(&pw, &cf) {
            set_error.set(Some(message));
            return;
        }

        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            let set_auth_mode = auth_mode.map(|(_, set)| set);
            if let Some(message) =
                submit_encryption_setup(pw, set_session, set_phase, set_auth_mode).await
            {
                let _ = set_error.try_set(Some(message));
                let _ = set_loading.try_set(false);
            }
        });
    };

    // Real-time requirement checks
    let pw_long_enough = move || validate_new_encryption_password(&password.get()).is_ok();

    let pw_nonempty = move || !password.get().is_empty();
    let pw_mismatch = move || {
        let cf = confirm.get();
        let pw = password.get();
        !cf.is_empty() && cf != pw
    };
    let pw_match_ok = move || {
        let cf = confirm.get();
        let pw = password.get();
        !cf.is_empty() && cf == pw && validate_new_encryption_password(&pw).is_ok()
    };

    // A requirement row: grey dot → green check (met) or red X (field non-empty, unmet).
    let req_row = move |label: &'static str, met: bool, nonempty: bool| {
        if met {
            view! {
                <p class="text-xs flex items-center gap-1.5 text-success">
                    <svg class="w-3 h-3 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="3">
                        <polyline points="20 6 9 17 4 12"/>
                    </svg>
                    {label}
                </p>
            }.into_any()
        } else if nonempty {
            view! {
                <p class="text-xs flex items-center gap-1.5 text-error">
                    <svg class="w-3 h-3 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="3">
                        <line x1="18" y1="6" x2="6" y2="18"/><line x1="6" y1="6" x2="18" y2="18"/>
                    </svg>
                    {label}
                </p>
            }.into_any()
        } else {
            view! {
                <p class="text-xs flex items-center gap-1.5 text-text-secondary">
                    <svg class="w-3 h-3 flex-shrink-0" fill="currentColor" viewBox="0 0 24 24">
                        <circle cx="12" cy="12" r="3"/>
                    </svg>
                    {label}
                </p>
            }
            .into_any()
        }
    };

    view! {
        <form on:submit=on_submit>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-1">"Set Encryption Password"</h2>
            <p class="text-text-secondary mb-1 text-sm">"This password is never sent to CloudLess and cannot be recovered by support."</p>
            <p class="text-text-secondary mb-6 text-sm">"Your files are encrypted client-side before leaving this device."</p>

                    // "Learn how recovery works" toggle
                    <div class="mb-5">
                        <button
                            type="button"
                            class="text-xs text-accent hover:text-accent-light transition-colors"
                            on:click=move |_| set_show_recovery_info.set(!show_recovery_info.get_untracked())
                        >
                            {move || if show_recovery_info.get() { "▲ Hide recovery explanation" } else { "▼ Learn how recovery works" }}
                        </button>
                        {move || show_recovery_info.get().then(|| view! {
                            <div class="mt-2 bg-primary-tint border border-primary-glow rounded-xl p-3 text-xs text-text-secondary space-y-1.5">
                                <p class="font-medium text-text-primary">"How recovery works"</p>
                                <p>"Your account password signs you in to CloudLess."</p>
                                <p>"This encryption password unlocks your files on this device. CloudLess never receives it."</p>
                                <p>"After setup, save a recovery key in Settings > Security. It can unlock your backup if you forget this password."</p>
                            </div>
                        })}
                    </div>

                    // Password field + live requirements checklist
                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="setup-encryption-password">"Encryption Password"</label>
                        <div class="relative">
                            <input
                                type=move || if show_password.get() { "text" } else { "password" }
                                id="setup-encryption-password"
                                aria-label="Setup Encryption Password"
                                placeholder=format!("At least {MIN_PASSWORD_LEN} characters")
                                class="w-full bg-input border border-border rounded-xl px-4 py-3 pr-11 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                on:input=move |ev| set_password.set(event_target_value(&ev))
                                required
                            />
                            <button
                                type="button"
                                class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                                aria-label=move || password_toggle_label(show_password.get())
                                aria-pressed=move || show_password.get().to_string()
                                on:click=move |ev: leptos::ev::MouseEvent| {
                                    ev.prevent_default();
                                    set_show_password.update(|v| *v = !*v);
                                }
                            >
                                {move || if show_password.get() {
                                    view! { <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 01-4.24-4.24"/><line x1="1" y1="1" x2="23" y2="23"/></svg> }.into_any()
                                } else {
                                    view! { <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg> }.into_any()
                                }}
                            </button>
                        </div>

                        // Live requirements checklist
                        {move || pw_nonempty().then(|| {
                            let ne = pw_nonempty();
                            view! {
                                <div class="mt-2 space-y-1 pl-1">
                                    {req_row(MIN_LEN_LABEL, pw_long_enough(), ne)}
                                    // SETUP-02 / D4: only the length is enforced; the
                                    // character classes are advice, so label them so.
                                    <p class="text-xs font-medium text-text-secondary pt-1">{RECOMMENDED_LABEL}</p>
                                    // Unmet advice shows a neutral dot, never a red X.
                                    {recommended_checks(&password.get())
                                        .into_iter()
                                        .map(|(label, met)| req_row(label, met, false))
                                        .collect::<Vec<_>>()}
                                </div>
                            }
                        })}
                    </div>

                    // Confirm field
                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="setup-confirm-password">"Confirm Password"</label>
                        <div class="relative">
                            <input
                                type=move || if show_confirm.get() { "text" } else { "password" }
                                id="setup-confirm-password"
                                aria-label="Setup Confirm Password"
                                placeholder="Re-enter your password"
                                class="w-full bg-input border border-border rounded-xl px-4 py-3 pr-11 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                on:input=move |ev| set_confirm.set(event_target_value(&ev))
                                required
                            />
                            <button
                                type="button"
                                class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                                aria-label=move || password_toggle_label(show_confirm.get())
                                aria-pressed=move || show_confirm.get().to_string()
                                on:click=move |ev: leptos::ev::MouseEvent| {
                                    ev.prevent_default();
                                    set_show_confirm.update(|v| *v = !*v);
                                }
                            >
                                {move || if show_confirm.get() {
                                    view! { <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 01-4.24-4.24"/><line x1="1" y1="1" x2="23" y2="23"/></svg> }.into_any()
                                } else {
                                    view! { <svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/><circle cx="12" cy="12" r="3"/></svg> }.into_any()
                                }}
                            </button>
                        </div>
                        {move || pw_mismatch().then(|| view! {
                            <p class="text-xs text-error mt-1">"Passwords do not match."</p>
                        })}
                        {move || pw_match_ok().then(|| view! {
                            <p class="text-xs text-accent mt-1">"Passwords match"</p>
                        })}
                    </div>

                    {move || error.try_get().flatten().map(|e| view! {
                        <ErrorAlert message=e />
                    })}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Securing..." } else { "Continue" }}
                    </button>
        </form>
    }
}

/// Label for the length requirement row, kept in step with the shared minimum.
pub(crate) const MIN_LEN_LABEL: &str = "At least 12 characters";

/// Heading over the character-class rows: they make a password stronger but are
/// not required (only the length is, D4), so they must not read as rules.
pub(crate) const RECOMMENDED_LABEL: &str = "Recommended";

/// Whether a `setup_encryption` error means "already set up": the desktop app returns
/// Conflict when the account already has a password key, and the UI must then route
/// to unlock instead of offering to create another key.
pub(crate) fn setup_conflict_routes_to_unlock(err: &TauriClientError) -> bool {
    matches!(err, TauriClientError::Conflict { .. })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only Conflict sends the user to unlock; other failures stay on the form so the
    /// user can retry.
    #[test]
    fn only_conflict_routes_to_unlock() {
        assert!(setup_conflict_routes_to_unlock(
            &TauriClientError::Conflict {
                message: "Encryption is already set up for this account".into()
            }
        ));
        assert!(!setup_conflict_routes_to_unlock(
            &TauriClientError::Validation {
                message: "short".into()
            }
        ));
    }

    /// D4: a 12-character password with no upper-case, digit or symbol is accepted
    /// by the shared validator, which is why those rows are only "Recommended".
    #[test]
    fn character_classes_are_only_recommended() {
        assert!(validate_new_encryption_password("aaaaaaaaaaaa").is_ok());
        assert_eq!(RECOMMENDED_LABEL, "Recommended");
    }

    /// The checklist label must name the shared minimum, so changing the constant
    /// without the label fails here.
    #[test]
    fn min_len_label_matches_shared_rule() {
        assert_eq!(
            MIN_LEN_LABEL,
            format!("At least {MIN_ENCRYPTION_PASSWORD_CHARS} characters")
        );
    }

    /// Submit-time checks: mismatch first (with the desktop's exact wording),
    /// then the shared length rule; a long matching password passes.
    #[test]
    fn check_setup_password_order() {
        assert_eq!(
            check_setup_password("twelve-chars", "other"),
            Err(SETUP_PASSWORDS_DIFFER.to_string())
        );
        assert!(check_setup_password("short", "short").is_err());
        assert_eq!(check_setup_password("twelve-chars", "twelve-chars"), Ok(()));
    }

    /// Each advisory row tracks its own character class.
    #[test]
    fn recommended_checks_track_each_class() {
        let met = |pw: &str| recommended_checks(pw).map(|(_, m)| m);
        assert_eq!(met("abc"), [false, true, false, false]);
        assert_eq!(met("ABC1"), [true, false, true, false]);
        assert_eq!(
            met("a b"),
            [false, true, false, false],
            "a space is not a symbol"
        );
        assert_eq!(met("!"), [false, false, false, true]);
    }
}
