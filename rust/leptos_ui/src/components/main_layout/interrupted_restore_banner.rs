//! "Resume interrupted restore?" prompt.
//!
//! A restore stopped by closing the app or losing the connection is left 'interrupted'
//! on the server, as is one the user cancelled (D5) or one stopped by a network,
//! storage or sign-in error (D6). This banner asks the user whether to finish it
//! (only the files not yet restored), view its report, or discard it (after a
//! confirmation). Hidden while any restore is running.

use api_types::restore_job::InterruptedRestoreSummary;
use leptos::prelude::*;
use shared_ui::dialog::ConfirmDialog;
use shared_ui::display::{ErrorAlert, LoadError};
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{format_bytes, tauri_invoke, tauri_invoke_no_args};
use crate::state::*;

/// Where the banner's "View report" goes: the Backup page's Restore reports
/// tab, where this interrupted restore's report is listed.
const VIEW_REPORT_TARGET: MainView = MainView::RestoreReports;

/// The banner's sentence, e.g. "A restore was interrupted: 3 files (1.2 GB) left to restore."
///
/// Pure so the wording (including the singular) is unit-tested.
pub fn interrupted_restore_message(summary: &InterruptedRestoreSummary) -> String {
    let files = if summary.pending_files == 1 {
        "1 file".to_string()
    } else {
        format!("{} files", summary.pending_files)
    };
    format!(
        "A restore was interrupted: {files} ({}) left to restore.",
        format_bytes(summary.pending_bytes.max(0) as u64)
    )
}

/// Body of the "Discard interrupted restore?" confirmation (D8 / UX-SAFE-06b).
///
/// Pure so the wording is unit-tested. It says what is lost (the files not yet
/// restored), what is kept (files already restored, the backup itself) and that
/// it can't be resumed afterwards.
pub fn discard_confirm_message(summary: &InterruptedRestoreSummary) -> String {
    let files = if summary.pending_files == 1 {
        "1 file that hasn't".to_string()
    } else {
        format!("{} files that haven't", summary.pending_files)
    };
    format!(
        "The {files} been restored yet won't be restored, and this restore can't be \
         resumed later. Files already restored stay where they are, and your backup \
         is not changed."
    )
}

/// Whether the restore just ended in a way that leaves an interrupted job on the
/// server (D5 cancel, D6 interrupted), so the banner must re-check and appear.
fn ended_resumable(rp: &RestoreProgress) -> bool {
    !rp.is_running
        && rp
            .outcome
            .as_ref()
            .is_some_and(RestoreOutcome::is_resumable)
}

/// Offers Resume, View report and Discard for an interrupted restore on this
/// device. Checks on mount and again whenever a restore ends cancelled or
/// interrupted, so the banner appears right after that happens. Hidden while any
/// restore is running.
#[component]
pub fn InterruptedRestoreBanner() -> impl IntoView {
    let Some((restore_progress, set_restore_progress)) = use_context::<RestoreProgressSignal>()
    else {
        leptos::logging::error!("InterruptedRestoreBanner: RestoreProgressSignal context missing");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("InterruptedRestoreBanner: PhaseSignal context missing");
        return ().into_any();
    };
    let interrupted = RwSignal::new(None::<InterruptedRestoreSummary>);
    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    // A failed check is shown with Retry instead of silently hiding the banner.
    let check_error = RwSignal::new(None::<String>);
    let confirm_discard = RwSignal::new(false);

    // Ask the backend whether this device has an interrupted restore.
    let check = move || {
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<InterruptedRestoreSummary>>(
                "check_interrupted_restore",
            )
            .await
            {
                Ok(found) => {
                    let _ = check_error.try_set(None);
                    let _ = interrupted.try_set(found);
                }
                Err(e) => {
                    leptos::logging::error!("Interrupted restore check failed: {}", e);
                    let _ = check_error.try_set(Some(format!(
                        "Couldn't check for an unfinished restore. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    // Re-check on mount and each time a restore ends cancelled/interrupted (D5, D6).
    let ended = Memo::new(move |_| restore_progress.with(ended_resumable));
    Effect::new(move |prev: Option<bool>| {
        let now = ended.get();
        if prev.is_none() || (now && prev != Some(true)) {
            check();
        }
        now
    });

    let resume = move |_| {
        let Some(summary) = interrupted.get_untracked() else {
            return;
        };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match tauri_invoke::<_, ()>("resume_restore_command", "job_id", summary.job_id).await {
                Ok(()) => {
                    let _ = set_restore_progress.try_update(|rp| {
                        *rp = RestoreProgress {
                            is_running: true,
                            phase: "Resuming...".to_string(),
                            total_files: summary.pending_files,
                            ..RestoreProgress::default()
                        };
                    });
                    let _ = interrupted.try_set(None);
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "Couldn't resume the restore. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    // Runs only after the user confirmed the discard dialog.
    let discard = Callback::new(move |()| {
        let Some(summary) = interrupted.get_untracked() else {
            confirm_discard.set(false);
            return;
        };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match tauri_invoke::<_, ()>(
                "discard_interrupted_restore_command",
                "job_id",
                summary.job_id,
            )
            .await
            {
                Ok(()) => {
                    let _ = interrupted.try_set(None);
                    // The job can no longer be resumed, so drop a "you can resume
                    // it" outcome left by the last restore.
                    let _ = set_restore_progress.try_update(|rp| {
                        if !rp.is_running {
                            *rp = RestoreProgress::default();
                        }
                    });
                }
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "Couldn't discard the restore. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = busy.try_set(false);
            let _ = confirm_discard.try_set(false);
        });
    });

    // Restore reports live under Backup > Restore reports: open that tab.
    let view_report = move |_| set_phase.set(AppPhase::Main(VIEW_REPORT_TARGET));

    (move || {
        if restore_progress.with(|rp| rp.is_running) {
            return ().into_any();
        }
        if let Some(message) = check_error.get() {
            return view! { <LoadError message=message on_retry=Callback::new(move |()| check()) /> }
                .into_any();
        }
        let Some(summary) = interrupted.get() else {
            return ().into_any();
        };
        let confirm_body = discard_confirm_message(&summary);
        view! {
            <div
                class="flex flex-col gap-2 bg-warning-tint border border-warning-border rounded-xl p-3 mb-4"
                data-testid="interrupted-restore-banner"
            >
                <div class="flex flex-wrap items-center justify-between gap-3">
                    <span class="text-sm font-medium">{interrupted_restore_message(&summary)}</span>
                    <div class="flex items-center gap-2 flex-shrink-0">
                        <button
                            type="button"
                            class="px-3 py-1 text-sm rounded-lg bg-accent text-white disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=resume
                        >
                            "Resume"
                        </button>
                        <button
                            type="button"
                            class="px-3 py-1 text-sm rounded-lg border border-border text-text-secondary hover:text-text-primary disabled:opacity-50"
                            on:click=view_report
                        >
                            "View report"
                        </button>
                        <button
                            type="button"
                            class="px-3 py-1 text-sm rounded-lg border border-border text-text-secondary hover:text-text-primary disabled:opacity-50"
                            disabled=move || busy.get()
                            on:click=move |_| confirm_discard.set(true)
                        >
                            "Discard"
                        </button>
                    </div>
                </div>
                {move || error.get().map(|e| view! { <ErrorAlert message=e class="mb-0" /> })}
                {move || confirm_discard.get().then(|| {
                    let body = confirm_body.clone();
                    view! {
                        <ConfirmDialog
                            title="Discard interrupted restore?"
                            body=body
                            confirm_label="Discard"
                            destructive=true
                            busy=busy
                            on_confirm=discard
                            on_cancel=Callback::new(move |()| confirm_discard.set(false))
                        />
                    }
                })}
            </div>
        }
        .into_any()
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::components::main_layout::backup_view::BackupTab;

    /// "View report" on an interrupted restore must land on the Restore
    /// reports tab, not on the backup report list (UI-TABS-1 deep link).
    #[test]
    fn view_report_lands_on_restore_reports_tab() {
        assert_eq!(
            BackupTab::for_view(VIEW_REPORT_TARGET),
            BackupTab::RestoreReports
        );
    }

    /// A summary with the given counts; other fields don't affect the message.
    fn summary(pending_files: usize, pending_bytes: i64) -> InterruptedRestoreSummary {
        InterruptedRestoreSummary {
            job_id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            destination_type: "original_path".into(),
            destination_prefix: None,
            pending_files,
            pending_bytes,
            started_at: Utc::now(),
        }
    }

    /// Plural files and a formatted size.
    #[test]
    fn message_lists_files_and_size() {
        let msg = interrupted_restore_message(&summary(3, 2048));
        assert!(
            msg.starts_with("A restore was interrupted: 3 files ("),
            "{msg}"
        );
        assert!(msg.contains(&format_bytes(2048)), "{msg}");
    }

    /// One file reads "1 file", not "1 files".
    #[test]
    fn message_uses_singular_for_one_file() {
        assert!(interrupted_restore_message(&summary(1, 10)).contains(": 1 file ("));
    }
    /// The discard confirmation names how many files will not be restored and
    /// reassures that the backup and already-restored files are untouched.
    #[test]
    fn discard_message_names_pending_files_and_what_is_kept() {
        let msg = discard_confirm_message(&summary(4, 100));
        assert!(
            msg.starts_with("The 4 files that haven't been restored"),
            "{msg}"
        );
        assert!(msg.contains("can't be resumed"), "{msg}");
        assert!(msg.contains("backup is not changed"), "{msg}");
    }

    /// One pending file reads "1 file that hasn't", not "1 files that haven't".
    #[test]
    fn discard_message_uses_singular_for_one_file() {
        let msg = discard_confirm_message(&summary(1, 10));
        assert!(
            msg.starts_with("The 1 file that hasn't been restored"),
            "{msg}"
        );
    }

    /// The banner re-checks after a restore ends cancelled or interrupted (both
    /// leave a resumable job), but not after success, failure, or while running.
    #[test]
    fn ended_resumable_only_for_cancelled_or_interrupted_and_not_running() {
        let with = |outcome: Option<RestoreOutcome>, running: bool| RestoreProgress {
            outcome,
            is_running: running,
            ..RestoreProgress::default()
        };
        assert!(ended_resumable(&with(
            Some(RestoreOutcome::Cancelled),
            false
        )));
        assert!(ended_resumable(&with(
            Some(RestoreOutcome::Interrupted("network".into())),
            false
        )));
        assert!(!ended_resumable(&with(
            Some(RestoreOutcome::Succeeded),
            false
        )));
        assert!(!ended_resumable(&with(
            Some(RestoreOutcome::Failed("integrity".into())),
            false
        )));
        assert!(!ended_resumable(&with(None, false)));
        // A new restore already running: nothing to re-check yet.
        assert!(!ended_resumable(&with(
            Some(RestoreOutcome::Cancelled),
            true
        )));
    }
}
