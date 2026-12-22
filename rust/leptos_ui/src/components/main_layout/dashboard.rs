use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;

use api_types::backup_job::{BackupJobSummary, GetLatestBackupJobResponse, display_job_status};
use api_types::dashboard::GetDashboardStatsResponse;
use api_types::local_device::RETIRED_DEVICE_MESSAGE;
use api_types::restore_job::{GetLatestRestoreJobResponse, RestoreJobSummary};
use chrono::{DateTime, Utc};
use leptos::prelude::*;
use shared_ui::display::{ErrorAlert, LoadError};
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::backup_outcome_panel::start_backup;
use super::backup_progress_card::LiveBackupProgressCard;
use super::backup_view::{known_cancelled, lookup_cancelled};
use super::dashboard_status::*;
use super::interrupted_restore_banner::InterruptedRestoreBanner;
use crate::components::common::{
    abbrev_home_path, format_local_datetime, format_local_datetime_compact,
    format_local_datetime_sec, format_relative_time, tauri_invoke_no_args, use_ticking_now,
};
use crate::components::main_layout::security_summary::SecurityStatusSummary;
use crate::state::IsUnlockedSignal;
use crate::state::*;

// ── Main Dashboard ─────────────────────────────────────────────────

#[component]
pub fn Dashboard() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();

    // Fetch latest backup job once, share with ProtectionStatusBar and RecentActivitySection
    // Latest backup job for Recent Activity. A failed load is kept as `Failed` so the
    // section shows the error instead of "No activity yet".
    let latest_backup: RwSignal<LoadState<Option<BackupJobSummary>>> =
        RwSignal::new(LoadState::Loading);
    let load_latest_backup = move || {
        latest_backup.set(LoadState::Loading);
        spawn_local(async move {
            let result =
                tauri_invoke_no_args::<GetLatestBackupJobResponse>("get_latest_backup_job").await;
            let _ = latest_backup.try_set(LoadState::from_result(
                result
                    .map(|resp| resp.job)
                    .map_err(|e| format!("Couldn't load recent activity. {}", e.user_message())),
            ));
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load_latest_backup();
    });

    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Dashboard"</h2>
            <p class="text-text-secondary mb-6 md:mb-8 text-sm md:text-base">"Your backup status at a glance"</p>

            // 1. Security Status Summary (Level 1)
            <SecurityStatusSummary />

            // 2. Protection Status bar
            <ProtectionStatusBar session=session />

            // 3. Live progress panels (shown only when running)
            <BackupProgressWidget />
            <InterruptedRestoreBanner />
            <RestoreProgressWidget />

            // 4. Primary CTA — Quick Actions (Level 1)
            <QuickActionsWidget session=session />

            // 5. Stats row (Level 2)
            <StatsRow />

            // 6. Recent Activity (Level 2)
            <RecentActivitySection
                latest_backup=latest_backup
                on_retry_backup=Callback::new(move |_| load_latest_backup())
            />

            // 7. Device info (Level 3)
            <LocalDeviceWidget session=session />
        </div>
    }
}

// ── Protection Status Bar ──────────────────────────────────────────

/// "Last successful backup: 5 minutes ago" line, with the full date as a tooltip.
fn last_ok_line(last_ok: Option<DateTime<Utc>>) -> impl IntoView {
    let (text, title) = match last_ok {
        Some(at) => (
            format!("Last successful backup: {}", format_relative_time(&at)),
            format_local_datetime(&at),
        ),
        None => ("No successful backup yet".to_string(), String::new()),
    };
    view! { <span class="text-xs text-text-secondary" title=title>{text}</span> }
}

#[component]
fn ProtectionStatusBar(session: ReadSignal<SessionInfo>) -> impl IntoView {
    let Some(is_unlocked) = use_context::<IsUnlockedSignal>() else {
        leptos::logging::error!("ProtectionStatusBar rendered without IsUnlockedSignal context");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("ProtectionStatusBar rendered without PhaseSignal context");
        return ().into_any();
    };
    // UX-NAV-01: "Add folder" goes to Settings > Backups with the wizard open.
    let add_folder = AddFolderNav::from_context();
    let inputs: RwSignal<LoadState<ProtectionInputs>> = RwSignal::new(LoadState::Loading);

    // Load configs, then as many pages of jobs as needed to find each active
    // folder's latest job (bounded). Any failure shows the error, never a
    // made-up "protected" or "not set up" state.
    let load = move || {
        inputs.set(LoadState::Loading);
        let device_id = session.get_untracked().physical_device_id;
        spawn_local(async move {
            let result = async {
                let configs = tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                    "list_all_backup_configs",
                )
                .await?;
                let active = active_config_ids(&configs, &device_id);
                let (jobs, complete) = load_protection_jobs(&active).await?;
                Ok::<_, crate::components::common::TauriClientError>((configs, jobs, complete))
            }
            .await
            .map_err(|e| format!("Couldn't check your backup status. {}", e.user_message()));
            let _ = inputs.try_set(LoadState::from_result(result));
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load();
    });

    // Reload when a backup finishes so the bar never shows a stale state.
    let Some((backup_progress, _)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!(
            "ProtectionStatusBar rendered without BackupProgressSignal context"
        );
        return ().into_any();
    };
    let was_running = RwSignal::new(false);
    Effect::new(move || {
        let running = backup_progress.get().is_running;
        if was_running.get_untracked() && !running {
            load();
        }
        was_running.set(running);
    });

    // REP-2: is the single failed latest job a cancel? Asked once per job id
    // (cached for the session with the Reports list's answers). Until the
    // answer arrives the banner keeps today's text, then swaps at most once.
    let latest_cancel: RwSignal<Option<(Uuid, bool)>> = RwSignal::new(None);
    Effect::new(move || {
        let LoadState::Ready((configs, jobs, _)) = inputs.get() else {
            return;
        };
        let device_id = session.get_untracked().physical_device_id;
        let Some(id) = sole_failed_latest_job(&configs, &device_id, &jobs) else {
            return;
        };
        if latest_cancel
            .get_untracked()
            .is_some_and(|(known, _)| known == id)
        {
            return;
        }
        if let Some(cancelled) = known_cancelled(id) {
            latest_cancel.set(Some((id, cancelled)));
            return;
        }
        spawn_local(async move {
            if let Some(cancelled) = lookup_cancelled(id).await {
                let _ = latest_cancel.try_set(Some((id, cancelled)));
            }
        });
    });

    let shield = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>"#;
    let shield_ok = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/><polyline points="9 12 11 14 15 10"/></svg>"#;

    (move || {
        let (configs, jobs, history_complete) = match inputs.get() {
            LoadState::Loading => return ().into_any(),
            LoadState::Failed(message) => {
                return view! {
                    <div class="mb-6">
                        <LoadError message=message on_retry=Callback::new(move |_| load()) />
                    </div>
                }
                .into_any();
            }
            LoadState::Ready(inputs) => inputs,
        };
        let device_id = session.get().physical_device_id.clone();

        match protection_status(&configs, &device_id, &jobs, history_complete) {
            ProtectionStatus::NotSetUp => view! {
                <div class="flex items-start gap-3 px-4 py-3 rounded-xl border border-primary-glow bg-primary-tint mb-6">
                    <span class="text-primary mt-0.5 flex-shrink-0" inner_html=shield></span>
                    <div class="flex-1">
                        <p class="text-sm font-medium text-text-primary">"This device isn't protected yet"</p>
                        <p class="text-xs text-text-secondary mt-0.5">"Choose a folder to protect to start backing up this device."</p>
                    </div>
                    <button
                        type="button"
                        class="text-xs font-medium text-primary hover:text-primary-hover underline"
                        on:click=move |_| go_to_add_folder(add_folder, set_phase)
                    >
                        "Choose a folder to protect"
                    </button>
                </div>
            }.into_any(),
            ProtectionStatus::NeverBackedUp => view! {
                <div class="flex items-start gap-3 px-4 py-3 rounded-xl border border-primary-glow bg-primary-tint mb-6">
                    <span class="text-primary mt-0.5 flex-shrink-0" inner_html=shield></span>
                    <div>
                        <p class="text-sm font-medium text-text-primary">"Your first backup is ready to start"</p>
                        <p class="text-xs text-text-secondary mt-0.5">"Setup is complete. Start your first backup to protect files on this device."</p>
                    </div>
                </div>
            }.into_any(),
            ProtectionStatus::Unknown { unresolved } => view! {
                <div role="status" class="flex items-start gap-3 px-4 py-3 rounded-xl border border-warning-border bg-warning-tint mb-6">
                    <span class="text-warning mt-0.5 flex-shrink-0" inner_html=shield></span>
                    <div class="flex-1">
                        <p class="text-sm font-medium text-text-primary">{unknown_headline(unresolved)}</p>
                        <p class="text-xs text-text-secondary mt-0.5">"Their latest backup is older than the history the dashboard checks. Open Backup History to see it."</p>
                    </div>
                    <button
                        type="button"
                        class="text-xs font-medium text-warning underline"
                        on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                    >
                        "Backup History"
                    </button>
                </div>
            }.into_any(),
            ProtectionStatus::Running { last_ok } => view! {
                <div role="status" class="flex flex-col gap-1.5 px-4 py-2.5 rounded-xl border border-border bg-surface mb-6">
                    <div class="flex items-center gap-2">
                        <span class="text-primary" inner_html=shield></span>
                        <span class="text-sm text-text-primary">"Backup in progress"</span>
                    </div>
                    <div class="ml-6">{last_ok_line(last_ok)}</div>
                </div>
            }.into_any(),
            ProtectionStatus::Healthy { last_ok } => view! {
                <div class="flex flex-col gap-1.5 px-4 py-2.5 rounded-xl border border-success-tint bg-success-tint mb-6">
                    <div class="flex items-center gap-2">
                        <span class="text-success" inner_html=shield_ok></span>
                        <span class="text-sm text-success">"This device is protected"</span>
                    </div>
                    <div class="ml-6">{last_ok_line(Some(last_ok))}</div>
                </div>
            }.into_any(),
            ProtectionStatus::Attention { last_ok, latest_failed } => {
                let sole = sole_failed_latest_job(&configs, &device_id, &jobs);
                let cancelled = match (sole, latest_cancel.get()) {
                    (Some(id), Some((known, answer))) if known == id => Some(answer),
                    _ => None,
                };
                let (headline, neutral) = attention_headline(latest_failed, cancelled);
                if neutral {
                    return view! {
                        <div role="status" class="flex flex-col gap-1.5 px-4 py-2.5 rounded-xl border border-border bg-surface mb-6" data-testid="dashboard-backup-cancelled">
                            <div class="flex items-center gap-2">
                                <span class="text-text-secondary" inner_html=shield></span>
                                <span class="text-sm text-text-primary">{headline}</span>
                                <button
                                    type="button"
                                    class="ml-auto text-xs font-medium text-text-secondary underline"
                                    on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                                >
                                    "View report"
                                </button>
                            </div>
                            <div class="ml-6">{last_ok_line(last_ok)}</div>
                        </div>
                    }.into_any();
                }
                view! {
                    <div role="alert" class="flex flex-col gap-1.5 px-4 py-2.5 rounded-xl border border-warning-border bg-warning-tint mb-6">
                        <div class="flex items-center gap-2">
                            <span class="text-warning" inner_html=shield></span>
                            <span class="text-sm font-medium text-warning">{headline}</span>
                            <button
                                type="button"
                                class="ml-auto text-xs font-medium text-warning underline"
                                on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                            >
                                "View report"
                            </button>
                        </div>
                        <div class="ml-6">{last_ok_line(last_ok)}</div>
                    </div>
                }.into_any()
            }
        }
    })
    .into_any()
}

// ── Stats Row ──────────────────────────────────────────────────────

#[component]
fn StatsRow() -> impl IntoView {
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let (stats, set_stats) = signal(Option::<GetDashboardStatsResponse>::None);
    let (loading, set_loading) = signal(true);
    // Why the stats failed to load, shown instead of "--" placeholders.
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let load = move || {
        set_loading.set(true);
        set_load_error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<GetDashboardStatsResponse>("get_dashboard_stats").await {
                Ok(resp) => {
                    let _ = set_stats.try_set(Some(resp));
                }
                Err(e) => {
                    leptos::logging::warn!("Failed to fetch dashboard stats: {}", e);
                    let _ = set_load_error.try_set(Some(format!(
                        "Couldn't load your backup stats. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load();
    });

    move || {
        if let Some(message) = load_error.get() {
            return view! {
                <div class="mb-6">
                    <LoadError message=message on_retry=Callback::new(move |_| load()) />
                </div>
            }
            .into_any();
        }
        if loading.get() {
            return view! {
                <div class="grid grid-cols-2 md:grid-cols-4 gap-3 mb-6 min-h-[120px]">
                    {(0..4).map(|_| view! {
                        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-4 animate-pulse">
                            <div class="h-4 bg-bg rounded w-1/2 mb-2"></div>
                            <div class="h-6 bg-bg rounded w-3/4"></div>
                        </div>
                    }).collect_view()}
                </div>
            }.into_any();
        }

        match stats.get() {
            None => view! {
                <div class="grid grid-cols-2 md:grid-cols-4 gap-3 mb-6">
                    <StatCard icon=ICON_SHIELD label="Files Protected" value="--".to_string() color="text-primary" />
                    <StatCard icon=ICON_DATABASE label="Storage Used" value="--".to_string() color="text-info" />
                    <StatCard icon=ICON_SAVINGS label="Space Saved" value="--".to_string() color="text-success" />
                    <StatCard icon=ICON_CONFIGS label="Active Configs" value="--".to_string() color="text-accent" />
                </div>
            }.into_any(),
            Some(s) => {
                let files_val = if s.total_files_protected == 0 {
                    "0 files protected".to_string()
                } else {
                    s.total_files_protected.to_string()
                };

                let storage_val = if s.total_uploaded_bytes == 0 {
                    "Not available yet".to_string()
                } else {
                    format_bytes(s.total_uploaded_bytes as u64)
                };

                let savings_val = if s.total_original_bytes > 0 {
                    let saved = s.total_original_bytes - s.total_uploaded_bytes;
                    let pct = (saved as f64 / s.total_original_bytes as f64 * 100.0).max(0.0);
                    format!("{:.1}%", pct)
                } else {
                    "Not available yet".to_string()
                };

                view! {
                    <div class="grid grid-cols-2 md:grid-cols-4 gap-3 mb-6">
                        <StatCard icon=ICON_SHIELD label="Files Protected" value=files_val color="text-primary" />
                        <StatCard icon=ICON_DATABASE label="Storage Used" value=storage_val color="text-info" />
                        <StatCard icon=ICON_SAVINGS label="Space Saved" value=savings_val color="text-success" />
                        <StatCard icon=ICON_CONFIGS label="Active Configs" value=s.active_backup_configs.to_string() color="text-accent" />
                    </div>
                }.into_any()
            }
        }
    }
}

#[component]
fn StatCard(
    icon: &'static str,
    label: &'static str,
    value: String,
    color: &'static str,
) -> impl IntoView {
    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-4">
            <div class="flex items-center gap-2 mb-2">
                <div class={format!("w-8 h-8 rounded-lg bg-primary-tint flex items-center justify-center {}", color)}
                    inner_html=icon
                ></div>
            </div>
            <div class="text-xl md:text-2xl font-bold">{value}</div>
            <div class="text-xs text-text-secondary mt-0.5">{label}</div>
        </div>
    }
}

// ── Backup Progress Widget ─────────────────────────────────────────

/// Dashboard placement of the shared live backup card. It has its own config
/// list, filled by the card when a backup starts, to name the running backup.
#[component]
fn BackupProgressWidget() -> impl IntoView {
    let configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>> = RwSignal::new(Vec::new());
    view! {
        <LiveBackupProgressCard
            configs=configs
            card_class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-4 md:p-6 mb-6"
        />
    }
}

// ── Restore Progress Widget ────────────────────────────────────────

/// What the dashboard restore card shows, from the structured restore outcome
/// (never from the phase text).
#[derive(Debug, Clone, PartialEq, Eq)]
enum RestoreCard {
    /// Nothing to show: idle, or the result was dismissed.
    Hidden,
    /// A restore is running.
    Running,
    /// The last restore finished.
    Succeeded,
    /// Stopped by an integrity error; retrying won't help.
    Failed { reason: String },
    /// Cancelled or interrupted (network, storage, sign-in): the job can be
    /// resumed from Files. `reason` is `None` for a cancel.
    Resumable { reason: Option<String> },
}

/// Decide the restore card from the progress state at `now`. Pure so it is
/// unit-tested.
///
/// A successful restore's card goes away on its own once the user has opened
/// the Files page (its banner showed the result there) or after
/// [`RESTORE_SUCCESS_TTL_MINUTES`], whichever comes first (UX-RUN-1 #8: it used
/// to stay for hours). Failed, interrupted and cancelled restores stay: they
/// need the user.
fn restore_card(rp: &RestoreProgress, now: DateTime<Utc>) -> RestoreCard {
    if rp.is_running {
        return RestoreCard::Running;
    }
    match &rp.outcome {
        None => RestoreCard::Hidden,
        Some(RestoreOutcome::Succeeded) if rp.seen_on_files || rp.success_expired(now) => {
            RestoreCard::Hidden
        }
        Some(RestoreOutcome::Succeeded) => RestoreCard::Succeeded,
        Some(RestoreOutcome::Failed(reason)) => RestoreCard::Failed {
            reason: reason.clone(),
        },
        Some(outcome @ (RestoreOutcome::Interrupted(_) | RestoreOutcome::Cancelled)) => {
            RestoreCard::Resumable {
                reason: outcome.reason().map(str::to_string),
            }
        }
    }
}

/// Whether a stop reason means the storage sign-in expired (the restore can
/// resume once the storage is reconnected in Settings).
fn is_auth_expired(reason: &str) -> bool {
    reason.contains("Auth token expired")
}

#[component]
fn RestoreProgressWidget() -> impl IntoView {
    let Some((restore_progress, _)) = use_context::<RestoreProgressSignal>() else {
        leptos::logging::error!("RestoreProgressWidget rendered without RestoreProgressSignal");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("RestoreProgressWidget rendered without PhaseSignal");
        return ().into_any();
    };
    let Some((_, set_settings_tab)) = use_context::<SettingsTabSignal>() else {
        leptos::logging::error!("RestoreProgressWidget rendered without SettingsTabSignal");
        return ().into_any();
    };
    let restore_icon = r#"<svg class="w-5 h-5" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true"><path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4" /></svg>"#;
    let reconnect = move |_| {
        set_settings_tab.set("infrastructure");
        set_phase.set(AppPhase::Main(MainView::Settings));
    };
    let go_to_files = move |_| set_phase.set(AppPhase::Main(MainView::Files));
    let link_class = "text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors";
    // Ticks so "Finished N minutes ago" stays true and an old success goes away.
    let now = use_ticking_now(std::time::Duration::from_secs(30));

    (move || {
        let rp = restore_progress.get();
        let now = now.get();
        let card = restore_card(&rp, now);
        let neutral = "glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-4 md:p-6 mb-6";
        match card {
            RestoreCard::Hidden => ().into_any(),
            RestoreCard::Failed { reason } => view! {
                <div role="alert" class="glass bg-error-tint border border-error-border shadow-elevation-1 rounded-2xl p-4 md:p-6 mb-6">
                    <div class="flex items-center gap-2 mb-2">
                        <span class="text-error" inner_html=restore_icon></span>
                        <span class="font-semibold text-error">"Restore failed"</span>
                    </div>
                    <p class="text-sm text-text-primary">{reason}</p>
                    <p class="text-xs text-text-secondary mt-1">
                        {format!("{} of {} files were restored before it stopped.", rp.completed_files, rp.total_files)}
                    </p>
                </div>
            }.into_any(),
            RestoreCard::Resumable { reason } => {
                let auth = reason.as_deref().is_some_and(is_auth_expired);
                let headline = if reason.is_some() {
                    "Restore interrupted — resume it from Files"
                } else {
                    "Restore cancelled — resume it from Files"
                };
                view! {
                    <div role="status" class="glass bg-warning-tint border border-warning-border shadow-elevation-1 rounded-2xl p-4 md:p-6 mb-6">
                        <div class="flex items-center gap-2 mb-2">
                            <span class="text-warning" inner_html=restore_icon></span>
                            <span class="font-semibold text-warning">{headline}</span>
                        </div>
                        {reason.map(|r| view! { <p class="text-sm text-text-primary">{r}</p> })}
                        <p class="text-xs text-text-secondary mt-1">
                            {format!("{} of {} files were restored. The rest are kept for Resume.", rp.completed_files, rp.total_files)}
                        </p>
                        <div class="flex flex-wrap gap-2 mt-3">
                            {if auth {
                                view! {
                                    <button type="button" class=link_class on:click=reconnect>
                                        "Reconnect Storage"
                                    </button>
                                }.into_any()
                            } else {
                                view! {
                                    <button type="button" class=link_class on:click=go_to_files>
                                        "Go to Files"
                                    </button>
                                }.into_any()
                            }}
                        </div>
                    </div>
                }.into_any()
            }
            RestoreCard::Running | RestoreCard::Succeeded => {
                let running = card == RestoreCard::Running;
                let overall_pct = rp.overall_percent();
                let file_pct = if rp.current_file_size > 0 {
                    (rp.current_file_restored as f64 / rp.current_file_size as f64 * 100.0).min(100.0)
                } else {
                    0.0
                };
                let title = if running {
                    format!("Restore: {}", rp.phase)
                } else {
                    "Restore completed".to_string()
                };
                let finished_ago = rp.finished_ago_text(now);
                view! {
                    <div class=neutral>
                        <div class="flex items-center justify-between mb-4">
                            <div class="flex items-center gap-2">
                                <span class="text-accent" inner_html=restore_icon></span>
                                <span role="status" class="font-semibold">{title}</span>
                            </div>
                            <span class="text-sm text-text-secondary">
                                {rp.known_file_count_text()}
                            </span>
                        </div>
                        <div class="mb-4">
                            <div class="text-xs text-text-secondary mb-1">"Overall"</div>
                            <shared_ui::display::ProgressBar value=overall_pct label="Restore progress" />
                        </div>
                        {(running && !rp.current_file.is_empty()).then(|| view! {
                            <div>
                                <div class="text-xs text-text-secondary mb-1 truncate">{rp.current_file.clone()}</div>
                                <shared_ui::display::ProgressBar value=file_pct label="Current file progress" height_class="h-2" fill_class="bg-accent transition-all duration-300" />
                            </div>
                        })}
                        <div class="flex flex-wrap gap-4 md:gap-6 mt-4 text-xs md:text-sm text-text-secondary">
                            <span>{format!("{} restored", format_bytes(rp.restored_bytes))}</span>
                            <span>{format!("{} total", format_bytes(rp.total_bytes))}</span>
                            {finished_ago.map(|text| view! { <span data-testid="restore-finished-ago">{text}</span> })}
                        </div>
                    </div>
                }.into_any()
            }
        }
    })
    .into_any()
}

// ── Quick Actions (Primary CTA) ────────────────────────────────────

#[component]
fn QuickActionsWidget(session: ReadSignal<SessionInfo>) -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    // UX-NAV-01: "Add folder" goes to Settings > Backups with the wizard open.
    let add_folder = AddFolderNav::from_context();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>> = RwSignal::new(Vec::new());
    let loading: RwSignal<bool> = RwSignal::new(true);
    // Why the configs failed to load; shown instead of "Set up your first backup".
    let load_error: RwSignal<Option<String>> = RwSignal::new(None);

    let load = move || {
        loading.set(true);
        load_error.set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                "list_all_backup_configs",
            )
            .await
            {
                Ok(resp) => {
                    let _ = configs.try_set(resp);
                }
                Err(e) => {
                    leptos::logging::warn!("Dashboard: failed to load configs: {}", e);
                    let _ = load_error.try_set(Some(format!(
                        "Couldn't load your backups. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = loading.try_set(false);
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load();
    });

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-5 mb-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-accent-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-accent" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2"
                            d="M13 10V3L4 14h7v7l9-11h-7z" />
                    </svg>
                </div>
                <div>
                    <div class="text-text-secondary text-xs uppercase tracking-wider">"Quick Actions"</div>
                    <div class="text-lg font-semibold">"Start Backup"</div>
                </div>
            </div>

            {move || {
                if loading.get() {
                    return view! {
                        <div class="text-sm text-text-secondary">"Loading configs..."</div>
                    }.into_any();
                }
                if let Some(message) = load_error.get() {
                    return view! {
                        <LoadError message=message on_retry=Callback::new(move |_| load()) />
                    }.into_any();
                }

                // DEV-1: a replaced computer can't back up; say so instead of
                // offering to set up a first backup.
                if session.get().restore_only {
                    return view! {
                        <p class="text-sm text-text-secondary" data-testid="quick-backup-restore-only">
                            {RETIRED_DEVICE_MESSAGE}
                        </p>
                    }.into_any();
                }

                let physical_device_id = session.get().physical_device_id.clone();
                let current_configs: Vec<_> = configs.get().into_iter()
                    .filter(|c| c.is_active && c.physical_device_id.as_deref() == Some(&physical_device_id))
                    .collect();

                if current_configs.is_empty() {
                    let navigate_to_settings = move |_: leptos::ev::MouseEvent| {
                        go_to_add_folder(add_folder, set_phase);
                    };
                    return view! {
                        <div class="text-center py-2">
                            <p class="text-sm text-text-secondary mb-3">
                                "Set up your first backup configuration to get started."
                            </p>
                            <button
                                class="px-5 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                on:click=navigate_to_settings
                            >
                                "Go to Settings"
                            </button>
                        </div>
                    }.into_any();
                }

                view! {
                    <div class="space-y-2">
                        {current_configs.into_iter().map(|cfg| {
                            view! { <QuickBackupButton config=cfg /> }
                        }).collect_view()}
                    </div>
                    <div class="mt-3 text-center">
                        <button
                            class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                            on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                        >
                            "Backup History"
                        </button>
                    </div>
                }.into_any()
            }}
        </div>
    }
}

#[component]
fn QuickBackupButton(config: DecryptedBackupConfigWithRemoteStorage) -> impl IntoView {
    let Some((backup_progress, set_backup_progress)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("QuickBackupButton rendered without BackupProgressSignal");
        return ().into_any();
    };
    let (error, set_error) = signal(Option::<String>::None);
    let (btn_loading, set_btn_loading) = signal(false);

    let config_id = config.config_id;
    let display_name = config.display_name.clone();
    let source_dir = config.source_directory.clone();

    let on_start = move |ev: leptos::ev::MouseEvent| {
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

    view! {
        <div class="flex items-center gap-3 p-3 bg-bg/30 border border-border rounded-xl">
            <div class="flex-1 min-w-0">
                <div class="text-sm font-medium truncate">{display_name}</div>
                <div class="text-xs text-text-secondary truncate" title=source_dir.clone()>{abbrev_home_path(&source_dir)}</div>
            </div>
            <button
                class="flex-shrink-0 btn-gradient text-white px-4 md:px-6 py-2 rounded-lg font-medium text-xs md:text-sm shadow-lg shadow-primary-tint disabled:opacity-50 disabled:cursor-not-allowed transition-all"
                data-testid="quick-backup-button"
                disabled=move || btn_loading.try_get().unwrap_or(false) || backup_progress.get().is_running
                on:click=on_start
            >
                {move || {
                    let bp = backup_progress.get();
                    // Only show "Running..." on the button whose config is actively running,
                    // not on every button just because *some* backup is in progress.
                    if bp.is_running && bp.active_config_id == Some(config_id) {
                        "Running..."
                    } else if btn_loading.try_get().unwrap_or(false) {
                        "Starting..."
                    } else {
                        "Backup"
                    }
                }}
            </button>
        </div>
        {move || error.get().map(|e| view! { <ErrorAlert message=e class="mt-1" /> })}
    }
    .into_any()
}

// ── Recent Activity ────────────────────────────────────────────────

#[component]
fn RecentActivitySection(
    latest_backup: RwSignal<LoadState<Option<BackupJobSummary>>>,
    /// Reload the latest backup job after a failure.
    on_retry_backup: Callback<()>,
) -> impl IntoView {
    let (_, set_phase) = use_context::<PhaseSignal>().unwrap();
    let is_unlocked = use_context::<IsUnlockedSignal>().unwrap();
    let latest_restore: RwSignal<LoadState<Option<RestoreJobSummary>>> =
        RwSignal::new(LoadState::Loading);

    let load_restore = move || {
        latest_restore.set(LoadState::Loading);
        spawn_local(async move {
            let result =
                tauri_invoke_no_args::<GetLatestRestoreJobResponse>("get_latest_restore_job").await;
            let _ = latest_restore.try_set(LoadState::from_result(
                result
                    .map(|resp| resp.job)
                    .map_err(|e| format!("Couldn't load recent activity. {}", e.user_message())),
            ));
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load_restore();
    });
    // Retry reloads whichever of the two failed.
    let retry = Callback::new(move |_: ()| {
        if latest_backup.get_untracked().error().is_some() {
            on_retry_backup.run(());
        }
        if latest_restore.get_untracked().error().is_some() {
            load_restore();
        }
    });
    let loading = move || latest_backup.get().is_loading() || latest_restore.get().is_loading();

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-5 mb-6">
            <div class="flex items-center justify-between mb-4">
                <h3 class="text-sm font-semibold uppercase tracking-wider text-text-secondary">"Recent Activity"</h3>
                <button
                    class="text-xs text-text-secondary hover:text-primary-light transition-colors"
                    on:click=move |_| set_phase.set(AppPhase::Main(MainView::BackupReports))
                >
                    "View All →"
                </button>
            </div>

            {move || {
                if loading() {
                    return view! {
                        <div class="space-y-3 min-h-[80px]">
                            {(0..2).map(|_| view! {
                                <div class="flex items-center gap-3 animate-pulse">
                                    <div class="w-8 h-8 rounded-lg bg-bg"></div>
                                    <div class="flex-1">
                                        <div class="h-4 bg-bg rounded w-1/3 mb-1"></div>
                                        <div class="h-3 bg-bg rounded w-1/2"></div>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }

                let (backup, restore) = match (latest_backup.get(), latest_restore.get()) {
                    (LoadState::Ready(b), LoadState::Ready(r)) => (b, r),
                    (backup, restore) => {
                        let message = backup
                            .error()
                            .or(restore.error())
                            .unwrap_or("Couldn't load recent activity.")
                            .to_string();
                        return view! { <LoadError message=message on_retry=retry /> }.into_any();
                    }
                };

                if backup.is_none() && restore.is_none() {
                    return view! {
                        <div class="text-sm text-text-secondary text-center py-4">
                            "No activity yet. Run your first backup to see it here."
                        </div>
                    }.into_any();
                }

                view! {
                    <div class="space-y-3">
                        {backup.map(|j| {
                            let status_class = match j.status.as_str() {
                                "completed" => "text-success",
                                "failed" => "text-error",
                                _ => "text-warning",
                            };
                            let icon_bg = match j.status.as_str() {
                                "completed" => "bg-success-tint",
                                "failed" => "bg-error-tint",
                                _ => "bg-warning-tint",
                            };
                            view! {
                                <div class="flex items-center gap-3">
                                    <div class={format!("w-8 h-8 rounded-lg flex items-center justify-center {}", icon_bg)}>
                                        <svg class={format!("w-4 h-4 {}", status_class)} fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                            <polyline points="16 16 12 12 8 16"/>
                                            <line x1="12" y1="12" x2="12" y2="21"/>
                                            <path d="M20.39 18.39A5 5 0 0018 9h-1.26A8 8 0 103 16.3"/>
                                        </svg>
                                    </div>
                                    <div class="flex-1 min-w-0">
                                        <div class="flex items-center gap-2 text-sm">
                                            <span class="font-medium">{format!("Backup: {}", display_job_status(&j.status))}</span>
                                            <span class="text-text-secondary">"·"</span>
                                            <span class="text-text-secondary">{format!("{} files · {} uploaded", j.total_files, format_bytes(j.uploaded_bytes as u64))}</span>
                                        </div>
                                        <div class="text-xs text-text-secondary" title=format_local_datetime_sec(&j.started_at) data-testid="dashboard-recent-date">{format_local_datetime_compact(&j.started_at)}</div>
                                    </div>
                                </div>
                            }
                        })}
                        {restore.map(|j| {
                            let status_class = match j.status.as_str() {
                                "completed" => "text-success",
                                "failed" => "text-error",
                                _ => "text-warning",
                            };
                            let icon_bg = match j.status.as_str() {
                                "completed" => "bg-success-tint",
                                "failed" => "bg-error-tint",
                                _ => "bg-warning-tint",
                            };
                            view! {
                                <div class="flex items-center gap-3">
                                    <div class={format!("w-8 h-8 rounded-lg flex items-center justify-center {}", icon_bg)}>
                                        <svg class={format!("w-4 h-4 {}", status_class)} fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                                            <path d="M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4" />
                                        </svg>
                                    </div>
                                    <div class="flex-1 min-w-0">
                                        <div class="flex items-center gap-2 text-sm">
                                            <span class="font-medium">{format!("Restore: {}", display_job_status(&j.status))}</span>
                                            <span class="text-text-secondary">"·"</span>
                                            <span class="text-text-secondary">{format!("{} files, {}", j.total_files, format_bytes(j.restored_bytes as u64))}</span>
                                        </div>
                                        <div class="text-xs text-text-secondary" title=format_local_datetime_sec(&j.started_at) data-testid="dashboard-recent-date">{format_local_datetime_compact(&j.started_at)}</div>
                                    </div>
                                </div>
                            }
                        })}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

// ── Local Device Widget ────────────────────────────────────────────

#[component]
fn LocalDeviceWidget(session: ReadSignal<SessionInfo>) -> impl IntoView {
    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-5">
            <div class="flex items-center gap-3 mb-3">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                        <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2"
                            d="M9.75 17L9 20l-1 1h8l-1-1-.75-3M3 13h18M5 17h14a2 2 0 002-2V5a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z" />
                    </svg>
                </div>
                <div>
                    <div class="text-text-secondary text-xs uppercase tracking-wider">"This Device"</div>
                    <div class="text-lg font-semibold">{move || {
                        let s = session.get();
                        s.device_display_name.clone().unwrap_or_else(|| "Unknown".to_string())
                    }}</div>
                </div>
            </div>
            <div class="text-sm text-text-secondary">
                {move || {
                    let s = session.get();
                    let platform = if s.device_platform.is_empty() { "Unknown".to_string() } else { s.device_platform.clone() };
                    format!("Platform: {}", platform)
                }}
            </div>
        </div>
    }
}

// ── Icons ──────────────────────────────────────────────────────────

const ICON_SHIELD: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/></svg>"#;

const ICON_DATABASE: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/><path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/></svg>"#;

const ICON_SAVINGS: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="23 6 13.5 15.5 8.5 10.5 1 18"/><polyline points="17 6 23 6 23 12"/></svg>"#;

const ICON_CONFIGS: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 00.33 1.82l.06.06a2 2 0 010 2.83 2 2 0 01-2.83 0l-.06-.06a1.65 1.65 0 00-1.82-.33 1.65 1.65 0 00-1 1.51V21a2 2 0 01-2 2 2 2 0 01-2-2v-.09A1.65 1.65 0 009 19.4a1.65 1.65 0 00-1.82.33l-.06.06a2 2 0 01-2.83 0 2 2 0 010-2.83l.06-.06A1.65 1.65 0 004.68 15a1.65 1.65 0 00-1.51-1H3a2 2 0 01-2-2 2 2 0 012-2h.09A1.65 1.65 0 004.6 9a1.65 1.65 0 00-.33-1.82l-.06-.06a2 2 0 010-2.83 2 2 0 012.83 0l.06.06A1.65 1.65 0 009 4.68a1.65 1.65 0 001-1.51V3a2 2 0 012-2 2 2 0 012 2v.09a1.65 1.65 0 001 1.51 1.65 1.65 0 001.82-.33l.06-.06a2 2 0 012.83 0 2 2 0 010 2.83l-.06.06A1.65 1.65 0 0019.4 9a1.65 1.65 0 001.51 1H21a2 2 0 012 2 2 2 0 01-2 2h-.09a1.65 1.65 0 00-1.51 1z"/></svg>"#;

// ── Helpers ────────────────────────────────────────────────────────

fn format_bytes(bytes: u64) -> String {
    shared_ui::utils::format_bytes(bytes)
}

#[cfg(test)]
mod restore_card_tests {
    use super::*;

    /// The card follows the structured outcome: failures, resumable stops and
    /// success each get their own card; idle shows nothing.
    #[test]
    fn restore_card_follows_outcome() {
        let with = |outcome: Option<RestoreOutcome>| RestoreProgress {
            outcome,
            ..RestoreProgress::default()
        };
        let now = Utc::now();
        assert_eq!(restore_card(&with(None), now), RestoreCard::Hidden);
        assert_eq!(
            restore_card(&with(Some(RestoreOutcome::Succeeded)), now),
            RestoreCard::Succeeded
        );
        assert_eq!(
            restore_card(
                &with(Some(RestoreOutcome::Failed("Hash mismatch".into()))),
                now
            ),
            RestoreCard::Failed {
                reason: "Hash mismatch".into()
            }
        );
        assert_eq!(
            restore_card(
                &with(Some(RestoreOutcome::Interrupted("Network error".into()))),
                now
            ),
            RestoreCard::Resumable {
                reason: Some("Network error".into())
            }
        );
        assert_eq!(
            restore_card(&with(Some(RestoreOutcome::Cancelled)), now),
            RestoreCard::Resumable { reason: None }
        );
    }

    /// UX-RUN-1 #8: the "Restore completed" card goes away once the Files page
    /// has shown the result, or 30 minutes after the restore finished. A
    /// failed or interrupted restore stays, however old: it needs the user.
    #[test]
    fn successful_restore_card_goes_away_after_files_or_thirty_minutes() {
        let finished = Utc::now();
        let done = |outcome: RestoreOutcome, seen_on_files: bool| RestoreProgress {
            outcome: Some(outcome),
            finished_at: Some(finished),
            seen_on_files,
            ..RestoreProgress::default()
        };
        let soon = finished + chrono::Duration::minutes(5);
        let later = finished + chrono::Duration::minutes(31);

        // Fresh success, not opened on Files yet: shown.
        assert_eq!(
            restore_card(&done(RestoreOutcome::Succeeded, false), soon),
            RestoreCard::Succeeded
        );
        // The user opened Files: hidden even though it is recent.
        assert_eq!(
            restore_card(&done(RestoreOutcome::Succeeded, true), soon),
            RestoreCard::Hidden
        );
        // 30 minutes passed: hidden even if Files was never opened.
        assert_eq!(
            restore_card(&done(RestoreOutcome::Succeeded, false), later),
            RestoreCard::Hidden
        );
        // Failures and interruptions are never auto-dismissed.
        assert!(matches!(
            restore_card(&done(RestoreOutcome::Failed("x".into()), true), later),
            RestoreCard::Failed { .. }
        ));
        assert!(matches!(
            restore_card(&done(RestoreOutcome::Interrupted("x".into()), true), later),
            RestoreCard::Resumable { .. }
        ));
    }

    /// The phase text no longer decides anything: "Failed: …" with no outcome
    /// is hidden, and a running restore is shown as running.
    #[test]
    fn phase_text_is_ignored() {
        let rp = RestoreProgress {
            phase: "Failed: something".into(),
            ..RestoreProgress::default()
        };
        assert_eq!(restore_card(&rp, Utc::now()), RestoreCard::Hidden);
        let running = RestoreProgress {
            is_running: true,
            ..RestoreProgress::default()
        };
        assert_eq!(restore_card(&running, Utc::now()), RestoreCard::Running);
        assert!(is_auth_expired("Auth token expired for storage x"));
        assert!(!is_auth_expired("Network error"));
    }
}
