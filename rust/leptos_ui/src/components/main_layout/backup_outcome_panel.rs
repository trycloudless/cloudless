//! Result panel shown after a backup finishes (UX-SAFE-04).
//!
//! Before this, the panel disappeared as soon as a backup stopped running unless
//! the phase string was exactly "Completed", so failures and partial failures were
//! easy to miss, and a cleanup event replaced the result. The panel now stays until
//! the user dismisses it.

use leptos::prelude::*;
use serde::Serialize;
use shared_ui::display::ToastTone;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{TauriClientError, tauri_invoke, tauri_invoke_no_args};
use crate::state::*;

/// Argument of the `start_backup_command` Tauri command.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct StartBackupRequest {
    pub config_id: Uuid,
}

/// Start a backup of `config_id` and mark it running in the shared progress.
///
/// Shared by the dashboard quick actions, the backup cards and the last setup
/// step ("Start first backup now"), so they all reset the progress the same
/// way. The caller shows the error (inline or as a toast).
pub(crate) async fn start_backup(
    config_id: Uuid,
    set_backup_progress: WriteSignal<BackupProgress>,
) -> Result<(), TauriClientError> {
    tauri_invoke::<_, ()>(
        "start_backup_command",
        "request",
        StartBackupRequest { config_id },
    )
    .await?;
    let _ = set_backup_progress.try_update(|bp| {
        *bp = BackupProgress {
            is_running: true,
            active_config_id: Some(config_id),
            phase: "Starting...".to_string(),
            ..BackupProgress::default()
        };
    });
    Ok(())
}

/// Desktop look of [`CancelBackupButton`].
const CANCEL_BUTTON_DESKTOP_CLASS: &str = "px-3 py-1.5 rounded-lg text-xs font-medium border border-border text-text-secondary hover:bg-error-tint hover:text-error hover:border-error-border transition-all disabled:opacity-50";

/// Ask the backend to stop the running backup (D5); the engine then ends with
/// `BackupResult::Cancelled`, which the result panel shows. If no backup was
/// running (it may just have finished) an info toast says so; errors are shown
/// as an error toast. Shared by [`CancelBackupButton`] and the phone's
/// confirmed cancel, so both report the result the same way.
pub(crate) async fn cancel_running_backup() {
    match tauri_invoke_no_args::<bool>("cancel_backup_command").await {
        Ok(true) => {}
        Ok(false) => show_toast(ToastTone::Info, "No backup is running"),
        Err(e) => show_error_toast(format!("Couldn't cancel the backup: {}", e.user_message())),
    }
}

/// "Cancel backup" button for the live progress card (D5). Cancels at once
/// through [`cancel_running_backup`].
#[component]
pub(crate) fn CancelBackupButton(
    /// Classes of the button; the desktop look when not given.
    #[prop(optional)]
    class: Option<&'static str>,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let on_cancel = move |_| {
        busy.set(true);
        spawn_local(async move {
            cancel_running_backup().await;
            let _ = busy.try_set(false);
        });
    };
    view! {
        <button
            type="button"
            data-testid="cancel-backup-button"
            class=class.unwrap_or(CANCEL_BUTTON_DESKTOP_CLASS)
            disabled=move || busy.get()
            on:click=on_cancel
        >
            {move || if busy.get() { "Cancelling..." } else { "Cancel backup" }}
        </button>
    }
}

/// Colour and urgency of the result panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelTone {
    Success,
    Warning,
    Error,
}

/// What the backup progress area should show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PanelState {
    /// Nothing to show (idle, or the result was dismissed).
    Hidden,
    /// A backup is running: show live progress.
    Running,
    /// The last backup succeeded and found nothing new to upload.
    UpToDate,
    /// The last backup finished; show its result until dismissed.
    Outcome {
        tone: PanelTone,
        title: String,
        detail: String,
        /// The failure was an expired storage login: offer "Reconnect storage".
        auth_expired: bool,
    },
}

/// Decide what the backup progress area shows for `bp`. Pure, so it is unit-tested.
pub(crate) fn panel_state(bp: &BackupProgress) -> PanelState {
    if bp.is_running {
        return PanelState::Running;
    }
    let cleanup_note = if bp.cleaned_up_files > 0 {
        format!(
            " {} local files were removed after backup, as set in cleanup.",
            bp.cleaned_up_files
        )
    } else {
        String::new()
    };
    match &bp.outcome {
        None => PanelState::Hidden,
        Some(BackupOutcome::Succeeded) if bp.total_files == 0 => PanelState::UpToDate,
        Some(BackupOutcome::Succeeded) => PanelState::Outcome {
            tone: PanelTone::Success,
            // Same labels as `display_job_status`, so the panel and the reports agree.
            title: "Completed".to_string(),
            detail: format!(
                "All {} files were backed up.{}",
                bp.total_files, cleanup_note
            ),
            auth_expired: false,
        },
        Some(BackupOutcome::CompletedWithErrors { failed, total }) => PanelState::Outcome {
            tone: PanelTone::Warning,
            title: "Completed with errors".to_string(),
            detail: format!(
                "{failed} of {total} files couldn't be backed up. The others are safe. Open the report to see which files failed and why.{cleanup_note}"
            ),
            auth_expired: false,
        },
        Some(BackupOutcome::Failed(reason)) => PanelState::Outcome {
            tone: PanelTone::Error,
            title: "Backup failed".to_string(),
            detail: reason.clone(),
            auth_expired: reason.contains("Auth token expired"),
        },
        // D5: a cancel is the user's choice, so it is shown neutrally (warning
        // tone), with how much was saved before it stopped.
        Some(BackupOutcome::Cancelled) => PanelState::Outcome {
            tone: PanelTone::Warning,
            title: "Cancelled".to_string(),
            detail: format!(
                "Backup cancelled. {} of {} files were backed up before it stopped; the rest will be backed up next time.",
                bp.completed_files, bp.total_files
            ),
            auth_expired: false,
        },
    }
}

/// Card classes for each tone.
fn tone_classes(tone: PanelTone) -> (&'static str, &'static str) {
    match tone {
        PanelTone::Success => ("bg-success-tint border-success-tint", "text-success"),
        PanelTone::Warning => ("bg-warning-tint border-warning-border", "text-warning"),
        PanelTone::Error => ("bg-error-tint border-error-border", "text-error"),
    }
}

/// The result card with Dismiss and "View report" (and "Reconnect storage" for an
/// expired login). Renders nothing while a backup is running or when hidden.
#[component]
pub fn BackupOutcomePanel() -> impl IntoView {
    let Some((backup_progress, set_backup_progress)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("BackupOutcomePanel rendered without BackupProgressSignal");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("BackupOutcomePanel rendered without PhaseSignal");
        return ().into_any();
    };
    let settings_tab = use_context::<SettingsTabSignal>();

    let dismiss = move |_| {
        set_backup_progress.update(|bp| {
            bp.outcome = None;
            bp.cleaned_up_files = 0;
        })
    };

    (move || match panel_state(&backup_progress.get()) {
        PanelState::Hidden | PanelState::Running => ().into_any(),
        PanelState::UpToDate => view! {
            <div role="status" class="glass bg-surface border border-border rounded-2xl p-4 md:p-6 mb-6">
                <div class="flex items-center gap-3">
                    <div class="w-10 h-10 rounded-xl bg-success-tint flex items-center justify-center flex-shrink-0">
                        <svg class="w-5 h-5 text-success" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M22 11.08V12a10 10 0 11-5.93-9.14"/>
                            <polyline points="22 4 12 14.01 9 11.01"/>
                        </svg>
                    </div>
                    <div class="flex-1">
                        <span class="font-semibold">"All files are up to date"</span>
                        <p class="text-xs text-text-secondary">"No new or modified files found since the last backup."</p>
                    </div>
                    <button type="button" class="text-xs text-text-secondary hover:text-text-primary underline" on:click=dismiss>
                        "Dismiss"
                    </button>
                </div>
            </div>
        }
        .into_any(),
        PanelState::Outcome { tone, title, detail, auth_expired } => {
            let (card, text) = tone_classes(tone);
            let role = if tone == PanelTone::Success { "status" } else { "alert" };
            view! {
                <div
                    role=role
                    data-testid="backup-outcome-panel"
                    class=format!("glass border rounded-2xl p-4 md:p-6 mb-6 {card}")
                >
                    <p class=format!("font-semibold mb-1 {text}")>{title}</p>
                    <p class="text-sm text-text-secondary mb-3 break-words">{detail}</p>
                    <div class="flex flex-wrap gap-2">
                        {auth_expired.then(|| view! {
                            <button
                                type="button"
                                class="text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors"
                                on:click=move |_| {
                                    if let Some((_, set_tab)) = settings_tab {
                                        set_tab.set("infrastructure");
                                    }
                                    set_phase.set(AppPhase::Main(MainView::Settings));
                                }
                            >
                                "Reconnect storage"
                            </button>
                        })}
                        {(tone != PanelTone::Success).then(|| view! {
                            <button
                                type="button"
                                class="text-sm font-medium px-4 py-1.5 rounded-lg border border-border text-text-primary hover:bg-bg transition-colors"
                                on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                            >
                                "View report"
                            </button>
                        })}
                        <button
                            type="button"
                            class="text-sm px-4 py-1.5 rounded-lg text-text-secondary hover:text-text-primary transition-colors"
                            on:click=dismiss
                        >
                            "Dismiss"
                        </button>
                    </div>
                </div>
            }
            .into_any()
        }
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::backup::BackupResult;

    /// D5: a cancelled backup shows "Cancelled" with the files saved so far,
    /// never "Backup failed".
    #[test]
    fn cancelled_backup_is_not_shown_as_failure() {
        let bp = BackupProgress {
            outcome: Some(BackupOutcome::Cancelled),
            completed_files: 3,
            total_files: 10,
            ..BackupProgress::default()
        };
        match panel_state(&bp) {
            PanelState::Outcome {
                tone,
                title,
                detail,
                ..
            } => {
                assert_eq!(tone, PanelTone::Warning);
                assert_eq!(title, "Cancelled");
                assert!(detail.contains("3 of 10"));
            }
            other => panic!("expected an outcome, got {other:?}"),
        }
    }

    /// Progress after a run of `total` candidates where `failed` files failed.
    fn finished(total: usize, failed: usize) -> BackupProgress {
        let mut bp = BackupProgress {
            is_running: true,
            ..Default::default()
        };
        apply_backup_event(
            &mut bp,
            BackupResult::CandidatesFound {
                total_files: total,
                total_bytes: 100,
            },
        );
        for _ in 0..failed {
            apply_backup_event(
                &mut bp,
                BackupResult::FileFailed {
                    file_path: "a.txt".to_string(),
                    reason: "locked".to_string(),
                },
            );
        }
        apply_backup_event(
            &mut bp,
            BackupResult::Completed {
                total_files: total - failed,
                total_bytes: 100,
                uploaded_bytes: 100,
                deduplicated_bytes: 0,
            },
        );
        bp
    }

    /// A partial failure must stay visible, in amber, with the counts.
    #[test]
    fn completed_with_errors_is_visible_and_amber() {
        let bp = finished(10, 2);
        assert_eq!(
            bp.outcome,
            Some(BackupOutcome::CompletedWithErrors {
                failed: 2,
                total: 10
            })
        );
        match panel_state(&bp) {
            PanelState::Outcome { tone, detail, .. } => {
                assert_eq!(tone, PanelTone::Warning);
                assert!(detail.starts_with("2 of 10 files"), "{detail}");
            }
            other => panic!("expected an outcome panel, got {other:?}"),
        }
    }

    /// The old bug: CleanupCompleted rewrote the phase and the panel vanished.
    /// The outcome must survive a cleanup event, which only adds a note.
    #[test]
    fn cleanup_after_completion_keeps_outcome() {
        let mut bp = finished(3, 0);
        apply_backup_event(
            &mut bp,
            BackupResult::CleanupCompleted {
                files_deleted: 2,
                bytes_freed: 10,
            },
        );
        assert_eq!(bp.outcome, Some(BackupOutcome::Succeeded));
        match panel_state(&bp) {
            PanelState::Outcome { tone, detail, .. } => {
                assert_eq!(tone, PanelTone::Success);
                assert!(detail.contains("2 local files were removed"), "{detail}");
            }
            other => panic!("expected an outcome panel, got {other:?}"),
        }
    }

    /// A job failure shows red with the engine's reason; an expired storage login
    /// also offers Reconnect.
    #[test]
    fn failure_is_red_and_flags_expired_login() {
        let mut bp = BackupProgress {
            is_running: true,
            ..Default::default()
        };
        apply_backup_event(
            &mut bp,
            BackupResult::Failed {
                reason: "Auth token expired for storage 123".to_string(),
                file_path: None,
            },
        );
        assert_eq!(
            panel_state(&bp),
            PanelState::Outcome {
                tone: PanelTone::Error,
                title: "Backup failed".to_string(),
                detail: "Auth token expired for storage 123".to_string(),
                auth_expired: true,
            }
        );
    }

    /// Running shows progress; nothing to upload shows "up to date"; idle and
    /// dismissed show nothing. A new run clears the previous outcome.
    #[test]
    fn running_up_to_date_and_hidden() {
        let running = BackupProgress {
            is_running: true,
            ..Default::default()
        };
        assert_eq!(panel_state(&running), PanelState::Running);
        assert_eq!(panel_state(&finished(0, 0)), PanelState::UpToDate);
        assert_eq!(panel_state(&BackupProgress::default()), PanelState::Hidden);

        let mut next = finished(3, 1);
        apply_backup_event(
            &mut next,
            BackupResult::ConfigLoaded {
                config_id: uuid::Uuid::nil(),
                storage_id: uuid::Uuid::nil(),
            },
        );
        assert_eq!(
            next.outcome, None,
            "a new run starts without the old result"
        );
        assert_eq!(
            next.failed_files, 0,
            "old failures must not count in the next run"
        );
    }
}
