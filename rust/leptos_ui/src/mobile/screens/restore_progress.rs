//! Restore progress (wireframe 19) and the Files tab's restore banner.
//!
//! The progress comes from the shared `RestoreProgressSignal`, which the
//! app-wide `restore-progress` listener keeps up to date, so the phone shows
//! the same state as the desktop banner. Cancel goes through the desktop's
//! shared request. When a restore succeeds, its files are offered with Open
//! (`open_restored_file`) and Share (`share_file`), and the restore folder
//! with "Open in Files" (iOS) / "Show in Downloads" (Android) through
//! `show_restore_folder`, when every file is in that folder
//! (`restore_model::can_open_restore_folder` and `can_share_restored_file`).
//! On Android, a restore that wrote into a photo or video folder also says
//! the files will show up in the gallery apps (the app hands them to the
//! media scanner after the restore; `restore_model::restored_into_media_folder`).

use api_types::restore_job::{
    DecryptedRestoreJobDetailResponse, GetLatestRestoreJobResponse, GetRestoreJobDetailRequest,
};
use chrono::{DateTime, Utc};
use leptos::prelude::*;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use super::home::MobileProgressBar;
use crate::components::common::{
    TauriClientError, tauri_invoke, tauri_invoke_no_args, tauri_invoke_with_args,
};
use crate::components::main_layout::backup_report_model::OpenRestoredFileArgs;
use crate::components::main_layout::file_browser_model::request_cancel_restore;
use crate::mobile::copy::{
    RESTORE_CANCEL, RESTORE_DONE, RESTORE_FILES_HEAD, RESTORE_KEEP_OPEN,
    RESTORE_MEDIA_GALLERY_NOTE, RESTORE_NONE, RESTORE_OPEN_FILE, RESTORE_OVERALL,
    RESTORE_PROGRESS_TITLE, RESTORE_RESUME_OR_DISCARD, RESTORE_SHARE_FILE, friendly_location,
};
use crate::mobile::flow::FlowError;
use crate::mobile::history;
use crate::mobile::nav::Route;
use crate::mobile::path_label::{PathKind, PathLabel};
use crate::mobile::restore_model::{
    PhonePlatform, can_open_restore_folder, can_share_restored_file, containing_folder,
    is_this_restore, open_failed_message, openable_files, phone_restore_progress_label,
    restore_file_counts, restore_folder_label, restored_into_media_folder, restored_paths,
};
use crate::mobile::shell::MobileNav;
use crate::state::{
    LoadState, RestoreOutcome, RestoreProgress, RestoreProgressSignal, SessionSignal,
};

/// A restored file the user can open: its name, where it was written and
/// how the job wrote it (`open_restored_file` needs both).
#[derive(Debug, Clone, PartialEq)]
struct OpenableFile {
    name: String,
    path: String,
    destination_type: String,
}

/// The restore that just finished on this phone, as the result card needs
/// it: the files offered with Open, and whether any restored file went into
/// a photo or video folder (the gallery sentence; it looks at every file,
/// not only the listed ones).
#[derive(Debug, Clone, Default, PartialEq)]
struct RestoredFiles {
    files: Vec<OpenableFile>,
    into_media_folder: bool,
}

/// The files of the restore that just finished on this phone, for Open.
///
/// The latest restore job is account-wide, so it is only used when
/// [`is_this_restore`] says it is this phone's restore; otherwise the list
/// is empty (the report on desktop or screen 27 still has every file).
async fn load_restored_files(
    finished_at: Option<DateTime<Utc>>,
    platform: PhonePlatform,
) -> Result<RestoredFiles, String> {
    async {
        let latest =
            tauri_invoke_no_args::<GetLatestRestoreJobResponse>("get_latest_restore_job").await?;
        let Some(job) = latest.job.filter(|job| is_this_restore(job, finished_at)) else {
            return Ok(RestoredFiles::default());
        };
        let detail = tauri_invoke::<_, DecryptedRestoreJobDetailResponse>(
            "get_restore_job_detail",
            "request",
            GetRestoreJobDetailRequest { id: job.id },
        )
        .await?;
        let destination_type = detail.job.destination_type.clone();
        let into_media_folder = restored_into_media_folder(
            platform,
            &destination_type,
            &restored_paths(&detail.job.files),
        );
        let files = openable_files(&detail.job.files)
            .into_iter()
            .map(|(name, path)| OpenableFile {
                name,
                path,
                destination_type: destination_type.clone(),
            })
            .collect();
        Ok::<_, TauriClientError>(RestoredFiles {
            files,
            into_media_folder,
        })
    }
    .await
    // proposed copy
    .map_err(|e| format!("Couldn't load the restored files. {}", e.user_message()))
}

/// The CloudLess restore folder (`default_restore_dir`), for deciding
/// whether the folder button applies. A failure hides the button and is
/// logged: the files can still be opened and shared one by one.
async fn load_restore_dir() -> Option<String> {
    match tauri_invoke_no_args::<String>("default_restore_dir").await {
        Ok(dir) => Some(dir),
        Err(e) => {
            leptos::logging::warn!("default_restore_dir failed: {}", e);
            None
        }
    }
}

/// "12 of 40 files" under the bar, or `None` until the engine has reported
/// the total (never "0 of 0"); see `restore_model::restore_file_counts`.
fn running_counts(rp: &RestoreProgress) -> Option<String> {
    restore_file_counts(rp)
}

/// What Done does: a finished success is cleared (it was seen here); a
/// restore that stopped keeps its outcome, because screen 20 reads the
/// reason to tell a lost folder apart. Running restores are never touched.
fn clear_on_done(rp: &mut RestoreProgress) {
    if !rp.is_running && rp.outcome == Some(RestoreOutcome::Succeeded) {
        *rp = RestoreProgress::default();
    }
}

/// Classes of the folder button and of Done on a finished restore, as
/// `(folder, done)`. Wireframe 19 makes "Open in Files" (iOS) / "Show in
/// Downloads" (Android) the primary action; per-file Open and Share stay
/// secondary. When the folder button is not shown (a file outside the restore
/// folder, or not a phone), Done is the only, and primary, action. One primary
/// button per screen either way.
pub(crate) fn completion_button_classes(folder_shown: bool) -> (&'static str, &'static str) {
    if folder_shown {
        ("mob-btn mob-btn-primary", "mob-btn mob-btn-secondary")
    } else {
        ("mob-btn mob-btn-secondary", "mob-btn mob-btn-primary")
    }
}

/// Restore progress screen (wireframe 19).
#[component]
pub fn RestoreProgressScreen() -> impl IntoView {
    let (Some((restore_progress, set_restore_progress)), Some((session, _)), Some(nav)) = (
        use_context::<RestoreProgressSignal>(),
        use_context::<SessionSignal>(),
        use_context::<MobileNav>(),
    ) else {
        leptos::logging::error!("RestoreProgressScreen: context missing");
        return ().into_any();
    };
    let platform = PhonePlatform::from_name(&session.with_untracked(|s| s.device_platform.clone()));
    let cancelling = RwSignal::new(false);
    // A stopped restore can't be cancelled any more.
    Effect::new(move |_| {
        if !restore_progress.with(|rp| rp.is_running) {
            cancelling.set(false);
        }
    });

    let restored: RwSignal<LoadState<Vec<OpenableFile>>> = RwSignal::new(LoadState::Loading);
    let restore_dir = RwSignal::new(None::<String>);
    let into_media_folder = RwSignal::new(false);
    let load_restored = move || {
        restored.set(LoadState::Loading);
        into_media_folder.set(false);
        let finished_at = restore_progress.with_untracked(|rp| rp.finished_at);
        spawn_local(async move {
            let result = load_restored_files(finished_at, platform).await;
            let files = result.map(|r| {
                let _ = into_media_folder.try_set(r.into_media_folder);
                r.files
            });
            let _ = restored.try_set(LoadState::from_result(files));
        });
        if restore_folder_label(platform).is_some() && restore_dir.get_untracked().is_none() {
            spawn_local(async move {
                let dir = load_restore_dir().await;
                let _ = restore_dir.try_set(dir);
            });
        }
    };
    // Load the files once per successful finish.
    let succeeded_at = Memo::new(move |_| {
        restore_progress.with(|rp| {
            (!rp.is_running && rp.outcome == Some(RestoreOutcome::Succeeded))
                .then_some(rp.finished_at)
                .flatten()
        })
    });
    Effect::new(move |_| {
        if succeeded_at.get().is_some() {
            load_restored();
        }
    });

    let open_error = RwSignal::new(None::<String>);
    let open_file = move |file: OpenableFile| {
        open_error.set(None);
        spawn_local(async move {
            let args = OpenRestoredFileArgs {
                destination_type: file.destination_type.clone(),
                destination_storage_id: None,
                destination_path: file.path.clone(),
            };
            if let Err(e) = tauri_invoke_with_args::<_, ()>("open_restored_file", &args).await {
                leptos::logging::warn!("open_restored_file failed: {}", e);
                let _ = open_error.try_set(Some(open_failed_message(&friendly_location(
                    containing_folder(&file.path),
                    platform,
                ))));
            }
        });
    };

    // Share and the folder button: the plugin's message is shown as is (it
    // already says what went wrong in plain words).
    let action_error = RwSignal::new(None::<String>);
    let share_file = move |path: String| {
        action_error.set(None);
        spawn_local(async move {
            if let Err(e) = tauri_invoke::<_, ()>("share_file", "path", path).await {
                leptos::logging::warn!("share_file failed: {}", e);
                let _ = action_error.try_set(Some(e.user_message().to_string()));
            }
        });
    };
    let show_folder = move || {
        action_error.set(None);
        spawn_local(async move {
            if let Err(e) = tauri_invoke_no_args::<()>("show_restore_folder").await {
                leptos::logging::warn!("show_restore_folder failed: {}", e);
                let _ = action_error.try_set(Some(e.user_message().to_string()));
            }
        });
    };
    // The folder button's label, when every listed file is in the restore
    // folder; `None` hides it.
    let folder_label = Memo::new(move |_| {
        let label = restore_folder_label(platform)?;
        let dir = restore_dir.get()?;
        let fits = restored.with(|state| {
            state.ready().is_some_and(|files| {
                let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
                can_open_restore_folder(platform, &dir, &paths)
            })
        });
        fits.then_some(label)
    });
    let folder_button = move || {
        folder_label.get().map(|label| {
            view! {
                <button
                    type="button"
                    class=completion_button_classes(true).0
                    data-testid="mobile-restore-show-folder"
                    on:click=move |_| show_folder()
                >
                    {label}
                </button>
            }
        })
    };

    let running_view = move || {
        view! {
            <div class="mob-card" data-testid="mobile-restore-running">
                <p class="mob-card-title" role="status">
                    {move || restore_progress.with(phone_restore_progress_label).unwrap_or_default()}
                </p>
                <p class="mob-hint">{RESTORE_OVERALL}</p>
                <MobileProgressBar
                    value=Signal::derive(move || restore_progress.with(RestoreProgress::overall_percent))
                    label="Restore progress"
                />
                {move || restore_progress.with(running_counts).map(|t| view! { <p class="mob-hint">{t}</p> })}
                {move || {
                    let current = restore_progress.with(|rp| rp.current_file.clone());
                    (!current.is_empty()).then(|| view! { <p class="mob-hint mob-ellipsis">{current}</p> })
                }}
            </div>
            <p class="mob-footnote">{RESTORE_KEEP_OPEN}</p>
            <button
                type="button"
                class="mob-btn mob-btn-secondary"
                data-testid="mobile-restore-cancel"
                disabled=move || cancelling.get()
                on:click=move |_| spawn_local(request_cancel_restore(cancelling))
            >
                {RESTORE_CANCEL}
            </button>
        }
    };

    let restored_list = move || {
        match restored.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true">
                <span class="mob-skeleton-line"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |()| load_restored()) /> }
                .into_any()
        }
        LoadState::Ready(files) if files.is_empty() => ().into_any(),
        LoadState::Ready(files) => view! {
            <h2 class="mob-list-head">{RESTORE_FILES_HEAD}</h2>
            <div class="mob-list" data-testid="mobile-restore-files">
                {files
                    .into_iter()
                    .map(|file| {
                        let name = file.name.clone();
                        // Display only; Open and Share still use the real path.
                        let path = file.path.clone();
                        let share = can_share_restored_file(platform, &file.destination_type)
                            .then(|| {
                                let path = file.path.clone();
                                view! {
                                    <button
                                        type="button"
                                        class="mob-btn mob-btn-secondary"
                                        data-testid="mobile-restore-share"
                                        on:click=move |_| share_file(path.clone())
                                    >
                                        {RESTORE_SHARE_FILE}
                                    </button>
                                }
                            });
                        view! {
                            <div class="mob-row mob-row-tall mob-restore-file" data-testid="mobile-restore-file">
                                <span class="mob-row-text">
                                    <span class="mob-row-label mob-wrap">{name.clone()}</span>
                                    <PathLabel path=path name=name kind=PathKind::File platform=platform />
                                </span>
                                <span class="mob-restore-file-actions">
                                    <button
                                        type="button"
                                        class="mob-btn mob-btn-secondary"
                                        on:click=move |_| open_file(file.clone())
                                    >
                                        {RESTORE_OPEN_FILE}
                                    </button>
                                    {share}
                                </span>
                            </div>
                        }
                    })
                    .collect_view()}
            </div>
        }
        .into_any(),
    }
    };

    let finished_view = move || {
        let outcome = restore_progress.with(|rp| rp.outcome.clone());
        let resumable = outcome.as_ref().is_some_and(RestoreOutcome::is_resumable);
        let succeeded = outcome == Some(RestoreOutcome::Succeeded);
        let tone = if succeeded {
            "mob-status"
        } else {
            "mob-status mob-status-warning"
        };
        view! {
            <p class=tone role="status" data-testid="mobile-restore-result">
                {move || restore_progress.with(phone_restore_progress_label).unwrap_or_default()}
            </p>
            {succeeded.then(|| view! {
                {move || into_media_folder.get().then(|| view! {
                    <p class="mob-hint" data-testid="mobile-restore-gallery-note">{RESTORE_MEDIA_GALLERY_NOTE}</p>
                })}
                {restored_list}
                {move || open_error.get().map(|e| view! { <FlowError message=e /> })}
                {move || action_error.get().map(|e| view! { <FlowError message=e /> })}
                {folder_button}
            })}
            {resumable.then(|| view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-restore-interrupted"
                    on:click=move |_| nav.push(Route::InterruptedRestore)
                >
                    {RESTORE_RESUME_OR_DISCARD}
                </button>
            })}
            <button
                type="button"
                class=move || {
                    let folder_shown = succeeded && folder_label.with(Option::is_some);
                    completion_button_classes(folder_shown).1
                }
                data-testid="mobile-restore-done"
                on:click=move |_| {
                    set_restore_progress.update(clear_on_done);
                    history::back();
                }
            >
                {RESTORE_DONE}
            </button>
        }
    };

    let body = move || {
        let (running, finished) = restore_progress.with(|rp| (rp.is_running, rp.outcome.is_some()));
        if running {
            running_view().into_any()
        } else if finished {
            finished_view().into_any()
        } else {
            view! { <p class="mob-empty-detail" data-testid="mobile-restore-none">{RESTORE_NONE}</p> }
                .into_any()
        }
    };

    view! {
        <section class="mob-screen" data-testid="mobile-restore-progress">
            <ScreenHeader title=RESTORE_PROGRESS_TITLE can_go_back=true />
            <div class="mob-content">{body}</div>
        </section>
    }
    .into_any()
}

/// The Files tab's restore line (wireframe 15): the running or finished
/// restore with the desktop banner's text; tapping it opens screen 19.
/// Hidden when there is nothing to show or a success has expired.
#[component]
pub fn FilesRestoreBanner(nav: MobileNav) -> impl IntoView {
    let Some((restore_progress, _)) = use_context::<RestoreProgressSignal>() else {
        leptos::logging::error!("FilesRestoreBanner rendered without RestoreProgressSignal");
        return ().into_any();
    };
    (move || {
        let label = restore_progress.with(|rp| {
            if rp.success_expired(Utc::now()) {
                None
            } else {
                phone_restore_progress_label(rp)
            }
        })?;
        Some(view! {
            <button
                type="button"
                class="mob-card mob-choice"
                data-testid="mobile-files-restore-banner"
                on:click=move |_| nav.push(Route::RestoreProgress)
            >
                <span class="mob-card-title">{label}</span>
                {move || restore_progress.with(|rp| rp.is_running).then(|| view! {
                    <MobileProgressBar
                        value=Signal::derive(move || restore_progress.with(RestoreProgress::overall_percent))
                        label="Restore progress"
                    />
                })}
            </button>
        })
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Done clears a finished success so the banner goes away, but keeps a
    /// stopped restore's outcome: screen 20 needs its reason to spot a lost
    /// folder.
    #[test]
    fn done_clears_only_a_finished_success() {
        let mut ok = RestoreProgress {
            outcome: Some(RestoreOutcome::Succeeded),
            completed_files: 3,
            ..RestoreProgress::default()
        };
        clear_on_done(&mut ok);
        assert_eq!(ok.outcome, None);
        assert_eq!(ok.completed_files, 0);

        let mut stopped = RestoreProgress {
            outcome: Some(RestoreOutcome::Interrupted("Permission denied".into())),
            ..RestoreProgress::default()
        };
        clear_on_done(&mut stopped);
        assert!(stopped.outcome.is_some());

        let mut running = RestoreProgress {
            is_running: true,
            outcome: Some(RestoreOutcome::Succeeded),
            ..RestoreProgress::default()
        };
        clear_on_done(&mut running);
        assert!(running.is_running);
    }

    /// Wireframe 19: when "Open in Files" / "Show in Downloads" is shown it is
    /// the primary button and Done drops to secondary; without it, Done is
    /// primary. Exactly one primary in both cases.
    #[test]
    fn folder_button_is_primary_when_shown() {
        let (folder, done) = completion_button_classes(true);
        assert!(folder.contains("mob-btn-primary"));
        assert!(done.contains("mob-btn-secondary"));

        // Hidden folder button: Done is the screen's only primary.
        let (_, done) = completion_button_classes(false);
        assert!(done.contains("mob-btn-primary"));
        assert!(!done.contains("mob-btn-secondary"));
    }

    /// The count line stays hidden until the total is known.
    #[test]
    fn counts_wait_for_the_total() {
        let rp = RestoreProgress {
            is_running: true,
            ..RestoreProgress::default()
        };
        assert_eq!(running_counts(&rp), None);
        let rp = RestoreProgress {
            is_running: true,
            total_files: 4,
            completed_files: 1,
            ..RestoreProgress::default()
        };
        assert_eq!(running_counts(&rp).as_deref(), Some("1 of 4 files"));
    }
}
