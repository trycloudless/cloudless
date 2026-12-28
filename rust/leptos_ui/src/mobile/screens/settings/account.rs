//! Settings › Account (wireframe 33).
//!
//! Name and email from the session, and the plan name and limits, read-only
//! (`get_capabilities`, through the shared loader). There is no upgrade or
//! manage-plan action and no link to buy anything (decision 16).
//!
//! Lock asks first only while a backup or restore runs, because locking stops
//! it; otherwise it locks at once, as on the desktop. Sign out always asks,
//! with the desktop's question.

use api_types::capabilities::CapabilitiesResponse;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use crate::components::main_layout::settings_view::load_capabilities;
use crate::components::main_layout::sidebar::{SIGN_OUT_BODY, SIGN_OUT_TITLE};
use crate::mobile::copy::*;
use crate::mobile::flow::FlowError;
use crate::mobile::shell::PhoneConfirmSheet;
use crate::state::{
    BackupProgressSignal, LoadState, RestoreProgressSignal, SessionControls, SessionSignal,
};

/// The lock question's body when locking would stop a job, or `None` when
/// nothing runs and Lock needs no confirmation. A backup is named first: it
/// is the design's case.
pub(crate) fn lock_confirmation(
    backup_running: bool,
    restore_running: bool,
) -> Option<&'static str> {
    if backup_running {
        Some(ACCOUNT_LOCK_BACKUP_BODY)
    } else if restore_running {
        Some(ACCOUNT_LOCK_RESTORE_BODY)
    } else {
        None
    }
}

/// Which confirm sheet is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Confirm {
    None,
    Lock(&'static str),
    SignOut,
}

/// Settings › Account screen body.
#[component]
pub(super) fn AccountSettings() -> impl IntoView {
    let session = use_context::<SessionSignal>().map(|(s, _)| s);
    let backup = use_context::<BackupProgressSignal>().map(|(s, _)| s);
    let restore = use_context::<RestoreProgressSignal>().map(|(s, _)| s);
    let controls = SessionControls::from_context();

    let (name, email) = session
        .map(|s| s.with_untracked(|s| (s.user_name.clone(), s.user_email.clone())))
        .unwrap_or_default();

    let plan = RwSignal::new(LoadState::<CapabilitiesResponse>::Loading);
    let load_plan = move || {
        plan.set(LoadState::Loading);
        spawn_local(async move {
            let _ = plan.try_set(LoadState::from_result(load_capabilities().await));
        });
    };
    load_plan();

    let confirm = RwSignal::new(Confirm::None);
    let on_lock = move |_| {
        let backup_running = backup.is_some_and(|b| b.with_untracked(|b| b.is_running));
        let restore_running = restore.is_some_and(|r| r.with_untracked(|r| r.is_running));
        match lock_confirmation(backup_running, restore_running) {
            Some(body) => confirm.set(Confirm::Lock(body)),
            None => controls.lock(),
        }
    };
    let cancel = Callback::new(move |()| confirm.set(Confirm::None));

    let plan_view = move || match plan.get() {
        LoadState::Loading => ().into_any(),
        LoadState::Failed(message) => view! {
            <FlowError message=message on_retry=Callback::new(move |()| load_plan()) />
        }
        .into_any(),
        LoadState::Ready(resp) => {
            // Self-hosted servers send no plan: nothing to show.
            let Some(display) = resp.plan else {
                return ().into_any();
            };
            let label = display.label.unwrap_or_else(|| "\u{2014}".to_string());
            let limits = plan_limits_text(
                resp.capabilities.max_devices,
                resp.capabilities.history_days,
            );
            view! {
                <div class="mob-card" data-testid="mobile-settings-plan">
                    <p class="mob-label">{ACCOUNT_PLAN_LABEL}</p>
                    <p class="mob-card-title">{label}</p>
                    <p class="mob-hint">{limits}</p>
                    <p class="mob-hint">{ACCOUNT_PLAN_NOTE}</p>
                </div>
            }
            .into_any()
        }
    };

    view! {
        <dl class="mob-card mob-summary" data-testid="mobile-settings-account">
            <dt class="mob-label">{ACCOUNT_NAME_LABEL}</dt>
            <dd class="mob-row-detail">{name}</dd>
            <dt class="mob-label">{ACCOUNT_EMAIL_LABEL}</dt>
            <dd class="mob-row-detail">{email}</dd>
        </dl>
        {plan_view}
        <button
            type="button"
            class="mob-btn mob-btn-secondary"
            data-testid="mobile-settings-lock"
            on:click=on_lock
        >
            {ACCOUNT_LOCK_LABEL}
        </button>
        <button
            type="button"
            class="mob-btn mob-btn-danger"
            data-testid="mobile-settings-sign-out"
            on:click=move |_| confirm.set(Confirm::SignOut)
        >
            {SIGN_OUT_LABEL}
        </button>
        {move || match confirm.get() {
            Confirm::None => ().into_any(),
            Confirm::Lock(body) => view! {
                <PhoneConfirmSheet
                    title=ACCOUNT_LOCK_CONFIRM_TITLE
                    body=body
                    confirm_label=ACCOUNT_LOCK_CONFIRM
                    on_confirm=Callback::new(move |()| {
                        confirm.set(Confirm::None);
                        controls.lock();
                    })
                    on_cancel=cancel
                />
            }
            .into_any(),
            Confirm::SignOut => view! {
                <PhoneConfirmSheet
                    title=SIGN_OUT_TITLE
                    body=SIGN_OUT_BODY
                    confirm_label=SIGN_OUT_LABEL
                    destructive=true
                    on_confirm=Callback::new(move |()| {
                        confirm.set(Confirm::None);
                        controls.sign_out();
                    })
                    on_cancel=cancel
                />
            }
            .into_any(),
        }}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wireframe 33: Lock asks only while a job runs, with the design's line
    /// for a backup; nothing running locks straight away.
    #[test]
    fn lock_asks_only_while_a_job_runs() {
        assert_eq!(lock_confirmation(false, false), None);
        assert_eq!(
            lock_confirmation(true, false),
            Some("The backup stops and resumes when you unlock.")
        );
        assert_eq!(
            lock_confirmation(false, true),
            Some(ACCOUNT_LOCK_RESTORE_BODY)
        );
        // Both running: the backup line, the design's case.
        assert_eq!(
            lock_confirmation(true, true),
            Some(ACCOUNT_LOCK_BACKUP_BODY)
        );
    }
}
