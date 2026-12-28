//! Backup and restore report view model, shared by the desktop Backup page
//! and the phone report screens: status filters, labels, live-run numbers and
//! the session cache of "was this failed job a cancel?". Pure helpers (plus
//! the cancel lookup) only; each shell keeps its own markup.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use crate::components::common::tauri_invoke;
use crate::components::device_card::{device_label, folder_device_name};
use crate::state::*;
use api_types::backup::BACKUP_CANCELLED_MESSAGE;
use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{
    BackupJobSummary, DecryptedBackupJobDetailResponse, DecryptedBackupJobFileSummary,
    GetBackupJobDetailRequest, display_job_status,
};
use api_types::local_device::DeviceSummary;
use serde::Serialize;
use shared_ui::utils::format_bytes;
use uuid::Uuid;

/// Arguments of `open_restored_file`. Shared with the phone restore
/// progress screen, which opens restored files the same way.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct OpenRestoredFileArgs {
    pub destination_type: String,
    pub destination_storage_id: Option<Uuid>,
    pub destination_path: String,
}

/// Shortens a path to show at most the last 2 components (for mobile).
pub(crate) fn short_path(path: &str) -> String {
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
pub(crate) fn fallback_restore_destination_path(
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
pub(crate) enum ReportStatusFilter {
    All,
    Completed,
    CompletedWithErrors,
    Failed,
    Running,
}

#[derive(Clone)]
pub(crate) struct BackupReportIdentity {
    pub(crate) display_name: String,
    pub(crate) source_directory: String,
    pub(crate) storage_label: String,
    pub(crate) device_label: String,
}

/// Builds the human report identity from decrypted config metadata kept on the client.
/// The device is named from the account's device list, the same way as on the
/// Backups tab ([`folder_device_name`]).
pub(crate) fn backup_report_identity(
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
pub(crate) fn short_job_id(id: Uuid) -> String {
    id.to_string().chars().take(8).collect()
}

/// Returns true when a raw backend status belongs in the selected report filter.
pub(crate) fn report_status_matches(status: &str, filter: ReportStatusFilter) -> bool {
    match filter {
        ReportStatusFilter::All => true,
        ReportStatusFilter::Completed => status == "completed",
        ReportStatusFilter::CompletedWithErrors => status == "completed_with_errors",
        ReportStatusFilter::Failed => status == "failed" || status == "interrupted",
        ReportStatusFilter::Running => matches!(status, "running" | "in_progress" | "queued"),
    }
}

/// Formats a report duration from the server timestamps without implying precision beyond seconds.
pub(crate) fn report_duration_label(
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
pub(crate) fn backup_savings_label(
    status: &str,
    original_bytes: i64,
    uploaded_bytes: i64,
) -> String {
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
pub(crate) const NO_VALUE: &str = "-";

/// Plain sentence on the report of a backup the user stopped (REP-1).
pub(crate) const BACKUP_CANCELLED_SUMMARY: &str = "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped.";

/// Text colour of the "Files failed" value on a backup report. Red only when
/// files really failed: on a backup the user stopped, the file that was
/// uploading counts as failed, and painting that red would contradict the
/// neutral "Cancelled" pill and the "You stopped this backup" sentence.
pub(crate) fn failed_count_class(files_failed: i32, cancelled: bool) -> &'static str {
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
pub(crate) fn is_cancelled_backup(status: &str, error_message: Option<&str>) -> bool {
    status == "failed" && error_message == Some(BACKUP_CANCELLED_MESSAGE)
}

/// Status label of a backup report: "Cancelled" for a cancel, otherwise the
/// shared [`display_job_status`] label.
pub(crate) fn backup_status_label(status: &str, cancelled: bool) -> &'static str {
    if cancelled {
        "Cancelled"
    } else {
        display_job_status(status)
    }
}

/// Classes of a report status pill. A cancel is the user's choice, so it is
/// neutral (grey), never red like a failure.
pub(crate) fn report_status_pill_class(status: &str, cancelled: bool) -> &'static str {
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
    pub(crate) static CANCELLED_IN_FLIGHT: RefCell<HashSet<Uuid>> = RefCell::new(HashSet::new());
    /// Set by a folder card's "View report" while its backup runs: the Backup
    /// reports list then opens the running report instead of only listing it.
    pub(crate) static OPEN_RUNNING_REPORT: Cell<bool> = const { Cell::new(false) };
}

/// The cancelled answers known so far this session.
pub(crate) fn cancelled_lookup_snapshot() -> HashMap<Uuid, bool> {
    CANCELLED_LOOKUP.with(|cache| cache.borrow().clone())
}

/// Records whether job `id` was a cancel, for every list opened later.
pub(crate) fn remember_cancelled(id: Uuid, cancelled: bool) {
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
pub(crate) fn jobs_needing_cancel_lookup(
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
pub(crate) fn running_job_to_open(jobs: &[BackupJobSummary], bp: &BackupProgress) -> Option<Uuid> {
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
pub(crate) fn report_uses_live_numbers(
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
pub(crate) fn report_row_cells(
    job: &BackupJobSummary,
    bp: &BackupProgress,
) -> (String, u64, String) {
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
pub(crate) fn completed_files_savings(
    files: &[DecryptedBackupJobFileSummary],
) -> Option<(u64, f64)> {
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
pub(crate) fn file_savings_label(file: &DecryptedBackupJobFileSummary) -> String {
    if file.status != "completed" {
        return "—".to_string();
    }
    format_bytes((file.original_size - file.uploaded_size).max(0) as u64)
}

/// Debounce of the report's file-table refresh while the live counters move.
pub(crate) const REPORT_LIVE_REFRESH_MS: i32 = 1_000;

/// Tooltip of the "Already stored" cell.
pub(crate) const ALREADY_STORED_TITLE: &str =
    "An identical copy was already in your backup, so nothing new was uploaded";

/// Whether a file of the report was completed without uploading anything new:
/// every part of it was already in the backup (an identical copy). Its Stored
/// and Saved cells then say "Already stored" instead of "0 B" and its whole
/// size in green (REP-1). An empty file (no parts) is not counted as one.
pub(crate) fn file_already_stored(file: &DecryptedBackupJobFileSummary) -> bool {
    file.status == "completed"
        && file.total_chunks > 0
        && file.deduplicated_chunks >= file.total_chunks
}

/// Text of the per-file "Reused" cell: "2 of 5 parts" were already in the
/// backup. "-" when nothing was reused or the parts are not known yet (a file
/// still uploading has 0 parts), so the cell never shows a bare "0/0".
pub(crate) fn file_reused_label(deduplicated_chunks: i32, total_chunks: i32) -> String {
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
pub(crate) fn system_files_hidden_text(count: usize) -> String {
    if count == 1 {
        "1 system file hidden".to_string()
    } else {
        format!("{count} system files hidden")
    }
}

/// Label of the system files toggle: says what a click does.
pub(crate) fn system_files_toggle_label(showing: bool) -> &'static str {
    if showing {
        "Hide system files"
    } else {
        "Show system files"
    }
}

/// Checks report search text against identity, status, date, and short job id fields.
pub(crate) fn backup_report_matches_query(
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

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum FileStatusFilter {
    All,
    Completed,
    InProgress,
    Failed,
    Skipped,
}

/// Returns the parent directory portion of a path, abbreviated to `~/…/parent` form.
pub(crate) fn file_parent_dir(path: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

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
