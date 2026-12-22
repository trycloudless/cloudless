//! Settings › Security (wireframe 32).
//!
//! The encryption facts, biometric unlock, the recovery key, Change Password
//! and recovery without CloudLess. Every action calls the same functions and
//! commands as the desktop Security tab; nothing here creates, stores or
//! clears a key itself. Change Password and Create/Replace Recovery Key open
//! the desktop dialogs, which the system back gesture closes.

use api_types::encryption::RecoveryKeyMode;
use api_types::recovery_export::RecoveryExportStatusResponse;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::BackClosable;
use crate::components::auth::recovery_key_reminder::reminder_failed_text;
use crate::components::main_layout::recovery_export_card::{
    NOT_SUPPORTED_TEXT, load_recovery_export_status, save_recovery_export_enabled,
};
use crate::components::main_layout::security_summary::KEY_STORAGE_FACT;
use crate::components::main_layout::settings_view::{
    BiometricState, ChangePasswordModal, ENCRYPTION_LEAD, ENCRYPTION_TITLE,
    RECOVERY_KEY_MISSING_WARNING, REPLACE_RECOVERY_KEY_BODY, REPLACE_RECOVERY_KEY_TITLE,
    RecoveryKeyModal, RecoveryKeyStatus, cancel_pending_recovery_key, check_recovery_key_status,
    load_biometric_state, record_rk_verified, recovery_key_action, recovery_key_present_label,
    rk_verified_at, set_biometric_unlock,
};
use crate::components::recovery_export_copy::{FEATURE_TITLE, WHY_IT_IS_WRITTEN};
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::mobile::shell::PhoneConfirmSheet;
use crate::state::{LoadState, SessionSignal};

/// Which dialog is open on the Security screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialog {
    None,
    /// "Replace recovery key?" before the replace flow.
    ConfirmReplace,
    /// The create or replace flow.
    RecoveryKey(RecoveryKeyMode),
    ChangePassword,
}

/// Status line of the recovery key row: "Saved"/"Verified {date}" when the
/// account has one (`present` is that label), "Not created", the check
/// failure, or "Checking…".
pub(crate) fn recovery_key_detail(
    status: &RecoveryKeyStatus,
    present: impl FnOnce() -> String,
) -> String {
    match status {
        RecoveryKeyStatus::Checking => SECURITY_RECOVERY_KEY_CHECKING.to_string(),
        RecoveryKeyStatus::Present => present(),
        RecoveryKeyStatus::Missing => SECURITY_RECOVERY_KEY_MISSING.to_string(),
        RecoveryKeyStatus::CheckFailed(message) => reminder_failed_text(message),
    }
}

/// Settings › Security screen body.
#[component]
pub(super) fn SecuritySettings() -> impl IntoView {
    let session = use_context::<SessionSignal>().map(|(s, _)| s);
    let user_id = move || session.and_then(|s| s.with_untracked(|s| s.user_id));
    let platform = session
        .map(|s| s.with_untracked(|s| s.device_platform.clone()))
        .unwrap_or_default();

    let dialog = RwSignal::new(Dialog::None);
    let close_dialog = Callback::new(move |()| dialog.set(Dialog::None));

    // ── Recovery key ──
    let rk_status = RwSignal::new(RecoveryKeyStatus::Checking);
    let check_rk = move || {
        rk_status.set(RecoveryKeyStatus::Checking);
        spawn_local(async move {
            let _ = rk_status.try_set(check_recovery_key_status().await);
        });
    };
    check_rk();
    let rk_saved = Callback::new(move |()| {
        record_rk_verified(user_id());
        dialog.set(Dialog::None);
        check_rk();
    });
    // Back closes the recovery key dialog the way its close button does:
    // the unconfirmed key is dropped (`cancel_recovery_key`).
    let rk_back = Callback::new(move |()| {
        cancel_pending_recovery_key();
        dialog.set(Dialog::None);
    });

    // ── Biometric unlock ──
    let biometric = RwSignal::new(None::<BiometricState>);
    let biometric_busy = RwSignal::new(false);
    let biometric_error = RwSignal::new(None::<String>);
    let load_biometric = move || {
        biometric.set(None);
        spawn_local(async move {
            let _ = biometric.try_set(Some(load_biometric_state().await));
        });
    };
    load_biometric();
    let toggle_biometric = move |_| {
        let Some(state) = biometric.get_untracked() else {
            return;
        };
        if biometric_busy.get_untracked() {
            return;
        }
        biometric_busy.set(true);
        biometric_error.set(None);
        let enable = !state.enabled;
        spawn_local(async move {
            if let Err(message) = set_biometric_unlock(enable).await {
                let _ = biometric_error.try_set(Some(message));
            }
            // Re-read, so the switch shows what the app saved.
            let _ = biometric.try_set(Some(load_biometric_state().await));
            let _ = biometric_busy.try_set(false);
        });
    };

    // ── Recovery without CloudLess ──
    let export = RwSignal::new(LoadState::<RecoveryExportStatusResponse>::Loading);
    let export_busy = RwSignal::new(false);
    let export_error = RwSignal::new(None::<String>);
    let load_export = move || {
        export.set(LoadState::Loading);
        spawn_local(async move {
            let _ = export.try_set(LoadState::from_result(load_recovery_export_status().await));
        });
    };
    load_export();
    let toggle_export = move |_| {
        let Some(enabled) = export.with_untracked(|e| e.ready().map(|s| s.enabled)) else {
            return;
        };
        if export_busy.get_untracked() {
            return;
        }
        export_busy.set(true);
        export_error.set(None);
        spawn_local(async move {
            if let Err(message) = save_recovery_export_enabled(!enabled).await {
                let _ = export_error.try_set(Some(message));
            }
            let _ = export.try_set(LoadState::from_result(load_recovery_export_status().await));
            let _ = export_busy.try_set(false);
        });
    };

    let facts = [
        SECURITY_FACT_ALGORITHM,
        SECURITY_FACT_KDF,
        (SECURITY_FACT_KEY_LABEL, KEY_STORAGE_FACT),
        SECURITY_FACT_STATUS,
    ];

    view! {
        <div class="mob-card" data-testid="mobile-settings-encryption">
            <p class="mob-card-title">{ENCRYPTION_TITLE}</p>
            <p class="mob-hint">{ENCRYPTION_LEAD}</p>
            <dl class="mob-summary">
                {facts
                    .into_iter()
                    .map(|(label, value)| view! {
                        <dt class="mob-label">{label}</dt>
                        <dd class="mob-row-detail">{value}</dd>
                    })
                    .collect_view()}
            </dl>
        </div>

        {move || match biometric.get() {
            None => ().into_any(),
            Some(BiometricState { error: Some(message), .. }) => view! {
                <FlowError message=message on_retry=Callback::new(move |()| load_biometric()) />
            }
            .into_any(),
            Some(state) if !state.available => {
                view! { <p class="mob-hint">{SECURITY_BIOMETRIC_UNAVAILABLE}</p> }.into_any()
            }
            Some(state) => view! {
                <button
                    type="button"
                    role="switch"
                    class="mob-card mob-switch"
                    data-testid="mobile-settings-biometric"
                    aria-checked=state.enabled.to_string()
                    disabled=move || biometric_busy.get()
                    on:click=toggle_biometric
                >
                    <span class="mob-row-text">
                        <span class="mob-row-label">
                            {biometric_switch_label(&state.biometry_type, &platform)}
                        </span>
                        <span class="mob-row-detail">{SECURITY_BIOMETRIC_DETAIL}</span>
                    </span>
                    <span class="mob-switch-track" aria-hidden="true"></span>
                </button>
            }
            .into_any(),
        }}
        {move || biometric_error.get().map(|m| view! { <FlowError message=m /> })}

        <div class="mob-card" data-testid="mobile-settings-recovery-key">
            <p class="mob-card-title">{SECURITY_RECOVERY_KEY_LABEL}</p>
            <p class="mob-hint">
                {move || rk_status.with(|s| recovery_key_detail(s, || {
                    recovery_key_present_label(rk_verified_at(user_id()).as_ref())
                }))}
            </p>
            {move || (rk_status.get() == RecoveryKeyStatus::Missing).then(|| view! {
                <p class="mob-status mob-status-warning">{RECOVERY_KEY_MISSING_WARNING}</p>
            })}
            <div class="mob-card-actions">
                {move || match rk_status.get() {
                    RecoveryKeyStatus::CheckFailed(_) => view! {
                        <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| check_rk()>
                            {RETRY_LABEL}
                        </button>
                    }
                    .into_any(),
                    status => match recovery_key_action(&status) {
                        Some(RecoveryKeyMode::Create) => view! {
                            <button
                                type="button"
                                class="mob-btn mob-btn-primary"
                                data-testid="mobile-settings-rk-create"
                                on:click=move |_| dialog.set(Dialog::RecoveryKey(RecoveryKeyMode::Create))
                            >
                                {SECURITY_RECOVERY_KEY_CREATE}
                            </button>
                        }
                        .into_any(),
                        Some(RecoveryKeyMode::Replace) => view! {
                            <button
                                type="button"
                                class="mob-btn mob-btn-secondary"
                                data-testid="mobile-settings-rk-replace"
                                on:click=move |_| dialog.set(Dialog::ConfirmReplace)
                            >
                                {SECURITY_RECOVERY_KEY_REPLACE}
                            </button>
                        }
                        .into_any(),
                        None => ().into_any(),
                    },
                }}
            </div>
        </div>

        <button
            type="button"
            class="mob-btn mob-btn-secondary"
            data-testid="mobile-settings-change-password"
            on:click=move |_| dialog.set(Dialog::ChangePassword)
        >
            {SECURITY_CHANGE_PASSWORD}
        </button>

        {move || match export.get() {
            LoadState::Loading => ().into_any(),
            LoadState::Failed(message) => view! {
                <FlowError message=message on_retry=Callback::new(move |()| load_export()) />
            }
            .into_any(),
            LoadState::Ready(status) if !status.setting_supported => view! {
                <div class="mob-card">
                    <p class="mob-card-title">{FEATURE_TITLE}</p>
                    <p class="mob-hint">{NOT_SUPPORTED_TEXT}</p>
                </div>
            }
            .into_any(),
            LoadState::Ready(status) => view! {
                <button
                    type="button"
                    role="switch"
                    class="mob-card mob-switch"
                    data-testid="mobile-settings-recovery-export"
                    aria-checked=status.enabled.to_string()
                    disabled=move || export_busy.get()
                    on:click=toggle_export
                >
                    <span class="mob-row-text">
                        <span class="mob-row-label">{FEATURE_TITLE}</span>
                        <span class="mob-row-detail">
                            {if status.enabled { SWITCH_ON } else { SWITCH_OFF }}
                            " \u{00b7} "
                            {WHY_IT_IS_WRITTEN}
                        </span>
                    </span>
                    <span class="mob-switch-track" aria-hidden="true"></span>
                </button>
                <p class="mob-hint">{SECURITY_RECOVERY_EXPORT_DESKTOP_NOTE}</p>
            }
            .into_any(),
        }}
        {move || export_error.get().map(|m| view! { <FlowError message=m /> })}

        {move || match dialog.get() {
            Dialog::None => ().into_any(),
            Dialog::ConfirmReplace => view! {
                <PhoneConfirmSheet
                    title=REPLACE_RECOVERY_KEY_TITLE
                    body=REPLACE_RECOVERY_KEY_BODY
                    confirm_label=SECURITY_RECOVERY_KEY_REPLACE_CONFIRM
                    on_confirm=Callback::new(move |()| {
                        dialog.set(Dialog::RecoveryKey(RecoveryKeyMode::Replace))
                    })
                    on_cancel=close_dialog
                />
            }
            .into_any(),
            Dialog::RecoveryKey(mode) => view! {
                <BackClosable on_close=rk_back>
                    <RecoveryKeyModal mode=mode on_close=close_dialog on_saved=rk_saved />
                </BackClosable>
            }
            .into_any(),
            Dialog::ChangePassword => view! {
                <BackClosable on_close=close_dialog>
                    <ChangePasswordModal on_close=close_dialog />
                </BackClosable>
            }
            .into_any(),
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recovery key row never guesses: a failed check says so (with the
    /// reason) instead of "Not created", and a present key shows the label
    /// the caller computes ("Saved" or "Verified {date}").
    #[test]
    fn recovery_key_detail_covers_every_status() {
        let present = || "Saved".to_string();
        assert_eq!(
            recovery_key_detail(&RecoveryKeyStatus::Present, present),
            "Saved"
        );
        assert_eq!(
            recovery_key_detail(&RecoveryKeyStatus::Missing, present),
            "Not created"
        );
        assert_eq!(
            recovery_key_detail(&RecoveryKeyStatus::Checking, present),
            "Checking\u{2026}"
        );
        assert_eq!(
            recovery_key_detail(&RecoveryKeyStatus::CheckFailed("offline".into()), present),
            "Couldn't check your recovery key. offline"
        );
    }
}
