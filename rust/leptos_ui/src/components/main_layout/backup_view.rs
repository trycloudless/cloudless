use std::collections::HashMap;

use super::backup_folder_model::*;
use super::backup_outcome_panel::start_backup;
use super::backup_progress_card::{LiveBackupProgressCard, LiveBackupProgressStrip};
use super::backup_report_model::*;
use super::report_file_sort::{FileOrder, FileSortKey, sort_files};
use super::report_history::{
    REPORT_FILES_TITLE, RunHistoryInput, is_newest_job_of_config, protected_files_label,
    run_history_sentence,
};
use crate::components::common::{
    file_basename, format_local_date, format_local_datetime, format_local_datetime_compact,
    format_local_datetime_sec, storage_type_icon, tauri_invoke, tauri_invoke_no_args,
    tauri_invoke_with_args,
};
use crate::components::device_card::{device_label, folder_device, replaced_on_text};
use crate::state::*;
use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::backup_job::{
    BackupJobSummary, DecryptedBackupJobDetail, DecryptedBackupJobDetailResponse,
    GetBackupJobDetailRequest, ListBackupJobsRequest, ListBackupJobsResponse, display_file_status,
    display_job_status,
};
use api_types::file_filter::is_system_file;
use api_types::local_device::{DeviceSummary, ListAllDevicesResponse, RETIRED_DEVICE_MESSAGE};
use api_types::restore_job::{
    DecryptedRestoreJobDetail, DecryptedRestoreJobDetailResponse, GetRestoreJobDetailRequest,
    ListRestoreJobsRequest, ListRestoreJobsResponse, RestoreJobSummary,
};
use leptos::prelude::*;
use shared_ui::display::{ErrorAlert, LoadError};
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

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
    use std::collections::HashSet;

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
}
