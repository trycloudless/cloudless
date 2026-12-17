use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use super::backup_outcome_panel::start_backup;
use super::backup_progress_card::{LiveBackupProgressCard, LiveBackupProgressStrip};
use super::report_file_sort::{FileOrder, FileSortKey, sort_files};
use super::report_history::{
    REPORT_FILES_TITLE, RunHistoryInput, is_newest_job_of_config, protected_files_label,
    run_history_sentence,
};
use crate::components::common::{
    file_basename, format_local_date, format_local_datetime, format_local_datetime_compact,
    format_local_datetime_sec, tauri_invoke, tauri_invoke_no_args, tauri_invoke_with_args,
};
use crate::components::device_card::{
    device_label, folder_device, folder_device_name, replaced_on_text,
};
use crate::state::*;
use api_types::backup::BACKUP_CANCELLED_MESSAGE;
use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{
    BackupJobSummary, DecryptedBackupJobDetail, DecryptedBackupJobDetailResponse,
    DecryptedBackupJobFileSummary, GetBackupJobDetailRequest, ListBackupJobsRequest,
    ListBackupJobsResponse, display_file_status, display_job_status,
};
use api_types::file_filter::is_system_file;
use api_types::local_device::{DeviceSummary, ListAllDevicesResponse, RETIRED_DEVICE_MESSAGE};
use api_types::remote_storage::RemoteStorageType;
use api_types::restore_job::{
    DecryptedRestoreJobDetail, DecryptedRestoreJobDetailResponse, GetRestoreJobDetailRequest,
    ListRestoreJobsRequest, ListRestoreJobsResponse, RestoreJobSummary,
};
use leptos::prelude::*;
use serde::Serialize;
use shared_ui::display::{ErrorAlert, LoadError};
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

#[derive(Debug, Clone, Serialize)]
struct OpenRestoredFileArgs {
    pub destination_type: String,
    pub destination_storage_id: Option<Uuid>,
    pub destination_path: String,
}

/// Shortens a path to show at most the last 2 components (for mobile).
fn short_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.rsplit('/').take(2).collect();
    match parts.len() {
        0 => path.to_string(),
        1 => parts[0].to_string(),
        _ => format!(".../{}/{}", parts[1], parts[0]),
    }
}

/// Builds a best-effort open target for restore reports created before the
/// per-file destination path was persisted.
fn fallback_restore_destination_path(
    destination_type: &str,
    destination_prefix: Option<&str>,
    source_directory: &str,
    file_path: &str,
) -> String {
    if destination_type != "configured_storage" {
        return file_path.to_string();
    }

    let Some(prefix) = destination_prefix else {
        return file_path.to_string();
    };
    let relative = file_path
        .strip_prefix(source_directory)
        .unwrap_or(file_path)
        .trim_start_matches(['/', '\\'])
        .replace('\\', "/");
    if relative.is_empty() {
        prefix.to_string()
    } else {
        format!("{}/{}", prefix.trim_end_matches('/'), relative)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum ReportStatusFilter {
    All,
    Completed,
    CompletedWithErrors,
    Failed,
    Running,
}

#[derive(Clone)]
struct BackupReportIdentity {
    display_name: String,
    source_directory: String,
    storage_label: String,
    device_label: String,
}

/// Builds the human report identity from decrypted config metadata kept on the client.
/// The device is named from the account's device list, the same way as on the
/// Backups tab ([`folder_device_name`]).
fn backup_report_identity(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    devices: &[DeviceSummary],
    backup_config_id: Uuid,
) -> BackupReportIdentity {
    configs
        .iter()
        .find(|config| config.config_id == backup_config_id)
        .map(|config| BackupReportIdentity {
            display_name: config.display_name.clone(),
            source_directory: config.source_directory.clone(),
            storage_label: format!("{}", config.storage_type),
            device_label: folder_device_name(config, devices),
        })
        .unwrap_or_else(|| BackupReportIdentity {
            display_name: "Unknown backup".to_string(),
            source_directory: "Unknown source".to_string(),
            storage_label: "Unknown storage".to_string(),
            device_label: device_label(None),
        })
}

/// Shortens a UUID to a stable support identifier that fits dense report tables.
fn short_job_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

/// Returns true when a raw backend status belongs in the selected report filter.
fn report_status_matches(status: &str, filter: ReportStatusFilter) -> bool {
    match filter {
        ReportStatusFilter::All => true,
        ReportStatusFilter::Completed => status == "completed",
        ReportStatusFilter::CompletedWithErrors => status == "completed_with_errors",
        ReportStatusFilter::Failed => status == "failed" || status == "interrupted",
        ReportStatusFilter::Running => matches!(status, "running" | "in_progress" | "queued"),
    }
}

/// Formats a report duration from the server timestamps without implying precision beyond seconds.
fn report_duration_label(
    started_at: chrono::DateTime<chrono::Utc>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
) -> String {
    let Some(completed_at) = completed_at else {
        return "In progress".to_string();
    };
    let seconds = completed_at
        .signed_duration_since(started_at)
        .num_seconds()
        .max(0);
    if seconds < 60 {
        format!("{}s", seconds)
    } else {
        let minutes = seconds / 60;
        let rem_seconds = seconds % 60;
        format!("{}m {}s", minutes, rem_seconds)
    }
}

/// Formats the Saved cell of one finished row of the report list (REP-1).
///
/// The column header already says "Saved", so the cell is the percentage only
/// ("11.4%", and "0%" rather than "0.0%"). The list totals add up every file of
/// the job, failed ones included, so a percentage is only meaningful when the
/// whole job completed: any other finished or stopped status shows "-" (the
/// report counts completed files only, see [`completed_files_savings`]). A job
/// with no source data has nothing to compare and shows "-" too.
fn backup_savings_label(status: &str, original_bytes: i64, uploaded_bytes: i64) -> String {
    if status != "completed" || original_bytes <= 0 {
        return NO_VALUE.to_string();
    }
    let saved = (original_bytes - uploaded_bytes.max(0)).max(0);
    let pct = (saved as f64 / original_bytes as f64 * 100.0).max(0.0);
    let text = format!("{:.1}", pct);
    if text == "0.0" {
        "0%".to_string()
    } else {
        format!("{text}%")
    }
}

/// Placeholder of a value cell that has no meaningful value (stopped rows,
/// files still uploading).
const NO_VALUE: &str = "-";

/// Plain sentence on the report of a backup the user stopped (REP-1).
const BACKUP_CANCELLED_SUMMARY: &str = "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped.";

/// Text colour of the "Files failed" value on a backup report. Red only when
/// files really failed: on a backup the user stopped, the file that was
/// uploading counts as failed, and painting that red would contradict the
/// neutral "Cancelled" pill and the "You stopped this backup" sentence.
fn failed_count_class(files_failed: i32, cancelled: bool) -> &'static str {
    if files_failed > 0 && !cancelled {
        "text-error"
    } else {
        ""
    }
}

/// Whether a backup job is one the user cancelled. There is no `cancelled`
/// status: a cancel is stored as `failed` with [`BACKUP_CANCELLED_MESSAGE`]
/// (see `core::applications::backup::backup_job`). Matching both keeps a real
/// failure that happens to have no message from ever showing as a cancel.
fn is_cancelled_backup(status: &str, error_message: Option<&str>) -> bool {
    status == "failed" && error_message == Some(BACKUP_CANCELLED_MESSAGE)
}

/// Status label of a backup report: "Cancelled" for a cancel, otherwise the
/// shared [`display_job_status`] label.
fn backup_status_label(status: &str, cancelled: bool) -> &'static str {
    if cancelled {
        "Cancelled"
    } else {
        display_job_status(status)
    }
}

/// Classes of a report status pill. A cancel is the user's choice, so it is
/// neutral (grey), never red like a failure.
fn report_status_pill_class(status: &str, cancelled: bool) -> &'static str {
    if cancelled {
        return "bg-bg text-text-secondary border border-border";
    }
    match status {
        "completed" => "bg-success-tint text-success",
        "failed" | "interrupted" => "bg-error-tint text-error",
        _ => "bg-warning-tint text-warning",
    }
}

thread_local! {
    /// Session cache of "was this `failed` backup job a cancel?", by job id.
    /// The list summary has no error message, so the answer comes from one
    /// detail request per failed row, made once per session (REP-1).
    static CANCELLED_LOOKUP: RefCell<HashMap<Uuid, bool>> = RefCell::new(HashMap::new());
    /// Job ids whose detail request is on its way, so a re-render never sends
    /// a second request for the same row.
    static CANCELLED_IN_FLIGHT: RefCell<HashSet<Uuid>> = RefCell::new(HashSet::new());
    /// Set by a folder card's "View report" while its backup runs: the Backup
    /// reports list then opens the running report instead of only listing it.
    static OPEN_RUNNING_REPORT: Cell<bool> = const { Cell::new(false) };
}

/// The cancelled answers known so far this session.
fn cancelled_lookup_snapshot() -> HashMap<Uuid, bool> {
    CANCELLED_LOOKUP.with(|cache| cache.borrow().clone())
}

/// Records whether job `id` was a cancel, for every list opened later.
fn remember_cancelled(id: Uuid, cancelled: bool) {
    CANCELLED_LOOKUP.with(|cache| {
        cache.borrow_mut().insert(id, cancelled);
    });
}

/// The cached answer to "was job `id` a cancel?", if this session has one.
pub(crate) fn known_cancelled(id: Uuid) -> Option<bool> {
    CANCELLED_LOOKUP.with(|cache| cache.borrow().get(&id).copied())
}

/// Whether failed job `id` was a cancel, from the session cache or from one
/// detail request (REP-2: the Dashboard asks this for the latest failed job).
/// The answer is cached for the Reports list too. `None` when the request
/// failed (logged, not cached, asked again next time) or another view's
/// request for the same job is still on its way (that view caches it).
pub(crate) async fn lookup_cancelled(id: Uuid) -> Option<bool> {
    if let Some(known) = known_cancelled(id) {
        return Some(known);
    }
    let started = CANCELLED_IN_FLIGHT.with(|set| set.borrow_mut().insert(id));
    if !started {
        return None;
    }
    let result = tauri_invoke::<_, DecryptedBackupJobDetailResponse>(
        "get_backup_job_detail",
        "request",
        GetBackupJobDetailRequest { id },
    )
    .await;
    CANCELLED_IN_FLIGHT.with(|set| {
        set.borrow_mut().remove(&id);
    });
    match result {
        Ok(resp) => {
            let cancelled =
                is_cancelled_backup(&resp.job.status, resp.job.error_message.as_deref());
            remember_cancelled(id, cancelled);
            Some(cancelled)
        }
        Err(e) => {
            leptos::logging::warn!(
                "Couldn't check whether backup {id} was cancelled: {}",
                e.user_message()
            );
            None
        }
    }
}

/// Failed rows among `jobs` whose cancel/failure answer is neither known nor
/// on its way. Only `failed` rows can be a cancel; every other status is
/// shown as is. Pure, so the "no request storm" rule is unit-tested.
fn jobs_needing_cancel_lookup(
    jobs: &[BackupJobSummary],
    known: &HashMap<Uuid, bool>,
    in_flight: &HashSet<Uuid>,
) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = jobs
        .iter()
        .filter(|job| job.status == "failed")
        .map(|job| job.id)
        .filter(|id| !known.contains_key(id) && !in_flight.contains(id))
        .collect();
    ids.dedup();
    ids
}

/// The running row the Reports list should open, when a folder card asked
/// for "its" running report: the first running job of the running config (or
/// of any config when the run did not say which, as a scheduled run does).
fn running_job_to_open(jobs: &[BackupJobSummary], bp: &BackupProgress) -> Option<Uuid> {
    jobs.iter()
        .find(|job| {
            matches!(job.status.as_str(), "running" | "in_progress" | "queued")
                && bp
                    .active_config_id
                    .is_none_or(|id| id == job.backup_config_id)
        })
        .map(|job| job.id)
}

/// Whether the report detail of a job shows the app's live counters instead
/// of the job row's own numbers.
///
/// The job must still be "running" in its row and be the run of this app (a
/// run that did not say which config, as a scheduled run, counts as it). The
/// live counters are used while the run goes on, and also once it has ended
/// while the report was open (`run_ended_here`) until the refetched row is no
/// longer "running": the row keeps 0 files and 0 B until the server writes
/// the final numbers, so falling back to it at the end showed "Running,
/// 0 of 0, 0 B" for a moment (caught by the progress-views spec).
fn report_uses_live_numbers(
    job_status: &str,
    job_config_id: Uuid,
    bp: &BackupProgress,
    run_ended_here: bool,
) -> bool {
    matches!(job_status, "in_progress" | "running" | "queued")
        && bp.active_config_id.is_none_or(|id| id == job_config_id)
        && (bp.is_running || run_ended_here)
}

/// Files, Stored and Saved cells of one Backup > Backup reports row (PROG-1).
///
/// A running row of the backup this app is running shows the live numbers on
/// the same bases as the progress card: "finished / total" files, the live
/// stored figure, and "Calculating..." then "In progress" for Saved (the
/// figure needs the finished job). A row the server lists as running that is
/// not the live backup shows the server's numbers, also with "In progress".
/// Finished rows are unchanged.
fn report_row_cells(job: &BackupJobSummary, bp: &BackupProgress) -> (String, u64, String) {
    let is_running = matches!(job.status.as_str(), "running" | "in_progress" | "queued");
    if !is_running {
        return (
            job.total_files.to_string(),
            job.uploaded_bytes.max(0) as u64,
            backup_savings_label(job.status.as_str(), job.original_bytes, job.uploaded_bytes),
        );
    }
    // A scheduled run does not set `active_config_id`; its events still fill
    // `bp`, so a missing id counts as this row's backup (as before PROG-1).
    let is_live = bp
        .active_config_id
        .is_none_or(|id| id == job.backup_config_id);
    if is_live {
        (
            bp.report_row_files_text(),
            bp.uploaded_bytes,
            bp.report_row_saved_text(),
        )
    } else {
        (
            job.total_files.to_string(),
            job.uploaded_bytes.max(0) as u64,
            "In progress".to_string(),
        )
    }
}

/// Bytes saved and the saved percentage over the files that completed.
///
/// Failed or unfinished files are left out: nothing of them was kept as a new
/// version, so their size is not storage saved. Returns `None` when no file
/// completed, so the report never shows a saving for a backup that stored nothing.
fn completed_files_savings(files: &[DecryptedBackupJobFileSummary]) -> Option<(u64, f64)> {
    let (original, uploaded) = files
        .iter()
        .filter(|f| f.status == "completed")
        .fold((0i64, 0i64), |(o, u), f| {
            (o + f.original_size.max(0), u + f.uploaded_size.max(0))
        });
    if original <= 0 {
        return None;
    }
    let saved = (original - uploaded).max(0);
    Some((saved as u64, saved as f64 / original as f64 * 100.0))
}

/// Text of the per-file "Storage saved" cell: a failed or unfinished file saved nothing.
fn file_savings_label(file: &DecryptedBackupJobFileSummary) -> String {
    if file.status != "completed" {
        return "—".to_string();
    }
    format_bytes((file.original_size - file.uploaded_size).max(0) as u64)
}

/// Debounce of the report's file-table refresh while the live counters move.
const REPORT_LIVE_REFRESH_MS: i32 = 1_000;

/// Tooltip of the "Already stored" cell.
const ALREADY_STORED_TITLE: &str =
    "An identical copy was already in your backup, so nothing new was uploaded";

/// Whether a file of the report was completed without uploading anything new:
/// every part of it was already in the backup (an identical copy). Its Stored
/// and Saved cells then say "Already stored" instead of "0 B" and its whole
/// size in green (REP-1). An empty file (no parts) is not counted as one.
fn file_already_stored(file: &DecryptedBackupJobFileSummary) -> bool {
    file.status == "completed"
        && file.total_chunks > 0
        && file.deduplicated_chunks >= file.total_chunks
}

/// Text of the per-file "Reused" cell: "2 of 5 parts" were already in the
/// backup. "-" when nothing was reused or the parts are not known yet (a file
/// still uploading has 0 parts), so the cell never shows a bare "0/0".
fn file_reused_label(deduplicated_chunks: i32, total_chunks: i32) -> String {
    if total_chunks <= 0 || deduplicated_chunks <= 0 {
        return NO_VALUE.to_string();
    }
    format!(
        "{} of {} parts",
        deduplicated_chunks.min(total_chunks),
        total_chunks
    )
}

/// "1 system file hidden" / "3 system files hidden", next to the system files
/// toggle of a report's file list.
fn system_files_hidden_text(count: usize) -> String {
    if count == 1 {
        "1 system file hidden".to_string()
    } else {
        format!("{count} system files hidden")
    }
}

/// Label of the system files toggle: says what a click does.
fn system_files_toggle_label(showing: bool) -> &'static str {
    if showing {
        "Hide system files"
    } else {
        "Show system files"
    }
}

/// Why a folder card's "Run Now" is disabled, if it is: another backup is
/// running (only one runs at a time). `None` when the card can start or when
/// its own backup is the running one (the card shows "Running" then). A run
/// that did not say which config it is (a scheduled run) may be this folder's,
/// so the caption then just says a backup is running.
fn run_now_blocked_reason(bp: &BackupProgress, config_id: Uuid) -> Option<&'static str> {
    if !bp.is_running {
        return None;
    }
    match bp.active_config_id {
        Some(id) if id == config_id => None,
        Some(_) => Some("Another backup is running"),
        None => Some("A backup is running"),
    }
}

/// Checks report search text against identity, status, date, and short job id fields.
fn backup_report_matches_query(
    query: &str,
    identity: &BackupReportIdentity,
    status: &str,
    started: &str,
    job_id: Uuid,
) -> bool {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return true;
    }
    let haystack = format!(
        "{} {} {} {} {} {}",
        identity.display_name,
        identity.source_directory,
        identity.storage_label,
        status,
        started,
        short_job_id(job_id),
    )
    .to_lowercase();
    haystack.contains(&query)
}

/// The three segments of the Backup page's single tab row (UI-TABS-1):
/// `[ Backups | Backup reports | Restore reports ]`. Replaces the old
/// "Backups | Reports" row plus the "Backup reports | Restore reports" sub-row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupTab {
    /// The folder cards (default).
    Backups,
    /// The backup report list (and one backup report when opened).
    BackupReports,
    /// The restore report list (and one restore report when opened).
    RestoreReports,
}

impl BackupTab {
    /// Every tab, in the order the row shows them.
    pub(crate) const ALL: [BackupTab; 3] = [
        BackupTab::Backups,
        BackupTab::BackupReports,
        BackupTab::RestoreReports,
    ];

    /// The tab a main view opens on. Deep links ("View report", "See Backup
    /// reports", an interrupted restore's "View report") pick the view; every
    /// view that is not a report view opens the default "Backups" tab.
    pub(crate) fn for_view(view: MainView) -> BackupTab {
        match view {
            MainView::BackupReports => BackupTab::BackupReports,
            MainView::RestoreReports => BackupTab::RestoreReports,
            _ => BackupTab::Backups,
        }
    }

    /// The label shown on the tab.
    pub(crate) fn label(self) -> &'static str {
        match self {
            BackupTab::Backups => "Backups",
            BackupTab::BackupReports => "Backup reports",
            BackupTab::RestoreReports => "Restore reports",
        }
    }

    /// Stable DOM id of the tab button, so the tab panel can point back at the
    /// selected tab with `aria-labelledby` (and e2e tests can find it).
    pub(crate) fn dom_id(self) -> &'static str {
        match self {
            BackupTab::Backups => "backup-tab-backups",
            BackupTab::BackupReports => "backup-tab-backup-reports",
            BackupTab::RestoreReports => "backup-tab-restore-reports",
        }
    }

    /// Which report list the tab shows; `None` for the folder cards. The
    /// status chip row only exists inside a report list, so it shows on the
    /// two report tabs only.
    pub(crate) fn report_kind(self) -> Option<ReportKind> {
        match self {
            BackupTab::Backups => None,
            BackupTab::BackupReports => Some(ReportKind::Backup),
            BackupTab::RestoreReports => Some(ReportKind::Restore),
        }
    }
}

/// Where a folder card's "View report" / "See Backup reports" links go.
const CARD_REPORTS_VIEW: MainView = MainView::BackupReports;

/// DOM id of the Backup page's single tab panel (its content swaps with the tab).
const BACKUP_TABPANEL_ID: &str = "backup-tabpanel";

#[component]
pub fn BackupView(#[prop(default = BackupTab::Backups)] initial_tab: BackupTab) -> impl IntoView {
    let (active_tab, set_active_tab) = signal(initial_tab);
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    let configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>> = RwSignal::new(Vec::new());
    let loading: RwSignal<bool> = RwSignal::new(true);
    // Set when the config load fails, so the tab shows the error with Retry instead
    // of "No folders are being protected yet".
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);

    // The account's computers (DEV-1), to name each folder's computer and mark a
    // replaced one. Empty when they couldn't be loaded (best effort).
    let devices: RwSignal<Vec<DeviceSummary>> = RwSignal::new(Vec::new());

    // Fetch all backup configs for the user (on unlock and on Retry).
    let load_configs = move || {
        loading.set(true);
        load_error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
                Ok(resp) => {
                    let _ = devices.try_set(resp.devices);
                }
                Err(e) => leptos::logging::warn!("BackupView: couldn't load the computers: {e}"),
            }
            let result = tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                "list_all_backup_configs",
            )
            .await;
            match LoadState::from_result(result.map_err(|e| {
                leptos::logging::warn!("BackupView: failed to load configs: {}", e);
                format!("Couldn't load your backups. {}", e.user_message())
            })) {
                LoadState::Ready(resp) => {
                    let _ = configs.try_set(resp);
                }
                LoadState::Failed(message) => {
                    let _ = load_error.try_set(Some(message));
                }
                LoadState::Loading => {}
            }
            let _ = loading.try_set(false);
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load_configs();
    });
    let retry_configs = Callback::new(move |_: ()| load_configs());

    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Backup"</h2>
            <p class="text-text-secondary mb-6 md:mb-8 text-sm md:text-base">"Run backups and review backup history"</p>

            // One tab row (UI-TABS-1): tablist / tab / tabpanel, like Settings,
            // so screen readers announce "Restore reports, tab, 3 of 3, selected".
            <div
                class="flex gap-1 mb-6 bg-surface border border-border rounded-xl p-1 overflow-x-auto flex-nowrap"
                role="tablist"
                aria-label="Backup sections"
                data-testid="backup-tablist"
            >
                {BackupTab::ALL.into_iter().map(|tab| {
                    view! {
                        <button
                            type="button"
                            role="tab"
                            id=tab.dom_id()
                            aria-controls=BACKUP_TABPANEL_ID
                            aria-selected=move || if active_tab.get() == tab { "true" } else { "false" }
                            class=move || if active_tab.get() == tab {
                                "flex-1 py-2 px-3 md:px-4 rounded-lg bg-primary-tint text-primary-light font-medium text-xs md:text-sm transition-all whitespace-nowrap"
                            } else {
                                "flex-1 py-2 px-3 md:px-4 rounded-lg text-text-secondary hover:text-text-primary text-xs md:text-sm transition-all whitespace-nowrap"
                            }
                            on:click=move |_| set_active_tab.set(tab)
                        >
                            {tab.label()}
                        </button>
                    }
                }).collect_view()}
            </div>

            // Tab content. Re-created on every tab click, as before: an open
            // report closes and each list starts on its own "All" chip, so the
            // backup filter never leaks into the restore list.
            <div
                role="tabpanel"
                id=BACKUP_TABPANEL_ID
                aria-labelledby=move || active_tab.get().dom_id()
            >
                {move || match active_tab.get().report_kind() {
                    Some(kind) => view! { <ReportsTab kind=kind configs=configs devices=devices /> }.into_any(),
                    None => view! { <BackupsTab configs=configs devices=devices loading=loading load_error=load_error on_retry=retry_configs session=session /> }.into_any(),
                }}
            </div>
        </div>
    }
}

// ── Backups Tab ────────────────────────────────────────────────────

#[component]
fn BackupsTab(
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    /// The account's computers (empty if they couldn't be loaded).
    devices: RwSignal<Vec<DeviceSummary>>,
    loading: RwSignal<bool>,
    /// Why the config load failed, if it did.
    load_error: RwSignal<Option<String>>,
    /// Reload the configs after a failure.
    on_retry: Callback<()>,
    session: ReadSignal<SessionInfo>,
) -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    // UX-NAV-01: "Add folder" goes to Settings > Backups with the wizard open.
    let add_folder = AddFolderNav::from_context();

    view! {
        <div>
            // Live progress while running; the result panel after it ends (until dismissed).
            <LiveBackupProgressCard
                configs=configs
                card_class="glass bg-surface border border-border rounded-2xl p-4 md:p-6 mb-6"
            />

            // Config cards — show ALL configs (active + disabled)
            {move || {
                if loading.get() {
                    return view! {
                        <div class="space-y-4">
                            {(0..2).map(|_| view! {
                                <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-5 animate-pulse">
                                    <div class="flex items-start gap-3">
                                        <div class="w-10 h-10 rounded-xl bg-bg"></div>
                                        <div class="flex-1">
                                            <div class="h-4 bg-bg rounded w-1/3 mb-2"></div>
                                            <div class="h-3 bg-bg rounded w-2/3 mb-1"></div>
                                            <div class="h-3 bg-bg rounded w-1/2"></div>
                                        </div>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }

                if let Some(message) = load_error.get() {
                    return view! { <LoadError message=message on_retry=on_retry /> }.into_any();
                }

                let mut cfgs = configs.get();
                if cfgs.is_empty() {
                    return view! {
                        <div class="glass bg-surface border border-border rounded-2xl p-6 md:p-8 flex flex-col items-center gap-4">
                            <p class="text-text-secondary">"No folders are being protected yet."</p>
                            <button
                                type="button"
                                data-testid="add-folder-to-protect"
                                class="px-4 py-2 bg-primary text-white rounded-lg text-sm font-medium hover:bg-primary-light transition-colors"
                                on:click=move |_| go_to_add_folder(add_folder, set_phase)
                            >
                                "Add Folder to Protect"
                            </button>
                        </div>
                    }.into_any();
                }

                let physical_device_id = session.get().physical_device_id.clone();

                // Sort: current device first, then active before disabled
                cfgs.sort_by(|a, b| {
                    let a_current = a.physical_device_id.as_deref() == Some(&physical_device_id);
                    let b_current = b.physical_device_id.as_deref() == Some(&physical_device_id);
                    b_current.cmp(&a_current)
                        .then(b.is_active.cmp(&a.is_active))
                });

                let device_list = devices.get();
                let restore_only = session.get().restore_only;
                view! {
                    <div class="grid grid-cols-1 gap-4">
                        {cfgs.into_iter().map(|cfg| {
                            let is_current_device = cfg.physical_device_id.as_deref() == Some(&physical_device_id);
                            let device = folder_device(&cfg, &device_list).cloned();
                            view! {
                                <BackupConfigCard
                                    config=cfg
                                    is_current_device=is_current_device
                                    device=device
                                    restore_only=restore_only
                                />
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

// ── Reports Tab ────────────────────────────────────────────────────

/// One report tab: the backup or restore report list, or the one report the
/// user opened from it ("Back to reports" returns to the list).
#[component]
fn ReportsTab(
    /// Which reports this tab lists.
    kind: ReportKind,
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    /// The account's computers, to name each report's device.
    devices: RwSignal<Vec<DeviceSummary>>,
) -> impl IntoView {
    let (selected_job, set_selected_job) = signal(Option::<Uuid>::None);
    let on_select = Callback::new(move |id| set_selected_job.set(Some(id)));
    let on_back = move || set_selected_job.set(None);

    view! {
        <div>
            {move || match (kind, selected_job.get()) {
                (ReportKind::Restore, Some(job_id)) => {
                    view! { <RestoreJobDetailView job_id=job_id configs=configs devices=devices on_back=on_back /> }.into_any()
                }
                (ReportKind::Restore, None) => {
                    view! { <RestoreJobsList configs=configs devices=devices on_select=on_select /> }.into_any()
                }
                (ReportKind::Backup, Some(job_id)) => {
                    view! { <BackupJobDetailView job_id=job_id configs=configs devices=devices on_back=on_back /> }.into_any()
                }
                (ReportKind::Backup, None) => {
                    view! { <BackupJobsList configs=configs devices=devices on_select=on_select /> }.into_any()
                }
            }}
        </div>
    }
}

// ── Backup Jobs List ───────────────────────────────────────────────

/// Rows of the backup report list that pass the status chip and the search.
/// Shared by the table and the cancelled lookup, so the lookup only asks about
/// rows the user can see.
fn filter_visible_backup_jobs(
    jobs: Vec<BackupJobSummary>,
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    devices: &[DeviceSummary],
    query: &str,
    filter: ReportStatusFilter,
) -> Vec<BackupJobSummary> {
    jobs.into_iter()
        .filter(|job| report_status_matches(&job.status, filter))
        .filter(|job| {
            let identity = backup_report_identity(configs, devices, job.backup_config_id);
            let started = format_local_datetime(&job.started_at);
            backup_report_matches_query(query, &identity, &job.status, &started, job.id)
        })
        .collect()
}

#[component]
fn BackupJobsList(
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    devices: RwSignal<Vec<DeviceSummary>>,
    on_select: Callback<Uuid>,
) -> impl IntoView {
    let (jobs, set_jobs) = signal(Vec::<BackupJobSummary>::new());
    let (total_count, set_total_count) = signal(0i64);
    let (page, set_page) = signal(1i64);
    let (loading, set_loading) = signal(true);
    // Why the list failed to load, shown with Retry instead of "No jobs found".
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let search_query: RwSignal<String> = RwSignal::new(String::new());
    let status_filter: RwSignal<ReportStatusFilter> = RwSignal::new(ReportStatusFilter::All);
    let (backup_progress, _) = use_context::<BackupProgressSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let page_size = 10i64;
    // Which `failed` rows were cancels (REP-1), seeded from the session cache.
    let cancelled_ids: RwSignal<HashMap<Uuid, bool>> = RwSignal::new(cancelled_lookup_snapshot());

    let fetch_jobs = move || {
        set_loading.set(true);
        load_error.set(None);
        let current_page = page.get_untracked();
        spawn_local(async move {
            let req = ListBackupJobsRequest {
                page: current_page,
                page_size,
            };
            match tauri_invoke::<_, ListBackupJobsResponse>("list_backup_jobs", "request", req)
                .await
            {
                Ok(resp) => {
                    // A folder card's "View report" asked for its running report.
                    let open_running = OPEN_RUNNING_REPORT.with(|flag| flag.replace(false));
                    let to_open = open_running
                        .then(|| running_job_to_open(&resp.jobs, &backup_progress.get_untracked()))
                        .flatten();
                    set_jobs.set(resp.jobs);
                    set_total_count.set(resp.total_count);
                    if let Some(id) = to_open {
                        on_select.run(id);
                    }
                }
                Err(e) => {
                    leptos::logging::warn!("Failed to list backup jobs: {}", e);
                    let _ = load_error.try_set(Some(format!(
                        "Couldn't load your backup reports. {}",
                        e.user_message()
                    )));
                }
            }
            set_loading.set(false);
        });
    };

    // Fetch on mount and when page changes
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        let _ = page.get();
        fetch_jobs();
    });

    // REP-1: a cancel is stored as `failed` and the list summary has no error
    // message, so ask for the detail of each visible failed row, once per
    // session and one request at a time. Until the answer arrives the row
    // shows the generic "Failed"; then it switches to "Cancelled" if it was.
    Effect::new(move || {
        let visible = filter_visible_backup_jobs(
            jobs.get(),
            &configs.get(),
            &devices.get(),
            &search_query.get(),
            status_filter.get(),
        );
        let in_flight = CANCELLED_IN_FLIGHT.with(|set| set.borrow().clone());
        let ids = jobs_needing_cancel_lookup(&visible, &cancelled_ids.get_untracked(), &in_flight);
        if ids.is_empty() {
            return;
        }
        // `lookup_cancelled` marks each id in flight before its request, so a
        // re-run of this effect meanwhile sends no second request.
        spawn_local(async move {
            for id in ids {
                if let Some(cancelled) = lookup_cancelled(id).await {
                    let _ = cancelled_ids.try_update(|known| {
                        known.insert(id, cancelled);
                    });
                }
            }
        });
    });

    let total_pages = move || ((total_count.get() as f64) / (page_size as f64)).ceil() as i64;

    view! {
        <div class="min-h-[120px]">
            {move || {
                if loading.get() {
                    return view! {
                        <div class="space-y-2">
                            {(0..3).map(|_| view! {
                                <div class="glass bg-surface border border-border rounded-xl p-4 animate-pulse">
                                    <div class="flex items-center justify-between">
                                        <div class="flex items-center gap-3">
                                            <div class="h-5 w-16 bg-bg rounded-full"></div>
                                            <div class="h-4 w-28 bg-bg rounded"></div>
                                        </div>
                                        <div class="h-4 w-32 bg-bg rounded"></div>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }

                if let Some(message) = load_error.get() {
                    return view! {
                        <LoadError message=message on_retry=Callback::new(move |_| fetch_jobs()) />
                    }.into_any();
                }

                let job_list = jobs.get();
                if job_list.is_empty() {
                    return view! {
                        <div class="glass bg-surface border border-border rounded-2xl p-6 text-center">
                            <p class="text-text-secondary">"No backup jobs found."</p>
                        </div>
                    }.into_any();
                }

                let bp = backup_progress.get();
                let config_list = configs.get();
                let device_list = devices.get();
                let cancelled_known = cancelled_ids.get();
                let is_cancelled_row = move |job: &BackupJobSummary| {
                    job.status == "failed" && cancelled_known.get(&job.id).copied().unwrap_or(false)
                };
                let visible_jobs = filter_visible_backup_jobs(
                    job_list,
                    &config_list,
                    &device_list,
                    &search_query.get(),
                    status_filter.get(),
                );
                let has_visible_jobs = !visible_jobs.is_empty();

                view! {
                    <div class="glass bg-surface border border-border rounded-2xl overflow-hidden">
                        <div class="px-4 md:px-5 py-3 border-b border-border space-y-3">
                            <div class="relative">
                                <svg class="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-text-secondary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                    <circle cx="11" cy="11" r="8" />
                                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                                </svg>
                                <input
                                    type="search"
                                    aria-label="Search this page"
                                    class="w-full bg-input border border-border rounded-lg pl-9 pr-8 py-2 text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                    placeholder="Search this page"
                                    prop:value=move || search_query.get()
                                    on:input=move |ev| search_query.set(event_target_value(&ev))
                                />
                                {move || (!search_query.get().is_empty()).then(|| view! {
                                    <button
                                        type="button"
                                        aria-label="Clear search"
                                        class="absolute right-2 top-1/2 -translate-y-1/2 w-5 h-5 flex items-center justify-center rounded-full text-text-secondary hover:text-text-primary hover:bg-bg transition-colors"
                                        on:click=move |_| search_query.set(String::new())
                                    >
                                        <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                            <line x1="18" y1="6" x2="6" y2="18" />
                                            <line x1="6" y1="6" x2="18" y2="18" />
                                        </svg>
                                    </button>
                                })}
                            </div>
                            <div class="flex flex-wrap items-center gap-1.5" data-testid="report-status-chips">
                                {[
                                    (ReportStatusFilter::All, "All"),
                                    (ReportStatusFilter::Completed, "Completed"),
                                    (ReportStatusFilter::CompletedWithErrors, "With errors"),
                                    (ReportStatusFilter::Failed, "Failed"),
                                    (ReportStatusFilter::Running, "Running"),
                                ].into_iter().map(|(filter, label)| view! {
                                    <button
                                        class=move || if status_filter.get() == filter {
                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-primary text-white transition-colors"
                                        } else {
                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                                        }
                                        on:click=move |_| status_filter.set(filter)
                                    >
                                        {label}
                                    </button>
                                }).collect_view()}
                            </div>
                        </div>

                        <div class="hidden md:block overflow-hidden">
                            <table class="w-full table-fixed text-sm">
                                <thead>
                                    <tr class="border-b border-border text-text-secondary">
                                        <th class="text-left p-2 w-[132px]">"Status"</th>
                                        <th class="text-left p-2">"Backup"</th>
                                        <th class="text-left p-2 w-[132px]">"Started"</th>
                                        <th class="text-right p-2 w-[88px]" title=REPORT_FILES_TITLE>"Files"</th>
                                        <th class="text-right p-2 w-[84px]">"Stored"</th>
                                        <th class="text-right p-2 w-[112px]">"Saved"</th>
                                        <th class="hidden lg:table-cell text-right p-2 w-[78px]">"Duration"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {visible_jobs.iter().map(|job| {
                                        let job_id = job.id;
                                        let identity = backup_report_identity(&config_list, &device_list, job.backup_config_id);
                                        let cancelled = is_cancelled_row(job);
                                        let status_class = report_status_pill_class(&job.status, cancelled);
                                        let started = format_local_datetime_compact(&job.started_at);
                                        let started_full = format_local_datetime_sec(&job.started_at);
                                        let (display_files, display_uploaded_bytes, savings) = report_row_cells(job, &bp);
                                        let savings_class = if savings.ends_with('%') && savings != "0%" {
                                            "p-2 text-right whitespace-nowrap text-success"
                                        } else {
                                            "p-2 text-right whitespace-nowrap text-text-secondary"
                                        };
                                        let duration = report_duration_label(job.started_at, job.completed_at);
                                        let finished = !matches!(job.status.as_str(), "running" | "in_progress" | "queued");
                                        view! {
                                            <tr class="border-b border-border-alpha hover:bg-bg/30 transition-colors">
                                                <td class="p-2">
                                                    <span data-testid="backup-report-status" class={format!("inline-block px-2 py-0.5 rounded-full text-xs font-medium {}", status_class)}>
                                                        {backup_status_label(job.status.as_str(), cancelled)}
                                                    </span>
                                                </td>
                                                <td class="p-2 min-w-0">
                                                    // UX-A11Y-02: the report opens from a real button
                                                    // (focusable, Enter/Space), not a clickable row.
                                                    <button
                                                        type="button"
                                                        data-testid="backup-report-row"
                                                        class="block w-full text-left font-medium truncate hover:text-primary-light focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary rounded"
                                                        on:click=move |_| on_select.run(job_id)
                                                    >
                                                        {identity.display_name}
                                                    </button>
                                                    <div class="text-xs text-text-secondary truncate" title={identity.source_directory.clone()}>
                                                        {format!("{} -> {}", short_path(&identity.source_directory), identity.storage_label)}
                                                    </div>
                                                </td>
                                                <td class="p-2 whitespace-nowrap" title=started_full>{started}</td>
                                                <td
                                                    class="p-2 text-right whitespace-nowrap"
                                                    data-testid="backup-report-files"
                                                    title=finished.then_some(REPORT_FILES_TITLE)
                                                >
                                                    {display_files}
                                                </td>
                                                <td class="p-2 text-right whitespace-nowrap">{format_bytes(display_uploaded_bytes)}</td>
                                                <td class=savings_class data-testid="backup-report-saved">{savings}</td>
                                                <td class="hidden lg:table-cell p-2 text-right whitespace-nowrap">{duration}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>

                        <div class="md:hidden divide-y divide-border-alpha">
                            {visible_jobs.into_iter().map(|job| {
                                let job_id = job.id;
                                let identity = backup_report_identity(&config_list, &device_list, job.backup_config_id);
                                let cancelled = is_cancelled_row(&job);
                                let status_class = report_status_pill_class(&job.status, cancelled);
                                let started = format_local_datetime_compact(&job.started_at);
                                let (display_files, display_uploaded_bytes, savings) = report_row_cells(&job, &bp);
                                // No column header here, so a percentage says what it is;
                                // a stopped row has no saving to show.
                                let savings = if savings.ends_with('%') {
                                    Some(format!("{savings} saved"))
                                } else if savings == NO_VALUE {
                                    None
                                } else {
                                    Some(savings)
                                };
                                view! {
                                    <button
                                        data-testid="backup-report-row"
                                        class="w-full text-left px-4 py-3 hover:bg-bg/30 active:bg-bg/60 transition-colors"
                                        on:click=move |_| on_select.run(job_id)
                                    >
                                        <div class="flex items-center gap-2 mb-1.5">
                                            <span class={format!("px-2 py-0.5 rounded-full text-xs font-medium {}", status_class)}>
                                                {backup_status_label(job.status.as_str(), cancelled)}
                                            </span>
                                            <span class="text-xs text-text-secondary">{started}</span>
                                        </div>
                                        <div class="font-medium text-sm truncate">{identity.display_name}</div>
                                        <div class="text-xs text-text-secondary truncate">{format!("{} • {}", short_path(&identity.source_directory), identity.storage_label)}</div>
                                        <div class="flex items-center flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary mt-1.5">
                                            <span>{format!("{} files", display_files)}</span>
                                            <span>{format!("{} stored", format_bytes(display_uploaded_bytes))}</span>
                                            {savings.map(|text| view! { <span class="text-success">{text}</span> })}
                                        </div>
                                    </button>
                                }
                            }).collect_view()}
                        </div>

                        {if !has_visible_jobs {
                            view! {
                                <div class="px-4 py-8 text-center text-sm text-text-secondary">
                                    "No backup reports match the current filters."
                                </div>
                            }.into_any()
                        } else {
                            ().into_any()
                        }}
                    </div>
                }.into_any()
            }}

            // Pagination
            {move || {
                let tp = total_pages();
                if tp <= 1 {
                    return ().into_any();
                }
                let current = page.get();
                let prev_disabled = current <= 1;
                let next_disabled = current >= tp;
                let start = (current - 1) * page_size + 1;
                let end = (current * page_size).min(total_count.get());
                let total = total_count.get();
                let label = format!("Showing {}\u{2013}{} of {}", start, end, total);
                view! {
                    <div class="flex items-center justify-center gap-4 mt-6">
                        <button
                            class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:border-primary-glow transition-all disabled:opacity-30 disabled:cursor-not-allowed"
                            disabled=prev_disabled
                            on:click=move |_| set_page.update(|p| *p -= 1)
                        >
                            "Prev"
                        </button>
                        <span class="text-sm text-text-secondary">
                            {label}
                        </span>
                        <button
                            class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:border-primary-glow transition-all disabled:opacity-30 disabled:cursor-not-allowed"
                            disabled=next_disabled
                            on:click=move |_| set_page.update(|p| *p += 1)
                        >
                            "Next"
                        </button>
                    </div>
                }.into_any()
            }}
        </div>
    }
}

// ── Backup Job Detail View ─────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum FileStatusFilter {
    All,
    Completed,
    InProgress,
    Failed,
    Skipped,
}

/// Returns the parent directory portion of a path, abbreviated to `~/…/parent` form.
fn file_parent_dir(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let parts: Vec<&str> = normalized.rsplitn(2, '/').collect();
    if parts.len() >= 2 {
        let parent = parts[1];
        // Abbreviate home prefix
        for prefix in &["/Users/", "/home/"] {
            if let Some(rest) = parent.strip_prefix(prefix)
                && let Some(slash) = rest.find('/')
            {
                return format!("~/…/{}", rest[slash + 1..].rsplit('/').next().unwrap_or(""));
            }
        }
        // Fallback: just show the last directory component
        parent.rsplit('/').next().unwrap_or(parent).to_string()
    } else {
        String::new()
    }
}

#[component]
fn BackupJobDetailView<F: Fn() + 'static>(
    job_id: Uuid,
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    devices: RwSignal<Vec<DeviceSummary>>,
    on_back: F,
) -> impl IntoView {
    let (detail, set_detail) = signal(Option::<DecryptedBackupJobDetail>::None);
    let (loading, set_loading) = signal(true);
    // Why the detail failed to load; shown instead of "Job not found."
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let show_system = RwSignal::new(false);
    let file_status_filter = RwSignal::new(FileStatusFilter::All);
    // POLISH-1: the order the user picked from a header; `None` = the default
    // for the job's state (activity while running, file name A-Z when done).
    let file_order = RwSignal::new(Option::<FileOrder>::None);
    let (backup_progress, _) = use_context::<BackupProgressSignal>().unwrap();

    // Fetch job detail on mount and refresh every 5 s while the job is running.
    // This keeps the file table up to date without requiring per-file event tracking.
    // KPI counters are driven reactively by BackupProgressSignal (no refresh needed for those).
    let refresh_tick = RwSignal::new(0u32);

    Effect::new(move || {
        let tick = refresh_tick.get();
        spawn_local(async move {
            let req = GetBackupJobDetailRequest { id: job_id };
            match tauri_invoke::<_, DecryptedBackupJobDetailResponse>(
                "get_backup_job_detail",
                "request",
                req,
            )
            .await
            {
                Ok(resp) => {
                    let still_running = matches!(
                        resp.job.status.as_str(),
                        "in_progress" | "running" | "queued"
                    );
                    // The Reports list reuses this answer instead of asking again.
                    remember_cancelled(
                        job_id,
                        is_cancelled_backup(&resp.job.status, resp.job.error_message.as_deref()),
                    );
                    set_detail.set(Some(resp.job));
                    if tick == 0 {
                        set_loading.set(false);
                    }
                    // Only schedule the next poll when a backup is actually running.
                    // Without this guard, a job stuck in "running" state (e.g. after the
                    // app was force-killed) causes infinite polling on every open.
                    if still_running && backup_progress.get_untracked().is_running {
                        // No window means no poll; log it instead of panicking (UX-CODE-01).
                        if let Some(window) = web_sys::window() {
                            // Only the newest fetch keeps polling: if another refresh
                            // (the debounced one below) ran meanwhile, this timer stops,
                            // so poll chains never pile up.
                            let cb = wasm_bindgen::closure::Closure::once(move || {
                                if refresh_tick.try_get_untracked() == Some(tick) {
                                    refresh_tick.update(|n| *n += 1);
                                }
                            });
                            if window
                                .set_timeout_with_callback_and_timeout_and_arguments_0(
                                    cb.as_ref().unchecked_ref(),
                                    5_000,
                                )
                                .is_err()
                            {
                                leptos::logging::error!(
                                    "backup report: couldn't schedule the next refresh"
                                );
                            }
                            cb.forget();
                        } else {
                            leptos::logging::error!(
                                "backup report: no window, progress won't refresh"
                            );
                        }
                    }
                }
                Err(e) => {
                    leptos::logging::warn!("Failed to get job detail: {}", e);
                    let _ = load_error.try_set(Some(format!(
                        "Couldn't load this report. {}",
                        e.user_message()
                    )));
                    if tick == 0 {
                        set_loading.set(false);
                    }
                }
            }
        });
    });

    // When the backup signal transitions from running → stopped, trigger an immediate
    // re-fetch so the Report reflects the final DB state (completed or failed) without
    // waiting for the next 5-second poll tick.
    //
    // Two constraints prevent an infinite loop:
    // 1. `detail` is read with `get_untracked()` so updating it doesn't re-fire this
    //    effect (otherwise: set_detail → effect → refresh_tick++ → fetch → set_detail → …).
    // 2. `backup_was_running` tracks the previous `is_running` value so the effect only
    //    fires on the running→stopped edge, not when the view opens on a stale "running"
    //    job from a prior killed session.
    // Set when the run ends while this report is open: the KPI cells then keep
    // the run's final live numbers instead of the still-"running" row's zeros.
    let run_ended_here = RwSignal::new(false);
    let backup_was_running = StoredValue::new(backup_progress.get_untracked().is_running);
    Effect::new(move || {
        let bp = backup_progress.get();
        let previously_running = backup_was_running.get_value();
        backup_was_running.set_value(bp.is_running);
        if previously_running
            && !bp.is_running
            && detail
                .get_untracked()
                .map(|j| matches!(j.status.as_str(), "in_progress" | "running" | "queued"))
                .unwrap_or(false)
        {
            run_ended_here.set(true);
            refresh_tick.update(|n| *n += 1);
        }
    });

    // True while this job is the one running in this app: drives the live KPI
    // cells, the progress bar and the Cancel button. A run that did not say
    // which config it is (a scheduled run) counts as this job's, as in the list.
    let is_live = Signal::derive(move || {
        let bp = backup_progress.get();
        detail
            .get()
            .is_some_and(|j| report_uses_live_numbers(&j.status, j.backup_config_id, &bp, false))
    });
    // The KPI cells and the history sentence: live while the run goes on, and
    // still live (the run's final numbers) after it ended here, until the
    // refetched row is no longer "running" (see `report_uses_live_numbers`).
    let shows_live_numbers = Signal::derive(move || {
        let bp = backup_progress.get();
        let ended = run_ended_here.get();
        detail
            .get()
            .is_some_and(|j| report_uses_live_numbers(&j.status, j.backup_config_id, &bp, ended))
    });

    // HIST-1: what the report can say about files this run skipped. Needs the
    // folder's protected count now and whether this is the folder's newest job
    // (first page of the reports list), asked once when the job is finished.
    // A stopped run needs neither (its sentence uses its own count only).
    let history_protected = RwSignal::new(Option::<u64>::None);
    let history_newest = RwSignal::new(Option::<bool>::None);
    let history_requested = StoredValue::new(false);
    Effect::new(move || {
        let Some(job) = detail.get() else {
            return;
        };
        if history_requested.get_value()
            || !matches!(job.status.as_str(), "completed" | "completed_with_errors")
        {
            return;
        }
        history_requested.set_value(true);
        let config_id = job.backup_config_id;
        spawn_local(async move {
            let req = ListBackupJobsRequest {
                page: 1,
                page_size: 20,
            };
            match tauri_invoke::<_, ListBackupJobsResponse>("list_backup_jobs", "request", req)
                .await
            {
                Ok(resp) => {
                    let _ = history_newest
                        .try_set(is_newest_job_of_config(&resp.jobs, config_id, job_id));
                }
                // No sentence then; the rest of the report is unaffected.
                Err(e) => leptos::logging::warn!(
                    "backup report: couldn't check whether this is the newest run: {}",
                    e.user_message()
                ),
            }
            let count = fetch_protected_count(config_id).await;
            let _ = history_protected.try_set(count);
        });
    });

    // REP-1: keep the file table in step with the live "Files completed"
    // counter. When the live counts move, refresh the table once, at most
    // every REPORT_LIVE_REFRESH_MS, instead of waiting for the 5 s poll.
    let live_counts_seen = StoredValue::new((0u64, 0u64));
    let refresh_pending = StoredValue::new(false);
    Effect::new(move || {
        let bp = backup_progress.get();
        let counts = (bp.completed_files as u64, bp.failed_files as u64);
        if !is_live.get_untracked() || counts == live_counts_seen.get_value() {
            live_counts_seen.set_value(counts);
            return;
        }
        live_counts_seen.set_value(counts);
        if refresh_pending.get_value() {
            return;
        }
        let Some(window) = web_sys::window() else {
            return;
        };
        refresh_pending.set_value(true);
        let cb = wasm_bindgen::closure::Closure::once(move || {
            let _ = refresh_pending.try_set_value(false);
            let _ = refresh_tick.try_update(|n| *n += 1);
        });
        if window
            .set_timeout_with_callback_and_timeout_and_arguments_0(
                cb.as_ref().unchecked_ref(),
                REPORT_LIVE_REFRESH_MS,
            )
            .is_err()
        {
            refresh_pending.set_value(false);
            leptos::logging::error!("backup report: couldn't schedule the table refresh");
        }
        cb.forget();
    });

    view! {
        <div>
            <button
                class="flex items-center gap-1 text-sm text-text-secondary hover:text-text-primary mb-4 transition-colors"
                on:click=move |_| on_back()
            >
                <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M15 19l-7-7 7-7" />
                </svg>
                "Back to reports"
            </button>

            {move || {
                if loading.get() {
                    return view! {
                        <div class="text-text-secondary text-sm">"Loading job details..."</div>
                    }.into_any();
                }

                match detail.get() {
                    None => match load_error.get() {
                        Some(message) => view! { <ErrorAlert message=message /> }.into_any(),
                        None => view! {
                            <div class="text-text-secondary text-sm">"Job not found."</div>
                        }.into_any(),
                    },
                    Some(job) => {
                        let cancelled = is_cancelled_backup(&job.status, job.error_message.as_deref());
                        let status_class = report_status_pill_class(&job.status, cancelled);
                        let status_label = backup_status_label(&job.status, cancelled);
                        let is_running = matches!(job.status.as_str(), "in_progress" | "running" | "queued");
                        // One date format: compact on the page, seconds in the tooltip.
                        let started = format_local_datetime_compact(&job.started_at);
                        let started_full = format_local_datetime_sec(&job.started_at);
                        let (finished_label, finished_full) = if is_running {
                            ("In progress".to_string(), String::new())
                        } else {
                            match job.completed_at.as_ref() {
                                Some(at) => (format_local_datetime_compact(at), format_local_datetime_sec(at)),
                                None => ("—".to_string(), String::new()),
                            }
                        };
                        let total_files_succeeded = job.total_files_succeeded;
                        let total_files_failed = job.total_files_failed;
                        let total_files = job.total_files;
                        let uploaded_label = if is_running && job.uploaded_bytes == 0 {
                            "Calculating...".to_string()
                        } else {
                            format_bytes(job.uploaded_bytes as u64)
                        };
                        let original_bytes_label = format_bytes(job.original_bytes as u64);
                        let dedup_chunks = job.deduplicated_chunks;
                        let deduplicated_bytes = job.deduplicated_bytes;
                        // Counted over completed files only: a failed file saved nothing.
                        let space_saved_label = match completed_files_savings(&job.files) {
                            Some((saved, pct)) => format!("{} ({:.1}%)", format_bytes(saved), pct),
                            None if is_running => "Calculating...".to_string(),
                            None => "Nothing saved".to_string(),
                        };
                        let skipped_label = format_bytes(deduplicated_bytes as u64);
                        let has_dedup = deduplicated_bytes > 0;
                        let identity = backup_report_identity(&configs.get(), &devices.get(), job.backup_config_id);
                        let job_short_id = short_job_id(job.id);
                        let error_note = job.error_message.clone().map(|raw| {
                            if cancelled {
                                view! {
                                    <p class="mb-4 text-sm text-text-secondary" role="note" data-testid="report-cancelled-note">
                                        {BACKUP_CANCELLED_SUMMARY}
                                    </p>
                                }.into_any()
                            } else {
                                view! {
                                    <ReportErrorNote kind=ReportKind::Backup status=job.status.clone() raw=raw />
                                }.into_any()
                            }
                        });

                        view! {
                            <div>
                                <div class="mb-5">
                                    <h3 class="text-xl font-semibold text-text-primary truncate">{identity.display_name.clone()}</h3>
                                    <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-text-secondary mt-1">
                                        <span>"Backup report"</span>
                                        <span>"•"</span>
                                        <span>{status_label}</span>
                                    </div>
                                    <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-text-secondary mt-2">
                                        <span class="truncate max-w-full" title={identity.source_directory.clone()}>{short_path(&identity.source_directory)}</span>
                                        <span class="text-text-muted">"→"</span>
                                        <span>{identity.storage_label.clone()}</span>
                                        <span class="text-text-muted">"•"</span>
                                        <span class="truncate max-w-full">{format!("Device: {}", identity.device_label)}</span>
                                    </div>
                                </div>

                                // Summary stats
                                <div class="glass bg-surface border border-border rounded-2xl p-5 mb-4">
                                    <div class="flex items-center gap-3 mb-4">
                                        <span data-testid="report-status-pill" class={format!("px-2.5 py-1 rounded-full text-xs font-medium {}", status_class)}>
                                            {status_label}
                                        </span>
                                    </div>
                                    {error_note}
                                    // HIST-1: how this run relates to the folder's history.
                                    {
                                        let status = job.status.clone();
                                        let files_backed_up = total_files_succeeded.max(0) as u64;
                                        move || {
                                            if shows_live_numbers.get() {
                                                return None;
                                            }
                                            run_history_sentence(RunHistoryInput {
                                                status: &status,
                                                cancelled,
                                                files_backed_up,
                                                protected_now: history_protected.get(),
                                                is_newest_of_config: history_newest.get() == Some(true),
                                            })
                                            .map(|text| view! {
                                                <p class="mb-4 text-sm text-text-secondary" data-testid="report-run-history">{text}</p>
                                            })
                                        }
                                    }
                                    // The backup running here: same progress bar and Cancel
                                    // button as the Dashboard card.
                                    {move || is_live.get().then(|| view! { <LiveBackupProgressStrip /> })}

                                    // Default KPIs — simple and user-facing
                                    <div class="grid grid-cols-2 md:grid-cols-3 gap-4 text-sm">
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Started"</div>
                                            <div title=started_full>{started}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Finished"</div>
                                            <div title=finished_full>{move || if shows_live_numbers.get() { "In progress".to_string() } else { finished_label.clone() }}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Total files"</div>
                                            <div>{move || if shows_live_numbers.get() {
                                                backup_progress.get().total_files.to_string()
                                            } else {
                                                total_files.to_string()
                                            }}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Files completed"</div>
                                            <div>{move || if shows_live_numbers.get() {
                                                backup_progress.get().completed_files.to_string()
                                            } else {
                                                total_files_succeeded.to_string()
                                            }}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Files failed"</div>
                                            <div class={failed_count_class(total_files_failed, cancelled)}>{move || if shows_live_numbers.get() {
                                                backup_progress.get().failed_files.to_string()
                                            } else {
                                                total_files_failed.to_string()
                                            }}</div>
                                        </div>
                                    </div>

                                    // Advanced details — collapsed by default
                                    <div class="grid grid-cols-2 md:grid-cols-4 gap-4 text-sm mt-4">
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Stored"</div>
                                            <div>{move || if shows_live_numbers.get() {
                                                format_bytes(backup_progress.get().uploaded_bytes)
                                            } else {
                                                uploaded_label.clone()
                                            }}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Original size"</div>
                                            <div>{move || if shows_live_numbers.get() {
                                                format_bytes(backup_progress.get().total_bytes)
                                            } else {
                                                original_bytes_label.clone()
                                            }}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Storage saved"</div>
                                            <div class="text-success">{move || if shows_live_numbers.get() {
                                                // Completed files only, so the file in progress cannot make it swing.
                                                backup_progress.get().live_storage_saved_text()
                                            } else {
                                                space_saved_label.clone()
                                            }}</div>
                                        </div>
                                    </div>

                                    <details class="mt-4">
                                        <summary class="text-xs text-text-secondary cursor-pointer hover:text-text-primary transition-colors select-none">
                                            "Advanced details"
                                        </summary>
                                        <div class="grid grid-cols-2 md:grid-cols-4 gap-4 text-sm mt-3">
                                            {move || if !shows_live_numbers.get() { view! {
                                                <div>
                                                    <div class="text-text-secondary text-xs mb-1">"Chunks reused"</div>
                                                    <div>{dedup_chunks.to_string()}</div>
                                                </div>
                                            }.into_any() } else { ().into_any() }}
                                            <div>
                                                <div class="text-text-secondary text-xs mb-1">"Job"</div>
                                                <div class="text-text-secondary" title={job.id.to_string()}>{job_short_id.clone()}</div>
                                            </div>
                                            <div>
                                                <div class="text-text-secondary text-xs mb-1">"Backup config"</div>
                                                <div class="text-text-secondary">{short_job_id(job.backup_config_id)}</div>
                                            </div>
                                        </div>
                                        {if has_dedup { view! {
                                            <div class="mt-3 text-sm">
                                                <div class="text-text-secondary text-xs mb-1">"Skipped (already stored)"</div>
                                                <div class="text-success">{move || if shows_live_numbers.get() {
                                                    format_bytes(backup_progress.get().deduplicated_bytes)
                                                } else {
                                                    skipped_label.clone()
                                                }}</div>
                                            </div>
                                        }.into_any() } else { ().into_any() }}
                                    </details>
                                </div>

                                // File table
                                {
                                    let hidden_count = job.files.iter().filter(|f| is_system_file(&f.file_path)).count();
                                    let active_filter = file_status_filter.get();
                                    let order = file_order.get().unwrap_or(FileOrder::default_for(is_running));
                                    let mut files: Vec<_> = job.files.into_iter()
                                        .filter(|f| show_system.get() || !is_system_file(&f.file_path))
                                        .filter(|f| match active_filter {
                                            FileStatusFilter::All => true,
                                            FileStatusFilter::Completed => f.status == "completed",
                                            FileStatusFilter::InProgress => matches!(f.status.as_str(), "in_progress" | "running"),
                                            FileStatusFilter::Failed => f.status == "failed",
                                            FileStatusFilter::Skipped => f.status == "skipped",
                                        })
                                        .collect();
                                    sort_files(&mut files, order);
                                    view! {
                                        <div class="glass bg-surface border border-border rounded-2xl overflow-hidden">
                                            <div class="p-4 border-b border-border">
                                                // Top row: count + system files toggle
                                                <div class="flex items-center justify-between gap-3 mb-3">
                                                    <h3 class="font-semibold text-sm">{format!("Files ({})", files.len())}</h3>
                                                    <div class="flex items-center gap-2">
                                                        {if hidden_count > 0 && !show_system.get() {
                                                            view! {
                                                                <span class="text-xs text-text-secondary" data-testid="system-files-hidden">{system_files_hidden_text(hidden_count)}</span>
                                                            }.into_any()
                                                        } else { ().into_any() }}
                                                        <button
                                                            class=move || if show_system.get() {
                                                                "px-2.5 py-1 rounded-full text-xs font-medium bg-warning-tint text-warning border border-warning-border transition-colors"
                                                            } else {
                                                                "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                                                            }
                                                            on:click=move |_| show_system.update(|v| *v = !*v)
                                                            title="Show or hide system files (.DS_Store, node_modules, build artifacts…)"
                                                        >
                                                            {move || system_files_toggle_label(show_system.get())}
                                                        </button>
                                                    </div>
                                                </div>
                                                // Status filter pills
                                                <div class="flex flex-wrap gap-1.5">
                                                    {[
                                                        (FileStatusFilter::All,        "All"),
                                                        (FileStatusFilter::Completed,   "Completed"),
                                                        (FileStatusFilter::InProgress,  "In progress"),
                                                        (FileStatusFilter::Failed,      "Failed"),
                                                        (FileStatusFilter::Skipped,     "Skipped"),
                                                    ].into_iter().map(|(f, label)| view! {
                                                        <button
                                                            class=move || if file_status_filter.get() == f {
                                                                "px-2.5 py-1 rounded-full text-xs font-medium bg-primary-tint text-primary border border-primary-glow transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                                                            } else {
                                                                "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary border border-transparent transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                                                            }
                                                            on:click=move |_| file_status_filter.set(f)
                                                        >
                                                            {label}
                                                        </button>
                                                    }).collect_view()}
                                                </div>
                                            </div>

                                            // Desktop table
                                            <div class="hidden md:block overflow-x-auto">
                                                <table class="w-full text-sm">
                                                    <thead>
                                                        <tr class="border-b border-border text-text-secondary">
                                                            <SortableHeader label="File" key=FileSortKey::Name order=order file_order=file_order align="left" />
                                                            <SortableHeader label="Original size" key=FileSortKey::OriginalSize order=order file_order=file_order align="right" />
                                                            <SortableHeader label="Stored" key=FileSortKey::Stored order=order file_order=file_order align="right" />
                                                            <th class="text-right p-3">"Storage saved"</th>
                                                            <th class="text-right p-3" title="Parts of the file that were already in your backup">"Reused"</th>
                                                            <SortableHeader label="Status" key=FileSortKey::Status order=order file_order=file_order align="center" />
                                                        </tr>
                                                    </thead>
                                                    <tbody>
                                                        {files.iter().map(|f| {
                                                            let file_status_class = match f.status.as_str() {
                                                                "completed" => "text-success",
                                                                "failed" => "text-error",
                                                                _ => "text-warning",
                                                            };
                                                            let row_class = if f.status == "failed" {
                                                                "border-b border-border-alpha bg-error-tint/20"
                                                            } else {
                                                                "border-b border-border-alpha hover:bg-bg/30"
                                                            };
                                                            let basename = file_basename(&f.file_path);
                                                            let parent = file_parent_dir(&f.file_path);
                                                            view! {
                                                                <tr class=row_class>
                                                                    <td class="p-3 max-w-[300px]" title={f.file_path.clone()}>
                                                                        <div class="truncate font-medium" title={basename.clone()}>{basename.clone()}</div>
                                                                        {if !parent.is_empty() {
                                                                            view! { <div class="truncate text-xs text-text-secondary" title={parent.clone()}>{parent.clone()}</div> }.into_any()
                                                                        } else { ().into_any() }}
                                                                    </td>
                                                                    <td class="p-3 text-right whitespace-nowrap">{format_bytes(f.original_size as u64)}</td>
                                                                    {if file_already_stored(f) {
                                                                        view! {
                                                                            <td colspan="2" class="p-3 text-right whitespace-nowrap text-text-secondary" title=ALREADY_STORED_TITLE data-testid="file-already-stored">
                                                                                "Already stored"
                                                                            </td>
                                                                        }.into_any()
                                                                    } else {
                                                                        view! {
                                                                            <td class="p-3 text-right whitespace-nowrap">{format_bytes(f.uploaded_size as u64)}</td>
                                                                            <td class="p-3 text-right whitespace-nowrap text-success">{file_savings_label(f)}</td>
                                                                        }.into_any()
                                                                    }}
                                                                    <td class="p-3 text-right whitespace-nowrap">
                                                                        {file_reused_label(f.deduplicated_chunks, f.total_chunks)}
                                                                    </td>
                                                                    <td class={format!("p-3 text-center capitalize {}", file_status_class)}>
                                                                        {display_file_status(f.status.as_str())}
                                                                    </td>
                                                                </tr>
                                                            }
                                                        }).collect_view()}
                                                    </tbody>
                                                </table>
                                            </div>

                                            // Mobile card list
                                            <div class="md:hidden divide-y divide-border-alpha">
                                                {files.into_iter().map(|f| {
                                                    let file_status_class = match f.status.as_str() {
                                                        "completed" => "text-success",
                                                        "failed" => "text-error",
                                                        _ => "text-warning",
                                                    };
                                                    let basename = file_basename(&f.file_path);
                                                    let parent = file_parent_dir(&f.file_path);
                                                    view! {
                                                        <div class=if f.status == "failed" { "px-4 py-3 bg-error-tint/20" } else { "px-4 py-3" }>
                                                            <div class="font-medium text-sm mb-0.5 truncate" title={basename.clone()}>{basename.clone()}</div>
                                                            {if !parent.is_empty() {
                                                                view! { <div class="text-xs text-text-secondary mb-1 truncate" title={parent.clone()}>{parent.clone()}</div> }.into_any()
                                                            } else { ().into_any() }}
                                                            <div class="flex items-center flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary">
                                                                <span class={format!("capitalize font-medium {}", file_status_class)}>
                                                                    {display_file_status(f.status.as_str())}
                                                                </span>
                                                                {if file_already_stored(&f) {
                                                                    view! {
                                                                        <span>{format_bytes(f.original_size as u64)}</span>
                                                                        <span title=ALREADY_STORED_TITLE>"Already stored"</span>
                                                                    }.into_any()
                                                                } else {
                                                                    view! {
                                                                        <span>{format!("{} → {}", format_bytes(f.original_size as u64), format_bytes(f.uploaded_size as u64))}</span>
                                                                        <span class="text-success">{format!("saved {}", file_savings_label(&f))}</span>
                                                                    }.into_any()
                                                                }}
                                                                {let reused = file_reused_label(f.deduplicated_chunks, f.total_chunks);
                                                                (reused != NO_VALUE).then(|| view! { <span>{format!("{reused} reused")}</span> })}
                                                            </div>
                                                        </div>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    }
                                }
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

/// A header of the report's file table that sorts by its column (POLISH-1):
/// a real `<button>` (Enter and Space work), `aria-sort` on the `<th>`, and a
/// visible arrow on the sorted column. A click on the sorted column flips the
/// direction; on another column it starts that column's natural direction.
#[component]
fn SortableHeader(
    /// Column title.
    label: &'static str,
    /// Column it sorts by.
    key: FileSortKey,
    /// The order the table is in now.
    order: FileOrder,
    /// Where a click writes the new order.
    file_order: RwSignal<Option<FileOrder>>,
    /// "left", "right" (number columns) or "center", as the column's cells.
    align: &'static str,
) -> impl IntoView {
    let (th_class, justify) = match align {
        "right" => ("text-right p-0", "justify-end"),
        "center" => ("text-center p-0", "justify-center"),
        _ => ("text-left p-0", "justify-start"),
    };
    let button_class = format!(
        "w-full p-3 flex items-center {justify} gap-1 hover:text-text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary rounded"
    );
    let arrow = order.arrow(key);
    view! {
        <th class=th_class aria-sort=order.aria_sort(key) data-testid="report-file-sort-header">
            <button
                type="button"
                class=button_class
                title=format!("Sort by {}", label.to_lowercase())
                on:click=move |_| file_order.set(Some(order.toggled(key)))
            >
                <span>{label}</span>
                <span aria-hidden="true" class="text-xs w-3">{arrow}</span>
            </button>
        </th>
    }
}

// ── Backup Config Card (Job Card) ──────────────────────────────────

fn storage_type_icon(storage_type: &RemoteStorageType) -> &'static str {
    match storage_type {
        RemoteStorageType::Aws => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/><path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/></svg>"#
        }
        RemoteStorageType::GoogleDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L2 19.5h7.5L12 14l2.5 5.5H22L12 2z"/><path d="M2 19.5h20"/><path d="M7.5 12L12 2l4.5 10"/></svg>"#
        }
        RemoteStorageType::OneDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 18.5h9.5a4.5 4.5 0 10-1.08-8.87A6 6 0 004 11.5a3.5 3.5 0 003 7z"/><path d="M8.5 13.5h7"/><path d="M12 10v7"/></svg>"#
        }
        RemoteStorageType::Dropbox => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 8l-9-5-9 5v8l9 5 9-5z"/><path d="M3 8l9 5 9-5"/><path d="M12 13v8"/></svg>"#
        }
        RemoteStorageType::LocalFilesystem => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12H2"/><path d="M5.45 5.11L2 12v6a2 2 0 002 2h16a2 2 0 002-2v-6l-3.45-6.89A2 2 0 0016.76 4H7.24a2 2 0 00-1.79 1.11z"/><line x1="6" y1="16" x2="6.01" y2="16"/><line x1="10" y1="16" x2="10.01" y2="16"/></svg>"#
        }
        RemoteStorageType::Sftp => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="2"/><path d="M7 20h10"/><path d="M12 18v2"/><path d="M7 8h.01"/><path d="M10 8h.01"/><path d="M13 8h4"/><path d="M7 12h10"/></svg>"#
        }
    }
}

/// What the action area of a folder card in the Backup view shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackupCardAction {
    /// "Run Now" (this computer, folder on, computer not replaced).
    RunNow,
    /// The folder's computer was replaced: restore only (DEV-1).
    Replaced,
    /// The folder is paused.
    Disabled,
    /// Another computer's folder.
    NotThisDevice,
}

/// Picks the folder card's action. A replaced computer never offers "Run Now",
/// even if a folder still shows as on (the server would refuse the backup), and
/// says why instead of just "Config disabled".
fn backup_card_action(
    is_current_device: bool,
    is_active: bool,
    restore_only: bool,
    device_replaced: bool,
) -> BackupCardAction {
    if device_replaced || (is_current_device && restore_only) {
        BackupCardAction::Replaced
    } else if !is_active {
        BackupCardAction::Disabled
    } else if is_current_device {
        BackupCardAction::RunNow
    } else {
        BackupCardAction::NotThisDevice
    }
}

/// Short reason shown on a replaced computer's folder card (the full sentence
/// is in the restore-only banner).
const REPLACED_FOLDER_REASON: &str = "Computer replaced \u{2014} restore only";

/// Asks the app how many files of a folder are protected on this device (the
/// local index, no server call). `None` when the lookup fails; the failure is
/// logged and the caller shows nothing rather than a wrong count.
async fn fetch_protected_count(config_id: Uuid) -> Option<u64> {
    match tauri_invoke::<_, u64>("count_protected_files", "backup_config_id", config_id).await {
        Ok(count) => Some(count),
        Err(e) => {
            leptos::logging::warn!(
                "Couldn't count the protected files of folder {config_id}: {}",
                e.user_message()
            );
            None
        }
    }
}

#[component]
fn BackupConfigCard(
    config: DecryptedBackupConfigWithRemoteStorage,
    is_current_device: bool,
    /// The folder's computer, when the device list loaded.
    device: Option<DeviceSummary>,
    /// This session's computer was replaced (DEV-1).
    restore_only: bool,
) -> impl IntoView {
    let (backup_progress, set_backup_progress) = use_context::<BackupProgressSignal>().unwrap();
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let (error, set_error) = signal(Option::<String>::None);
    let (btn_loading, set_btn_loading) = signal(false);

    let config_id = config.config_id;
    let display_name = config.display_name.clone();
    let source_dir = config.source_directory.clone();
    let storage_type = format!("{}", config.storage_type);
    let icon = storage_type_icon(&config.storage_type);
    let is_active = config.is_active;
    // The computer's name (shared rule with Settings › Backups and reports).
    let device_label = device_label(device.as_ref());
    let replaced_on = replaced_on_text(
        device
            .as_ref()
            .and_then(|d| d.retired_at.as_ref())
            .map(format_local_date)
            .as_deref(),
    );
    let action = backup_card_action(
        is_current_device,
        is_active,
        restore_only,
        replaced_on.is_some(),
    );

    let on_start = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_btn_loading.set(true);
        set_error.set(None);
        spawn_local(async move {
            if let Err(e) = start_backup(config_id, set_backup_progress).await {
                let _ = set_error.try_set(Some(format!(
                    "Couldn't start the backup. {}",
                    e.user_message()
                )));
            }
            let _ = set_btn_loading.try_set(false);
        });
    };

    // HIST-1: "N files protected" from this device's local index. Only this
    // device's folders are in its index. Asked on mount and again each time a
    // backup stops, so the number follows the runs.
    let protected_count = RwSignal::new(Option::<u64>::None);
    let was_running = StoredValue::new(None::<bool>);
    Effect::new(move || {
        let running = backup_progress.get().is_running;
        let previous = was_running.get_value();
        was_running.set_value(Some(running));
        let first = previous.is_none();
        let just_stopped = previous == Some(true) && !running;
        if is_current_device && (first || just_stopped) {
            spawn_local(async move {
                let count = fetch_protected_count(config_id).await;
                let _ = protected_count.try_set(count);
            });
        }
    });

    // Opacity for disabled configs
    let card_opacity = if is_active { "" } else { "opacity-60" };
    // This folder's backup is the one running (shows "Running" + its report link).
    let this_config_running = Signal::derive(move || {
        let bp = backup_progress.get();
        bp.is_running && bp.active_config_id == Some(config_id)
    });
    // Opens the Backup reports tab on this folder's running report.
    let open_running_report = move |_| {
        OPEN_RUNNING_REPORT.with(|flag| flag.set(true));
        set_phase.set(AppPhase::Main(CARD_REPORTS_VIEW));
    };

    view! {
        <div class={format!("glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-4 md:p-5 hover-lift {}", card_opacity)}>
            // Header row: icon, name, status badge
            <div class="flex items-start gap-3">
                // Storage type icon
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center flex-shrink-0 mt-0.5"
                    inner_html=icon
                ></div>

                // Config info
                <div class="flex-1 min-w-0">
                    <div class="flex items-center gap-2 mb-1">
                        <h3 class="text-sm md:text-base font-semibold truncate">{display_name}</h3>
                        // Active/Disabled badge. While this folder backs up, the
                        // "Running" pill below says it all, so "Active" is hidden.
                        {if is_active {
                            view! {
                                {move || (!this_config_running.get()).then(|| view! {
                                    <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-success-tint text-success flex-shrink-0">
                                        <span class="w-1.5 h-1.5 rounded-full bg-success"></span>
                                        "Active"
                                    </span>
                                })}
                            }.into_any()
                        } else {
                            view! {
                                <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-error-tint text-error flex-shrink-0">
                                    <span class="w-1.5 h-1.5 rounded-full bg-error"></span>
                                    "Disabled"
                                </span>
                            }.into_any()
                        }}
                    </div>

                    // Source directory
                    <div class="text-xs text-text-secondary mb-2">
                        <span class="text-text-secondary/70">"Source: "</span>
                        <span class="md:hidden">{short_path(&source_dir)}</span>
                        <span class="hidden md:inline">{source_dir.clone()}</span>
                    </div>

                    // Metadata row
                    <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-text-secondary">
                        <span>{format!("Storage: {}", storage_type)}</span>
                        <span class="text-border">"·"</span>
                        <span>{format!("Device: {device_label}")}</span>
                        {replaced_on.map(|text| view! {
                            <span class="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-medium bg-warning-tint text-warning" data-testid="backup-card-replaced">
                                {text}
                            </span>
                        })}
                        <span class="text-border">"·"</span>
                        <span>"Encryption: AES-256-GCM"</span>
                    </div>
                    {move || protected_files_label(protected_count.get()).map(|text| view! {
                        <div class="mt-1 text-xs text-text-secondary" data-testid="backup-card-protected">
                            {text}
                        </div>
                    })}
                </div>
            </div>

            // Actions row
            <div class="mt-4 pt-3 border-t border-elevation-1-border flex items-center justify-between">
                // Left: Start backup button (current device + active only)
                {if action == BackupCardAction::RunNow {
                    view! {
                        <div>
                            {move || error.get().map(|e| view! {
                                <ErrorAlert message=e class="mb-2" />
                            })}
                            <form on:submit=on_start class="inline">
                                {move || {
                                    let bp = backup_progress.get();
                                    let any_running = bp.is_running;
                                    // Why Run Now is greyed out, shown as tooltip and caption.
                                    let blocked = run_now_blocked_reason(&bp, config_id);
                                    if this_config_running.get() {
                                        view! {
                                            <span data-testid="backup-card-running" class="inline-flex items-center gap-1.5 px-2.5 py-1 rounded-full text-xs font-medium bg-warning-tint text-warning border border-warning-border">
                                                <span class="w-1.5 h-1.5 rounded-full bg-warning animate-pulse"></span>
                                                "Running"
                                            </span>
                                        }.into_any()
                                    } else {
                                        view! {
                                            <div class="flex flex-col items-start gap-1">
                                                <button
                                                    type="submit"
                                                    data-testid="backup-run-now"
                                                    title=blocked.unwrap_or_default()
                                                    class="btn-gradient text-white px-5 py-2 rounded-xl font-medium text-xs md:text-sm shadow-lg shadow-primary-tint hover:shadow-xl hover:shadow-primary-glow active:translate-y-0 transition-all disabled:opacity-50 disabled:cursor-not-allowed disabled:transform-none"
                                                    disabled=move || btn_loading.try_get().unwrap_or(false) || any_running
                                                >
                                                    {move || {
                                                        if btn_loading.try_get().unwrap_or(false) {
                                                            "Starting..."
                                                        } else {
                                                            "Run Now"
                                                        }
                                                    }}
                                                </button>
                                                {blocked.map(|reason| view! {
                                                    <span class="text-xs text-text-secondary" data-testid="backup-run-now-blocked">{reason}</span>
                                                })}
                                            </div>
                                        }.into_any()
                                    }
                                }}
                            </form>
                        </div>
                    }.into_any()
                } else if action == BackupCardAction::Replaced {
                    view! {
                        <span class="text-xs text-text-secondary italic" title=RETIRED_DEVICE_MESSAGE>{REPLACED_FOLDER_REASON}</span>
                    }.into_any()
                } else if action == BackupCardAction::Disabled {
                    view! {
                        <span class="text-xs text-text-secondary italic">"Config disabled"</span>
                    }.into_any()
                } else {
                    view! {
                        <span class="text-xs text-text-secondary italic">"Not this device"</span>
                    }.into_any()
                }}

                // Right: one link. While this folder backs up it opens the
                // running report; otherwise the Backup reports tab.
                {move || if this_config_running.get() {
                    view! {
                        <button
                            data-testid="backup-card-view-report"
                            class="text-xs text-text-secondary hover:text-primary-light transition-colors"
                            on:click=open_running_report
                        >
                            "View report →"
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button
                            class="text-xs text-text-secondary hover:text-primary-light transition-colors"
                            on:click=move |_| set_phase.set(AppPhase::Main(CARD_REPORTS_VIEW))
                        >
                            "See Backup reports →"
                        </button>
                    }.into_any()
                }}
            </div>
        </div>
    }
}

// ── Restore Jobs List ──────────────────────────────────────────────

#[component]
fn RestoreJobsList(
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    devices: RwSignal<Vec<DeviceSummary>>,
    on_select: Callback<Uuid>,
) -> impl IntoView {
    let (jobs, set_jobs) = signal(Vec::<RestoreJobSummary>::new());
    let (total_count, set_total_count) = signal(0i64);
    let (page, set_page) = signal(1i64);
    let (loading, set_loading) = signal(true);
    // Why the list failed to load, shown with Retry instead of "No jobs found".
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let search_query: RwSignal<String> = RwSignal::new(String::new());
    let status_filter: RwSignal<ReportStatusFilter> = RwSignal::new(ReportStatusFilter::All);
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let page_size = 10i64;

    let fetch_jobs = move || {
        set_loading.set(true);
        load_error.set(None);
        let current_page = page.get_untracked();
        spawn_local(async move {
            let req = ListRestoreJobsRequest {
                page: current_page,
                page_size,
            };
            match tauri_invoke::<_, ListRestoreJobsResponse>("list_restore_jobs", "request", req)
                .await
            {
                Ok(resp) => {
                    set_jobs.set(resp.jobs);
                    set_total_count.set(resp.total_count);
                }
                Err(e) => {
                    leptos::logging::warn!("Failed to list restore jobs: {}", e);
                    let _ = load_error.try_set(Some(format!(
                        "Couldn't load your restore reports. {}",
                        e.user_message()
                    )));
                }
            }
            set_loading.set(false);
        });
    };

    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        let _ = page.get();
        fetch_jobs();
    });

    let total_pages = move || ((total_count.get() as f64) / (page_size as f64)).ceil() as i64;

    view! {
        <div class="min-h-[120px]">
            {move || {
                if loading.get() {
                    return view! {
                        <div class="space-y-2">
                            {(0..3).map(|_| view! {
                                <div class="glass bg-surface border border-border rounded-xl p-4 animate-pulse">
                                    <div class="flex items-center justify-between">
                                        <div class="flex items-center gap-3">
                                            <div class="h-5 w-16 bg-bg rounded-full"></div>
                                            <div class="h-4 w-28 bg-bg rounded"></div>
                                        </div>
                                        <div class="h-4 w-32 bg-bg rounded"></div>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }

                if let Some(message) = load_error.get() {
                    return view! {
                        <LoadError message=message on_retry=Callback::new(move |_| fetch_jobs()) />
                    }.into_any();
                }

                let job_list = jobs.get();
                if job_list.is_empty() {
                    return view! {
                        <div class="glass bg-surface border border-border rounded-2xl p-6 text-center">
                            <p class="text-text-secondary">"No restore jobs found."</p>
                        </div>
                    }.into_any();
                }

                let config_list = configs.get();

                let device_list = devices.get();
                let query = search_query.get();
                let active_status_filter = status_filter.get();
                let visible_jobs: Vec<_> = job_list
                    .into_iter()
                    .filter(|job| report_status_matches(&job.status, active_status_filter))
                    .filter(|job| {
                        let identity = backup_report_identity(&config_list, &device_list, job.backup_config_id);
                        let started = format_local_datetime(&job.started_at);
                        backup_report_matches_query(&query, &identity, &job.status, &started, job.id)
                    })
                    .collect();
                let has_visible_jobs = !visible_jobs.is_empty();

                view! {
                    <div class="glass bg-surface border border-border rounded-2xl overflow-hidden">
                        <div class="px-4 md:px-5 py-3 border-b border-border space-y-3">
                            <div class="relative">
                                <svg class="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-text-secondary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                    <circle cx="11" cy="11" r="8" />
                                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                                </svg>
                                <input
                                    type="search"
                                    aria-label="Search this page"
                                    class="w-full bg-input border border-border rounded-lg pl-9 pr-8 py-2 text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                    placeholder="Search this page"
                                    prop:value=move || search_query.get()
                                    on:input=move |ev| search_query.set(event_target_value(&ev))
                                />
                                {move || (!search_query.get().is_empty()).then(|| view! {
                                    <button
                                        type="button"
                                        aria-label="Clear search"
                                        class="absolute right-2 top-1/2 -translate-y-1/2 w-5 h-5 flex items-center justify-center rounded-full text-text-secondary hover:text-text-primary hover:bg-bg transition-colors"
                                        on:click=move |_| search_query.set(String::new())
                                    >
                                        <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                            <line x1="18" y1="6" x2="6" y2="18" />
                                            <line x1="6" y1="6" x2="18" y2="18" />
                                        </svg>
                                    </button>
                                })}
                            </div>
                            <div class="flex flex-wrap items-center gap-1.5" data-testid="report-status-chips">
                                {[
                                    (ReportStatusFilter::All, "All"),
                                    (ReportStatusFilter::Completed, "Completed"),
                                    (ReportStatusFilter::CompletedWithErrors, "With errors"),
                                    (ReportStatusFilter::Failed, "Failed"),
                                    (ReportStatusFilter::Running, "Running"),
                                ].into_iter().map(|(filter, label)| view! {
                                    <button
                                        class=move || if status_filter.get() == filter {
                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-primary text-white transition-colors"
                                        } else {
                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                                        }
                                        on:click=move |_| status_filter.set(filter)
                                    >
                                        {label}
                                    </button>
                                }).collect_view()}
                            </div>
                        </div>

                        <div class="hidden md:block overflow-hidden">
                            <table class="w-full table-fixed text-sm">
                                <thead>
                                    <tr class="border-b border-border text-text-secondary">
                                        <th class="text-left p-2 w-[132px]">"Status"</th>
                                        <th class="text-left p-2">"Backup"</th>
                                        <th class="text-left p-2 w-[132px]">"Started"</th>
                                        <th class="text-right p-2 w-[88px]">"Files"</th>
                                        <th class="text-right p-2 w-[92px]">"Restored"</th>
                                        <th class="hidden lg:table-cell text-right p-2 w-[78px]">"Duration"</th>
                                    </tr>
                                </thead>
                                <tbody>
                                    {visible_jobs.iter().map(|job| {
                                        let job_id = job.id;
                                        let identity = backup_report_identity(&config_list, &device_list, job.backup_config_id);
                                        let status_class = report_status_pill_class(&job.status, false);
                                        let started = format_local_datetime_compact(&job.started_at);
                                        let started_full = format_local_datetime_sec(&job.started_at);
                                        let duration = report_duration_label(job.started_at, job.completed_at);
                                        view! {
                                            <tr class="border-b border-border-alpha hover:bg-bg/30 transition-colors">
                                                <td class="p-2">
                                                    <span class={format!("inline-block px-2 py-0.5 rounded-full text-xs font-medium {}", status_class)}>
                                                        {display_job_status(job.status.as_str())}
                                                    </span>
                                                </td>
                                                <td class="p-2 min-w-0">
                                                    // UX-A11Y-02: the report opens from a real button
                                                    // (focusable, Enter/Space), not a clickable row.
                                                    <button
                                                        type="button"
                                                        data-testid="restore-report-row"
                                                        class="block w-full text-left font-medium truncate hover:text-primary-light focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary rounded"
                                                        on:click=move |_| on_select.run(job_id)
                                                    >
                                                        {identity.display_name}
                                                    </button>
                                                    <div class="text-xs text-text-secondary truncate" title={identity.source_directory.clone()}>
                                                        {format!("{} -> {}", short_path(&identity.source_directory), identity.storage_label)}
                                                    </div>
                                                </td>
                                                <td class="p-2 whitespace-nowrap" title=started_full>{started}</td>
                                                <td class="p-2 text-right whitespace-nowrap">{job.total_files}</td>
                                                <td class="p-2 text-right whitespace-nowrap">{format_bytes(job.restored_bytes as u64)}</td>
                                                <td class="hidden lg:table-cell p-2 text-right whitespace-nowrap">{duration}</td>
                                            </tr>
                                        }
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>

                        <div class="md:hidden divide-y divide-border-alpha">
                            {visible_jobs.into_iter().map(|job| {
                                let job_id = job.id;
                                let identity = backup_report_identity(&config_list, &device_list, job.backup_config_id);
                                let status_class = report_status_pill_class(&job.status, false);
                                let started = format_local_datetime_compact(&job.started_at);
                                view! {
                                    <button
                                        data-testid="restore-report-row"
                                        class="w-full text-left px-4 py-3 hover:bg-bg/30 active:bg-bg/60 transition-colors"
                                        on:click=move |_| on_select.run(job_id)
                                    >
                                        <div class="flex items-center gap-2 mb-1.5">
                                            <span class={format!("px-2 py-0.5 rounded-full text-xs font-medium {}", status_class)}>
                                                {display_job_status(job.status.as_str())}
                                            </span>
                                            <span class="text-xs text-text-secondary">{started}</span>
                                        </div>
                                        <div class="font-medium text-sm truncate">{identity.display_name}</div>
                                        <div class="text-xs text-text-secondary truncate">{format!("{} • {}", short_path(&identity.source_directory), identity.storage_label)}</div>
                                        <div class="flex items-center flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary mt-1.5">
                                            <span>{format!("{} files", job.total_files)}</span>
                                            <span>{format!("{} restored", format_bytes(job.restored_bytes as u64))}</span>
                                        </div>
                                    </button>
                                }
                            }).collect_view()}
                        </div>

                        {if !has_visible_jobs {
                            view! {
                                <div class="px-4 py-8 text-center text-sm text-text-secondary">
                                    "No restore reports match the current filters."
                                </div>
                            }.into_any()
                        } else {
                            ().into_any()
                        }}
                    </div>
                }.into_any()
            }}

            // Pagination
            {move || {
                let tp = total_pages();
                if tp <= 1 {
                    return ().into_any();
                }
                let current = page.get();
                let prev_disabled = current <= 1;
                let next_disabled = current >= tp;
                let start = (current - 1) * page_size + 1;
                let end = (current * page_size).min(total_count.get());
                let total = total_count.get();
                let label = format!("Showing {}\u{2013}{} of {}", start, end, total);
                view! {
                    <div class="flex items-center justify-center gap-4 mt-6">
                        <button
                            class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:border-primary-glow transition-all disabled:opacity-30 disabled:cursor-not-allowed"
                            disabled=prev_disabled
                            on:click=move |_| set_page.update(|p| *p -= 1)
                        >
                            "Prev"
                        </button>
                        <span class="text-sm text-text-secondary">
                            {label}
                        </span>
                        <button
                            class="px-4 py-2 rounded-xl text-sm font-medium border border-border hover:border-primary-glow transition-all disabled:opacity-30 disabled:cursor-not-allowed"
                            disabled=next_disabled
                            on:click=move |_| set_page.update(|p| *p += 1)
                        >
                            "Next"
                        </button>
                    </div>
                }.into_any()
            }}
        </div>
    }
}

// ── Restore Job Detail View ────────────────────────────────────────

#[component]
fn RestoreJobDetailView<F: Fn() + 'static>(
    job_id: Uuid,
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    devices: RwSignal<Vec<DeviceSummary>>,
    on_back: F,
) -> impl IntoView {
    let (detail, set_detail) = signal(Option::<DecryptedRestoreJobDetail>::None);
    let (loading, set_loading) = signal(true);
    // Why the detail failed to load; shown instead of "Job not found."
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);
    let show_system = RwSignal::new(false);
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        spawn_local(async move {
            let req = GetRestoreJobDetailRequest { id: job_id };
            match tauri_invoke::<_, DecryptedRestoreJobDetailResponse>(
                "get_restore_job_detail",
                "request",
                req,
            )
            .await
            {
                Ok(resp) => set_detail.set(Some(resp.job)),
                Err(e) => {
                    leptos::logging::warn!("Failed to get restore job detail: {}", e);
                    let _ = load_error.try_set(Some(format!(
                        "Couldn't load this report. {}",
                        e.user_message()
                    )));
                }
            }
            set_loading.set(false);
        });
    });

    view! {
        <div>
            <button
                class="flex items-center gap-1 text-sm text-text-secondary hover:text-text-primary mb-4 transition-colors"
                on:click=move |_| on_back()
            >
                <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                    <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M15 19l-7-7 7-7" />
                </svg>
                "Back to reports"
            </button>

            {move || {
                if loading.get() {
                    return view! {
                        <div class="text-text-secondary text-sm">"Loading job details..."</div>
                    }.into_any();
                }

                match detail.get() {
                    None => match load_error.get() {
                        Some(message) => view! { <ErrorAlert message=message /> }.into_any(),
                        None => view! {
                            <div class="text-text-secondary text-sm">"Job not found."</div>
                        }.into_any(),
                    },
                    Some(job) => {
                        let status_class = report_status_pill_class(&job.status, false);
                        // Same date format as the backup report: compact, seconds in the tooltip.
                        let started = format_local_datetime_compact(&job.started_at);
                        let started_full = format_local_datetime_sec(&job.started_at);
                        let finished = job.completed_at.as_ref().map(format_local_datetime_compact).unwrap_or_else(|| "--".to_string());
                        let finished_full = job.completed_at.as_ref().map(format_local_datetime_sec).unwrap_or_default();
                        let identity = backup_report_identity(&configs.get(), &devices.get(), job.backup_config_id);
                        let job_short_id = short_job_id(job.id);

                        view! {
                            <div>
                                <div class="mb-5">
                                    <h3 class="text-xl font-semibold text-text-primary truncate">{identity.display_name.clone()}</h3>
                                    <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-text-secondary mt-1">
                                        <span>"Restore report"</span>
                                        <span>"•"</span>
                                        <span>{display_job_status(job.status.as_str())}</span>
                                        <span>"•"</span>
                                        <span>{format!("Job {}", job_short_id)}</span>
                                    </div>
                                    <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-text-secondary mt-2">
                                        <span class="truncate max-w-full" title={identity.source_directory.clone()}>{short_path(&identity.source_directory)}</span>
                                        <span class="text-text-muted">"→"</span>
                                        <span>{identity.storage_label.clone()}</span>
                                        <span class="text-text-muted">"•"</span>
                                        <span class="truncate max-w-full">{format!("Device: {}", identity.device_label)}</span>
                                    </div>
                                </div>

                                // Summary stats
                                <div class="glass bg-surface border border-border rounded-2xl p-5 mb-4">
                                    <div class="flex items-center gap-3 mb-4">
                                        <span class={format!("px-2.5 py-1 rounded-full text-xs font-medium {}", status_class)}>
                                            {display_job_status(job.status.as_str())}
                                        </span>
                                    </div>
                                    {job.error_message.clone().map(|raw| view! {
                                        <ReportErrorNote kind=ReportKind::Restore status=job.status.clone() raw=raw />
                                    })}

                                    <div class="grid grid-cols-2 md:grid-cols-4 gap-4 text-sm">
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Started"</div>
                                            <div title=started_full>{started}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Finished"</div>
                                            <div title=finished_full>{finished}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Files (OK / Failed)"</div>
                                            <div>{format!("{} / {}", job.total_files_succeeded, job.total_files_failed)}</div>
                                        </div>

                                    </div>

                                    <div class="grid grid-cols-2 md:grid-cols-3 gap-4 text-sm mt-4">
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Original"</div>
                                            <div>{format_bytes(job.original_bytes as u64)}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Restored"</div>
                                            <div>{format_bytes(job.restored_bytes as u64)}</div>
                                        </div>
                                        <div>
                                            <div class="text-text-secondary text-xs mb-1">"Overwrite"</div>
                                            <div class="capitalize">{job.overwrite_behavior.clone()}</div>
                                        </div>
                                    </div>
                                </div>

                                // File list (card layout, no horizontal scroll)
                                {
                                    let job_destination_type = job.destination_type.clone();
                                    let job_destination_storage_id = job.destination_storage_id;
                                    let job_destination_prefix = job.destination_prefix.clone();
                                    let source_directory = identity.source_directory.clone();
                                    let hidden_count = job.files.iter().filter(|f| is_system_file(&f.file_path)).count();
                                    let files: Vec<_> = if show_system.get() {
                                        job.files
                                    } else {
                                        job.files.into_iter().filter(|f| !is_system_file(&f.file_path)).collect()
                                    };
                                    view! {
                                        <div class="glass bg-surface border border-border rounded-2xl overflow-hidden">
                                            <div class="p-4 border-b border-border flex items-center justify-between gap-3">
                                                <h3 class="font-semibold text-sm">{format!("Files ({})", files.len())}</h3>
                                                <div class="flex items-center gap-2">
                                                    {if hidden_count > 0 && !show_system.get() {
                                                        view! {
                                                            <span class="text-xs text-text-secondary" data-testid="system-files-hidden">{system_files_hidden_text(hidden_count)}</span>
                                                        }.into_any()
                                                    } else { ().into_any() }}
                                                    <button
                                                        class=move || if show_system.get() {
                                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-warning-tint text-warning border border-warning-border transition-colors"
                                                        } else {
                                                            "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                                                        }
                                                        on:click=move |_| show_system.update(|v| *v = !*v)
                                                        title="Show or hide system files (.DS_Store, node_modules, build artifacts…)"
                                                    >
                                                        {move || system_files_toggle_label(show_system.get())}
                                                    </button>
                                                </div>
                                            </div>
                                            <div>
                                                {files.into_iter().map(|f| {
                                                    let file_status_class = match f.status.as_str() {
                                                        "completed" => "text-success",
                                                        "failed" => "text-error",
                                                        _ => "text-warning",
                                                    };
                                                    let file_path_full = f.file_path.clone();
                                                    let file_path_short = short_path(&f.file_path);
                                                    let destination_path_open = f.destination_path.clone().unwrap_or_else(|| {
                                                        fallback_restore_destination_path(
                                                            &job_destination_type,
                                                            job_destination_prefix.as_deref(),
                                                            &source_directory,
                                                            &f.file_path,
                                                        )
                                                    });
                                                    let destination_type_open = job_destination_type.clone();
                                                    let destination_storage_id_open = job_destination_storage_id;
                                                    let is_completed = f.status == "completed";
                                            view! {
                                                <div class="px-4 py-3 border-b border-border-alpha hover:bg-bg/30">
                                                    // File path: short on mobile, full on desktop
                                                    <div class="text-sm truncate mb-1.5" title={file_path_full.clone()}>
                                                        <span class="md:hidden">{file_path_short}</span>
                                                        <span class="hidden md:inline">{file_path_full.clone()}</span>
                                                    </div>
                                                    // Status + stats + open on one row
                                                    <div class="flex items-center flex-wrap gap-x-3 gap-y-1 text-xs text-text-secondary">
                                                        <span class={format!("capitalize font-medium {}", file_status_class)}>
                                                            {display_file_status(f.status.as_str())}
                                                        </span>
                                                        <span>{format_bytes(f.original_size as u64)}</span>
                                                        <span>{format!("{}/{} chunks", f.chunks_completed, f.total_chunks)}</span>
                                                        {if is_completed {
                                                            let args = OpenRestoredFileArgs {
                                                                destination_type: destination_type_open.clone(),
                                                                destination_storage_id: destination_storage_id_open,
                                                                destination_path: destination_path_open.clone(),
                                                            };
                                                            Some(view! {
                                                                <button
                                                                    class="ml-auto flex items-center gap-1 text-accent hover:text-accent-light transition-colors text-xs font-medium"
                                                                    on:click={
                                                                        let args = args.clone();
                                                                        move |_| {
                                                                            let args = args.clone();
                                                                            spawn_local(async move {
                                                                                if let Err(e) = tauri_invoke_with_args::<_, ()>("open_restored_file", &args).await {
                                                                                    show_error_toast(format!("Couldn't open the restored file. {}", e.user_message()));
                                                                                }
                                                                            });
                                                                        }
                                                                    }
                                                                >
                                                                    "Open"
                                                                    <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                                                        <path stroke-linecap="round" stroke-linejoin="round" d="M10 6H6a2 2 0 00-2 2v10a2 2 0 002 2h10a2 2 0 002-2v-4M14 4h6m0 0v6m0-6L10 14" />
                                                                    </svg>
                                                                </button>
                                                            })
                                                        } else {
                                                            None
                                                        }}
                                                    </div>
                                                </div>
                                            }
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    }
                                }
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

/// Which report a [`ReportErrorNote`] or a report tab ([`BackupTab::report_kind`]) belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportKind {
    Backup,
    Restore,
}

/// Plain sentence for a job that stored an error message, chosen by status, so
/// the report never leads with the raw engine text (UX-COPY-01, run 4 note).
pub(crate) fn report_error_summary(kind: ReportKind, status: &str) -> &'static str {
    match (kind, status) {
        (ReportKind::Backup, "completed_with_errors") => {
            "Some files couldn't be backed up. The rest were saved."
        }
        (ReportKind::Restore, "completed_with_errors") => {
            "Some files couldn't be restored. The rest were restored."
        }
        (ReportKind::Backup, "interrupted") => "The backup stopped before it finished.",
        (ReportKind::Restore, "interrupted") => {
            "The restore stopped before it finished. You can resume it."
        }
        (ReportKind::Backup, "failed") => "The backup stopped because of an error.",
        (ReportKind::Restore, "failed") => "The restore stopped because of an error.",
        (ReportKind::Backup, _) => "Something went wrong during this backup.",
        (ReportKind::Restore, _) => "Something went wrong during this restore.",
    }
}

/// Error note in a job report: a plain summary, with the stored engine message
/// kept under a collapsed "Technical details" for support.
#[component]
fn ReportErrorNote(kind: ReportKind, status: String, raw: String) -> impl IntoView {
    view! {
        <div class="mb-4 text-sm" role="note" data-testid="report-error-note">
            <p class="text-error">{report_error_summary(kind, &status)}</p>
            <details class="mt-1 text-xs text-text-secondary">
                <summary class="cursor-pointer select-none">"Technical details"</summary>
                <p class="mt-1 break-words font-mono">{raw}</p>
            </details>
        </div>
    }
}

fn format_bytes(bytes: u64) -> String {
    shared_ui::utils::format_bytes(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// UI-TABS-1: one tab row with three segments, in this order and with
    /// these exact labels (e2e specs click them by label).
    #[test]
    fn backup_tab_row_has_three_tabs_in_order() {
        let labels: Vec<&str> = BackupTab::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(labels, vec!["Backups", "Backup reports", "Restore reports"]);
    }

    /// Each main view opens the right tab: plain Backup (sidebar) opens the
    /// default "Backups" tab; the report deep links open their report tab.
    #[test]
    fn main_view_maps_to_backup_tab() {
        assert_eq!(BackupTab::for_view(MainView::Backup), BackupTab::Backups);
        assert_eq!(
            BackupTab::for_view(MainView::BackupReports),
            BackupTab::BackupReports
        );
        assert_eq!(
            BackupTab::for_view(MainView::RestoreReports),
            BackupTab::RestoreReports
        );
        // Views that never render the Backup page still fall back to the default.
        assert_eq!(BackupTab::for_view(MainView::Dashboard), BackupTab::Backups);
    }

    /// The tab decides which list shows: none on Backups (no chip row there),
    /// the backup list and the restore list on the two report tabs.
    #[test]
    fn backup_tab_maps_to_report_list() {
        assert_eq!(BackupTab::Backups.report_kind(), None);
        assert_eq!(
            BackupTab::BackupReports.report_kind(),
            Some(ReportKind::Backup)
        );
        assert_eq!(
            BackupTab::RestoreReports.report_kind(),
            Some(ReportKind::Restore)
        );
    }

    /// Tab ids are unique, so `aria-labelledby` on the panel names one tab.
    #[test]
    fn backup_tab_dom_ids_are_unique() {
        let ids: HashSet<&str> = BackupTab::ALL.iter().map(|t| t.dom_id()).collect();
        assert_eq!(ids.len(), BackupTab::ALL.len());
    }

    /// A folder card's report links open the Backup reports tab.
    #[test]
    fn folder_card_report_link_lands_on_backup_reports_tab() {
        assert_eq!(
            BackupTab::for_view(CARD_REPORTS_VIEW),
            BackupTab::BackupReports
        );
    }

    /// DEV-1: a replaced computer's folders never offer "Run Now" and say why;
    /// everything else keeps its old behaviour.
    #[test]
    fn backup_card_action_for_each_case() {
        use BackupCardAction::*;
        // (is_current_device, is_active, restore_only, device_replaced)
        assert_eq!(backup_card_action(true, true, false, false), RunNow);
        assert_eq!(backup_card_action(true, true, true, false), Replaced);
        assert_eq!(backup_card_action(true, false, false, true), Replaced);
        assert_eq!(backup_card_action(false, false, false, true), Replaced);
        assert_eq!(backup_card_action(true, false, false, false), Disabled);
        assert_eq!(backup_card_action(false, true, false, false), NotThisDevice);
        assert_eq!(backup_card_action(false, false, false, false), Disabled);
    }

    /// Run 4 note / UX-COPY-01: a report with a stored engine error leads with a
    /// plain sentence that matches the status; the raw text is only in the
    /// collapsed details. Restore wording mentions Resume only when it applies.
    #[test]
    fn report_error_summary_is_plain_and_matches_status() {
        assert_eq!(
            report_error_summary(ReportKind::Backup, "completed_with_errors"),
            "Some files couldn't be backed up. The rest were saved."
        );
        assert_eq!(
            report_error_summary(ReportKind::Backup, "failed"),
            "The backup stopped because of an error."
        );
        assert!(report_error_summary(ReportKind::Restore, "interrupted").contains("resume"));
        assert!(!report_error_summary(ReportKind::Restore, "failed").contains("resume"));
        // Unknown statuses still get a plain sentence, never an empty string.
        assert!(!report_error_summary(ReportKind::Restore, "weird").is_empty());
    }

    /// REP-1: a cancel is stored as `failed` + "Cancelled by user". Only that
    /// exact pair is a cancel; a real failure (or a failure with no message)
    /// stays a failure.
    #[test]
    fn cancel_is_detected_only_from_failed_with_the_cancel_message() {
        assert!(is_cancelled_backup(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE)
        ));
        assert!(!is_cancelled_backup("failed", Some("S3 PutObject failed")));
        assert!(!is_cancelled_backup("failed", None));
        // Another status with the same text is not a cancel either.
        assert!(!is_cancelled_backup(
            "completed_with_errors",
            Some(BACKUP_CANCELLED_MESSAGE)
        ));
    }

    /// A cancel shows "Cancelled" in a neutral pill; a failure keeps the red
    /// "Failed" pill. Other statuses keep their usual label and colour.
    #[test]
    fn failed_count_is_red_only_for_real_failures() {
        // A real failure is red so it stands out.
        assert_eq!(failed_count_class(2, false), "text-error");
        // The file that was uploading when the user cancelled counts as failed,
        // but a stopped backup is not an error: keep it neutral.
        assert_eq!(failed_count_class(1, true), "");
        // Nothing failed: neutral either way.
        assert_eq!(failed_count_class(0, false), "");
        assert_eq!(failed_count_class(0, true), "");
    }

    #[test]
    fn cancelled_pill_is_neutral_and_failed_stays_red() {
        assert_eq!(backup_status_label("failed", true), "Cancelled");
        assert_eq!(backup_status_label("failed", false), "Failed");
        assert_eq!(
            backup_status_label("completed", false),
            display_job_status("completed")
        );

        let cancelled = report_status_pill_class("failed", true);
        assert!(
            !cancelled.contains("error"),
            "a cancel is never red: {cancelled}"
        );
        assert!(report_status_pill_class("failed", false).contains("text-error"));
        assert!(report_status_pill_class("interrupted", false).contains("text-error"));
        assert!(report_status_pill_class("completed", false).contains("text-success"));
        assert!(report_status_pill_class("completed_with_errors", false).contains("text-warning"));
    }

    /// The cancelled sentence says what happened and what comes next, with no
    /// error wording.
    #[test]
    fn cancelled_summary_is_plain() {
        assert_eq!(
            BACKUP_CANCELLED_SUMMARY,
            "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped."
        );
        assert!(!BACKUP_CANCELLED_SUMMARY.to_lowercase().contains("error"));
    }

    /// No request storm: only failed rows are looked up, each once. Rows
    /// already answered or with a request on its way are skipped.
    #[test]
    fn cancel_lookup_asks_only_about_unknown_failed_rows() {
        let config = Uuid::now_v7();
        let mut failed_a = job_row(config, "failed");
        failed_a.id = Uuid::now_v7();
        let mut failed_b = job_row(config, "failed");
        failed_b.id = Uuid::now_v7();
        let mut failed_c = job_row(config, "failed");
        failed_c.id = Uuid::now_v7();
        let mut done = job_row(config, "completed");
        done.id = Uuid::now_v7();
        let jobs = vec![failed_a.clone(), done, failed_b.clone(), failed_c.clone()];

        let mut known = HashMap::new();
        known.insert(failed_a.id, true);
        let mut in_flight = HashSet::new();
        in_flight.insert(failed_b.id);

        assert_eq!(
            jobs_needing_cancel_lookup(&jobs, &known, &in_flight),
            vec![failed_c.id]
        );
        // Once everything is known there is nothing more to ask.
        known.insert(failed_b.id, false);
        known.insert(failed_c.id, false);
        assert!(jobs_needing_cancel_lookup(&jobs, &known, &HashSet::new()).is_empty());
    }

    /// The session cache keeps answers for lists opened later.
    #[test]
    fn remembered_cancel_answers_are_in_the_snapshot() {
        let id = Uuid::now_v7();
        assert!(!cancelled_lookup_snapshot().contains_key(&id));
        remember_cancelled(id, true);
        assert_eq!(cancelled_lookup_snapshot().get(&id), Some(&true));
    }

    /// A folder card's "View report" opens the running row of its config, or
    /// any running row for a run that did not name its config.
    #[test]
    fn running_report_to_open_matches_the_running_config() {
        let mine = Uuid::now_v7();
        let other = Uuid::now_v7();
        let mut old = job_row(mine, "completed");
        old.id = Uuid::now_v7();
        let mut other_running = job_row(other, "running");
        other_running.id = Uuid::now_v7();
        let mut mine_running = job_row(mine, "in_progress");
        mine_running.id = Uuid::now_v7();
        let jobs = vec![old, other_running.clone(), mine_running.clone()];

        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(mine),
            ..BackupProgress::default()
        };
        assert_eq!(running_job_to_open(&jobs, &bp), Some(mine_running.id));

        let scheduled = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        assert_eq!(
            running_job_to_open(&jobs, &scheduled),
            Some(other_running.id)
        );

        let finished = vec![job_row(mine, "completed")];
        assert_eq!(running_job_to_open(&finished, &bp), None);
    }

    /// The report detail reads the live counters while this app runs the job.
    /// When the run ends while the report is open, the job row still says
    /// "running" with 0 files and 0 B until the refetch lands: the KPI cells
    /// must keep the live (final) numbers then, not fall back to those zeros.
    /// The progress-views spec once sampled "Running, 0 of 0, 0 B" right
    /// there, between 283/284 and the final 284/284.
    #[test]
    fn report_keeps_live_numbers_until_the_row_stops_running() {
        let config = Uuid::now_v7();
        let other = Uuid::now_v7();
        let running_here = BackupProgress {
            is_running: true,
            active_config_id: Some(config),
            ..BackupProgress::default()
        };
        // While the run goes on: live, whether or not it already ended here.
        assert!(report_uses_live_numbers(
            "running",
            config,
            &running_here,
            false
        ));
        assert!(report_uses_live_numbers(
            "in_progress",
            config,
            &running_here,
            false
        ));
        // Another folder's run never drives this report.
        assert!(!report_uses_live_numbers(
            "running",
            other,
            &running_here,
            false
        ));

        // `Completed` cleared `is_running` and the active config.
        let ended = BackupProgress::default();
        // Without having seen the end here (e.g. a stale row left by a killed
        // session): the row's own numbers, as before.
        assert!(!report_uses_live_numbers("running", config, &ended, false));
        // Seen ending here, row not refetched yet: still the live numbers.
        assert!(report_uses_live_numbers("running", config, &ended, true));
        // Row refetched as finished: its own (final) numbers again.
        assert!(!report_uses_live_numbers("completed", config, &ended, true));
        assert!(!report_uses_live_numbers("cancelled", config, &ended, true));
    }

    /// A completed file whose parts were all already in the backup is
    /// "Already stored"; a partly reused, failed or empty file is not.
    #[test]
    fn fully_reused_completed_file_is_already_stored() {
        let mut file = report_file("completed", 1_000, 0);
        file.total_chunks = 1;
        file.deduplicated_chunks = 1;
        assert!(file_already_stored(&file));

        file.total_chunks = 3;
        assert!(
            !file_already_stored(&file),
            "1 of 3 parts reused still uploaded 2"
        );

        let mut failed = report_file("failed", 1_000, 0);
        failed.total_chunks = 1;
        failed.deduplicated_chunks = 1;
        assert!(!file_already_stored(&failed));

        let empty = report_file("completed", 0, 0);
        assert!(!file_already_stored(&empty), "0 of 0 parts is not a reuse");
        assert!(!ALREADY_STORED_TITLE.to_lowercase().contains("dedup"));
    }

    /// The "Reused" cell: "x of y parts", or "-" when nothing was reused or
    /// the parts are unknown, never a bare "0/0" or "dedup" wording.
    #[test]
    fn reused_label_reads_as_parts() {
        assert_eq!(file_reused_label(1, 1), "1 of 1 parts");
        assert_eq!(file_reused_label(2, 5), "2 of 5 parts");
        assert_eq!(file_reused_label(0, 5), "-");
        assert_eq!(file_reused_label(0, 0), "-");
        // Bad data never claims more parts than the file has.
        assert_eq!(file_reused_label(7, 5), "5 of 5 parts");
    }

    /// System files texts say what is hidden and what the button does.
    #[test]
    fn system_files_texts_are_plain() {
        assert_eq!(system_files_hidden_text(1), "1 system file hidden");
        assert_eq!(system_files_hidden_text(3), "3 system files hidden");
        assert_eq!(system_files_toggle_label(false), "Show system files");
        assert_eq!(system_files_toggle_label(true), "Hide system files");
    }

    /// "Run Now" says why it is greyed out only when another backup runs.
    #[test]
    fn run_now_is_explained_only_when_another_backup_runs() {
        let mine = Uuid::now_v7();
        let idle = BackupProgress::default();
        assert_eq!(run_now_blocked_reason(&idle, mine), None);

        let running_mine = BackupProgress {
            is_running: true,
            active_config_id: Some(mine),
            ..BackupProgress::default()
        };
        assert_eq!(run_now_blocked_reason(&running_mine, mine), None);

        let running_other = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        assert_eq!(
            run_now_blocked_reason(&running_other, mine),
            Some("Another backup is running")
        );

        let scheduled = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        assert_eq!(
            run_now_blocked_reason(&scheduled, mine),
            Some("A backup is running")
        );
    }
    use api_types::{
        backup_config::CleanupType,
        common::{Base64EncryptedData, EncryptionAlgorithm},
        remote_storage::RemoteStorageType,
    };
    use chrono::TimeZone;

    /// Builds the smallest decrypted config needed to test report identity matching.
    fn test_config(config_id: Uuid) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::nil(),
            source_directory: "/Users/rohit/PDF".to_string(),
            config_id,
            display_name: "PDF Files".to_string(),
            storage_type: RemoteStorageType::GoogleDrive,
            config: Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: Some(Uuid::nil()),
            physical_device_id: Some("ACF273F5-9C5A-5AFA-0000-000000000000".to_string()),
            is_active: true,
            cleanup_type: CleanupType::NoCleanup,
            exclusion_config: Default::default(),
        }
    }

    #[test]
    fn short_job_id_uses_first_eight_uuid_chars_for_dense_report_tables() {
        let id = Uuid::parse_str("12345678-90ab-cdef-1234-567890abcdef").unwrap();

        assert_eq!(short_job_id(id), "12345678");
    }

    /// REP-1: the Saved cell is a value, never link text. Only a finished
    /// backup shows a percentage (just the number, the column says "Saved");
    /// a stopped, failed or partly failed backup shows "-" (its totals include
    /// files that were not kept, so a percentage would mislead).
    #[test]
    fn backup_savings_label_does_not_make_failed_zero_uploads_look_successful() {
        assert_eq!(backup_savings_label("completed_with_errors", 1_000, 0), "-");
        assert_eq!(backup_savings_label("completed", 1_000, 750), "25.0%");
        assert_eq!(
            backup_savings_label("completed_with_errors", 1_000, 200),
            "-"
        );
        assert_eq!(backup_savings_label("failed", 1_000, 200), "-");
        assert_eq!(backup_savings_label("interrupted", 1_000, 0), "-");
        // Nothing saved is "0%", not "0.0%".
        assert_eq!(backup_savings_label("completed", 1_000, 1_000), "0%");
        // Uploading more than the original (encryption overhead) is still "0%".
        assert_eq!(backup_savings_label("completed", 1_000, 1_100), "0%");
        assert_eq!(backup_savings_label("completed", 1_000, 886), "11.4%");
        // An empty backup has no percentage to show.
        assert_eq!(backup_savings_label("completed", 0, 0), "-");
        for status in [
            "completed",
            "completed_with_errors",
            "failed",
            "interrupted",
        ] {
            assert_ne!(backup_savings_label(status, 1_000, 200), "See report");
        }
    }

    /// A Reports list row of config `config` in `status`, with server totals.
    fn job_row(config: Uuid, status: &str) -> BackupJobSummary {
        BackupJobSummary {
            id: Uuid::nil(),
            backup_config_id: config,
            status: status.to_string(),
            total_files: 326,
            original_bytes: 1_000,
            uploaded_bytes: 250,
            deduplicated_bytes: 0,
            started_at: chrono::Utc::now(),
            completed_at: None,
        }
    }

    /// PROG-1: the running row of the live backup shows "finished / total",
    /// the live stored figure and "Calculating..." (never "No source data")
    /// until the first file completes, then "In progress".
    #[test]
    fn running_row_shows_live_cells() {
        let config = Uuid::now_v7();
        let mut bp = BackupProgress {
            is_running: true,
            active_config_id: Some(config),
            total_files: 326,
            uploaded_bytes: 4096,
            ..BackupProgress::default()
        };
        let row = job_row(config, "running");
        assert_eq!(
            report_row_cells(&row, &bp),
            ("0 / 326".to_string(), 4096, "Calculating...".to_string())
        );
        bp.completed_files = 1;
        assert_eq!(
            report_row_cells(&row, &bp),
            ("1 / 326".to_string(), 4096, "In progress".to_string())
        );
    }

    /// A row the server lists as running that is not the live backup keeps
    /// the server's numbers and still never says "No source data".
    #[test]
    fn running_row_of_another_backup_uses_server_numbers() {
        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        let row = job_row(Uuid::now_v7(), "in_progress");
        assert_eq!(
            report_row_cells(&row, &bp),
            ("326".to_string(), 250, "In progress".to_string())
        );
    }

    /// Finished rows are unchanged by PROG-1: total files, server stored, and
    /// the existing savings label.
    #[test]
    fn finished_row_is_unchanged() {
        let bp = BackupProgress::default();
        let row = job_row(Uuid::now_v7(), "completed");
        assert_eq!(
            report_row_cells(&row, &bp),
            ("326".to_string(), 250, "75.0%".to_string())
        );
    }

    /// Builds one report file row with the given sizes and status.
    fn report_file(status: &str, original: i64, uploaded: i64) -> DecryptedBackupJobFileSummary {
        DecryptedBackupJobFileSummary {
            id: Uuid::nil(),
            file_path: "/tmp/report-file.bin".to_string(),
            original_size: original,
            uploaded_size: uploaded,
            deduplicated_size: 0,
            total_chunks: 0,
            deduplicated_chunks: 0,
            status: status.to_string(),
            error_message: None,
        }
    }

    /// A backup where every file failed stored nothing, so the report must not
    /// show "100% saved" (it used to count the failed files' full size as saved).
    #[test]
    fn storage_saved_is_none_when_every_file_failed() {
        let files: Vec<_> = (0..17).map(|_| report_file("failed", 800_000, 0)).collect();
        assert_eq!(completed_files_savings(&files), None);
    }

    /// With a mix, only the completed files count: the failed file's 1 000 bytes
    /// are neither "original" nor "saved".
    #[test]
    fn storage_saved_counts_completed_files_only() {
        let files = vec![
            report_file("completed", 1_000, 250),
            report_file("failed", 1_000, 100),
        ];
        let (saved, pct) = completed_files_savings(&files).expect("one file completed");
        assert_eq!(saved, 750);
        assert!((pct - 75.0).abs() < f64::EPSILON);
    }

    /// The per-file cell shows a dash for a failed file instead of its full size.
    #[test]
    fn file_savings_label_is_a_dash_for_failed_files() {
        assert_eq!(file_savings_label(&report_file("failed", 1_000, 0)), "—");
        assert_eq!(
            file_savings_label(&report_file("completed", 2_048, 1_024)),
            format_bytes(1_024)
        );
    }

    #[test]
    fn report_duration_label_handles_completed_and_active_jobs() {
        let started = chrono::Utc
            .with_ymd_and_hms(2026, 6, 12, 9, 36, 47)
            .unwrap();
        let completed = chrono::Utc
            .with_ymd_and_hms(2026, 6, 12, 9, 38, 27)
            .unwrap();

        assert_eq!(report_duration_label(started, Some(completed)), "1m 40s");
        assert_eq!(report_duration_label(started, None), "In progress");
    }

    #[test]
    fn backup_report_identity_uses_decrypted_client_config_metadata() {
        let config_id = Uuid::parse_str("aaaaaaaa-90ab-cdef-1234-567890abcdef").unwrap();
        let config = test_config(config_id);

        // The folder's computer (local_device_id = nil) is named "MacBook Pro".
        let devices = vec![DeviceSummary {
            id: Uuid::nil(),
            physical_device_id: "ACF273F5-9C5A-5AFA-0000-000000000000".to_string(),
            display_name: Some("MacBook Pro".to_string()),
            platform: "macos".to_string(),
            created_at: chrono::Utc::now(),
            retired_at: None,
            replaced_by_device_id: None,
            last_backup_at: None,
        }];

        let identity = backup_report_identity(std::slice::from_ref(&config), &devices, config_id);

        assert_eq!(identity.display_name, "PDF Files");
        assert_eq!(identity.source_directory, "/Users/rohit/PDF");
        assert_eq!(identity.storage_label, "Google Drive");
        // The device's name, not its machine id.
        assert_eq!(identity.device_label, "MacBook Pro");

        // Device list not loaded: the shared fallback, still not the machine id.
        let identity = backup_report_identity(&[config], &[], config_id);
        assert_eq!(identity.device_label, "Unknown computer");
    }

    #[test]
    fn fallback_restore_destination_rebuilds_configured_storage_key_for_old_reports() {
        let path = fallback_restore_destination_path(
            "configured_storage",
            Some("cloudless-restored/user-123"),
            "/Users/rohit/PDF",
            "/Users/rohit/PDF/invoices/june.pdf",
        );

        assert_eq!(
            path, "cloudless-restored/user-123/invoices/june.pdf",
            "old configured-storage report rows should open the restored object key"
        );
    }

    #[test]
    fn fallback_restore_destination_keeps_local_reports_on_local_path() {
        let path = fallback_restore_destination_path(
            "download_folder",
            None,
            "/Users/rohit/PDF",
            "/Users/rohit/PDF/invoices/june.pdf",
        );

        assert_eq!(
            path, "/Users/rohit/PDF/invoices/june.pdf",
            "local reports without stored destination metadata keep the legacy path"
        );
    }

    #[test]
    fn report_search_matches_human_identity_and_short_job_id() {
        let job_id = Uuid::parse_str("abcdef12-90ab-cdef-1234-567890abcdef").unwrap();
        let identity = BackupReportIdentity {
            display_name: "PDF Files".to_string(),
            source_directory: "/Users/rohit/PDF".to_string(),
            storage_label: "Google Drive".to_string(),
            device_label: "MacBook Pro".to_string(),
        };

        assert!(backup_report_matches_query(
            "pdf",
            &identity,
            "completed",
            "2026-06-12 09:36",
            job_id,
        ));
        assert!(backup_report_matches_query(
            "abcdef12",
            &identity,
            "completed",
            "2026-06-12 09:36",
            job_id,
        ));
        assert!(!backup_report_matches_query(
            "sftp",
            &identity,
            "completed",
            "2026-06-12 09:36",
            job_id,
        ));
    }
}
