//! Interrupted restore (wireframe 20): resume or discard a restore that
//! stopped before it finished.
//!
//! The job comes from `check_interrupted_restore`, the text and the discard
//! question from the desktop banner (`interrupted_restore_banner`), so both
//! apps describe it the same way. When the last run stopped because the
//! picked folder can't be written any more (after a reinstall, or a moved
//! folder), the screen asks for the folder again and says why; resume can
//! only continue in the same folder, so a different pick is refused with a
//! reason.

use api_types::restore_job::InterruptedRestoreSummary;
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::common::{tauri_invoke, tauri_invoke_no_args};
use crate::components::main_layout::file_browser_model::restore_progress_label;
use crate::components::main_layout::interrupted_restore_banner::{
    discard_confirm_message, interrupted_restore_message,
};
use crate::mobile::copy::{
    INTERRUPTED_RESTORE_TITLE, RESTORE_CHOOSE_FOLDER, RESTORE_DISCARD, RESTORE_DISCARD_TITLE,
    RESTORE_FOLDER_LOST_DETAIL, RESTORE_FOLDER_LOST_TITLE, RESTORE_NOTHING_INTERRUPTED,
    RESTORE_RESUME, RESTORE_RESUMING,
};
use crate::mobile::flow::FlowError;
use crate::mobile::nav::Route;
use crate::mobile::restore_model::{folder_access_lost, is_same_folder, pick_same_folder_message};
use crate::mobile::shell::{MobileNav, PhoneConfirmSheet};
use crate::state::{LoadState, RestoreProgress, RestoreProgressSignal};

/// Progress state right after a resume was accepted: running, "Resuming...",
/// with the pending files as the total. Same as the desktop banner.
fn resumed_progress(summary: &InterruptedRestoreSummary) -> RestoreProgress {
    RestoreProgress {
        is_running: true,
        phase: "Resuming...".to_string(),
        total_files: summary.pending_files,
        ..RestoreProgress::default()
    }
}

/// What a picked folder means for a restore that lost its folder: resume
/// when it is the same folder, otherwise the reason it can't be used.
fn check_repicked_folder(picked: &str, summary: &InterruptedRestoreSummary) -> Result<(), String> {
    if is_same_folder(picked, summary.destination_prefix.as_deref()) {
        Ok(())
    } else {
        Err(pick_same_folder_message(
            summary.destination_prefix.as_deref(),
        ))
    }
}

/// Interrupted restore screen (wireframe 20).
#[component]
pub fn InterruptedRestoreScreen() -> impl IntoView {
    let (Some((restore_progress, set_restore_progress)), Some(nav)) = (
        use_context::<RestoreProgressSignal>(),
        use_context::<MobileNav>(),
    ) else {
        leptos::logging::error!("InterruptedRestoreScreen: context missing");
        return ().into_any();
    };

    let found: RwSignal<LoadState<Option<InterruptedRestoreSummary>>> =
        RwSignal::new(LoadState::Loading);
    let load_interrupted = move || {
        found.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<Option<InterruptedRestoreSummary>>(
                "check_interrupted_restore",
            )
            .await
            .map_err(|e| {
                format!(
                    "Couldn't check for an unfinished restore. {}",
                    e.user_message()
                )
            });
            let _ = found.try_set(LoadState::from_result(result));
        });
    };
    load_interrupted();

    let busy = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let confirm_discard = RwSignal::new(false);

    let resume = move |summary: InterruptedRestoreSummary| {
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match tauri_invoke::<_, ()>("resume_restore_command", "job_id", summary.job_id).await {
                Ok(()) => {
                    set_restore_progress.set(resumed_progress(&summary));
                    let _ = found.try_set(LoadState::Ready(None));
                    nav.push(Route::RestoreProgress);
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

    // Lost folder: pick it again; only the same folder resumes.
    let repick = move |summary: InterruptedRestoreSummary| {
        error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                Ok(Some(picked)) => match check_repicked_folder(&picked, &summary) {
                    Ok(()) => resume(summary),
                    Err(reason) => {
                        let _ = error.try_set(Some(reason));
                    }
                },
                Ok(None) => {}
                Err(e) => {
                    let _ = error.try_set(Some(format!(
                        "Couldn't open the folder picker. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    // Runs only after the user confirmed the discard sheet.
    let discard = Callback::new(move |()| {
        let Some(summary) = found.with_untracked(|f| f.ready().cloned().flatten()) else {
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
                    let _ = found.try_set(LoadState::Ready(None));
                    // The job can no longer be resumed: drop the "you can
                    // resume it" outcome, as the desktop banner does.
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

    let summary_view = move |summary: InterruptedRestoreSummary| {
        let reason = restore_progress.with_untracked(|rp| {
            rp.outcome
                .as_ref()
                .and_then(|o| o.reason().map(str::to_string))
        });
        let lost = folder_access_lost(&summary, reason.as_deref());
        let message = interrupted_restore_message(&summary);
        let primary = if lost {
            let summary = summary.clone();
            view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-restore-repick"
                    disabled=move || busy.get()
                    on:click=move |_| repick(summary.clone())
                >
                    {RESTORE_CHOOSE_FOLDER}
                </button>
            }
            .into_any()
        } else {
            let summary = summary.clone();
            view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-restore-resume"
                    disabled=move || busy.get()
                    on:click=move |_| resume(summary.clone())
                >
                    {move || if busy.get() { RESTORE_RESUMING } else { RESTORE_RESUME }}
                </button>
            }
            .into_any()
        };
        view! {
            <div class="mob-card mob-home-warning" role="status" data-testid="mobile-interrupted-restore">
                {lost.then(|| view! {
                    <p class="mob-card-title">{RESTORE_FOLDER_LOST_TITLE}</p>
                    <p>{RESTORE_FOLDER_LOST_DETAIL}</p>
                })}
                <p>{message}</p>
                {reason.map(|r| view! { <p class="mob-hint">{r}</p> })}
            </div>
            {move || error.get().map(|e| view! { <FlowError message=e /> })}
            {primary}
            <button
                type="button"
                class="mob-btn mob-btn-secondary"
                data-testid="mobile-restore-discard"
                disabled=move || busy.get()
                on:click=move |_| confirm_discard.set(true)
            >
                {RESTORE_DISCARD}
            </button>
        }
    };

    let body = move || {
        if restore_progress.with(|rp| rp.is_running) {
            let label = restore_progress
                .with(restore_progress_label)
                .unwrap_or_default();
            return view! {
                <button
                    type="button"
                    class="mob-card mob-choice"
                    on:click=move |_| nav.push(Route::RestoreProgress)
                >
                    <span class="mob-card-title">{label}</span>
                </button>
            }
            .into_any();
        }
        match found.get() {
            LoadState::Loading => view! {
                <div class="mob-skeleton-card" aria-busy="true">
                    <span class="mob-skeleton-line"></span>
                </div>
            }
            .into_any(),
            LoadState::Failed(message) => view! {
                <FlowError message=message on_retry=Callback::new(move |()| load_interrupted()) />
            }
            .into_any(),
            LoadState::Ready(None) => view! {
                <p class="mob-empty-detail" data-testid="mobile-restore-nothing">{RESTORE_NOTHING_INTERRUPTED}</p>
            }
            .into_any(),
            LoadState::Ready(Some(summary)) => summary_view(summary).into_any(),
        }
    };

    let discard_sheet = move || {
        let summary = found.with(|f| f.ready().cloned().flatten())?;
        confirm_discard.get().then(|| {
            view! {
                <PhoneConfirmSheet
                    title=RESTORE_DISCARD_TITLE
                    body=discard_confirm_message(&summary)
                    confirm_label=RESTORE_DISCARD
                    destructive=true
                    busy=busy
                    on_confirm=discard
                    on_cancel=Callback::new(move |()| confirm_discard.set(false))
                />
            }
        })
    };

    view! {
        <section class="mob-screen" data-testid="mobile-interrupted-restore-screen">
            <ScreenHeader title=INTERRUPTED_RESTORE_TITLE can_go_back=true />
            <div class="mob-content">{body}</div>
            {discard_sheet}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn summary(prefix: Option<&str>) -> InterruptedRestoreSummary {
        InterruptedRestoreSummary {
            job_id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            destination_type: "custom_path".into(),
            destination_prefix: prefix.map(str::to_string),
            pending_files: 7,
            pending_bytes: 1024,
            started_at: chrono::Utc::now(),
        }
    }

    /// A resumed restore shows as running with the pending files as total,
    /// like the desktop banner.
    #[test]
    fn resume_starts_running_with_pending_total() {
        let rp = resumed_progress(&summary(None));
        assert!(rp.is_running);
        assert_eq!(rp.total_files, 7);
        assert_eq!(rp.phase, "Resuming...");
        assert_eq!(rp.outcome, None);
    }

    /// Picking the same folder (trailing slash or not) resumes; another
    /// folder is refused with a message naming the right one.
    #[test]
    fn only_the_same_folder_resumes() {
        let s = summary(Some("/storage/emulated/0/Restored"));
        assert_eq!(
            check_repicked_folder("/storage/emulated/0/Restored/", &s),
            Ok(())
        );
        let err = check_repicked_folder("/storage/emulated/0/Other", &s).unwrap_err();
        assert!(err.contains("/storage/emulated/0/Restored"), "{err}");
        // No recorded folder: nothing can match, and the message still guides.
        assert!(check_repicked_folder("/x", &summary(None)).is_err());
    }
}
