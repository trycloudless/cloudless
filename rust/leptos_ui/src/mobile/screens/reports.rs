//! Backup and restore reports: the lists under the Backups segments
//! (wireframe 26) and one job's report (wireframe 27).
//!
//! The lists page through `list_backup_jobs` / `list_restore_jobs`, 10 per
//! page, and filter the page with the desktop status filter, as desktop does.
//! The desktop "Search this page" box is dropped on phones (spec 26). The
//! words come from the desktop report helpers (status labels, the cancel
//! rule, savings, the run-history sentence), so phone and desktop say the
//! same thing about a job.

use std::collections::HashMap;

use api_types::backup::BACKUP_CANCELLED_MESSAGE;
use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{
    BackupJobSummary, DecryptedBackupJobDetail, DecryptedBackupJobDetailResponse,
    DecryptedBackupJobFileSummary, GetBackupJobDetailRequest, ListBackupJobsRequest,
    ListBackupJobsResponse, display_file_status, display_job_status,
};
use api_types::restore_job::{
    DecryptedRestoreJobDetail, DecryptedRestoreJobDetailResponse, GetRestoreJobDetailRequest,
    ListRestoreJobsRequest, ListRestoreJobsResponse, RestoreJobSummary,
};
use leptos::prelude::*;
use shared_ui::utils::format_bytes;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::common::{
    format_local_datetime_compact, tauri_invoke, tauri_invoke_with_args,
};
use crate::components::main_layout::backup_folder_model::fetch_protected_count;
use crate::components::main_layout::backup_report_model::{
    BACKUP_CANCELLED_SUMMARY, CANCELLED_IN_FLIGHT, OpenRestoredFileArgs, ReportKind,
    ReportStatusFilter, backup_status_label, cancelled_lookup_snapshot, completed_files_savings,
    fallback_restore_destination_path, is_cancelled_backup, jobs_needing_cancel_lookup,
    lookup_cancelled, report_duration_label, report_error_summary, report_row_cells,
    report_status_matches,
};
use crate::components::main_layout::report_history::{
    RunHistoryInput, is_newest_job_of_config, run_history_sentence,
};
use crate::mobile::copy::{
    BACKUP_REPORT_TITLE, BACKUP_REPORTS_EMPTY, BACKUP_REPORTS_NO_MATCH, NOTHING_SAVED_SEE_BELOW,
    REPORT_FAILED_FILES, REPORT_HIDE_FILES, REPORT_OPEN, REPORT_RESTORED_FILES, REPORT_SHOW_FILES,
    REPORT_UNKNOWN_FOLDER, REPORTS_FILTER_LABEL, REPORTS_FILTERS, REPORTS_NEXT, REPORTS_PREV,
    RESTORE_REPORT_TITLE, RESTORE_REPORTS_EMPTY, RESTORE_REPORTS_NO_MATCH, for_phone,
    report_load_error, reports_load_error, reports_page_text,
};
use crate::mobile::copy::{LeafMode, session_platform, short_location_text};
use crate::mobile::diagnostics::{
    DiagnosticsOffer, already_asked, failure_offer, report_shows_failure,
};
use crate::mobile::files_model::{FILE_ROW_HEIGHT_PX, file_name, visible_range};
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::nav::Route;
use crate::mobile::path_label::PathLabel;
use crate::mobile::restore_model::{containing_folder, open_failed_message};
use crate::mobile::run_outcome::{
    FailureGroup, GROUP_NAMES_SHOWN, MAX_FAILURE_GROUPS, NothingSaved, classify_failure,
    group_failures, group_files_text, nothing_saved, plain_reason, shared_reason,
};
use crate::mobile::shell::MobileNav;
use crate::state::{BackupProgress, BackupProgressSignal, LoadState};

/// Jobs per page (wireframe 26, as desktop).
pub(crate) const REPORTS_PAGE_SIZE: i64 = 10;

/// The status filters behind [`REPORTS_FILTERS`], in the same order.
const FILTERS: [ReportStatusFilter; 5] = [
    ReportStatusFilter::All,
    ReportStatusFilter::Completed,
    ReportStatusFilter::CompletedWithErrors,
    ReportStatusFilter::Failed,
    ReportStatusFilter::Running,
];

// ── View model (pure, unit tested) ───────────────────────────────────

/// One card of a report list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReportCard {
    pub(crate) id: Uuid,
    /// Status pill text ("Completed", "Cancelled", ...).
    pub(crate) status: &'static str,
    /// Status pill class (`mob-pill` plus its tone).
    pub(crate) pill_class: &'static str,
    /// "Documents · 142 files · 12 MB stored · 61% saved".
    pub(crate) detail: String,
}

/// Pill class of a status: a cancel is the user's choice, so neutral; the
/// rest follow the desktop pill colours.
pub(crate) fn pill_class(status: &str, cancelled: bool) -> &'static str {
    if cancelled {
        return "mob-pill mob-pill-neutral";
    }
    match status {
        "completed" => "mob-pill mob-pill-ok",
        "failed" | "interrupted" => "mob-pill mob-pill-error",
        _ => "mob-pill mob-pill-warn",
    }
}

/// The folder name of a job, or [`REPORT_UNKNOWN_FOLDER`] when the folder is
/// not in this account's list any more.
pub(crate) fn folder_name(configs: &[DecryptedBackupConfigWithRemoteStorage], id: Uuid) -> String {
    configs.iter().find(|c| c.config_id == id).map_or_else(
        || REPORT_UNKNOWN_FOLDER.to_string(),
        |c| c.display_name.clone(),
    )
}

/// "n file(s)".
fn files_text(n: i32) -> String {
    crate::mobile::copy::count_text(i64::from(n), "file", "files")
}

/// Card of a backup job. A running row of this phone's backup shows the
/// live numbers ([`report_row_cells`]); "saved" is left out when the
/// desktop shows "-" for it.
pub(crate) fn backup_card(
    job: &BackupJobSummary,
    bp: &BackupProgress,
    folder: &str,
    cancelled: bool,
    nothing_saved: bool,
) -> ReportCard {
    let status = phone_job_status(&job.status, nothing_saved);
    let (files, stored, saved) = report_row_cells(job, bp);
    let files = match files.parse::<i32>() {
        Ok(n) => files_text(n),
        // The live row of this phone's run: the progress card's own line
        // ("58 of 142 files done"), through the count helpers (F-19).
        Err(_) => crate::mobile::copy::live_files_done(
            bp.completed_files,
            bp.total_files,
            bp.failed_files,
        ),
    };
    let mut detail = format!(
        "{folder} \u{b7} {files} \u{b7} {} stored",
        format_bytes(stored)
    );
    if saved.ends_with('%') {
        detail.push_str(&format!(" \u{b7} {saved} saved"));
    }
    ReportCard {
        id: job.id,
        status: backup_status_label(status, cancelled),
        pill_class: pill_class(status, cancelled),
        detail,
    }
}

/// The status the phone shows for a backup job: a job core stored as
/// "completed with errors" that saved no file reads as "failed" (F-16, see
/// [`report_nothing_saved`]); every other status is shown as stored. Used for
/// the pill text, its tone and the status filter, so they agree.
pub(crate) fn phone_job_status(status: &str, nothing_saved: bool) -> &str {
    if nothing_saved && status == "completed_with_errors" {
        "failed"
    } else {
        status
    }
}

/// The plain sentence every really failed file of `job` shares, if any
/// ([`shared_reason`]). A file without a stored reason has none, so it
/// breaks the sharing.
pub(crate) fn job_failure_reason(job: &DecryptedBackupJobDetail) -> Option<&'static str> {
    shared_reason(really_failed_files(job).map(|f| f.error_message.as_deref().unwrap_or("")))
}

/// F-16 for a stored job: the "Backup failed / Nothing was backed up" words
/// when core stored it as completed with errors but no file was saved and it
/// was not a cancel. `see_why` is the sentence used when the failed files
/// share no plain reason. `None` keeps the job's usual wording.
pub(crate) fn report_nothing_saved(
    job: &DecryptedBackupJobDetail,
    see_why: &'static str,
) -> Option<NothingSaved> {
    if job.status != "completed_with_errors" {
        return None;
    }
    nothing_saved(
        i64::from(job.total_files_succeeded.max(0)),
        i64::from(backup_files_failed(job)),
        is_cancelled_backup(&job.status, job.error_message.as_deref()),
        job_failure_reason(job),
        see_why,
    )
}

thread_local! {
    /// "Did this finished completed-with-errors job save nothing?" answers of
    /// this app session, keyed by job id (a finished job never changes), so
    /// the reports list asks the server once per row.
    static NOTHING_SAVED_LOOKUP: std::cell::RefCell<HashMap<Uuid, bool>> =
        std::cell::RefCell::new(HashMap::new());
    /// Lookups on their way, so two views never ask for the same job twice.
    static NOTHING_SAVED_IN_FLIGHT: std::cell::RefCell<std::collections::HashSet<Uuid>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Records the answer for job `id` (from any view that loaded its report).
pub(crate) fn remember_nothing_saved(id: Uuid, nothing_saved: bool) {
    NOTHING_SAVED_LOOKUP.with(|cache| {
        cache.borrow_mut().insert(id, nothing_saved);
    });
}

/// The answers known so far this session.
fn nothing_saved_snapshot() -> HashMap<Uuid, bool> {
    NOTHING_SAVED_LOOKUP.with(|cache| cache.borrow().clone())
}

/// Completed-with-errors rows among `jobs` whose answer is neither known nor
/// on its way: only those can be a run that saved nothing. Pure, so the "one
/// request per row" rule is unit tested.
pub(crate) fn jobs_needing_nothing_saved_lookup(
    jobs: &[BackupJobSummary],
    known: &HashMap<Uuid, bool>,
    in_flight: &std::collections::HashSet<Uuid>,
) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = jobs
        .iter()
        .filter(|job| job.status == "completed_with_errors")
        .map(|job| job.id)
        .filter(|id| !known.contains_key(id) && !in_flight.contains(id))
        .collect();
    ids.dedup();
    ids
}

/// Whether completed-with-errors job `id` saved nothing, from the session
/// cache or one detail request. `None` when the request failed (logged, asked
/// again on the next load) or another view's request is on its way.
async fn lookup_nothing_saved(id: Uuid) -> Option<bool> {
    if let Some(known) = NOTHING_SAVED_LOOKUP.with(|cache| cache.borrow().get(&id).copied()) {
        return Some(known);
    }
    let started = NOTHING_SAVED_IN_FLIGHT.with(|set| set.borrow_mut().insert(id));
    if !started {
        return None;
    }
    let result = tauri_invoke::<_, DecryptedBackupJobDetailResponse>(
        "get_backup_job_detail",
        "request",
        GetBackupJobDetailRequest { id },
    )
    .await;
    NOTHING_SAVED_IN_FLIGHT.with(|set| {
        set.borrow_mut().remove(&id);
    });
    match result {
        Ok(resp) => {
            let answer = report_nothing_saved(&resp.job, NOTHING_SAVED_SEE_BELOW).is_some();
            remember_nothing_saved(id, answer);
            Some(answer)
        }
        Err(e) => {
            leptos::logging::warn!(
                "Couldn't check whether backup {id} saved any file: {}",
                e.user_message()
            );
            None
        }
    }
}

/// Card of a restore job: "Documents · 3 files · 4 MB restored".
pub(crate) fn restore_card(job: &RestoreJobSummary, folder: &str) -> ReportCard {
    ReportCard {
        id: job.id,
        status: display_job_status(&job.status),
        pill_class: pill_class(&job.status, false),
        detail: format!(
            "{folder} \u{b7} {} \u{b7} {} restored",
            files_text(job.total_files.max(0)),
            format_bytes(job.restored_bytes.max(0) as u64)
        ),
    }
}

/// Whether Next can go to another page.
pub(crate) fn has_next_page(page: i64, total: i64) -> bool {
    page * REPORTS_PAGE_SIZE < total
}

/// The plain sentence of a backup report: the cancel sentence, then the
/// error summary for a job that stored an error, then the run-history
/// sentence (newest run of the folder only), else nothing.
pub(crate) fn backup_report_sentence(
    job: &DecryptedBackupJobDetail,
    is_newest_of_config: bool,
    protected_now: Option<u64>,
) -> Option<String> {
    if is_cancelled_backup(&job.status, job.error_message.as_deref()) {
        return Some(BACKUP_CANCELLED_SUMMARY.to_string());
    }
    // F-16: "The rest were saved." would be untrue when nothing was.
    if let Some(copy) = report_nothing_saved(job, NOTHING_SAVED_SEE_BELOW) {
        return Some(copy.text);
    }
    if job.error_message.is_some() || matches!(job.status.as_str(), "failed" | "interrupted") {
        return Some(report_error_summary(ReportKind::Backup, &job.status).to_string());
    }
    run_history_sentence(RunHistoryInput {
        status: &job.status,
        cancelled: false,
        files_backed_up: job.total_files_succeeded.max(0) as u64,
        protected_now,
        is_newest_of_config,
    })
}

/// Whether backup file `f` only "failed" because the user stopped the run:
/// the backup engine marks the file that was uploading at the cancel as
/// `failed` with [`BACKUP_CANCELLED_MESSAGE`]. Nothing went wrong with it, and
/// the next run picks it up, so the phone neither counts nor lists it as a
/// failure. The report data itself is unchanged.
pub(crate) fn interrupted_by_cancel(f: &DecryptedBackupJobFileSummary) -> bool {
    f.status == "failed" && f.error_message.as_deref() == Some(BACKUP_CANCELLED_MESSAGE)
}

/// "Files failed" of a backup report on the phone: the stored count minus the
/// files the user's cancel only interrupted ([`interrupted_by_cancel`]).
pub(crate) fn backup_files_failed(job: &DecryptedBackupJobDetail) -> i32 {
    let interrupted = job
        .files
        .iter()
        .filter(|f| interrupted_by_cancel(f))
        .count();
    let interrupted = i32::try_from(interrupted).unwrap_or(i32::MAX);
    job.total_files_failed
        .max(0)
        .saturating_sub(interrupted)
        .max(0)
}

/// Label/value pairs of a backup report's summary (desktop labels).
pub(crate) fn backup_summary(job: &DecryptedBackupJobDetail) -> Vec<(&'static str, String)> {
    let mut rows = vec![
        ("Total files", job.total_files.max(0).to_string()),
        (
            "Files completed",
            job.total_files_succeeded.max(0).to_string(),
        ),
        ("Files failed", backup_files_failed(job).to_string()),
        (
            "Original size",
            format_bytes(job.original_bytes.max(0) as u64),
        ),
        ("Stored", format_bytes(job.uploaded_bytes.max(0) as u64)),
    ];
    if let Some((saved, pct)) = completed_files_savings(&job.files) {
        rows.push((
            "Storage saved",
            format!("{} ({pct:.0}%)", format_bytes(saved)),
        ));
    }
    rows
}

/// Label/value pairs of a restore report's summary (desktop labels).
pub(crate) fn restore_summary(job: &DecryptedRestoreJobDetail) -> Vec<(&'static str, String)> {
    vec![
        ("Total files", job.total_files.max(0).to_string()),
        (
            "Files completed",
            job.total_files_succeeded.max(0).to_string(),
        ),
        ("Files failed", job.total_files_failed.max(0).to_string()),
        ("Restored", format_bytes(job.restored_bytes.max(0) as u64)),
    ]
}

/// One row of a report's file list.
#[derive(Debug, Clone)]
pub(crate) struct ReportFileRow {
    /// File name (the path's last part).
    pub(crate) name: String,
    /// Status and reason, or status and size.
    pub(crate) detail: String,
    /// What Open needs, for a restored file; `None` hides Open.
    pub(crate) open: Option<OpenRestoredFileArgs>,
}

/// The failed files of a backup, with their reason (wireframe 27). Files the
/// user's cancel only interrupted are left out ([`interrupted_by_cancel`]).
///
/// A reason the phone has plain words for ([`classify_failure`]) shows those
/// words; any other reason shows as core wrote it. This list is the fallback
/// of [`BackupFailedFiles`] for runs with many different reasons.
pub(crate) fn backup_file_rows(job: &DecryptedBackupJobDetail) -> Vec<ReportFileRow> {
    really_failed_files(job)
        .map(|f| ReportFileRow {
            name: file_name(&f.file_path).to_string(),
            detail: match f.error_message.as_deref() {
                Some(raw) => classify_failure(raw)
                    .map_or_else(|| for_phone(raw), |class| plain_reason(class).to_string()),
                None => display_file_status(&f.status).to_string(),
            },
            open: None,
        })
        .collect()
}

/// The files of a backup that really failed: status "failed" and not just
/// interrupted by the user's cancel ([`interrupted_by_cancel`]).
fn really_failed_files(
    job: &DecryptedBackupJobDetail,
) -> impl Iterator<Item = &DecryptedBackupJobFileSummary> {
    job.files
        .iter()
        .filter(|f| f.status == "failed" && !interrupted_by_cancel(f))
}

/// The failed files of a backup grouped by identical reason (F-17), so the
/// report says the reason once with "4 files" instead of four equal rows.
/// A file without a stored reason is grouped under its status label.
pub(crate) fn backup_failure_groups(job: &DecryptedBackupJobDetail) -> Vec<FailureGroup> {
    group_failures(really_failed_files(job).map(|f| {
        (
            file_name(&f.file_path).to_string(),
            f.error_message
                .clone()
                .unwrap_or_else(|| display_file_status(&f.status).to_string()),
        )
    }))
}

/// Every file of a restore; completed ones get Open with the path the job
/// wrote (or the desktop fallback for reports made before that was kept).
pub(crate) fn restore_file_rows(
    job: &DecryptedRestoreJobDetail,
    source_directory: &str,
) -> Vec<ReportFileRow> {
    job.files
        .iter()
        .map(|f| {
            let completed = f.status == "completed";
            let detail = match (&f.error_message, completed) {
                (Some(reason), false) => for_phone(reason),
                _ => format!(
                    "{} \u{b7} {}",
                    display_file_status(&f.status),
                    format_bytes(f.original_size.max(0) as u64)
                ),
            };
            let open = completed.then(|| OpenRestoredFileArgs {
                destination_type: job.destination_type.clone(),
                destination_storage_id: job.destination_storage_id,
                destination_path: f.destination_path.clone().unwrap_or_else(|| {
                    fallback_restore_destination_path(
                        &job.destination_type,
                        job.destination_prefix.as_deref(),
                        source_directory,
                        &f.file_path,
                    )
                }),
            });
            ReportFileRow {
                name: file_name(&f.file_path).to_string(),
                detail,
                open,
            }
        })
        .collect()
}

// ── Lists (26) ───────────────────────────────────────────────────────

/// A loaded page of either list.
#[derive(Debug, Clone)]
enum JobsPage {
    Backup(Vec<BackupJobSummary>),
    Restore(Vec<RestoreJobSummary>),
}

/// The Backup reports (`restore = false`) or Restore reports segment.
#[component]
pub fn ReportsList(restore: bool) -> impl IntoView {
    let (Some(store), Some(nav), Some((bp, _))) = (
        FilesStore::from_context(),
        use_context::<MobileNav>(),
        use_context::<BackupProgressSignal>(),
    ) else {
        leptos::logging::error!("ReportsList: context missing");
        return ().into_any();
    };
    store.ensure_configs();
    let page = RwSignal::new(1_i64);
    let filter = RwSignal::new(0_usize);
    let jobs: RwSignal<LoadState<(JobsPage, i64)>> = RwSignal::new(LoadState::Loading);
    let cancelled: RwSignal<HashMap<Uuid, bool>> = RwSignal::new(cancelled_lookup_snapshot());
    // F-16: which completed-with-errors rows saved nothing (pill "Failed").
    let saved_nothing: RwSignal<HashMap<Uuid, bool>> = RwSignal::new(nothing_saved_snapshot());
    let check_saved_nothing = move |list: &[BackupJobSummary]| {
        let in_flight = NOTHING_SAVED_IN_FLIGHT.with(|set| set.borrow().clone());
        let ids =
            jobs_needing_nothing_saved_lookup(list, &saved_nothing.get_untracked(), &in_flight);
        for id in ids {
            spawn_local(async move {
                if let Some(answer) = lookup_nothing_saved(id).await {
                    let _ = saved_nothing.try_update(|map| {
                        map.insert(id, answer);
                    });
                }
            });
        }
    };

    // Which failed backups were cancels: one detail request per row, once
    // per session (the desktop rule), so a cancel never shows as Failed.
    let check_cancelled = move |list: Vec<BackupJobSummary>| {
        let in_flight = CANCELLED_IN_FLIGHT.with(|set| set.borrow().clone());
        let ids = jobs_needing_cancel_lookup(&list, &cancelled.get_untracked(), &in_flight);
        for id in ids {
            spawn_local(async move {
                if let Some(was) = lookup_cancelled(id).await {
                    let _ = cancelled.try_update(|map| {
                        map.insert(id, was);
                    });
                }
            });
        }
    };

    let load_jobs = move || {
        jobs.set(LoadState::Loading);
        let current = page.get_untracked();
        spawn_local(async move {
            let result = if restore {
                tauri_invoke::<_, ListRestoreJobsResponse>(
                    "list_restore_jobs",
                    "request",
                    ListRestoreJobsRequest {
                        page: current,
                        page_size: REPORTS_PAGE_SIZE,
                    },
                )
                .await
                .map(|r| (JobsPage::Restore(r.jobs), r.total_count))
            } else {
                tauri_invoke::<_, ListBackupJobsResponse>(
                    "list_backup_jobs",
                    "request",
                    ListBackupJobsRequest {
                        page: current,
                        page_size: REPORTS_PAGE_SIZE,
                    },
                )
                .await
                .map(|r| (JobsPage::Backup(r.jobs), r.total_count))
            }
            .map_err(|e| reports_load_error(restore, e.user_message()));
            let backups = match &result {
                Ok((JobsPage::Backup(list), _)) => Some(list.clone()),
                _ => None,
            };
            let _ = jobs.try_set(LoadState::from_result(result));
            if let Some(list) = backups {
                check_saved_nothing(&list);
                check_cancelled(list);
            }
        });
    };
    load_jobs();

    // A running row ends: load the page again for the final numbers.
    let was_running = StoredValue::new(bp.with_untracked(|p| p.is_running));
    Effect::new(move || {
        let running = bp.with(|p| p.is_running);
        if was_running.get_value() && !running && !restore {
            load_jobs();
        }
        was_running.set_value(running);
    });

    let go_to = move |next: i64| {
        page.set(next);
        load_jobs();
    };

    let cards = move || -> Vec<ReportCard> {
        let chosen = FILTERS[filter.get().min(FILTERS.len() - 1)];
        let configs = store
            .configs
            .with(|c| c.ready().cloned().unwrap_or_default());
        jobs.with(|state| match state.ready() {
            Some((JobsPage::Backup(list), _)) => {
                let known = cancelled.get();
                let nothing = saved_nothing.get();
                let saved_nothing_of = |id: &Uuid| nothing.get(id).copied().unwrap_or(false);
                bp.with(|p| {
                    list.iter()
                        .filter(|j| {
                            report_status_matches(
                                phone_job_status(&j.status, saved_nothing_of(&j.id)),
                                chosen,
                            )
                        })
                        .map(|j| {
                            let was_cancel = known.get(&j.id).copied().unwrap_or(false);
                            backup_card(
                                j,
                                p,
                                &folder_name(&configs, j.backup_config_id),
                                was_cancel,
                                saved_nothing_of(&j.id),
                            )
                        })
                        .collect()
                })
            }
            Some((JobsPage::Restore(list), _)) => list
                .iter()
                .filter(|j| report_status_matches(&j.status, chosen))
                .map(|j| restore_card(j, &folder_name(&configs, j.backup_config_id)))
                .collect(),
            None => Vec::new(),
        })
    };

    let (empty, no_match) = if restore {
        (RESTORE_REPORTS_EMPTY, RESTORE_REPORTS_NO_MATCH)
    } else {
        (BACKUP_REPORTS_EMPTY, BACKUP_REPORTS_NO_MATCH)
    };

    let body = move || match jobs.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-reports-loading">
                <span class="mob-skeleton-line"></span>
                <span class="mob-skeleton-line mob-skeleton-short"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |_| load_jobs()) /> }
                .into_any()
        }
        LoadState::Ready((_, 0)) => {
            view! { <p class="mob-hint" data-testid="mobile-reports-empty">{empty}</p> }.into_any()
        }
        LoadState::Ready((_, total)) => {
            let list = cards();
            let current = page.get();
            let listing = if list.is_empty() {
                view! { <p class="mob-hint" data-testid="mobile-reports-no-match">{no_match}</p> }
                    .into_any()
            } else {
                view! {
                    <div class="mob-list" data-testid="mobile-reports-list">
                        {list.into_iter().map(|card| {
                            let id = card.id;
                            view! {
                                <button
                                    type="button"
                                    class="mob-row mob-row-tall mob-report-card"
                                    data-testid="mobile-report-card"
                                    on:click=move |_| nav.push(if restore {
                                        Route::RestoreReport(id)
                                    } else {
                                        Route::BackupReport(id)
                                    })
                                >
                                    <span class="mob-row-text">
                                        <span class="mob-row-label">
                                            <span class=card.pill_class>{card.status}</span>
                                        </span>
                                        <span class="mob-row-detail mob-wrap">{card.detail}</span>
                                    </span>
                                    <span class="mob-row-chevron" aria-hidden="true">"›"</span>
                                </button>
                            }
                        }).collect_view()}
                    </div>
                }
                .into_any()
            };
            view! {
                {listing}
                <div class="mob-pager" data-testid="mobile-reports-pager">
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        disabled=current <= 1
                        on:click=move |_| go_to(current - 1)
                    >
                        {REPORTS_PREV}
                    </button>
                    <span class="mob-hint">{reports_page_text(current, REPORTS_PAGE_SIZE, total)}</span>
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        disabled=!has_next_page(current, total)
                        on:click=move |_| go_to(current + 1)
                    >
                        {REPORTS_NEXT}
                    </button>
                </div>
            }
            .into_any()
        }
    };

    view! {
        <div class="mob-chips" role="group" aria-label=REPORTS_FILTER_LABEL>
            {REPORTS_FILTERS.iter().enumerate().map(|(i, label)| view! {
                <button
                    type="button"
                    class="mob-chip"
                    aria-pressed=move || (filter.get() == i).to_string()
                    data-testid="mobile-reports-filter"
                    on:click=move |_| filter.set(i)
                >
                    {*label}
                </button>
            }).collect_view()}
        </div>
        {body}
    }
    .into_any()
}

// ── Report detail (27) ───────────────────────────────────────────────

/// The date line of a report: "Dec 10, 20:02 · 6m 2s".
fn when_line(
    started_at: chrono::DateTime<chrono::Utc>,
    completed_at: Option<chrono::DateTime<chrono::Utc>>,
) -> String {
    format!(
        "{} \u{b7} {}",
        format_local_datetime_compact(&started_at),
        report_duration_label(started_at, completed_at)
    )
}

/// Summary list of a report.
#[component]
fn ReportSummary(rows: Vec<(&'static str, String)>) -> impl IntoView {
    view! {
        <dl class="mob-summary" data-testid="mobile-report-summary">
            {rows.into_iter().map(|(label, value)| view! {
                <div><dt>{label}</dt><dd>{value}</dd></div>
            }).collect_view()}
        </dl>
    }
}

/// A report's file list, virtualised: only the rows near the viewport are in
/// the DOM, so a job with thousands of files stays smooth. Rows have a fixed
/// height; long names are cut with an ellipsis.
#[component]
fn ReportFiles(
    /// Heading above the list, with the count; left out inside an expanded
    /// failure group, whose card already says what the files are.
    #[prop(optional)]
    heading: Option<&'static str>,
    rows: Vec<ReportFileRow>,
    /// Open of a restored file.
    #[prop(optional)]
    on_open: Option<Callback<OpenRestoredFileArgs>>,
) -> impl IntoView {
    if rows.is_empty() {
        return ().into_any();
    }
    let count = rows.len();
    let rows = StoredValue::new(rows);
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let scroll_top = RwSignal::new(0.0_f64);
    let viewport_height = RwSignal::new(0.0_f64);
    let measure = move || {
        if let Some(el) = list_ref.get_untracked() {
            scroll_top.set(f64::from(el.scroll_top()));
            viewport_height.set(f64::from(el.client_height()));
        }
    };
    Effect::new(move |_| {
        if list_ref.get().is_some() {
            measure();
        }
    });
    let window = Memo::new(move |_| visible_range(scroll_top.get(), viewport_height.get(), count));
    view! {
        {heading.map(|h| view! { <h2 class="mob-list-head">{format!("{h} \u{b7} {count}")}</h2> })}
        <div
            class="mob-vlist mob-vlist-panel"
            node_ref=list_ref
            data-testid="mobile-report-files"
            on:scroll=move |_| measure()
        >
            <div class="mob-vlist-inner" style:height=format!("{}px", count as f64 * FILE_ROW_HEIGHT_PX)>
                {move || {
                    let range = window.get();
                    rows.with_value(|all| {
                        all.get(range.clone())
                            .unwrap_or_default()
                            .iter()
                            .cloned()
                            .zip(range)
                            .map(|(row, i)| {
                                let top = format!("{}px", i as f64 * FILE_ROW_HEIGHT_PX);
                                let open = row.open.clone().zip(on_open).map(|(args, cb)| view! {
                                    <button
                                        type="button"
                                        class="mob-btn mob-btn-secondary mob-row-trailing"
                                        data-testid="mobile-report-open"
                                        on:click=move |_| cb.run(args.clone())
                                    >
                                        {REPORT_OPEN}
                                    </button>
                                });
                                view! {
                                    <div class="mob-row mob-row-tall mob-vrow" style:top=top data-testid="mobile-report-file">
                                        <span class="mob-row-text">
                                            <span class="mob-row-label">{row.name}</span>
                                            <span class="mob-row-detail">{row.detail}</span>
                                        </span>
                                        {open}
                                    </div>
                                }
                            })
                            .collect_view()
                    })
                }}
            </div>
        </div>
    }
    .into_any()
}

/// The failed files of a backup report (wireframe 27, F-17): one card per
/// distinct reason, with the plain words first, the raw text in a small
/// secondary line, the file count with the first names, and an expander with
/// every name. A run with more than [`MAX_FAILURE_GROUPS`] distinct reasons
/// keeps the one-row-per-file list instead.
#[component]
fn BackupFailedFiles(job: DecryptedBackupJobDetail) -> impl IntoView {
    let groups = backup_failure_groups(&job);
    if groups.is_empty() {
        return ().into_any();
    }
    if groups.len() > MAX_FAILURE_GROUPS {
        return view! { <ReportFiles heading=REPORT_FAILED_FILES rows=backup_file_rows(&job) /> }
            .into_any();
    }
    let count: usize = groups.iter().map(|g| g.names.len()).sum();
    let platform = session_platform();
    // Full paths of the failed files, per group, for the expanded list.
    let failed: Vec<(String, String)> = really_failed_files(&job)
        .map(|f| {
            (
                f.error_message
                    .clone()
                    .unwrap_or_else(|| display_file_status(&f.status).to_string()),
                f.file_path.clone(),
            )
        })
        .collect();
    let cards = groups
        .into_iter()
        .map(|group| {
            let rows: Vec<ReportFileRow> = failed
                .iter()
                .filter(|(raw, _)| *raw == group.raw)
                .map(|(_, path)| ReportFileRow {
                    name: file_name(path).to_string(),
                    // The virtual list's rows are one fixed-height line
                    // each, so the short location goes in as text (no
                    // PathLabel button); never the raw sandbox path.
                    detail: short_location_text(path, platform, LeafMode::Keep),
                    open: None,
                })
                .collect();
            view! { <FailureGroupCard group=group rows=rows /> }
        })
        .collect_view();
    view! {
        <h2 class="mob-list-head">{format!("{REPORT_FAILED_FILES} \u{b7} {count}")}</h2>
        <div class="mob-list" data-testid="mobile-report-failure-groups">{cards}</div>
    }
    .into_any()
}

/// One distinct failure reason of a backup report, see [`BackupFailedFiles`].
#[component]
fn FailureGroupCard(
    group: FailureGroup,
    /// Every file of the group, shown by the expander.
    rows: Vec<ReportFileRow>,
) -> impl IntoView {
    let expanded = RwSignal::new(false);
    let has_more = group.names.len() > GROUP_NAMES_SHOWN;
    let headline = group
        .plain
        .map_or_else(|| for_phone(&group.raw), str::to_string);
    let raw_line = group.plain.map(|_| {
        view! { <p class="mob-footnote" data-testid="mobile-report-failure-raw">{for_phone(&group.raw)}</p> }
    });
    let rows = StoredValue::new(rows);
    view! {
        <div class="mob-card" data-testid="mobile-report-failure-group">
            <p class="mob-row-label" data-testid="mobile-report-failure-reason">{headline}</p>
            {raw_line}
            <p class="mob-row-detail" data-testid="mobile-report-failure-files">
                {group_files_text(&group.names)}
            </p>
            {has_more.then(|| view! {
                <button
                    type="button"
                    class="mob-btn mob-btn-link"
                    aria-expanded=move || expanded.get().to_string()
                    data-testid="mobile-report-failure-expand"
                    on:click=move |_| expanded.update(|e| *e = !*e)
                >
                    {move || if expanded.get() { REPORT_HIDE_FILES } else { REPORT_SHOW_FILES }}
                </button>
            })}
            {move || expanded.get().then(|| view! { <ReportFiles rows=rows.get_value() /> })}
        </div>
    }
}

/// One backup job's report (wireframe 27).
#[component]
pub fn BackupReportScreen(id: Uuid) -> impl IntoView {
    let Some(store) = FilesStore::from_context() else {
        return ().into_any();
    };
    store.ensure_configs();
    let report: RwSignal<LoadState<DecryptedBackupJobDetail>> = RwSignal::new(LoadState::Loading);
    // The run-history sentence's inputs, best effort: without them the
    // sentence is simply left out (never a guessed number).
    let history: RwSignal<(bool, Option<u64>)> = RwSignal::new((false, None));

    // `(status, cancelled)` of the job: the newest-job answer also decides
    // the diagnostics offer (F-18, only for the folder's newest failure).
    let load_history = move |config_id: Uuid, (status, cancelled): (String, bool)| {
        spawn_local(async move {
            let newest = tauri_invoke::<_, ListBackupJobsResponse>(
                "list_backup_jobs",
                "request",
                ListBackupJobsRequest {
                    page: 1,
                    page_size: REPORTS_PAGE_SIZE,
                },
            )
            .await
            .ok()
            .and_then(|r| is_newest_job_of_config(&r.jobs, config_id, id))
            .unwrap_or(false);
            if let Some(offer) = DiagnosticsOffer::from_context()
                && let Some(job) = failure_offer(
                    Some(id),
                    report_shows_failure(&status, cancelled, newest),
                    already_asked,
                )
            {
                offer.offer_failed_backup(job);
            }
            let protected = if newest {
                fetch_protected_count(config_id).await
            } else {
                None
            };
            let _ = history.try_set((newest, protected));
        });
    };

    let load_report = move || {
        report.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke::<_, DecryptedBackupJobDetailResponse>(
                "get_backup_job_detail",
                "request",
                GetBackupJobDetailRequest { id },
            )
            .await
            .map(|r| r.job)
            .map_err(|e| report_load_error(e.user_message()));
            // The reports list reuses the answer (F-16); the error itself is
            // shown by the screen below.
            let finished_with_errors = result
                .as_ref()
                .ok()
                .filter(|job| job.status == "completed_with_errors");
            if let Some(job) = finished_with_errors {
                remember_nothing_saved(
                    job.id,
                    report_nothing_saved(job, NOTHING_SAVED_SEE_BELOW).is_some(),
                );
            }
            let loaded = result.as_ref().ok().map(|job| {
                let cancelled = is_cancelled_backup(&job.status, job.error_message.as_deref());
                (job.backup_config_id, (job.status.clone(), cancelled))
            });
            let _ = report.try_set(LoadState::from_result(result));
            if let Some((config_id, failure)) = loaded {
                load_history(config_id, failure);
            }
        });
    };
    load_report();

    let body = move || match report.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-report-loading">
                <span class="mob-skeleton-line"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |_| load_report()) /> }
                .into_any()
        }
        LoadState::Ready(job) => {
            let cancelled = is_cancelled_backup(&job.status, job.error_message.as_deref());
            let saved_nothing = report_nothing_saved(&job, NOTHING_SAVED_SEE_BELOW).is_some();
            let status = phone_job_status(&job.status, saved_nothing).to_string();
            let configs = store
                .configs
                .with(|c| c.ready().cloned().unwrap_or_default());
            let (newest, protected) = history.get();
            let sentence = backup_report_sentence(&job, newest, protected);
            view! {
                <div class="mob-card" data-testid="mobile-report-head">
                    <span class=pill_class(&status, cancelled)>{backup_status_label(&status, cancelled)}</span>
                    <p class="mob-card-title">{folder_name(&configs, job.backup_config_id)}</p>
                    <p class="mob-hint">{when_line(job.started_at, job.completed_at)}</p>
                </div>
                {sentence.map(|s| view! { <p data-testid="mobile-report-sentence">{s}</p> })}
                <ReportSummary rows=backup_summary(&job) />
                <BackupFailedFiles job=job.clone() />
            }
            .into_any()
        }
    };

    view! {
        <section class="mob-screen" data-testid="mobile-backup-report">
            <ScreenHeader title=BACKUP_REPORT_TITLE can_go_back=true />
            <div class="mob-content">{body}</div>
        </section>
    }
    .into_any()
}

/// One restore job's report (wireframe 27), with Open on restored files.
#[component]
pub fn RestoreReportScreen(id: Uuid) -> impl IntoView {
    let Some(store) = FilesStore::from_context() else {
        return ().into_any();
    };
    store.ensure_configs();
    let report: RwSignal<LoadState<DecryptedRestoreJobDetail>> = RwSignal::new(LoadState::Loading);
    let open_error = RwSignal::new(None::<String>);

    let load_report = move || {
        report.set(LoadState::Loading);
        spawn_local(async move {
            let result = tauri_invoke::<_, DecryptedRestoreJobDetailResponse>(
                "get_restore_job_detail",
                "request",
                GetRestoreJobDetailRequest { id },
            )
            .await
            .map(|r| r.job)
            .map_err(|e| report_load_error(e.user_message()));
            let _ = report.try_set(LoadState::from_result(result));
        });
    };
    load_report();

    let on_open = Callback::new(move |args: OpenRestoredFileArgs| {
        open_error.set(None);
        spawn_local(async move {
            if let Err(e) = tauri_invoke_with_args::<_, ()>("open_restored_file", &args).await {
                leptos::logging::warn!("open_restored_file failed: {}", e);
                let _ = open_error.try_set(Some(open_failed_message(containing_folder(
                    &args.destination_path,
                ))));
            }
        });
    });

    let body = move || match report.get() {
        LoadState::Loading => view! {
            <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-report-loading">
                <span class="mob-skeleton-line"></span>
            </div>
        }
        .into_any(),
        LoadState::Failed(message) => {
            view! { <FlowError message=message on_retry=Callback::new(move |_| load_report()) /> }
                .into_any()
        }
        LoadState::Ready(job) => {
            let (name, source) = store.configs.with(|c| {
                let list = c.ready().cloned().unwrap_or_default();
                let source = list
                    .iter()
                    .find(|cfg| cfg.config_id == job.backup_config_id)
                    .map(|cfg| cfg.source_directory.clone())
                    .unwrap_or_default();
                (folder_name(&list, job.backup_config_id), source)
            });
            let sentence = (job.error_message.is_some()
                || matches!(
                    job.status.as_str(),
                    "failed" | "interrupted" | "completed_with_errors"
                ))
            .then(|| report_error_summary(ReportKind::Restore, &job.status));
            view! {
                <div class="mob-card" data-testid="mobile-report-head">
                    <span class=pill_class(&job.status, false)>{display_job_status(&job.status)}</span>
                    <p class="mob-card-title">{name.clone()}</p>
                    {(!source.is_empty()).then(|| view! { <PathLabel path=source.clone() name=name /> })}
                    <p class="mob-hint">{when_line(job.started_at, job.completed_at)}</p>
                </div>
                {sentence.map(|s| view! { <p data-testid="mobile-report-sentence">{s}</p> })}
                <ReportSummary rows=restore_summary(&job) />
                {move || open_error.get().map(|m| view! { <FlowError message=m /> })}
                <ReportFiles heading=REPORT_RESTORED_FILES rows=restore_file_rows(&job, &source) on_open=on_open />
            }
            .into_any()
        }
    };

    view! {
        <section class="mob-screen" data-testid="mobile-restore-report">
            <ScreenHeader title=RESTORE_REPORT_TITLE can_go_back=true />
            <div class="mob-content">{body}</div>
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::backup_job::DecryptedBackupJobFileSummary;
    use api_types::restore_job::DecryptedRestoreJobFileSummary;
    use chrono::Utc;

    /// A finished backup job summary of `config`.
    fn summary(config: Uuid, status: &str) -> BackupJobSummary {
        BackupJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: config,
            status: status.into(),
            total_files: 142,
            original_bytes: 100 * 1024 * 1024,
            uploaded_bytes: 39 * 1024 * 1024,
            deduplicated_bytes: 0,
            started_at: Utc::now(),
            completed_at: Some(Utc::now()),
        }
    }

    /// A backup job detail with `files`.
    fn detail(
        status: &str,
        error: Option<&str>,
        files: Vec<DecryptedBackupJobFileSummary>,
    ) -> DecryptedBackupJobDetail {
        DecryptedBackupJobDetail {
            id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            status: status.into(),
            total_files: files.len() as i32,
            total_files_succeeded: files.iter().filter(|f| f.status == "completed").count() as i32,
            total_files_failed: files.iter().filter(|f| f.status == "failed").count() as i32,
            original_bytes: 10,
            uploaded_bytes: 5,
            deduplicated_bytes: 0,
            deduplicated_chunks: 0,
            error_message: error.map(str::to_string),
            started_at: Utc::now(),
            completed_at: Some(Utc::now()),
            files,
        }
    }

    /// A backup file with `status` and a reason.
    fn backup_file(
        path: &str,
        status: &str,
        reason: Option<&str>,
    ) -> DecryptedBackupJobFileSummary {
        DecryptedBackupJobFileSummary {
            file_path: path.into(),
            status: status.into(),
            error_message: reason.map(str::to_string),
            id: Uuid::now_v7(),
            original_size: 10,
            uploaded_size: 5,
            deduplicated_size: 0,
            total_chunks: 1,
            deduplicated_chunks: 0,
        }
    }

    /// A completed backup card reads like the wireframe: folder, files,
    /// stored, saved, and a green pill. A cancel is neutral and says
    /// "Cancelled", and a failed job has no "saved" part.
    #[test]
    fn backup_cards_follow_the_wireframe() {
        let bp = BackupProgress::default();
        let job = summary(Uuid::now_v7(), "completed");
        let card = backup_card(&job, &bp, "Documents", false, false);
        assert_eq!(card.status, "Completed");
        assert_eq!(card.pill_class, "mob-pill mob-pill-ok");
        assert!(
            card.detail
                .starts_with("Documents \u{b7} 142 files \u{b7} 39"),
            "{}",
            card.detail
        );
        assert!(card.detail.ends_with("61.0% saved"), "{}", card.detail);

        let failed = summary(Uuid::now_v7(), "failed");
        let card = backup_card(&failed, &bp, "Documents", true, false);
        assert_eq!(card.status, "Cancelled");
        assert_eq!(card.pill_class, "mob-pill mob-pill-neutral");
        assert!(!card.detail.contains("saved"), "{}", card.detail);
    }

    /// F-19: the running card of this phone's run counts files like the
    /// progress card ("1 of 1 file done"), never "1 / 1 files"; a one-file
    /// job that ended says "1 file".
    #[test]
    fn running_backup_card_counts_files_with_the_helper() {
        let config = Uuid::now_v7();
        let running = summary(config, "running");
        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(config),
            total_files: 1,
            completed_files: 1,
            ..BackupProgress::default()
        };
        let card = backup_card(&running, &bp, "Documents", false, false);
        assert!(
            card.detail
                .starts_with("Documents \u{b7} 1 of 1 file done \u{b7} "),
            "{}",
            card.detail
        );
        assert!(!card.detail.contains("files"), "{}", card.detail);

        let one = BackupJobSummary {
            total_files: 1,
            ..summary(config, "completed")
        };
        let card = backup_card(&one, &BackupProgress::default(), "Documents", false, false);
        assert!(
            card.detail.starts_with("Documents \u{b7} 1 file \u{b7} "),
            "{}",
            card.detail
        );
    }

    /// A restore card says how much was restored.
    #[test]
    fn restore_card_counts_restored_bytes() {
        let job = RestoreJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            overwrite_behavior: "skip".into(),
            destination_type: "local".into(),
            destination_storage_id: None,
            destination_prefix: None,
            status: "completed".into(),
            total_files: 1,
            original_bytes: 4,
            restored_bytes: 4,
            started_at: Utc::now(),
            completed_at: None,
        };
        let card = restore_card(&job, "Documents");
        assert_eq!(card.detail, "Documents \u{b7} 1 file \u{b7} 4 B restored");
        assert_eq!(card.status, "Completed");
    }

    /// Next stops on the last page; an unknown folder is named plainly.
    #[test]
    fn paging_and_unknown_folder() {
        assert!(has_next_page(1, 42));
        assert!(has_next_page(4, 42));
        assert!(!has_next_page(5, 42));
        assert!(!has_next_page(1, 10));
        assert_eq!(folder_name(&[], Uuid::now_v7()), REPORT_UNKNOWN_FOLDER);
    }

    /// The report sentence: a cancel uses the cancel sentence, a stored
    /// error the plain error summary, never the raw engine text.
    #[test]
    fn report_sentence_prefers_cancel_then_error() {
        use api_types::backup::BACKUP_CANCELLED_MESSAGE;
        let cancel = detail("failed", Some(BACKUP_CANCELLED_MESSAGE), Vec::new());
        assert_eq!(
            backup_report_sentence(&cancel, true, Some(3)).as_deref(),
            Some(BACKUP_CANCELLED_SUMMARY)
        );
        let failed = detail("failed", Some("io error 5"), Vec::new());
        assert_eq!(
            backup_report_sentence(&failed, true, None).as_deref(),
            Some("The backup stopped because of an error.")
        );
        // A completed newest run that skipped files gets the history sentence.
        let done = detail(
            "completed",
            None,
            vec![backup_file("/a/x", "completed", None)],
        );
        let sentence = backup_report_sentence(&done, true, Some(5)).unwrap_or_default();
        assert!(
            sentence.contains("4 other files were already backed up"),
            "{sentence}"
        );
        // An older run says nothing rather than a wrong number.
        assert_eq!(backup_report_sentence(&done, false, Some(5)), None);
    }

    /// Only failed files are listed on a backup report, with their reason.
    #[test]
    fn backup_report_lists_failed_files_with_reasons() {
        let job = detail(
            "completed_with_errors",
            None,
            vec![
                backup_file("/DCIM/IMG_1.HEIC", "completed", None),
                backup_file("/DCIM/IMG_2.HEIC", "failed", Some("Permission denied")),
            ],
        );
        let rows = backup_file_rows(&job);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "IMG_2.HEIC");
        assert_eq!(rows[0].detail, "Permission denied");
        assert!(rows[0].open.is_none());
        let summary = backup_summary(&job);
        assert!(
            summary
                .iter()
                .any(|(l, v)| *l == "Files failed" && v == "1")
        );
    }

    /// F-16 on the report: all 4 files failed (SFTP down), core stored
    /// "completed_with_errors". The phone pill says "Failed" in the error tone
    /// and the sentence is "Nothing was backed up. <reason> Your files are
    /// unchanged." instead of "The rest were saved.".
    #[test]
    fn report_of_a_run_that_saved_nothing_reads_as_failed() {
        let raw = "Network error: SFTP server not reachable: Connection refused (os error 61)";
        let files = (1..=4)
            .map(|i| backup_file(&format!("/DCIM/IMG_{i}.HEIC"), "failed", Some(raw)))
            .collect();
        let job = detail("completed_with_errors", None, files);
        let copy = report_nothing_saved(&job, NOTHING_SAVED_SEE_BELOW).expect("nothing saved");
        assert_eq!(copy.headline, "Backup failed");
        assert_eq!(
            backup_report_sentence(&job, true, Some(0)).as_deref(),
            Some(
                "Nothing was backed up. CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected. Your files are unchanged."
            )
        );
        let status = phone_job_status(&job.status, true);
        assert_eq!(backup_status_label(status, false), "Failed");
        assert_eq!(pill_class(status, false), "mob-pill mob-pill-error");

        // Mixed reasons: the sentence points at the list below.
        let mut mixed = job.clone();
        mixed.files[0].error_message = Some("Internal error: unexpected s3 error".into());
        assert_eq!(
            backup_report_sentence(&mixed, true, Some(0)).as_deref(),
            Some(
                "Nothing was backed up. The failed files below say why. Your files are unchanged."
            )
        );

        // One file saved: the usual "with errors" wording and warn pill.
        let mut partial = job.clone();
        partial.files[0] = backup_file("/DCIM/IMG_1.HEIC", "completed", None);
        partial.total_files_succeeded = 1;
        partial.total_files_failed = 3;
        assert_eq!(
            report_nothing_saved(&partial, NOTHING_SAVED_SEE_BELOW),
            None
        );
        assert_ne!(
            backup_report_sentence(&partial, true, Some(0)).as_deref(),
            backup_report_sentence(&job, true, Some(0)).as_deref()
        );
        assert_eq!(
            pill_class(phone_job_status(&partial.status, false), false),
            "mob-pill mob-pill-warn"
        );

        // A job that already failed (engine reason) keeps its own wording.
        let failed = detail("failed", Some("SFTP server not reachable"), vec![]);
        assert_eq!(report_nothing_saved(&failed, NOTHING_SAVED_SEE_BELOW), None);
    }

    /// The reports list: a row that saved nothing has the "Failed" pill and
    /// shows under the Failed filter; only completed-with-errors rows not
    /// known yet nor on their way are looked up.
    #[test]
    fn list_row_that_saved_nothing_is_failed() {
        let bp = BackupProgress::default();
        let job = summary(Uuid::now_v7(), "completed_with_errors");
        let card = backup_card(&job, &bp, "Documents", false, true);
        assert_eq!(card.status, "Failed");
        assert_eq!(card.pill_class, "mob-pill mob-pill-error");
        assert!(report_status_matches(
            phone_job_status(&job.status, true),
            ReportStatusFilter::Failed
        ));
        let card = backup_card(&job, &bp, "Documents", false, false);
        assert_eq!(card.status, "Completed with errors");
        // "completed" is never turned into "failed".
        assert_eq!(phone_job_status("completed", true), "completed");

        let known_job = summary(Uuid::now_v7(), "completed_with_errors");
        let flying_job = summary(Uuid::now_v7(), "completed_with_errors");
        let done = summary(Uuid::now_v7(), "completed");
        let known = HashMap::from([(known_job.id, true)]);
        let in_flight = std::collections::HashSet::from([flying_job.id]);
        assert_eq!(
            jobs_needing_nothing_saved_lookup(
                &[job.clone(), known_job, flying_job, done],
                &known,
                &in_flight
            ),
            vec![job.id]
        );
    }

    /// F-17: the SFTP server was down, so four files failed with the very same
    /// raw reason. The report groups them into one card with the plain words
    /// and keeps the raw text; a file with another reason gets its own card,
    /// and a cancel-interrupted file is left out as before.
    #[test]
    fn failed_files_with_the_same_reason_are_grouped() {
        let raw = "Network error: SFTP server not reachable: Connection refused (os error 61)";
        let job = detail(
            "completed_with_errors",
            None,
            vec![
                backup_file("/DCIM/IMG_1.HEIC", "failed", Some(raw)),
                backup_file("/DCIM/IMG_2.HEIC", "failed", Some(raw)),
                backup_file("/DCIM/IMG_3.HEIC", "completed", None),
                backup_file("/DCIM/IMG_4.HEIC", "failed", Some(raw)),
                backup_file(
                    "/Notes/a.txt",
                    "failed",
                    Some("Internal error: unexpected s3 error"),
                ),
                backup_file("/DCIM/IMG_5.HEIC", "failed", Some(raw)),
                backup_file("/DCIM/IMG_6.HEIC", "failed", Some(BACKUP_CANCELLED_MESSAGE)),
            ],
        );
        let groups = backup_failure_groups(&job);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].raw, raw, "the raw text is kept as core wrote it");
        assert_eq!(
            groups[0].plain,
            Some(crate::mobile::copy::FAILURE_UNREACHABLE_PLAIN)
        );
        assert_eq!(
            group_files_text(&groups[0].names),
            "4 files: IMG_1.HEIC, IMG_2.HEIC, IMG_4.HEIC and 1 more"
        );
        assert_eq!(groups[1].plain, None);
        assert_eq!(groups[1].names, ["a.txt"]);

        // The one-row-per-file fallback shows the plain words for a known
        // class and the raw text otherwise.
        let rows = backup_file_rows(&job);
        assert_eq!(rows.len(), 5);
        assert_eq!(
            rows[0].detail,
            crate::mobile::copy::FAILURE_UNREACHABLE_PLAIN
        );
        assert_eq!(rows[3].detail, "Internal error: unexpected s3 error");
    }

    /// Walkthrough bug: the cancelled report listed "<file> Cancelled by user"
    /// under "Failed files · 1" and counted it in "Files failed". A file the
    /// cancel only interrupted is neither listed nor counted; a file that really
    /// failed in the same run still is.
    #[test]
    fn cancel_interrupted_file_is_not_a_failure() {
        let mut job = detail(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE),
            vec![
                backup_file("/DCIM/IMG_1.HEIC", "completed", None),
                backup_file("/DCIM/IMG_2.HEIC", "failed", Some(BACKUP_CANCELLED_MESSAGE)),
            ],
        );
        job.total_files_failed = 1;
        assert!(backup_file_rows(&job).is_empty());
        assert_eq!(backup_files_failed(&job), 0);
        assert!(
            backup_summary(&job)
                .iter()
                .any(|(l, v)| *l == "Files failed" && v == "0")
        );

        // A real failure before the cancel stays a failure.
        job.files.push(backup_file(
            "/DCIM/IMG_3.HEIC",
            "failed",
            Some("Permission denied"),
        ));
        job.total_files_failed = 2;
        let rows = backup_file_rows(&job);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "IMG_3.HEIC");
        assert_eq!(backup_files_failed(&job), 1);
    }

    /// The count never goes below zero, even if the stored total is behind
    /// the file list.
    #[test]
    fn files_failed_never_goes_negative() {
        let job = detail(
            "failed",
            Some(BACKUP_CANCELLED_MESSAGE),
            vec![backup_file("/a", "failed", Some(BACKUP_CANCELLED_MESSAGE))],
        );
        assert_eq!(backup_files_failed(&job), 0);
    }

    /// Completed restored files get Open with the path the job wrote, or the
    /// desktop fallback for older reports; failed files show their reason.
    #[test]
    fn restore_rows_open_completed_files() {
        let file = |path: &str, status: &str, dest: Option<&str>, reason: Option<&str>| {
            DecryptedRestoreJobFileSummary {
                id: Uuid::now_v7(),
                file_path: path.into(),
                destination_path: dest.map(str::to_string),
                original_size: 1,
                restored_size: 1,
                total_chunks: 1,
                chunks_completed: 1,
                status: status.into(),
                error_message: reason.map(str::to_string),
            }
        };
        let job = DecryptedRestoreJobDetail {
            id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            overwrite_behavior: "skip".into(),
            destination_type: "configured_storage".into(),
            destination_storage_id: None,
            destination_prefix: Some("/restore".into()),
            status: "completed_with_errors".into(),
            total_files: 3,
            total_files_succeeded: 2,
            total_files_failed: 1,
            original_bytes: 3,
            restored_bytes: 2,
            error_message: None,
            started_at: Utc::now(),
            completed_at: None,
            files: vec![
                file("/src/a.pdf", "completed", Some("/dl/a.pdf"), None),
                file("/src/sub/b.pdf", "completed", None, None),
                file("/src/c.pdf", "failed", None, Some("No space left")),
            ],
        };
        let rows = restore_file_rows(&job, "/src");
        assert_eq!(
            rows[0].open.as_ref().map(|o| o.destination_path.as_str()),
            Some("/dl/a.pdf")
        );
        assert_eq!(
            rows[1].open.as_ref().map(|o| o.destination_path.as_str()),
            Some("/restore/sub/b.pdf")
        );
        assert!(rows[2].open.is_none());
        assert_eq!(rows[2].detail, "No space left");
        assert!(restore_summary(&job).iter().any(|(l, _)| *l == "Restored"));
    }
}
