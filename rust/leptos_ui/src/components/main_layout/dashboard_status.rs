//! Protection status of this device, worked out from its backup configs and
//! job history (UX-SAFE-03). Pure logic plus the paged job loader, shared by
//! the desktop dashboard and the phone Home screen so both judge protection
//! the same way.

use std::collections::{HashMap, HashSet};

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{BackupJobSummary, ListBackupJobsRequest, ListBackupJobsResponse};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::components::common::{format_relative_time, tauri_invoke, tauri_invoke_no_args};

/// How well this device is protected, derived from its configs and recent jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProtectionStatus {
    /// This device has no active backup config.
    NotSetUp,
    /// Configs exist but none has ever completed a backup.
    NeverBackedUp,
    /// Every config's latest finished backup succeeded.
    Healthy { last_ok: DateTime<Utc> },
    /// At least one config's latest finished backup failed (`latest_failed`) or
    /// completed with errors. `last_ok` is the last fully successful backup, if any.
    Attention {
        last_ok: Option<DateTime<Utc>>,
        latest_failed: bool,
    },
    /// A backup is running now.
    Running { last_ok: Option<DateTime<Utc>> },
    /// The latest backup of `unresolved` active folders was not found within the
    /// job history the dashboard loaded (bounded paging), so it can't honestly
    /// say "protected" or "never backed up" (UX-2 run 2, gap 1).
    Unknown { unresolved: usize },
}

/// Jobs still in progress (the server uses both spellings).
pub(crate) fn job_is_running(status: &str) -> bool {
    matches!(status, "running" | "in_progress" | "pending")
}

/// When a job finished (falls back to its start time if `completed_at` is missing).
pub(crate) fn job_finished_at(job: &BackupJobSummary) -> DateTime<Utc> {
    job.completed_at.unwrap_or(job.started_at)
}

/// Ids of the active backup configs of device `physical_device_id`: the folders
/// whose state the dashboard must account for.
pub(crate) fn active_config_ids(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
) -> Vec<Uuid> {
    configs
        .iter()
        .filter(|c| c.is_active && c.physical_device_id.as_deref() == Some(physical_device_id))
        .map(|c| c.config_id)
        .collect()
}

/// Configs among `active_ids` whose latest job is not in `jobs_seen` yet.
///
/// The job list is paged newest first, so the first non-cancelled job seen for a
/// config is its latest one; once seen, the config is resolved. Cancelled jobs
/// say nothing about health (see [`protection_status`]), so they don't resolve a
/// config. Used to decide whether the dashboard must load another page.
pub(crate) fn unresolved_configs(active_ids: &[Uuid], jobs_seen: &[BackupJobSummary]) -> Vec<Uuid> {
    let resolved: HashSet<Uuid> = jobs_seen
        .iter()
        .filter(|j| j.status != "cancelled")
        .map(|j| j.backup_config_id)
        .collect();
    active_ids
        .iter()
        .filter(|id| !resolved.contains(id))
        .copied()
        .collect()
}

/// Latest finished job per config among `device_jobs`. Cancelled jobs say
/// nothing about health and are skipped.
pub(crate) fn latest_job_per_config<'a>(
    device_jobs: &[&'a BackupJobSummary],
) -> HashMap<Uuid, &'a BackupJobSummary> {
    let mut latest: HashMap<Uuid, &BackupJobSummary> = HashMap::new();
    for job in device_jobs.iter().filter(|j| j.status != "cancelled") {
        let newer = latest
            .get(&job.backup_config_id)
            .is_none_or(|cur| job.started_at > cur.started_at);
        if newer {
            latest.insert(job.backup_config_id, job);
        }
    }
    latest
}

/// The one job behind "Your latest backup failed" (REP-2): `Some(id)` only
/// when exactly one active folder of this device has a failed latest job and
/// no folder's latest job finished with errors or is running. Only then can a
/// cancel explain the whole banner; with more than one problem the banner
/// keeps its warning, so a real failure is never softened by a cancel
/// elsewhere.
pub(crate) fn sole_failed_latest_job(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
    jobs: &[BackupJobSummary],
) -> Option<Uuid> {
    let active_ids: HashSet<Uuid> = active_config_ids(configs, physical_device_id)
        .into_iter()
        .collect();
    let device_jobs: Vec<_> = jobs
        .iter()
        .filter(|j| active_ids.contains(&j.backup_config_id))
        .collect();
    if device_jobs.iter().any(|j| job_is_running(&j.status)) {
        return None;
    }
    let latest = latest_job_per_config(&device_jobs);
    if latest.values().any(|j| j.status == "completed_with_errors") {
        return None;
    }
    let mut failed = latest.values().filter(|j| j.status == "failed");
    match (failed.next(), failed.next()) {
        (Some(job), None) => Some(job.id),
        _ => None,
    }
}

/// Headline and look of the Attention banner. `cancelled` is the answer for
/// the [`sole_failed_latest_job`] (`None` while unknown or when there is no
/// single failed job): a cancel reads neutral, anything else keeps today's
/// warning text, so the banner swaps at most once.
pub(crate) fn attention_headline(
    latest_failed: bool,
    cancelled: Option<bool>,
) -> (&'static str, bool) {
    match (latest_failed, cancelled) {
        (true, Some(true)) => (DASHBOARD_CANCELLED_HEADLINE, true),
        (true, _) => ("Your latest backup failed", false),
        (false, _) => ("Your latest backup finished with errors", false),
    }
}

/// Dashboard headline after a cancelled backup (REP-2): neutral, no red.
pub(crate) const DASHBOARD_CANCELLED_HEADLINE: &str =
    "Your last backup was cancelled. Run it again to finish the rest.";

/// Work out the protection status of the device `physical_device_id` (UX-SAFE-03).
///
/// Only this device's configs and jobs count: jobs of other devices are ignored.
/// Each config is judged by its own latest finished job, so a later success on one
/// folder can't hide a failure on another. `jobs` is the newest part of the job
/// history, in any order. `history_complete` is true when `jobs` holds the whole
/// history (the last page was reached); when it is false, a folder without a job
/// in `jobs` may still have older jobs, so the result is `Unknown` instead of a
/// guess of Healthy or NeverBackedUp. A running backup or a folder that needs
/// attention is still reported: those are facts the loaded jobs prove.
pub(crate) fn protection_status(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
    jobs: &[BackupJobSummary],
    history_complete: bool,
) -> ProtectionStatus {
    let active_list = active_config_ids(configs, physical_device_id);
    if active_list.is_empty() {
        return ProtectionStatus::NotSetUp;
    }
    let active_ids: HashSet<Uuid> = active_list.iter().copied().collect();
    let device_jobs: Vec<_> = jobs
        .iter()
        .filter(|j| active_ids.contains(&j.backup_config_id))
        .collect();

    let last_ok = device_jobs
        .iter()
        .filter(|j| j.status == "completed")
        .map(|j| job_finished_at(j))
        .max();

    if device_jobs.iter().any(|j| job_is_running(&j.status)) {
        return ProtectionStatus::Running { last_ok };
    }

    let latest = latest_job_per_config(&device_jobs);
    let any_failed = latest.values().any(|j| j.status == "failed");
    let any_with_errors = latest.values().any(|j| j.status == "completed_with_errors");
    if any_failed || any_with_errors {
        return ProtectionStatus::Attention {
            last_ok,
            latest_failed: any_failed,
        };
    }
    if !history_complete {
        let unresolved = unresolved_configs(&active_list, jobs).len();
        if unresolved > 0 {
            return ProtectionStatus::Unknown { unresolved };
        }
    }
    match last_ok {
        Some(last_ok) => ProtectionStatus::Healthy { last_ok },
        None => ProtectionStatus::NeverBackedUp,
    }
}

/// Configs, the jobs loaded for them, and whether those jobs are the whole
/// history (see [`protection_status`]), loaded together for the status bar.
pub(crate) type ProtectionInputs = (
    Vec<DecryptedBackupConfigWithRemoteStorage>,
    Vec<BackupJobSummary>,
    bool,
);

/// Jobs per page when the status bar reads the job history.
pub(crate) const PROTECTION_JOBS_PAGE_SIZE: i64 = 50;

/// At most this many pages are read (500 jobs). Folders still without a job after
/// that are shown as Unknown rather than guessed.
pub(crate) const PROTECTION_MAX_PAGES: i64 = 10;

/// True when the page just read was the last one: it was short, or all
/// `total_count` jobs on the server have been read.
pub(crate) fn history_exhausted(
    last_page_len: usize,
    page_size: i64,
    jobs_seen: usize,
    total_count: i64,
) -> bool {
    (last_page_len as i64) < page_size || jobs_seen as i64 >= total_count
}

/// Whether the status bar should read another page of jobs: some active folder
/// is still unresolved, the history has more jobs, and fewer than
/// [`PROTECTION_MAX_PAGES`] pages were read. Pure so the paging rule is tested.
pub(crate) fn should_load_next_page(unresolved: usize, pages_read: i64, exhausted: bool) -> bool {
    unresolved > 0 && !exhausted && pages_read < PROTECTION_MAX_PAGES
}

/// Load the job history newest first, page by page, until every active folder
/// of this device has its latest job, the history ends, or the page bound is
/// reached. Returns the jobs and whether they are the complete history.
pub(crate) async fn load_protection_jobs(
    active_ids: &[Uuid],
) -> Result<(Vec<BackupJobSummary>, bool), crate::components::common::TauriClientError> {
    let mut jobs: Vec<BackupJobSummary> = Vec::new();
    let mut page = 1;
    loop {
        let req = ListBackupJobsRequest {
            page,
            page_size: PROTECTION_JOBS_PAGE_SIZE,
        };
        let resp =
            tauri_invoke::<_, ListBackupJobsResponse>("list_backup_jobs", "request", req).await?;
        let last_page_len = resp.jobs.len();
        jobs.extend(resp.jobs);
        let complete = history_exhausted(
            last_page_len,
            PROTECTION_JOBS_PAGE_SIZE,
            jobs.len(),
            resp.total_count,
        );
        let unresolved = unresolved_configs(active_ids, &jobs).len();
        if !should_load_next_page(unresolved, page, complete) {
            return Ok((jobs, complete));
        }
        page += 1;
    }
}

/// Load the configs and as much job history as [`protection_status`] needs
/// for device `physical_device_id`: configs first, then pages of jobs until
/// each active folder has its latest job (bounded). The error is the
/// user-facing "Couldn't check your backup status." sentence, so a failed
/// load is shown as such and never as a made-up "protected" or "not set up".
pub(crate) async fn load_protection_inputs(
    physical_device_id: &str,
) -> Result<ProtectionInputs, String> {
    async {
        let configs = tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
            "list_all_backup_configs",
        )
        .await?;
        let active = active_config_ids(&configs, physical_device_id);
        let (jobs, complete) = load_protection_jobs(&active).await?;
        Ok::<_, crate::components::common::TauriClientError>((configs, jobs, complete))
    }
    .await
    .map_err(|e| format!("Couldn't check your backup status. {}", e.user_message()))
}

/// Days without a successful backup after which a phone's backups count as
/// out of date (decision 6). Fixed, and the one place this number lives: the
/// phone Home screen and the later background-backup status (L4) both read it.
// Only the phone Home reads these until desktop shows the stale state.
#[cfg_attr(not(feature = "mobile"), allow(dead_code))]
pub(crate) const STALE_AFTER_DAYS: i64 = 7;

/// Whether the last successful backup at `last_ok` is more than
/// [`STALE_AFTER_DAYS`] before `now`. Only asked once there is a successful
/// backup: before the first one the state is "ready for first backup", never
/// stale. A `last_ok` in the future (clock skew) is not stale.
#[cfg_attr(not(feature = "mobile"), allow(dead_code))]
pub(crate) fn is_stale(last_ok: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    now.signed_duration_since(last_ok) > chrono::Duration::days(STALE_AFTER_DAYS)
}

// Status wording shared by the desktop dashboard and the phone Home screen.

/// Headline when this device has no folder to back up.
pub(crate) const NOT_SET_UP_TITLE: &str = "This device isn't protected yet";
/// Detail line when this device has no folder to back up.
pub(crate) const NOT_SET_UP_DETAIL: &str =
    "Choose a folder to protect to start backing up this device.";
/// Headline when folders are set up but none has a finished backup yet.
pub(crate) const FIRST_BACKUP_TITLE: &str = "Your first backup is ready to start";
/// Detail line of [`FIRST_BACKUP_TITLE`].
pub(crate) const FIRST_BACKUP_DETAIL: &str =
    "Setup is complete. Start your first backup to protect files on this device.";
/// Headline while a backup of this device runs.
pub(crate) const RUNNING_TITLE: &str = "Backup in progress";
/// Headline when every folder's latest backup succeeded.
pub(crate) const PROTECTED_TITLE: &str = "This device is protected";
/// Link from a failed or cancelled status to its report.
pub(crate) const VIEW_REPORT_LABEL: &str = "View report";

/// "Last successful backup: 5 minutes ago", or "No successful backup yet"
/// before the first one.
pub(crate) fn last_ok_text(last_ok: Option<DateTime<Utc>>) -> String {
    match last_ok {
        Some(at) => format!("Last successful backup: {}", format_relative_time(&at)),
        None => "No successful backup yet".to_string(),
    }
}

/// Headline of the Unknown state: how many folders the dashboard couldn't confirm.
pub(crate) fn unknown_headline(unresolved: usize) -> String {
    format!("Couldn't confirm the last backup for {unresolved} folder(s)")
}

#[cfg(test)]
mod protection_status_tests {
    use super::*;
    use api_types::{
        backup_config::CleanupType,
        common::{Base64EncryptedData, EncryptionAlgorithm},
        remote_storage::RemoteStorageType,
    };
    use chrono::TimeZone;

    const THIS_DEVICE: &str = "this-mac";

    /// A minimal active config on `device`.
    fn config(config_id: Uuid, device: &str) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::nil(),
            source_directory: "/Users/me/Docs".to_string(),
            config_id,
            display_name: "Docs".to_string(),
            storage_type: RemoteStorageType::GoogleDrive,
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

    /// A job for `config_id` that started at minute `minute` and ended a minute later.
    fn job(config_id: Uuid, status: &str, minute: u32) -> BackupJobSummary {
        let started = Utc.with_ymd_and_hms(2026, 1, 1, 10, minute, 0).unwrap();
        BackupJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: config_id,
            status: status.to_string(),
            total_files: 1,
            original_bytes: 1,
            uploaded_bytes: 1,
            deduplicated_bytes: 0,
            started_at: started,
            completed_at: Some(started + chrono::Duration::minutes(1)),
        }
    }

    fn at(minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 10, minute, 0).unwrap()
    }

    /// REP-2: the one failed latest job is found; anything that makes the
    /// banner about more than that job (a second failure, errors, a running
    /// backup, no failure at all) gives `None`, so the warning stays.
    #[test]
    fn sole_failed_latest_job_only_for_a_single_failure() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let configs = [config(a, THIS_DEVICE), config(b, THIS_DEVICE)];

        // Folder A failed last, folder B is fine: that job is the one.
        let failed = job(a, "failed", 30);
        let jobs = [
            failed.clone(),
            job(a, "completed", 10),
            job(b, "completed", 20),
        ];
        assert_eq!(
            sole_failed_latest_job(&configs, THIS_DEVICE, &jobs),
            Some(failed.id)
        );

        // An older failure followed by a success is not the latest: None.
        let jobs = [job(a, "completed", 40), job(a, "failed", 30)];
        assert_eq!(sole_failed_latest_job(&configs, THIS_DEVICE, &jobs), None);

        // Both folders failed: two problems, None.
        let jobs = [job(a, "failed", 30), job(b, "failed", 31)];
        assert_eq!(sole_failed_latest_job(&configs, THIS_DEVICE, &jobs), None);

        // One failed, the other finished with errors: None.
        let jobs = [job(a, "failed", 30), job(b, "completed_with_errors", 31)];
        assert_eq!(sole_failed_latest_job(&configs, THIS_DEVICE, &jobs), None);

        // A backup is running: the banner is not Attention, None.
        let jobs = [job(a, "failed", 30), job(b, "running", 31)];
        assert_eq!(sole_failed_latest_job(&configs, THIS_DEVICE, &jobs), None);

        // Another device's failure does not count.
        let other = Uuid::now_v7();
        let configs = [config(a, THIS_DEVICE), config(other, "other-pc")];
        let jobs = [job(other, "failed", 30), job(a, "completed", 10)];
        assert_eq!(sole_failed_latest_job(&configs, THIS_DEVICE, &jobs), None);
    }

    /// REP-2: the banner reads neutral only for a known cancel; unknown or a
    /// real failure keeps "Your latest backup failed"; errors keep theirs.
    #[test]
    fn attention_headline_after_a_cancel() {
        assert_eq!(
            attention_headline(true, Some(true)),
            (
                "Your last backup was cancelled. Run it again to finish the rest.",
                true
            )
        );
        assert_eq!(
            attention_headline(true, None),
            ("Your latest backup failed", false)
        );
        assert_eq!(
            attention_headline(true, Some(false)),
            ("Your latest backup failed", false)
        );
        assert_eq!(
            attention_headline(false, Some(true)),
            ("Your latest backup finished with errors", false)
        );
        assert!(!DASHBOARD_CANCELLED_HEADLINE.to_lowercase().contains("fail"));
    }

    /// No active config on this device ⇒ NotSetUp, even if other devices have some.
    #[test]
    fn no_config_on_this_device_is_not_set_up() {
        let other = config(Uuid::now_v7(), "other-pc");
        assert_eq!(
            protection_status(&[other], THIS_DEVICE, &[], true),
            ProtectionStatus::NotSetUp
        );
    }

    /// A config with no successful job ⇒ NeverBackedUp (the "first backup" banner).
    #[test]
    fn config_without_success_is_never_backed_up() {
        let id = Uuid::now_v7();
        assert_eq!(
            protection_status(&[config(id, THIS_DEVICE)], THIS_DEVICE, &[], true),
            ProtectionStatus::NeverBackedUp
        );
    }

    /// The bug this fixes: a failure after a success used to show "protected".
    /// It must be Attention, keeping the last successful time.
    #[test]
    fn failure_after_success_needs_attention() {
        let id = Uuid::now_v7();
        let jobs = [job(id, "failed", 30), job(id, "completed", 10)];
        assert_eq!(
            protection_status(&[config(id, THIS_DEVICE)], THIS_DEVICE, &jobs, true),
            ProtectionStatus::Attention {
                last_ok: Some(at(11)),
                latest_failed: true
            }
        );
    }

    /// A backup that completed with errors also needs attention (not "failed").
    #[test]
    fn completed_with_errors_needs_attention() {
        let id = Uuid::now_v7();
        let jobs = [job(id, "completed_with_errors", 5)];
        assert_eq!(
            protection_status(&[config(id, THIS_DEVICE)], THIS_DEVICE, &jobs, true),
            ProtectionStatus::Attention {
                last_ok: None,
                latest_failed: false
            }
        );
    }

    /// A failure on another device must not affect this device's status, and
    /// another device's success must not make this one look protected.
    #[test]
    fn other_devices_jobs_are_ignored() {
        let mine = Uuid::now_v7();
        let theirs = Uuid::now_v7();
        let configs = [config(mine, THIS_DEVICE), config(theirs, "other-pc")];
        let jobs = [job(theirs, "failed", 50), job(mine, "completed", 10)];
        assert_eq!(
            protection_status(&configs, THIS_DEVICE, &jobs, true),
            ProtectionStatus::Healthy { last_ok: at(11) }
        );
        let only_theirs = [job(theirs, "completed", 50)];
        assert_eq!(
            protection_status(&configs, THIS_DEVICE, &only_theirs, true),
            ProtectionStatus::NeverBackedUp
        );
    }

    /// Each folder is judged by its own latest job: a later success on folder B
    /// doesn't hide a failure on folder A.
    #[test]
    fn success_on_one_folder_does_not_hide_failure_on_another() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let configs = [config(a, THIS_DEVICE), config(b, THIS_DEVICE)];
        let jobs = [job(b, "completed", 40), job(a, "failed", 20)];
        assert_eq!(
            protection_status(&configs, THIS_DEVICE, &jobs, true),
            ProtectionStatus::Attention {
                last_ok: Some(at(41)),
                latest_failed: true
            }
        );
    }

    /// A newer success clears an older failure; a running job shows Running.
    #[test]
    fn newer_success_is_healthy_and_running_wins() {
        let id = Uuid::now_v7();
        let cfg = [config(id, THIS_DEVICE)];
        let jobs = [job(id, "completed", 30), job(id, "failed", 10)];
        assert_eq!(
            protection_status(&cfg, THIS_DEVICE, &jobs, true),
            ProtectionStatus::Healthy { last_ok: at(31) }
        );
        let running = [job(id, "running", 40), job(id, "completed", 30)];
        assert_eq!(
            protection_status(&cfg, THIS_DEVICE, &running, true),
            ProtectionStatus::Running {
                last_ok: Some(at(31))
            }
        );
    }

    /// Item 6 / D10: no folder on this device ⇒ NotSetUp, whatever the paging
    /// state. The setup banner ("choose a folder") comes from this, never the
    /// "first backup is ready" text.
    #[test]
    fn not_set_up_ignores_history_completeness() {
        let inactive = DecryptedBackupConfigWithRemoteStorage {
            is_active: false,
            ..config(Uuid::now_v7(), THIS_DEVICE)
        };
        assert_eq!(
            protection_status(&[inactive], THIS_DEVICE, &[], false),
            ProtectionStatus::NotSetUp
        );
        assert_eq!(
            protection_status(&[], THIS_DEVICE, &[], true),
            ProtectionStatus::NotSetUp
        );
    }

    /// Gap 1: a folder resolved within the first page gives a real answer even
    /// if more history exists on the server.
    #[test]
    fn resolved_within_first_page_is_healthy() {
        let id = Uuid::now_v7();
        let jobs = [job(id, "completed", 10)];
        assert!(unresolved_configs(&[id], &jobs).is_empty());
        assert_eq!(
            protection_status(&[config(id, THIS_DEVICE)], THIS_DEVICE, &jobs, false),
            ProtectionStatus::Healthy { last_ok: at(11) }
        );
    }

    /// Gap 1: folder B's latest job is only on page 2. After page 1 it is
    /// unresolved (so the loader asks for another page); with page 2 added it
    /// is resolved and judged by that job.
    #[test]
    fn folder_needing_second_page_is_resolved_after_it() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let configs = [config(a, THIS_DEVICE), config(b, THIS_DEVICE)];
        let page1 = vec![job(a, "completed", 50)];
        assert_eq!(unresolved_configs(&[a, b], &page1), vec![b]);
        assert!(
            should_load_next_page(1, 1, false),
            "more pages exist and B is unresolved"
        );

        let mut both = page1.clone();
        both.push(job(b, "failed", 5));
        assert!(unresolved_configs(&[a, b], &both).is_empty());
        assert!(
            !should_load_next_page(0, 2, false),
            "everything resolved: stop paging"
        );
        assert_eq!(
            protection_status(&configs, THIS_DEVICE, &both, false),
            ProtectionStatus::Attention {
                last_ok: Some(at(51)),
                latest_failed: true
            }
        );
    }

    /// Gap 1: still unresolved after the page bound ⇒ Unknown with the count,
    /// never "protected" (folder A is fine) or "never backed up".
    #[test]
    fn unresolved_after_bound_is_unknown() {
        let a = Uuid::now_v7();
        let b = Uuid::now_v7();
        let configs = [config(a, THIS_DEVICE), config(b, THIS_DEVICE)];
        let jobs = [job(a, "completed", 10)];
        assert!(
            !should_load_next_page(1, PROTECTION_MAX_PAGES, false),
            "the bound stops paging"
        );
        assert_eq!(
            protection_status(&configs, THIS_DEVICE, &jobs, false),
            ProtectionStatus::Unknown { unresolved: 1 }
        );
        assert_eq!(
            unknown_headline(1),
            "Couldn't confirm the last backup for 1 folder(s)"
        );
        // With nothing loaded at all, the only folder is Unknown too.
        assert_eq!(
            protection_status(&[config(a, THIS_DEVICE)], THIS_DEVICE, &[], false),
            ProtectionStatus::Unknown { unresolved: 1 }
        );
    }

    /// When the whole history was read, a folder with no job really has never
    /// been backed up: NeverBackedUp, not Unknown.
    #[test]
    fn complete_history_without_job_is_never_backed_up() {
        let id = Uuid::now_v7();
        assert!(history_exhausted(3, 50, 3, 3), "short page is the last one");
        assert!(history_exhausted(50, 50, 50, 50), "all jobs read");
        assert!(
            !history_exhausted(50, 50, 50, 120),
            "more jobs on the server"
        );
        assert!(!should_load_next_page(1, 1, true), "no more history: stop");
        assert_eq!(
            protection_status(&[config(id, THIS_DEVICE)], THIS_DEVICE, &[], true),
            ProtectionStatus::NeverBackedUp
        );
    }

    /// A cancelled job doesn't resolve a folder (it says nothing about health),
    /// and inactive or other-device configs are not counted.
    #[test]
    fn cancelled_jobs_do_not_resolve_and_only_active_device_configs_count() {
        let id = Uuid::now_v7();
        assert_eq!(
            unresolved_configs(&[id], &[job(id, "cancelled", 5)]),
            vec![id]
        );
        let inactive = DecryptedBackupConfigWithRemoteStorage {
            is_active: false,
            ..config(Uuid::now_v7(), THIS_DEVICE)
        };
        let other = config(Uuid::now_v7(), "other-pc");
        let mine = config(id, THIS_DEVICE);
        assert_eq!(
            active_config_ids(&[inactive, other, mine], THIS_DEVICE),
            vec![id]
        );
    }

    /// The last-success line keeps the desktop wording: a relative time once
    /// there is a successful backup, and "No successful backup yet" before.
    #[test]
    fn last_ok_text_reads_the_desktop_wording() {
        assert_eq!(last_ok_text(None), "No successful backup yet");
        let line = last_ok_text(Some(Utc::now()));
        assert!(line.starts_with("Last successful backup: "), "{line}");
    }

    /// Stale means strictly more than seven days: exactly seven days is still
    /// fine, one second more is stale, and a future time (clock skew) is not.
    #[test]
    fn stale_after_more_than_seven_days() {
        assert_eq!(
            STALE_AFTER_DAYS, 7,
            "decision 6 fixes the threshold at 7 days"
        );
        let now = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
        let week = chrono::Duration::days(7);
        assert!(!is_stale(now - week, now));
        assert!(is_stale(now - week - chrono::Duration::seconds(1), now));
        assert!(!is_stale(now, now));
        assert!(!is_stale(now + chrono::Duration::hours(1), now));
        assert!(is_stale(now - chrono::Duration::days(9), now));
    }
}
