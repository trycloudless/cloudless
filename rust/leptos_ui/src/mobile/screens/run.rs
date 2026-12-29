//! Back up now (wireframe 25) and the running backup's detail (wireframe 14).
//!
//! Both read the shared `BackupProgressSignal`, which the app-wide
//! `backup-progress` listener keeps up to date, so the phone shows the same
//! progress and outcome as the desktop card and panel. Starting goes through
//! the desktop's [`start_backup`]; cancelling goes through
//! [`PhoneCancelBackupButton`], which asks first and then uses the desktop's
//! [`cancel_running_backup`].
//!
//! When a run started on Back up now ends, the screen goes back to its form
//! with an outcome card for that run on top ([`finished_run_card`]); the card
//! goes away when the next run starts.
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
    PanelState, PanelTone, cancel_running_backup, panel_state,
};
use crate::components::main_layout::backup_progress_card::{
    eta_line, running_backup_identity, use_backup_eta,
};
use crate::components::main_layout::backup_report_model::BACKUP_CANCELLED_SUMMARY;
use crate::components::main_layout::dashboard_status::VIEW_REPORT_LABEL;
use crate::mobile::copy::LeafMode;
use crate::mobile::copy::{
    ACTIVE_JOB_TITLE, BACK_UP_NOW_LABEL, FAILURE_INTERRUPTED_PLAIN, NOTHING_SAVED_SEE_REPORT,
    OFFLINE_NOTICE, PHONE_REPLACED_FOLDERS_NOTE, REPORT_NOT_FOUND, RUN_CANCELLED_DETAIL,
    RUN_CHECKING_FOLDER, RUN_CHOOSE_FOLDER, RUN_CONTINUE, RUN_CONTINUE_LABEL, RUN_KEEP_SCREEN_ON,
    RUN_KEEP_SCREEN_ON_HINT, RUN_MOBILE_DATA_BODY, RUN_MOBILE_DATA_TITLE, RUN_NO_FOLDER,
    RUN_NOTHING_RUNNING, RUN_RECONNECT_STORAGE, RUN_STOP_BODY, RUN_STOP_CONFIRM, RUN_STOP_KEEP,
    RUN_STOP_TITLE, RUN_UP_TO_DATE_DETAIL, RUN_UP_TO_DATE_TITLE, reports_load_error,
    run_finished_files, run_resumable_error, run_resumable_note,
};
use crate::mobile::copy::{
    current_file_text, keep_open_note, live_files_done, run_all_backed_up, run_some_failed,
    session_platform,
};
use crate::mobile::diagnostics::{
    DiagnosticsOffer, already_asked, failure_offer, is_failure_outcome,
};
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::{FlowError, online_signal};
use crate::mobile::folder_readable::{
    AfterRun, FolderReadable, FolderUnreadableNote, StartRefused, after_run, check_folder_readable,
    ended_up_to_date, start_phone_backup,
};
use crate::mobile::keep_awake::KeepAwake;
use crate::mobile::nav::{Route, SettingsPage};
use crate::mobile::path_label::PathLabel;
use crate::mobile::run_outcome::{FailureClass, RunFailures, classify_failure, nothing_saved};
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
    /// This folder's backup runs: the live progress panel.
    Live,
    /// A run started on this screen for this folder has ended: the start
    /// button, with that run's outcome card on top.
    Finished,
    /// Another folder's backup runs: the button greyed out, with the reason.
    Blocked(&'static str),
}

/// Picks [`RunView`]. `ran_here` is the folder this screen last started a
/// backup for (cleared when the next start is tapped).
///
/// The run's own folder can't be read from `bp` once it ends: every end event
/// clears `active_config_id` (`apply_backup_event`). So the screen keeps the
/// folder itself, and an outcome shows only for the run started here, never
/// for an earlier or scheduled one.
pub(crate) fn run_view(bp: &BackupProgress, chosen: Uuid, ran_here: Option<Uuid>) -> RunView {
    if let Some(reason) = run_now_blocked_reason(bp, chosen) {
        return RunView::Blocked(reason);
    }
    if bp.is_running {
        RunView::Live
    } else if ran_here == Some(chosen) && bp.outcome.is_some() {
        RunView::Finished
    } else {
        RunView::Idle
    }
}

/// The outcome card after a backup stops: status class, title and detail.
/// Desktop outcome-panel wording, except a cancel, which uses the report's
/// sentence (spec 14), and a run that finished "with errors" without saving
/// any file, which is "Backup failed" in plain words (F-16, [`nothing_saved`]).
/// `reason` is the plain sentence the run's failed files share
/// ([`RunFailures`]). `None` while running or when nothing ended.
pub(crate) fn outcome_card(
    bp: &BackupProgress,
    reason: Option<&'static str>,
) -> Option<(&'static str, String, String)> {
    if let Some(BackupOutcome::CompletedWithErrors { .. }) = bp.outcome
        && !bp.is_running
        && let Some(copy) = nothing_saved(
            i64::try_from(bp.completed_files).unwrap_or(i64::MAX),
            i64::try_from(bp.failed_files).unwrap_or(i64::MAX),
            false,
            reason,
            NOTHING_SAVED_SEE_REPORT,
        )
    {
        return Some((
            "mob-status mob-status-error",
            copy.headline.to_string(),
            copy.text,
        ));
    }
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
            // The phone's own count sentences (F-19: the desktop panel says
            // "All 1 files"); a failure keeps the engine's reason, except a
            // connection that stayed interrupted through core's retries
            // (phone locked or offline), which gets the plain sentence.
            let detail = match &bp.outcome {
                Some(BackupOutcome::Cancelled) => BACKUP_CANCELLED_SUMMARY.to_string(),
                Some(BackupOutcome::Succeeded) => {
                    run_all_backed_up(bp.total_files, bp.cleaned_up_files)
                }
                Some(BackupOutcome::CompletedWithErrors { failed, total }) => {
                    run_some_failed(*failed, *total, bp.cleaned_up_files)
                }
                Some(BackupOutcome::Failed(reason))
                    if classify_failure(reason) == Some(FailureClass::Interrupted) =>
                {
                    FAILURE_INTERRUPTED_PLAIN.to_string()
                }
                Some(BackupOutcome::Failed(_)) | None => detail,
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

/// The outcome card on top of Back up now once a run started there ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FinishedRunCard {
    /// `mob-status` plus its tone.
    pub(crate) class: &'static str,
    /// The state: "Completed", "Completed with errors", "Backup failed",
    /// "Cancelled" or "All files are up to date".
    pub(crate) title: String,
    /// What happened, in the desktop panel's words; a cancel says
    /// [`RUN_CANCELLED_DETAIL`].
    pub(crate) detail: String,
    /// "4 of 10 files backed up"; `None` when the run found no files.
    pub(crate) files: Option<String>,
    /// "12 MB stored" by this run.
    pub(crate) size: String,
}

/// Maps the ended run in `bp` to its outcome card; `None` while running or
/// when no run ended. The state, wording and tone are those of
/// [`outcome_card`] (the desktop panel, or "Backup failed" when nothing was
/// saved), except the cancel detail. `reason` as for [`outcome_card`].
pub(crate) fn finished_run_card(
    bp: &BackupProgress,
    reason: Option<&'static str>,
) -> Option<FinishedRunCard> {
    if bp.is_running {
        return None;
    }
    let (class, title, detail) = outcome_card(bp, reason)?;
    let cancelled = bp.outcome == Some(BackupOutcome::Cancelled);
    let detail = if cancelled {
        RUN_CANCELLED_DETAIL.to_string()
    } else {
        detail
    };
    let files = (bp.total_files > 0).then(|| {
        run_finished_files(
            bp.completed_files,
            bp.total_files,
            bp.failed_files,
            cancelled,
        )
    });
    Some(FinishedRunCard {
        class,
        title,
        detail,
        files,
        size: bp.stored_text(),
    })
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

    /// The step after a progress update. Updates of a running backup never
    /// change it: the sheet stays open until the user answers. Once the run
    /// has ended there is nothing left to stop, so an open sheet closes.
    pub(crate) fn after_progress(self, running: bool) -> Self {
        if self == Self::Asking && !running {
            Self::Idle
        } else {
            self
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

/// The phone's cancel control state, owned by the signed-in shell.
///
/// Walkthrough bug: the step lived in each "Cancel backup" button, and the
/// screens rebuild that button on every progress event (Back up now's body and
/// the live panel track the whole progress). So an open "Stop this backup?"
/// sheet vanished after a second or two. The shell never re-renders for
/// progress: the step and the sheet ([`PhoneCancelSheetHost`]) live there,
/// and the buttons only read and change the step.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CancelControl {
    step: RwSignal<CancelStep>,
}

impl CancelControl {
    /// Provides the control for the shell's lifetime and closes an open sheet
    /// when the run ends (see [`CancelStep::after_progress`]).
    pub(crate) fn provide() {
        let this = Self {
            step: RwSignal::new(CancelStep::Idle),
        };
        provide_context(this);
        if let Some((bp, _)) = use_context::<BackupProgressSignal>() {
            Effect::new(move || {
                let running = bp.with(|p| p.is_running);
                this.step.update(|s| *s = s.after_progress(running));
            });
        } else {
            leptos::logging::error!("CancelControl: BackupProgressSignal missing");
        }
    }

    /// The shell's control, logged when missing.
    pub(crate) fn from_context() -> Option<Self> {
        let found = use_context::<Self>();
        if found.is_none() {
            leptos::logging::error!("CancelControl: context missing");
        }
        found
    }

    /// Applies what the user (or the request) did.
    fn act(self, action: CancelAction) {
        let _ = self.step.try_update(|s| *s = s.next(action));
    }
}

/// "Cancel backup" of a running phone backup. Unlike the desktop button it
/// asks first: a tap opens the shell's "Stop this backup?" sheet
/// ([`PhoneCancelSheetHost`]). The button can be rebuilt freely: its state is
/// the shell's [`CancelControl`].
#[component]
pub(crate) fn PhoneCancelBackupButton(
    /// Classes of the button.
    class: &'static str,
) -> impl IntoView {
    let Some(control) = CancelControl::from_context() else {
        return ().into_any();
    };
    view! {
        <button
            type="button"
            data-testid="cancel-backup-button"
            class=class
            disabled=move || control.step.get() == CancelStep::Cancelling
            on:click=move |_| control.act(CancelAction::Tap)
        >
            {move || control.step.get().button_label()}
        </button>
    }
    .into_any()
}

/// The "Stop this backup?" sheet, mounted once by the shell. "Stop backup"
/// cancels through the desktop's [`cancel_running_backup`] (same toasts);
/// "Keep going" (or back, drag, backdrop) closes it with the run going on.
#[component]
pub(crate) fn PhoneCancelSheetHost() -> impl IntoView {
    let Some(control) = CancelControl::from_context() else {
        return ().into_any();
    };
    let confirm = move |_| {
        control.act(CancelAction::Confirm);
        spawn_local(async move {
            cancel_running_backup().await;
            control.act(CancelAction::Done);
        });
    };
    // Memo: only opening and closing re-render the sheet, never a progress
    // update or a step change that keeps it open.
    let open = Memo::new(move |_| control.step.get() == CancelStep::Asking);
    (move || {
        open.get().then(|| {
            view! {
                <PhoneConfirmSheet
                    title=RUN_STOP_TITLE
                    body=RUN_STOP_BODY
                    confirm_label=RUN_STOP_CONFIRM
                    destructive=true
                    cancel_label=RUN_STOP_KEEP
                    on_confirm=Callback::new(confirm)
                    on_cancel=Callback::new(move |_| control.act(CancelAction::Keep))
                />
            }
        })
    })
    .into_any()
}

thread_local! {
    /// A diagnostics-offer lookup is on its way (the outcome views render
    /// again on every progress update; one lookup is enough).
    static DIAGNOSTICS_LOOKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// F-18: offers diagnostics for the run that just failed, from its outcome
/// card. Finds the run's job (as View report does), then offers only if the
/// card still shows that failure and the job was never offered
/// ([`failure_offer`]). Does nothing for a success, a cancel or "up to date".
fn offer_diagnostics_after_run(bp: ReadSignal<BackupProgress>, config_id: Option<Uuid>) {
    let shows_failure =
        |p: &BackupProgress| !p.is_running && is_failure_outcome(p.outcome.as_ref());
    if !bp.with_untracked(shows_failure) || DIAGNOSTICS_LOOKUP.with(|f| f.replace(true)) {
        return;
    }
    let Some(offer) = DiagnosticsOffer::from_context() else {
        DIAGNOSTICS_LOOKUP.with(|f| f.set(false));
        return;
    };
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
        DIAGNOSTICS_LOOKUP.with(|f| f.set(false));
        let job = match result {
            Ok(resp) => report_job_for(&resp.jobs, config_id),
            // Not offering is the safe side: the report is still in About.
            Err(e) => {
                leptos::logging::warn!("Diagnostics offer: job lookup failed: {e:?}");
                None
            }
        };
        // The run may have moved on while the list loaded.
        let still_failed = bp.try_with_untracked(shows_failure).unwrap_or(false);
        if let Some(job) = failure_offer(job, still_failed, already_asked) {
            offer.offer_failed_backup(job);
        }
    });
}

/// Opens the report of the run that just ended: the newest job of
/// `config_id` (or the newest job when `None`). Shows a retryable error in
/// `report_error` when the list can't be loaded or has no such job.
fn open_finished_report(
    nav: MobileNav,
    config_id: Option<Uuid>,
    opening: RwSignal<bool>,
    report_error: RwSignal<Option<String>>,
) {
    report_error.set(None);
    opening.set(true);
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
}

/// The outcome card on top of Back up now for the run of `config_id` that
/// ended: state, detail, files, size, View report and (for an expired storage
/// login) Reconnect storage.
#[component]
fn FinishedRunCardView(card: FinishedRunCard, config_id: Uuid, reconnect: bool) -> impl IntoView {
    let Some(nav) = use_context::<MobileNav>() else {
        leptos::logging::error!("FinishedRunCardView: MobileNav context missing");
        return ().into_any();
    };
    let report_error = RwSignal::new(None::<String>);
    let opening = RwSignal::new(false);
    let open_report = move || open_finished_report(nav, Some(config_id), opening, report_error);
    if let Some((bp, _)) = use_context::<BackupProgressSignal>() {
        offer_diagnostics_after_run(bp, Some(config_id));
    }
    view! {
        <div class=card.class role="status" data-testid="mobile-run-outcome">
            <p class="mob-card-title">{card.title}</p>
            <p>{card.detail}</p>
            {card.files.map(|f| view! { <p data-testid="mobile-run-outcome-files">{f}</p> })}
            <p class="mob-hint" data-testid="mobile-run-outcome-size">{card.size}</p>
        </div>
        {move || report_error.get().map(|m| view! {
            <FlowError message=m on_retry=Callback::new(move |_| open_report()) />
        })}
        <button
            type="button"
            class="mob-btn mob-btn-secondary"
            data-testid="mobile-run-outcome-view-report"
            disabled=move || opening.get()
            on:click=move |_| open_report()
        >
            {VIEW_REPORT_LABEL}
        </button>
        {reconnect.then(|| view! {
            <button
                type="button"
                class="mob-btn mob-btn-secondary"
                data-testid="mobile-run-outcome-reconnect"
                on:click=move |_| nav.push(Route::Settings(SettingsPage::Storage))
            >
                {RUN_RECONNECT_STORAGE}
            </button>
        })}
    }
    .into_any()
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
        let config_id = bp.with_untracked(|p| p.active_config_id);
        open_finished_report(nav, config_id, opening, report_error);
    };

    (move || {
        if bp.with(|p| p.is_running) {
            return view! {
                <div class="mob-card" role="status" data-testid="mobile-active-job-running">
                    <p class="mob-card-title">{move || bp.with(|p| p.phase.clone())}</p>
                    <p class="mob-hint">
                        {move || configs.with(|c| bp.with(|p| running_backup_identity(p, c).0))}
                    </p>
                    <p data-testid="mobile-active-job-files">{move || bp.with(|p| live_files_done(p.completed_files, p.total_files, p.failed_files))}</p>
                    <MobileProgressBar value=Signal::derive(move || bp.with(|p| p.processed_percent())) />
                    {move || {
                        // The file inside the folder (F-5), not its sandbox path.
                        let current = bp.with(|p| p.current_file.clone());
                        let folder = configs.with(|c| bp.with(|p| running_backup_identity(p, c).1));
                        (!current.is_empty()).then(|| {
                            let shown = current_file_text(&current, folder.as_deref());
                            view! { <p class="mob-hint mob-ellipsis">{shown}</p> }
                        })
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
        let reason = RunFailures::from_context().and_then(|f| f.shared());
        let card = bp.with(|p| outcome_card(p, reason));
        if card.is_some() {
            offer_diagnostics_after_run(bp, bp.with_untracked(|p| p.active_config_id));
        }
        match card {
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
    let Some(store) = FilesStore::from_context() else {
        leptos::logging::error!("ActiveJobScreen: context missing");
        return ().into_any();
    };
    store.ensure_configs();
    let configs = Signal::derive(move || {
        store
            .configs
            .with(|c| c.ready().cloned().unwrap_or_default())
    });
    let keep_open = keep_open_note(session_platform());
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
    let keep_open = keep_open_note(session_platform());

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

    // The folder this screen last started a backup for: its outcome card is
    // shown after the run ends, until the next start.
    let ran_here = RwSignal::new(None::<Uuid>);
    // Fix H: the start was refused because the folder can't be read, and the
    // folder check after a run that found nothing (per folder).
    let start_unreadable = RwSignal::new(false);
    let after_check = RwSignal::new(None::<(Uuid, FolderReadable)>);
    let checking = StoredValue::new(false);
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
        let Some(source_dir) = folders.with_untracked(|f| {
            f.ready().and_then(|list| {
                list.iter()
                    .find(|c| c.config_id == id)
                    .map(|c| c.source_directory.clone())
            })
        }) else {
            return;
        };
        busy.set(true);
        start_error.set(None);
        start_unreadable.set(false);
        // The next start hides the last run's outcome card and its check.
        ran_here.set(None);
        after_check.set(None);
        spawn_local(async move {
            match start_phone_backup(id, &source_dir, set_bp).await {
                Ok(()) => {
                    let _ = ran_here.try_set(Some(id));
                    if can_keep_awake
                        && keep_awake.try_get_untracked().unwrap_or(false)
                        && let Some(holder) = awake_holder
                    {
                        // Held by the shell until the run stops or the app
                        // locks, wherever the user goes meanwhile.
                        holder.take(bp.try_with_untracked(|p| p.is_running).unwrap_or(false));
                    }
                }
                // Fix H: a folder the phone can't read never starts.
                Err(StartRefused::Unreadable) => {
                    let _ = start_unreadable.try_set(true);
                }
                Err(StartRefused::Failed(e)) => {
                    let _ = start_error.try_set(Some(start_error_message(&e)));
                }
            }
            let _ = busy.try_set(false);
        });
    };

    // Fix H: a run started here that found nothing to back up: check the
    // folder before "All files are up to date" shows. Once per run.
    Effect::new(move || {
        let Some(id) = ran_here.get() else {
            return;
        };
        if !bp.with(ended_up_to_date) || after_check.get().is_some() || checking.get_value() {
            return;
        }
        let Some(source_dir) = folders.with_untracked(|f| {
            f.ready().and_then(|list| {
                list.iter()
                    .find(|c| c.config_id == id)
                    .map(|c| c.source_directory.clone())
            })
        }) else {
            return;
        };
        checking.set_value(true);
        spawn_local(async move {
            let readable = check_folder_readable(&source_dir).await;
            checking.try_set_value(false);
            // A newer start cleared the run meanwhile: drop the answer.
            if ran_here.try_get_untracked().flatten() == Some(id) {
                let _ = after_check.try_set(Some((id, readable)));
            }
        });
    });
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
                            // The radio picks the folder; the path under it
                            // opens the full path (Fix Q): sibling buttons.
                            <div class="mob-row">
                                <div class="mob-row-stack">
                                    <button
                                        type="button"
                                        class="mob-row-main"
                                        role="radio"
                                        aria-checked=move || (chosen.get() == Some(id)).to_string()
                                        data-testid="mobile-run-folder"
                                        disabled=move || bp.with(|p| p.is_running)
                                        on:click=move |_| chosen.set(Some(id))
                                    >
                                        <span class="mob-row-text">
                                            <span class="mob-row-label mob-truncate">{c.display_name.clone()}</span>
                                        </span>
                                    </button>
                                    <PathLabel path=c.source_directory.clone() name=c.display_name.clone() leaf=LeafMode::Omit />
                                </div>
                            </div>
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
        // For the can't-read note's Choose folder again (iOS).
        let start_dir = folder.source_directory.clone();
        let view_now = bp.with(|p| run_view(p, id, ran_here.get()));
        let header = view! {
            <div class="mob-card" data-testid="mobile-run-folder-card">
                <p class="mob-card-title">{folder.display_name.clone()}</p>
                <PathLabel path=folder.source_directory.clone() name=folder.display_name.clone() leaf=LeafMode::Omit />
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
        // The ended run's outcome, on top of the form (Finished only). A run
        // that found nothing waits for the folder check (fix H).
        let check = after_check
            .get()
            .filter(|(checked, _)| *checked == id)
            .map(|(_, readable)| readable);
        let finished = (view_now == RunView::Finished).then(|| {
            match after_run(bp.with(ended_up_to_date), check) {
                AfterRun::Checking => view! {
                    <p class="mob-status" role="status" data-testid="mobile-run-checking-folder">
                        {RUN_CHECKING_FOLDER}
                    </p>
                }
                .into_any(),
                AfterRun::Unreadable => view! {
                    <FolderUnreadableNote
                        testid="mobile-run-folder-unreadable"
                        source_dir=folder.source_directory.clone()
                        // The folder was chosen again: drop the stale outcome
                        // so the form shows and the next start checks again.
                        on_recheck=Callback::new(move |_| {
                            ran_here.set(None);
                            after_check.set(None);
                        })
                    />
                }
                .into_any(),
                AfterRun::Outcome => bp
                    .with(|p| {
                        let reason = RunFailures::from_context().and_then(|f| f.shared());
                        finished_run_card(p, reason).map(|card| (card, offers_reconnect(p)))
                    })
                    .map(|(card, reconnect)| {
                        view! { <FinishedRunCardView card=card config_id=id reconnect=reconnect /> }
                    })
                    .into_any(),
            }
        });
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
            {finished}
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
            {move || start_unreadable.get().then(|| view! {
                <FolderUnreadableNote
                    testid="mobile-run-start-unreadable"
                    source_dir=start_dir.clone()
                    on_recheck=Callback::new(move |_| start_unreadable.set(false))
                />
            })}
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
    /// folder's run shows the live panel.
    #[test]
    fn run_view_follows_the_running_backup() {
        let me = Uuid::now_v7();
        let idle = BackupProgress::default();
        assert_eq!(run_view(&idle, me, None), RunView::Idle);

        let other = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        assert_eq!(
            run_view(&other, me, Some(me)),
            RunView::Blocked("Another backup is running")
        );

        let mine = BackupProgress {
            is_running: true,
            active_config_id: Some(me),
            ..BackupProgress::default()
        };
        assert_eq!(run_view(&mine, me, Some(me)), RunView::Live);
    }

    /// Walkthrough bug: when a run ended, Back up now fell back to the plain
    /// form. Every end event clears `active_config_id`, so the old check
    /// (which needed it to still name this folder) never matched. The screen
    /// now remembers the folder it started, and shows the outcome for it.
    #[test]
    fn ended_run_started_here_shows_its_outcome() {
        let me = Uuid::now_v7();
        let mut bp = BackupProgress {
            is_running: true,
            active_config_id: Some(me),
            ..BackupProgress::default()
        };
        crate::state::apply_backup_event(
            &mut bp,
            api_types::backup::BackupResult::Cancelled { files_completed: 4 },
        );
        assert_eq!(bp.active_config_id, None);
        assert_eq!(run_view(&bp, me, Some(me)), RunView::Finished);
        // Not started here (or the next start was tapped): just the form.
        assert_eq!(run_view(&bp, me, None), RunView::Idle);
        // Started here for another folder, then the user picked this one.
        assert_eq!(run_view(&bp, me, Some(Uuid::now_v7())), RunView::Idle);
        // The next run is under way: live progress again, no card.
        let next = BackupProgress {
            is_running: true,
            active_config_id: Some(me),
            ..BackupProgress::default()
        };
        assert_eq!(run_view(&next, me, Some(me)), RunView::Live);
        assert_eq!(finished_run_card(&next, None), None);
    }

    /// The outcome card of each ending: state, detail, files and size. A
    /// cancel says "Backup cancelled. Run it again to finish the rest." and
    /// never counts the interrupted file as failed.
    #[test]
    fn finished_run_card_per_outcome() {
        let base = BackupProgress {
            total_files: 10,
            completed_files: 10,
            uploaded_bytes: 2048,
            ..BackupProgress::default()
        };

        let done = finished_run_card(
            &BackupProgress {
                outcome: Some(BackupOutcome::Succeeded),
                ..base.clone()
            },
            None,
        )
        .expect("success card");
        assert_eq!(done.title, "Completed");
        assert_eq!(done.class, "mob-status");
        assert_eq!(done.files.as_deref(), Some("10 of 10 files backed up"));
        assert_eq!(done.size, "2.0 KB stored");

        let partial = finished_run_card(
            &BackupProgress {
                outcome: Some(BackupOutcome::CompletedWithErrors {
                    failed: 2,
                    total: 10,
                }),
                completed_files: 8,
                failed_files: 2,
                ..base.clone()
            },
            None,
        )
        .expect("partial card");
        assert_eq!(partial.title, "Completed with errors");
        assert!(partial.class.contains("mob-status-warning"));
        assert_eq!(
            partial.files.as_deref(),
            Some("8 of 10 files backed up, 2 failed")
        );

        let failed = finished_run_card(
            &BackupProgress {
                outcome: Some(BackupOutcome::Failed("disk full".into())),
                completed_files: 3,
                ..base.clone()
            },
            None,
        )
        .expect("failed card");
        assert_eq!(failed.title, "Backup failed");
        assert_eq!(failed.detail, "disk full");
        assert!(failed.class.contains("mob-status-error"));

        let cancelled = finished_run_card(
            &BackupProgress {
                outcome: Some(BackupOutcome::Cancelled),
                completed_files: 4,
                failed_files: 1,
                ..base.clone()
            },
            None,
        )
        .expect("cancel card");
        assert_eq!(cancelled.title, "Cancelled");
        assert_eq!(cancelled.detail, RUN_CANCELLED_DETAIL);
        assert_eq!(
            cancelled.detail,
            "Backup cancelled. Run it again to finish the rest."
        );
        assert_eq!(cancelled.files.as_deref(), Some("4 of 10 files backed up"));

        // Nothing new found: the up-to-date card, with no files line.
        let up_to_date = finished_run_card(
            &BackupProgress {
                outcome: Some(BackupOutcome::Succeeded),
                ..BackupProgress::default()
            },
            None,
        )
        .expect("up to date card");
        assert_eq!(up_to_date.title, RUN_UP_TO_DATE_TITLE);
        assert_eq!(up_to_date.files, None);

        // No run ended: no card.
        assert_eq!(finished_run_card(&BackupProgress::default(), None), None);
    }

    /// F-16: SFTP down, all 4 files failed. Core says "completed with
    /// errors", the phone card says "Backup failed / Nothing was backed up"
    /// with the shared reason (or the report pointer without one). One saved
    /// file keeps "Completed with errors".
    #[test]
    fn run_that_saved_nothing_is_a_failure() {
        let all_failed = BackupProgress {
            outcome: Some(BackupOutcome::CompletedWithErrors {
                failed: 4,
                total: 4,
            }),
            total_files: 4,
            completed_files: 0,
            failed_files: 4,
            ..BackupProgress::default()
        };
        let reason = Some(crate::mobile::copy::FAILURE_UNREACHABLE_PLAIN);
        let card = finished_run_card(&all_failed, reason).expect("card");
        assert_eq!(card.title, "Backup failed");
        assert!(card.class.contains("mob-status-error"));
        assert_eq!(
            card.detail,
            "Nothing was backed up. CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected. Your files are unchanged."
        );
        assert_eq!(
            card.files.as_deref(),
            Some("0 of 4 files backed up, 4 failed")
        );
        let (_, title, detail) = outcome_card(&all_failed, None).expect("card");
        assert_eq!(title, "Backup failed");
        assert_eq!(
            detail,
            "Nothing was backed up. Open the report to see why. Your files are unchanged."
        );

        let one_saved = BackupProgress {
            outcome: Some(BackupOutcome::CompletedWithErrors {
                failed: 3,
                total: 4,
            }),
            completed_files: 1,
            failed_files: 3,
            ..all_failed
        };
        let card = finished_run_card(&one_saved, reason).expect("card");
        assert_eq!(card.title, "Completed with errors");
        // One file was saved: "the other file", not "the others" (F-19).
        assert!(
            card.detail
                .starts_with("3 of 4 files couldn't be backed up. The other file is safe."),
            "{}",
            card.detail
        );
    }

    /// F-19: a one-file run said "All 1 files were backed up." on the
    /// result card; the phone now says "1 file was backed up.".
    #[test]
    fn one_file_run_says_one_file() {
        let one = BackupProgress {
            outcome: Some(BackupOutcome::Succeeded),
            total_files: 1,
            completed_files: 1,
            ..BackupProgress::default()
        };
        let card = finished_run_card(&one, None).expect("card");
        assert_eq!(card.title, "Completed");
        assert_eq!(card.detail, "1 file was backed up.");
        assert_eq!(card.files.as_deref(), Some("1 of 1 file backed up"));

        let two = BackupProgress {
            total_files: 2,
            completed_files: 2,
            ..one.clone()
        };
        let card = finished_run_card(&two, None).expect("card");
        assert_eq!(card.detail, "All 2 files were backed up.");

        let one_failed = BackupProgress {
            outcome: Some(BackupOutcome::CompletedWithErrors {
                failed: 1,
                total: 2,
            }),
            total_files: 2,
            completed_files: 1,
            failed_files: 1,
            ..BackupProgress::default()
        };
        let card = finished_run_card(&one_failed, None).expect("card");
        assert!(
            card.detail
                .starts_with("1 of 2 files couldn't be backed up. The other file is safe."),
            "{}",
            card.detail
        );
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

    /// Walkthrough bug: the sheet closed by itself while a run progressed.
    /// Progress updates of a running backup never change the step, however
    /// many arrive; only the run ending closes an open sheet (nothing left to
    /// stop), and a cancel on its way is left to finish.
    #[test]
    fn open_sheet_survives_progress_updates() {
        let mut step = CancelStep::Idle.next(CancelAction::Tap);
        for _ in 0..500 {
            step = step.after_progress(true);
        }
        assert_eq!(step, CancelStep::Asking);
        assert_eq!(step.after_progress(false), CancelStep::Idle);
        let cancelling = step.next(CancelAction::Confirm);
        assert_eq!(cancelling.after_progress(true), CancelStep::Cancelling);
        assert_eq!(cancelling.after_progress(false), CancelStep::Cancelling);
        assert_eq!(CancelStep::Idle.after_progress(true), CancelStep::Idle);
    }

    /// The confirm sheet's words.
    #[test]
    fn cancel_sheet_wording() {
        assert_eq!(RUN_STOP_TITLE, "Stop this backup?");
        assert_eq!(RUN_STOP_BODY, "Files already uploaded are kept.");
        assert_eq!(RUN_STOP_CONFIRM, "Stop backup");
        assert_eq!(RUN_STOP_KEEP, "Keep going");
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
        assert_eq!(outcome_card(&running, None), None);
        assert_eq!(outcome_card(&BackupProgress::default(), None), None);

        let cancelled = BackupProgress {
            outcome: Some(BackupOutcome::Cancelled),
            total_files: 10,
            completed_files: 4,
            ..BackupProgress::default()
        };
        let (class, title, detail) = outcome_card(&cancelled, None).expect("cancel card");
        assert_eq!(title, "Cancelled");
        assert_eq!(detail, BACKUP_CANCELLED_SUMMARY);
        assert!(class.contains("mob-status-warning"));

        let up_to_date = BackupProgress {
            outcome: Some(BackupOutcome::Succeeded),
            total_files: 0,
            ..BackupProgress::default()
        };
        let (_, title, detail) = outcome_card(&up_to_date, None).expect("up to date card");
        assert_eq!(title, RUN_UP_TO_DATE_TITLE);
        assert_eq!(detail, RUN_UP_TO_DATE_DETAIL);

        let failed = BackupProgress {
            outcome: Some(BackupOutcome::Failed("disk full".into())),
            ..BackupProgress::default()
        };
        let (class, title, detail) = outcome_card(&failed, None).expect("failed card");
        assert_eq!(title, "Backup failed");
        assert_eq!(detail, "disk full");
        assert!(class.contains("mob-status-error"));
    }

    /// A backup stopped because the connection to the CloudLess server kept
    /// failing through core's retries (the iPhone was locked mid-backup) shows
    /// the plain "connection was interrupted" sentence, not the raw reqwest
    /// text with its URL. The reason is the exact text core writes.
    #[test]
    fn interrupted_connection_failure_reads_in_plain_words() {
        let failed = BackupProgress {
            outcome: Some(BackupOutcome::Failed(format!(
                "Network error: {}: error sending request for url (http://host:9099/api/backup_job/file/create)",
                api_types::backup::API_CONNECTION_INTERRUPTED_MESSAGE
            ))),
            ..BackupProgress::default()
        };
        let (class, title, detail) = outcome_card(&failed, None).expect("failed card");
        assert_eq!(title, "Backup failed");
        assert_eq!(
            detail,
            "The connection was interrupted, for example because the phone was locked or went offline. Run the backup again to continue."
        );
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
}
