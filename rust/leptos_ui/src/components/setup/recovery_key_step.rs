//! Setup wizard step: create the account's recovery key.
//!
//! Comes straight after the encryption password. It cannot be skipped and has no
//! Back button: going back would re-run encryption setup, which the desktop app now
//! refuses once a key exists.
//!
//! It also explains "Recovery without CloudLess" (on by default for new
//! accounts) with a switch to turn it off, and marks the account as having
//! seen that explanation, so the one-time notice for existing accounts never
//! shows for it.

use api_types::encryption::RecoveryKeyMode;
use api_types::recovery_export::RecoveryExportStatusResponse;
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::display::ErrorAlert;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{tauri_invoke_no_args, tauri_invoke_with_args};
use crate::components::recovery_export_copy::{FEATURE_TITLE, SETUP_INFO};
use crate::components::recovery_export_notice::{NoticeSeenVia, mark_notice_seen};
use crate::components::recovery_export_widgets::RecoveryExportSwitch;
use crate::components::recovery_key_flow::RecoveryKeyFlow;
use crate::state::*;

/// Arguments of `set_recovery_export_enabled`.
#[derive(Serialize)]
struct SetEnabledArgs {
    enabled: bool,
}

/// What the setup line shows before the status is read: on, because new
/// accounts start with the setting on (server default).
const NEW_ACCOUNT_DEFAULT: bool = true;

/// Heading of the recovery key step.
pub(crate) const STEP_TITLE: &str = "Save Your Recovery Key";

/// Line under the heading of the recovery key step.
pub(crate) const STEP_LEAD: &str = "CloudLess cannot reset your encryption password. This key is the only other way to unlock your backup.";

/// Wizard step wrapping [`RecoveryKeyFlow`] in `Create` mode. Moves on to device
/// registration once the key has been confirmed and stored.
///
/// `hide_heading` leaves out the heading and its lead line, for the phone
/// screen that shows them in its own frame; the desktop wizard shows them.
/// `phone_platform` is passed to [`RecoveryKeyFlow`] (phone clipboard, share
/// and privacy screen); the desktop wizard leaves it out.
#[component]
pub fn RecoveryKeyStep(
    #[prop(optional)] hide_heading: bool,
    #[prop(default = None)] phone_platform: Option<String>,
) -> impl IntoView {
    // App always provides PhaseSignal; render nothing rather than panic if it is missing.
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("RecoveryKeyStep rendered without PhaseSignal context");
        return ().into_any();
    };

    let enabled = RwSignal::new(NEW_ACCOUNT_DEFAULT);
    // Hidden on a server without the setting (nothing would be written).
    let supported = RwSignal::new(true);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let marked_seen = RwSignal::new(false);

    // This account saw the explanation here: never show it the upgrade notice.
    // Retried once when the step finishes if it failed now.
    let mark_seen = move || {
        spawn_local(async move {
            match mark_notice_seen(NoticeSeenVia::Setup).await {
                Ok(()) => {
                    let _ = marked_seen.try_set(true);
                }
                Err(message) => {
                    leptos::logging::warn!("mark_recovery_notice_seen(setup) failed: {message}");
                }
            }
        });
    };
    mark_seen();

    // Read the saved setting. Before a computer is registered the status may
    // not be available; the switch then keeps the new-account default.
    spawn_local(async move {
        match tauri_invoke_no_args::<RecoveryExportStatusResponse>("get_recovery_export_status")
            .await
        {
            Ok(status) => {
                let _ = enabled.try_set(status.enabled);
                let _ = supported.try_set(status.setting_supported);
            }
            Err(e) => {
                leptos::logging::warn!(
                    "get_recovery_export_status in setup failed: {}",
                    e.user_message()
                );
            }
        }
    });

    // Save the switch; it moves only when the save worked.
    let on_toggle = Callback::new(move |want: bool| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let res = tauri_invoke_with_args::<_, ()>(
                "set_recovery_export_enabled",
                &SetEnabledArgs { enabled: want },
            )
            .await;
            match res {
                Ok(()) => {
                    let _ = enabled.try_set(want);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "Couldn't change the setting. You can change it later in Settings \u{203a} Security. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = busy.try_set(false);
        });
    });

    view! {
        <div>
            {(!hide_heading).then(|| view! {
                <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-1">{STEP_TITLE}</h2>
                <p class="text-text-secondary mb-6 text-sm">{STEP_LEAD}</p>
            })}
            {move || supported.get().then(|| view! {
                <div class="mb-6 rounded-xl border border-border px-4 py-3" data-testid="setup-recovery-export">
                    <div class="flex items-center justify-between gap-4">
                        <span id="setup-recovery-export-label" class="text-sm font-medium">{FEATURE_TITLE}</span>
                        <RecoveryExportSwitch
                            on=enabled
                            busy=busy
                            label_id="setup-recovery-export-label"
                            on_toggle=on_toggle
                        />
                    </div>
                    <p class="mt-1 text-xs text-text-secondary">{SETUP_INFO}</p>
                    {move || error.get().map(|m| view! { <ErrorAlert message=m class="mt-2" /> })}
                </div>
            })}
            <RecoveryKeyFlow
                mode=RecoveryKeyMode::Create
                phone_platform=phone_platform
                on_done=Callback::new(move |_| {
                    if !marked_seen.get_untracked() {
                        mark_seen();
                    }
                    set_phase.set(AppPhase::Setup(SetupStep::Device));
                })
            />
        </div>
    }
    .into_any()
}
