//! Back up now (wireframe 25) and the running backup's detail (wireframe 14).
//!
//! Both read the shared `BackupProgressSignal`, which the app-wide
//! `backup-progress` listener keeps up to date, so the phone shows the same
//! progress and outcome as the desktop card and panel. Starting goes through
//! the desktop's [`start_backup`]; cancelling goes through
//! [`PhoneCancelBackupButton`], which asks first and then uses the desktop's
//! [`cancel_running_backup`].
//!
//! Device seams ([`crate::mobile::run_seams`]): the informational mobile-data
//! question (only when the device plugin answers "cellular") and the
//! keep-screen-on switch (phone app only). The switch hands the run to the
//! shell's [`KeepAwake`] holder, which keeps the screen on until the run
//! stops or the app is locked, even after leaving this screen.

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{
    GetResumableBackupJobRequest, GetResumableBackupJobResponse, ListBackupJobsRequest,
    ListBackupJobsResponse,
};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use super::backups::this_phone_folders;
use super::home::{MobileProgressBar, start_error_message};
use crate::components::common::tauri_invoke;
use crate::components::main_layout::backup_folder_model::run_now_blocked_reason;
use crate::components::main_layout::backup_outcome_panel::{
    PanelState, PanelTone, cancel_running_backup, panel_state, start_backup,
};
use crate::components::main_layout::backup_progress_card::{
    eta_line, running_backup_identity, use_backup_eta,
};
use crate::components::main_layout::backup_report_model::BACKUP_CANCELLED_SUMMARY;
use crate::components::main_layout::dashboard_status::VIEW_REPORT_LABEL;
use crate::mobile::copy::{
    ACTIVE_JOB_TITLE, BACK_UP_NOW_LABEL, HOME_KEEP_OPEN, OFFLINE_NOTICE,
    PHONE_REPLACED_FOLDERS_NOTE, REPORT_NOT_FOUND, RUN_CHOOSE_FOLDER, RUN_CONTINUE,
    RUN_CONTINUE_LABEL, RUN_KEEP_OPEN_IOS, RUN_KEEP_SCREEN_ON, RUN_KEEP_SCREEN_ON_HINT,
    RUN_MOBILE_DATA_BODY, RUN_MOBILE_DATA_TITLE, RUN_NO_FOLDER, RUN_NOTHING_RUNNING,
    RUN_RECONNECT_STORAGE, RUN_STOP_BODY, RUN_STOP_CONFIRM, RUN_STOP_KEEP, RUN_STOP_TITLE,
    RUN_UP_TO_DATE_DETAIL, RUN_UP_TO_DATE_TITLE, reports_load_error, run_resumable_error,
    run_resumable_note,
};
use crate::mobile::files_model::short_source_path;
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::{FlowError, online_signal};
use crate::mobile::keep_awake::KeepAwake;
use crate::mobile::nav::{Route, SettingsPage};
use crate::mobile::run_seams::{StartGate, keep_awake_available, network_type, start_gate_for};
use crate::mobile::shell::{MobileNav, PhoneConfirmSheet};
use crate::state::{
    BackupOutcome, BackupProgress, BackupProgressSignal, LoadState, STORED_EXPLANATION,
    SessionSignal,
};

// ── View model (pure, unit tested) ───────────────────────────────────

/// This phone's folders that can be backed up now: active ones only (a
/// turned-off folder has no Run Now on 22 either).
pub(crate) fn runnable_folders(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
) -> Vec<DecryptedBackupConfigWithRemoteStorage> {
    this_phone_folders(configs, physical_device_id)
        .into_iter()
        .filter(|c| c.is_active)
        .collect()
}

/// The folder the screen starts on: the one whose Run Now was tapped when it
/// is runnable, otherwise the first runnable folder (Back up now from Home).
pub(crate) fn default_choice(
    requested: Option<Uuid>,
    folders: &[DecryptedBackupConfigWithRemoteStorage],
) -> Option<Uuid> {
    requested
        .filter(|id| folders.iter().any(|c| c.config_id == *id))
        .or_else(|| folders.first().map(|c| c.config_id))
}

/// What the main area of screen 25 shows for the chosen folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunView {
    /// Nothing runs: the start button.
    Idle,
    /// This folder's backup runs, or it ended after being started here: the
    /// live panel (progress, then the outcome).
    Live,
    /// Another folder's backup runs: the button greyed out, with the reason.
    Blocked(&'static str),
}

/// Picks [`RunView`]. `started_here` is set once this screen started a
/// backup, so its outcome stays on screen after it ends.
pub(crate) fn run_view(bp: &BackupProgress, chosen: Uuid, started_here: bool) -> RunView {
    if let Some(reason) = run_now_blocked_reason(bp, chosen) {
        return RunView::Blocked(reason);
    }
    let this_folder = bp.active_config_id == Some(chosen);
    if bp.is_running || (started_here && this_folder && bp.outcome.is_some()) {
        RunView::Live
    } else {
        RunView::Idle
    }
}

/// The keep-open note: iOS says that switching apps pauses the backup
/// (wireframe 25); other phones get the short note.
pub(crate) fn keep_open_note(platform: &str) -> &'static str {
    if platform == "ios" {
        RUN_KEEP_OPEN_IOS
    } else {
        HOME_KEEP_OPEN
    }
}

/// The outcome card after a backup stops: status class, title and detail.
/// Desktop outcome-panel wording, except a cancel, which uses the report's
/// sentence (spec 14). `None` while running or when nothing ended.
pub(crate) fn outcome_card(bp: &BackupProgress) -> Option<(&'static str, String, String)> {
    match panel_state(bp) {
        PanelState::Hidden | PanelState::Running => None,
        PanelState::UpToDate => Some((
            "mob-status",
            RUN_UP_TO_DATE_TITLE.to_string(),
            RUN_UP_TO_DATE_DETAIL.to_string(),
        )),
        PanelState::Outcome {
            tone,
            title,
            detail,
            ..
        } => {
            let class = match tone {
                PanelTone::Success => "mob-status",
                PanelTone::Warning => "mob-status mob-status-warning",
                PanelTone::Error => "mob-status mob-status-error",
            };
            let detail = if bp.outcome == Some(BackupOutcome::Cancelled) {
                BACKUP_CANCELLED_SUMMARY.to_string()
            } else {
                detail
            };
            Some((class, title, detail))
        }
    }
}

/// True when the run failed because a storage login expired: the result
/// card then offers "Reconnect storage", which opens Storage settings.
pub(crate) fn offers_reconnect(bp: &BackupProgress) -> bool {
    matches!(
        panel_state(bp),
        PanelState::Outcome {
            auth_expired: true,
            ..
        }
    )
}

/// The report to open after a run ends: the newest job of the folder that
/// ran (the server lists newest first), or the newest job when the run did
/// not say which folder.
pub(crate) fn report_job_for(
    jobs: &[api_types::backup_job::BackupJobSummary],
    config_id: Option<Uuid>,
) -> Option<Uuid> {
    jobs.iter()
        .find(|j| config_id.is_none_or(|id| id == j.backup_config_id))
        .map(|j| j.id)
}

/// Where the phone's "Cancel backup" control is: the button alone, its
/// confirm sheet open, or the cancel request on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelStep {
    Idle,
    Asking,
    Cancelling,
}

/// What the user (or the finished request) did to the cancel control.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CancelAction {
    /// "Cancel backup" tapped.
    Tap,
    /// "Keep going" (or the sheet closed by back, drag or backdrop).
    Keep,
    /// "Stop backup" tapped.
    Confirm,
    /// The cancel request returned.
    Done,
}

impl CancelStep {
    /// The next step. Cancelling never runs straight from a tap: only
    /// "Stop backup" in the sheet sends it. A tap while a request is on its way
    /// is ignored (the button is disabled then too).
    pub(crate) fn next(self, action: CancelAction) -> Self {
        match (self, action) {
            (Self::Idle, CancelAction::Tap) => Self::Asking,
            (Self::Asking, CancelAction::Keep) => Self::Idle,
            (Self::Asking, CancelAction::Confirm) => Self::Cancelling,
            (Self::Cancelling, CancelAction::Done) => Self::Idle,
            (step, _) => step,
        }
    }

    /// The button text: the desktop's "Cancel backup", or "Cancelling..."
    /// while the request is on its way.
    pub(crate) fn button_label(self) -> &'static str {
        if self == Self::Cancelling {
            "Cancelling..."
        } else {
            "Cancel backup"
        }
    }
}

// ── Components ───────────────────────────────────────────────────────

/// "Cancel backup" of a running phone backup. Unlike the desktop button it
/// asks first in a sheet ("Stop this backup?"); "Stop backup" then cancels
/// through the desktop's [`cancel_running_backup`] (same toasts), "Keep
/// going" closes the sheet.
#[component]
pub(crate) fn PhoneCancelBackupButton(
    /// Classes of the button.
    class: &'static str,
) -> impl IntoView {
    let step = RwSignal::new(CancelStep::Idle);
    let act = move |action: CancelAction| step.update(|s| *s = s.next(action));
    let confirm = move |_| {
        act(CancelAction::Confirm);
        spawn_local(async move {
            cancel_running_backup().await;
            let _ = step.try_update(|s| *s = s.next(CancelAction::Done));
        });
    };
    view! {
        <button
            type="button"
            data-testid="cancel-backup-button"
            class=class
            disabled=move || step.get() == CancelStep::Cancelling
            on:click=move |_| act(CancelAction::Tap)
        >
            {move || step.get().button_label()}
        </button>
        {move || (step.get() == CancelStep::Asking).then(|| view! {
            <PhoneConfirmSheet
                title=RUN_STOP_TITLE
                body=RUN_STOP_BODY
                confirm_label=RUN_STOP_CONFIRM
                destructive=true
                cancel_label=RUN_STOP_KEEP
                on_confirm=Callback::new(confirm)
                on_cancel=Callback::new(move |_| act(CancelAction::Keep))
            />
        })}
    }
}

/// Live progress of the running backup and, once it stops, its outcome with
/// View report (wireframe 14). Shared by screens 14 and 25.
#[component]
pub(crate) fn ActiveJobPanel(
    /// The account's folders, to name the running one.
    #[prop(into)]
    configs: Signal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    /// The keep-open note to show while running.
    keep_open: &'static str,
) -> impl IntoView {
    let (Some((bp, _)), Some(nav)) = (
        use_context::<BackupProgressSignal>(),
        use_context::<MobileNav>(),
    ) else {
        leptos::logging::error!("ActiveJobPanel: context missing");
        return ().into_any();
    };
    let eta = use_backup_eta(bp);
    let report_error = RwSignal::new(None::<String>);
    let opening = RwSignal::new(false);

    // View report: find the job of the run that just ended.
    let open_report = move || {
        report_error.set(None);
        opening.set(true);
        let config_id = bp.with_untracked(|p| p.active_config_id);
        spawn_local(async move {
            let result = tauri_invoke::<_, ListBackupJobsResponse>(
                "list_backup_jobs",
                "request",
                ListBackupJobsRequest {
                    page: 1,
                    page_size: 10,
                },
            )
            .await;
            let _ = opening.try_set(false);
            match result {
                Ok(resp) => match report_job_for(&resp.jobs, config_id) {
                    Some(id) => nav.push(Route::BackupReport(id)),
                    None => {
                        let _ = report_error.try_set(Some(REPORT_NOT_FOUND.to_string()));
                    }
                },
                Err(e) => {
                    let _ = report_error.try_set(Some(reports_load_error(false, e.user_message())));
                }
            }
        });
    };

    (move || {
        if bp.with(|p| p.is_running) {
            return view! {
                <div class="mob-card" role="status" data-testid="mobile-active-job-running">
                    <p class="mob-card-title">{move || bp.with(|p| p.phase.clone())}</p>
                    <p class="mob-hint">
                        {move || configs.with(|c| bp.with(|p| running_backup_identity(p, c).0))}
                    </p>
                    <p data-testid="mobile-active-job-files">{move || bp.with(|p| p.files_done_text())}</p>
                    <MobileProgressBar value=Signal::derive(move || bp.with(|p| p.processed_percent())) />
                    {move || {
                        let current = bp.with(|p| p.current_file.clone());
                        (!current.is_empty()).then(|| view! { <p class="mob-hint mob-ellipsis">{current}</p> })
                    }}
                    <p class="mob-hint">
                        {move || bp.with(|p| match p.processed_text() {
                            Some(processed) => format!("{processed} \u{b7} {}", p.stored_text()),
                            None => p.stored_text(),
                        })}
                    </p>
                    <p class="mob-footnote">{STORED_EXPLANATION}</p>
                    {move || eta.get().as_ref().map(|d| view! { <p class="mob-hint">{eta_line(d)}</p> })}
                </div>
                <p class="mob-footnote">{keep_open}</p>
                <div class="mob-screen-actions">
                    <PhoneCancelBackupButton class="mob-btn mob-btn-danger" />
                </div>
            }
            .into_any();
        }
        match bp.with(outcome_card) {
            None => view! { <p class="mob-hint" data-testid="mobile-active-job-none">{RUN_NOTHING_RUNNING}</p> }
                .into_any(),
            Some((class, title, detail)) => view! {
                <div class=class role="status" data-testid="mobile-active-job-outcome">
                    <p class="mob-card-title">{title}</p>
                    <p>{detail}</p>
                </div>
                {move || report_error.get().map(|m| view! {
                    <FlowError message=m on_retry=Callback::new(move |_| open_report()) />
                })}
                <button
                    type="button"
                    class="mob-btn mob-btn-secondary"
                    data-testid="mobile-active-job-view-report"
                    disabled=move || opening.get()
                    on:click=move |_| open_report()
                >
                    {VIEW_REPORT_LABEL}
                </button>
                {bp.with(offers_reconnect).then(|| view! {
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-active-job-reconnect"
                        on:click=move |_| nav.push(Route::Settings(SettingsPage::Storage))
                    >
                        {RUN_RECONNECT_STORAGE}
                    </button>
                })}
            }
            .into_any(),
        }
    })
    .into_any()
}

/// The running backup's detail (wireframe 14), from Home's running card and
/// the Running button of a folder row.
#[component]
pub fn ActiveJobScreen() -> impl IntoView {
    let (Some(store), Some((session, _))) =
        (FilesStore::from_context(), use_context::<SessionSignal>())
    else {
        leptos::logging::error!("ActiveJobScreen: context missing");
        return ().into_any();
    };
    store.ensure_configs();
    let configs = Signal::derive(move || {
        store
            .configs
            .with(|c| c.ready().cloned().unwrap_or_default())
    });
    let keep_open = keep_open_note(&session.with_untracked(|s| s.device_platform.clone()));
    view! {
        <section class="mob-screen" data-testid="mobile-active-job">
            <ScreenHeader title=ACTIVE_JOB_TITLE can_go_back=true />
            <div class="mob-content">
                <ActiveJobPanel configs=configs keep_open=keep_open />
            </div>
        </section>
    }
    .into_any()
}

/// Back up now (wireframe 25). `config_id` is the folder whose Run Now was
/// tapped; `None` (from Home) lets the user pick one of this phone's active
/// folders.
#[component]
pub fn BackUpNowScreen(config_id: Option<Uuid>) -> impl IntoView {
    let (Some(store), Some((session, _)), Some((bp, set_bp))) = (
        FilesStore::from_context(),
        use_context::<SessionSignal>(),
        use_context::<BackupProgressSignal>(),
    ) else {
        leptos::logging::error!("BackUpNowScreen: context missing");
        return ().into_any();
    };
    store.ensure_configs();
    let online = online_signal();
    let restore_only = Memo::new(move |_| session.with(|s| s.restore_only));
    let keep_open = keep_open_note(&session.with_untracked(|s| s.device_platform.clone()));

    let all_configs = Signal::derive(move || {
        store
            .configs
            .with(|c| c.ready().cloned().unwrap_or_default())
    });
    // Derived, not memoised: the folder type has no `PartialEq`.
    let folders = Signal::derive(move || {
        let me = session.with(|s| s.physical_device_id.clone());
        store.configs.with(|state| match state {
            LoadState::Loading => LoadState::Loading,
            LoadState::Failed(e) => LoadState::Failed(e.clone()),
            LoadState::Ready(configs) => LoadState::Ready(runnable_folders(configs, &me)),
        })
    });

    let chosen = RwSignal::new(None::<Uuid>);
    Effect::new(move || {
        if chosen.get_untracked().is_none()
            && let Some(id) =
                folders.with(|f| f.ready().and_then(|list| default_choice(config_id, list)))
        {
            chosen.set(Some(id));
        }
    });

    // Stopped job of the chosen folder ("Continue backup").
    let resumable: RwSignal<LoadState<Option<usize>>> = RwSignal::new(LoadState::Loading);
    let load_resumable = move |id: Uuid| {
        resumable.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke::<_, GetResumableBackupJobResponse>(
                "get_resumable_job_for_config",
                "request",
                GetResumableBackupJobRequest {
                    backup_config_id: id,
                },
            )
            .await
            .map(|resp| resp.job.map(|j| j.completed_blind_indexes.len()))
            .map_err(|e| run_resumable_error(e.user_message()));
            let _ = resumable.try_set(LoadState::from_result(result));
        });
    };
    Effect::new(move || {
        if let Some(id) = chosen.get()
            && !bp.with_untracked(|p| p.is_running)
        {
            load_resumable(id);
        }
    });

    let started_here = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let start_error = RwSignal::new(None::<String>);
    let ask_mobile_data = RwSignal::new(false);
    let keep_awake = RwSignal::new(false);
    let awake_holder = KeepAwake::from_context();
    let can_keep_awake =
        keep_awake_available(&session.with_untracked(|s| s.device_platform.clone()));

    let do_start = move || {
        let Some(id) = chosen.get_untracked() else {
            return;
        };
        busy.set(true);
        start_error.set(None);
        spawn_local(async move {
            match start_backup(id, set_bp).await {
                Ok(()) => {
                    let _ = started_here.try_set(true);
                    if can_keep_awake
                        && keep_awake.try_get_untracked().unwrap_or(false)
                        && let Some(holder) = awake_holder
                    {
                        // Held by the shell until the run stops or the app
                        // locks, wherever the user goes meanwhile.
                        holder.take(bp.try_with_untracked(|p| p.is_running).unwrap_or(false));
                    }
                }
                Err(e) => {
                    let _ = start_error.try_set(Some(start_error_message(&e)));
                }
            }
            let _ = busy.try_set(false);
        });
    };
    // Tap: ask first on mobile data (informational), otherwise start.
    let on_start = move |_| {
        busy.set(true);
        spawn_local(async move {
            let gate = start_gate_for(network_type().await);
            let _ = busy.try_set(false);
            match gate {
                StartGate::Start => do_start(),
                StartGate::WarnMobileData => {
                    let _ = ask_mobile_data.try_set(true);
                }
            }
        });
    };
    let chooser = move || {
        let list = folders.with(|f| f.ready().cloned().unwrap_or_default());
        (config_id.is_none() && list.len() > 1).then(|| {
            view! {
                <h2 class="mob-list-head">{RUN_CHOOSE_FOLDER}</h2>
                <div class="mob-list" role="radiogroup" aria-label=RUN_CHOOSE_FOLDER>
                    {list.into_iter().map(|c| {
                        let id = c.config_id;
                        view! {
                            <button
                                type="button"
                                class="mob-row"
                                role="radio"
                                aria-checked=move || (chosen.get() == Some(id)).to_string()
                                data-testid="mobile-run-folder"
                                disabled=move || bp.with(|p| p.is_running)
                                on:click=move |_| chosen.set(Some(id))
                            >
                                <span class="mob-row-text">
                                    <span class="mob-row-label">{c.display_name.clone()}</span>
                                    <span class="mob-row-detail">{short_source_path(&c.source_directory)}</span>
                                </span>
                            </button>
                        }
                    }).collect_view()}
                </div>
            }
        })
    };

    let chosen_folder = move || {
        let id = chosen.get()?;
        folders.with(|f| {
            f.ready()
                .and_then(|list| list.iter().find(|c| c.config_id == id).cloned())
        })
    };

    let body = move || {
        if restore_only.get() {
            return view! {
                <p class="mob-status mob-status-warning" role="status" data-testid="mobile-run-restore-only">
                    {PHONE_REPLACED_FOLDERS_NOTE}
                </p>
            }
            .into_any();
        }
        match folders.get() {
            LoadState::Loading => {
                return view! {
                    <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-run-loading">
                        <span class="mob-skeleton-line"></span>
                    </div>
                }
                .into_any();
            }
            LoadState::Failed(message) => {
                return view! {
                    <FlowError message=message on_retry=Callback::new(move |_| store.load_configs()) />
                }
                .into_any();
            }
            LoadState::Ready(list) if list.is_empty() => {
                return view! { <p class="mob-hint" data-testid="mobile-run-no-folder">{RUN_NO_FOLDER}</p> }
                    .into_any();
            }
            LoadState::Ready(_) => {}
        }
        let Some(folder) = chosen_folder() else {
            return ().into_any();
        };
        let id = folder.config_id;
        let view_now = bp.with(|p| run_view(p, id, started_here.get()));
        let header = view! {
            <div class="mob-card" data-testid="mobile-run-folder-card">
                <p class="mob-card-title">{folder.display_name.clone()}</p>
                <p class="mob-hint">{short_source_path(&folder.source_directory)}</p>
            </div>
        };
        if view_now == RunView::Live {
            return view! {
                {header}
                <ActiveJobPanel configs=all_configs keep_open=keep_open />
            }
            .into_any();
        }
        let blocked = match view_now {
            RunView::Blocked(reason) => Some(reason),
            _ => None,
        };
        let resume_note = move || {
            match resumable.get() {
            LoadState::Ready(Some(done)) => Some(
                view! { <p class="mob-status mob-status-warning" data-testid="mobile-run-resumable">{run_resumable_note(done)}</p> }
                    .into_any(),
            ),
            LoadState::Failed(message) => Some(
                view! { <FlowError message=message on_retry=Callback::new(move |_| load_resumable(id)) /> }
                    .into_any(),
            ),
            _ => None,
        }
        };
        let label = move || {
            if matches!(resumable.get(), LoadState::Ready(Some(_))) {
                RUN_CONTINUE
            } else {
                BACK_UP_NOW_LABEL
            }
        };
        view! {
            {header}
            {resume_note}
            <p class="mob-footnote">{keep_open}</p>
            {can_keep_awake.then(|| view! {
                <button
                    type="button"
                    class="mob-row mob-switch"
                    role="switch"
                    aria-checked=move || keep_awake.get().to_string()
                    on:click=move |_| keep_awake.update(|on| *on = !*on)
                >
                    <span class="mob-row-text">
                        <span class="mob-row-label">{RUN_KEEP_SCREEN_ON}</span>
                        <span class="mob-row-detail">{RUN_KEEP_SCREEN_ON_HINT}</span>
                    </span>
                    <span class="mob-switch-track" aria-hidden="true"></span>
                </button>
            })}
            {blocked.map(|reason| view! { <p class="mob-hint" role="status" data-testid="mobile-run-blocked">{reason}</p> })}
            {move || start_error.get().map(|m| view! { <FlowError message=m /> })}
            <div class="mob-screen-actions">
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-run-start"
                    disabled=move || blocked.is_some() || busy.get() || !online.get()
                    on:click=on_start
                >
                    {label}
                </button>
            </div>
        }
        .into_any()
    };

    view! {
        <section class="mob-screen" data-testid="mobile-back-up-now">
            <ScreenHeader title=BACK_UP_NOW_LABEL can_go_back=true />
            <div class="mob-content">
                {move || (!online.get()).then(|| view! {
                    <p class="mob-offline" role="status" data-testid="mobile-offline">{OFFLINE_NOTICE}</p>
                })}
                {chooser}
                {body}
            </div>
            {move || ask_mobile_data.get().then(|| view! {
                <PhoneConfirmSheet
                    title=RUN_MOBILE_DATA_TITLE
                    body=RUN_MOBILE_DATA_BODY
                    confirm_label=RUN_CONTINUE_LABEL
                    on_confirm=Callback::new(move |_| {
                        ask_mobile_data.set(false);
                        do_start();
                    })
                    on_cancel=Callback::new(move |_| ask_mobile_data.set(false))
                />
            })}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::backup_job::BackupJobSummary;
    use chrono::Utc;

    const PHONE: &str = "this-phone";

    /// A folder of `device`, on or off.
    fn folder(device: &str, active: bool) -> DecryptedBackupConfigWithRemoteStorage {
        super::super::backups::test_folder(device, active)
    }

    /// A job summary of `config` with `status`.
    fn job(config: Uuid, status: &str) -> BackupJobSummary {
        BackupJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: config,
            status: status.into(),
            total_files: 1,
            original_bytes: 1,
            uploaded_bytes: 1,
            deduplicated_bytes: 0,
            started_at: Utc::now(),
            completed_at: None,
        }
    }

    /// Only this phone's active folders can be backed up from screen 25:
    /// another device's folder and a turned-off folder are left out.
    #[test]
    fn runnable_folders_are_this_phones_active_ones() {
        let mine = folder(PHONE, true);
        let off = folder(PHONE, false);
        let other = folder("other", true);
        let list = runnable_folders(&[mine.clone(), off, other], PHONE);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].config_id, mine.config_id);
    }

    /// Run Now's folder is kept when it can run; otherwise (from Home, or a
    /// folder that was turned off meanwhile) the first runnable one is used.
    #[test]
    fn default_choice_prefers_the_tapped_folder() {
        let a = folder(PHONE, true);
        let b = folder(PHONE, true);
        let list = vec![a.clone(), b.clone()];
        assert_eq!(default_choice(Some(b.config_id), &list), Some(b.config_id));
        assert_eq!(default_choice(None, &list), Some(a.config_id));
        assert_eq!(
            default_choice(Some(Uuid::now_v7()), &list),
            Some(a.config_id)
        );
        assert_eq!(default_choice(None, &[]), None);
    }

    /// Another folder's run blocks the button with the desktop reason; this
    /// folder's run shows the live panel, and its outcome stays only when the
    /// run was started from this screen.
    #[test]
    fn run_view_follows_the_running_backup() {
        let me = Uuid::now_v7();
        let idle = BackupProgress::default();
        assert_eq!(run_view(&idle, me, false), RunView::Idle);

        let other = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        assert_eq!(
            run_view(&other, me, false),
            RunView::Blocked("Another backup is running")
        );

        let mine = BackupProgress {
            is_running: true,
            active_config_id: Some(me),
            ..BackupProgress::default()
        };
        assert_eq!(run_view(&mine, me, false), RunView::Live);

        let ended = BackupProgress {
            is_running: false,
            active_config_id: Some(me),
            outcome: Some(BackupOutcome::Succeeded),
            ..BackupProgress::default()
        };
        assert_eq!(run_view(&ended, me, true), RunView::Live);
        // An outcome of an earlier run (not started here) shows the button.
        assert_eq!(run_view(&ended, me, false), RunView::Idle);
    }

    /// iOS gets the pause warning; Android the short note.
    #[test]
    fn keep_open_note_depends_on_platform() {
        assert_eq!(keep_open_note("ios"), RUN_KEEP_OPEN_IOS);
        assert_eq!(keep_open_note("android"), HOME_KEEP_OPEN);
    }

    /// The outcome card uses the desktop panel's wording, the report's
    /// sentence for a cancel, and the "up to date" wording when nothing new
    /// was found. Nothing shows while running.
    #[test]
    fn outcome_card_wording() {
        let running = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        assert_eq!(outcome_card(&running), None);
        assert_eq!(outcome_card(&BackupProgress::default()), None);

        let cancelled = BackupProgress {
            outcome: Some(BackupOutcome::Cancelled),
            total_files: 10,
            completed_files: 4,
            ..BackupProgress::default()
        };
        let (class, title, detail) = outcome_card(&cancelled).expect("cancel card");
        assert_eq!(title, "Cancelled");
        assert_eq!(detail, BACKUP_CANCELLED_SUMMARY);
        assert!(class.contains("mob-status-warning"));

        let up_to_date = BackupProgress {
            outcome: Some(BackupOutcome::Succeeded),
            total_files: 0,
            ..BackupProgress::default()
        };
        let (_, title, detail) = outcome_card(&up_to_date).expect("up to date card");
        assert_eq!(title, RUN_UP_TO_DATE_TITLE);
        assert_eq!(detail, RUN_UP_TO_DATE_DETAIL);

        let failed = BackupProgress {
            outcome: Some(BackupOutcome::Failed("disk full".into())),
            ..BackupProgress::default()
        };
        let (class, title, detail) = outcome_card(&failed).expect("failed card");
        assert_eq!(title, "Backup failed");
        assert_eq!(detail, "disk full");
        assert!(class.contains("mob-status-error"));
    }

    /// Only a failure caused by an expired storage login offers "Reconnect
    /// storage"; other failures, successes and a running backup do not.
    #[test]
    fn reconnect_is_offered_only_for_an_expired_login() {
        let expired = BackupProgress {
            outcome: Some(BackupOutcome::Failed(
                "Auth token expired for storage 123".into(),
            )),
            ..BackupProgress::default()
        };
        assert!(offers_reconnect(&expired));
        let other = BackupProgress {
            outcome: Some(BackupOutcome::Failed("disk full".into())),
            ..BackupProgress::default()
        };
        assert!(!offers_reconnect(&other));
        let running = BackupProgress {
            is_running: true,
            ..expired.clone()
        };
        assert!(!offers_reconnect(&running));
        assert!(!offers_reconnect(&BackupProgress::default()));
    }

    /// View report opens the newest job of the folder that ran, or the newest
    /// job overall when the run named no folder.
    #[test]
    fn report_job_is_the_newest_of_the_folder() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let jobs = vec![job(b, "completed"), job(a, "completed"), job(a, "failed")];
        assert_eq!(report_job_for(&jobs, Some(a)), Some(jobs[1].id));
        assert_eq!(report_job_for(&jobs, None), Some(jobs[0].id));
        assert_eq!(report_job_for(&jobs, Some(Uuid::now_v7())), None);
    }

    /// "Cancel backup" asks first: a tap opens the sheet, "Keep going" closes
    /// it with the backup still running, and only "Stop backup" sends the
    /// cancel. Taps while it is on its way are ignored.
    #[test]
    fn cancel_asks_before_stopping() {
        use CancelAction::*;
        let asking = CancelStep::Idle.next(Tap);
        assert_eq!(asking, CancelStep::Asking);
        assert_eq!(asking.next(Keep), CancelStep::Idle);
        let cancelling = asking.next(Confirm);
        assert_eq!(cancelling, CancelStep::Cancelling);
        assert_eq!(cancelling.next(Tap), CancelStep::Cancelling);
        assert_eq!(cancelling.next(Done), CancelStep::Idle);
        // A stray confirm without the sheet does nothing.
        assert_eq!(CancelStep::Idle.next(Confirm), CancelStep::Idle);
        assert_eq!(CancelStep::Idle.button_label(), "Cancel backup");
        assert_eq!(CancelStep::Asking.button_label(), "Cancel backup");
        assert_eq!(cancelling.button_label(), "Cancelling...");
    }

    /// The confirm sheet's words.
    #[test]
    fn cancel_sheet_wording() {
        assert_eq!(RUN_STOP_TITLE, "Stop this backup?");
        assert_eq!(RUN_STOP_BODY, "Files already uploaded are kept.");
        assert_eq!(RUN_STOP_CONFIRM, "Stop backup");
        assert_eq!(RUN_STOP_KEEP, "Keep going");
    }
}
