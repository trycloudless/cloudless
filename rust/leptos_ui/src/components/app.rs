use crate::components::common::{tauri_invoke_no_args, tauri_invoke_with_args, tauri_listen_event};
use crate::state::*;
use api_types::backup::BackupResult;
use api_types::restore::RestoreResult;
use api_types::scheduler::SchedulerEvent;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use wasm_bindgen_futures::spawn_local;

/// True in the phone build (`mobile` feature). Desktop-only startup work (the
/// update check, the tray status line) is skipped when it is set. A constant
/// rather than `#[cfg]` blocks so both builds compile and lint the same code.
const IS_MOBILE_SHELL: bool = cfg!(feature = "mobile");

/// The signed-in app: the desktop sidebar layout, or the phone shell in the
/// `mobile` build. The phone shell keeps its own navigation, so `active_view`
/// only applies to the desktop layout.
#[cfg(not(feature = "mobile"))]
fn main_view(active_view: MainView) -> AnyView {
    view! { <crate::components::main_layout::main_layout::MainLayout active_view=active_view /> }
        .into_any()
}

/// The signed-in app: the desktop sidebar layout, or the phone shell in the
/// `mobile` build. The phone shell keeps its own navigation, so `active_view`
/// only applies to the desktop layout.
#[cfg(feature = "mobile")]
fn main_view(_active_view: MainView) -> AnyView {
    view! { <crate::mobile::MobileShell /> }.into_any()
}

/// Sign-in, sign-up, reset and unlock: the desktop auth card, or the phone
/// screens in the `mobile` build.
#[cfg(not(feature = "mobile"))]
fn auth_view() -> AnyView {
    view! { <crate::components::auth::auth_page::AuthPage /> }.into_any()
}

/// Sign-in, sign-up, reset and unlock: the desktop auth card, or the phone
/// screens in the `mobile` build.
#[cfg(feature = "mobile")]
fn auth_view() -> AnyView {
    view! { <crate::mobile::screens::auth::MobileAuthPage /> }.into_any()
}

/// The email verification code screen, desktop or phone.
#[cfg(not(feature = "mobile"))]
fn email_verification_view() -> AnyView {
    view! { <crate::components::auth::email_verification::EmailVerification /> }.into_any()
}

/// The email verification code screen, desktop or phone.
#[cfg(feature = "mobile")]
fn email_verification_view() -> AnyView {
    view! { <crate::mobile::screens::auth::VerifyEmailScreen /> }.into_any()
}

/// The policy gate, desktop or phone.
#[cfg(not(feature = "mobile"))]
fn policy_view() -> AnyView {
    view! { <crate::components::auth::policy_acceptance::PolicyAcceptance /> }.into_any()
}

/// The policy gate, desktop or phone.
#[cfg(feature = "mobile")]
fn policy_view() -> AnyView {
    view! { <crate::mobile::screens::auth::PolicyScreen /> }.into_any()
}

/// The recovery key reminder after unlock, desktop or phone.
#[cfg(not(feature = "mobile"))]
fn recovery_reminder_view() -> AnyView {
    view! { <crate::components::auth::recovery_key_reminder::RecoveryKeyReminder /> }.into_any()
}

/// The recovery key reminder after unlock, desktop or phone.
#[cfg(feature = "mobile")]
fn recovery_reminder_view() -> AnyView {
    view! { <crate::mobile::screens::auth::RecoveryReminderScreen /> }.into_any()
}

/// The setup step `step`: the desktop wizard, or the phone setup screens in
/// the `mobile` build.
#[cfg(not(feature = "mobile"))]
fn setup_view(step: SetupStep) -> AnyView {
    view! { <crate::components::setup::setup_wizard::SetupWizard step=step /> }.into_any()
}

/// The setup step `step`: the desktop wizard, or the phone setup screens in
/// the `mobile` build.
#[cfg(feature = "mobile")]
fn setup_view(step: SetupStep) -> AnyView {
    view! { <crate::mobile::screens::setup::MobileSetup step=step /> }.into_any()
}

#[derive(Serialize)]
struct SetTrayStatusArgs {
    label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct UpdateInfo {
    version: String,
}

#[component]
pub fn App() -> impl IntoView {
    let (phase, set_phase) = signal(AppPhase::Auth);
    let (auth_mode, set_auth_mode) = signal(AuthMode::Login);
    let (backup_progress, set_backup_progress) = signal(BackupProgress::default());
    let (restore_progress, set_restore_progress) = signal(RestoreProgress::default());
    let (session, set_session) = signal(SessionInfo::default());
    let (scheduler_state, set_scheduler_state) = signal(SchedulerState::default());
    let (settings_tab, set_settings_tab) = signal("system");

    provide_context::<PhaseSignal>((phase, set_phase));
    provide_context::<AuthModeSignal>((auth_mode, set_auth_mode));
    provide_context::<BackupProgressSignal>((backup_progress, set_backup_progress));
    provide_context::<RestoreProgressSignal>((restore_progress, set_restore_progress));
    provide_context::<SessionSignal>((session, set_session));
    provide_context::<SchedulerSignal>((scheduler_state, set_scheduler_state));
    provide_context::<SettingsTabSignal>((settings_tab, set_settings_tab));
    let tray_nav_config = RwSignal::new(None::<uuid::Uuid>);
    provide_context::<TrayNavSignal>(tray_nav_config);
    let is_unlocked: IsUnlockedSignal = RwSignal::new(false);
    provide_context::<IsUnlockedSignal>(is_unlocked);
    let toasts: ToastSignal = RwSignal::new(Vec::new());
    provide_context::<ToastSignal>(toasts);
    provide_context(OpenConfigWizardSignal(RwSignal::new(false)));
    // Per-account "show the recovery notice?" answers for this app session.
    provide_context(crate::components::recovery_export_notice::RecoveryNoticeCache::new());
    // Per-account plan limits (read-only `get_plan_limits`) for this app session.
    provide_context(crate::components::plan_limits::PlanLimitsCache::new());
    register_toasts(toasts);

    // ── Startup update check ────────────────────────────────────────
    let (update_version, set_update_version) = signal::<Option<String>>(None);
    let (update_banner_dismissed, set_update_banner_dismissed) = signal(false);

    // The phone apps update through the app stores and have no updater plugin,
    // so the phone shell never asks (plan S1).
    if !IS_MOBILE_SHELL {
        spawn_local(async move {
            // A failed startup update check (e.g. offline) is not actionable for the
            // user, so it is logged; Settings offers a manual check that shows errors.
            match tauri_invoke_no_args::<Option<UpdateInfo>>("check_for_updates").await {
                Ok(Some(info)) => set_update_version.set(Some(info.version)),
                Ok(None) => {}
                Err(e) => leptos::logging::error!("Update check failed: {}", e.user_message()),
            }
        });
    }

    // Phone only: what the run's failed files have in common, for the plain
    // "Backup failed" outcome of a run that saved nothing (F-16). Fed here
    // because this listener is registered once for the whole app.
    #[cfg(feature = "mobile")]
    let run_failures = crate::mobile::run_outcome::RunFailures::provide();

    // ── Global event listeners (always active) ─────────────────────
    tauri_listen_event::<BackupResult, _>("backup-progress", move |event| {
        // Check before the move into .update() so we can spawn the tray update afterwards.
        let is_completed = matches!(event, BackupResult::Completed { .. });
        #[cfg(feature = "mobile")]
        run_failures.apply(&event);
        set_backup_progress.update(|bp| apply_backup_event(bp, event));
        // Update the tray "Last backup" status line after a successful backup.
        // Phones have no tray, so the phone shell skips it.
        if is_completed && !IS_MOBILE_SHELL {
            spawn_local(async move {
                let now = js_sys::Date::new_0();
                let h = now.get_hours();
                let m = now.get_minutes();
                let (h12, ampm) = if h == 0 {
                    (12u32, "AM")
                } else if h < 12 {
                    (h, "AM")
                } else if h == 12 {
                    (12, "PM")
                } else {
                    (h - 12, "PM")
                };
                let label = format!("Last backup: {:02}:{:02} {ampm}", h12, m);
                // The tray line is cosmetic, so a failure is logged rather than toasted.
                if let Err(e) =
                    tauri_invoke_with_args::<_, ()>("set_tray_status", &SetTrayStatusArgs { label })
                        .await
                {
                    leptos::logging::error!(
                        "Couldn't update the tray status: {}",
                        e.user_message()
                    );
                }
            });
        }
    });

    tauri_listen_event::<RestoreResult, _>("restore-progress", move |event| {
        set_restore_progress.update(|rp| apply_restore_event(rp, event));
    });

    tauri_listen_event::<SchedulerEvent, _>("scheduler-event", move |event| {
        set_scheduler_state.update(|ss| apply_scheduler_event(ss, event));
    });

    // Navigate directly to a backup config's file browser when the user clicks
    // a config item in the system tray.
    #[derive(Deserialize)]
    struct NavigateToConfigPayload {
        config_id: uuid::Uuid,
    }
    tauri_listen_event::<NavigateToConfigPayload, _>("navigate-to-config", move |event| {
        tray_nav_config.set(Some(event.config_id));
        set_phase.set(AppPhase::Main(MainView::Files));
    });

    // Fetch machine-level constants at launch
    spawn_local(async move {
        // Without the machine id the app can't tell which folders belong to this
        // device, so a failure is shown instead of silently leaving it empty.
        match tauri_invoke_no_args::<String>("get_machine_id").await {
            Ok(machine_id) => set_session.update(|s| s.physical_device_id = machine_id),
            Err(e) => show_error_toast(format!(
                "Couldn't identify this device. {}",
                e.user_message()
            )),
        }
        match tauri_invoke_no_args::<String>("get_platform").await {
            Ok(platform) => set_session.update(|s| s.device_platform = platform),
            Err(e) => show_error_toast(format!(
                "Couldn't detect this device's platform. {}",
                e.user_message()
            )),
        }
    });

    // Signal to E2E tests that the Leptos reactive system has fully initialized.
    // Effect::new with no reactive reads runs exactly once after the first render
    // cycle completes — at that point the login page is mounted and interactive,
    // so tests can rely on this attribute instead of polling for specific buttons.
    Effect::new(|_| {
        if let Some(body) = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.body())
        {
            let _ = body.set_attribute("data-app-ready", "true");
        }
    });

    view! {
        <shared_ui::display::ToastStack
            toasts=toasts
            on_dismiss=Callback::new(move |id: u64| toasts.update(|list| list.retain(|t| t.id != id)))
        />
        // ── Update available banner ─────────────────────────────────
        {move || {
            let version = update_version.get();
            let dismissed = update_banner_dismissed.get();
            if let (Some(v), false) = (version, dismissed) {
                view! {
                    // UX-LAYOUT-02: in normal page flow (sticky, not fixed) so it no
                    // longer covers the sidebar logo and page headers. The body
                    // already pads for the safe-area top inset (input.css).
                    <div
                        class="sticky top-0 z-40 flex items-center justify-between gap-4 px-4 py-2 bg-primary text-white text-sm shadow-lg"
                        role="status"
                        data-testid="update-banner"
                    >
                        <span>
                            "CloudLess v"{v}" is available. "
                            <button
                                class="underline font-semibold hover:opacity-80"
                                on:click=move |_| {
                                    set_settings_tab.set("preferences");
                                    set_phase.set(AppPhase::Main(MainView::Settings));
                                }
                            >
                                "Update in Settings"
                            </button>
                        </span>
                        <button
                            type="button"
                            class="opacity-70 hover:opacity-100 transition-opacity"
                            on:click=move |_| set_update_banner_dismissed.set(true)
                            aria-label="Dismiss update notice"
                        >
                            "✕"
                        </button>
                    </div>
                }.into_any()
            } else {
                view! { <span /> }.into_any()
            }
        }}

        {move || {
            match phase.get() {
                AppPhase::Auth => auth_view(),
                AppPhase::EmailVerification => email_verification_view(),
                AppPhase::Setup(step) => setup_view(step),
                AppPhase::PolicyAcceptance => policy_view(),
                AppPhase::RecoveryKeyReminder => {
                    recovery_reminder_view()
                }
                AppPhase::Main(active_view) => main_view(active_view),
            }
        }}
    }
}
