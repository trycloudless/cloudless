//! Home tab of the phone shell (wireframe 13): are this phone's files safe,
//! and since when.
//!
//! The status uses the desktop rules and wording from
//! [`dashboard_status`](crate::components::main_layout::dashboard_status), so
//! the phone and the desktop judge protection the same way. On top of those
//! the phone adds:
//! - the stale state (decision 6, [`STALE_AFTER_DAYS`]), only after a first
//!   successful backup;
//! - "Backup interrupted" with Resume when a backup of this phone stopped
//!   before it finished (decision 10: Lock cancels a running backup);
//! - the restore-only state of a replaced phone (decision 9).
//!
//! A failed load shows the error with Retry and never a made-up "not set up"
//! or "protected". Back up now (25), the running backup's detail (14) and
//! the reports (27) are their own screens (screens/run.rs, screens/reports.rs);
//! the interrupted restore banner opens screen 20.

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use std::collections::{HashMap, HashSet};

use api_types::backup_job::{
    BackupJobSummary, DecryptedBackupJobDetail, DecryptedBackupJobDetailResponse,
    GetBackupJobDetailRequest, GetLatestBackupJobResponse, GetResumableBackupJobRequest,
    GetResumableBackupJobResponse, ResumableBackupJob, display_job_status,
};
use api_types::dashboard::GetDashboardStatsResponse;
use api_types::restore_job::{
    GetLatestRestoreJobResponse, InterruptedRestoreSummary, RestoreJobSummary,
};
use chrono::{DateTime, Utc};
use leptos::prelude::*;
use shared_ui::mobile::ListRow;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::common::{
    TauriClientError, format_relative_time, tauri_invoke, tauri_invoke_no_args,
};
use crate::components::main_layout::backup_progress_card::{
    eta_line, running_backup_identity, use_backup_eta,
};
use crate::components::main_layout::backup_report_model::{
    backup_status_label, is_cancelled_backup, remember_cancelled,
};
use crate::components::main_layout::dashboard_status::{
    FIRST_BACKUP_DETAIL, FIRST_BACKUP_TITLE, NOT_SET_UP_DETAIL, NOT_SET_UP_TITLE, PROTECTED_TITLE,
    ProtectionInputs, ProtectionStatus, RUNNING_TITLE, VIEW_REPORT_LABEL, active_config_ids,
    attention_headline, is_stale, last_ok_text, latest_job_per_config, protection_status,
    sole_failed_latest_job, unknown_headline,
};
use crate::components::main_layout::interrupted_restore_banner::interrupted_restore_message;
use crate::mobile::copy::{
    BACK_UP_NOW_LABEL, BROWSE_FILES_LABEL, HOME_ACTIVITY_HEAD, HOME_ACTIVITY_RUNNING,
    HOME_INTERRUPTED_TITLE, HOME_NO_ACTIVITY, HOME_OFFLINE_LAST_OK, HOME_RESTORE_OPEN,
    HOME_STALE_DETAIL, HOME_STALE_TITLE, HOME_STATS_LABEL, NOTHING_SAVED_SEE_REPORT,
    OFFLINE_NOTICE, PHONE_RETIRED_MESSAGE, RESUME_LABEL, TAB_LABELS, count_text, files_backed_up,
    home_files_protected, home_folder_needs_attention, home_interrupted_detail, home_stored,
    keep_open_note, live_files_done, session_platform,
};
use crate::mobile::flow::{FlowError, online_signal};
use crate::mobile::folder_readable::{
    FolderReadable, FolderUnreadableNote, StartRefused, check_folder_readable, start_phone_backup,
};
use crate::mobile::nav::{Route, Tab};
use crate::mobile::run_outcome::{NothingSaved, nothing_saved};
use crate::mobile::screens::reports::{
    backup_files_failed, job_failure_reason, phone_job_status, remember_nothing_saved,
};
use crate::mobile::screens::run::PhoneCancelBackupButton;
use crate::mobile::screens::run::runnable_folders;
use crate::mobile::shell::MobileNav;
use crate::state::{
    BackupProgress, BackupProgressSignal, IsUnlockedSignal, LoadState, RestoreOutcome,
    RestoreProgressSignal, SessionSignal,
};

// ── View model (pure, unit tested) ───────────────────────────────────

/// A backup of this phone that stopped before it finished and can be
/// continued: the server still has its job open (`running` or `interrupted`)
/// while nothing runs on the phone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InterruptedBackup {
    /// Folder (backup config) of the stopped job; Resume backs it up again.
    pub(crate) config_id: Uuid,
    /// Name of the folder, for the card's sentence.
    pub(crate) name: String,
    /// Files the job had finished.
    pub(crate) done: usize,
    /// Files the job had found (0 while unknown).
    pub(crate) total: i64,
}

/// What the status card of Home shows, most urgent first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HomeCard {
    /// A backup runs on this phone now: the live progress card.
    Running,
    /// This phone was replaced (decision 9): restore only.
    RestoreOnly,
    /// A backup of this phone stopped before it finished: Resume.
    Interrupted(InterruptedBackup),
    /// No folder of this phone is backed up.
    NotSetUp,
    /// Folders are set up but none has finished a backup ("Ready for first
    /// backup"); never stale.
    FirstBackup,
    /// The server shows a backup of this phone running, but none runs here
    /// and none is left to resume (it finished a moment ago). Shown with the
    /// desktop wording until the next load.
    InProgress,
    /// Every folder's latest backup succeeded, recently.
    Protected,
    /// Every folder's latest backup succeeded, but the last success is older
    /// than [`STALE_AFTER_DAYS`]. Outranks Protected (decision 6).
    Stale,
    /// A folder's latest backup failed (`latest_failed`) or finished with
    /// errors.
    Attention { latest_failed: bool },
    /// The history loaded doesn't reach some folders' latest backup.
    Unknown { unresolved: usize },
    /// A folder of this phone can't be read now (permission off, folder
    /// gone): its backups find nothing, so the phone is not protected
    /// (walkfix 3, fix H). `name` is the folder's display name.
    FolderUnreadable { name: String },
}

/// [`home_card`] with the folder check: a folder this phone can't read
/// outranks every status that would claim (or promise) protection, among
/// them "This device is protected" and Resume, whose start would be refused.
/// A live run, a replaced phone, no folder, and a run the server still shows
/// are kept: they are facts the check doesn't change.
pub(crate) fn home_card_with_folders(card: HomeCard, unreadable: Option<&str>) -> HomeCard {
    match (card, unreadable) {
        (
            card @ (HomeCard::Running
            | HomeCard::RestoreOnly
            | HomeCard::NotSetUp
            | HomeCard::InProgress),
            _,
        ) => card,
        (_, Some(name)) => HomeCard::FolderUnreadable {
            name: name.to_string(),
        },
        (card, None) => card,
    }
}

/// Pick the status card from the desktop protection status and the facts
/// only the phone knows. `local_running` is the live progress of this phone;
/// `interrupted` the stopped job found for one of its folders, if any.
pub(crate) fn home_card(
    status: &ProtectionStatus,
    local_running: bool,
    restore_only: bool,
    interrupted: Option<&InterruptedBackup>,
    now: DateTime<Utc>,
) -> HomeCard {
    // A live backup is the most direct fact; it also has the Cancel button.
    if local_running {
        return HomeCard::Running;
    }
    // A replaced phone can't back up, so it is never offered Resume.
    if restore_only {
        return HomeCard::RestoreOnly;
    }
    if let Some(stopped) = interrupted {
        return HomeCard::Interrupted(stopped.clone());
    }
    match status {
        ProtectionStatus::NotSetUp => HomeCard::NotSetUp,
        ProtectionStatus::NeverBackedUp => HomeCard::FirstBackup,
        ProtectionStatus::Running { .. } => HomeCard::InProgress,
        ProtectionStatus::Healthy { last_ok } if is_stale(*last_ok, now) => HomeCard::Stale,
        ProtectionStatus::Healthy { .. } => HomeCard::Protected,
        ProtectionStatus::Attention { latest_failed, .. } => HomeCard::Attention {
            latest_failed: *latest_failed,
        },
        ProtectionStatus::Unknown { unresolved } => HomeCard::Unknown {
            unresolved: *unresolved,
        },
    }
}

/// The large "last successful backup" line under the card. `None` when the
/// status can't say (Unknown): "No successful backup yet" would be a guess.
pub(crate) fn home_last_ok_line(status: &ProtectionStatus) -> Option<String> {
    match status {
        ProtectionStatus::NotSetUp | ProtectionStatus::NeverBackedUp => Some(last_ok_text(None)),
        ProtectionStatus::Healthy { last_ok } => Some(last_ok_text(Some(*last_ok))),
        ProtectionStatus::Attention { last_ok, .. } | ProtectionStatus::Running { last_ok } => {
            Some(last_ok_text(*last_ok))
        }
        ProtectionStatus::Unknown { .. } => None,
    }
}

/// The job "View report" opens for the Attention card: the newest latest job
/// among this phone's active folders that failed or finished with errors.
pub(crate) fn attention_report_job(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
    jobs: &[BackupJobSummary],
) -> Option<Uuid> {
    let active = active_config_ids(configs, physical_device_id);
    let device_jobs: Vec<&BackupJobSummary> = jobs
        .iter()
        .filter(|j| active.contains(&j.backup_config_id))
        .collect();
    latest_job_per_config(&device_jobs)
        .into_values()
        .filter(|j| matches!(j.status.as_str(), "failed" | "completed_with_errors"))
        .max_by_key(|j| j.started_at)
        .map(|j| j.id)
}

/// The stopped job to offer Resume for, from the open jobs found for this
/// phone's folders: the newest one, named after its folder.
pub(crate) fn pick_interrupted(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    found: &[ResumableBackupJob],
) -> Option<InterruptedBackup> {
    let newest = found.iter().max_by_key(|r| r.job.started_at)?;
    let name = configs
        .iter()
        .find(|c| c.config_id == newest.job.backup_config_id)
        .map(|c| c.display_name.clone())
        .unwrap_or_default();
    Some(InterruptedBackup {
        config_id: newest.job.backup_config_id,
        name,
        done: newest.completed_blind_indexes.len(),
        total: i64::from(newest.job.total_files),
    })
}

/// Error line when Resume couldn't start the backup. A plan limit reads as a
/// plain fact with no purchase or upgrade wording on the phone (the server
/// sentence may carry it); anything else uses the desktop "Couldn't start the
/// backup." sentence (wireframe 25).
pub(crate) fn start_error_message(e: &TauriClientError) -> String {
    match e {
        // proposed copy
        TauriClientError::LimitReached { .. } => {
            "Couldn't start the backup: this account has reached a limit of its plan.".to_string()
        }
        other => format!("Couldn't start the backup. {}", other.user_message()),
    }
}

/// What Home shows of one backup job's report: whether it was a cancel, how
/// many files really failed (a cancel's interrupted file does not count, as
/// in the phone report) and how many were fully uploaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JobOutcome {
    pub cancelled: bool,
    pub real_failures: i32,
    pub files_backed_up: i32,
    /// Plain sentence every really failed file shares (F-16/F-17), if any.
    pub reason: Option<&'static str>,
}

impl JobOutcome {
    /// F-16: "Backup failed / Nothing was backed up ..." when a job in
    /// `status` is stored as completed with errors but saved no file (and was
    /// not a cancel). The same rule as the report's
    /// [`report_nothing_saved`](crate::mobile::screens::reports::report_nothing_saved).
    pub(crate) fn nothing_saved(&self, status: &str) -> Option<NothingSaved> {
        if status != "completed_with_errors" {
            return None;
        }
        nothing_saved(
            i64::from(self.files_backed_up),
            i64::from(self.real_failures),
            self.cancelled,
            self.reason,
            NOTHING_SAVED_SEE_REPORT,
        )
    }
}

/// [`JobOutcome`] of a job's report. "Files backed up" is the files fully
/// uploaded (`total_files_succeeded`), the definition the Back up now outcome
/// card uses too (`completed_files`), so the two screens agree.
pub(crate) fn job_outcome(job: &DecryptedBackupJobDetail) -> JobOutcome {
    JobOutcome {
        cancelled: is_cancelled_backup(&job.status, job.error_message.as_deref()),
        real_failures: backup_files_failed(job),
        files_backed_up: job.total_files_succeeded.max(0),
        reason: job_failure_reason(job),
    }
}

/// Headline of the Attention card, and whether it is neutral (a neutral card
/// offers Resume). A cancel with no file that really failed is a cancel:
/// "Your last backup was cancelled..." with Resume. A real failure, a cancel
/// whose run also had real failures, or a job whose report is not in yet is
/// "Your latest backup failed" with View report only.
///
/// F-16: when no folder's latest job failed outright and the job "View
/// report" opens finished with errors without saving a file
/// (`report_nothing_saved`), the card says "Backup failed" with the
/// "Nothing was backed up ..." text instead of "finished with errors".
/// Returns the headline, whether it is neutral, and the text under it.
pub(crate) fn home_attention(
    latest_failed: bool,
    outcome: Option<JobOutcome>,
    report_nothing_saved: Option<NothingSaved>,
) -> (&'static str, bool, Option<String>) {
    if !latest_failed && let Some(copy) = report_nothing_saved {
        return (copy.headline, false, Some(copy.text));
    }
    let clean_cancel = outcome.map(|o| o.cancelled && o.real_failures == 0);
    let (headline, neutral) = attention_headline(latest_failed, clean_cancel);
    (headline, neutral, None)
}

/// "Backup: Completed" / "142 files backed up · 12 MB uploaded · 2 h ago" of
/// the backup activity row (wireframe 13), as label and detail.
///
/// `outcome` is the job's report, once Home has it: a run the user stopped is
/// stored as failed, and the phone must say "Cancelled" for it, as the reports
/// do ([`backup_status_label`]), never "Failed". The files count is files
/// fully uploaded ([`job_outcome`]); until the report is in it is left out
/// rather than showing a count with another meaning.
pub(crate) fn backup_activity_text(
    job: &BackupJobSummary,
    outcome: Option<JobOutcome>,
) -> (String, String) {
    let cancelled = outcome.is_some_and(|o| o.cancelled);
    // F-16: a run that saved nothing is "Failed" here too.
    let saved_nothing = outcome.is_some_and(|o| o.nothing_saved(&job.status).is_some());
    let status = phone_job_status(&job.status, saved_nothing);
    let size_and_age = format!(
        "{} uploaded \u{b7} {}",
        shared_ui::utils::format_bytes(job.uploaded_bytes.max(0) as u64),
        format_relative_time(&job.started_at)
    );
    let detail = match outcome {
        Some(o) => format!(
            "{} \u{b7} {size_and_age}",
            files_backed_up(i64::from(o.files_backed_up))
        ),
        None => size_and_age,
    };
    (
        format!("Backup: {}", backup_status_label(status, cancelled)),
        detail,
    )
}

/// F-15: the activity row's detail while `job` runs, in place of the
/// job's zero counters: the live "4 of 6 files done" when this phone runs
/// that folder's backup now, otherwise "Running...". `None` once the job is
/// no longer running (the row then shows its report's numbers).
pub(crate) fn running_activity_detail(
    job: &BackupJobSummary,
    bp: &BackupProgress,
) -> Option<String> {
    if !matches!(job.status.as_str(), "running" | "in_progress") {
        return None;
    }
    let live_here = bp.is_running
        && bp
            .active_config_id
            .is_none_or(|id| id == job.backup_config_id);
    let progress = if live_here {
        live_files_done(bp.completed_files, bp.total_files, bp.failed_files)
    } else {
        HOME_ACTIVITY_RUNNING.to_string()
    };
    Some(format!(
        "{progress} \u{b7} {}",
        format_relative_time(&job.started_at)
    ))
}

/// "Restore: Completed" / "3 files, 4 MB · yesterday" of the restore
/// activity row (wireframe 13).
pub(crate) fn restore_activity_text(job: &RestoreJobSummary) -> (String, String) {
    (
        format!("Restore: {}", display_job_status(&job.status)),
        format!(
            "{}, {} \u{b7} {}",
            count_text(i64::from(job.total_files), "file", "files"),
            shared_ui::utils::format_bytes(job.restored_bytes.max(0) as u64),
            format_relative_time(&job.started_at)
        ),
    )
}

// ── Loading ──────────────────────────────────────────────────────────

/// Ask the server for an open (stopped) backup job of each active folder of
/// this phone, and pick the one to offer Resume for.
async fn find_interrupted_backup(
    configs: Vec<DecryptedBackupConfigWithRemoteStorage>,
    physical_device_id: String,
) -> Result<Option<InterruptedBackup>, String> {
    let mut found = Vec::new();
    for config_id in active_config_ids(&configs, &physical_device_id) {
        let resp = tauri_invoke::<_, GetResumableBackupJobResponse>(
            "get_resumable_job_for_config",
            "request",
            GetResumableBackupJobRequest {
                backup_config_id: config_id,
            },
        )
        .await
        // proposed copy
        .map_err(|e| {
            format!(
                "Couldn't check for an unfinished backup. {}",
                e.user_message()
            )
        })?;
        found.extend(resp.job);
    }
    Ok(pick_interrupted(&configs, &found))
}

/// Latest backup and latest restore of the account, for Recent Activity (the
/// desktop dashboard's two rows). The backup's outcome comes from
/// [`OutcomeResolver`].
type Activity = (Option<BackupJobSummary>, Option<RestoreJobSummary>);

/// One answer per backup job and status for all of Home (walkfix 3, fix J).
///
/// Before, the activity row and the Attention card each asked "was this job a
/// cancel?" at once through the shared `lookup_cancelled`, which answers
/// `None` to the second caller while the first request is out. The card lost
/// that race, never asked again, and said "failed" for a cancel. Here every
/// reader reads one map, and a job's report is fetched once.
///
/// The key holds the job's status, so a job read while it was running is
/// asked again once it has finished. A failed request is kept as `None` (no
/// retry storm) until Home reloads ([`OutcomeResolver::forget_failures`]).
#[derive(Clone, Copy)]
struct OutcomeResolver {
    known: RwSignal<HashMap<(Uuid, String), Option<JobOutcome>>>,
    pending: StoredValue<HashSet<(Uuid, String)>>,
}

impl OutcomeResolver {
    /// An empty resolver, owned by the Home screen.
    fn new() -> Self {
        Self {
            known: RwSignal::new(HashMap::new()),
            pending: StoredValue::new(HashSet::new()),
        }
    }

    /// The outcome of job `id` in `status`, if its report is in (tracked).
    fn get(&self, id: Uuid, status: &str) -> Option<JobOutcome> {
        self.known
            .with(|known| known.get(&(id, status.to_string())).copied().flatten())
    }

    /// Fetch job `id`'s report once, unless it is known or on its way.
    fn request(&self, id: Uuid, status: &str) {
        let key = (id, status.to_string());
        if self.known.with_untracked(|known| known.contains_key(&key)) {
            return;
        }
        let started = self
            .pending
            .try_update_value(|pending| pending.insert(key.clone()))
            .unwrap_or(false);
        if !started {
            return;
        }
        let (known, pending) = (self.known, self.pending);
        spawn_local(async move {
            let result = tauri_invoke::<_, DecryptedBackupJobDetailResponse>(
                "get_backup_job_detail",
                "request",
                GetBackupJobDetailRequest { id },
            )
            .await;
            let outcome = match result {
                Ok(resp) => {
                    let outcome = job_outcome(&resp.job);
                    // The reports list reuses the cancel answer, and the
                    // "saved nothing" one (F-16).
                    remember_cancelled(id, outcome.cancelled);
                    if resp.job.status == "completed_with_errors" {
                        remember_nothing_saved(
                            id,
                            outcome.nothing_saved(&resp.job.status).is_some(),
                        );
                    }
                    Some(outcome)
                }
                Err(e) => {
                    leptos::logging::warn!(
                        "Couldn't load the report of backup {id}: {}",
                        e.user_message()
                    );
                    None
                }
            };
            pending.try_update_value(|pending| pending.remove(&key));
            let _ = known.try_update(|known| known.insert(key, outcome));
        });
    }

    /// Drop the failed lookups, so a reload asks for them again.
    fn forget_failures(&self) {
        self.known
            .update(|known| known.retain(|_, outcome| outcome.is_some()));
    }
}

/// Load [`Activity`]; the error is the desktop "Couldn't load recent
/// activity." sentence.
async fn load_activity_rows() -> Result<Activity, String> {
    let activity = async {
        let backup =
            tauri_invoke_no_args::<GetLatestBackupJobResponse>("get_latest_backup_job").await?;
        let restore =
            tauri_invoke_no_args::<GetLatestRestoreJobResponse>("get_latest_restore_job").await?;
        Ok::<_, TauriClientError>((backup.job, restore.job))
    }
    .await
    .map_err(|e| format!("Couldn't load recent activity. {}", e.user_message()))?;
    Ok(activity)
}

// ── Screen ───────────────────────────────────────────────────────────

/// Home tab root (wireframe 13).
#[component]
pub fn HomeScreen() -> impl IntoView {
    let (Some((session, _)), Some(is_unlocked), Some((backup_progress, set_backup_progress))) = (
        use_context::<SessionSignal>(),
        use_context::<IsUnlockedSignal>(),
        use_context::<BackupProgressSignal>(),
    ) else {
        leptos::logging::error!("HomeScreen rendered without the session contexts");
        return ().into_any();
    };
    let Some(nav) = use_context::<MobileNav>() else {
        leptos::logging::error!("HomeScreen rendered without MobileNav");
        return ().into_any();
    };
    let online = online_signal();

    let status: RwSignal<LoadState<ProtectionInputs>> = RwSignal::new(LoadState::Loading);
    let interrupted: RwSignal<LoadState<Option<InterruptedBackup>>> =
        RwSignal::new(LoadState::Loading);
    let stats: RwSignal<LoadState<GetDashboardStatsResponse>> = RwSignal::new(LoadState::Loading);
    let activity: RwSignal<LoadState<Activity>> = RwSignal::new(LoadState::Loading);

    // Open jobs of this phone's folders, asked once the configs are known.
    let load_resumable = move |configs: Vec<DecryptedBackupConfigWithRemoteStorage>| {
        interrupted.set(LoadState::Loading);
        let device_id = session.get_untracked().physical_device_id;
        spawn_local(async move {
            let result = find_interrupted_backup(configs, device_id).await;
            let _ = interrupted.try_set(LoadState::from_result(result));
        });
    };

    // Configs and job history (shared with the desktop status bar), then the
    // open jobs. A failure is stored and shown with Retry.
    let load_status = move || {
        status.set(LoadState::Loading);
        let device_id = session.get_untracked().physical_device_id;
        spawn_local(async move {
            let result = crate::components::main_layout::dashboard_status::load_protection_inputs(
                &device_id,
            )
            .await;
            // The open-job check needs the configs; a failure is kept in
            // `status` and shown with Retry, which loads both again.
            let configs = result.as_ref().ok().map(|(configs, _, _)| configs.clone());
            let _ = status.try_set(LoadState::from_result(result));
            if let Some(configs) = configs {
                load_resumable(configs);
            }
        });
    };

    let load_stats = move || {
        stats.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke_no_args::<GetDashboardStatsResponse>("get_dashboard_stats")
                .await
                .map_err(|e| format!("Couldn't load your backup stats. {}", e.user_message()));
            let _ = stats.try_set(LoadState::from_result(result));
        });
    };

    let load_activity = move || {
        activity.set(LoadState::Loading);
        spawn_local(async move {
            let result = load_activity_rows().await;
            let _ = activity.try_set(LoadState::from_result(result));
        });
    };

    let outcomes = OutcomeResolver::new();

    let reload_all = move || {
        outcomes.forget_failures();
        load_status();
        load_stats();
        load_activity();
    };

    // Load when unlocked (Home is never shown locked, but the keys may still
    // be on their way right after unlock).
    Effect::new(move || {
        if is_unlocked.get() {
            reload_all();
        }
    });

    // Only whether a backup runs, so progress events don't rebuild the card
    // (the running card follows the progress itself).
    let local_running = Memo::new(move |_| backup_progress.with(|bp| bp.is_running));

    // Reload when a backup ends, so the card never keeps a finished state.
    let was_running = RwSignal::new(false);
    Effect::new(move || {
        let running = local_running.get();
        if was_running.get_untracked() && !running {
            reload_all();
        }
        was_running.set(running);
    });

    // REP-2: is the one failed latest job a cancel (for example a Lock)?
    // Asked once per job; until the answer comes the card keeps the warning.
    Effect::new(move || {
        let LoadState::Ready((configs, jobs, _)) = status.get() else {
            return;
        };
        let device_id = session.get_untracked().physical_device_id;
        if let Some(id) = sole_failed_latest_job(&configs, &device_id, &jobs) {
            outcomes.request(id, "failed");
        }
    });
    // F-16: the report "View report" opens, when it finished with errors:
    // did it save nothing? Then the card says "Backup failed".
    Effect::new(move || {
        let LoadState::Ready((configs, jobs, _)) = status.get() else {
            return;
        };
        let device_id = session.get_untracked().physical_device_id;
        let report = attention_report_job(&configs, &device_id, &jobs)
            .and_then(|id| jobs.iter().find(|j| j.id == id));
        if let Some(job) = report.filter(|j| j.status == "completed_with_errors") {
            outcomes.request(job.id, &job.status);
        }
    });
    // The latest backup's report, for its activity row.
    Effect::new(move || {
        if let LoadState::Ready((Some(job), _)) = activity.get() {
            outcomes.request(job.id, &job.status);
        }
    });

    // Fix H: this phone's folders that can't be read now. Checked on every
    // load of the status (unlock, backup end, Retry) and when the user is
    // back from Settings; a failed check is not counted (see folder_readable).
    let unreadable: RwSignal<Vec<(Uuid, String)>> = RwSignal::new(Vec::new());
    let check_generation = StoredValue::new(0u64);
    let check_folders = move || {
        let LoadState::Ready((configs, _, _)) = status.get_untracked() else {
            return;
        };
        let device_id = session.get_untracked().physical_device_id;
        let folders = runnable_folders(&configs, &device_id);
        check_generation.update_value(|g| *g += 1);
        let generation = check_generation.get_value();
        spawn_local(async move {
            let mut found = Vec::new();
            for folder in folders {
                if check_folder_readable(&folder.source_directory).await
                    == FolderReadable::Unreadable
                {
                    found.push((folder.config_id, folder.display_name));
                }
            }
            // Only the newest check's answer is kept.
            if check_generation.try_get_value() == Some(generation) {
                let _ = unreadable.try_set(found);
            }
        });
    };
    Effect::new(move || {
        if matches!(status.get(), LoadState::Ready(_)) {
            check_folders();
        }
    });

    // Resume: start the folder's backup again; the run continues the stopped
    // job's work (files already backed up are skipped).
    let resume_busy = RwSignal::new(false);
    let resume_error = RwSignal::new(None::<String>);
    let resume = Callback::new(move |config_id: Uuid| {
        let source = status.with_untracked(|s| match s {
            LoadState::Ready((configs, _, _)) => configs
                .iter()
                .find(|c| c.config_id == config_id)
                .map(|c| (c.source_directory.clone(), c.display_name.clone())),
            _ => None,
        });
        let Some((source_dir, name)) = source else {
            leptos::logging::error!("Resume: folder {config_id} is not loaded");
            return;
        };
        resume_busy.set(true);
        resume_error.set(None);
        spawn_local(async move {
            match start_phone_backup(config_id, &source_dir, set_backup_progress).await {
                Ok(()) => {}
                // Fix H: the card turns into the folder's "needs attention".
                Err(StartRefused::Unreadable) => {
                    let _ = unreadable.try_update(|list| {
                        if !list.iter().any(|(id, _)| *id == config_id) {
                            list.push((config_id, name));
                        }
                    });
                }
                Err(StartRefused::Failed(e)) => {
                    leptos::logging::error!("Resume backup failed: {}", e);
                    let _ = resume_error.try_set(Some(start_error_message(&e)));
                }
            }
            let _ = resume_busy.try_set(false);
        });
    });

    let status_area = move || {
        let inputs = match status.get() {
            LoadState::Loading => return view! { <HomeSkeleton /> }.into_any(),
            LoadState::Failed(message) => {
                return view! {
                    <FlowError message=message on_retry=Callback::new(move |_| reload_all()) />
                    {move || (!online.get()).then(|| view! {
                        <p class="mob-home-last-ok" data-testid="mobile-home-last-ok">
                            {HOME_OFFLINE_LAST_OK}
                        </p>
                    })}
                }
                .into_any();
            }
            LoadState::Ready(inputs) => inputs,
        };
        let (configs, jobs, complete) = inputs;
        let s = session.get();
        let device_id = s.physical_device_id.clone();
        let prot = protection_status(&configs, &device_id, &jobs, complete);
        let local_running = local_running.get();
        // A failed open-job check is shown, not read as "nothing stopped".
        let (stopped, stopped_error) = match interrupted.get() {
            LoadState::Ready(found) => (found, None),
            LoadState::Failed(message) => (None, Some(message)),
            LoadState::Loading => (None, None),
        };
        let card = home_card(
            &prot,
            local_running,
            s.restore_only,
            stopped.as_ref(),
            // Read at render, not ticked: a tick would rebuild the running card;
            // Home renders again on every load (unlock, backup end, Retry).
            Utc::now(),
        );
        let card = unreadable
            .with(|list| home_card_with_folders(card, list.first().map(|(_, name)| name.as_str())));
        // The flagged folder's path, for the note's Choose folder again (iOS).
        let unreadable_dir = unreadable
            .with(|list| {
                list.first().and_then(|(id, _)| {
                    configs
                        .iter()
                        .find(|c| c.config_id == *id)
                        .map(|c| c.source_directory.clone())
                })
            })
            .unwrap_or_default();
        let last_ok = home_last_ok_line(&prot);

        // The sole failed job and whether it was a cancel, for the Attention card.
        let sole = sole_failed_latest_job(&configs, &device_id, &jobs);
        let sole_outcome = sole.and_then(|id| outcomes.get(id, "failed"));
        let sole_config = sole
            .and_then(|id| jobs.iter().find(|j| j.id == id))
            .map(|j| j.backup_config_id);
        let report = attention_report_job(&configs, &device_id, &jobs);
        let report_saved_nothing = report
            .and_then(|id| jobs.iter().find(|j| j.id == id))
            .and_then(|j| {
                outcomes
                    .get(j.id, &j.status)
                    .and_then(|o| o.nothing_saved(&j.status))
            });
        let can_back_up = !s.restore_only;

        let card_view = match card {
            HomeCard::Running => view! { <HomeRunningCard configs=configs.clone() nav=nav /> }.into_any(),
            HomeCard::RestoreOnly => view! {
                <div class="mob-card mob-home-card" data-testid="mobile-home-restore-only">
                    <p>{PHONE_RETIRED_MESSAGE}</p>
                    <div class="mob-card-actions">
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            data-testid="mobile-home-browse"
                            on:click=move |_| nav.select_tab(Tab::Files)
                        >
                            {BROWSE_FILES_LABEL}
                        </button>
                    </div>
                </div>
            }.into_any(),
            HomeCard::Interrupted(stopped) => {
                let config_id = stopped.config_id;
                view! {
                    <div class="mob-card mob-home-card mob-home-warning" role="status" data-testid="mobile-home-interrupted">
                        <h2 class="mob-card-title">{HOME_INTERRUPTED_TITLE}</h2>
                        <p>{home_interrupted_detail(&stopped.name, stopped.done, stopped.total)}</p>
                        <div class="mob-card-actions">
                            <button
                                type="button"
                                class="mob-btn mob-btn-primary"
                                data-testid="mobile-home-resume"
                                disabled=move || resume_busy.get()
                                on:click=move |_| resume.run(config_id)
                            >
                                {RESUME_LABEL}
                            </button>
                        </div>
                    </div>
                }.into_any()
            }
            HomeCard::NotSetUp => view! {
                <div class="mob-card mob-home-card mob-home-info" data-testid="mobile-home-not-set-up">
                    <h2 class="mob-card-title">{NOT_SET_UP_TITLE}</h2>
                    <p>{NOT_SET_UP_DETAIL}</p>
                </div>
            }.into_any(),
            HomeCard::FirstBackup => view! {
                <div class="mob-card mob-home-card mob-home-info" data-testid="mobile-home-first-backup">
                    <h2 class="mob-card-title">{FIRST_BACKUP_TITLE}</h2>
                    <p>{FIRST_BACKUP_DETAIL}</p>
                </div>
            }.into_any(),
            HomeCard::InProgress => view! {
                <div class="mob-card mob-home-card" role="status" data-testid="mobile-home-in-progress">
                    <h2 class="mob-card-title">{RUNNING_TITLE}</h2>
                </div>
            }.into_any(),
            HomeCard::Protected => view! {
                <div class="mob-card mob-home-card mob-home-ok" data-testid="mobile-home-protected">
                    <h2 class="mob-card-title">{PROTECTED_TITLE}</h2>
                </div>
            }.into_any(),
            HomeCard::Stale => view! {
                <div class="mob-card mob-home-card mob-home-warning" role="status" data-testid="mobile-home-stale">
                    <h2 class="mob-card-title">{HOME_STALE_TITLE}</h2>
                    <p>{HOME_STALE_DETAIL}</p>
                </div>
            }.into_any(),
            HomeCard::Attention { latest_failed } => {
                let (headline, neutral, text) =
                    home_attention(latest_failed, sole_outcome, report_saved_nothing.clone());
                // A cancelled backup (Lock cancels one) can be continued here.
                let resume_config = sole_config.filter(|_| neutral && can_back_up);
                let tone = if neutral { "mob-card mob-home-card" } else { "mob-card mob-home-card mob-home-warning" };
                view! {
                    <div class=tone role=if neutral { "status" } else { "alert" } data-testid="mobile-home-attention">
                        <h2 class="mob-card-title">{headline}</h2>
                        {text.map(|t| view! { <p data-testid="mobile-home-attention-text">{t}</p> })}
                        <div class="mob-card-actions">
                            {resume_config.map(|config_id| view! {
                                <button
                                    type="button"
                                    class="mob-btn mob-btn-primary"
                                    data-testid="mobile-home-resume"
                                    disabled=move || resume_busy.get()
                                    on:click=move |_| resume.run(config_id)
                                >
                                    {RESUME_LABEL}
                                </button>
                            })}
                            {report.map(|id| view! {
                                <button
                                    type="button"
                                    class="mob-btn mob-btn-secondary"
                                    data-testid="mobile-home-view-report"
                                    on:click=move |_| nav.push(Route::BackupReport(id))
                                >
                                    {VIEW_REPORT_LABEL}
                                </button>
                            })}
                        </div>
                    </div>
                }.into_any()
            }
            HomeCard::FolderUnreadable { name } => view! {
                <FolderUnreadableNote
                    testid="mobile-home-folder-unreadable"
                    source_dir=unreadable_dir
                    title=home_folder_needs_attention(&name)
                    on_recheck=Callback::new(move |_| check_folders())
                />
            }.into_any(),
            HomeCard::Unknown { unresolved } => view! {
                <div class="mob-card mob-home-card mob-home-warning" role="status" data-testid="mobile-home-unknown">
                    <h2 class="mob-card-title">{unknown_headline(unresolved)}</h2>
                </div>
            }.into_any(),
        };

        // Back up now (25) for a phone that has folders and can back up, while
        // nothing runs.
        let show_back_up =
            can_back_up && !local_running && !matches!(prot, ProtectionStatus::NotSetUp);

        view! {
            {card_view}
            {move || resume_error.get().map(|message| view! { <FlowError message=message /> })}
            {stopped_error.map(|message| view! {
                <FlowError
                    message=message
                    on_retry=Callback::new({
                        let configs = configs.clone();
                        move |_| load_resumable(configs.clone())
                    })
                />
            })}
            {last_ok.map(|line| view! {
                <p class="mob-home-last-ok" data-testid="mobile-home-last-ok">{line}</p>
            })}
            {show_back_up.then(|| view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-primary"
                    data-testid="mobile-home-back-up-now"
                    on:click=move |_| nav.push(Route::BackUpNow(None))
                >
                    {BACK_UP_NOW_LABEL}
                </button>
            })}
        }
        .into_any()
    };

    view! {
        <section class="mob-screen" data-testid="mobile-home">
            <ScreenHeader title=TAB_LABELS[0] />
            <div class="mob-content mob-home">
                {move || (!online.get()).then(|| view! {
                    <p class="mob-offline" role="status" data-testid="mobile-offline">
                        {OFFLINE_NOTICE}
                    </p>
                })}
                <HomeRestoreBanner nav=nav />
                {status_area}
                <HomeActivity
                    activity=activity
                    outcomes=outcomes
                    on_retry=Callback::new(move |_| load_activity())
                    nav=nav
                />
                <HomeStats stats=stats on_retry=Callback::new(move |_| load_stats()) />
            </div>
        </section>
    }
    .into_any()
}

/// Grey blocks in the place of the status card while it loads.
#[component]
fn HomeSkeleton() -> impl IntoView {
    view! {
        <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-home-loading">
            <span class="mob-skeleton-line"></span>
            <span class="mob-skeleton-line mob-skeleton-short"></span>
        </div>
    }
}

/// Compact live card of the backup running on this phone (wireframe 14 card):
/// phase and Cancel, name line, files line, overall bar, time left. Tapping
/// the text opens the job's detail (wireframe 14).
#[component]
fn HomeRunningCard(
    /// Configs of the account, to name the running backup.
    configs: Vec<DecryptedBackupConfigWithRemoteStorage>,
    nav: MobileNav,
) -> impl IntoView {
    let Some((backup_progress, _)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("HomeRunningCard rendered without BackupProgressSignal");
        return ().into_any();
    };
    let eta = use_backup_eta(backup_progress);
    view! {
        <div class="mob-card mob-home-card" role="status" data-testid="mobile-home-running">
            <div class="mob-home-running-head">
                <span class="mob-card-title">{move || backup_progress.with(|bp| bp.phase.clone())}</span>
                <PhoneCancelBackupButton class="mob-btn mob-btn-secondary" />
            </div>
            <button
                type="button"
                class="mob-home-running-body"
                data-testid="mobile-home-running-open"
                on:click=move |_| nav.push(Route::ActiveJob)
            >
                <span class="mob-hint">
                    {move || backup_progress.with(|bp| running_backup_identity(bp, &configs).0)}
                </span>
                <span data-testid="mobile-home-running-files">
                    {move || backup_progress.with(|bp| live_files_done(bp.completed_files, bp.total_files, bp.failed_files))}
                </span>
                <MobileProgressBar value=Signal::derive(move || backup_progress.with(|bp| bp.processed_percent())) />
                {move || eta.get().as_ref().map(|d| view! { <span class="mob-hint">{eta_line(d)}</span> })}
            </button>
            <p class="mob-hint">{keep_open_note(session_platform())}</p>
        </div>
    }
    .into_any()
}

/// Overall progress bar in phone styling. Shared by the backup cards and
/// the restore progress screen (19).
#[component]
pub(crate) fn MobileProgressBar(
    /// Percent done, 0-100.
    #[prop(into)]
    value: Signal<f64>,
    /// Accessible name; "Backup progress" when not given.
    #[prop(optional)]
    label: Option<&'static str>,
) -> impl IntoView {
    let pct = move || value.get().clamp(0.0, 100.0);
    view! {
        <span
            class="mob-progress"
            role="progressbar"
            aria-label=label.unwrap_or("Backup progress")
            aria-valuemin="0"
            aria-valuemax="100"
            aria-valuenow=move || format!("{}", pct().round() as u32)
        >
            <span class="mob-progress-fill" style:width=move || format!("{}%", pct())></span>
        </span>
    }
}

/// Banner for a restore that stopped before it finished (the entry to
/// wireframe 20). Checks on mount and whenever a restore ends in a way that
/// leaves it resumable; hidden while a restore runs. Resume and Discard live
/// on screen 20, which "Open" leads to. Shown on Home and on the Files
/// tab's folder list (wireframe 20).
#[component]
pub(crate) fn HomeRestoreBanner(nav: MobileNav) -> impl IntoView {
    let Some((restore_progress, _)) = use_context::<RestoreProgressSignal>() else {
        leptos::logging::error!("HomeRestoreBanner rendered without RestoreProgressSignal");
        return ().into_any();
    };
    let found: RwSignal<LoadState<Option<InterruptedRestoreSummary>>> =
        RwSignal::new(LoadState::Loading);
    let check_restore = move || {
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
    // Same trigger as the desktop banner: on mount, and when a restore ends
    // cancelled or interrupted.
    let ended = Memo::new(move |_| {
        restore_progress.with(|rp| {
            !rp.is_running
                && rp
                    .outcome
                    .as_ref()
                    .is_some_and(RestoreOutcome::is_resumable)
        })
    });
    Effect::new(move |prev: Option<bool>| {
        let now = ended.get();
        if prev.is_none() || (now && prev != Some(true)) {
            check_restore();
        }
        now
    });

    (move || {
        if restore_progress.with(|rp| rp.is_running) {
            return ().into_any();
        }
        match found.get() {
            LoadState::Loading | LoadState::Ready(None) => ().into_any(),
            LoadState::Failed(message) => view! {
                <FlowError message=message on_retry=Callback::new(move |_| check_restore()) />
            }
            .into_any(),
            LoadState::Ready(Some(summary)) => view! {
                <div class="mob-card mob-home-card mob-home-warning" role="status" data-testid="mobile-home-restore-banner">
                    <p>{interrupted_restore_message(&summary)}</p>
                    <div class="mob-card-actions">
                        <button
                            type="button"
                            class="mob-btn mob-btn-secondary"
                            data-testid="mobile-home-restore-open"
                            on:click=move |_| nav.push(Route::InterruptedRestore)
                        >
                            {HOME_RESTORE_OPEN}
                        </button>
                    </div>
                </div>
            }
            .into_any(),
        }
    })
    .into_any()
}

/// Recent Activity: the latest backup and the latest restore, each opening
/// its report (wireframe 27).
#[component]
fn HomeActivity(
    activity: RwSignal<LoadState<Activity>>,
    outcomes: OutcomeResolver,
    on_retry: Callback<()>,
    nav: MobileNav,
) -> impl IntoView {
    let backup_progress = use_context::<BackupProgressSignal>().map(|(bp, _)| bp);
    view! {
        <h2 class="mob-list-head">{HOME_ACTIVITY_HEAD}</h2>
        {move || match activity.get() {
            LoadState::Loading => view! {
                <div class="mob-skeleton-card" aria-busy="true">
                    <span class="mob-skeleton-line"></span>
                </div>
            }
            .into_any(),
            LoadState::Failed(message) => view! { <FlowError message=message on_retry=on_retry /> }.into_any(),
            LoadState::Ready((None, None)) => view! { <p class="mob-hint">{HOME_NO_ACTIVITY}</p> }.into_any(),
            LoadState::Ready((backup, restore)) => view! {
                <div class="mob-list" data-testid="mobile-home-activity">
                    {backup.map(|job| {
                        let id = job.id;
                        // Only this row follows the report's answer.
                        let text = Memo::new(move |_| {
                            let (label, detail) =
                                backup_activity_text(&job, outcomes.get(job.id, &job.status));
                            // F-15: a running job shows the live count, not zeros.
                            let live = backup_progress
                                .and_then(|bp| bp.with(|p| running_activity_detail(&job, p)));
                            (label, live.unwrap_or(detail))
                        });
                        move || {
                            let (label, detail) = text.get();
                            view! {
                                <ListRow
                                    label=label
                                    detail=detail
                                    chevron=true
                                    testid="mobile-home-activity-backup"
                                    on_select=Callback::new(move |_| nav.push(Route::BackupReport(id)))
                                />
                            }
                        }
                    })}
                    {restore.map(|job| {
                        let (label, detail) = restore_activity_text(&job);
                        let id = job.id;
                        view! {
                            <ListRow
                                label=label
                                detail=detail
                                chevron=true
                                testid="mobile-home-activity-restore"
                                on_select=Callback::new(move |_| nav.push(Route::RestoreReport(id)))
                            />
                        }
                    })}
                </div>
            }
            .into_any(),
        }}
    }
}

/// The two stats of Home (files protected, stored); the rest are on Backups.
#[component]
fn HomeStats(
    stats: RwSignal<LoadState<GetDashboardStatsResponse>>,
    on_retry: Callback<()>,
) -> impl IntoView {
    move || {
        match stats.get() {
        LoadState::Loading => ().into_any(),
        LoadState::Failed(message) => view! { <FlowError message=message on_retry=on_retry /> }.into_any(),
        LoadState::Ready(s) => view! {
            <div class="mob-home-stats" role="group" aria-label=HOME_STATS_LABEL data-testid="mobile-home-stats">
                <span>{home_files_protected(s.total_files_protected)}</span>
                <span>{home_stored(s.total_uploaded_bytes)}</span>
            </div>
        }
        .into_any(),
    }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// F-6: one restored file is "1 file", not "1 files".
    #[test]
    fn restore_activity_counts_one_file_in_the_singular() {
        let job = |total_files| RestoreJobSummary {
            id: uuid::Uuid::now_v7(),
            backup_config_id: uuid::Uuid::now_v7(),
            overwrite_behavior: "skip".into(),
            destination_type: "local".into(),
            destination_storage_id: None,
            destination_prefix: None,
            status: "completed".into(),
            total_files,
            original_bytes: 3_000_000,
            restored_bytes: 3_000_000,
            started_at: chrono::Utc::now(),
            completed_at: None,
        };
        let (_, one) = restore_activity_text(&job(1));
        assert!(one.starts_with("1 file, "), "{one}");
        let (_, many) = restore_activity_text(&job(3));
        assert!(many.starts_with("3 files, "), "{many}");
    }
    use crate::components::main_layout::dashboard_status::{
        DASHBOARD_CANCELLED_HEADLINE, STALE_AFTER_DAYS,
    };
    use api_types::backup::BACKUP_CANCELLED_MESSAGE;
    use api_types::backup_config::CleanupType;
    use api_types::common::{Base64EncryptedData, EncryptionAlgorithm};
    use api_types::remote_storage::RemoteStorageType;
    use chrono::{Duration, TimeZone};

    const PHONE: &str = "this-phone";

    /// Fixed "now" so the stale threshold is deterministic.
    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap()
    }

    /// An active config of `device` named `name`.
    fn config(id: Uuid, name: &str, device: &str) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::now_v7(),
            source_directory: format!("/storage/{name}"),
            config_id: id,
            display_name: name.to_string(),
            storage_type: RemoteStorageType::Aws,
            config: Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: None,
            physical_device_id: Some(device.to_string()),
            is_active: true,
            cleanup_type: CleanupType::NoCleanup,
            exclusion_config: Default::default(),
        }
    }

    /// A job of `config_id` with `status`, started `ago` before the fixed
    /// [`now`]. Only for code that takes `now` as an argument or ignores the
    /// start time: never pass it to the activity-row text, which measures the
    /// age against the real clock (see [`recent_job`]).
    fn job(config_id: Uuid, status: &str, ago: Duration) -> BackupJobSummary {
        job_started_at(config_id, status, now() - ago)
    }

    /// A job of `config_id` with `status`, started `ago` before the real
    /// `Utc::now()`. For tests of [`backup_activity_text`] and
    /// [`running_activity_detail`]: they call `format_relative_time`, which
    /// compares with the wall clock. A job built from the fixed [`now`] drifts
    /// past a week old as the calendar moves on; then the text falls back to
    /// the browser-only date format and the test panics on the host (CI went
    /// red on 27 Dec 2026 that way).
    fn recent_job(config_id: Uuid, status: &str, ago: Duration) -> BackupJobSummary {
        job_started_at(config_id, status, Utc::now() - ago)
    }

    /// A finished job of `config_id` with `status`, started (and completed)
    /// at `started`.
    fn job_started_at(config_id: Uuid, status: &str, started: DateTime<Utc>) -> BackupJobSummary {
        BackupJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: config_id,
            status: status.to_string(),
            total_files: 10,
            original_bytes: 0,
            uploaded_bytes: 0,
            deduplicated_bytes: 0,
            started_at: started,
            completed_at: Some(started),
        }
    }

    fn stopped() -> InterruptedBackup {
        InterruptedBackup {
            config_id: Uuid::now_v7(),
            name: "Documents".into(),
            done: 58,
            total: 142,
        }
    }

    /// A success within seven days is "protected"; older than seven days it is
    /// stale, which outranks protected (decision 6).
    #[test]
    fn healthy_turns_stale_after_the_threshold() {
        let recent = ProtectionStatus::Healthy {
            last_ok: now() - Duration::days(2),
        };
        assert_eq!(
            home_card(&recent, false, false, None, now()),
            HomeCard::Protected
        );
        let old = ProtectionStatus::Healthy {
            last_ok: now() - Duration::days(STALE_AFTER_DAYS + 2),
        };
        assert_eq!(home_card(&old, false, false, None, now()), HomeCard::Stale);
    }

    /// Before the first successful backup the phone is "ready for first
    /// backup", never stale, however long ago setup was.
    #[test]
    fn never_backed_up_is_first_backup_not_stale() {
        assert_eq!(
            home_card(&ProtectionStatus::NeverBackedUp, false, false, None, now()),
            HomeCard::FirstBackup
        );
        assert_eq!(
            home_card(&ProtectionStatus::NotSetUp, false, false, None, now()),
            HomeCard::NotSetUp
        );
    }

    /// The order of urgency: a live backup, then restore-only, then a stopped
    /// backup, then the status. A replaced phone is never offered Resume.
    #[test]
    fn card_priority() {
        let failed = ProtectionStatus::Attention {
            last_ok: None,
            latest_failed: true,
        };
        let s = stopped();
        assert_eq!(
            home_card(&failed, true, true, Some(&s), now()),
            HomeCard::Running
        );
        assert_eq!(
            home_card(&failed, false, true, Some(&s), now()),
            HomeCard::RestoreOnly
        );
        assert_eq!(
            home_card(&failed, false, false, Some(&s), now()),
            HomeCard::Interrupted(s.clone())
        );
        assert_eq!(
            home_card(&failed, false, false, None, now()),
            HomeCard::Attention {
                latest_failed: true
            }
        );
    }

    /// A job the server still has running while nothing runs here, with no
    /// open job to resume, reads "Backup in progress" (desktop wording),
    /// not "protected".
    #[test]
    fn server_running_without_local_run_is_in_progress() {
        let running = ProtectionStatus::Running { last_ok: None };
        assert_eq!(
            home_card(&running, false, false, None, now()),
            HomeCard::InProgress
        );
    }

    /// Unknown stays unknown, never "protected", and has no last-success line
    /// (that would be a guess).
    #[test]
    fn unknown_has_no_last_ok_line() {
        let unknown = ProtectionStatus::Unknown { unresolved: 2 };
        assert_eq!(
            home_card(&unknown, false, false, None, now()),
            HomeCard::Unknown { unresolved: 2 }
        );
        assert_eq!(home_last_ok_line(&unknown), None);
    }

    /// The last-success line uses the desktop wording in every other state.
    #[test]
    fn last_ok_line_uses_desktop_wording() {
        assert_eq!(
            home_last_ok_line(&ProtectionStatus::NeverBackedUp).as_deref(),
            Some("No successful backup yet")
        );
        let line = home_last_ok_line(&ProtectionStatus::Healthy {
            last_ok: Utc::now(),
        });
        assert!(line.is_some_and(|l| l.starts_with("Last successful backup: ")));
        let line = home_last_ok_line(&ProtectionStatus::Attention {
            last_ok: None,
            latest_failed: true,
        });
        assert_eq!(line.as_deref(), Some("No successful backup yet"));
    }

    /// "View report" opens the newest failing latest job of this phone; jobs
    /// of other devices and older failures that were fixed don't count.
    #[test]
    fn attention_report_is_the_newest_failing_latest_job() {
        let docs = Uuid::now_v7();
        let photos = Uuid::now_v7();
        let other = Uuid::now_v7();
        let configs = [
            config(docs, "Documents", PHONE),
            config(photos, "Photos", PHONE),
            config(other, "Laptop", "other-device"),
        ];
        let fixed = job(docs, "failed", Duration::hours(5));
        let docs_ok = job(docs, "completed", Duration::hours(4));
        let photos_err = job(photos, "completed_with_errors", Duration::hours(3));
        let other_failed = job(other, "failed", Duration::hours(1));
        let jobs = vec![fixed, docs_ok, photos_err.clone(), other_failed];
        assert_eq!(
            attention_report_job(&configs, PHONE, &jobs),
            Some(photos_err.id)
        );
        // Nothing failing: no report link.
        let jobs = vec![job(docs, "completed", Duration::hours(1))];
        assert_eq!(attention_report_job(&configs, PHONE, &jobs), None);
    }

    /// The stopped job offered for Resume is the newest one, named after its
    /// folder, with the files it had finished.
    #[test]
    fn pick_interrupted_takes_the_newest_open_job() {
        let docs = Uuid::now_v7();
        let photos = Uuid::now_v7();
        let configs = [
            config(docs, "Documents", PHONE),
            config(photos, "Photos", PHONE),
        ];
        let older = ResumableBackupJob {
            job: job(photos, "running", Duration::hours(3)),
            completed_blind_indexes: vec![vec![1]],
        };
        let newer = ResumableBackupJob {
            job: BackupJobSummary {
                total_files: 142,
                ..job(docs, "interrupted", Duration::hours(1))
            },
            completed_blind_indexes: vec![vec![1], vec![2], vec![3]],
        };
        let picked = pick_interrupted(&configs, &[older, newer]);
        assert_eq!(
            picked,
            Some(InterruptedBackup {
                config_id: docs,
                name: "Documents".into(),
                done: 3,
                total: 142,
            })
        );
        assert_eq!(pick_interrupted(&configs, &[]), None);
    }

    /// A plan limit on Resume reads as a plain fact: no purchase or upgrade
    /// wording, even when the server sentence has it.
    #[test]
    fn limit_reached_start_error_has_no_upgrade_text() {
        let e = TauriClientError::LimitReached {
            limit: None,
            message: "Upgrade to Pro to back up more folders.".into(),
            upgrade_url: Some("https://example.invalid/upgrade".into()),
        };
        let text = start_error_message(&e).to_lowercase();
        for word in ["upgrade", "buy", "purchase", "pro", "http"] {
            assert!(!text.contains(word), "{word} in {text}");
        }
        assert!(text.starts_with("couldn't start the backup"));
    }

    /// A report of `status` with `succeeded`/`failed` counts and `files`.
    fn detail(
        status: &str,
        error: Option<&str>,
        succeeded: i32,
        failed: i32,
        files: Vec<api_types::backup_job::DecryptedBackupJobFileSummary>,
    ) -> DecryptedBackupJobDetail {
        DecryptedBackupJobDetail {
            id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            status: status.to_string(),
            total_files: succeeded + failed,
            total_files_succeeded: succeeded,
            total_files_failed: failed,
            original_bytes: 0,
            uploaded_bytes: 0,
            deduplicated_bytes: 0,
            deduplicated_chunks: 0,
            error_message: error.map(str::to_string),
            started_at: now(),
            completed_at: None,
            files,
        }
    }

    /// One file row of a report, `failed` with `error`.
    fn failed_file(error: &str) -> api_types::backup_job::DecryptedBackupJobFileSummary {
        api_types::backup_job::DecryptedBackupJobFileSummary {
            id: Uuid::now_v7(),
            file_path: "/a/b.txt".to_string(),
            original_size: 1,
            uploaded_size: 0,
            deduplicated_size: 0,
            total_chunks: 1,
            deduplicated_chunks: 0,
            status: "failed".to_string(),
            error_message: Some(error.to_string()),
        }
    }

    /// F-15: while a job runs its row showed "0 files backed up · 0 B
    /// uploaded" under a card saying "4 of 6 files done". The row now shows
    /// the live count when this phone runs that folder, "Running..." when
    /// it doesn't follow that run, and nothing special once the job ended.
    #[test]
    fn running_activity_row_shows_live_progress() {
        let folder = Uuid::now_v7();
        let running = recent_job(folder, "running", Duration::minutes(1));
        let live = BackupProgress {
            is_running: true,
            active_config_id: Some(folder),
            total_files: 6,
            completed_files: 4,
            ..BackupProgress::default()
        };
        let text = running_activity_detail(&running, &live).unwrap_or_default();
        assert!(text.starts_with("4 of 6 files done \u{b7} "), "{text}");
        assert!(!text.contains("0 B uploaded"), "{text}");

        // The run did not say which folder: still this phone's live run.
        let unnamed = BackupProgress {
            active_config_id: None,
            ..live.clone()
        };
        let text = running_activity_detail(&running, &unnamed).unwrap_or_default();
        assert!(text.starts_with("4 of 6 files done"), "{text}");

        // This phone runs another folder, or nothing (another device's
        // run, or a job left "running"): no guessed numbers.
        let other = BackupProgress {
            active_config_id: Some(Uuid::now_v7()),
            ..live.clone()
        };
        let text = running_activity_detail(&running, &other).unwrap_or_default();
        assert!(text.starts_with("Running... \u{b7} "), "{text}");
        let idle = BackupProgress::default();
        let text = running_activity_detail(&running, &idle).unwrap_or_default();
        assert!(text.starts_with(HOME_ACTIVITY_RUNNING), "{text}");

        // "in_progress" is a running job too.
        let in_progress = recent_job(folder, "in_progress", Duration::minutes(1));
        assert!(running_activity_detail(&in_progress, &live).is_some());

        // An ended job keeps the report's numbers.
        for status in ["completed", "completed_with_errors", "failed"] {
            assert_eq!(
                running_activity_detail(&recent_job(folder, status, Duration::minutes(1)), &live),
                None
            );
        }
    }

    /// Activity rows follow the wireframe: status label, files backed up,
    /// size, age.
    #[test]
    fn activity_rows_read_like_the_wireframe() {
        let j = BackupJobSummary {
            total_files: 142,
            uploaded_bytes: 12 * 1024 * 1024,
            ..recent_job(Uuid::now_v7(), "completed", Duration::hours(2))
        };
        let outcome = JobOutcome {
            cancelled: false,
            real_failures: 0,
            files_backed_up: 142,
            reason: None,
        };
        let (label, detail) = backup_activity_text(&j, Some(outcome));
        assert_eq!(label, "Backup: Completed");
        assert!(
            detail.starts_with("142 files backed up \u{b7} 12"),
            "{detail}"
        );
        assert!(detail.contains("uploaded \u{b7} "), "{detail}");
        // The age is the relative label, not the browser-only date fallback.
        assert!(detail.ends_with("2 hours ago"), "{detail}");
    }

    /// Regression for the CI break of 27 Dec 2026: the activity-row tests
    /// built jobs from the fixed [`now`] (20 Dec 2026), but the row text ages
    /// them against the real clock. A week later the relative label ran out
    /// and the text fell back to `format_local_datetime`, which calls browser
    /// APIs and panics off wasm ("cannot call wasm-bindgen imported functions
    /// on non-wasm targets"). That fallback can't run on the host, so this
    /// test pins the two facts the fix rests on instead:
    /// - a job 30 days old has no relative label, so its row text would need
    ///   the browser: such inputs must stay out of host tests;
    /// - every age the activity-row tests use through [`recent_job`] has a
    ///   relative label whatever today's date is, so they never reach it.
    ///
    /// With the old helper (`job`, fixed date) the second check fails from
    /// 27 Dec 2026 on.
    #[test]
    fn activity_row_test_jobs_never_reach_the_browser_date_fallback() {
        let old = recent_job(Uuid::now_v7(), "completed", Duration::days(30));
        assert_eq!(
            crate::components::common::relative_time_label(&old.started_at, Utc::now()),
            None,
            "a 30-day-old job must take the date fallback"
        );
        for ago in [
            Duration::minutes(1),
            Duration::minutes(2),
            Duration::hours(1),
            Duration::hours(2),
        ] {
            let j = recent_job(Uuid::now_v7(), "completed", ago);
            assert!(
                crate::components::common::relative_time_label(&j.started_at, Utc::now()).is_some(),
                "{ago:?} old must have a relative label"
            );
        }
    }

    /// Walkthrough bug: a run the user stopped is stored as `failed`, and the
    /// Home row said "Backup: Failed". With the report's answer it says
    /// "Cancelled"; a real failure still says "Failed".
    #[test]
    fn cancelled_backup_activity_row_says_cancelled() {
        let j = recent_job(Uuid::now_v7(), "failed", Duration::hours(1));
        let cancel = JobOutcome {
            cancelled: true,
            real_failures: 0,
            files_backed_up: 0,
            reason: None,
        };
        let failure = JobOutcome {
            cancelled: false,
            ..cancel
        };
        assert_eq!(
            backup_activity_text(&j, Some(cancel)).0,
            "Backup: Cancelled"
        );
        assert_eq!(backup_activity_text(&j, Some(failure)).0, "Backup: Failed");
        // No report yet: the stored status.
        assert_eq!(backup_activity_text(&j, None).0, "Backup: Failed");
    }

    /// Walkfix 3, fix K: after a cancel Home said "1 files" (every file the
    /// run touched, the interrupted one too) while Back up now said "0 of 4
    /// files backed up". Both count files fully uploaded now, and until the
    /// report is in Home leaves the count out instead of showing another one.
    #[test]
    fn activity_row_counts_files_fully_uploaded() {
        let j = BackupJobSummary {
            total_files: 1,
            uploaded_bytes: 4 * 1024 * 1024,
            ..recent_job(Uuid::now_v7(), "failed", Duration::minutes(2))
        };
        let report = detail(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE),
            0,
            1,
            vec![failed_file(BACKUP_CANCELLED_MESSAGE)],
        );
        let (label, text) = backup_activity_text(&j, Some(job_outcome(&report)));
        assert_eq!(label, "Backup: Cancelled");
        assert!(
            text.starts_with("0 files backed up \u{b7} 4.0 MB uploaded"),
            "{text}"
        );

        let one = JobOutcome {
            cancelled: false,
            real_failures: 0,
            files_backed_up: 1,
            reason: None,
        };
        let (_, text) = backup_activity_text(&j, Some(one));
        assert!(text.starts_with("1 file backed up \u{b7} "), "{text}");

        let (_, text) = backup_activity_text(&j, None);
        assert!(text.starts_with("4.0 MB uploaded \u{b7} "), "{text}");
        assert!(!text.contains("files"), "{text}");
    }

    /// A report's outcome: the cancel, the real failures (the interrupted
    /// file does not count) and the files fully uploaded.
    #[test]
    fn job_outcome_from_the_report() {
        let cancel = detail(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE),
            3,
            1,
            vec![failed_file(BACKUP_CANCELLED_MESSAGE)],
        );
        assert_eq!(
            job_outcome(&cancel),
            JobOutcome {
                cancelled: true,
                real_failures: 0,
                files_backed_up: 3,
                reason: None,
            }
        );
        let cancel_with_failure = detail(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE),
            3,
            2,
            vec![
                failed_file(BACKUP_CANCELLED_MESSAGE),
                failed_file("Permission denied"),
            ],
        );
        assert_eq!(job_outcome(&cancel_with_failure).real_failures, 1);
        let failure = detail("failed", Some("disk full"), 0, 0, vec![]);
        assert!(!job_outcome(&failure).cancelled);
    }

    /// Walkfix 3, fix H: with "All files access" off (or the folder gone) a
    /// run found nothing and Home said "This device is protected". A folder
    /// the phone can't read replaces every protection claim, and Resume
    /// (whose start would be refused); a live run, a replaced phone, no
    /// folder and a server-side run stay as they are.
    #[test]
    fn unreadable_folder_replaces_protected() {
        let flagged = |card: HomeCard| home_card_with_folders(card, Some("Downloads"));
        let attention = HomeCard::FolderUnreadable {
            name: "Downloads".to_string(),
        };
        for card in [
            HomeCard::Protected,
            HomeCard::Stale,
            HomeCard::FirstBackup,
            HomeCard::Attention {
                latest_failed: true,
            },
            HomeCard::Unknown { unresolved: 1 },
            HomeCard::Interrupted(stopped()),
        ] {
            assert_eq!(flagged(card), attention);
        }
        for card in [
            HomeCard::Running,
            HomeCard::RestoreOnly,
            HomeCard::NotSetUp,
            HomeCard::InProgress,
        ] {
            assert_eq!(flagged(card.clone()), card);
        }
        // Every folder readable: the card is unchanged.
        assert_eq!(
            home_card_with_folders(HomeCard::Protected, None),
            HomeCard::Protected
        );
        assert_eq!(
            home_folder_needs_attention("Downloads"),
            "Downloads needs attention"
        );
    }

    /// Walkfix 3, fix J: after Stop the card said "Your latest backup failed"
    /// with only View report. A cancel with no real failure is the neutral
    /// cancelled headline (the card then offers Resume); a real failure, and a
    /// cancel whose run also had real failures, stay "failed".
    #[test]
    fn attention_banner_for_cancel_and_failure() {
        let cancel = JobOutcome {
            cancelled: true,
            real_failures: 0,
            files_backed_up: 0,
            reason: None,
        };
        assert_eq!(
            home_attention(true, Some(cancel), None),
            (DASHBOARD_CANCELLED_HEADLINE, true, None)
        );
        let failure = JobOutcome {
            cancelled: false,
            ..cancel
        };
        assert_eq!(
            home_attention(true, Some(failure), None),
            ("Your latest backup failed", false, None)
        );
        let cancel_with_failures = JobOutcome {
            real_failures: 2,
            ..cancel
        };
        assert_eq!(
            home_attention(true, Some(cancel_with_failures), None),
            ("Your latest backup failed", false, None)
        );
        // Report not in yet: the warning, no Resume.
        assert_eq!(
            home_attention(true, None, None),
            ("Your latest backup failed", false, None)
        );
        // Finished with errors is never a cancel.
        assert!(!home_attention(false, Some(cancel), None).1);
    }

    /// F-16 on Home: SFTP down, the 4-file run saved nothing and core stored
    /// "completed_with_errors". The Attention card says "Backup failed" with
    /// the plain text (not "finished with errors"), and the activity row says
    /// "Backup: Failed". One saved file keeps the "with errors" wording.
    #[test]
    fn home_says_failed_when_nothing_was_saved() {
        let raw = "Network error: SFTP server not reachable: Connection refused (os error 61)";
        let report = detail(
            "completed_with_errors",
            None,
            0,
            4,
            vec![
                failed_file(raw),
                failed_file(raw),
                failed_file(raw),
                failed_file(raw),
            ],
        );
        let outcome = job_outcome(&report);
        assert_eq!(
            outcome.reason,
            Some(crate::mobile::copy::FAILURE_UNREACHABLE_PLAIN)
        );
        let copy = outcome
            .nothing_saved("completed_with_errors")
            .expect("nothing saved");
        let (headline, neutral, text) = home_attention(false, None, Some(copy.clone()));
        assert_eq!(headline, "Backup failed");
        assert!(!neutral);
        assert_eq!(
            text.as_deref(),
            Some(
                "Nothing was backed up. CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected. Your files are unchanged."
            )
        );
        // A folder whose latest job failed outright keeps today's headline.
        assert_eq!(
            home_attention(true, None, Some(copy)).0,
            "Your latest backup failed"
        );

        let job = recent_job(Uuid::now_v7(), "completed_with_errors", Duration::hours(1));
        assert_eq!(
            backup_activity_text(&job, Some(outcome)).0,
            "Backup: Failed"
        );
        // Same job read as "failed" status: not a with-errors run, no change.
        assert_eq!(outcome.nothing_saved("failed"), None);

        let partial = JobOutcome {
            files_backed_up: 1,
            ..outcome
        };
        assert_eq!(partial.nothing_saved("completed_with_errors"), None);
        assert_eq!(
            backup_activity_text(&job, Some(partial)).0,
            "Backup: Completed with errors"
        );
        assert_eq!(
            home_attention(false, None, None).0,
            "Your latest backup finished with errors"
        );
    }
}
