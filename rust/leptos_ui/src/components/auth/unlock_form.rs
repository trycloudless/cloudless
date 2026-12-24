use crate::components::common::{
    TauriClientError, is_mobile_platform, tauri_invoke, tauri_invoke_no_args,
    tauri_invoke_with_args,
};
use crate::state::*;
use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::encryption::validate_new_encryption_password;
use api_types::local_device::{DeviceStep, GetOrCreateLocalDeviceResponse};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shared_ui::display::ErrorAlert;
use shared_ui::forms::password_toggle_label;
use wasm_bindgen_futures::spawn_local;

/// Mirrors the Tauri BiometricStatusResponse for deserialization.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct BiometricStatusResponse {
    pub is_available: bool,
}

#[derive(Debug, Clone, Serialize)]
struct UnlockEncryptionRequest {
    pub password: String,
}

#[derive(Debug, Clone, Serialize)]
struct UnlockWithRecoveryKeyRequest {
    pub recovery_key: String,
}

#[derive(Debug, Clone, Serialize)]
struct ChangePasswordAfterRecoveryRequest {
    pub new_password: String,
}

/// D12 wording shown next to the recovery-key path: neither CloudLess nor a
/// password reset can recover files without the encryption password or the
/// recovery key, so users must not be led to believe otherwise.
pub(crate) const NO_RECOVERY_KEY_WARNING: &str = "Without your encryption password or recovery key, your backed-up files can't be decrypted \u{2014} not even by CloudLess.";

/// Which part of the unlock screen is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnlockMode {
    Password,
    RecoveryKey,
    ChangePassword,
}

/// Records on the session that encryption is already set up, right after a
/// successful unlock (password, biometrics or recovery key).
///
/// `is_first_time_setup` is set at signup and was never cleared, so after
/// Lock → Unlock in the same app session the policy gate (which every unlock now
/// passes through, UX-AUTH-02) sent the user back to the setup wizard. Being able
/// to unlock proves a stored encryption key exists, so the account is not new.
fn mark_existing_encryption(session: &mut SessionInfo) {
    session.is_first_time_setup = false;
}

#[derive(Serialize)]
struct TrayConfigItemDto {
    id: uuid::Uuid,
    name: String,
}

#[derive(Serialize)]
struct SetTrayConfigsArgs {
    configs: Vec<TrayConfigItemDto>,
}

/// Fetches backup configs for the given device and applies them to session state,
/// then always hands over to the policy gate (which continues by itself when nothing
/// is pending).
///
/// If the configs cannot be loaded, the unlock screen shows the error instead of
/// carrying on as if the device had no backups (which would offer setup again).
/// Submitting the form again retries.
pub(crate) async fn load_configs_and_navigate(
    physical_device_id: String,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
    set_error: WriteSignal<Option<String>>,
    set_loading: WriteSignal<bool>,
) {
    let configs = match tauri_invoke::<_, Vec<DecryptedBackupConfigWithRemoteStorage>>(
        "list_backup_configs",
        "physical_device_id",
        physical_device_id,
    )
    .await
    {
        Ok(configs) => configs,
        Err(e) => {
            let _ = set_error.try_set(Some(configs_load_error_message(&e)));
            let _ = set_loading.try_set(false);
            return;
        }
    };

    // Populate tray menu with config names (fire-and-forget; failure is non-critical).
    let tray_items: Vec<TrayConfigItemDto> = configs
        .iter()
        .map(|c| TrayConfigItemDto {
            id: c.config_id,
            name: c.display_name.clone(),
        })
        .collect();
    if let Err(e) = tauri_invoke_with_args::<_, ()>(
        "set_tray_configs",
        &SetTrayConfigsArgs {
            configs: tray_items,
        },
    )
    .await
    {
        // Only the tray menu lacks the folder names; the app itself is unaffected.
        leptos::logging::warn!("Couldn't update the tray menu: {e:?}");
    }

    if let Some(first) = configs.first() {
        set_session.update(|s| {
            s.config_id = Some(first.config_id);
            s.source_directory = Some(first.source_directory.clone());
            s.storage_type = Some(first.storage_type.to_string());
            s.storage_configured = true;
        });
    }

    // UX-AUTH-02: always pass through the policy gate. It used to be skipped
    // whenever loading the pending policies failed.
    set_phase.set(AppPhase::PolicyAcceptance);
}

/// Whether unlock may register this device on its own for `step`: only on the
/// desktop, and only when the account has no active computer (`RegisterNew`).
/// A phone never registers or adopts a device without the user's choice
/// (MOB-DEV-1), so there `RegisterNew` opens the Device screen too.
fn registers_silently(step: &DeviceStep, on_phone: bool) -> bool {
    !on_phone && matches!(step, DeviceStep::RegisterNew)
}

/// The device-step command and the error heading for this platform.
fn device_step_command(on_phone: bool) -> (&'static str, &'static str) {
    if on_phone {
        ("resolve_mobile_device", "Couldn't look up this device")
    } else {
        ("resolve_desktop_device", "Couldn't check this computer")
    }
}

/// Device part of the post-unlock flow (DEV-1, and MOB-DEV-1 for phones): asks
/// Tauri which device step this device needs and acts on it.
///
/// - `Proceed`: a known device (active, or `restore_only` is false) carries on as
///   before.
/// - `RegisterNew` on the desktop: the account has no active computer, so this one
///   is registered silently under its hostname, exactly like the old flow (the
///   first-run wizard and its e2e specs are unchanged).
/// - Anything else (new computer on an account that already has computers, a
///   replaced device, or any step but `Proceed` on a phone) opens the Device
///   screen with the step.
///
/// A failed lookup is shown on the unlock screen; pressing Unlock tries again.
async fn device_step_after_unlock(
    on_phone: bool,
    set_session: WriteSignal<SessionInfo>,
    set_phase: WriteSignal<AppPhase>,
    set_error: WriteSignal<Option<String>>,
    set_loading: WriteSignal<bool>,
) {
    let (command, error_heading) = device_step_command(on_phone);
    let step = match tauri_invoke_no_args::<DeviceStep>(command).await {
        Ok(step) => step,
        Err(e) => {
            let _ = set_error.try_set(Some(e.ui_message(error_heading)));
            let _ = set_loading.try_set(false);
            return;
        }
    };

    match step {
        DeviceStep::Proceed { device } => {
            set_session.update(|s| {
                s.use_device(
                    device.id,
                    device.physical_device_id.clone(),
                    device.display_name.clone(),
                    device.retired_at.is_some(),
                )
            });
            load_configs_and_navigate(
                device.physical_device_id,
                set_session,
                set_phase,
                set_error,
                set_loading,
            )
            .await;
        }
        step if registers_silently(&step, on_phone) => {
            let hostname = tauri_invoke_no_args::<String>("get_hostname")
                .await
                .unwrap_or_else(|_| "My Device".to_string());
            let dev = match tauri_invoke::<_, GetOrCreateLocalDeviceResponse>(
                "get_or_create_device",
                "display_name",
                hostname,
            )
            .await
            {
                Ok(dev) => dev,
                Err(e) => {
                    let _ = set_error.try_set(Some(e.ui_message("Couldn't register this device")));
                    let _ = set_loading.try_set(false);
                    return;
                }
            };
            set_session.update(|s| {
                s.use_device(
                    dev.id,
                    dev.physical_device_id.clone(),
                    dev.display_name.clone(),
                    dev.retired_at.is_some(),
                )
            });
            load_configs_and_navigate(
                dev.physical_device_id,
                set_session,
                set_phase,
                set_error,
                set_loading,
            )
            .await;
        }
        step => {
            set_session.update(|s| {
                s.returning_user = true;
                s.device_step = Some(step);
            });
            let _ = set_loading.try_set(false);
            set_phase.set(AppPhase::Setup(SetupStep::Device));
        }
    }
}

/// Message shown on the unlock screen when the device's backup configs fail to load.
fn configs_load_error_message(e: &TauriClientError) -> String {
    format!(
        "Unlocked, but couldn't load this device's backups. {} Press Unlock to try again.",
        e.user_message()
    )
}

/// The signals every unlock path updates. Bundled so the shared unlock
/// functions below take one argument instead of five; all are `Copy`.
#[derive(Clone, Copy)]
pub(crate) struct UnlockSignals {
    pub session: ReadSignal<SessionInfo>,
    pub set_session: WriteSignal<SessionInfo>,
    pub set_phase: WriteSignal<AppPhase>,
    pub set_error: WriteSignal<Option<String>>,
    pub set_loading: WriteSignal<bool>,
}

/// After the key is unlocked (password, biometrics or recovery key): marks the
/// account as set up, resolves this device and navigates. Errors land in
/// `set_error` with the unlock screen still showing.
pub(crate) async fn post_unlock_navigate(signals: UnlockSignals) {
    let UnlockSignals {
        session,
        set_session,
        set_phase,
        set_error,
        set_loading,
    } = signals;
    set_session.update(mark_existing_encryption);

    // Backup jobs left 'running' by an earlier app run are closed by the Tauri
    // device-resolution commands below, once this device is known; closing them
    // here, before that, used to fail every device's running backups (FIX-1).

    let platform = session.get_untracked().device_platform.clone();

    device_step_after_unlock(
        is_mobile_platform(&platform),
        set_session,
        set_phase,
        set_error,
        set_loading,
    )
    .await;
}

/// Whether the biometric button should show: the hardware is available AND
/// the user turned biometric unlock on. Any lookup error counts as "no", so
/// the password form is always the fallback.
pub(crate) async fn biometric_ready_now() -> bool {
    let available = tauri_invoke_no_args::<BiometricStatusResponse>("is_biometric_available")
        .await
        .map(|s| s.is_available)
        .unwrap_or(false);
    if !available {
        return false;
    }
    tauri_invoke_no_args::<bool>("is_biometric_enabled")
        .await
        .unwrap_or(false)
}

/// Unlocks with the encryption password, then continues as
/// [`post_unlock_navigate`]. An account with no encryption key yet goes to
/// encryption setup instead. Shared by the desktop and phone unlock screens.
pub(crate) async fn unlock_with_password(password: String, signals: UnlockSignals) {
    let req = UnlockEncryptionRequest { password };

    if let Err(e) = tauri_invoke::<_, ()>("unlock_encryption", "request", req).await {
        if matches!(e, TauriClientError::NotFound { .. }) {
            signals
                .set_phase
                .set(AppPhase::Setup(SetupStep::EncryptionPassword));
            return;
        }
        let _ = signals
            .set_error
            .try_set(Some(e.user_message().to_string()));
        let _ = signals.set_loading.try_set(false);
        return;
    }

    // The recovery key reminder (D2b) runs after the policy gate.
    post_unlock_navigate(signals).await;
}

/// Unlocks with the platform biometric prompt, then continues as
/// [`post_unlock_navigate`]. On failure the error is shown and biometric
/// enrolment is checked again: returns `Some(still_enabled)` so the caller can
/// hide the button when biometrics are no longer set up (the password form
/// remains). `None` means the unlock went through.
pub(crate) async fn unlock_with_biometrics(signals: UnlockSignals) -> Option<bool> {
    if let Err(e) = tauri_invoke_no_args::<()>("biometric_unlock").await {
        let _ = signals
            .set_error
            .try_set(Some(e.user_message().to_string()));
        let still_enabled = tauri_invoke_no_args::<bool>("is_biometric_enabled")
            .await
            .unwrap_or(false);
        return Some(still_enabled);
    }

    // The recovery key reminder (D2b) runs after the policy gate.
    post_unlock_navigate(signals).await;
    None
}

/// Unlocks with the recovery key. On success the caller asks for a new
/// encryption password next; `Err` carries the message to show.
pub(crate) async fn recover_with_key(recovery_key: String) -> Result<(), String> {
    let req = UnlockWithRecoveryKeyRequest { recovery_key };
    tauri_invoke::<_, ()>("unlock_with_recovery_key", "request", req)
        .await
        .map_err(|e| e.user_message().to_string())
}

/// Shown when the two new-password fields differ.
pub(crate) const PASSWORDS_DO_NOT_MATCH: &str = "Passwords do not match.";

/// Checks the new password typed after a recovery-key unlock: both fields must
/// match and it must pass the same rule as first-time setup, because it
/// replaces the old password.
pub(crate) fn check_new_password(new_password: &str, confirm: &str) -> Result<(), String> {
    if new_password != confirm {
        return Err(PASSWORDS_DO_NOT_MATCH.to_string());
    }
    validate_new_encryption_password(new_password).map_err(|rule| rule.to_string())
}

/// Sets the new encryption password after a recovery-key unlock, then
/// continues as [`post_unlock_navigate`]. Call [`check_new_password`] first.
pub(crate) async fn set_password_after_recovery(new_password: String, signals: UnlockSignals) {
    let req = ChangePasswordAfterRecoveryRequest { new_password };

    if let Err(e) = tauri_invoke::<_, ()>("change_password_after_recovery", "request", req).await {
        let _ = signals
            .set_error
            .try_set(Some(e.user_message().to_string()));
        let _ = signals.set_loading.try_set(false);
        return;
    }

    // The recovery key reminder (D2b) runs after the policy gate.
    post_unlock_navigate(signals).await;
}

#[component]
pub fn UnlockForm() -> impl IntoView {
    let Some((session, set_session)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("UnlockForm rendered without SessionSignal context");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("UnlockForm rendered without PhaseSignal context");
        return ().into_any();
    };

    let (mode, set_mode) = signal(UnlockMode::Password);
    let (password, set_password) = signal(String::new());
    let (recovery_key_input, set_recovery_key_input) = signal(String::new());
    let (new_password, set_new_password) = signal(String::new());
    let (confirm_password, set_confirm_password) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (show_password, set_show_password) = signal(false);
    // Biometric unlock: true when hardware is available AND user has enabled it
    let (biometric_ready, set_biometric_ready) = signal(false);
    let (biometric_loading, set_biometric_loading) = signal(false);
    let password_ref = NodeRef::<leptos::html::Input>::new();
    let signals = UnlockSignals {
        session,
        set_session,
        set_phase,
        set_error,
        set_loading,
    };

    // One-shot notice left by another screen (e.g. setup found encryption already
    // set up). Shown once, then cleared from the session.
    let notice = session.get_untracked().unlock_notice;
    if notice.is_some() {
        set_session.update(|s| s.unlock_notice = None);
    }

    // Check biometric availability + enabled state on mount
    spawn_local(async move {
        let _ = set_biometric_ready.try_set(biometric_ready_now().await);
    });

    Effect::new(move || {
        if let Some(el) = password_ref.get() {
            let _ = el.focus();
        }
    });

    // Password unlock handler
    let on_password_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        spawn_local(unlock_with_password(password.get_untracked(), signals));
    };

    // Biometric unlock handler
    let on_biometric_unlock = move |_: leptos::ev::MouseEvent| {
        set_biometric_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            if let Some(still_enabled) = unlock_with_biometrics(signals).await {
                let _ = set_biometric_ready.try_set(still_enabled);
            }
            let _ = set_biometric_loading.try_set(false);
        });
    };

    // Recovery key unlock handler
    let on_recovery_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_loading.set(true);
        set_error.set(None);

        spawn_local(async move {
            match recover_with_key(recovery_key_input.get_untracked()).await {
                Ok(()) => {
                    let _ = set_loading.try_set(false);
                    set_mode.set(UnlockMode::ChangePassword);
                }
                Err(message) => {
                    let _ = set_error.try_set(Some(message));
                    let _ = set_loading.try_set(false);
                }
            }
        });
    };

    // Change password after recovery handler
    let on_change_password_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();

        let new_pw = new_password.get_untracked();
        let confirm_pw = confirm_password.get_untracked();

        if let Err(message) = check_new_password(&new_pw, &confirm_pw) {
            set_error.set(Some(message));
            return;
        }

        set_loading.set(true);
        set_error.set(None);

        spawn_local(set_password_after_recovery(new_pw, signals));
    };

    let error_view = move || {
        error.try_get().flatten().map(|e| {
            view! {
                <ErrorAlert message=e />
            }
        })
    };

    let password_toggle_button = move || {
        view! {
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
        }
    };

    view! {
        {move || match mode.get() {
            UnlockMode::Password => view! {
                <form on:submit=on_password_submit>
                    <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">"Unlock Encryption"</h2>
                    <p class="text-text-secondary mb-6 md:mb-8">"Enter your encryption password to access your data"</p>

                    {notice.clone().map(|n| view! {
                        <div role="status" class="bg-primary-tint border border-primary-glow text-text-primary rounded-xl px-4 py-3 text-sm mb-5">{n}</div>
                    })}

                    // Biometric unlock button (shown only when available + enabled)
                    {move || biometric_ready.get().then(|| view! {
                        <div class="mb-5">
                            <button
                                type="button"
                                class="w-full flex items-center justify-center gap-3 py-3 rounded-xl font-semibold text-lg border-2 border-primary text-primary hover:bg-primary-tint active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                disabled=move || biometric_loading.get()
                                on:click=on_biometric_unlock
                            >
                                // Fingerprint icon
                                <svg class="w-6 h-6" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                    <path d="M2 12C2 6.5 6.5 2 12 2a10 10 0 018 4"/>
                                    <path d="M5 19.5C5.5 18 6 15 6 12c0-.7.12-1.37.34-2"/>
                                    <path d="M17.29 21.02c.12-.6.43-2.3.5-3.02"/>
                                    <path d="M12 10a2 2 0 00-2 2c0 1.02-.1 2.51-.26 4"/>
                                    <path d="M8.65 22c.21-.66.45-1.32.57-2"/>
                                    <path d="M14 13.12c0 2.38 0 6.38-1 8.88"/>
                                    <path d="M2 16h.01"/>
                                    <path d="M21.8 16c.2-2 .131-5.354 0-6"/>
                                    <path d="M9 6.8a6 6 0 019 5.2c0 .47 0 1.17-.02 2"/>
                                </svg>
                                {move || if biometric_loading.get() { "Authenticating..." } else { "Unlock with Biometrics" }}
                            </button>
                        </div>
                        // "or" divider between biometric and password
                        <div class="flex items-center gap-3 mb-5">
                            <div class="flex-1 border-t border-border"></div>
                            <span class="text-xs text-text-secondary uppercase tracking-wider">"or"</span>
                            <div class="flex-1 border-t border-border"></div>
                        </div>
                    })}

                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="unlock-password">"Encryption Password"</label>
                        <div class="relative">
                            <input
                                type=move || if show_password.get() { "text" } else { "password" }
                                id="unlock-password"
                                data-testid="unlock-password-input"
                                aria-label="Unlock Password"
                                placeholder="Enter your encryption password"
                                class="w-full bg-input border border-border rounded-xl px-4 py-3 pr-11 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                node_ref=password_ref
                                on:input=move |ev| set_password.set(event_target_value(&ev))
                                required
                            />
                            {password_toggle_button}
                        </div>
                    </div>

                    {error_view}

                    <button
                        type="submit"
                        data-testid="unlock-submit-button"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Unlocking..." } else { "Unlock" }}
                    </button>

                    <div class="mt-4 text-center">
                        <button
                            type="button"
                            class="text-sm text-primary hover:text-primary-hover transition-colors underline"
                            on:click=move |_| {
                                set_error.set(None);
                                set_mode.set(UnlockMode::RecoveryKey);
                            }
                        >
                            "Forgot password? Use Recovery Key"
                        </button>
                        <p class="mt-2 text-xs text-text-muted" data-testid="no-recovery-key-warning">{NO_RECOVERY_KEY_WARNING}</p>
                    </div>
                </form>
            }.into_any(),

            UnlockMode::RecoveryKey => view! {
                <form on:submit=on_recovery_submit>
                    <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">"Recovery Key"</h2>
                    <p class="text-text-secondary mb-2">"Enter your recovery key to unlock your encryption"</p>
                    <p class="text-xs text-text-muted mb-6 md:mb-8" data-testid="no-recovery-key-warning">{NO_RECOVERY_KEY_WARNING}</p>

                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="recovery-key">"Recovery Key"</label>
                        <textarea
                            id="recovery-key"
                            aria-label="Recovery Key"
                            placeholder="CLRK-XXXX-XXXX-XXXX-..."
                            rows="3"
                            class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary font-mono text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all resize-none"
                            on:input=move |ev| set_recovery_key_input.set(event_target_value(&ev))
                            required
                        />
                    </div>

                    {error_view}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Recovering..." } else { "Recover" }}
                    </button>

                    <div class="mt-4 text-center">
                        <button
                            type="button"
                            class="text-sm text-primary hover:text-primary-hover transition-colors underline"
                            on:click=move |_| {
                                set_error.set(None);
                                set_mode.set(UnlockMode::Password);
                            }
                        >
                            "Back to password unlock"
                        </button>
                    </div>
                </form>
            }.into_any(),

            UnlockMode::ChangePassword => view! {
                <form on:submit=on_change_password_submit>
                    <h2 class="text-3xl md:text-4xl font-display font-bold gradient-text mb-2">"Set New Password"</h2>
                    <p class="text-text-secondary mb-6 md:mb-8">"Recovery successful. Please set a new encryption password."</p>

                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="new-password">"New Password"</label>
                        <div class="relative">
                            <input
                                type=move || if show_password.get() { "text" } else { "password" }
                                id="new-password"
                                aria-label="New Password"
                                placeholder="Enter new encryption password"
                                class="w-full bg-input border border-border rounded-xl px-4 py-3 pr-11 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                on:input=move |ev| set_new_password.set(event_target_value(&ev))
                                required
                            />
                            {password_toggle_button}
                        </div>
                    </div>

                    <div class="mb-5">
                        <label class="block text-sm font-medium text-text-secondary mb-2" for="confirm-password">"Confirm Password"</label>
                        <input
                            type=move || if show_password.get() { "text" } else { "password" }
                            id="confirm-password"
                            aria-label="Confirm Password"
                            placeholder="Confirm new encryption password"
                            class="w-full bg-input border border-border rounded-xl px-4 py-3 text-text-primary focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                            on:input=move |ev| set_confirm_password.set(event_target_value(&ev))
                            required
                        />
                    </div>

                    {error_view}

                    <button
                        type="submit"
                        class="w-full btn-gradient text-white py-3 rounded-xl font-semibold text-lg shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow hover:-translate-y-0.5 active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                        disabled=move || loading.try_get().unwrap_or(false)
                    >
                        {move || if loading.try_get().unwrap_or(false) { "Setting password..." } else { "Set Password & Continue" }}
                    </button>
                </form>
            }.into_any(),

        }}
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    /// The D12 warning must keep its exact promise: no recovery without the
    /// password or recovery key, "not even by CloudLess".
    #[test]
    fn no_recovery_key_warning_wording() {
        assert_eq!(
            super::NO_RECOVERY_KEY_WARNING,
            "Without your encryption password or recovery key, your backed-up files can't be decrypted \u{2014} not even by CloudLess."
        );
    }

    use super::*;

    /// MOB-DEV-1: only the desktop registers on its own, and only for
    /// `RegisterNew`. On a phone every step but `Proceed` (handled before this
    /// check) goes to the Device screen, so nothing is registered or adopted
    /// without the user's choice.
    #[test]
    fn only_the_desktop_registers_silently() {
        assert!(registers_silently(&DeviceStep::RegisterNew, false));
        assert!(!registers_silently(&DeviceStep::RegisterNew, true));
        let choose = DeviceStep::ChooseNewOrReplace {
            replaceable: vec![],
        };
        let must = DeviceStep::MustReplace {
            replaceable: vec![],
        };
        for on_phone in [false, true] {
            assert!(!registers_silently(&choose, on_phone));
            assert!(!registers_silently(&must, on_phone));
        }
    }

    /// Each platform asks its own command; the desktop wording is unchanged and a
    /// phone's error doesn't talk about a computer.
    #[test]
    fn device_step_command_per_platform() {
        assert_eq!(
            device_step_command(false),
            ("resolve_desktop_device", "Couldn't check this computer")
        );
        assert_eq!(
            device_step_command(true),
            ("resolve_mobile_device", "Couldn't look up this device")
        );
    }

    /// UX-AUTH-02: a failed config load is reported on the unlock screen with the
    /// reason and how to retry, instead of silently continuing with no backups.
    #[test]
    fn configs_load_error_names_reason_and_retry() {
        let msg = configs_load_error_message(&TauriClientError::Validation {
            message: "Device not found.".to_string(),
        });
        assert!(msg.contains("Device not found."));
        assert!(msg.contains("couldn't load this device's backups"));
        assert!(msg.contains("Press Unlock to try again"));
    }

    /// Regression (found by navigation.e2e "sign out" after Lock → Unlock): a user
    /// who signed up in this app session and then locked and unlocked must go on to
    /// the dashboard, not back into the setup wizard. Unlocking clears the
    /// first-time flag so the policy gate picks the returning-user route.
    #[test]
    fn unlock_clears_first_time_setup_so_policy_gate_skips_wizard() {
        let mut session = SessionInfo {
            is_first_time_setup: true,
            ..Default::default()
        };
        mark_existing_encryption(&mut session);
        assert!(!session.is_first_time_setup);
        assert_eq!(
            crate::components::auth::policy_acceptance::phase_after_policies(
                session.is_first_time_setup
            ),
            AppPhase::RecoveryKeyReminder
        );
    }

    /// The change-password-after-recovery form uses the shared 12-character rule
    /// (it used to accept 8).
    #[test]
    fn change_password_after_recovery_uses_shared_rule() {
        assert!(validate_new_encryption_password("eightchr").is_err());
        assert!(validate_new_encryption_password("twelve-chars").is_ok());
    }

    /// The new password after recovery: a mismatch is reported before the
    /// strength rule, a short password fails the shared rule, and a long
    /// matching one passes. The phone and desktop screens both call this.
    #[test]
    fn check_new_password_checks_match_then_rule() {
        assert_eq!(
            check_new_password("twelve-chars", "twelve-charz"),
            Err(PASSWORDS_DO_NOT_MATCH.to_string())
        );
        assert!(check_new_password("eightchr", "eightchr").is_err());
        assert_eq!(check_new_password("twelve-chars", "twelve-chars"), Ok(()));
    }
}
