//! Settings → Security: the encryption card (key status, biometric unlock,
//! recovery key, change password) and its modals. Moved out of
//! `settings_view.rs` unchanged so the phone Security screen can share its
//! logic.

use super::*;

// ── Encryption Section ─────────────────────────────────────────────

const ICON_LOCK_LARGE: &str = r#"<svg class="w-8 h-8" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0110 0v4"/></svg>"#;

const ICON_CHECK_CIRCLE: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 11.08V12a10 10 0 11-5.93-9.14"/><polyline points="22 4 12 14.01 9 11.01"/></svg>"#;

/// Which modal is currently showing in the encryption section.
#[derive(Clone, PartialEq)]
enum EncryptionModal {
    None,
    /// Create the account's first recovery key.
    CreateRecoveryKey,
    /// Ask before replacing the existing key.
    ConfirmReplaceRecoveryKey,
    /// Replace the key (old key stays valid until the new one is confirmed).
    ReplaceRecoveryKey,
    ChangePassword,
}

/// What the Security tab knows about the account's recovery key.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RecoveryKeyStatus {
    /// `has_recovery_key` has not answered yet.
    Checking,
    /// The account has a recovery key.
    Present,
    /// The account has no recovery key.
    Missing,
    /// The check failed; show a Retry banner rather than guessing.
    CheckFailed(String),
}

/// Which recovery key action the Security tab offers for a status. A failed or
/// pending check offers neither, so a network error can never lead to "Create" on an
/// account that already has a key, or hide a missing one.
pub(crate) fn recovery_key_action(status: &RecoveryKeyStatus) -> Option<RecoveryKeyMode> {
    match status {
        RecoveryKeyStatus::Present => Some(RecoveryKeyMode::Replace),
        RecoveryKeyStatus::Missing => Some(RecoveryKeyMode::Create),
        RecoveryKeyStatus::Checking | RecoveryKeyStatus::CheckFailed(_) => None,
    }
}

/// Request type matching Tauri's ChangeEncryptionPasswordRequest.
#[derive(Debug, Clone, Serialize)]
struct ChangeEncryptionPasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// Mirrors the Tauri BiometricStatusResponse for deserialization.
#[derive(Debug, Clone, Deserialize)]
struct BiometricStatusResponse {
    pub is_available: bool,
    /// Debug name of the plugin's biometry type; absent on older builds.
    #[serde(default)]
    pub biometry_type: String,
}

/// localStorage key holding when `user_id` last confirmed a recovery key. Per
/// account (by id), so one account never shows another's date; `None` when no one
/// is signed in.
pub(crate) fn rk_verified_storage_key(user_id: Option<Uuid>) -> Option<String> {
    user_id.map(|id| format!("cloudless_rk_verified_at.{id}"))
}

/// Asks the app whether the account has a recovery key (`has_recovery_key`).
/// A failed check is [`RecoveryKeyStatus::CheckFailed`], never "no key".
pub(crate) async fn check_recovery_key_status() -> RecoveryKeyStatus {
    match tauri_invoke_no_args::<bool>("has_recovery_key").await {
        Ok(true) => RecoveryKeyStatus::Present,
        Ok(false) => RecoveryKeyStatus::Missing,
        Err(e) => RecoveryKeyStatus::CheckFailed(e.user_message().to_string()),
    }
}

/// Parses the stored "recovery key verified at" value (RFC 3339); anything
/// else is treated as no date.
pub(crate) fn parse_rk_verified_at(iso: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(iso)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

/// Status text of a recovery key that exists: "Verified {date}" when this
/// device recorded the confirmation, else "Saved".
pub(crate) fn recovery_key_present_label(
    verified_at: Option<&chrono::DateTime<chrono::Utc>>,
) -> String {
    verified_at
        .map(|dt| format!("Verified {}", format_local_date(dt)))
        .unwrap_or_else(|| "Saved".to_string())
}

/// When `user_id` last confirmed a recovery key on this device, if recorded.
pub(crate) fn rk_verified_at(user_id: Option<Uuid>) -> Option<chrono::DateTime<chrono::Utc>> {
    rk_verified_storage_key(user_id)
        .and_then(|key| read_local_storage(&key))
        .and_then(|iso| parse_rk_verified_at(&iso))
}

/// Heading of the encryption card (desktop Security tab, phone Security screen).
pub(crate) const ENCRYPTION_TITLE: &str = "End-to-End Encryption";
/// The security promise under [`ENCRYPTION_TITLE`].
pub(crate) const ENCRYPTION_LEAD: &str =
    "Your data is encrypted before it leaves this device. The server never sees your plaintext.";
/// Warning shown while the account has no recovery key.
pub(crate) const RECOVERY_KEY_MISSING_WARNING: &str = "Recovery key not saved. If you forget your password and lose this device, your backup cannot be unlocked.";
/// Title of the confirmation before a recovery key is replaced.
pub(crate) const REPLACE_RECOVERY_KEY_TITLE: &str = "Replace recovery key?";
/// What replacing a recovery key does, asked before it starts.
pub(crate) const REPLACE_RECOVERY_KEY_BODY: &str = "You will get a new recovery key. Your current key keeps working until you confirm the new one, then it stops working. Your backups are not affected.";

/// What the app says about biometric unlock on this device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct BiometricState {
    /// The hardware is there and enrolled (`is_biometric_available`).
    pub available: bool,
    /// The kind of hardware the platform reports (`TouchID`, `FaceID`,
    /// `Iris`, `None`, ...), or empty when it said nothing. Lets the phone
    /// name the switch after the hardware.
    pub biometry_type: String,
    /// Biometric unlock is turned on (`is_biometric_enabled`); `false` when
    /// not available.
    pub enabled: bool,
    /// Why a check failed (UX-FAIL-01): the controls stay hidden but say why.
    pub error: Option<String>,
}

/// Reads [`BiometricState`]: availability first, then (only when available)
/// whether it is on.
pub(crate) async fn load_biometric_state() -> BiometricState {
    let mut state = BiometricState::default();
    match tauri_invoke_no_args::<BiometricStatusResponse>("is_biometric_available").await {
        Ok(status) => {
            state.available = status.is_available;
            state.biometry_type = status.biometry_type;
        }
        Err(e) => {
            state.error = Some(format!(
                "Couldn't check biometric unlock. {}",
                e.user_message()
            ));
        }
    }
    if state.available {
        match tauri_invoke_no_args::<bool>("is_biometric_enabled").await {
            Ok(enabled) => state.enabled = enabled,
            Err(e) => {
                state.error = Some(format!(
                    "Couldn't check whether biometric unlock is on. {}",
                    e.user_message()
                ));
            }
        }
    }
    state
}

/// Turns biometric unlock on or off through the existing commands
/// (`enable_biometric_unlock` / `disable_biometric_unlock`). `Err` is the
/// message to show ("Failed to enable: ..." / "Failed to disable: ...").
pub(crate) async fn set_biometric_unlock(enable: bool) -> Result<(), String> {
    let (command, verb) = biometric_command(enable);
    tauri_invoke_no_args::<()>(command)
        .await
        .map_err(|e| format!("Failed to {verb}: {}", e.user_message()))
}

/// The command and the verb of its error message for turning biometric unlock
/// on (`true`) or off.
fn biometric_command(enable: bool) -> (&'static str, &'static str) {
    if enable {
        ("enable_biometric_unlock", "enable")
    } else {
        ("disable_biometric_unlock", "disable")
    }
}

/// Remembers, per account, when a recovery key was last confirmed (shown as
/// "verified on" in the encryption section).
pub(crate) fn record_rk_verified(user_id: Option<Uuid>) {
    if let Some(key) = rk_verified_storage_key(user_id) {
        write_local_storage(
            &key,
            &js_sys::Date::new_0()
                .to_iso_string()
                .as_string()
                .unwrap_or_default(),
        );
    }
}

/// The encryption card. `rk_saved_tick` is shared with the recovery card: this
/// section bumps it when it saves a key and re-checks the key when it changes.
#[component]
pub(super) fn EncryptionSection(rk_saved_tick: RwSignal<u32>) -> impl IntoView {
    // The account signed in now: the "verified on" date is kept per account.
    let session = use_context::<SessionSignal>().map(|(session, _)| session);
    let (rk_status, set_rk_status) = signal(RecoveryKeyStatus::Checking);
    let (active_modal, set_active_modal) = signal(EncryptionModal::None);

    // Biometric unlock state
    let (bio_available, set_bio_available) = signal(false);
    let (bio_enabled, set_bio_enabled) = signal(false);
    let (bio_loading, set_bio_loading) = signal(true);
    let (bio_action_loading, set_bio_action_loading) = signal(false);
    let (bio_error, set_bio_error) = signal(Option::<String>::None);

    // Ask the desktop app whether the account has a recovery key. Errors are shown,
    // never treated as "no key".
    let check_recovery_key = move || {
        set_rk_status.set(RecoveryKeyStatus::Checking);
        spawn_local(async move {
            let status = check_recovery_key_status().await;
            let _ = set_rk_status.try_set(status);
        });
    };
    check_recovery_key();
    // A key saved elsewhere on this tab (the recovery card): check again. The
    // first run is the mount, already covered above.
    Effect::new(move |prev: Option<u32>| {
        let tick = rk_saved_tick.get();
        if prev.is_some_and(|p| p != tick) {
            check_recovery_key();
        }
        tick
    });

    // Check biometric availability + enabled state on load
    spawn_local(async move {
        let state = load_biometric_state().await;
        let _ = set_bio_available.try_set(state.available);
        let _ = set_bio_enabled.try_set(state.enabled);
        if let Some(message) = state.error {
            let _ = set_bio_error.try_set(Some(message));
        }
        let _ = set_bio_loading.try_set(false);
    });

    // Close a recovery key modal without saving (pending key already dropped).
    let close_rk_modal = Callback::new(move |_: ()| set_active_modal.set(EncryptionModal::None));
    // A key was confirmed and stored: remember when, and show it as present.
    let rk_saved = Callback::new(move |_: ()| {
        set_active_modal.set(EncryptionModal::None);
        record_rk_verified(session.and_then(|s| s.get_untracked().user_id));
        set_rk_status.set(RecoveryKeyStatus::Present);
        rk_saved_tick.update(|t| *t = t.wrapping_add(1));
    });

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            // Header
            <div class="flex items-center gap-4 mb-5">
                <div class="w-14 h-14 rounded-2xl bg-primary-tint flex items-center justify-center text-primary"
                    inner_html=ICON_LOCK_LARGE
                ></div>
                <div>
                    <h3 class="text-lg font-semibold">{ENCRYPTION_TITLE}</h3>
                    <p class="text-sm text-text-secondary">{ENCRYPTION_LEAD}</p>
                </div>
            </div>

            // Status rows
            <div class="border-t border-elevation-1-border pt-4 space-y-3">
                <EncryptionRow label="Algorithm" value="AES-256-GCM" />
                <EncryptionRow label="Key Derivation" value="Argon2id" />
                <EncryptionRow label="Encryption key" value=super::super::security_summary::KEY_STORAGE_FACT />
                <EncryptionRow label="Key Status" value="Active" />
                {move || {
                    let status = rk_status.get();
                    if matches!(status, RecoveryKeyStatus::Checking) {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <span class="text-sm text-text-secondary" role="status">"Checking..."</span>
                            </div>
                        }.into_any()
                    } else if matches!(status, RecoveryKeyStatus::CheckFailed(_)) {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <span class="text-sm text-text-secondary">"Unknown"</span>
                            </div>
                        }.into_any()
                    } else if status == RecoveryKeyStatus::Present {
                        let verified_at =
                            rk_verified_at(session.and_then(|s| s.get_untracked().user_id));
                        let verified_label = recovery_key_present_label(verified_at.as_ref());
                        let verified_full = verified_at.as_ref().map(format_local_datetime_sec);
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <div class="flex items-center gap-2">
                                    <span class="text-sm font-medium" title=verified_full data-testid="recovery-key-verified">{verified_label}</span>
                                    <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
                                </div>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <div class="flex items-center gap-2">
                                    <span class="text-sm font-medium text-warning">"Not created"</span>
                                    <svg class="w-4 h-4 text-warning" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                        <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                                        <line x1="12" y1="9" x2="12" y2="13"/>
                                        <line x1="12" y1="17" x2="12.01" y2="17"/>
                                    </svg>
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
                // Biometric Unlock status row (shown only when hardware is available)
                {move || {
                    if bio_loading.get() {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                <span class="text-sm text-text-secondary" role="status">"Checking..."</span>
                            </div>
                        }.into_any()
                    } else if bio_available.get() {
                        if bio_enabled.get() {
                            view! {
                                <div class="flex items-center justify-between py-1.5">
                                    <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                    <div class="flex items-center gap-2">
                                        <span class="text-sm font-medium">"Enabled"</span>
                                        <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
                                    </div>
                                </div>
                            }.into_any()
                        } else {
                            view! {
                                <div class="flex items-center justify-between py-1.5">
                                    <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                    <span class="text-sm font-medium text-text-secondary">"Available"</span>
                                </div>
                            }.into_any()
                        }
                    } else {
                        // Not available on this device — hide the row entirely
                        ().into_any()
                    }
                }}
            </div>

            // Actions
            <div class="border-t border-elevation-1-border mt-4 pt-4">
                <h4 class="text-sm font-medium text-text-secondary mb-3">"Actions"</h4>
                <div class="flex flex-wrap gap-2">
                    {move || recovery_key_action(&rk_status.get()).map(|mode| {
                        let (label, next) = match mode {
                            RecoveryKeyMode::Create => ("Create Recovery Key", EncryptionModal::CreateRecoveryKey),
                            RecoveryKeyMode::Replace => ("Replace Recovery Key", EncryptionModal::ConfirmReplaceRecoveryKey),
                        };
                        view! {
                            <button
                                class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                on:click=move |_| set_active_modal.set(next.clone())
                            >
                                {label}
                            </button>
                        }
                    })}
                    <button
                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                        on:click=move |_| set_active_modal.set(EncryptionModal::ChangePassword)
                    >
                        "Change Password"
                    </button>
                    // Biometric enable/disable button (shown only when hardware is available)
                    {move || {
                        if !bio_available.get() || bio_loading.get() {
                            return ().into_any();
                        }
                        if bio_enabled.get() {
                            view! {
                                <button
                                    class="px-4 py-2 rounded-xl text-sm font-medium border border-error-border text-error hover:bg-error-tint transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                    disabled=move || bio_action_loading.get()
                                    on:click=move |_| {
                                        set_bio_action_loading.set(true);
                                        let _ = set_bio_error.try_set(None);
                                        spawn_local(async move {
                                            match set_biometric_unlock(false).await {
                                                Ok(()) => {
                                                    let _ = set_bio_enabled.try_set(false);
                                                }
                                                Err(message) => {
                                                    let _ = set_bio_error.try_set(Some(message));
                                                }
                                            }
                                            let _ = set_bio_action_loading.try_set(false);
                                        });
                                    }
                                >
                                    {move || if bio_action_loading.get() { "Disabling..." } else { "Disable Biometric Unlock" }}
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button
                                    class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                    disabled=move || bio_action_loading.get()
                                    on:click=move |_| {
                                        set_bio_action_loading.set(true);
                                        let _ = set_bio_error.try_set(None);
                                        spawn_local(async move {
                                            match set_biometric_unlock(true).await {
                                                Ok(()) => {
                                                    let _ = set_bio_enabled.try_set(true);
                                                }
                                                Err(message) => {
                                                    let _ = set_bio_error.try_set(Some(message));
                                                }
                                            }
                                            let _ = set_bio_action_loading.try_set(false);
                                        });
                                    }
                                >
                                    {move || if bio_action_loading.get() { "Enabling..." } else { "Enable Biometric Unlock" }}
                                </button>
                            }.into_any()
                        }
                    }}
                </div>
            </div>

            // Biometric error
            {move || bio_error.get().map(|e| view! {
                <ErrorAlert message=e class="mt-3 mb-0" />
            })}

            // Couldn't check the recovery key: say so and offer Retry.
            {move || match rk_status.get() {
                RecoveryKeyStatus::CheckFailed(detail) => view! {
                    <div class="mt-4">
                        <LoadError
                            message=format!("Couldn't check your recovery key. {detail}")
                            on_retry=Callback::new(move |_| check_recovery_key())
                        />
                    </div>
                }.into_any(),
                _ => ().into_any(),
            }}

            // Warning (only shown if no recovery key)
            {move || (rk_status.get() == RecoveryKeyStatus::Missing).then(|| view! {
                <div class="mt-4 flex items-start gap-2 p-3 bg-warning-tint border border-warning-tint rounded-xl">
                    <svg class="w-4 h-4 text-warning flex-shrink-0 mt-0.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                        <line x1="12" y1="9" x2="12" y2="13"/>
                        <line x1="12" y1="17" x2="12.01" y2="17"/>
                    </svg>
                    <p class="text-xs text-warning">{RECOVERY_KEY_MISSING_WARNING}</p>
                </div>
            })}
        </div>

        // Modals
        {move || match active_modal.get() {
            EncryptionModal::CreateRecoveryKey => view! {
                <RecoveryKeyModal mode=RecoveryKeyMode::Create on_close=close_rk_modal on_saved=rk_saved />
            }.into_any(),
            EncryptionModal::ConfirmReplaceRecoveryKey => view! {
                <ConfirmDialog
                    title=REPLACE_RECOVERY_KEY_TITLE
                    body=REPLACE_RECOVERY_KEY_BODY
                    confirm_label="Continue"
                    on_confirm=Callback::new(move |_| set_active_modal.set(EncryptionModal::ReplaceRecoveryKey))
                    on_cancel=Callback::new(move |_| set_active_modal.set(EncryptionModal::None))
                />
            }.into_any(),
            EncryptionModal::ReplaceRecoveryKey => view! {
                <RecoveryKeyModal mode=RecoveryKeyMode::Replace on_close=close_rk_modal on_saved=rk_saved />
            }.into_any(),
            EncryptionModal::ChangePassword => view! {
                <ChangePasswordModal
                    on_close=Callback::new(move |_| {
                        set_active_modal.set(EncryptionModal::None);
                    })
                />
            }.into_any(),
            EncryptionModal::None => ().into_any(),
        }}
    }
}

// ── Recovery Key Modal (Create / Replace) ──────────────────────────

/// Drops a recovery key that was generated but not confirmed
/// (`cancel_recovery_key`), as closing [`RecoveryKeyModal`] does. Nothing was
/// stored, so an existing key keeps working. The phone calls it when the
/// system back gesture closes the modal.
pub(crate) fn cancel_pending_recovery_key() {
    spawn_local(async move {
        if let Err(e) = tauri_invoke_no_args::<()>("cancel_recovery_key").await {
            leptos::logging::warn!("cancel_recovery_key failed: {e}");
        }
    });
}

/// Settings wrapper around the shared [`RecoveryKeyFlow`], inside an accessible
/// [`Modal`]. Closing the modal (button, Escape, Cancel) drops the pending key in the
/// desktop app; nothing was stored, so an existing key keeps working.
#[component]
pub(crate) fn RecoveryKeyModal(
    mode: RecoveryKeyMode,
    /// Closed without saving.
    on_close: Callback<()>,
    /// The new key was confirmed and stored.
    on_saved: Callback<()>,
) -> impl IntoView {
    let title = match mode {
        RecoveryKeyMode::Create => "Create Recovery Key",
        RecoveryKeyMode::Replace => "Replace Recovery Key",
    };
    // Escape and the close button skip the flow's own Cancel, so drop the pending key here too.
    let close = Callback::new(move |_: ()| {
        cancel_pending_recovery_key();
        on_close.run(());
    });
    view! {
        <Modal on_close=close title=title>
            <RecoveryKeyFlow mode=mode on_done=on_saved on_cancel=on_close />
        </Modal>
    }
}

// ── Change Password Modal ──────────────────────────────────────────

/// The change-password dialog: current password, new password twice, the
/// same length rule as setup (CRY-2), then `change_encryption_password`.
/// Shared by the desktop Security tab and the phone Security screen.
#[component]
pub(crate) fn ChangePasswordModal(on_close: Callback<()>) -> impl IntoView {
    let (current_password, set_current_password) = signal(String::new());
    let (new_password, set_new_password) = signal(String::new());
    let (confirm_password, set_confirm_password) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (success, set_success) = signal(false);
    let (show_current, set_show_current) = signal(false);
    let (show_new, set_show_new) = signal(false);
    // Which fields the current error is about, for aria-invalid (UX-A11Y-05):
    // true = the new-password fields (local checks), false = the current password
    // (the desktop app rejected it).
    let (error_on_new, set_error_on_new) = signal(true);

    // Closing is ignored while the change is running, so the dialog can't vanish
    // with the result unknown.
    let close = Callback::new(move |_: ()| {
        if !loading.get_untracked() {
            on_close.run(());
        }
    });

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_error.set(None);

        let new_pw = new_password.get_untracked();
        let confirm_pw = confirm_password.get_untracked();

        set_error_on_new.set(true);
        if new_pw != confirm_pw {
            set_error.set(Some("New passwords do not match.".to_string()));
            return;
        }

        // Same rule as initial setup (CRY-2): at least 12 characters.
        if let Err(rule) = api_types::encryption::validate_new_encryption_password(&new_pw) {
            set_error.set(Some(rule.to_string()));
            return;
        }

        set_loading.set(true);

        let current_pw = current_password.get_untracked();

        spawn_local(async move {
            let req = ChangeEncryptionPasswordRequest {
                current_password: current_pw,
                new_password: new_pw,
            };
            match tauri_invoke::<_, ()>("change_encryption_password", "request", req).await {
                Ok(()) => {
                    let _ = set_success.try_set(true);
                }
                Err(e) => {
                    let _ = set_error_on_new.try_set(false);
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let password_toggle_btn = move |show: ReadSignal<bool>, set_show: WriteSignal<bool>| {
        view! {
            // Reachable by keyboard and announced as a toggle (UX-A11Y-02).
            <button
                type="button"
                class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                on:click=move |_| set_show.set(!show.get_untracked())
                aria-pressed=move || if show.get() { "true" } else { "false" }
                aria-label=move || password_toggle_label(show.get())
            >
                {move || if show.get() {
                    view! {
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 11-4.24-4.24"/>
                            <line x1="1" y1="1" x2="23" y2="23"/>
                        </svg>
                    }.into_any()
                } else {
                    view! {
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/>
                            <circle cx="12" cy="12" r="3"/>
                        </svg>
                    }.into_any()
                }}
            </button>
        }
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2.5 pr-10 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";

    let current_invalid = move || aria_invalid(error.get().is_some() && !error_on_new.get());
    let current_describedby =
        move || (error.get().is_some() && !error_on_new.get()).then_some(CHANGE_PASSWORD_ERROR_ID);
    let new_invalid = move || aria_invalid(error.get().is_some() && error_on_new.get());
    let new_describedby =
        move || (error.get().is_some() && error_on_new.get()).then_some(CHANGE_PASSWORD_ERROR_ID);

    view! {
        <Modal on_close=close title="Change Encryption Password" max_width="max-w-md">
            <div>
                {move || if success.get() {
                    view! {
                        <div class="space-y-4 text-center py-4" role="status">
                            <div class="w-16 h-16 rounded-full bg-success-tint flex items-center justify-center mx-auto">
                                <svg class="w-8 h-8 text-success" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                    <path d="M22 11.08V12a10 10 0 11-5.93-9.14"/>
                                    <polyline points="22 4 12 14.01 9 11.01"/>
                                </svg>
                            </div>
                            <div>
                                <h4 class="text-lg font-semibold">"Password changed"</h4>
                                <p class="text-sm text-text-secondary mt-1">"Your encryption password has been updated successfully."</p>
                            </div>
                            <button
                                type="button"
                                class="w-full btn-gradient text-white py-2.5 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint"
                                on:click=move |_| on_close.run(())
                            >
                                "Done"
                            </button>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <form on:submit=on_submit class="space-y-4">
                            <p class="text-sm text-text-secondary">
                                "Enter your current password and choose a new one. Your recovery key (if exported) will remain valid."
                            </p>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-current-password">"Current Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_current.get() { "text" } else { "password" }
                                        id="settings-current-password"
                                        class=input_class
                                        placeholder="Enter current password"
                                        aria-invalid=current_invalid
                                        aria-describedby=current_describedby
                                        prop:value=move || current_password.get()
                                        on:input=move |ev| set_current_password.set(event_target_value(&ev))
                                        required
                                    />
                                    {password_toggle_btn(show_current, set_show_current)}
                                </div>
                            </div>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-new-password">"New Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_new.get() { "text" } else { "password" }
                                        id="settings-new-password"
                                        class=input_class
                                        placeholder="Enter new password"
                                        aria-invalid=new_invalid
                                        aria-describedby=new_describedby
                                        prop:value=move || new_password.get()
                                        on:input=move |ev| set_new_password.set(event_target_value(&ev))
                                        required
                                    />
                                    {password_toggle_btn(show_new, set_show_new)}
                                </div>
                            </div>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-confirm-password">"Confirm New Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_new.get() { "text" } else { "password" }
                                        id="settings-confirm-password"
                                        class=input_class
                                        placeholder="Confirm new password"
                                        aria-invalid=new_invalid
                                        aria-describedby=new_describedby
                                        prop:value=move || confirm_password.get()
                                        on:input=move |ev| set_confirm_password.set(event_target_value(&ev))
                                        required
                                    />
                                </div>
                            </div>

                            {move || error.get().map(|e| view! {
                                <ErrorAlert message=e class="mb-0" id=CHANGE_PASSWORD_ERROR_ID />
                            })}

                            <div class="flex gap-3 pt-2">
                                <button
                                    type="button"
                                    class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                                    disabled=move || loading.get()
                                    on:click=move |_| close.run(())
                                >
                                    "Cancel"
                                </button>
                                <button
                                    type="submit"
                                    class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || loading.get()
                                >
                                    {move || if loading.get() { "Changing..." } else { "Change Password" }}
                                </button>
                            </div>
                        </form>
                    }.into_any()
                }}
            </div>
        </Modal>
    }
}

/// Accessible name of the show/hide password button for its current state.
fn password_toggle_label(shown: bool) -> &'static str {
    if shown {
        "Hide password"
    } else {
        "Show password"
    }
}

/// Element id of the change-password error, for `aria-describedby`.
const CHANGE_PASSWORD_ERROR_ID: &str = "change-password-error";

#[component]
fn EncryptionRow(label: &'static str, value: &'static str) -> impl IntoView {
    view! {
        <div class="flex items-center justify-between py-1.5">
            <span class="text-sm text-text-secondary">{label}</span>
            <div class="flex items-center gap-2">
                <span class="text-sm font-medium">{value}</span>
                <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
            </div>
        </div>
    }
}

#[cfg(test)]
mod recovery_key_status_tests {
    use super::*;

    /// Present offers Replace, Missing offers Create, and a pending or failed check
    /// offers nothing (the Retry banner is shown instead). There is no "Show" action.
    #[test]
    fn action_follows_status_and_never_guesses() {
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::Present),
            Some(RecoveryKeyMode::Replace)
        );
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::Missing),
            Some(RecoveryKeyMode::Create)
        );
        assert_eq!(recovery_key_action(&RecoveryKeyStatus::Checking), None);
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::CheckFailed("offline".into())),
            None
        );
    }

    /// The "recovery key verified on" date is stored per account id, so two
    /// accounts on one computer never see each other's date, and nothing is read
    /// or written when no one is signed in.
    #[test]
    fn recovery_key_verified_date_is_per_account() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(
            rk_verified_storage_key(Some(a)).as_deref(),
            Some("cloudless_rk_verified_at.00000000-0000-0000-0000-000000000001")
        );
        assert_ne!(
            rk_verified_storage_key(Some(a)),
            rk_verified_storage_key(Some(b))
        );
        assert_eq!(rk_verified_storage_key(None), None);
    }

    /// A stored verification time parses back; junk (an older format, a
    /// hand-edited value) counts as no date, so the label falls back to
    /// "Saved" instead of showing a wrong date.
    #[test]
    fn verified_at_parses_rfc3339_only() {
        let parsed = parse_rk_verified_at("2026-12-01T10:00:00.000Z").expect("valid date");
        assert_eq!(parsed.to_rfc3339(), "2026-12-01T10:00:00+00:00");
        assert_eq!(parse_rk_verified_at("yesterday"), None);
        // (The "Verified {date}" branch formats in the local time zone through
        // JavaScript, which host tests can't call.)
        assert_eq!(recovery_key_present_label(None), "Saved");
    }

    /// Turning biometric unlock on and off calls the two existing commands,
    /// and the error says which one failed.
    #[test]
    fn biometric_switch_uses_existing_commands() {
        assert_eq!(
            biometric_command(true),
            ("enable_biometric_unlock", "enable")
        );
        assert_eq!(
            biometric_command(false),
            ("disable_biometric_unlock", "disable")
        );
    }
}
