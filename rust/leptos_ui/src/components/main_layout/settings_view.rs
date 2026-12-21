use crate::components::common::{
    TauriClientError, copy_to_clipboard, format_bytes, format_local_date,
    format_local_datetime_compact, format_local_datetime_sec, masked_uuid, read_local_storage,
    storage_option_label, tauri_invoke, tauri_invoke_no_args, tauri_invoke_with_args,
    unsupported_storage_note, write_local_storage,
};
use crate::components::device_card::{
    DeviceCard, ReplaceComputerDialog, device_name, folder_device_name,
};
use crate::components::main_layout::unreadable_folders::UnreadableFolders;
use crate::components::recovery_key_flow::RecoveryKeyFlow;
use crate::components::storage::connection_probe::ConnectionProbeResult;
use crate::components::storage::google_drive_consent::{
    ConnectFailure, GoogleDriveConsentHint, PermissionNeededNotice, PermissionRetry,
    connect_failure,
};
use crate::components::storage::s3_reconnect_form::S3ReconnectForm;
use crate::components::storage::sftp_storage_form::{
    CreateRemoteStorageResponse as SftpCreateRemoteStorageResponse, SftpStorageForm,
};
use crate::state::*;
use api_types::backup_config::{
    BackupExclusionConfig, BackupExclusionEntry, BackupExclusionPreset, BackupExclusionRule,
    BackupExclusionRuleKind, CleanupType, CreateBackupConfigResponse, CreateBackupConfigUiRequest,
    DecryptedBackupConfigWithRemoteStorage, PreviewBackupExclusionsRequest,
    PreviewBackupExclusionsResponse, RenameBackupConfigRequest, RenameBackupConfigResponse,
    ToggleBackupConfigRequest, ToggleBackupConfigResponse, UnreadableBackupConfig,
    UpdateCleanupTypeRequest, UpdateCleanupTypeResponse, UpdateExclusionConfigResponse,
    validate_cleanup_days,
};
use api_types::capabilities::{Capabilities, CapabilitiesResponse, LimitKind};
use api_types::dashboard::GetDashboardStatsResponse;
use api_types::encryption::RecoveryKeyMode;
use api_types::gc::{GcRunStatus, GcRunSummary, GetRetentionSettingsResponse, ListGcRunsResponse};
use api_types::local_device::{
    DeviceSummary, GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, RETIRED_DEVICE_MESSAGE,
};
use api_types::remote_storage::{
    ConnectionProbeReport, CreateRemoteStorageResponse, ListRemoteStoragesResponse,
    ReauthRemoteStorageResponse, RemoteStorageStatus, RemoteStorageSummary, RemoteStorageType,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shared_ui::dialog::{ConfirmDialog, Modal};
use shared_ui::display::{ErrorAlert, LoadError, SuccessAlert};
use shared_ui::theme;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

// ── Helpers ─────────────────────────────────────────────────────────

/// Whether a plan-gated feature can be used, as far as the UI knows (UX-PAY-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanGate {
    /// The current plan includes the feature.
    Allowed,
    /// The plan was loaded and does not include the feature: offer an upgrade.
    UpgradeRequired,
    /// The capabilities couldn't be loaded. Don't block (the server still enforces
    /// its limits) and don't show a limit note; show "Couldn't check your plan"
    /// with Retry instead.
    Unknown,
}

/// Maps "does the plan allow this?" to a gate. `None` means the capabilities
/// couldn't be loaded, which must never be treated as "not allowed" (UX-PAY-02).
fn plan_gate(allowed: Option<bool>) -> PlanGate {
    match allowed {
        Some(true) => PlanGate::Allowed,
        Some(false) => PlanGate::UpgradeRequired,
        None => PlanGate::Unknown,
    }
}

/// Whether another backup config fits the account's capabilities. `caps` is
/// `None` while they are unknown (loading or failed), which gives `None`.
fn config_limit_allowed(caps: Option<&Capabilities>, config_count: usize) -> Option<bool> {
    let count = u32::try_from(config_count).unwrap_or(u32::MAX);
    caps.map(|c| c.allows_another_backup_config(count))
}

/// Opens the server's upgrade page in the system browser. The Tauri side
/// re-reads the URL from the server and opens only http(s), so nothing the
/// WebView holds can be opened this way. A failure is shown as a toast.
fn open_upgrade_page() {
    spawn_local(async move {
        if let Err(e) = tauri_invoke::<_, ()>("open_plan_page", "page", "upgrade").await {
            show_error_toast(e.ui_message("Couldn't open the upgrade page"));
        }
    });
}

/// A note for a feature the plan doesn't include: the plan-free `message`, plus
/// an "Upgrade" link only when the server offered an upgrade page. No plan name
/// or price is ever shown here; any such wording comes from the server.
#[component]
fn LimitNote(
    #[prop(into)] message: String,
    #[prop(into)] upgrade_url: Signal<Option<String>>,
    #[prop(optional, into)] test_id: Option<&'static str>,
) -> impl IntoView {
    view! {
        <span class="text-xs text-text-secondary" data-testid=test_id.unwrap_or("limit-note")>
            {message}
            {move || upgrade_url.get().is_some().then(|| view! {
                " "
                <button
                    type="button"
                    class="text-primary-light hover:underline bg-transparent border-0 p-0 cursor-pointer text-xs"
                    data-testid="limit-upgrade"
                    on:click=move |_| open_upgrade_page()
                >
                    "Upgrade"
                </button>
            })}
        </span>
    }
}

/// `aria-invalid` value for a field: "true" when it has an error.
fn aria_invalid(has_error: bool) -> &'static str {
    if has_error { "true" } else { "false" }
}

/// Element id of the inline cleanup-days error, for `aria-describedby`. Only
/// one card's cleanup row can be edited at a time, so the id stays unique.
const CLEANUP_EDIT_ERROR_ID: &str = "cleanup-edit-error";

/// Element id of the backup-config wizard's error, for `aria-describedby`.
const WIZARD_ERROR_ID: &str = "config-wizard-error";

/// Confirm button text of the "Disable this backup?" dialog (e2e clicks it).
const DISABLE_CONFIRM_LABEL: &str = "Disable backup";

/// Body of the "Disable this backup?" dialog: says what stops and that nothing
/// already backed up is deleted, so the user can decide calmly (UX-SAFE-06b).
fn disable_confirm_body(name: &str) -> String {
    format!(
        "Scheduled backups of \u{201c}{name}\u{201d} will stop until you enable it again. \
         Files already backed up are kept."
    )
}

/// Start of the message shown when the plan couldn't be loaded; the shared
/// `LoadError` adds the Retry button after it.
const PLAN_UNKNOWN_MESSAGE: &str = "Couldn't check your plan \u{2014}";

/// Message for a failed capabilities load, with the user-safe reason.
fn plan_unknown_message(e: &TauriClientError) -> String {
    format!("{PLAN_UNKNOWN_MESSAGE} {}", e.user_message())
}

/// Shows a toast when an action worked but the list refresh afterwards failed,
/// so the user knows the screen may be out of date (UX-FAIL-01).
fn report_refresh_failure(what: &str, e: &TauriClientError) {
    leptos::logging::warn!("Settings: refresh of {what} failed: {e}");
    show_error_toast(format!(
        "Couldn't refresh {what}. {} The list may be out of date.",
        e.user_message()
    ));
}

/// Shortens a path to show at most the last 2 components.
fn short_path(path: &str) -> String {
    let trimmed = path.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.rsplit('/').take(2).collect();
    match parts.len() {
        0 => path.to_string(),
        1 => parts[0].to_string(),
        _ => format!(".../{}/{}", parts[1], parts[0]),
    }
}

/// The Tauri reconnect command and provider label for storages that sign in
/// through a browser OAuth flow (Google Drive, OneDrive, Dropbox); `None`
/// for the others, which have no Reconnect button.
fn oauth_reauth_target(storage_type: &RemoteStorageType) -> Option<(&'static str, &'static str)> {
    match storage_type {
        RemoteStorageType::GoogleDrive => Some(("reauth_google_drive_storage", "Google Drive")),
        RemoteStorageType::OneDrive => Some(("reauth_onedrive_storage", "OneDrive")),
        RemoteStorageType::Dropbox => Some(("reauth_dropbox_storage", "Dropbox")),
        RemoteStorageType::Aws
        | RemoteStorageType::LocalFilesystem
        | RemoteStorageType::Sftp
        | RemoteStorageType::Unknown(_) => None,
    }
}

fn storage_type_icon(storage_type: &RemoteStorageType) -> &'static str {
    match storage_type {
        RemoteStorageType::Aws => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/><path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/></svg>"#
        }
        RemoteStorageType::GoogleDrive => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L2 19.5h7.5L12 14l2.5 5.5H22L12 2z"/><path d="M2 19.5h20"/><path d="M7.5 12L12 2l4.5 10"/></svg>"#
        }
        RemoteStorageType::OneDrive => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 18.5h9.5a4.5 4.5 0 10-1.08-8.87A6 6 0 004 11.5a3.5 3.5 0 003 7z"/><path d="M8.5 13.5h7"/><path d="M12 10v7"/></svg>"#
        }
        RemoteStorageType::Dropbox => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 8l-9-5-9 5v8l9 5 9-5z"/><path d="M3 8l9 5 9-5"/><path d="M12 13v8"/></svg>"#
        }
        RemoteStorageType::LocalFilesystem => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12H2"/><path d="M5.45 5.11L2 12v6a2 2 0 002 2h16a2 2 0 002-2v-6l-3.45-6.89A2 2 0 0016.76 4H7.24a2 2 0 00-1.79 1.11z"/><line x1="6" y1="16" x2="6.01" y2="16"/><line x1="10" y1="16" x2="10.01" y2="16"/></svg>"#
        }
        RemoteStorageType::Sftp => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="2"/><path d="M7 20h10"/><path d="M12 18v2"/><path d="M7 8h.01"/><path d="M10 8h.01"/><path d="M13 8h4"/><path d="M7 12h10"/></svg>"#
        }
        RemoteStorageType::Unknown(_) => {
            r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="10"/><path d="M9.09 9a3 3 0 015.83 1c0 2-3 3-3 3"/><line x1="12" y1="17" x2="12.01" y2="17"/></svg>"#
        }
    }
}

// ── Types for Tauri requests (not in api_types) ────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AutoBackupSettings {
    pub enabled: bool,
    pub interval_minutes: u64,
}

#[derive(Debug, Clone, Serialize)]
struct AddRemoteStorageRequest {
    pub storage_name: String,
    pub s3_access_key: String,
    pub s3_secret: String,
    pub s3_region: String,
    pub s3_bucket: String,
}

#[derive(Debug, Clone, Serialize)]
struct AddLocalStorageRequest {
    pub storage_name: String,
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateBackupExclusionsArgs {
    pub id: Uuid,
    pub exclusion_config: BackupExclusionConfig,
}

#[derive(Debug, Clone, Serialize)]
struct TestLocalConnectionRequest {
    pub root_path: String,
}

#[derive(Debug, Clone, Serialize)]
struct TestS3ConnectionRequest {
    pub s3_access_key: String,
    pub s3_secret: String,
    pub s3_region: String,
    pub s3_bucket: String,
}

/// Mirrors the GcSummary from cloudless_core (not available in WASM).
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct GcSummary {
    pub gc_run_id: uuid::Uuid,
    pub versions_deleted: u64,
    pub chunks_deleted: u64,
    pub storage_freed_bytes: i64,
}

// ── Main component ─────────────────────────────────────────────────

#[component]
pub fn SettingsView() -> impl IntoView {
    let Some((active_tab, set_active_tab)) = use_context::<SettingsTabSignal>() else {
        leptos::logging::error!("SettingsView rendered without SettingsTabSignal context");
        return ().into_any();
    };

    let tabs = vec![
        ("system", "Backups"),
        ("infrastructure", "Storage"),
        ("security", "Security"),
        ("data", "Retention"),
        ("preferences", "Preferences"),
    ];

    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Settings"</h2>
            <p class="text-text-secondary mb-6 md:mb-8 text-sm md:text-base">"Manage your backup configuration"</p>

            // Tab bar (UX-A11Y-06: tablist / tab / tabpanel so screen readers
            // announce "Storage, tab, 2 of 5, selected").
            <div
                class="flex gap-1 mb-6 bg-surface border border-border rounded-xl p-1 overflow-x-auto flex-nowrap scrollbar-none"
                role="tablist"
                aria-label="Settings sections"
            >
                {tabs.into_iter().map(|(id, label)| {
                    view! {
                        <button
                            type="button"
                            role="tab"
                            id=settings_tab_id(id)
                            aria-controls=SETTINGS_TABPANEL_ID
                            aria-selected=move || if active_tab.get() == id { "true" } else { "false" }
                            class=move || if active_tab.get() == id {
                                "py-2 px-3 md:px-4 rounded-lg bg-primary-tint text-primary-light font-medium text-xs md:text-sm transition-all whitespace-nowrap"
                            } else {
                                "py-2 px-3 md:px-4 rounded-lg text-text-secondary hover:text-text-primary text-xs md:text-sm transition-all whitespace-nowrap"
                            }
                            on:click=move |_| set_active_tab.set(id)
                        >
                            {label}
                        </button>
                    }
                }).collect_view()}
            </div>

            // Tab content
            <div
                role="tabpanel"
                id=SETTINGS_TABPANEL_ID
                aria-labelledby=move || settings_tab_id(active_tab.get())
            >
                {move || match active_tab.get() {
                    "system" => view! { <SystemTab /> }.into_any(),
                    "infrastructure" => view! { <InfrastructureTab /> }.into_any(),
                    "security" => view! { <SecurityTab /> }.into_any(),
                    "data" => view! { <DataManagementTab /> }.into_any(),
                    "preferences" => view! { <PreferencesTab /> }.into_any(),
                    _ => ().into_any(),
                }}
            </div>
        </div>
    }
    .into_any()
}

/// DOM id of the single Settings tab panel (its content swaps with the tab).
const SETTINGS_TABPANEL_ID: &str = "settings-tabpanel";

/// DOM id of a Settings tab button, so the panel can point back at the
/// selected tab with `aria-labelledby`.
fn settings_tab_id(tab: &str) -> String {
    format!("settings-tab-{tab}")
}

// ═══════════════════════════════════════════════════════════════════
// SYSTEM TAB — Auto-Backup + Backup Configs
// ═══════════════════════════════════════════════════════════════════

/// Parse the "delete after N days" input. Rejects blanks, non-numbers and values
/// outside the allowed range with a message the form shows inline, instead of the old
/// silent fallback to 30 days (deleting on the wrong schedule is worse than an error).
pub(crate) fn parse_cleanup_days(input: &str) -> Result<u16, String> {
    let rule_message = |e: api_types::backup_config::CleanupDaysRuleError| e.to_string();
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter how many days to wait before deleting local files.".to_string());
    }
    // Numbers too big for u16 are still "out of range", so report the same rule.
    let days: u16 = match trimmed.parse::<u64>() {
        Ok(n) => u16::try_from(n).unwrap_or(u16::MAX),
        Err(_) => return Err("Delete-after days must be a whole number.".to_string()),
    };
    validate_cleanup_days(days).map_err(rule_message)?;
    Ok(days)
}

/// Whether changing the cleanup policy from `old` to `new` deletes local files sooner
/// than before, which must be confirmed: turning cleanup on, or lowering N. Turning it
/// off or raising N only keeps files longer, so it saves straight away.
pub(crate) fn cleanup_needs_confirmation(old: &CleanupType, new: &CleanupType) -> bool {
    match (old, new) {
        (_, CleanupType::NoCleanup) => false,
        (CleanupType::NoCleanup, CleanupType::DaysAfterLastBackup(_)) => true,
        (CleanupType::DaysAfterLastBackup(before), CleanupType::DaysAfterLastBackup(after)) => {
            after < before
        }
    }
}

/// Body of the cleanup confirmation, naming the folder so the user knows exactly
/// which local files will go.
pub(crate) fn cleanup_confirm_body(folder: &str, days: u16) -> String {
    let unit = if days == 1 { "day" } else { "days" };
    format!(
        "Files in {folder} will be deleted from this computer {days} {unit} after they're backed up. They stay in your backup."
    )
}

/// Label for a stored cleanup policy. A stored 0 (allowed before the 1-day minimum
/// existed) is shown as needing an update; the engine already treats it as 1 day.
pub(crate) fn cleanup_policy_label(cleanup: &CleanupType) -> String {
    match cleanup {
        CleanupType::NoCleanup => "No cleanup".to_string(),
        CleanupType::DaysAfterLastBackup(0) => {
            "Delete after 0 days. Minimum is 1 day; please update".to_string()
        }
        CleanupType::DaysAfterLastBackup(1) => "Delete after 1 day".to_string(),
        CleanupType::DaysAfterLastBackup(d) => format!("Delete after {d} days"),
    }
}

#[component]
fn SystemTab() -> impl IntoView {
    view! {
        <div class="space-y-6">
            <AutoBackupSection />
            <BackupConfigsSection />
        </div>
    }
}

// ── Auto-Backup Section ────────────────────────────────────────────

/// Whether the schedule details (frequency picker and the "Next backup in ..."
/// line) are shown: only for a schedule that is on and not blocked by the plan.
/// With scheduled backups not allowed the switch shows off, so a next backup
/// time next to it would be wrong.
fn shows_schedule_details(enabled: bool, gate: PlanGate) -> bool {
    enabled && gate != PlanGate::UpgradeRequired
}

/// Loads whether the account's capabilities include scheduled backups, the
/// shortest schedule interval allowed, and the server's upgrade page (if any).
/// On failure the answer is unknown (`None`) and
/// the reason is stored for the "Couldn't check your plan" notice; it is never
/// treated as "not allowed" (UX-PAY-02).
async fn load_auto_backup_plan(
    set_allowed: WriteSignal<Option<bool>>,
    set_min_interval_secs: WriteSignal<Option<u32>>,
    set_upgrade_url: WriteSignal<Option<String>>,
    set_plan_error: WriteSignal<Option<String>>,
) {
    let _ = set_plan_error.try_set(None);
    match tauri_invoke_no_args::<CapabilitiesResponse>("get_capabilities").await {
        Ok(resp) => {
            let _ = set_allowed.try_set(Some(resp.capabilities.scheduled_backups));
            let _ = set_min_interval_secs.try_set(resp.capabilities.min_schedule_interval_secs);
            let _ = set_upgrade_url.try_set(resp.upgrade_url().map(str::to_string));
        }
        Err(e) => {
            leptos::logging::warn!("Settings: failed to load capabilities: {e}");
            let _ = set_allowed.try_set(None);
            // Unknown: don't grey out any option; the backend still checks.
            let _ = set_min_interval_secs.try_set(None);
            let _ = set_upgrade_url.try_set(None);
            let _ = set_plan_error.try_set(Some(plan_unknown_message(&e)));
        }
    }
}

/// Whether the picker may offer a schedule of `mins` minutes, given the
/// account's minimum interval (`None` = any). Shorter options are shown greyed
/// out; `enable_auto_backup` refuses them too.
fn schedule_option_allowed(min_interval_secs: Option<u32>, mins: u64) -> bool {
    Capabilities {
        min_schedule_interval_secs: min_interval_secs,
        ..Capabilities::unlimited()
    }
    .allows_schedule_interval_minutes(mins)
}

#[component]
fn AutoBackupSection() -> impl IntoView {
    let (scheduler_state, set_scheduler_state) = use_context::<SchedulerSignal>().unwrap();
    let (session, _) = use_context::<SessionSignal>().unwrap();
    // DEV-1: a replaced computer can't back up, so automatic backups can't be
    // turned on (turning them off still works).
    let restore_only = Signal::derive(move || session.get().restore_only);

    let (loading, set_loading) = signal(true);
    let (saving, set_saving) = signal(false);
    let (error, set_error) = signal(Option::<String>::None);
    let (enabled, set_enabled) = signal(false);
    let (interval, set_interval) = signal(60u64);
    // None = still loading or unknown; Some(true) = allowed; Some(false) = not in the plan.
    let (auto_backup_allowed, set_auto_backup_allowed) = signal(Option::<bool>::None);
    // Shortest schedule interval the account allows (None = any).
    let (min_interval_secs, set_min_interval_secs) = signal(Option::<u32>::None);
    // The server's upgrade page, if it offered one.
    let (upgrade_url, set_upgrade_url) = signal(Option::<String>::None);

    // Why the plan couldn't be loaded (UX-PAY-02); shown with Retry.
    let (plan_error, set_plan_error) = signal(Option::<String>::None);
    let retry_plan = Callback::new(move |_: ()| {
        spawn_local(load_auto_backup_plan(
            set_auto_backup_allowed,
            set_min_interval_secs,
            set_upgrade_url,
            set_plan_error,
        ));
    });

    spawn_local(async move {
        load_auto_backup_plan(
            set_auto_backup_allowed,
            set_min_interval_secs,
            set_upgrade_url,
            set_plan_error,
        )
        .await;

        match tauri_invoke_no_args::<AutoBackupSettings>("get_auto_backup_settings").await {
            Ok(settings) => {
                let _ = set_enabled.try_set(settings.enabled);
                let _ = set_interval.try_set(settings.interval_minutes);
                set_scheduler_state.update(|ss| {
                    ss.enabled = settings.enabled;
                    ss.interval_minutes = settings.interval_minutes;
                });
            }
            Err(e) => {
                let _ = set_error.try_set(Some(format!(
                    "Couldn't load auto-backup settings. {}",
                    e.user_message()
                )));
            }
        }
        let _ = set_loading.try_set(false);
    });

    // The scheduler turned itself off while this view is open (the account no
    // longer has scheduled backups; see `run_scheduler_loop`): show the switch
    // off and reload the plan so the limit note explains why.
    Effect::new(move |_| {
        let scheduler_on = scheduler_state.with(|ss| ss.enabled);
        if !scheduler_on
            && !loading.get_untracked()
            && !saving.get_untracked()
            && enabled.get_untracked()
        {
            set_enabled.set(false);
            spawn_local(load_auto_backup_plan(
                set_auto_backup_allowed,
                set_min_interval_secs,
                set_upgrade_url,
                set_plan_error,
            ));
        }
    });

    let on_toggle = move |_| {
        let new_enabled = !enabled.get_untracked();
        set_saving.set(true);
        set_error.set(None);

        let current_interval = interval.get_untracked();

        spawn_local(async move {
            let result = if new_enabled {
                tauri_invoke::<_, ()>("enable_auto_backup", "interval_minutes", current_interval)
                    .await
            } else {
                tauri_invoke_no_args::<()>("disable_auto_backup").await
            };

            match result {
                Ok(()) => {
                    let _ = set_enabled.try_set(new_enabled);
                    set_scheduler_state.update(|ss| {
                        ss.enabled = new_enabled;
                        ss.interval_minutes = current_interval;
                        if !new_enabled {
                            ss.next_backup_at = None;
                        }
                    });
                }
                Err(e) => {
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_saving.try_set(false);
        });
    };

    let on_interval_change = move |ev: leptos::ev::Event| {
        let val: u64 = event_target_value(&ev).parse().unwrap_or(60);
        set_interval.set(val);

        if enabled.get_untracked() {
            set_saving.set(true);
            set_error.set(None);

            spawn_local(async move {
                match tauri_invoke::<_, ()>("enable_auto_backup", "interval_minutes", val).await {
                    Ok(()) => {
                        set_scheduler_state.update(|ss| {
                            ss.interval_minutes = val;
                        });
                    }
                    Err(e) => {
                        let _ = set_error.try_set(Some(e.user_message().to_string()));
                    }
                }
                let _ = set_saving.try_set(false);
            });
        }
    };

    let interval_options: Vec<(u64, &str)> = vec![
        (15, "Every 15 minutes"),
        (30, "Every 30 minutes"),
        (60, "Every hour"),
        (240, "Every 4 hours"),
        (720, "Every 12 hours"),
        (1440, "Every 24 hours"),
        (10080, "Every week"),
    ];

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="10" />
                        <polyline points="12 6 12 12 16 14" />
                    </svg>
                </div>
                <div>
                    <h3 class="text-lg font-semibold">"Auto-Backup"</h3>
                    <p class="text-xs text-text-secondary">"Periodically back up all active configs on this device"</p>
                </div>
            </div>

            {move || loading.get().then(|| view! {
                <p class="text-text-secondary text-sm">"Loading..."</p>
            })}

            {move || (!loading.get()).then(|| {
                let is_enabled = enabled.get();
                let is_saving = saving.get();
                let gate = plan_gate(auto_backup_allowed.get());
                // Only a plan we actually loaded can block the toggle (UX-PAY-02).
                let is_allowed = gate != PlanGate::UpgradeRequired;
                let show_details = shows_schedule_details(is_enabled, gate);
                view! {
                    <div class="space-y-4">
                        {move || plan_error.get().map(|msg| view! {
                            <LoadError message=msg on_retry=retry_plan />
                        })}
                        // Toggle row
                        <div class="flex items-center justify-between">
                            <div>
                                <p class="text-sm font-medium" id="auto-backup-switch-label">"Enable automatic backups"</p>
                                {move || restore_only.get().then(|| view! {
                                    <p class="text-xs text-text-secondary mt-0.5" data-testid="auto-backup-restore-only">
                                        {RETIRED_DEVICE_MESSAGE}
                                    </p>
                                })}
                                {(gate == PlanGate::UpgradeRequired).then(|| view! {
                                    <p class="mt-0.5">
                                        <LimitNote
                                            message=LimitKind::ScheduledBackups.default_message(None)
                                            upgrade_url=upgrade_url
                                            test_id="auto-backup-limit-note"
                                        />
                                    </p>
                                })}
                            </div>
                            <div class="flex items-center gap-3">
                                // Large visual indicator — only when allowed and active
                                {if is_allowed && is_enabled {
                                    view! {
                                        <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-success-tint text-success">
                                            <span class="w-1.5 h-1.5 rounded-full bg-success"></span>
                                            "Active"
                                        </span>
                                    }.into_any()
                                } else if is_allowed {
                                    view! {
                                        <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-bg text-text-secondary">
                                            <span class="w-1.5 h-1.5 rounded-full bg-text-secondary"></span>
                                            "Off"
                                        </span>
                                    }.into_any()
                                } else {
                                    ().into_any()
                                }}

                                <button
                                    type="button"
                                    role="switch"
                                    aria-labelledby="auto-backup-switch-label"
                                    aria-checked=move || if enabled.get() && plan_gate(auto_backup_allowed.get()) != PlanGate::UpgradeRequired { "true" } else { "false" }
                                    data-testid="auto-backup-switch"
                                    class=move || {
                                        let allowed = plan_gate(auto_backup_allowed.get()) != PlanGate::UpgradeRequired;
                                        if !allowed {
                                            "relative inline-flex h-6 w-11 items-center rounded-full bg-border transition-colors opacity-40 cursor-not-allowed"
                                        } else if enabled.get() {
                                            "relative inline-flex h-6 w-11 items-center rounded-full bg-primary transition-colors"
                                        } else {
                                            "relative inline-flex h-6 w-11 items-center rounded-full bg-border transition-colors"
                                        }
                                    }
                                    on:click=on_toggle
                                    disabled=move || is_saving
                                        || plan_gate(auto_backup_allowed.get()) == PlanGate::UpgradeRequired
                                        || (restore_only.get() && !enabled.get())
                                >
                                    <span
                                        class=move || if enabled.get() && plan_gate(auto_backup_allowed.get()) != PlanGate::UpgradeRequired {
                                            "inline-block h-4 w-4 rounded-full bg-white transform transition-transform translate-x-6"
                                        } else {
                                            "inline-block h-4 w-4 rounded-full bg-white transform transition-transform translate-x-1"
                                        }
                                    />
                                </button>
                            </div>
                        </div>

                        // Frequency dropdown (visible when enabled and allowed)
                        {show_details.then(|| {
                            let current_interval = interval.get();
                            let options = interval_options.clone();
                            let min_secs = min_interval_secs.get();
                            view! {
                                <div>
                                    <label class="block text-sm font-medium text-text-secondary mb-1.5">"Backup frequency"</label>
                                    <select
                                        class="w-full bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                        on:change=on_interval_change
                                        disabled=is_saving
                                    >
                                        {options.into_iter().map(|(mins, label)| {
                                            let selected = mins == current_interval;
                                            let allowed = schedule_option_allowed(min_secs, mins);
                                            view! { <option value={mins.to_string()} selected=selected disabled=!allowed>{label}</option> }
                                        }).collect_view()}
                                    </select>
                                    {min_secs.map(|secs| view! {
                                        <LimitNote
                                            message=LimitKind::ScheduleInterval.default_message(Some(secs))
                                            upgrade_url=upgrade_url
                                        />
                                    })}
                                </div>
                            }
                        })}

                        // Status line (never for a schedule the plan blocks)
                        {show_details.then(|| {
                            let next = scheduler_state.get().next_backup_at.clone();
                            view! {
                                <div class="flex items-center gap-2 py-2 px-3 bg-primary-tint border border-primary-tint rounded-xl">
                                    <span class="text-primary text-xs">
                                        {match next {
                                            Some(ts) => format_next_backup(&ts),
                                            None => "Waiting for first scheduled run...".to_string(),
                                        }}
                                    </span>
                                </div>
                            }
                        })}

                        {is_saving.then(|| view! {
                            <p class="text-xs text-text-secondary" role="status">"Saving..."</p>
                        })}

                        {move || error.get().map(|e| view! {
                            <ErrorAlert message=e class="mb-0" />
                        })}
                    </div>
                }
            })}

        </div>
    }
}

/// Formats an RFC 3339 timestamp into a human-friendly "Next backup in X" string.
fn format_next_backup(timestamp: &str) -> String {
    use chrono::{DateTime, Utc};

    let Ok(next) = timestamp.parse::<DateTime<Utc>>() else {
        return format!("Next backup at {}", timestamp);
    };

    let now = Utc::now();
    let diff = next - now;

    if diff.num_seconds() <= 0 {
        return "Backup starting soon...".to_string();
    }

    let total_minutes = diff.num_minutes();
    if total_minutes < 1 {
        format!("Next backup in {} seconds", diff.num_seconds())
    } else if total_minutes < 60 {
        format!(
            "Next backup in {} minute{}",
            total_minutes,
            if total_minutes == 1 { "" } else { "s" }
        )
    } else {
        let hours = total_minutes / 60;
        let mins = total_minutes % 60;
        if mins == 0 {
            format!(
                "Next backup in {} hour{}",
                hours,
                if hours == 1 { "" } else { "s" }
            )
        } else {
            format!("Next backup in {}h {}m", hours, mins)
        }
    }
}

// ── Backup Configs Section (Job Cards) ──────────────────────────────

/// Reloads the unreadable folders list. A failure is logged and leaves the list
/// as it was; the readable list and its errors are handled separately.
async fn refresh_unreadable(set_unreadable: WriteSignal<Vec<UnreadableBackupConfig>>) {
    match tauri_invoke_no_args::<Vec<UnreadableBackupConfig>>("list_unreadable_backup_configs")
        .await
    {
        Ok(list) => {
            let _ = set_unreadable.try_set(list);
        }
        Err(e) => leptos::logging::warn!("Settings: failed to load unreadable folders: {}", e),
    }
}

/// Turns an unreadable folder off (by id only; nothing needs decrypting), then
/// reloads the unreadable list. Failures are shown as a toast.
fn turn_off_unreadable(config_id: Uuid, set_unreadable: WriteSignal<Vec<UnreadableBackupConfig>>) {
    spawn_local(async move {
        let req = ToggleBackupConfigRequest {
            id: config_id,
            is_active: false,
        };
        match tauri_invoke::<_, ToggleBackupConfigResponse>("toggle_backup_config", "request", req)
            .await
        {
            Ok(_) => refresh_unreadable(set_unreadable).await,
            Err(e) => show_error_toast(format!(
                "Couldn't turn off this folder. {}",
                e.user_message()
            )),
        }
    });
}

#[component]
fn BackupConfigsSection() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();

    let (configs, set_configs) = signal(Vec::<DecryptedBackupConfigWithRemoteStorage>::new());
    // Folders that can't be read with this account's key: never backed up, shown
    // separately so the user can turn them off.
    let (unreadable, set_unreadable) = signal(Vec::<UnreadableBackupConfig>::new());
    // The account's computers, to name each folder's computer the same way as the
    // Backup page. Empty when they couldn't be loaded (best effort).
    let (devices, set_devices) = signal(Vec::<DeviceSummary>::new());
    let (storages, set_storages) = signal(Vec::<RemoteStorageSummary>::new());
    let (loading, set_loading) = signal(true);
    // None = capabilities not loaded (still loading, or the load failed). Never
    // treated as "limit reached": that would block for no reason (UX-PAY-02).
    let (capabilities, set_capabilities) = signal(Option::<CapabilitiesResponse>::None);
    // Why the capabilities couldn't be loaded; shown as "Couldn't check your plan" + Retry.
    let (plan_error, set_plan_error) = signal(Option::<String>::None);
    let config_gate = Signal::derive(move || {
        let caps = capabilities.get();
        plan_gate(config_limit_allowed(
            caps.as_ref().map(|c| &c.capabilities),
            // The server counts unreadable folders too.
            configs.get().len() + unreadable.get().len(),
        ))
    });
    // An unknown plan never blocks adding a config; the server still enforces limits.
    let can_add_config = Signal::derive(move || config_gate.get() != PlanGate::UpgradeRequired);
    let max_configs = Signal::derive(move || {
        capabilities
            .get()
            .and_then(|c| c.capabilities.max_backup_configs)
    });
    let upgrade_url = Signal::derive(move || {
        capabilities
            .get()
            .and_then(|c| c.upgrade_url().map(str::to_string))
    });

    // Wizard state (replaces the old flat show_form)
    let (show_wizard, set_show_wizard) = signal(false);
    let (wizard_step, set_wizard_step) = signal(1u8); // 1=Source 2=Storage 3=Exclusions 4=Cleanup 5=Review
    // Opens the add-config wizard at step 1 and loads the storages it offers.
    // Shared by "+ Add Config" and the "Add folder to protect" buttons elsewhere.
    let open_wizard = move || {
        set_show_wizard.set(true);
        set_wizard_step.set(1);
        spawn_local(async move {
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let _ = set_storages.try_set(resp.list);
                }
                Err(e) => report_refresh_failure("your storage locations", &e),
            }
        });
    };
    // UX-NAV-01: another view asked for the wizard (AddFolderNav). Open it once
    // and clear the request; at the folder limit, only clear it, and the
    // limit note explains why no wizard opened.
    if let Some(OpenConfigWizardSignal(request)) = use_context::<OpenConfigWizardSignal>() {
        Effect::new(move |_| {
            if !request.get() {
                return;
            }
            request.set(false);
            if can_add_config.get_untracked() && !show_wizard.get_untracked() {
                open_wizard();
            }
        });
    } else {
        leptos::logging::error!("BackupConfigsSection: OpenConfigWizardSignal context missing");
    }
    let (form_error, set_form_error) = signal(Option::<String>::None);
    let (form_loading, set_form_loading) = signal(false);
    // Config waiting for the "Disable this backup?" confirmation: (id, name).
    let (confirm_disable, set_confirm_disable) = signal(Option::<(Uuid, String)>::None);
    let (renaming_id, set_renaming_id) = signal(Option::<Uuid>::None);
    let (rename_value, set_rename_value) = signal(String::new());
    let (rename_loading, set_rename_loading) = signal(false);
    let (editing_cleanup_id, set_editing_cleanup_id) = signal(Option::<Uuid>::None);
    let (editing_cleanup_days, set_editing_cleanup_days) = signal(String::new());
    let (editing_cleanup_enabled, set_editing_cleanup_enabled) = signal(false);
    let (cleanup_edit_loading, set_cleanup_edit_loading) = signal(false);
    // Inline error for the cleanup edit row (bad days value or a failed save).
    let (cleanup_edit_error, set_cleanup_edit_error) = signal(Option::<String>::None);
    // Cleanup change waiting for confirmation: (config id, new policy, folder).
    let (pending_cleanup, set_pending_cleanup) =
        signal(Option::<(Uuid, CleanupType, String)>::None);
    // The wizard's "Create Config" is waiting for the cleanup confirmation.
    let (confirm_create_cleanup, set_confirm_create_cleanup) = signal(false);

    // Wizard step 1: Source
    let (config_name, set_config_name) = signal(String::new());
    let (source_dir, set_source_dir) = signal(String::new());
    // Wizard step 2: Storage
    let (selected_storage_id, set_selected_storage_id) = signal(String::new());
    // Wizard step 3: Exclusions
    let (wiz_preset_temp_cache, set_wiz_preset_temp_cache) = signal(false);
    let (wiz_preset_installers, set_wiz_preset_installers) = signal(false);
    let (wiz_preset_dev_deps, set_wiz_preset_dev_deps) = signal(false);
    let (wiz_preset_os_meta, set_wiz_preset_os_meta) = signal(true);
    let (wiz_custom_rules, set_wiz_custom_rules) = signal(Vec::<BackupExclusionRule>::new());
    let (wiz_advanced_globs, set_wiz_advanced_globs) = signal(String::new());
    let (wiz_advanced_expanded, set_wiz_advanced_expanded) = signal(false);
    let (wiz_preview_result, set_wiz_preview_result) =
        signal(Option::<PreviewBackupExclusionsResponse>::None);
    let (wiz_preview_loading, set_wiz_preview_loading) = signal(false);
    let (wiz_preview_error, set_wiz_preview_error) = signal(Option::<String>::None);
    // Wizard step 4: Cleanup
    let (form_cleanup_enabled, set_form_cleanup_enabled) = signal(false);
    let (form_cleanup_days, set_form_cleanup_days) = signal("30".to_string());

    // Per-card edit exclusions state
    let (editing_exclusions_id, set_editing_exclusions_id) = signal(Option::<Uuid>::None);
    let (edit_excl_preset_temp_cache, set_edit_excl_preset_temp_cache) = signal(false);
    let (edit_excl_preset_installers, set_edit_excl_preset_installers) = signal(false);
    let (edit_excl_preset_dev_deps, set_edit_excl_preset_dev_deps) = signal(false);
    let (edit_excl_preset_os_meta, set_edit_excl_preset_os_meta) = signal(false);
    let (edit_excl_custom_rules, set_edit_excl_custom_rules) =
        signal(Vec::<BackupExclusionRule>::new());
    let (edit_excl_globs, set_edit_excl_globs) = signal(String::new());
    let (edit_excl_advanced_expanded, set_edit_excl_advanced_expanded) = signal(false);
    let (edit_excl_loading, set_edit_excl_loading) = signal(false);
    let (edit_excl_error, set_edit_excl_error) = signal(Option::<String>::None);

    // Why configs or storages failed to load. Shown with Retry instead of the
    // "no folders" empty state, which would be a lie after an error.
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let load_section = move || {
        let _ = set_loading.try_set(true);
        let _ = set_load_error.try_set(None);
        spawn_local(async move {
            let mut failure: Option<String> = None;
            match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                "list_all_backup_configs",
            )
            .await
            {
                Ok(resp) => {
                    let _ = set_configs.try_set(resp);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load configs: {}", e);
                    failure = Some(format!("Couldn't load your backups. {}", e.user_message()));
                }
            }
            refresh_unreadable(set_unreadable).await;
            match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
                Ok(resp) => {
                    let _ = set_devices.try_set(resp.devices);
                }
                Err(e) => leptos::logging::warn!("Settings: couldn't load the computers: {e}"),
            }
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let _ = set_storages.try_set(resp.list);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load storages: {}", e);
                    failure.get_or_insert_with(|| {
                        format!("Couldn't load your storage locations. {}", e.user_message())
                    });
                }
            }
            // Capabilities. A failure leaves them unknown (no limit note, no block)
            // and shows "Couldn't check your plan" with Retry (UX-PAY-02).
            match tauri_invoke_no_args::<CapabilitiesResponse>("get_capabilities").await {
                Ok(resp) => {
                    let _ = set_capabilities.try_set(Some(resp));
                    let _ = set_plan_error.try_set(None);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load capabilities: {}", e);
                    let _ = set_capabilities.try_set(None);
                    let _ = set_plan_error.try_set(Some(plan_unknown_message(&e)));
                }
            }
            let _ = set_load_error.try_set(failure);
            let _ = set_loading.try_set(false);
        });
    };
    load_section();

    let build_wiz_exclusion_config = move || {
        let mut entries = Vec::<BackupExclusionEntry>::new();
        if wiz_preset_temp_cache.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::TemporaryAndCache,
            ));
        }
        if wiz_preset_installers.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::InstallersAndArchives,
            ));
        }
        if wiz_preset_dev_deps.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::DeveloperDependencies,
            ));
        }
        if wiz_preset_os_meta.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::OsMetadata,
            ));
        }
        for rule in wiz_custom_rules.get_untracked() {
            entries.push(BackupExclusionEntry::Custom(rule));
        }
        for line in wiz_advanced_globs.get_untracked().lines() {
            let g = line.trim();
            if !g.is_empty() {
                entries.push(BackupExclusionEntry::Glob(g.to_string()));
            }
        }
        BackupExclusionConfig { entries }
    };

    let build_edit_exclusion_config = move || {
        let mut entries = Vec::<BackupExclusionEntry>::new();
        if edit_excl_preset_temp_cache.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::TemporaryAndCache,
            ));
        }
        if edit_excl_preset_installers.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::InstallersAndArchives,
            ));
        }
        if edit_excl_preset_dev_deps.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::DeveloperDependencies,
            ));
        }
        if edit_excl_preset_os_meta.get_untracked() {
            entries.push(BackupExclusionEntry::Preset(
                BackupExclusionPreset::OsMetadata,
            ));
        }
        for rule in edit_excl_custom_rules.get_untracked() {
            entries.push(BackupExclusionEntry::Custom(rule));
        }
        for line in edit_excl_globs.get_untracked().lines() {
            let g = line.trim();
            if !g.is_empty() {
                entries.push(BackupExclusionEntry::Glob(g.to_string()));
            }
        }
        BackupExclusionConfig { entries }
    };

    let reset_wizard = move || {
        set_show_wizard.set(false);
        set_wizard_step.set(1);
        set_config_name.set(String::new());
        set_source_dir.set(String::new());
        set_selected_storage_id.set(String::new());
        set_wiz_preset_temp_cache.set(false);
        set_wiz_preset_installers.set(false);
        set_wiz_preset_dev_deps.set(false);
        set_wiz_preset_os_meta.set(true);
        set_wiz_custom_rules.set(Vec::new());
        set_wiz_advanced_globs.set(String::new());
        set_wiz_advanced_expanded.set(false);
        set_wiz_preview_result.set(None);
        set_wiz_preview_error.set(None);
        set_form_cleanup_enabled.set(false);
        set_form_cleanup_days.set("30".to_string());
        set_form_error.set(None);
    };

    let on_add = move || {
        set_form_loading.set(true);
        set_form_error.set(None);

        let s = session.get_untracked();
        let local_device_id = s.local_device_id;

        spawn_local(async move {
            let device_id = match local_device_id {
                Some(id) => id,
                None => {
                    match tauri_invoke::<_, GetOrCreateLocalDeviceResponse>(
                        "get_or_create_device",
                        "display_name",
                        String::new(),
                    )
                    .await
                    {
                        Ok(dev) => {
                            set_session.update(|s| {
                                s.device_display_name = dev.display_name.clone();
                                s.local_device_id = Some(dev.id);
                                s.device_registered = true;
                                s.physical_device_id = dev.physical_device_id.clone();
                            });
                            dev.id
                        }
                        Err(e) => {
                            let _ = set_form_error.try_set(Some(format!(
                                "Failed to register device: {}",
                                e.user_message()
                            )));
                            let _ = set_form_loading.try_set(false);
                            return;
                        }
                    }
                }
            };

            let storage_id_str = selected_storage_id.get_untracked();
            let Ok(storage_id) = storage_id_str.parse::<Uuid>() else {
                let _ = set_form_error.try_set(Some("Please select a remote storage.".to_string()));
                let _ = set_form_loading.try_set(false);
                return;
            };

            let cleanup_type = if form_cleanup_enabled.get_untracked() {
                match parse_cleanup_days(&form_cleanup_days.get_untracked()) {
                    Ok(days) => CleanupType::DaysAfterLastBackup(days),
                    Err(message) => {
                        let _ = set_form_error.try_set(Some(message));
                        let _ = set_form_loading.try_set(false);
                        return;
                    }
                }
            } else {
                CleanupType::NoCleanup
            };

            let req = CreateBackupConfigUiRequest {
                storage_id,
                display_name: config_name.get_untracked(),
                local_device_id: device_id,
                source_directory: source_dir.get_untracked(),
                cleanup_type,
                exclusion_config: build_wiz_exclusion_config(),
            };

            match tauri_invoke::<_, CreateBackupConfigResponse>(
                "create_backup_config",
                "request",
                req,
            )
            .await
            {
                Ok(resp) => {
                    set_session.update(|s| {
                        if s.config_id.is_none() {
                            s.config_id = Some(resp.id);
                            s.source_directory = Some(source_dir.get_untracked());
                            s.storage_configured = true;
                        }
                    });
                    reset_wizard();
                    match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                        "list_all_backup_configs",
                    )
                    .await
                    {
                        Ok(resp) => {
                            let _ = set_configs.try_set(resp);
                        }
                        Err(e) => report_refresh_failure("your backups", &e),
                    }
                }
                Err(e) => {
                    let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    // Save a cleanup policy and refresh the list. A failed save keeps the edit row open
    // with the reason instead of closing as if it had worked.
    let save_cleanup = move |config_id: Uuid, new_cleanup: CleanupType| {
        set_cleanup_edit_loading.set(true);
        spawn_local(async move {
            let req = UpdateCleanupTypeRequest {
                id: config_id,
                cleanup_type: new_cleanup,
            };
            match tauri_invoke::<_, UpdateCleanupTypeResponse>(
                "update_cleanup_type",
                "request",
                req,
            )
            .await
            {
                Ok(_) => {
                    match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                        "list_all_backup_configs",
                    )
                    .await
                    {
                        Ok(resp) => {
                            let _ = set_configs.try_set(resp);
                        }
                        Err(e) => report_refresh_failure("your backups", &e),
                    }
                    let _ = set_editing_cleanup_id.try_set(None);
                }
                Err(e) => {
                    let _ = set_cleanup_edit_error.try_set(Some(format!(
                        "Couldn't save the cleanup setting. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_cleanup_edit_loading.try_set(false);
        });
    };

    // Turn a config on or off, then refresh the list. Failures are shown as a
    // toast (UX-FAIL-01); the card keeps its old state because the list isn't changed.
    let toggle_config = move |config_id: Uuid, is_active: bool| {
        spawn_local(async move {
            let req = ToggleBackupConfigRequest {
                id: config_id,
                is_active,
            };
            match tauri_invoke::<_, ToggleBackupConfigResponse>(
                "toggle_backup_config",
                "request",
                req,
            )
            .await
            {
                Ok(_) => match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                    "list_all_backup_configs",
                )
                .await
                {
                    Ok(resp) => {
                        let _ = set_configs.try_set(resp);
                    }
                    Err(e) => report_refresh_failure("your backups", &e),
                },
                Err(e) => {
                    let action = if is_active { "enable" } else { "disable" };
                    show_error_toast(format!(
                        "Couldn't {action} this backup. {}",
                        e.user_message()
                    ));
                }
            }
        });
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";
    let label_class = "block text-sm font-medium text-text-secondary mb-1.5";
    // The wizard error is about the fields on the visible step, so those fields
    // point at it (UX-A11Y-05).
    let wizard_invalid = move || aria_invalid(form_error.try_get().flatten().is_some());
    let wizard_describedby = move || {
        form_error
            .try_get()
            .flatten()
            .is_some()
            .then_some(WIZARD_ERROR_ID)
    };

    view! {
        <div>
            // UX-SAFE-06b: disabling stops scheduled backups for the folder, so confirm it.
            {move || confirm_disable.get().map(|(config_id, name)| view! {
                <ConfirmDialog
                    title="Disable this backup?"
                    body=disable_confirm_body(&name)
                    confirm_label=DISABLE_CONFIRM_LABEL
                    destructive=true
                    on_confirm=Callback::new(move |_| {
                        set_confirm_disable.set(None);
                        toggle_config(config_id, false);
                    })
                    on_cancel=Callback::new(move |_| set_confirm_disable.set(None))
                />
            })}
            // Item 13: confirm before cleanup deletes local files sooner than before.
            {move || pending_cleanup.get().map(|(config_id, new_cleanup, folder)| {
                let days = match new_cleanup {
                    CleanupType::DaysAfterLastBackup(d) => d,
                    CleanupType::NoCleanup => 0,
                };
                view! {
                    <ConfirmDialog
                        title="Delete local copies after backup?"
                        body=cleanup_confirm_body(&folder, days)
                        confirm_label="Confirm cleanup"
                        destructive=true
                        on_confirm=Callback::new(move |_| {
                            set_pending_cleanup.set(None);
                            save_cleanup(config_id, new_cleanup.clone());
                        })
                        on_cancel=Callback::new(move |_| set_pending_cleanup.set(None))
                    />
                }
            })}
            {move || confirm_create_cleanup.get().then(|| {
                let days = parse_cleanup_days(&form_cleanup_days.get_untracked()).unwrap_or_default();
                view! {
                    <ConfirmDialog
                        title="Delete local copies after backup?"
                        body=cleanup_confirm_body(&source_dir.get_untracked(), days)
                        confirm_label="Confirm cleanup"
                        destructive=true
                        on_confirm=Callback::new(move |_| {
                            set_confirm_create_cleanup.set(false);
                            on_add();
                        })
                        on_cancel=Callback::new(move |_| set_confirm_create_cleanup.set(false))
                    />
                }
            })}
            {move || plan_error.get().map(|msg| view! {
                <LoadError message=msg on_retry=Callback::new(move |_| load_section()) />
            })}

            <UnreadableFolders
                folders=unreadable.into()
                on_turn_off=Callback::new(move |id: Uuid| turn_off_unreadable(id, set_unreadable))
            />

            <div class="flex items-center justify-between mb-4">
                <h3 class="text-lg font-semibold">"Backup Configs"</h3>
                {move || if show_wizard.get() {
                    view! {
                        <button
                            class="text-sm font-medium text-primary-light hover:text-primary transition-colors"
                            on:click=move |_| reset_wizard()
                        >
                            "Cancel"
                        </button>
                    }.into_any()
                } else if can_add_config.get() {
                    view! {
                        <button
                            class="text-sm font-medium text-primary-light hover:text-primary transition-colors"
                            on:click=move |_| open_wizard()
                        >
                            "+ Add Config"
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <LimitNote
                            message=LimitKind::MaxBackupConfigs.default_message(max_configs.get())
                            upgrade_url=upgrade_url
                            test_id="config-limit-note"
                        />
                    }.into_any()
                }}
            </div>

            // 5-step wizard
            {move || show_wizard.get().then(|| {
                let step = wizard_step.get();
                view! {
                    <div class="mb-6 p-4 bg-bg/50 border border-border rounded-xl space-y-4" data-testid="config-wizard">
                        // Step indicator
                        <div class="flex items-center justify-between text-xs text-text-secondary">
                            {[("1","Source"),("2","Storage"),("3","Exclusions"),("4","Cleanup"),("5","Review")].iter().enumerate().map(|(i, (n, label))| {
                                let s = i as u8 + 1;
                                let active = step == s;
                                let done = step > s;
                                let cls = if active { "font-semibold text-primary" } else if done { "text-text-secondary/60" } else { "text-text-secondary/40" };
                                view! {
                                    <span class=cls>
                                        {*n}"·"{*label}
                                    </span>
                                }
                            }).collect_view()}
                        </div>

                        // Step content
                        {
                            if step == 1 {
                                view! {
                                    <div class="space-y-3">
                                        <div>
                                            <label class=label_class for="wizard-config-name">"Config Name"</label>
                                            <input type="text" id="wizard-config-name" class=input_class placeholder="My Backup Config"
                                                aria-invalid=wizard_invalid
                                                aria-describedby=wizard_describedby
                                                prop:value=move || config_name.get()
                                                on:input=move |ev| set_config_name.set(event_target_value(&ev)) />
                                        </div>
                                        <div>
                                            <label class=label_class for="wizard-source-dir">"Folder to protect"</label>
                                            <div class="flex gap-2">
                                                <input type="text" id="wizard-source-dir" class=input_class placeholder="/Users/you/Documents"
                                                    aria-invalid=wizard_invalid
                                                    aria-describedby=wizard_describedby
                                                    prop:value=move || source_dir.get()
                                                    on:input=move |ev| set_source_dir.set(event_target_value(&ev)) />
                                                <button type="button"
                                                    class="flex-shrink-0 px-3 py-2 bg-primary-tint border border-primary-glow rounded-xl text-primary text-sm font-medium hover:bg-primary-tint transition-all"
                                                    on:click=move |_| {
                                                        spawn_local(async move {
                                                            match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                                                                Ok(Some(path)) => {
                                                                    let _ = set_source_dir.try_set(path);
                                                                }
                                                                // The user closed the picker without choosing.
                                                                Ok(None) => {}
                                                                Err(e) => {
                                                                    let _ = set_form_error.try_set(Some(format!(
                                                                        "Couldn't open the folder picker. {}",
                                                                        e.user_message()
                                                                    )));
                                                                }
                                                            }
                                                        });
                                                    }
                                                >"Browse"</button>
                                            </div>
                                            // Quick picks
                                            <div class="flex flex-wrap gap-1.5 mt-2">
                                                {["Home","Desktop","Documents","Pictures","Downloads"].iter().map(|label| {
                                                    let lbl = *label;
                                                    view! {
                                                        <button type="button"
                                                            class="text-xs px-2 py-1 rounded-lg bg-elevation-1 border border-border text-text-secondary hover:text-primary hover:border-primary-glow transition-all"
                                                            on:click=move |_| {
                                                                let dir = lbl.to_string();
                                                                spawn_local(async move {
                                                                    // Resolve to absolute path without opening any file picker
                                                                    match tauri_invoke::<_, String>("resolve_standard_dir", "dir", dir).await {
                                                                        Ok(path) => {
                                                                            let _ = set_source_dir.try_set(path);
                                                                        }
                                                                        Err(e) => {
                                                                            let _ = set_form_error.try_set(Some(format!(
                                                                                "Couldn't find that folder. {}",
                                                                                e.user_message()
                                                                            )));
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                        >{lbl}</button>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </div>
                                    </div>
                                }.into_any()
                            } else if step == 2 {
                                // A new folder can't use a storage type this version
                                // doesn't know, so such storages aren't offered.
                                let storage_list: Vec<_> = storages
                                    .get()
                                    .into_iter()
                                    .filter(|s| s.storage_type.is_supported())
                                    .collect();
                                view! {
                                    <div>
                                        <label class=label_class>"Remote Storage"</label>
                                        {if storage_list.is_empty() {
                                            view! {
                                                <p class="text-sm text-text-secondary">"No storages configured. Add a remote storage in the section above first."</p>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <select class=input_class
                                                    aria-invalid=wizard_invalid
                                                    aria-describedby=wizard_describedby
                                                    on:change=move |ev| set_selected_storage_id.set(event_target_value(&ev))
                                                >
                                                    <option value="" disabled selected>"Select a storage..."</option>
                                                    {storage_list.into_iter().map(|s| {
                                                        let id = s.id.to_string();
                                                        let label = storage_option_label(&s.name, &s.storage_type);
                                                        let selected = selected_storage_id.get() == id;
                                                        view! { <option value={id} selected=selected>{label}</option> }
                                                    }).collect_view()}
                                                </select>
                                            }.into_any()
                                        }}
                                    </div>
                                }.into_any()
                            } else if step == 3 {
                                view! {
                                    <div class="space-y-4">
                                        <div>
                                            <p class=label_class>"Preset exclusions"</p>
                                            <div class="space-y-1.5">
                                                {[
                                                    (wiz_preset_os_meta, set_wiz_preset_os_meta, "OS metadata (.DS_Store, desktop.ini)"),
                                                    (wiz_preset_temp_cache, set_wiz_preset_temp_cache, "Temporary files & caches"),
                                                    (wiz_preset_installers, set_wiz_preset_installers, "Installers & archives (.dmg, .zip, .pkg…)"),
                                                    (wiz_preset_dev_deps, set_wiz_preset_dev_deps, "Developer dependencies (node_modules, target, .venv…)"),
                                                ].into_iter().map(|(sig, set_sig, lbl)| {
                                                    view! {
                                                        <label class="flex items-center gap-2 cursor-pointer select-none text-sm text-text-secondary">
                                                            <input type="checkbox" class="w-4 h-4 accent-primary"
                                                                prop:checked=move || sig.get()
                                                                on:change=move |ev| {
                                                                    let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                        return;
                                                                    };
                                                                    set_sig.set(checked);
                                                                }
                                                            />
                                                            {lbl}
                                                        </label>
                                                    }
                                                }).collect_view()}
                                            </div>
                                        </div>

                                        // Custom rules
                                        <div>
                                            <div class="flex items-center justify-between mb-1.5">
                                                <p class=label_class style="margin-bottom:0">"Custom rules"</p>
                                                <button type="button"
                                                    class="text-xs text-primary-light hover:text-primary transition-colors"
                                                    on:click=move |_| {
                                                        let mut rules = wiz_custom_rules.get_untracked();
                                                        rules.push(BackupExclusionRule {
                                                            id: uuid::Uuid::now_v7().to_string(),
                                                            enabled: true,
                                                            kind: BackupExclusionRuleKind::FileExtension,
                                                            value: String::new(),
                                                        });
                                                        set_wiz_custom_rules.set(rules);
                                                    }
                                                >"+ Add rule"</button>
                                            </div>
                                            {move || {
                                                let rules = wiz_custom_rules.get();
                                                if rules.is_empty() {
                                                    view! { <p class="text-xs text-text-secondary/60">"No custom rules."</p> }.into_any()
                                                } else {
                                                    view! {
                                                        <div class="space-y-2">
                                                            {rules.into_iter().enumerate().map(|(idx, rule)| {
                                                                let rule_id = rule.id.clone();
                                                                let kind_val = format!("{:?}", rule.kind);
                                                                let value_val = rule.value.clone();
                                                                let enabled = rule.enabled;
                                                                view! {
                                                                    <div class="flex items-center gap-2">
                                                                        <input type="checkbox" class="w-4 h-4 accent-primary flex-shrink-0"
                                                                            aria-label="Rule enabled"
                                                                            prop:checked=enabled
                                                                            on:change=move |ev| {
                                                                                let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                                    return;
                                                                                };
                                                                                let mut rules = wiz_custom_rules.get_untracked();
                                                                                if let Some(r) = rules.get_mut(idx) {
                                                                                    r.enabled = checked;
                                                                                }
                                                                                set_wiz_custom_rules.set(rules);
                                                                            }
                                                                        />
                                                                        <select class="bg-input border border-border rounded-lg px-2 py-1.5 text-text-primary text-xs flex-shrink-0"
                                                                            on:change=move |ev| {
                                                                                let val = event_target_value(&ev);
                                                                                let kind = match val.as_str() {
                                                                                    "FolderName" => BackupExclusionRuleKind::FolderName,
                                                                                    "FileOrFolderName" => BackupExclusionRuleKind::FileOrFolderName,
                                                                                    "PathContains" => BackupExclusionRuleKind::PathContains,
                                                                                    _ => BackupExclusionRuleKind::FileExtension,
                                                                                };
                                                                                let mut rules = wiz_custom_rules.get_untracked();
                                                                                if let Some(r) = rules.get_mut(idx) {
                                                                                    r.kind = kind;
                                                                                }
                                                                                set_wiz_custom_rules.set(rules);
                                                                            }
                                                                        >
                                                                            <option value="FileExtension" selected={kind_val == "FileExtension"}>"File ext"</option>
                                                                            <option value="FolderName" selected={kind_val == "FolderName"}>"Folder name"</option>
                                                                            <option value="FileOrFolderName" selected={kind_val == "FileOrFolderName"}>"Name"</option>
                                                                            <option value="PathContains" selected={kind_val == "PathContains"}>"Path contains"</option>
                                                                        </select>
                                                                        <input type="text" class="flex-1 bg-input border border-border rounded-lg px-2 py-1.5 text-text-primary text-xs"
                                                                            aria-label="Rule pattern"
                                                                            placeholder="e.g. log"
                                                                            prop:value=value_val
                                                                            on:input=move |ev| {
                                                                                let val = event_target_value(&ev);
                                                                                let mut rules = wiz_custom_rules.get_untracked();
                                                                                if let Some(r) = rules.get_mut(idx) {
                                                                                    r.value = val;
                                                                                }
                                                                                set_wiz_custom_rules.set(rules);
                                                                            }
                                                                        />
                                                                        <button type="button"
                                                                            class="text-xs text-error hover:text-error/80 transition-colors flex-shrink-0"
                                                                            on:click=move |_| {
                                                                                let rid = rule_id.clone();
                                                                                let mut rules = wiz_custom_rules.get_untracked();
                                                                                rules.retain(|r| r.id != rid);
                                                                                set_wiz_custom_rules.set(rules);
                                                                            }
                                                                        >"✕"</button>
                                                                    </div>
                                                                }
                                                            }).collect_view()}
                                                        </div>
                                                    }.into_any()
                                                }
                                            }}
                                        </div>

                                        // Advanced globs
                                        <div>
                                            <button type="button"
                                                class="text-xs text-text-secondary hover:text-primary transition-colors"
                                                on:click=move |_| set_wiz_advanced_expanded.update(|v| *v = !*v)
                                            >
                                                {move || if wiz_advanced_expanded.get() { "▾ Advanced glob patterns" } else { "▸ Advanced glob patterns" }}
                                            </button>
                                            {move || wiz_advanced_expanded.get().then(|| view! {
                                                <textarea
                                                    class="mt-2 w-full bg-input border border-border rounded-xl px-3 py-2 text-text-primary text-xs font-mono focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all resize-none"
                                                    rows="4"
                                                    placeholder="**/*.log&#10;**/build/**"
                                                    prop:value=move || wiz_advanced_globs.get()
                                                    on:input=move |ev| set_wiz_advanced_globs.set(event_target_value(&ev))
                                                ></textarea>
                                            })}
                                        </div>

                                        // Preview
                                        <div>
                                            <button type="button"
                                                class="text-xs font-medium px-3 py-1.5 rounded-lg bg-primary-tint border border-primary-glow text-primary hover:bg-primary-tint/80 transition-all disabled:opacity-50"
                                                disabled=move || wiz_preview_loading.get() || source_dir.get().is_empty()
                                                on:click=move |_| {
                                                    if source_dir.get_untracked().is_empty() { return; }
                                                    set_wiz_preview_loading.set(true);
                                                    set_wiz_preview_error.set(None);
                                                    let req = PreviewBackupExclusionsRequest {
                                                        source_directory: source_dir.get_untracked(),
                                                        exclusions: build_wiz_exclusion_config(),
                                                        sample_limit: 10,
                                                    };
                                                    spawn_local(async move {
                                                        match tauri_invoke::<_, PreviewBackupExclusionsResponse>(
                                                            "preview_backup_exclusions", "request", req,
                                                        ).await {
                                                            Ok(r) => set_wiz_preview_result.set(Some(r)),
                                                            Err(e) => set_wiz_preview_error.set(Some(e.user_message().to_string())),
                                                        }
                                                        set_wiz_preview_loading.set(false);
                                                    });
                                                }
                                            >
                                                {move || if wiz_preview_loading.get() { "Previewing…" } else { "Preview exclusions" }}
                                            </button>
                                            {move || wiz_preview_error.get().map(|e| view! {
                                                <p class="text-xs text-error mt-1">{e}</p>
                                            })}
                                            {move || wiz_preview_result.get().map(|r| view! {
                                                <div class="mt-2 p-3 rounded-xl bg-elevation-1 border border-elevation-1-border text-xs space-y-1">
                                                    <p class="text-text-primary">
                                                        <span class="text-success font-medium">{r.included_files}" files included"</span>
                                                        " · "
                                                        <span class="text-error font-medium">{r.excluded_files}" excluded"</span>
                                                    </p>
                                                    <p class="text-text-secondary">"Excluded bytes: "{format_bytes(r.excluded_bytes)}</p>
                                                    {(!r.sample_excluded_files.is_empty()).then(|| view! {
                                                        <div class="mt-1">
                                                            <p class="text-text-secondary/70 mb-0.5">"Sample excluded:"</p>
                                                            {r.sample_excluded_files.into_iter().map(|f| view! {
                                                                <p class="truncate text-text-secondary/60 font-mono">{f.path}</p>
                                                            }).collect_view()}
                                                        </div>
                                                    })}
                                                </div>
                                            })}
                                        </div>
                                    </div>
                                }.into_any()
                            } else if step == 4 {
                                view! {
                                    <div>
                                        <label class=label_class>"Local File Cleanup"</label>
                                        <div class="flex items-center gap-3 mb-2">
                                            <label class="flex items-center gap-2 cursor-pointer select-none text-sm text-text-secondary">
                                                <input type="checkbox" class="w-4 h-4 accent-primary"
                                                    prop:checked=move || form_cleanup_enabled.get()
                                                    on:change=move |ev| {
                                                        let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                            return;
                                                        };
                                                        set_form_cleanup_enabled.set(checked);
                                                    }
                                                />
                                                "Delete local files after backup"
                                            </label>
                                        </div>
                                        {move || form_cleanup_enabled.get().then(|| view! {
                                            <div class="flex items-center gap-2">
                                                <input type="number" min="1" max="3650" class=input_class placeholder="30"
                                                    aria-label="Days after backup before deleting local files"
                                                    aria-invalid=wizard_invalid
                                                    aria-describedby=wizard_describedby
                                                    prop:value=move || form_cleanup_days.get()
                                                    on:input=move |ev| set_form_cleanup_days.set(event_target_value(&ev)) />
                                                <span class="text-sm text-text-secondary flex-shrink-0">"days after backup"</span>
                                            </div>
                                        })}
                                        <p class="text-xs text-text-secondary mt-1">"Files are only deleted once they have been safely backed up for the configured number of days."</p>
                                    </div>
                                }.into_any()
                            } else {
                                // Step 5: Review
                                let name_val = config_name.get();
                                let dir_val = source_dir.get();
                                let storage_val = {
                                    let sid = selected_storage_id.get();
                                    storages.get().into_iter().find(|s| s.id.to_string() == sid)
                                        .map(|s| storage_option_label(&s.name, &s.storage_type))
                                        .unwrap_or_else(|| "—".to_string())
                                };
                                let cleanup_val = if form_cleanup_enabled.get() {
                                    format!("Delete after {} days", form_cleanup_days.get())
                                } else {
                                    "No cleanup".to_string()
                                };
                                let excl_config = BackupExclusionConfig {
                                    entries: {
                                        let mut v = Vec::new();
                                        if wiz_preset_temp_cache.get() { v.push(BackupExclusionEntry::Preset(BackupExclusionPreset::TemporaryAndCache)); }
                                        if wiz_preset_installers.get() { v.push(BackupExclusionEntry::Preset(BackupExclusionPreset::InstallersAndArchives)); }
                                        if wiz_preset_dev_deps.get() { v.push(BackupExclusionEntry::Preset(BackupExclusionPreset::DeveloperDependencies)); }
                                        if wiz_preset_os_meta.get() { v.push(BackupExclusionEntry::Preset(BackupExclusionPreset::OsMetadata)); }
                                        v
                                    }
                                };
                                let excl_label = excl_config.summary_label();
                                let custom_count = wiz_custom_rules.get().len();
                                let excl_summary = if custom_count > 0 {
                                    format!("{}, {} custom rule{}", excl_label, custom_count, if custom_count == 1 { "" } else { "s" })
                                } else {
                                    excl_label
                                };
                                view! {
                                    <div class="space-y-2 text-sm">
                                        <div class="flex gap-2"><span class="text-text-secondary/70 w-24 flex-shrink-0">"Name:"</span><span class="text-text-primary">{name_val}</span></div>
                                        <div class="flex gap-2"><span class="text-text-secondary/70 w-24 flex-shrink-0">"Source:"</span><span class="text-text-primary font-mono text-xs">{dir_val}</span></div>
                                        <div class="flex gap-2"><span class="text-text-secondary/70 w-24 flex-shrink-0">"Storage:"</span><span class="text-text-primary">{storage_val}</span></div>
                                        <div class="flex gap-2"><span class="text-text-secondary/70 w-24 flex-shrink-0">"Exclusions:"</span><span class="text-text-primary">{excl_summary}</span></div>
                                        <div class="flex gap-2"><span class="text-text-secondary/70 w-24 flex-shrink-0">"Cleanup:"</span><span class="text-text-primary">{cleanup_val}</span></div>
                                    </div>
                                }.into_any()
                            }
                        }

                        // Error
                        {move || form_error.try_get().flatten().map(|e| view! {
                            <ErrorAlert message=e class="mb-0" id=WIZARD_ERROR_ID />
                        })}

                        // Navigation
                        <div class="flex items-center gap-3 pt-2">
                            {move || (wizard_step.get() > 1).then(|| view! {
                                <button type="button"
                                    class="text-sm px-4 py-2 rounded-xl border border-border text-text-secondary hover:text-text-primary hover:border-border/80 transition-all"
                                    on:click=move |_| set_wizard_step.update(|s| *s = s.saturating_sub(1))
                                >"Back"</button>
                            })}
                            {move || {
                                let step = wizard_step.get();
                                if step < 5 {
                                    view! {
                                        <button type="button"
                                            class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint"
                                            on:click=move |_| {
                                                let s = wizard_step.get_untracked();
                                                // Validate current step
                                                let err = match s {
                                                    1 => {
                                                        if config_name.get_untracked().trim().is_empty() {
                                                            Some("Config name is required.".to_string())
                                                        } else if source_dir.get_untracked().trim().is_empty() {
                                                            Some("Source directory is required.".to_string())
                                                        } else { None }
                                                    }
                                                    2 => {
                                                        if selected_storage_id.get_untracked().is_empty() {
                                                            Some("Please select a remote storage.".to_string())
                                                        } else { None }
                                                    }
                                                    4 if form_cleanup_enabled.get_untracked() => {
                                                        parse_cleanup_days(&form_cleanup_days.get_untracked()).err()
                                                    }
                                                    _ => None,
                                                };
                                                if let Some(e) = err {
                                                    set_form_error.set(Some(e));
                                                } else {
                                                    set_form_error.set(None);
                                                    set_wizard_step.update(|s| *s = (*s + 1).min(5));
                                                }
                                            }
                                        >"Continue"</button>
                                    }.into_any()
                                } else {
                                    view! {
                                        <button type="button"
                                            class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                            disabled=move || form_loading.try_get().unwrap_or(false)
                                            on:click=move |_| {
                                                // Turning cleanup on deletes local files: confirm first.
                                                if form_cleanup_enabled.get_untracked() {
                                                    set_confirm_create_cleanup.set(true);
                                                } else {
                                                    on_add();
                                                }
                                            }
                                        >
                                            {move || if form_loading.try_get().unwrap_or(false) { "Creating…" } else { "Create Config" }}
                                        </button>
                                    }.into_any()
                                }
                            }}
                        </div>
                    </div>
                }
            })}

            // Config cards (job card style, consistent with backup page)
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
                                            <div class="h-3 bg-bg rounded w-2/3"></div>
                                        </div>
                                    </div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }
                if let Some(message) = load_error.get() {
                    return view! {
                        <LoadError message=message on_retry=Callback::new(move |_| load_section()) />
                    }.into_any();
                }

                let physical_device_id = session.get().physical_device_id.clone();
                let mut list = configs.get();
                let device_list = devices.get();

                if list.is_empty() {
                    return view! { <p class="text-text-secondary text-sm">"No backup configs yet."</p> }.into_any();
                }

                list.sort_by(|a, b| {
                    let a_current = a.physical_device_id.as_deref() == Some(physical_device_id.as_str());
                    let b_current = b.physical_device_id.as_deref() == Some(physical_device_id.as_str());
                    b_current.cmp(&a_current)
                        .then(b.is_active.cmp(&a.is_active))
                });

                view! {
                    <div class="space-y-4">
                        {list.into_iter().map(|c| {
                            let is_active = c.is_active;
                            let config_id = c.config_id;
                            let display_name = c.display_name.clone();
                            let display_name2 = display_name.clone();
                            let display_name_for_disable = display_name.clone();
                            let source_dir = c.source_directory.clone();
                            let storage_type = format!("{}", c.storage_type);
                            let icon = storage_type_icon(&c.storage_type);
                            let cleanup_type = c.cleanup_type.clone();
                            let cleanup_type_for_edit = cleanup_type.clone();
                            let cleanup_type_for_save = cleanup_type.clone();
                            let source_dir_for_cleanup = source_dir.clone();
                            let device_label = folder_device_name(&c, &device_list);
                            let card_opacity = if is_active { "" } else { "opacity-60" };
                            let exclusion_summary_label = c.exclusion_config.summary_label();
                            let c_excl = c.exclusion_config.clone();

                            view! {
                                <div class={format!("glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-4 md:p-5 hover-lift {}", card_opacity)}>
                                    // Header: icon + name + badge
                                    <div class="flex items-start gap-3">
                                        <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center flex-shrink-0 mt-0.5"
                                            inner_html=icon
                                        ></div>
                                        <div class="flex-1 min-w-0">
                                            <div class="flex items-center gap-2 mb-1">
                                                {move || {
                                                    let dn = display_name2.clone();
                                                    if renaming_id.get() == Some(config_id) {
                                                        view! {
                                                            <form
                                                                class="flex items-center gap-1.5 flex-1 min-w-0"
                                                                on:submit=move |ev| {
                                                                    ev.prevent_default();
                                                                    let new_name = rename_value.get_untracked();
                                                                    if new_name.trim().is_empty() { return; }
                                                                    set_rename_loading.set(true);
                                                                    spawn_local(async move {
                                                                        let req = RenameBackupConfigRequest {
                                                                            id: config_id,
                                                                            display_name: new_name,
                                                                        };
                                                                        match tauri_invoke::<_, RenameBackupConfigResponse>(
                                                                            "rename_backup_config",
                                                                            "request",
                                                                            req,
                                                                        ).await {
                                                                            Ok(_) => {
                                                                                match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                                                                                    "list_all_backup_configs",
                                                                                ).await {
                                                                                    Ok(resp) => {
                                                                                        let _ = set_configs.try_set(resp);
                                                                                    }
                                                                                    Err(e) => report_refresh_failure("your backups", &e),
                                                                                }
                                                                                let _ = set_renaming_id.try_set(None);
                                                                            }
                                                                            // Keep the rename box open so the new name isn't lost.
                                                                            Err(e) => show_error_toast(format!(
                                                                                "Couldn't rename this backup. {}",
                                                                                e.user_message()
                                                                            )),
                                                                        }
                                                                        let _ = set_rename_loading.try_set(false);
                                                                    });
                                                                }
                                                            >
                                                                <input
                                                                    type="text"
                                                                    aria-label="Config name"
                                                                    class="flex-1 min-w-0 bg-input border border-primary rounded-lg px-2 py-0.5 text-sm font-semibold focus:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                                                                    prop:value=move || rename_value.get()
                                                                    on:input=move |ev| set_rename_value.set(event_target_value(&ev))
                                                                    autofocus
                                                                />
                                                                <button
                                                                    type="submit"
                                                                    class="text-xs px-2 py-1 rounded-lg bg-primary text-white font-medium hover:opacity-90 disabled:opacity-50 flex-shrink-0"
                                                                    disabled=move || rename_loading.get()
                                                                >
                                                                    {move || if rename_loading.get() { "..." } else { "Save" }}
                                                                </button>
                                                                <button
                                                                    type="button"
                                                                    class="text-xs px-2 py-1 rounded-lg text-text-secondary hover:bg-elevation-1-border flex-shrink-0"
                                                                    on:click=move |_| { set_renaming_id.set(None); }
                                                                >
                                                                    "Cancel"
                                                                </button>
                                                            </form>
                                                        }.into_any()
                                                    } else {
                                                        let dn2 = dn.clone();
                                                        view! {
                                                            <h4 class="text-sm md:text-base font-semibold truncate min-w-0">
                                                                // A real button so keyboard users can rename too (UX-A11Y-02).
                                                                <button
                                                                    type="button"
                                                                    class="max-w-full truncate text-left font-semibold cursor-pointer hover:text-primary transition-colors"
                                                                    title="Click to rename"
                                                                    on:click=move |_| {
                                                                        set_rename_value.set(dn2.clone());
                                                                        set_renaming_id.set(Some(config_id));
                                                                    }
                                                                >
                                                                    {dn}
                                                                </button>
                                                            </h4>
                                                        }.into_any()
                                                    }
                                                }}
                                                {if is_active {
                                                    view! {
                                                        <span class="inline-flex items-center gap-1 px-2 py-0.5 rounded-full text-[10px] font-medium bg-success-tint text-success flex-shrink-0">
                                                            <span class="w-1.5 h-1.5 rounded-full bg-success"></span>
                                                            "Active"
                                                        </span>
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
                                            <div class="text-xs text-text-secondary mb-2">
                                                <span class="text-text-secondary/70">"Source: "</span>
                                                <span class="md:hidden">{short_path(&source_dir)}</span>
                                                <span class="hidden md:inline">{source_dir}</span>
                                            </div>
                                            <div class="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-text-secondary">
                                                <span>{format!("Storage: {}", storage_type)}</span>
                                                <span class="text-border">"·"</span>
                                                <span>{format!("Device: {device_label}")}</span>
                                                <span class="text-border">"·"</span>
                                                <span>"Encryption: AES-256-GCM"</span>
                                            </div>
                                            // Cleanup row
                                            <div class="mt-1.5">
                                        {move || {
                                            if editing_cleanup_id.get() == Some(config_id) {
                                                let old_cleanup = cleanup_type_for_save.clone();
                                                let folder = source_dir_for_cleanup.clone();
                                                view! {
                                                    <div class="flex flex-wrap items-center gap-2">
                                                        <label class="flex items-center gap-2 text-xs text-text-secondary cursor-pointer select-none">
                                                            <input
                                                                type="checkbox"
                                                                class="w-3.5 h-3.5 accent-primary"
                                                                prop:checked=move || editing_cleanup_enabled.get()
                                                                on:change=move |ev| {
                                                                    let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                        return;
                                                                    };
                                                                    set_editing_cleanup_enabled.set(checked);
                                                                }
                                                            />
                                                            "Delete after"
                                                        </label>
                                                        {move || editing_cleanup_enabled.get().then(|| view! {
                                                            <input
                                                                type="number"
                                                                min="1"
                                                                max="3650"
                                                                class="w-16 bg-input border border-border rounded-lg px-2 py-0.5 text-xs focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary"
                                                                aria-label="Days after last backup"
                                                                aria-invalid=move || aria_invalid(cleanup_edit_error.get().is_some())
                                                                aria-describedby=move || cleanup_edit_error.get().is_some().then_some(CLEANUP_EDIT_ERROR_ID)
                                                                prop:value=move || editing_cleanup_days.get()
                                                                on:input=move |ev| set_editing_cleanup_days.set(event_target_value(&ev))
                                                            />
                                                            <span class="text-xs text-text-secondary">"days"</span>
                                                        })}
                                                        <button
                                                            type="button"
                                                            class="text-xs px-2 py-1 rounded-lg bg-primary text-white font-medium hover:opacity-90 disabled:opacity-50"
                                                            disabled=move || cleanup_edit_loading.get()
                                                            on:click=move |_| {
                                                                let new_cleanup = if editing_cleanup_enabled.get_untracked() {
                                                                    match parse_cleanup_days(&editing_cleanup_days.get_untracked()) {
                                                                        Ok(days) => CleanupType::DaysAfterLastBackup(days),
                                                                        Err(message) => {
                                                                            set_cleanup_edit_error.set(Some(message));
                                                                            return;
                                                                        }
                                                                    }
                                                                } else {
                                                                    CleanupType::NoCleanup
                                                                };
                                                                set_cleanup_edit_error.set(None);
                                                                // Deleting local files sooner than before needs a confirmation.
                                                                if cleanup_needs_confirmation(&old_cleanup, &new_cleanup) {
                                                                    set_pending_cleanup.set(Some((config_id, new_cleanup, folder.clone())));
                                                                } else {
                                                                    save_cleanup(config_id, new_cleanup);
                                                                }
                                                            }
                                                        >
                                                            {move || if cleanup_edit_loading.get() { "..." } else { "Save" }}
                                                        </button>
                                                        <button
                                                            type="button"
                                                            class="text-xs px-2 py-1 rounded-lg text-text-secondary hover:bg-elevation-1-border"
                                                            on:click=move |_| {
                                                                set_cleanup_edit_error.set(None);
                                                                set_editing_cleanup_id.set(None);
                                                            }
                                                        >
                                                            "Cancel"
                                                        </button>
                                                        {move || cleanup_edit_error.get().map(|e| view! {
                                                            <p role="alert" id=CLEANUP_EDIT_ERROR_ID class="w-full text-xs text-error">{e}</p>
                                                        })}
                                                    </div>
                                                }.into_any()
                                            } else {
                                                let cleanup_label = cleanup_policy_label(&cleanup_type);
                                                let ct = cleanup_type_for_edit.clone();
                                                view! {
                                                    <div class="flex items-center gap-2">
                                                        <span class="text-xs text-text-secondary">
                                                            <span class="text-text-secondary/70">"Cleanup: "</span>
                                                            {cleanup_label}
                                                        </span>
                                                        <button
                                                            type="button"
                                                            class="text-xs text-primary-light hover:text-primary transition-colors"
                                                            on:click=move |_| {
                                                                match &ct {
                                                                    CleanupType::NoCleanup => {
                                                                        set_editing_cleanup_enabled.set(false);
                                                                        set_editing_cleanup_days.set("30".to_string());
                                                                    }
                                                                    CleanupType::DaysAfterLastBackup(d) => {
                                                                        set_editing_cleanup_enabled.set(true);
                                                                        set_editing_cleanup_days.set(d.to_string());
                                                                    }
                                                                }
                                                                set_cleanup_edit_error.set(None);
                                                                set_editing_cleanup_id.set(Some(config_id));
                                                            }
                                                        >
                                                            "Edit"
                                                        </button>
                                                    </div>
                                                }.into_any()
                                            }
                                        }}
                                            </div>
                                            // Exclusion row
                                            <div class="mt-1.5">
                                                {move || {
                                                    if editing_exclusions_id.get() == Some(config_id) {
                                                        // Edit panel
                                                        view! {
                                                            <div class="space-y-3 p-3 bg-elevation-0 rounded-xl border border-border">
                                                                <p class="text-xs font-medium text-text-primary">"Edit Exclusions"</p>
                                                                // Presets
                                                                <div class="space-y-1.5">
                                                                    <p class="text-xs text-text-secondary/70">"Presets"</p>
                                                                    <label class="flex items-center gap-2 text-xs text-text-secondary cursor-pointer select-none">
                                                                        <input type="checkbox" class="w-3.5 h-3.5 accent-primary"
                                                                            prop:checked=move || edit_excl_preset_temp_cache.get()
                                                                            on:change=move |ev| {
                                                                                let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                                    return;
                                                                                };
                                                                                set_edit_excl_preset_temp_cache.set(checked);
                                                                            }
                                                                        />
                                                                        "Temp & cache files"
                                                                    </label>
                                                                    <label class="flex items-center gap-2 text-xs text-text-secondary cursor-pointer select-none">
                                                                        <input type="checkbox" class="w-3.5 h-3.5 accent-primary"
                                                                            prop:checked=move || edit_excl_preset_installers.get()
                                                                            on:change=move |ev| {
                                                                                let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                                    return;
                                                                                };
                                                                                set_edit_excl_preset_installers.set(checked);
                                                                            }
                                                                        />
                                                                        "Installers & archives"
                                                                    </label>
                                                                    <label class="flex items-center gap-2 text-xs text-text-secondary cursor-pointer select-none">
                                                                        <input type="checkbox" class="w-3.5 h-3.5 accent-primary"
                                                                            prop:checked=move || edit_excl_preset_dev_deps.get()
                                                                            on:change=move |ev| {
                                                                                let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                                    return;
                                                                                };
                                                                                set_edit_excl_preset_dev_deps.set(checked);
                                                                            }
                                                                        />
                                                                        "Developer dependencies"
                                                                    </label>
                                                                    <label class="flex items-center gap-2 text-xs text-text-secondary cursor-pointer select-none">
                                                                        <input type="checkbox" class="w-3.5 h-3.5 accent-primary"
                                                                            prop:checked=move || edit_excl_preset_os_meta.get()
                                                                            on:change=move |ev| {
                                                                                let Some(checked) = crate::components::common::event_checked(&ev) else {
                                                                                    return;
                                                                                };
                                                                                set_edit_excl_preset_os_meta.set(checked);
                                                                            }
                                                                        />
                                                                        "OS metadata"
                                                                    </label>
                                                                </div>
                                                                // Custom rules
                                                                <div class="space-y-1.5">
                                                                    <div class="flex items-center justify-between">
                                                                        <p class="text-xs text-text-secondary/70">"Custom rules"</p>
                                                                        <button type="button"
                                                                            class="text-xs text-primary hover:text-primary/80 transition-colors"
                                                                            on:click=move |_| {
                                                                                let new_rule = BackupExclusionRule {
                                                                                    id: Uuid::now_v7().to_string(),
                                                                                    enabled: true,
                                                                                    kind: BackupExclusionRuleKind::FileExtension,
                                                                                    value: String::new(),
                                                                                };
                                                                                set_edit_excl_custom_rules.update(|rules| rules.push(new_rule));
                                                                            }
                                                                        >"+ Add rule"</button>
                                                                    </div>
                                                                    {move || {
                                                                        let rules = edit_excl_custom_rules.get();
                                                                        if rules.is_empty() {
                                                                            view! { <p class="text-xs text-text-secondary/50 italic">"No custom rules"</p> }.into_any()
                                                                        } else {
                                                                            rules.into_iter().enumerate().map(|(idx, rule)| {
                                                                                let rule_id = rule.id.clone();
                                                                                let kind_val = format!("{:?}", rule.kind);
                                                                                let value_val = rule.value.clone();
                                                                                view! {
                                                                                    <div class="flex items-center gap-2">
                                                                                        <select class="bg-input border border-border rounded-lg px-2 py-1 text-xs text-text-primary flex-shrink-0"
                                                                                            on:change=move |ev| {
                                                                                                let val = event_target_value(&ev);
                                                                                                let kind = match val.as_str() {
                                                                                                    "FolderName" => BackupExclusionRuleKind::FolderName,
                                                                                                    "FileOrFolderName" => BackupExclusionRuleKind::FileOrFolderName,
                                                                                                    "PathContains" => BackupExclusionRuleKind::PathContains,
                                                                                                    _ => BackupExclusionRuleKind::FileExtension,
                                                                                                };
                                                                                                let mut rules = edit_excl_custom_rules.get_untracked();
                                                                                                if let Some(r) = rules.get_mut(idx) { r.kind = kind; }
                                                                                                set_edit_excl_custom_rules.set(rules);
                                                                                            }
                                                                                        >
                                                                                            <option value="FileExtension" selected={kind_val == "FileExtension"}>"File ext"</option>
                                                                                            <option value="FolderName" selected={kind_val == "FolderName"}>"Folder name"</option>
                                                                                            <option value="FileOrFolderName" selected={kind_val == "FileOrFolderName"}>"Name"</option>
                                                                                            <option value="PathContains" selected={kind_val == "PathContains"}>"Path contains"</option>
                                                                                        </select>
                                                                                        <input type="text" class="flex-1 bg-input border border-border rounded-lg px-2 py-1 text-xs text-text-primary"
                                                                                            aria-label="Rule pattern"
                                                                                            placeholder="e.g. log"
                                                                                            prop:value=value_val
                                                                                            on:input=move |ev| {
                                                                                                let val = event_target_value(&ev);
                                                                                                let mut rules = edit_excl_custom_rules.get_untracked();
                                                                                                if let Some(r) = rules.get_mut(idx) { r.value = val; }
                                                                                                set_edit_excl_custom_rules.set(rules);
                                                                                            }
                                                                                        />
                                                                                        <button type="button"
                                                                                            class="text-xs text-error hover:text-error/80 flex-shrink-0"
                                                                                            on:click=move |_| {
                                                                                                let rid = rule_id.clone();
                                                                                                let mut rules = edit_excl_custom_rules.get_untracked();
                                                                                                rules.retain(|r| r.id != rid);
                                                                                                set_edit_excl_custom_rules.set(rules);
                                                                                            }
                                                                                        >"✕"</button>
                                                                                    </div>
                                                                                }
                                                                            }).collect_view().into_any()
                                                                        }
                                                                    }}
                                                                </div>
                                                                // Advanced globs
                                                                <div>
                                                                    <button type="button"
                                                                        class="text-xs text-text-secondary hover:text-primary transition-colors"
                                                                        on:click=move |_| set_edit_excl_advanced_expanded.update(|v| *v = !*v)
                                                                    >
                                                                        {move || if edit_excl_advanced_expanded.get() { "▾ Advanced glob patterns" } else { "▸ Advanced glob patterns" }}
                                                                    </button>
                                                                    {move || edit_excl_advanced_expanded.get().then(|| view! {
                                                                        <textarea
                                                                            class="mt-2 w-full bg-input border border-border rounded-xl px-3 py-2 text-text-primary text-xs font-mono focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all resize-none"
                                                                            rows="3"
                                                                            placeholder="**/*.log&#10;**/build/**"
                                                                            prop:value=move || edit_excl_globs.get()
                                                                            on:input=move |ev| set_edit_excl_globs.set(event_target_value(&ev))
                                                                        ></textarea>
                                                                    })}
                                                                </div>
                                                                // Error
                                                                {move || edit_excl_error.get().map(|e| view! {
                                                                    <p role="alert" class="text-xs text-error">{e}</p>
                                                                })}
                                                                // Save / Cancel
                                                                <div class="flex items-center gap-2">
                                                                    <button type="button"
                                                                        class="text-xs px-3 py-1.5 rounded-lg bg-primary text-white font-medium hover:opacity-90 disabled:opacity-50"
                                                                        disabled=move || edit_excl_loading.get()
                                                                        on:click=move |_| {
                                                                            let exclusion_config = build_edit_exclusion_config();
                                                                            set_edit_excl_loading.set(true);
                                                                            set_edit_excl_error.set(None);
                                                                            spawn_local(async move {
                                                                                let args = UpdateBackupExclusionsArgs {
                                                                                    id: config_id,
                                                                                    exclusion_config,
                                                                                };
                                                                                match tauri_invoke_with_args::<_, UpdateExclusionConfigResponse>(
                                                                                    "update_backup_exclusions",
                                                                                    &args,
                                                                                ).await {
                                                                                    Ok(_) => {
                                                                                        match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                                                                                            "list_all_backup_configs",
                                                                                        ).await {
                                                                                            Ok(resp) => {
                                                                                                let _ = set_configs.try_set(resp);
                                                                                            }
                                                                                            Err(e) => report_refresh_failure("your backups", &e),
                                                                                        }
                                                                                        let _ = set_editing_exclusions_id.try_set(None);
                                                                                    }
                                                                                    Err(e) => {
                                                                                        let _ = set_edit_excl_error.try_set(Some(e.user_message().to_string()));
                                                                                    }
                                                                                }
                                                                                let _ = set_edit_excl_loading.try_set(false);
                                                                            });
                                                                        }
                                                                    >
                                                                        {move || if edit_excl_loading.get() { "Saving…" } else { "Save" }}
                                                                    </button>
                                                                    <button type="button"
                                                                        class="text-xs px-3 py-1.5 rounded-lg text-text-secondary hover:bg-elevation-1-border"
                                                                        on:click=move |_| {
                                                                            set_editing_exclusions_id.set(None);
                                                                            set_edit_excl_error.set(None);
                                                                        }
                                                                    >"Cancel"</button>
                                                                </div>
                                                            </div>
                                                        }.into_any()
                                                    } else {
                                                        // Summary row
                                                        let excl_summary = exclusion_summary_label.clone();
                                                        let c_excl_for_click = c_excl.clone();
                                                        view! {
                                                            <div class="flex items-center gap-2">
                                                                <span class="text-xs text-text-secondary">
                                                                    <span class="text-text-secondary/70">"Exclusions: "</span>
                                                                    {excl_summary}
                                                                </span>
                                                                <button
                                                                    type="button"
                                                                    class="text-xs text-primary-light hover:text-primary transition-colors"
                                                                    on:click=move |_| {
                                                                        let mut p_tc = false;
                                                                        let mut p_inst = false;
                                                                        let mut p_dev = false;
                                                                        let mut p_os = false;
                                                                        let mut custom = Vec::<BackupExclusionRule>::new();
                                                                        let mut globs = String::new();
                                                                        for entry in &c_excl_for_click.entries {
                                                                            match entry {
                                                                                BackupExclusionEntry::Preset(p) => match p {
                                                                                    BackupExclusionPreset::TemporaryAndCache => p_tc = true,
                                                                                    BackupExclusionPreset::InstallersAndArchives => p_inst = true,
                                                                                    BackupExclusionPreset::DeveloperDependencies => p_dev = true,
                                                                                    BackupExclusionPreset::OsMetadata => p_os = true,
                                                                                },
                                                                                BackupExclusionEntry::Custom(r) => custom.push(r.clone()),
                                                                                BackupExclusionEntry::Glob(g) => {
                                                                                    if !globs.is_empty() { globs.push('\n'); }
                                                                                    globs.push_str(g);
                                                                                }
                                                                            }
                                                                        }
                                                                        set_edit_excl_preset_temp_cache.set(p_tc);
                                                                        set_edit_excl_preset_installers.set(p_inst);
                                                                        set_edit_excl_preset_dev_deps.set(p_dev);
                                                                        set_edit_excl_preset_os_meta.set(p_os);
                                                                        set_edit_excl_custom_rules.set(custom);
                                                                        set_edit_excl_globs.set(globs);
                                                                        set_edit_excl_error.set(None);
                                                                        set_edit_excl_advanced_expanded.set(false);
                                                                        set_editing_exclusions_id.set(Some(config_id));
                                                                    }
                                                                >"Edit"</button>
                                                            </div>
                                                        }.into_any()
                                                    }
                                                }}
                                            </div>
                                        </div>
                                    </div>

                                    // Actions row: Disable asks first (ConfirmDialog above); Enable is immediate.
                                    <div class="mt-4 pt-3 border-t border-elevation-1-border">
                                        {if is_active {
                                            let name = display_name_for_disable.clone();
                                            view! {
                                                <button
                                                    type="button"
                                                    data-testid="config-disable-button"
                                                    class="text-xs font-medium px-3 py-1.5 rounded-lg text-text-secondary hover:bg-error-tint hover:text-error transition-all"
                                                    on:click=move |_| set_confirm_disable.set(Some((config_id, name.clone())))
                                                >
                                                    "Disable"
                                                </button>
                                            }.into_any()
                                        } else {
                                            view! {
                                                <button
                                                    type="button"
                                                    data-testid="config-enable-button"
                                                    class="text-xs font-medium px-3 py-1.5 rounded-lg text-text-secondary hover:bg-accent-tint hover:text-accent transition-all"
                                                    on:click=move |_| toggle_config(config_id, true)
                                                >
                                                    "Enable"
                                                </button>
                                            }.into_any()
                                        }}
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            }}

        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// INFRASTRUCTURE TAB — Devices + Storage
// ═══════════════════════════════════════════════════════════════════

#[component]
fn InfrastructureTab() -> impl IntoView {
    view! {
        <div class="space-y-6">
            <DevicesSection />
            <StorageSection />
        </div>
    }
}

// ── Devices Section ────────────────────────────────────────────────

#[component]
fn DevicesSection() -> impl IntoView {
    let (session, set_session) = use_context::<SessionSignal>().unwrap();
    let (devices, set_devices) = signal(Vec::<DeviceSummary>::new());
    let (loading, set_loading) = signal(true);
    // Why the list failed to load; shown with Retry instead of "No devices
    // registered yet", which would be wrong after an error (UX-FAIL-01).
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let load_devices = move || {
        let _ = set_loading.try_set(true);
        let _ = set_load_error.try_set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
                Ok(resp) => {
                    let _ = set_devices.try_set(resp.devices);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load devices: {e}");
                    let _ = set_load_error.try_set(Some(format!(
                        "Couldn't load your devices. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };
    load_devices();

    // The device being replaced by this computer (confirmation dialog open).
    let (confirm, set_confirm) = signal(Option::<DeviceSummary>::None);
    // This computer keeps its name when it becomes the active one again.
    let own_name = Signal::derive(move || {
        let s = session.get();
        device_name(s.device_display_name.as_deref(), &s.device_platform)
    });
    let on_replaced = Callback::new(
        move |response: api_types::local_device::ReplaceLocalDeviceResponse| {
            set_confirm.set(None);
            let device = response.device;
            set_session.update(|s| {
                s.use_device(
                    device.id,
                    device.physical_device_id,
                    device.display_name,
                    false,
                )
            });
            show_toast(
                shared_ui::display::ToastTone::Success,
                "This computer is your active computer again.",
            );
            load_devices();
        },
    );

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M9.75 17L9 20l-1 1h8l-1-1-.75-3M3 13h18M5 17h14a2 2 0 002-2V5a2 2 0 00-2-2H5a2 2 0 00-2 2v10a2 2 0 002 2z" />
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Devices"</h3>
            </div>

            {move || {
                if loading.get() {
                    return view! { <p class="text-text-secondary text-sm" role="status">"Loading..."</p> }.into_any();
                }
                if let Some(msg) = load_error.get() {
                    return view! {
                        <LoadError message=msg on_retry=Callback::new(move |_| load_devices()) />
                    }.into_any();
                }

                let physical_device_id = session.get().physical_device_id.clone();
                let mut list = devices.get();

                if list.is_empty() {
                    return view! { <p class="text-text-secondary text-sm">"No devices registered yet."</p> }.into_any();
                }

                list.sort_by(|a, b| {
                    let a_current = a.physical_device_id == physical_device_id;
                    let b_current = b.physical_device_id == physical_device_id;
                    b_current.cmp(&a_current)
                });

                // DEV-1 / D3: a replaced computer can take over from an active one
                // ("Make this my computer again" from Settings). An active computer
                // can't replace another (the server refuses), so the button only
                // appears in restore-only mode.
                let restore_only = session.get().restore_only;
                view! {
                    <div class="space-y-2">
                        {list.into_iter().map(|d| {
                            let is_current = d.physical_device_id == physical_device_id;
                            let can_take_over = restore_only && !is_current && d.retired_at.is_none();
                            if !can_take_over {
                                return view! { <DeviceCard device=d is_current=is_current /> }.into_any();
                            }
                            let target = d.clone();
                            view! {
                                <DeviceCard device=d is_current=is_current>
                                    <button
                                        type="button"
                                        class="px-3 py-1.5 rounded-xl text-sm font-medium text-text-primary border border-border hover:bg-bg transition-all"
                                        data-testid="device-replace-with-this"
                                        on:click=move |_| set_confirm.set(Some(target.clone()))
                                    >
                                        "Replace with this computer"
                                    </button>
                                </DeviceCard>
                            }.into_any()
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
            {move || confirm.get().map(|device| view! {
                <ReplaceComputerDialog
                    replaced=device
                    display_name=own_name
                    note=SETTINGS_TAKE_OVER_NOTE
                    on_replaced=on_replaced
                    on_cancel=Callback::new(move |_| set_confirm.set(None))
                />
            })}
        </div>
    }
}

/// D5: replacing back from Settings leaves this computer's folders paused.
const SETTINGS_TAKE_OVER_NOTE: &str =
    "This computer's folders stay paused until you turn them back on under Backups.";

// ── Storage Section ────────────────────────────────────────────────

#[component]
fn StorageSection() -> impl IntoView {
    let (storages, set_storages) = signal(Vec::<RemoteStorageSummary>::new());
    let (loading, set_loading) = signal(true);
    let (show_form, set_show_form) = signal(false);
    let (form_error, set_form_error) = signal(Option::<String>::None);
    let (form_loading, set_form_loading) = signal(false);
    let (test_status, set_test_status) = signal(Option::<Result<String, String>>::None);
    // Step-by-step result of the S3 write/read/delete test (UX-SETUP-03). Kept
    // apart from `test_status`, which the local-folder test still uses.
    let (s3_probe, set_s3_probe) = signal(Option::<Result<ConnectionProbeReport, String>>::None);
    let (testing, set_testing) = signal(false);

    let (provider, set_provider) = signal("s3".to_string());

    // S3 form fields
    let (storage_name, set_storage_name) = signal(String::new());
    let (access_key, set_access_key) = signal(String::new());
    let (secret, set_secret) = signal(String::new());
    let (region, set_region) = signal("us-east-1".to_string());
    let (bucket, set_bucket) = signal(String::new());

    // Google Drive form fields
    let (gdrive_name, set_gdrive_name) = signal(String::new());
    // Google answered without the Drive permission (ONB-1): retry notice with
    // the name of that attempt, instead of the red form error.
    let gdrive_permission = RwSignal::new(Option::<PermissionRetry<String>>::None);
    let (onedrive_name, set_onedrive_name) = signal(String::new());
    let (dropbox_name, set_dropbox_name) = signal(String::new());

    // Local filesystem form fields
    let (local_name, set_local_name) = signal(String::new());
    let (local_path, set_local_path) = signal(String::new());

    // Why the storage list failed to load; shown with Retry instead of "No remote
    // storages registered yet".
    let (load_error, set_load_error) = signal(Option::<String>::None);

    let refresh_storages = move || {
        spawn_local(async move {
            let _ = set_loading.try_set(true);
            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                Ok(resp) => {
                    let _ = set_storages.try_set(resp.list);
                    let _ = set_load_error.try_set(None);
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load storages: {}", e);
                    let _ = set_load_error.try_set(Some(format!(
                        "Couldn't load your storage locations. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    refresh_storages();

    let on_add_s3 = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_form_loading.set(true);
        set_form_error.set(None);

        spawn_local(async move {
            let req = AddRemoteStorageRequest {
                storage_name: storage_name.get_untracked(),
                s3_access_key: access_key.get_untracked(),
                s3_secret: secret.get_untracked(),
                s3_region: region.get_untracked(),
                s3_bucket: bucket.get_untracked(),
            };

            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_remote_storage",
                "request",
                req,
            )
            .await
            {
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_storage_name.try_set(String::new());
                    let _ = set_access_key.try_set(String::new());
                    let _ = set_secret.try_set(String::new());
                    let _ = set_region.try_set("us-east-1".to_string());
                    let _ = set_bucket.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => {
                    let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    // Runs one Google Drive connect with `name`. `form_loading` is the
    // one-attempt guard: set before the command starts, cleared when it ends, so
    // a double click (on Connect or Try again) can't start a second flow.
    let start_gdrive_add = move |name: String| {
        if form_loading.get_untracked() {
            return;
        }
        set_form_loading.set(true);
        set_form_error.set(None);
        gdrive_permission.set(None);

        spawn_local(async move {
            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_google_drive_storage",
                "storage_name",
                name.clone(),
            )
            .await
            {
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_gdrive_name.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => match connect_failure(&e, "", name) {
                    ConnectFailure::PermissionNeeded(retry) => {
                        let _ = gdrive_permission.try_set(Some(retry));
                    }
                    ConnectFailure::Alert(text) => {
                        let _ = set_form_error.try_set(Some(text));
                    }
                },
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    let on_add_gdrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_gdrive_add(gdrive_name.get_untracked());
    };

    // "Try again" on the permission notice: same name, no form reset.
    let retry_gdrive = Callback::new(move |_: ()| {
        if let Some(retry) = gdrive_permission.get_untracked() {
            start_gdrive_add(retry.input);
        }
    });
    let dismiss_gdrive_permission = Callback::new(move |_: ()| gdrive_permission.set(None));

    // Connects a browser-OAuth storage (OneDrive, Dropbox) through its Tauri
    // command and clears that form's name field on success.
    let start_oauth_add =
        move |command: &'static str, name: String, clear_name: WriteSignal<String>| {
            set_form_loading.set(true);
            set_form_error.set(None);

            spawn_local(async move {
                match tauri_invoke::<_, CreateRemoteStorageResponse>(command, "storage_name", name)
                    .await
                {
                    Ok(_) => {
                        let _ = set_show_form.try_set(false);
                        let _ = clear_name.try_set(String::new());
                        // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                        refresh_storages();
                    }
                    Err(e) => {
                        let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                    }
                }
                let _ = set_form_loading.try_set(false);
            });
        };

    let on_add_onedrive = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_oauth_add(
            "add_onedrive_storage",
            onedrive_name.get_untracked(),
            set_onedrive_name,
        );
    };

    let on_add_dropbox = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        start_oauth_add(
            "add_dropbox_storage",
            dropbox_name.get_untracked(),
            set_dropbox_name,
        );
    };

    let browse_local_path = move |_| {
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<String>>("pick_directory").await {
                Ok(Some(path)) => {
                    let _ = set_local_path.try_set(path);
                }
                // The user closed the picker without choosing.
                Ok(None) => {}
                Err(e) => {
                    let _ = set_form_error.try_set(Some(format!(
                        "Couldn't open the folder picker. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    let test_s3_connection = move |_: leptos::ev::MouseEvent| {
        set_testing.set(true);
        set_s3_probe.set(None);

        spawn_local(async move {
            let req = TestS3ConnectionRequest {
                s3_access_key: access_key.get_untracked(),
                s3_secret: secret.get_untracked(),
                s3_region: region.get_untracked(),
                s3_bucket: bucket.get_untracked(),
            };

            match tauri_invoke::<_, ConnectionProbeReport>("test_s3_connection", "request", req)
                .await
            {
                Ok(report) => {
                    let _ = set_s3_probe.try_set(Some(Ok(report)));
                }
                Err(e) => {
                    let _ = set_s3_probe.try_set(Some(Err(
                        crate::components::storage::error_message::storage_error_message(&e),
                    )));
                }
            }
            let _ = set_testing.try_set(false);
        });
    };

    let test_local_connection = move |_: leptos::ev::MouseEvent| {
        set_testing.set(true);
        set_test_status.set(None);

        spawn_local(async move {
            let req = TestLocalConnectionRequest {
                root_path: local_path.get_untracked(),
            };

            match tauri_invoke::<_, bool>("test_local_connection", "request", req).await {
                Ok(_) => {
                    let _ = set_test_status.try_set(Some(Ok("local".to_string())));
                }
                Err(e) => {
                    let _ = set_test_status.try_set(Some(Err(
                        crate::components::storage::error_message::storage_error_message(&e),
                    )));
                }
            }
            let _ = set_testing.try_set(false);
        });
    };

    let on_submit_local = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_form_loading.set(true);
        set_form_error.set(None);

        spawn_local(async move {
            let req = AddLocalStorageRequest {
                storage_name: local_name.get_untracked(),
                root_path: local_path.get_untracked(),
            };

            match tauri_invoke::<_, CreateRemoteStorageResponse>(
                "add_local_storage",
                "request",
                req,
            )
            .await
            {
                Ok(_) => {
                    let _ = set_show_form.try_set(false);
                    let _ = set_local_name.try_set(String::new());
                    let _ = set_local_path.try_set(String::new());
                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                    refresh_storages();
                }
                Err(e) => {
                    let _ = set_form_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_form_loading.try_set(false);
        });
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";
    let label_class = "block text-sm font-medium text-text-secondary mb-1.5";

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center justify-between mb-4">
                <div class="flex items-center gap-3">
                    <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                        <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <ellipse cx="12" cy="5" rx="9" ry="3"/>
                            <path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/>
                            <path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/>
                        </svg>
                    </div>
                    <h3 class="text-lg font-semibold">"Remote Storages"</h3>
                </div>
                <button
                    class="text-sm font-medium text-primary-light hover:text-primary transition-colors"
                    on:click=move |_| {
                        set_show_form.update(|v| *v = !*v);
                        gdrive_permission.set(None);
                    }
                >
                    {move || if show_form.get() { "Cancel" } else { "+ Add Storage" }}
                </button>
            </div>

            // Add storage form
            {move || show_form.get().then(|| {
                let current_provider = provider.get();
                view! {
                    <div class="mb-6 p-4 bg-bg/50 border border-border rounded-xl space-y-3">
                        // Provider selector
                        <div>
                            <label class=label_class>"Choose backup storage"</label>
                            <p class="text-xs text-text-secondary mb-2">"Pick where encrypted backups will be stored."</p>
                            <div class="flex gap-2">
                                <button
                                    type="button"
                                    class=move || if provider.get() == "s3" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("s3".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                        set_s3_probe.set(None);
                                    }
                                >
                                    "Amazon S3"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "gdrive" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("gdrive".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "Google Drive"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "onedrive" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("onedrive".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "OneDrive"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "dropbox" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("dropbox".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "Dropbox (preview)"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "sftp" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("sftp".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "SFTP Server"
                                </button>
                                <button
                                    type="button"
                                    class=move || if provider.get() == "local" {
                                        "flex-1 py-2 px-3 rounded-lg bg-primary-tint text-primary-light font-medium text-sm border border-primary-glow transition-all"
                                    } else {
                                        "flex-1 py-2 px-3 rounded-lg text-text-secondary text-sm border border-border hover:border-primary-glow transition-all"
                                    }
                                    on:click=move |_| {
                                        set_provider.set("local".to_string());
                                        set_form_error.set(None);
                                        gdrive_permission.set(None);
                                        set_test_status.set(None);
                                    }
                                >
                                    "External Folder"
                                </button>
                            </div>
                        </div>

                        // S3 form
                        {(current_provider == "s3").then(|| view! {
                            <form on:submit=on_add_s3 class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-s3-name">"Storage Name"</label>
                                    <input type="text" id="settings-s3-name" class=input_class placeholder="My S3 Bucket"
                                        prop:value=move || storage_name.get()
                                        on:input=move |ev| set_storage_name.set(event_target_value(&ev)) required />
                                </div>
                                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                                    <div>
                                        <label class=label_class for="settings-s3-access-key">"Access Key"</label>
                                        <input type="text" id="settings-s3-access-key" class=input_class placeholder="AKIA..."
                                            prop:value=move || access_key.get()
                                            on:input=move |ev| set_access_key.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Used only to authenticate writes to your bucket."</p>
                                    </div>
                                    <div>
                                        <label class=label_class for="settings-s3-secret">"Secret Key"</label>
                                        <input type="password" id="settings-s3-secret" class=input_class placeholder="secret"
                                            prop:value=move || secret.get()
                                            on:input=move |ev| set_secret.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Stored encrypted on this device."</p>
                                    </div>
                                </div>
                                <div class="grid grid-cols-1 md:grid-cols-2 gap-3">
                                    <div>
                                        <label class=label_class for="settings-s3-region">"Region"</label>
                                        <input type="text" id="settings-s3-region" class=input_class
                                            prop:value=move || region.try_get().unwrap_or_default()
                                            on:input=move |ev| set_region.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"Must match the bucket's region."</p>
                                    </div>
                                    <div>
                                        <label class=label_class for="settings-s3-bucket">"Bucket"</label>
                                        <input type="text" id="settings-s3-bucket" class=input_class placeholder="my-bucket"
                                            prop:value=move || bucket.get()
                                            on:input=move |ev| set_bucket.set(event_target_value(&ev)) required />
                                        <p class="text-xs text-text-secondary mt-1">"CloudLess will only write inside this bucket."</p>
                                    </div>
                                </div>

                                <div>
                                    <button
                                        type="button"
                                        class="text-sm font-medium text-accent hover:text-accent-light transition-colors disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                                        on:click=test_s3_connection
                                        disabled=move || testing.try_get().unwrap_or(false)
                                    >
                                        {move || if testing.try_get().unwrap_or(false) { "Testing..." } else { "Test Connection" }}
                                    </button>
                                    {move || testing.try_get().unwrap_or(false).then(|| view! {
                                        <p class="mt-2 text-xs text-text-secondary" role="status">"Testing the connection..."</p>
                                    })}
                                    {move || s3_probe.try_get().flatten().map(|r| match r {
                                        Ok(report) => view! { <ConnectionProbeResult report=report /> }.into_any(),
                                        Err(e) => view! {
                                            <div class="mt-2"><ErrorAlert message=e class="mb-0" /></div>
                                        }.into_any(),
                                    })}
                                </div>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Adding..." } else { "Add Storage" }}
                                </button>
                            </form>
                        })}

                        // Google Drive form
                        {(current_provider == "gdrive").then(|| view! {
                            <form on:submit=on_add_gdrive class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-gdrive-name">"Storage Name"</label>
                                    <input type="text" id="settings-gdrive-name" class=input_class placeholder="My Google Drive"
                                        prop:value=move || gdrive_name.try_get().unwrap_or_default()
                                        on:input=move |ev| set_gdrive_name.set(event_target_value(&ev)) required />
                                </div>

                                <GoogleDriveConsentHint button="Connect" />

                                {move || gdrive_permission.try_get().flatten().map(|retry| view! {
                                    <PermissionNeededNotice
                                        message=retry.message
                                        busy=form_loading
                                        on_retry=retry_gdrive
                                        on_dismiss=dismiss_gdrive_permission
                                    />
                                })}

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect Google Drive" }}
                                </button>
                            </form>
                        })}

                        // Microsoft OneDrive form
                        {(current_provider == "onedrive").then(|| view! {
                            <form on:submit=on_add_onedrive class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-onedrive-name">"Storage Name"</label>
                                    <input type="text" id="settings-onedrive-name" class=input_class placeholder="My OneDrive"
                                        on:input=move |ev| set_onedrive_name.set(event_target_value(&ev)) required />
                                </div>

                                <p class="text-xs text-text-secondary">
                                    "Clicking Connect will open Microsoft's consent screen in your browser. "
                                    "CloudLess will only request access to its own OneDrive app folder."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect OneDrive" }}
                                </button>
                            </form>
                        })}

                        // Dropbox form (preview)
                        {(current_provider == "dropbox").then(|| view! {
                            <form on:submit=on_add_dropbox class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-dropbox-name">"Storage Name"</label>
                                    <input type="text" id="settings-dropbox-name" class=input_class placeholder="My Dropbox"
                                        on:input=move |ev| set_dropbox_name.set(event_target_value(&ev)) required />
                                </div>

                                <p class="text-xs text-text-secondary">
                                    "Clicking Connect will open Dropbox's consent screen in your browser. "
                                    "CloudLess will only request access to its own app folder in your Dropbox Apps folder. "
                                    "Dropbox support is a preview."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <button type="submit"
                                    class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || form_loading.try_get().unwrap_or(false)
                                >
                                    {move || if form_loading.try_get().unwrap_or(false) { "Connecting..." } else { "Connect Dropbox" }}
                                </button>
                            </form>
                        })}

                        // SFTP form
                        {(current_provider == "sftp").then(|| view! {
                            <SftpStorageForm
                                id_prefix="settings-sftp"
                                submit_label="Add Storage"
                                loading_label="Adding..."
                                on_success=Callback::new(move |_resp: SftpCreateRemoteStorageResponse| {
                                    let _ = set_show_form.try_set(false);
                                    // Shows LoadError with Retry if the refresh fails (UX-FAIL-01).
                                    refresh_storages();
                                })
                            />
                        })}

                        // Local filesystem form
                        {(current_provider == "local").then(|| view! {
                            <form on:submit=on_submit_local class="space-y-3">
                                <div>
                                    <label class=label_class for="settings-local-storage-name">"Storage Name"</label>
                                    <input type="text" id="settings-local-storage-name" class=input_class placeholder="My Local Backup"
                                        prop:value=move || local_name.get()
                                        on:input=move |ev| set_local_name.set(event_target_value(&ev)) required />
                                </div>
                                <div>
                                    <label class=label_class for="settings-local-root-path">"Storage Directory"</label>
                                    <div class="flex gap-2">
                                        <input type="text" id="settings-local-root-path" class=input_class placeholder="/mnt/external/backups"
                                            prop:value=move || local_path.get()
                                            on:input=move |ev| set_local_path.set(event_target_value(&ev)) required />
                                        <button
                                            type="button"
                                            class="flex-shrink-0 px-3 py-2 bg-primary-tint border border-primary-glow rounded-xl text-primary text-sm font-medium hover:bg-primary-tint transition-all"
                                            on:click=browse_local_path
                                        >
                                            "Browse"
                                        </button>
                                    </div>
                                    <p class="text-xs text-text-secondary mt-1">"Choose a folder on an external drive, NAS mount, or separate disk."</p>
                                </div>

                                <p class="text-xs text-warning">
                                    "Warning: Backing up to the same disk as your source files does not protect against disk failure. "
                                    "Use an external or network-attached drive for best results."
                                </p>

                                {move || form_error.try_get().flatten().map(|e| view! {
                                    <ErrorAlert message=e class="mb-0" />
                                })}

                                <div>
                                    <button
                                        type="button"
                                        class="text-sm font-medium text-accent hover:text-accent-light transition-colors disabled:opacity-50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent"
                                        on:click=test_local_connection
                                        disabled=move || testing.try_get().unwrap_or(false)
                                    >
                                        {move || if testing.try_get().unwrap_or(false) { "Testing..." } else { "Test Connection" }}
                                    </button>
                                    {move || testing.try_get().unwrap_or(false).then(|| view! {
                                        <p class="mt-2 text-xs text-text-secondary" role="status">"Testing the connection..."</p>
                                    })}
                                    {move || test_status.try_get().flatten().map(|r| match r {
                                        Ok(_) => view! {
                                            <div class="mt-2 space-y-1" role="status">
                                                <p class="text-xs text-accent">"✓ Connection verified"</p>
                                                <p class="text-xs text-accent">"✓ Path accessible"</p>
                                                <p class="text-xs text-accent">"✓ Write access confirmed"</p>
                                            </div>
                                        }.into_any(),
                                        Err(e) => view! {
                                            <div class="mt-2"><ErrorAlert message=e class="mb-0" /></div>
                                        }.into_any(),
                                    })}
                                </div>

                                <div class="flex gap-2">
                                    <button type="submit"
                                        class="btn-gradient text-white px-6 py-2 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                        disabled=move || form_loading.try_get().unwrap_or(false)
                                    >
                                        {move || if form_loading.try_get().unwrap_or(false) { "Adding..." } else { "Add Storage" }}
                                    </button>
                                </div>
                            </form>
                        })}
                    </div>
                }
            })}

            // Storage list
            {move || {
                if loading.get() {
                    view! { <p class="text-text-secondary text-sm" role="status">"Loading..."</p> }.into_any()
                } else if let Some(message) = load_error.get() {
                    view! {
                        <LoadError message=message on_retry=Callback::new(move |_| refresh_storages()) />
                    }.into_any()
                } else {
                    let list = storages.get();
                    if list.is_empty() {
                        view! { <p class="text-text-secondary text-sm">"No remote storages registered yet."</p> }.into_any()
                    } else {
                        view! {
                            <div class="space-y-2">
                                {list.into_iter().map(|s| {
                                    let icon = storage_type_icon(&s.storage_type);
                                    let created = format_local_date(&s.created_at);
                                    let created_full = format_local_datetime_sec(&s.created_at);
                                    let is_expired = s.status == RemoteStorageStatus::AuthTokenExpired;
                                    let is_google_drive = matches!(s.storage_type, RemoteStorageType::GoogleDrive);
                                    let reauth_target = oauth_reauth_target(&s.storage_type);
                                    let is_oauth_storage = reauth_target.is_some();
                                    let is_s3 = matches!(s.storage_type, RemoteStorageType::Aws);
                                    // Set for a type added in a later version: shown, read-only.
                                    let unsupported_note = unsupported_storage_note(&s.storage_type);
                                    let storage_id = s.id;

                                    // Border and icon styling changes for expired storages
                                    let card_class = if is_expired {
                                        "flex flex-col gap-2 py-3 px-4 bg-error-tint/20 border border-error-border rounded-xl"
                                    } else {
                                        "flex flex-col gap-2 py-3 px-4 bg-bg/30 border border-border rounded-xl"
                                    };
                                    let icon_bg = if is_expired {
                                        "w-8 h-8 rounded-lg bg-error-tint flex items-center justify-center flex-shrink-0 text-error"
                                    } else {
                                        "w-8 h-8 rounded-lg bg-primary-tint flex items-center justify-center flex-shrink-0 text-primary"
                                    };

                                    view! {
                                        <div class=card_class>
                                            <div class="flex items-center justify-between">
                                                <div class="flex items-center gap-3 min-w-0">
                                                    <div class=icon_bg
                                                        inner_html=icon
                                                    ></div>
                                                    <div class="min-w-0">
                                                        <div class="flex items-center gap-2">
                                                            <span class="font-medium text-sm" data-testid="storage-row-name">{s.name.clone()}</span>
                                                            {is_expired.then(|| view! {
                                                                <span class="text-xs font-medium text-error bg-error-tint px-2 py-0.5 rounded-full">"Auth Expired"</span>
                                                            })}
                                                        </div>
                                                        <div class="flex items-center gap-1.5 text-xs text-text-secondary">
                                                            <span>{format!("{} \u{00b7} {}", s.storage_type, masked_uuid(&s.id))}</span>
                                                            {let full_id = s.id.to_string(); view! {
                                                                <button
                                                                    class="text-text-secondary/60 hover:text-text-primary transition-colors"
                                                                    title="Copy full storage ID"
                                                                    aria-label="Copy full storage ID"
                                                                    on:click=move |_| copy_to_clipboard(&full_id)
                                                                >
                                                                    <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"/></svg>
                                                                </button>
                                                            }}
                                                        </div>
                                                    </div>
                                                </div>
                                                <div class="text-right flex-shrink-0 ml-3">
                                                    <div class="text-xs text-text-secondary">"Added"</div>
                                                    <div class="text-xs font-medium" title=created_full data-testid="storage-created-date">{created}</div>
                                                </div>
                                            </div>

                                            {unsupported_note.map(|note| view! {
                                                <p class="pl-11 text-xs text-text-secondary" data-testid="storage-unsupported-note">{note}</p>
                                            })}

                                            // Expired storage: reconnect button + help text
                                            {(is_expired && is_oauth_storage).then(|| {
                                                let (reauth_loading, set_reauth_loading) = signal(false);
                                                let (reauth_error, set_reauth_error) = signal(Option::<String>::None);
                                                // Google answered without the Drive permission (ONB-1).
                                                let reauth_permission = RwSignal::new(Option::<PermissionRetry<Uuid>>::None);
                                                let (command_name, provider_label) = reauth_target
                                                    .unwrap_or(("reauth_google_drive_storage", "Google Drive"));

                                                // Runs one Reconnect for `id`. `reauth_loading` is the
                                                // one-attempt guard (set first, cleared at the end), so a
                                                // double click can't start a second flow.
                                                let start_reauth = move |id: Uuid| {
                                                    if reauth_loading.get_untracked() {
                                                        return;
                                                    }
                                                    set_reauth_loading.set(true);
                                                    set_reauth_error.set(None);
                                                    reauth_permission.set(None);
                                                    spawn_local(async move {
                                                        match tauri_invoke::<_, ReauthRemoteStorageResponse>(
                                                            command_name,
                                                            "storage_id",
                                                            id.to_string(),
                                                        ).await {
                                                            Ok(_) => {
                                                                // Refresh the storage list to show updated status
                                                                match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                                                                    Ok(resp) => {
                                                                        let _ = set_storages.try_set(resp.list);
                                                                    }
                                                                    Err(e) => report_refresh_failure("your storage locations", &e),
                                                                }
                                                            }
                                                            Err(e) => match connect_failure(&e, "", id) {
                                                                ConnectFailure::PermissionNeeded(retry) => {
                                                                    let _ = reauth_permission.try_set(Some(retry));
                                                                }
                                                                ConnectFailure::Alert(text) => {
                                                                    let _ = set_reauth_error.try_set(Some(text));
                                                                }
                                                            },
                                                        }
                                                        let _ = set_reauth_loading.try_set(false);
                                                    });
                                                };
                                                let retry_reauth = Callback::new(move |_: ()| {
                                                    if let Some(retry) = reauth_permission.get_untracked() {
                                                        start_reauth(retry.input);
                                                    }
                                                });
                                                let dismiss_reauth_permission =
                                                    Callback::new(move |_: ()| reauth_permission.set(None));

                                                view! {
                                                    <div class="pl-11 space-y-2">
                                                        <p class="text-xs text-warning">
                                                            {format!("Your {} authorization has expired. Please reconnect using the same account to prevent restore failures.", provider_label)}
                                                        </p>

                                                        {is_google_drive.then(|| view! {
                                                            <GoogleDriveConsentHint button="Reconnect" />
                                                        })}

                                                        {move || reauth_permission.get().map(|retry| view! {
                                                            <PermissionNeededNotice
                                                                message=retry.message
                                                                busy=reauth_loading
                                                                on_retry=retry_reauth
                                                                on_dismiss=dismiss_reauth_permission
                                                            />
                                                        })}

                                                        {move || reauth_error.get().map(|e| view! {
                                                            <ErrorAlert message=e class="mb-0" />
                                                        })}

                                                        <button
                                                            class="text-sm font-medium text-primary-light hover:text-primary bg-primary-tint px-4 py-1.5 rounded-lg transition-colors disabled:opacity-50"
                                                            disabled=move || reauth_loading.get()
                                                            on:click=move |_| start_reauth(storage_id)
                                                        >
                                                            {move || if reauth_loading.get() { "Reconnecting...".to_string() } else { format!("Reconnect {}", provider_label) }}
                                                        </button>
                                                    </div>
                                                }
                                            })}

                                            // S3: replace the access keys (tested before saving; bucket
                                            // and region stay fixed). Offered whenever, since S3 keys can
                                            // be rotated or revoked without the storage being flagged.
                                            {is_s3.then(|| view! {
                                                <S3ReconnectForm
                                                    storage_id=storage_id
                                                    on_saved=Callback::new(move |_| {
                                                        spawn_local(async move {
                                                            match tauri_invoke_no_args::<ListRemoteStoragesResponse>("list_remote_storages").await {
                                                                Ok(resp) => {
                                                                    let _ = set_storages.try_set(resp.list);
                                                                }
                                                                Err(e) => report_refresh_failure("your storage locations", &e),
                                                            }
                                                        });
                                                    })
                                                />
                                            })}
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// SECURITY TAB — Account + Encryption
// ═══════════════════════════════════════════════════════════════════

#[component]
fn SecurityTab() -> impl IntoView {
    // Bumped whenever a recovery key is saved, from the encryption section or the
    // recovery card, so the other one re-reads its state.
    let rk_saved_tick = RwSignal::new(0u32);
    view! {
        <div class="space-y-6">
            <EncryptionSection rk_saved_tick=rk_saved_tick />
            <super::recovery_export_card::RecoveryExportCard rk_saved_tick=rk_saved_tick />
            <BackupSecurityStats />
            <DeviceSecuritySection />
            <AccountSection />
        </div>
    }
}

// ── Encryption Section ─────────────────────────────────────────────

const ICON_LOCK_LARGE: &str = r#"<svg class="w-8 h-8" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="11" width="18" height="11" rx="2" ry="2"/><path d="M7 11V7a5 5 0 0110 0v4"/></svg>"#;

const ICON_CHECK_CIRCLE: &str = r#"<svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 11.08V12a10 10 0 11-5.93-9.14"/><polyline points="22 4 12 14.01 9 11.01"/></svg>"#;

/// Which modal is currently showing in the encryption section.
#[derive(Clone, PartialEq)]
enum EncryptionModal {
    None,
    /// Create the account's first recovery key.
    CreateRecoveryKey,
    /// Ask before replacing the existing key.
    ConfirmReplaceRecoveryKey,
    /// Replace the key (old key stays valid until the new one is confirmed).
    ReplaceRecoveryKey,
    ChangePassword,
}

/// What the Security tab knows about the account's recovery key.
#[derive(Debug, Clone, PartialEq)]
enum RecoveryKeyStatus {
    /// `has_recovery_key` has not answered yet.
    Checking,
    /// The account has a recovery key.
    Present,
    /// The account has no recovery key.
    Missing,
    /// The check failed; show a Retry banner rather than guessing.
    CheckFailed(String),
}

/// Which recovery key action the Security tab offers for a status. A failed or
/// pending check offers neither, so a network error can never lead to "Create" on an
/// account that already has a key, or hide a missing one.
fn recovery_key_action(status: &RecoveryKeyStatus) -> Option<RecoveryKeyMode> {
    match status {
        RecoveryKeyStatus::Present => Some(RecoveryKeyMode::Replace),
        RecoveryKeyStatus::Missing => Some(RecoveryKeyMode::Create),
        RecoveryKeyStatus::Checking | RecoveryKeyStatus::CheckFailed(_) => None,
    }
}

/// Request type matching Tauri's ChangeEncryptionPasswordRequest.
#[derive(Debug, Clone, Serialize)]
struct ChangeEncryptionPasswordRequest {
    pub current_password: String,
    pub new_password: String,
}

/// Mirrors the Tauri BiometricStatusResponse for deserialization.
#[derive(Debug, Clone, Deserialize)]
struct BiometricStatusResponse {
    pub is_available: bool,
}

/// localStorage key holding when `user_id` last confirmed a recovery key. Per
/// account (by id), so one account never shows another's date; `None` when no one
/// is signed in.
fn rk_verified_storage_key(user_id: Option<Uuid>) -> Option<String> {
    user_id.map(|id| format!("cloudless_rk_verified_at.{id}"))
}

/// Remembers, per account, when a recovery key was last confirmed (shown as
/// "verified on" in the encryption section).
pub(super) fn record_rk_verified(user_id: Option<Uuid>) {
    if let Some(key) = rk_verified_storage_key(user_id) {
        write_local_storage(
            &key,
            &js_sys::Date::new_0()
                .to_iso_string()
                .as_string()
                .unwrap_or_default(),
        );
    }
}

/// The encryption card. `rk_saved_tick` is shared with the recovery card: this
/// section bumps it when it saves a key and re-checks the key when it changes.
#[component]
fn EncryptionSection(rk_saved_tick: RwSignal<u32>) -> impl IntoView {
    // The account signed in now: the "verified on" date is kept per account.
    let session = use_context::<SessionSignal>().map(|(session, _)| session);
    let rk_verified_key =
        move || rk_verified_storage_key(session.and_then(|s| s.get_untracked().user_id));
    let (rk_status, set_rk_status) = signal(RecoveryKeyStatus::Checking);
    let (active_modal, set_active_modal) = signal(EncryptionModal::None);

    // Biometric unlock state
    let (bio_available, set_bio_available) = signal(false);
    let (bio_enabled, set_bio_enabled) = signal(false);
    let (bio_loading, set_bio_loading) = signal(true);
    let (bio_action_loading, set_bio_action_loading) = signal(false);
    let (bio_error, set_bio_error) = signal(Option::<String>::None);

    // Ask the desktop app whether the account has a recovery key. Errors are shown,
    // never treated as "no key".
    let check_recovery_key = move || {
        set_rk_status.set(RecoveryKeyStatus::Checking);
        spawn_local(async move {
            let status = match tauri_invoke_no_args::<bool>("has_recovery_key").await {
                Ok(true) => RecoveryKeyStatus::Present,
                Ok(false) => RecoveryKeyStatus::Missing,
                Err(e) => RecoveryKeyStatus::CheckFailed(e.user_message().to_string()),
            };
            let _ = set_rk_status.try_set(status);
        });
    };
    check_recovery_key();
    // A key saved elsewhere on this tab (the recovery card): check again. The
    // first run is the mount, already covered above.
    Effect::new(move |prev: Option<u32>| {
        let tick = rk_saved_tick.get();
        if prev.is_some_and(|p| p != tick) {
            check_recovery_key();
        }
        tick
    });

    // Check biometric availability + enabled state on load
    spawn_local(async move {
        // A failed check hides the biometric controls but says why (UX-FAIL-01).
        let available =
            match tauri_invoke_no_args::<BiometricStatusResponse>("is_biometric_available").await {
                Ok(status) => status.is_available,
                Err(e) => {
                    let _ = set_bio_error.try_set(Some(format!(
                        "Couldn't check biometric unlock. {}",
                        e.user_message()
                    )));
                    false
                }
            };
        let _ = set_bio_available.try_set(available);

        if available {
            match tauri_invoke_no_args::<bool>("is_biometric_enabled").await {
                Ok(enabled) => {
                    let _ = set_bio_enabled.try_set(enabled);
                }
                Err(e) => {
                    let _ = set_bio_error.try_set(Some(format!(
                        "Couldn't check whether biometric unlock is on. {}",
                        e.user_message()
                    )));
                }
            }
        }

        let _ = set_bio_loading.try_set(false);
    });

    // Close a recovery key modal without saving (pending key already dropped).
    let close_rk_modal = Callback::new(move |_: ()| set_active_modal.set(EncryptionModal::None));
    // A key was confirmed and stored: remember when, and show it as present.
    let rk_saved = Callback::new(move |_: ()| {
        set_active_modal.set(EncryptionModal::None);
        record_rk_verified(session.and_then(|s| s.get_untracked().user_id));
        set_rk_status.set(RecoveryKeyStatus::Present);
        rk_saved_tick.update(|t| *t = t.wrapping_add(1));
    });

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            // Header
            <div class="flex items-center gap-4 mb-5">
                <div class="w-14 h-14 rounded-2xl bg-primary-tint flex items-center justify-center text-primary"
                    inner_html=ICON_LOCK_LARGE
                ></div>
                <div>
                    <h3 class="text-lg font-semibold">"End-to-End Encryption"</h3>
                    <p class="text-sm text-text-secondary">"Your data is encrypted before it leaves this device. The server never sees your plaintext."</p>
                </div>
            </div>

            // Status rows
            <div class="border-t border-elevation-1-border pt-4 space-y-3">
                <EncryptionRow label="Algorithm" value="AES-256-GCM" />
                <EncryptionRow label="Key Derivation" value="Argon2id" />
                <EncryptionRow label="Encryption key" value=super::security_summary::KEY_STORAGE_FACT />
                <EncryptionRow label="Key Status" value="Active" />
                {move || {
                    let status = rk_status.get();
                    if matches!(status, RecoveryKeyStatus::Checking) {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <span class="text-sm text-text-secondary" role="status">"Checking..."</span>
                            </div>
                        }.into_any()
                    } else if matches!(status, RecoveryKeyStatus::CheckFailed(_)) {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <span class="text-sm text-text-secondary">"Unknown"</span>
                            </div>
                        }.into_any()
                    } else if status == RecoveryKeyStatus::Present {
                        let verified_at = rk_verified_key()
                            .and_then(|key| read_local_storage(&key))
                            .and_then(|iso| {
                                chrono::DateTime::parse_from_rfc3339(&iso).ok()
                            })
                            .map(|dt| dt.with_timezone(&chrono::Utc));
                        let verified_label = verified_at
                            .as_ref()
                            .map(|dt| format!("Verified {}", format_local_date(dt)))
                            .unwrap_or_else(|| "Saved".to_string());
                        let verified_full = verified_at.as_ref().map(format_local_datetime_sec);
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <div class="flex items-center gap-2">
                                    <span class="text-sm font-medium" title=verified_full data-testid="recovery-key-verified">{verified_label}</span>
                                    <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
                                </div>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Recovery Key"</span>
                                <div class="flex items-center gap-2">
                                    <span class="text-sm font-medium text-warning">"Not created"</span>
                                    <svg class="w-4 h-4 text-warning" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                        <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                                        <line x1="12" y1="9" x2="12" y2="13"/>
                                        <line x1="12" y1="17" x2="12.01" y2="17"/>
                                    </svg>
                                </div>
                            </div>
                        }.into_any()
                    }
                }}
                // Biometric Unlock status row (shown only when hardware is available)
                {move || {
                    if bio_loading.get() {
                        view! {
                            <div class="flex items-center justify-between py-1.5">
                                <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                <span class="text-sm text-text-secondary" role="status">"Checking..."</span>
                            </div>
                        }.into_any()
                    } else if bio_available.get() {
                        if bio_enabled.get() {
                            view! {
                                <div class="flex items-center justify-between py-1.5">
                                    <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                    <div class="flex items-center gap-2">
                                        <span class="text-sm font-medium">"Enabled"</span>
                                        <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
                                    </div>
                                </div>
                            }.into_any()
                        } else {
                            view! {
                                <div class="flex items-center justify-between py-1.5">
                                    <span class="text-sm text-text-secondary">"Biometric Unlock"</span>
                                    <span class="text-sm font-medium text-text-secondary">"Available"</span>
                                </div>
                            }.into_any()
                        }
                    } else {
                        // Not available on this device — hide the row entirely
                        ().into_any()
                    }
                }}
            </div>

            // Actions
            <div class="border-t border-elevation-1-border mt-4 pt-4">
                <h4 class="text-sm font-medium text-text-secondary mb-3">"Actions"</h4>
                <div class="flex flex-wrap gap-2">
                    {move || recovery_key_action(&rk_status.get()).map(|mode| {
                        let (label, next) = match mode {
                            RecoveryKeyMode::Create => ("Create Recovery Key", EncryptionModal::CreateRecoveryKey),
                            RecoveryKeyMode::Replace => ("Replace Recovery Key", EncryptionModal::ConfirmReplaceRecoveryKey),
                        };
                        view! {
                            <button
                                class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                                on:click=move |_| set_active_modal.set(next.clone())
                            >
                                {label}
                            </button>
                        }
                    })}
                    <button
                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                        on:click=move |_| set_active_modal.set(EncryptionModal::ChangePassword)
                    >
                        "Change Password"
                    </button>
                    // Biometric enable/disable button (shown only when hardware is available)
                    {move || {
                        if !bio_available.get() || bio_loading.get() {
                            return ().into_any();
                        }
                        if bio_enabled.get() {
                            view! {
                                <button
                                    class="px-4 py-2 rounded-xl text-sm font-medium border border-error-border text-error hover:bg-error-tint transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                    disabled=move || bio_action_loading.get()
                                    on:click=move |_| {
                                        set_bio_action_loading.set(true);
                                        let _ = set_bio_error.try_set(None);
                                        spawn_local(async move {
                                            match tauri_invoke_no_args::<()>("disable_biometric_unlock").await {
                                                Ok(_) => {
                                                    let _ = set_bio_enabled.try_set(false);
                                                }
                                                Err(e) => {
                                                    let _ = set_bio_error.try_set(Some(format!("Failed to disable: {}", e.user_message())));
                                                }
                                            }
                                            let _ = set_bio_action_loading.try_set(false);
                                        });
                                    }
                                >
                                    {move || if bio_action_loading.get() { "Disabling..." } else { "Disable Biometric Unlock" }}
                                </button>
                            }.into_any()
                        } else {
                            view! {
                                <button
                                    class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                                    disabled=move || bio_action_loading.get()
                                    on:click=move |_| {
                                        set_bio_action_loading.set(true);
                                        let _ = set_bio_error.try_set(None);
                                        spawn_local(async move {
                                            match tauri_invoke_no_args::<()>("enable_biometric_unlock").await {
                                                Ok(_) => {
                                                    let _ = set_bio_enabled.try_set(true);
                                                }
                                                Err(e) => {
                                                    let _ = set_bio_error.try_set(Some(format!("Failed to enable: {}", e.user_message())));
                                                }
                                            }
                                            let _ = set_bio_action_loading.try_set(false);
                                        });
                                    }
                                >
                                    {move || if bio_action_loading.get() { "Enabling..." } else { "Enable Biometric Unlock" }}
                                </button>
                            }.into_any()
                        }
                    }}
                </div>
            </div>

            // Biometric error
            {move || bio_error.get().map(|e| view! {
                <ErrorAlert message=e class="mt-3 mb-0" />
            })}

            // Couldn't check the recovery key: say so and offer Retry.
            {move || match rk_status.get() {
                RecoveryKeyStatus::CheckFailed(detail) => view! {
                    <div class="mt-4">
                        <LoadError
                            message=format!("Couldn't check your recovery key. {detail}")
                            on_retry=Callback::new(move |_| check_recovery_key())
                        />
                    </div>
                }.into_any(),
                _ => ().into_any(),
            }}

            // Warning (only shown if no recovery key)
            {move || (rk_status.get() == RecoveryKeyStatus::Missing).then(|| view! {
                <div class="mt-4 flex items-start gap-2 p-3 bg-warning-tint border border-warning-tint rounded-xl">
                    <svg class="w-4 h-4 text-warning flex-shrink-0 mt-0.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M10.29 3.86L1.82 18a2 2 0 001.71 3h16.94a2 2 0 001.71-3L13.71 3.86a2 2 0 00-3.42 0z"/>
                        <line x1="12" y1="9" x2="12" y2="13"/>
                        <line x1="12" y1="17" x2="12.01" y2="17"/>
                    </svg>
                    <p class="text-xs text-warning">"Recovery key not saved. If you forget your password and lose this device, your backup cannot be unlocked."</p>
                </div>
            })}
        </div>

        // Modals
        {move || match active_modal.get() {
            EncryptionModal::CreateRecoveryKey => view! {
                <RecoveryKeyModal mode=RecoveryKeyMode::Create on_close=close_rk_modal on_saved=rk_saved />
            }.into_any(),
            EncryptionModal::ConfirmReplaceRecoveryKey => view! {
                <ConfirmDialog
                    title="Replace recovery key?"
                    body="You will get a new recovery key. Your current key keeps working until you confirm the new one, then it stops working. Your backups are not affected."
                    confirm_label="Continue"
                    on_confirm=Callback::new(move |_| set_active_modal.set(EncryptionModal::ReplaceRecoveryKey))
                    on_cancel=Callback::new(move |_| set_active_modal.set(EncryptionModal::None))
                />
            }.into_any(),
            EncryptionModal::ReplaceRecoveryKey => view! {
                <RecoveryKeyModal mode=RecoveryKeyMode::Replace on_close=close_rk_modal on_saved=rk_saved />
            }.into_any(),
            EncryptionModal::ChangePassword => view! {
                <ChangePasswordModal
                    on_close=Callback::new(move |_| {
                        set_active_modal.set(EncryptionModal::None);
                    })
                />
            }.into_any(),
            EncryptionModal::None => ().into_any(),
        }}
    }
}

// ── Recovery Key Modal (Create / Replace) ──────────────────────────

/// Settings wrapper around the shared [`RecoveryKeyFlow`], inside an accessible
/// [`Modal`]. Closing the modal (button, Escape, Cancel) drops the pending key in the
/// desktop app; nothing was stored, so an existing key keeps working.
#[component]
pub(super) fn RecoveryKeyModal(
    mode: RecoveryKeyMode,
    /// Closed without saving.
    on_close: Callback<()>,
    /// The new key was confirmed and stored.
    on_saved: Callback<()>,
) -> impl IntoView {
    let title = match mode {
        RecoveryKeyMode::Create => "Create Recovery Key",
        RecoveryKeyMode::Replace => "Replace Recovery Key",
    };
    // Escape and the close button skip the flow's own Cancel, so drop the pending key here too.
    let close = Callback::new(move |_: ()| {
        spawn_local(async move {
            if let Err(e) = tauri_invoke_no_args::<()>("cancel_recovery_key").await {
                leptos::logging::warn!("cancel_recovery_key failed: {e}");
            }
        });
        on_close.run(());
    });
    view! {
        <Modal on_close=close title=title>
            <RecoveryKeyFlow mode=mode on_done=on_saved on_cancel=on_close />
        </Modal>
    }
}

// ── Change Password Modal ──────────────────────────────────────────

#[component]
fn ChangePasswordModal(on_close: Callback<()>) -> impl IntoView {
    let (current_password, set_current_password) = signal(String::new());
    let (new_password, set_new_password) = signal(String::new());
    let (confirm_password, set_confirm_password) = signal(String::new());
    let (error, set_error) = signal(Option::<String>::None);
    let (loading, set_loading) = signal(false);
    let (success, set_success) = signal(false);
    let (show_current, set_show_current) = signal(false);
    let (show_new, set_show_new) = signal(false);
    // Which fields the current error is about, for aria-invalid (UX-A11Y-05):
    // true = the new-password fields (local checks), false = the current password
    // (the desktop app rejected it).
    let (error_on_new, set_error_on_new) = signal(true);

    // Closing is ignored while the change is running, so the dialog can't vanish
    // with the result unknown.
    let close = Callback::new(move |_: ()| {
        if !loading.get_untracked() {
            on_close.run(());
        }
    });

    let on_submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        set_error.set(None);

        let new_pw = new_password.get_untracked();
        let confirm_pw = confirm_password.get_untracked();

        set_error_on_new.set(true);
        if new_pw != confirm_pw {
            set_error.set(Some("New passwords do not match.".to_string()));
            return;
        }

        // Same rule as initial setup (CRY-2): at least 12 characters.
        if let Err(rule) = api_types::encryption::validate_new_encryption_password(&new_pw) {
            set_error.set(Some(rule.to_string()));
            return;
        }

        set_loading.set(true);

        let current_pw = current_password.get_untracked();

        spawn_local(async move {
            let req = ChangeEncryptionPasswordRequest {
                current_password: current_pw,
                new_password: new_pw,
            };
            match tauri_invoke::<_, ()>("change_encryption_password", "request", req).await {
                Ok(()) => {
                    let _ = set_success.try_set(true);
                }
                Err(e) => {
                    let _ = set_error_on_new.try_set(false);
                    let _ = set_error.try_set(Some(e.user_message().to_string()));
                }
            }
            let _ = set_loading.try_set(false);
        });
    };

    let password_toggle_btn = move |show: ReadSignal<bool>, set_show: WriteSignal<bool>| {
        view! {
            // Reachable by keyboard and announced as a toggle (UX-A11Y-02).
            <button
                type="button"
                class="absolute right-3 top-1/2 -translate-y-1/2 text-text-secondary hover:text-text-primary transition-colors"
                on:click=move |_| set_show.set(!show.get_untracked())
                aria-pressed=move || if show.get() { "true" } else { "false" }
                aria-label=move || password_toggle_label(show.get())
            >
                {move || if show.get() {
                    view! {
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M17.94 17.94A10.07 10.07 0 0112 20c-7 0-11-8-11-8a18.45 18.45 0 015.06-5.94M9.9 4.24A9.12 9.12 0 0112 4c7 0 11 8 11 8a18.5 18.5 0 01-2.16 3.19m-6.72-1.07a3 3 0 11-4.24-4.24"/>
                            <line x1="1" y1="1" x2="23" y2="23"/>
                        </svg>
                    }.into_any()
                } else {
                    view! {
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"/>
                            <circle cx="12" cy="12" r="3"/>
                        </svg>
                    }.into_any()
                }}
            </button>
        }
    };

    let input_class = "w-full bg-input border border-border rounded-xl px-4 py-2.5 pr-10 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all";

    let current_invalid = move || aria_invalid(error.get().is_some() && !error_on_new.get());
    let current_describedby =
        move || (error.get().is_some() && !error_on_new.get()).then_some(CHANGE_PASSWORD_ERROR_ID);
    let new_invalid = move || aria_invalid(error.get().is_some() && error_on_new.get());
    let new_describedby =
        move || (error.get().is_some() && error_on_new.get()).then_some(CHANGE_PASSWORD_ERROR_ID);

    view! {
        <Modal on_close=close title="Change Encryption Password" max_width="max-w-md">
            <div>
                {move || if success.get() {
                    view! {
                        <div class="space-y-4 text-center py-4" role="status">
                            <div class="w-16 h-16 rounded-full bg-success-tint flex items-center justify-center mx-auto">
                                <svg class="w-8 h-8 text-success" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                    <path d="M22 11.08V12a10 10 0 11-5.93-9.14"/>
                                    <polyline points="22 4 12 14.01 9 11.01"/>
                                </svg>
                            </div>
                            <div>
                                <h4 class="text-lg font-semibold">"Password changed"</h4>
                                <p class="text-sm text-text-secondary mt-1">"Your encryption password has been updated successfully."</p>
                            </div>
                            <button
                                type="button"
                                class="w-full btn-gradient text-white py-2.5 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint"
                                on:click=move |_| on_close.run(())
                            >
                                "Done"
                            </button>
                        </div>
                    }.into_any()
                } else {
                    view! {
                        <form on:submit=on_submit class="space-y-4">
                            <p class="text-sm text-text-secondary">
                                "Enter your current password and choose a new one. Your recovery key (if exported) will remain valid."
                            </p>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-current-password">"Current Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_current.get() { "text" } else { "password" }
                                        id="settings-current-password"
                                        class=input_class
                                        placeholder="Enter current password"
                                        aria-invalid=current_invalid
                                        aria-describedby=current_describedby
                                        prop:value=move || current_password.get()
                                        on:input=move |ev| set_current_password.set(event_target_value(&ev))
                                        required
                                    />
                                    {password_toggle_btn(show_current, set_show_current)}
                                </div>
                            </div>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-new-password">"New Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_new.get() { "text" } else { "password" }
                                        id="settings-new-password"
                                        class=input_class
                                        placeholder="Enter new password"
                                        aria-invalid=new_invalid
                                        aria-describedby=new_describedby
                                        prop:value=move || new_password.get()
                                        on:input=move |ev| set_new_password.set(event_target_value(&ev))
                                        required
                                    />
                                    {password_toggle_btn(show_new, set_show_new)}
                                </div>
                            </div>

                            <div>
                                <label class="block text-sm font-medium text-text-secondary mb-1.5" for="settings-confirm-password">"Confirm New Password"</label>
                                <div class="relative">
                                    <input
                                        type=move || if show_new.get() { "text" } else { "password" }
                                        id="settings-confirm-password"
                                        class=input_class
                                        placeholder="Confirm new password"
                                        aria-invalid=new_invalid
                                        aria-describedby=new_describedby
                                        prop:value=move || confirm_password.get()
                                        on:input=move |ev| set_confirm_password.set(event_target_value(&ev))
                                        required
                                    />
                                </div>
                            </div>

                            {move || error.get().map(|e| view! {
                                <ErrorAlert message=e class="mb-0" id=CHANGE_PASSWORD_ERROR_ID />
                            })}

                            <div class="flex gap-3 pt-2">
                                <button
                                    type="button"
                                    class="flex-1 py-2.5 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-bg transition-all disabled:opacity-50"
                                    disabled=move || loading.get()
                                    on:click=move |_| close.run(())
                                >
                                    "Cancel"
                                </button>
                                <button
                                    type="submit"
                                    class="flex-1 btn-gradient text-white py-2.5 rounded-xl font-medium text-sm shadow-lg shadow-primary-tint disabled:opacity-50"
                                    disabled=move || loading.get()
                                >
                                    {move || if loading.get() { "Changing..." } else { "Change Password" }}
                                </button>
                            </div>
                        </form>
                    }.into_any()
                }}
            </div>
        </Modal>
    }
}

/// Accessible name of the show/hide password button for its current state.
fn password_toggle_label(shown: bool) -> &'static str {
    if shown {
        "Hide password"
    } else {
        "Show password"
    }
}

/// Element id of the change-password error, for `aria-describedby`.
const CHANGE_PASSWORD_ERROR_ID: &str = "change-password-error";

#[component]
fn EncryptionRow(label: &'static str, value: &'static str) -> impl IntoView {
    view! {
        <div class="flex items-center justify-between py-1.5">
            <span class="text-sm text-text-secondary">{label}</span>
            <div class="flex items-center gap-2">
                <span class="text-sm font-medium">{value}</span>
                <span class="text-success" inner_html=ICON_CHECK_CIRCLE></span>
            </div>
        </div>
    }
}

// ── Backup Security Stats ──────────────────────────────────────────

#[component]
fn BackupSecurityStats() -> impl IntoView {
    let (stats, set_stats) = signal(Option::<GetDashboardStatsResponse>::None);
    // Why the stats failed to load; replaces the endless skeleton with Retry.
    let (stats_error, set_stats_error) = signal(Option::<String>::None);

    let load_stats = move || {
        let _ = set_stats_error.try_set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<GetDashboardStatsResponse>("get_dashboard_stats").await {
                Ok(resp) => {
                    let _ = set_stats.try_set(Some(resp));
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load backup stats: {e}");
                    let _ = set_stats_error.try_set(Some(format!(
                        "Couldn't load backup security details. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };
    load_stats();

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Backup Security"</h3>
            </div>
            {move || stats_error.get().map(|msg| view! {
                <LoadError message=msg on_retry=Callback::new(move |_| load_stats()) />
            })}
            {move || {
                if stats_error.get().is_some() {
                    return ().into_any();
                }
                match stats.get() {
                    None => view! {
                        <div class="space-y-3 animate-pulse">
                            {(0..4).map(|_| view! {
                                <div class="flex justify-between py-2">
                                    <div class="h-4 bg-bg rounded w-1/3"></div>
                                    <div class="h-4 bg-bg rounded w-1/4"></div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any(),
                    Some(s) => {
                        let savings_pct = if s.total_original_bytes > 0 {
                            let saved = s.total_original_bytes - s.total_uploaded_bytes;
                            format!("{:.1}%", (saved as f64 / s.total_original_bytes as f64 * 100.0).max(0.0))
                        } else {
                            "--".to_string()
                        };

                        view! {
                            <div class="space-y-3">
                                <div class="flex justify-between py-2 border-b border-border">
                                    <span class="text-sm text-text-secondary">"Encrypted files"</span>
                                    <span class="text-sm font-medium">{s.total_files_protected.to_string()}</span>
                                </div>
                                <div class="flex justify-between py-2 border-b border-border">
                                    <span class="text-sm text-text-secondary">"Original data"</span>
                                    <span class="text-sm font-medium">{format_bytes(s.total_original_bytes as u64)}</span>
                                </div>
                                <div class="flex justify-between py-2 border-b border-border">
                                    <span class="text-sm text-text-secondary">"Storage used"</span>
                                    <span class="text-sm font-medium">{format_bytes(s.total_uploaded_bytes as u64)}</span>
                                </div>
                                <div class="flex justify-between py-2 border-b border-border">
                                    <span class="text-sm text-text-secondary">"Dedup savings"</span>
                                    <span class="text-sm font-medium">{savings_pct}</span>
                                </div>
                            </div>
                        }.into_any()
                    }
                }
            }}
        </div>
    }
}

// ── Device Security Section ────────────────────────────────────────

#[component]
fn DeviceSecuritySection() -> impl IntoView {
    let (session, _) = use_context::<SessionSignal>().unwrap();

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <rect x="5" y="2" width="14" height="20" rx="2" ry="2"/>
                        <line x1="12" y1="18" x2="12.01" y2="18"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"This Device"</h3>
            </div>
            <div class="space-y-3">
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-sm text-text-secondary">"Platform"</span>
                    <span class="text-sm font-medium capitalize">{move || session.get().device_platform.clone()}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-sm text-text-secondary">"Display name"</span>
                    <span class="text-sm font-medium">{move || {
                        session.get().device_display_name.clone().unwrap_or_else(|| "\u{2014}".to_string())
                    }}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-sm text-text-secondary">"Device ID"</span>
                    <span class="text-sm font-mono truncate ml-4" title=move || session.get().physical_device_id.clone()>
                        {move || {
                            let id = session.get().physical_device_id.clone();
                            if id.len() > 16 { format!("{}...", &id[..16]) } else { id }
                        }}
                    </span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-sm text-text-secondary">"Registered"</span>
                    <span class="text-sm font-medium">{move || {
                        if session.get().device_registered {
                            view! { <span class="text-success">"Yes"</span> }.into_any()
                        } else {
                            view! { <span class="text-warning">"No"</span> }.into_any()
                        }
                    }}</span>
                </div>
            </div>
        </div>
    }
}

// ── Account Section ────────────────────────────────────────────────

#[component]
fn AccountSection() -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("AccountSection rendered without SessionSignal context");
        return ().into_any();
    };

    let (capabilities, set_capabilities) = signal(Option::<CapabilitiesResponse>::None);
    // Why the plan couldn't be loaded (UX-PAY-02); the plan row offers Retry.
    let (plan_error, set_plan_error) = signal(Option::<String>::None);
    let (portal_error, set_portal_error) = signal(Option::<String>::None);
    let (confirm_sign_out, set_confirm_sign_out) = signal(false);

    let load_plan = move || {
        let _ = set_plan_error.try_set(None);
        spawn_local(async move {
            match tauri_invoke_no_args::<CapabilitiesResponse>("get_capabilities").await {
                Ok(resp) => {
                    let _ = set_capabilities.try_set(Some(resp));
                }
                Err(e) => {
                    leptos::logging::warn!("Settings: failed to load capabilities: {e}");
                    let _ = set_plan_error.try_set(Some(e.user_message().to_string()));
                }
            }
        });
    };
    load_plan();

    // D8: locking only asks for the password again, so it needs no confirmation.
    let session_controls = SessionControls::from_context();
    let on_lock = move |_: leptos::ev::MouseEvent| session_controls.lock();

    // D8: signing out stops scheduled backups, so ask first.
    let on_logout = move |_: leptos::ev::MouseEvent| set_confirm_sign_out.set(true);

    view! {
        <div class="glass bg-elevation-2 border border-elevation-2-border shadow-elevation-2 rounded-2xl p-6">
            <h3 class="text-lg font-semibold mb-4">"Account"</h3>
            <div class="space-y-3">
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"Name"</span>
                    <span class="text-sm">{move || {
                        let s = session.get();
                        if s.user_name.is_empty() { "\u{2014}".to_string() } else { s.user_name.clone() }
                    }}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"Email"</span>
                    <span class="text-sm">{move || {
                        let s = session.get();
                        if s.user_email.is_empty() { "\u{2014}".to_string() } else { s.user_email.clone() }
                    }}</span>
                </div>
                <div class="flex justify-between py-2 border-b border-border">
                    <span class="text-text-secondary text-sm">"User ID"</span>
                    <div class="flex items-center gap-1.5 text-sm font-mono">
                        {move || match session.get().user_id {
                            None => view! {
                                <span>"\u{2014}"</span>
                            }.into_any(),
                            Some(id) => {
                                let full_id = id.to_string();
                                let display = masked_uuid(&id);
                                view! {
                                    <span>{display}</span>
                                    <button
                                        class="text-text-secondary/60 hover:text-text-primary transition-colors"
                                        title="Copy full user ID"
                                        aria-label="Copy full user ID"
                                        on:click=move |_| copy_to_clipboard(&full_id)
                                    >
                                        <svg class="w-3 h-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2"><rect x="9" y="9" width="13" height="13" rx="2" ry="2"/><path d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"/></svg>
                                    </button>
                                }.into_any()
                            }
                        }}
                    </div>
                </div>
                // The plan row appears only when the server describes a plan
                // (label or plan pages) or the check failed. Self-hosted servers
                // send no plan, so the row is hidden there. The label, if any, is
                // the server's own wording; the app never names a plan or price.
                {move || {
                    if let Some(detail) = plan_error.get() {
                        return view! {
                            <div class="flex justify-between items-center py-2 border-b border-border">
                                <span class="text-text-secondary text-sm">"Plan"</span>
                                <span class="text-sm text-warning" role="alert" title=detail>
                                    {PLAN_UNKNOWN_MESSAGE}" "
                                    <button
                                        type="button"
                                        class="text-sm text-primary-light hover:underline"
                                        on:click=move |_| load_plan()
                                    >
                                        {shared_ui::display::LOAD_ERROR_RETRY_LABEL}
                                    </button>
                                </span>
                            </div>
                        }.into_any();
                    }
                    let Some(plan) = capabilities.get().and_then(|c| c.plan) else {
                        return ().into_any();
                    };
                    let has_upgrade = plan.upgrade_url.is_some();
                    let has_manage = plan.manage_url.is_some();
                    view! {
                        <div class="flex justify-between items-center py-2 border-b border-border" data-testid="plan-row">
                            <span class="text-text-secondary text-sm">"Plan"</span>
                            <div class="flex items-center gap-2">
                                <span class="text-sm font-medium">{plan.label.unwrap_or_else(|| "\u{2014}".to_string())}</span>
                                {has_upgrade.then(|| view! {
                                    <button
                                        type="button"
                                        class="text-xs text-primary-light hover:underline"
                                        data-testid="plan-upgrade"
                                        on:click=move |_| open_upgrade_page()
                                    >
                                        "Upgrade"
                                    </button>
                                })}
                                {has_manage.then(|| view! {
                                    <button
                                        type="button"
                                        class="text-xs text-primary-light hover:underline"
                                        data-testid="plan-manage"
                                        on:click=move |_| {
                                            set_portal_error.set(None);
                                            spawn_local(async move {
                                                if let Err(e) = tauri_invoke::<_, ()>("open_plan_page", "page", "manage").await {
                                                    let _ = set_portal_error.try_set(Some(
                                                        e.ui_message("Couldn't open your plan page"),
                                                    ));
                                                }
                                            });
                                        }
                                    >
                                        "Manage plan"
                                    </button>
                                })}
                            </div>
                        </div>
                    }.into_any()
                }}
            </div>
            {move || portal_error.get().map(|e| view! {
                <ErrorAlert message=e class="mt-2 mb-0" />
            })}
            {move || confirm_sign_out.get().then(|| view! {
                <ConfirmDialog
                    title="Sign out?"
                    body=SIGN_OUT_CONFIRM_BODY
                    confirm_label="Sign out"
                    on_confirm=Callback::new(move |_| {
                        session_controls.sign_out();
                        set_confirm_sign_out.set(false);
                    })
                    on_cancel=Callback::new(move |_| set_confirm_sign_out.set(false))
                />
            })}

            // Lock & Sign Out actions
            <div class="mt-6 pt-4 border-t border-border flex flex-wrap gap-3">
                <button
                    class="flex items-center gap-2 px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                    on:click=on_lock
                >
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <rect x="3" y="11" width="18" height="11" rx="2" ry="2"/>
                        <path d="M7 11V7a5 5 0 0110 0v4"/>
                    </svg>
                    "Lock"
                </button>
                <button
                    class="flex items-center gap-2 px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-error-tint hover:text-error hover:border-error-border transition-all"
                    on:click=on_logout
                >
                    <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M9 21H5a2 2 0 01-2-2V5a2 2 0 012-2h4"/>
                        <polyline points="16 17 21 12 16 7"/>
                        <line x1="21" y1="12" x2="9" y2="12"/>
                    </svg>
                    "Sign Out"
                </button>
            </div>
        </div>
    }
    .into_any()
}

/// Body of the "Sign out?" dialog (D8).
const SIGN_OUT_CONFIRM_BODY: &str =
    "Scheduled backups stop until you sign in again on this device.";

// ═══════════════════════════════════════════════════════════════════
// PREFERENCES TAB — Appearance
// ═══════════════════════════════════════════════════════════════════

#[component]
fn PreferencesTab() -> impl IntoView {
    view! {
        <div class="space-y-6">
            <AppearanceSection />
            <DateFormatSection />
            <DisplayDensitySection />
            <UpdateSection />
        </div>
    }
}

// ── Update Section ─────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Deserialize)]
struct UpdateInfo {
    version: String,
    body: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available(String, Option<String>), // (version, notes)
    Installing,
    /// `install_update` returned without the app restarting.
    Installed,
    Error(String),
}

#[component]
fn UpdateSection() -> impl IntoView {
    let (status, set_status) = signal(UpdateStatus::Idle);

    let check = move |_| {
        set_status.set(UpdateStatus::Checking);
        spawn_local(async move {
            match tauri_invoke_no_args::<Option<UpdateInfo>>("check_for_updates").await {
                Ok(Some(info)) => {
                    set_status.set(UpdateStatus::Available(info.version, info.body));
                }
                Ok(None) => {
                    set_status.set(UpdateStatus::UpToDate);
                }
                Err(e) => {
                    let _ = set_status.try_set(UpdateStatus::Error(format!(
                        "Couldn't check for updates. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    let install = move |_| {
        set_status.set(UpdateStatus::Installing);
        spawn_local(async move {
            match tauri_invoke_no_args::<()>("install_update").await {
                // Normally the app restarts before this; say what to do if it didn't.
                Ok(()) => {
                    let _ = set_status.try_set(UpdateStatus::Installed);
                }
                Err(e) => {
                    let _ = set_status.try_set(UpdateStatus::Error(format!(
                        "Couldn't install the update. {}",
                        e.user_message()
                    )));
                }
            }
        });
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M21 15v4a2 2 0 01-2 2H5a2 2 0 01-2-2v-4"/>
                        <polyline points="7 10 12 15 17 10"/>
                        <line x1="12" y1="15" x2="12" y2="3"/>
                    </svg>
                </div>
                <div>
                    <h3 class="text-lg font-semibold">"Software Update"</h3>
                    <p class="text-xs text-text-secondary">"CloudLess v"{env!("CARGO_PKG_VERSION")}</p>
                </div>
            </div>

            {move || match status.get() {
                UpdateStatus::Idle | UpdateStatus::UpToDate => {
                    let label = if status.get() == UpdateStatus::UpToDate {
                        "You're up to date"
                    } else {
                        "Check for updates"
                    };
                    view! {
                        <div class="flex items-center justify-between">
                            {if status.get() == UpdateStatus::UpToDate {
                                view! {
                                    <p class="text-sm text-success" role="status">"You're up to date."</p>
                                }.into_any()
                            } else {
                                view! { <span /> }.into_any()
                            }}
                            <button
                                class="ml-auto px-4 py-2 text-sm font-medium rounded-xl border border-primary text-primary-light hover:bg-primary-tint transition-colors"
                                on:click=check
                            >
                                {label}
                            </button>
                        </div>
                    }.into_any()
                }
                UpdateStatus::Checking => view! {
                    <div class="flex items-center gap-2 text-sm text-text-secondary" role="status">
                        <span class="w-4 h-4 border-2 border-primary border-t-transparent rounded-full animate-spin inline-block"></span>
                        "Checking for updates..."
                    </div>
                }.into_any(),
                UpdateStatus::Available(version, notes) => view! {
                    <div class="space-y-3">
                        <div class="p-3 rounded-xl bg-primary-tint border border-primary-ring text-sm">
                            <p class="font-medium text-primary-light">"Update available: v"{version.clone()}</p>
                            {notes.as_ref().map(|n| view! {
                                <p class="text-text-secondary mt-1 text-xs">{n.clone()}</p>
                            })}
                        </div>
                        <div class="flex gap-2">
                            <button
                                class="px-4 py-2 text-sm font-medium rounded-xl btn-gradient text-white shadow-lg shadow-primary-tint hover:shadow-xl transition-all"
                                on:click=install
                            >
                                "Install Now"
                            </button>
                            <button
                                class="px-4 py-2 text-sm font-medium rounded-xl border border-border text-text-secondary hover:text-text-primary transition-colors"
                                on:click=move |_| set_status.set(UpdateStatus::Idle)
                            >
                                "Later"
                            </button>
                        </div>
                    </div>
                }.into_any(),
                UpdateStatus::Installing => view! {
                    <div class="flex items-center gap-2 text-sm text-text-secondary" role="status">
                        <span class="w-4 h-4 border-2 border-primary border-t-transparent rounded-full animate-spin inline-block"></span>
                        "Downloading and installing update... The app will restart shortly."
                    </div>
                }.into_any(),
                UpdateStatus::Installed => view! {
                    <p class="text-sm text-success" role="status">
                        "Update installed. Quit and reopen CloudLess if it doesn't restart by itself."
                    </p>
                }.into_any(),
                UpdateStatus::Error(msg) => view! {
                    <div class="flex items-center justify-between">
                        <p class="text-sm text-error" role="alert">{msg}</p>
                        <button
                            class="px-4 py-2 text-sm font-medium rounded-xl border border-border text-text-secondary hover:text-text-primary transition-colors"
                            on:click=move |_| set_status.set(UpdateStatus::Idle)
                        >
                            "Retry"
                        </button>
                    </div>
                }.into_any(),
            }}
        </div>
    }
}

// ── Appearance Section ─────────────────────────────────────────────

#[component]
fn AppearanceSection() -> impl IntoView {
    let (preference, set_preference) = signal(theme::get_theme_preference());

    let on_select = move |value: &'static str| {
        theme::set_theme(value);
        set_preference.set(value.to_string());
    };

    let btn_class = move |value: &str| {
        if preference.get() == value {
            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
        } else {
            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
        }
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="5"/>
                        <path d="M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Appearance"</h3>
            </div>

            <div class="flex items-center justify-between">
                <div>
                    <p class="text-sm font-medium">"Theme"</p>
                    <p class="text-xs text-text-secondary">"Choose your preferred color scheme"</p>
                </div>
                <div class="flex gap-1 bg-bg rounded-full p-1">
                    <button
                        class=move || btn_class("auto")
                        on:click=move |_| on_select("auto")
                    >
                        "Auto"
                    </button>
                    <button
                        class=move || btn_class("light")
                        on:click=move |_| on_select("light")
                    >
                        "Light"
                    </button>
                    <button
                        class=move || btn_class("dark")
                        on:click=move |_| on_select("dark")
                    >
                        "Dark"
                    </button>
                </div>
            </div>
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// DATA MANAGEMENT TAB — Retention Settings + GC + GC History
// ═══════════════════════════════════════════════════════════════════

#[component]
fn DataManagementTab() -> impl IntoView {
    // The saved Bin retention, shared so the cleanup confirmation can name it
    // (UX-SAFE-12). `None` until loaded.
    let saved_days = RwSignal::new(Option::<i32>::None);
    view! {
        <div class="space-y-6">
            <RetentionSettingsSection saved_days=saved_days />
            <GarbageCollectionSection saved_days=saved_days />
            <GcHistorySection />
        </div>
    }
}

// ── Retention Settings Section ─────────────────────────────────────

/// Bin retention choices. The server accepts 7 to 30 days only
/// (`api_server` `gc::application::update_retention_settings`); longer options
/// used to be offered and were always rejected.
const RETENTION_OPTIONS: &[(i32, &str)] = &[
    (7, "7 days"),
    (14, "14 days"),
    (21, "21 days"),
    (30, "30 days"),
];

/// Warning shown while the chosen retention is shorter than the saved one
/// (UX-SAFE-12): the next cleanup deletes items the old setting still kept.
/// `None` when the setting isn't lowered or the saved value is unknown.
pub(crate) fn retention_lowering_warning(saved: Option<i32>, chosen: i32) -> Option<String> {
    match saved {
        Some(saved) if chosen < saved => Some(format!(
            "Lowering the retention to {chosen} days means the next cleanup permanently \
             deletes Bin items older than {chosen} days, including items the current \
             {saved}-day setting would keep."
        )),
        _ => None,
    }
}

/// Body of the "Run cleanup?" confirmation (UX-SAFE-12 / N8): what is deleted for
/// good, with the retention days when known.
pub(crate) fn gc_confirm_message(days: Option<i32>) -> String {
    let older = match days {
        Some(d) => format!("older than {d} days"),
        None => "past the retention period".to_string(),
    };
    format!(
        "This permanently deletes Bin items {older} and frees their storage. They can't be \
         restored afterwards."
    )
}

#[component]
fn RetentionSettingsSection(saved_days: RwSignal<Option<i32>>) -> impl IntoView {
    let loading = RwSignal::new(true);
    let saving = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let retention_days = RwSignal::new(30i32);
    // "Saved" confirmation after a successful save; cleared on the next change.
    let saved_notice = RwSignal::new(false);

    spawn_local(async move {
        match tauri_invoke_no_args::<GetRetentionSettingsResponse>("get_retention_settings").await {
            Ok(resp) => {
                let _ = retention_days.try_set(resp.bin_retention_days);
                let _ = saved_days.try_set(Some(resp.bin_retention_days));
            }
            Err(e) => {
                let _ = error.try_set(Some(e.ui_message("Couldn't load the Bin settings")));
            }
        }
        let _ = loading.try_set(false);
    });

    let on_save = move |_| {
        saving.set(true);
        error.set(None);
        saved_notice.set(false);
        let days = retention_days.get_untracked();

        spawn_local(async move {
            match tauri_invoke::<_, ()>("update_retention_settings", "bin_retention_days", days)
                .await
            {
                Ok(()) => {
                    let _ = saved_days.try_set(Some(days));
                    let _ = saved_notice.try_set(true);
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.ui_message("Couldn't save the Bin settings")));
                }
            }
            let _ = saving.try_set(false);
        });
    };

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="10" />
                        <polyline points="12 6 12 12 16 14" />
                    </svg>
                </div>
                <div>
                    <h3 class="text-lg font-semibold">"Bin Retention"</h3>
                    <p class="text-xs text-text-secondary">"How long deleted versions stay in the bin before permanent removal"</p>
                </div>
            </div>

            {move || loading.get().then(|| view! {
                <p class="text-text-secondary text-sm">"Loading..."</p>
            })}

            {move || (!loading.get()).then(|| {
                let current_days = retention_days.get();
                let options = RETENTION_OPTIONS.iter().copied();
                view! {
                    <div class="space-y-4">
                        <div>
                            <label for="bin-retention-select" class="block text-sm font-medium text-text-secondary mb-1.5">"Retention period"</label>
                            <div class="flex items-center gap-3">
                                <select
                                    id="bin-retention-select"
                                    class="flex-1 bg-input border border-border rounded-xl px-4 py-2.5 text-text-primary text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                                    on:change=move |ev| {
                                        let val: i32 = event_target_value(&ev).parse().unwrap_or(30);
                                        retention_days.set(val);
                                        saved_notice.set(false);
                                    }
                                >
                                    {options.into_iter().map(|(days, label)| {
                                        let selected = days == current_days;
                                        view! { <option value={days.to_string()} selected=selected>{label}</option> }
                                    }).collect_view()}
                                </select>
                                <button
                                    class="px-4 py-2.5 rounded-xl text-sm font-medium bg-primary-tint text-primary border border-primary-glow hover:bg-primary hover:text-white transition-all disabled:opacity-50"
                                    on:click=on_save
                                    disabled=move || saving.get()
                                >
                                    {move || if saving.get() { "Saving..." } else { "Save" }}
                                </button>
                            </div>
                        </div>

                        <p class="text-xs text-text-secondary">
                            "Versions moved to the Bin are permanently deleted after this period, the next time cleanup runs."
                        </p>

                        {move || retention_lowering_warning(saved_days.get(), retention_days.get()).map(|w| view! {
                            <p role="status" data-testid="retention-lowering-warning" class="text-xs text-warning">{w}</p>
                        })}

                        {move || saved_notice.get().then(|| view! {
                            <SuccessAlert message="Saved" class="" />
                        })}

                        {move || error.get().map(|e| view! {
                            <ErrorAlert message=e class="" />
                        })}
                    </div>
                }
            })}
        </div>
    }
}

// ── Garbage Collection Section ─────────────────────────────────────

#[component]
fn GarbageCollectionSection(saved_days: RwSignal<Option<i32>>) -> impl IntoView {
    let running = RwSignal::new(false);
    let error = RwSignal::new(Option::<String>::None);
    let result = RwSignal::new(Option::<GcSummary>::None);
    // UX-SAFE-12: cleanup deletes for good, so it asks first.
    let confirm_gc = RwSignal::new(false);

    let on_run_gc = move |()| {
        confirm_gc.set(false);
        running.set(true);
        error.set(None);
        result.set(None);

        spawn_local(async move {
            match tauri_invoke_no_args::<GcSummary>("run_garbage_collection").await {
                Ok(summary) => {
                    let _ = result.try_set(Some(summary));
                }
                Err(e) => {
                    let _ = error.try_set(Some(e.ui_message("Couldn't run cleanup")));
                }
            }
            let _ = running.try_set(false);
        });
    };

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <polyline points="3 6 5 6 21 6"/>
                        <path d="M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"/>
                    </svg>
                </div>
                <div>
                    <h3 class="text-lg font-semibold">"Garbage Collection"</h3>
                    <p class="text-xs text-text-secondary">"Permanently delete expired bin items and free storage space"</p>
                </div>
            </div>

            <div class="space-y-4">
                <button
                    class="w-full py-2.5 rounded-xl text-sm font-medium bg-primary-tint text-primary border border-primary-glow hover:bg-primary hover:text-white transition-all disabled:opacity-50 disabled:cursor-not-allowed"
                    on:click=move |_| confirm_gc.set(true)
                    disabled=move || running.get()
                >
                    {move || if running.get() {
                        "Running Garbage Collection..."
                    } else {
                        "Run Garbage Collection Now"
                    }}
                </button>

                {move || confirm_gc.get().then(|| view! {
                    <ConfirmDialog
                        title="Run cleanup now?"
                        body=gc_confirm_message(saved_days.get_untracked())
                        confirm_label="Delete permanently"
                        destructive=true
                        busy=running
                        on_confirm=Callback::new(on_run_gc)
                        on_cancel=Callback::new(move |()| confirm_gc.set(false))
                    />
                })}

                {move || running.get().then(|| view! {
                    <div class="flex items-center gap-2 py-2 px-3 bg-primary-tint border border-primary-tint rounded-xl">
                        <div class="animate-spin w-4 h-4 border-2 border-primary border-t-transparent rounded-full"></div>
                        <span class="text-primary text-xs">"Collecting expired versions and cleaning up orphaned chunks..."</span>
                    </div>
                })}

                {move || result.get().map(|summary| {
                    let freed = format_bytes(summary.storage_freed_bytes as u64);
                    view! {
                        <div class="flex items-start gap-2 p-3 bg-success-tint border border-success rounded-xl">
                            <svg class="w-4 h-4 text-success flex-shrink-0 mt-0.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                <path d="M22 11.08V12a10 10 0 11-5.93-9.14"/>
                                <polyline points="22 4 12 14.01 9 11.01"/>
                            </svg>
                            <div class="text-xs text-success">
                                <p class="font-medium">"Garbage collection complete"</p>
                                <p class="mt-1">
                                    {format!(
                                        "{} version{} deleted, {} chunk{} removed, {} freed",
                                        summary.versions_deleted,
                                        if summary.versions_deleted == 1 { "" } else { "s" },
                                        summary.chunks_deleted,
                                        if summary.chunks_deleted == 1 { "" } else { "s" },
                                        freed,
                                    )}
                                </p>
                            </div>
                        </div>
                    }
                })}

                {move || error.get().map(|e| view! {
                    <ErrorAlert message=e class="" />
                })}
            </div>
        </div>
    }
}

// ── GC History Section ─────────────────────────────────────────────

#[component]
fn GcHistorySection() -> impl IntoView {
    let loading = RwSignal::new(true);
    let runs = RwSignal::new(Vec::<GcRunSummary>::new());
    let error = RwSignal::new(Option::<String>::None);

    spawn_local(async move {
        match tauri_invoke::<_, ListGcRunsResponse>("list_gc_runs", "limit", 10i32).await {
            Ok(resp) => {
                let _ = runs.try_set(resp.runs);
            }
            Err(e) => {
                let _ = error.try_set(Some(e.ui_message("Couldn't load cleanup history")));
            }
        }
        let _ = loading.try_set(false);
    });

    view! {
        <div class="glass bg-elevation-1 border border-elevation-1-border shadow-elevation-1 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/>
                        <polyline points="14 2 14 8 20 8"/>
                        <line x1="16" y1="13" x2="8" y2="13"/>
                        <line x1="16" y1="17" x2="8" y2="17"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"GC History"</h3>
            </div>

            {move || {
                if loading.get() {
                    return view! {
                        <div class="space-y-2">
                            {(0..3).map(|_| view! {
                                <div class="flex items-center justify-between py-3 px-4 bg-bg/30 border border-border rounded-xl animate-pulse">
                                    <div class="flex items-center gap-3">
                                        <div class="h-5 w-16 bg-bg rounded-full"></div>
                                        <div class="h-4 w-32 bg-bg rounded"></div>
                                    </div>
                                    <div class="h-4 w-24 bg-bg rounded"></div>
                                </div>
                            }).collect_view()}
                        </div>
                    }.into_any();
                }

                if let Some(e) = error.get() {
                    return view! {
                        <ErrorAlert message=e class="" />
                    }.into_any();
                }

                let list = runs.get();
                if list.is_empty() {
                    return view! {
                        <p class="text-text-secondary text-sm">"No garbage collection runs yet."</p>
                    }.into_any();
                }

                view! {
                    <div class="space-y-2">
                        {list.into_iter().map(|run| {
                            let status_class = match run.status {
                                GcRunStatus::Completed => "bg-success-tint text-success",
                                GcRunStatus::Failed => "bg-error-tint text-error",
                                GcRunStatus::Running => "bg-warning-tint text-warning",
                            };
                            let status_label = match run.status {
                                GcRunStatus::Completed => "Completed",
                                GcRunStatus::Failed => "Failed",
                                GcRunStatus::Running => "Running",
                            };
                            let freed = format_bytes(run.storage_freed_bytes as u64);
                            // One date style (POLISH-1): compact, seconds in the tooltip.
                            let started = format_local_datetime_compact(&run.started_at);
                            let started_full = format_local_datetime_sec(&run.started_at);
                            let duration = run.completed_at.map(|c| {
                                let diff = c - run.started_at;
                                let secs = diff.num_seconds();
                                if secs < 60 {
                                    format!("{}s", secs)
                                } else {
                                    format!("{}m {}s", secs / 60, secs % 60)
                                }
                            });

                            view! {
                                <div class="flex items-center justify-between py-3 px-4 bg-bg/30 border border-border rounded-xl">
                                    <div class="flex items-center gap-3 min-w-0">
                                        <span class={format!("inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-medium {}", status_class)}>
                                            {status_label}
                                        </span>
                                        <div class="min-w-0">
                                            <div class="text-sm font-medium">
                                                {format!(
                                                    "{} version{}, {} chunk{}",
                                                    run.versions_deleted,
                                                    if run.versions_deleted == 1 { "" } else { "s" },
                                                    run.chunks_deleted,
                                                    if run.chunks_deleted == 1 { "" } else { "s" },
                                                )}
                                            </div>
                                            <div class="text-xs text-text-secondary">
                                                <span title=started_full data-testid="cleanup-run-date">{started}</span>
                                                {duration.map(|d| format!(" ({d})"))}
                                            </div>
                                        </div>
                                    </div>
                                    <div class="text-right flex-shrink-0 ml-3">
                                        <div class="text-sm font-medium">{freed}</div>
                                        <div class="text-xs text-text-secondary">"freed"</div>
                                    </div>
                                </div>
                            }
                        }).collect_view()}
                    </div>
                }.into_any()
            }}
        </div>
    }
}

// ── localStorage preference helpers ────────────────────────────────

fn get_pref(key: &str, default: &str) -> String {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|ls| ls.get_item(key).ok().flatten())
        .unwrap_or_else(|| default.to_string())
}

fn set_pref(key: &str, value: &str) {
    if let Some(ls) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = ls.set_item(key, value);
    }
}

// ── Date Format Section ────────────────────────────────────────────

#[component]
fn DateFormatSection() -> impl IntoView {
    let stored = get_pref("date_format_24h", "false");
    let (is_24h, set_is_24h) = signal(stored == "true");

    let toggle = move |_| {
        let new_val = !is_24h.get_untracked();
        set_is_24h.set(new_val);
        set_pref("date_format_24h", if new_val { "true" } else { "false" });
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <circle cx="12" cy="12" r="10"/>
                        <polyline points="12 6 12 12 16 14"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Date & Time"</h3>
            </div>

            <div class="flex items-center justify-between">
                <div>
                    <p class="text-sm font-medium">"Time format"</p>
                    <p class="text-xs text-text-secondary">"Choose 12-hour or 24-hour clock"</p>
                </div>
                <div class="flex gap-1 bg-bg rounded-full p-1">
                    <button
                        class=move || if !is_24h.get() {
                            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
                        } else {
                            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
                        }
                        on:click=move |_| if is_24h.get_untracked() { toggle(()) }
                    >
                        "12h"
                    </button>
                    <button
                        class=move || if is_24h.get() {
                            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
                        } else {
                            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
                        }
                        on:click=move |_| if !is_24h.get_untracked() { toggle(()) }
                    >
                        "24h"
                    </button>
                </div>
            </div>
        </div>
    }
}

// ── Display Density Section ────────────────────────────────────────

#[component]
fn DisplayDensitySection() -> impl IntoView {
    let stored = get_pref("file_display_density", "comfortable");
    let (density, set_density) = signal(stored);

    let on_select = move |value: &'static str| {
        set_density.set(value.to_string());
        set_pref("file_display_density", value);
    };

    let btn_class = move |value: &str| {
        if density.get() == value {
            "px-4 py-2 text-sm font-medium rounded-full bg-primary text-white transition-colors"
        } else {
            "px-4 py-2 text-sm font-medium rounded-full bg-surface-elevated text-text-secondary hover:text-text-primary transition-colors"
        }
    };

    view! {
        <div class="glass bg-elevation-3 border border-elevation-3-border shadow-elevation-3 rounded-2xl p-6">
            <div class="flex items-center gap-3 mb-4">
                <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center">
                    <svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <line x1="8" y1="6" x2="21" y2="6"/>
                        <line x1="8" y1="12" x2="21" y2="12"/>
                        <line x1="8" y1="18" x2="21" y2="18"/>
                        <line x1="3" y1="6" x2="3.01" y2="6"/>
                        <line x1="3" y1="12" x2="3.01" y2="12"/>
                        <line x1="3" y1="18" x2="3.01" y2="18"/>
                    </svg>
                </div>
                <h3 class="text-lg font-semibold">"Display Density"</h3>
            </div>

            <div class="flex items-center justify-between">
                <div>
                    <p class="text-sm font-medium">"File list spacing"</p>
                    <p class="text-xs text-text-secondary">"Adjust the spacing between items in file lists"</p>
                </div>
                <div class="flex gap-1 bg-bg rounded-full p-1">
                    <button
                        class=move || btn_class("comfortable")
                        on:click=move |_| on_select("comfortable")
                    >
                        "Comfortable"
                    </button>
                    <button
                        class=move || btn_class("compact")
                        on:click=move |_| on_select("compact")
                    >
                        "Compact"
                    </button>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod recovery_key_status_tests {
    use super::*;

    /// Present offers Replace, Missing offers Create, and a pending or failed check
    /// offers nothing (the Retry banner is shown instead). There is no "Show" action.
    #[test]
    fn action_follows_status_and_never_guesses() {
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::Present),
            Some(RecoveryKeyMode::Replace)
        );
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::Missing),
            Some(RecoveryKeyMode::Create)
        );
        assert_eq!(recovery_key_action(&RecoveryKeyStatus::Checking), None);
        assert_eq!(
            recovery_key_action(&RecoveryKeyStatus::CheckFailed("offline".into())),
            None
        );
    }

    /// The "recovery key verified on" date is stored per account id, so two
    /// accounts on one computer never see each other's date, and nothing is read
    /// or written when no one is signed in.
    #[test]
    fn recovery_key_verified_date_is_per_account() {
        let a = Uuid::from_u128(1);
        let b = Uuid::from_u128(2);
        assert_eq!(
            rk_verified_storage_key(Some(a)).as_deref(),
            Some("cloudless_rk_verified_at.00000000-0000-0000-0000-000000000001")
        );
        assert_ne!(
            rk_verified_storage_key(Some(a)),
            rk_verified_storage_key(Some(b))
        );
        assert_eq!(rk_verified_storage_key(None), None);
    }
}

#[cfg(test)]
mod cleanup_policy_tests {
    use super::*;

    /// Item 13: the days input must never silently fall back to 30. Blank, text,
    /// 0 and values above the maximum are errors shown to the user.
    #[test]
    fn parse_cleanup_days_rejects_bad_input() {
        assert_eq!(parse_cleanup_days(" 7 "), Ok(7));
        assert_eq!(parse_cleanup_days("1"), Ok(1));
        assert_eq!(parse_cleanup_days("3650"), Ok(3650));
        assert!(parse_cleanup_days("").is_err());
        assert!(parse_cleanup_days("abc").is_err());
        assert!(parse_cleanup_days("-3").is_err());
        assert!(parse_cleanup_days("2.5").is_err());
        assert_eq!(
            parse_cleanup_days("0"),
            Err("Delete-after days must be between 1 and 3650".to_string())
        );
        assert_eq!(
            parse_cleanup_days("3651"),
            Err("Delete-after days must be between 1 and 3650".to_string())
        );
        // Larger than u16 must still be "out of range", not wrap around.
        assert!(parse_cleanup_days("70000").is_err());
    }

    /// Only changes that delete local files sooner need confirming.
    #[test]
    fn confirmation_only_when_files_go_sooner() {
        use CleanupType::*;
        assert!(cleanup_needs_confirmation(
            &NoCleanup,
            &DaysAfterLastBackup(30)
        ));
        assert!(cleanup_needs_confirmation(
            &DaysAfterLastBackup(30),
            &DaysAfterLastBackup(7)
        ));
        assert!(!cleanup_needs_confirmation(
            &DaysAfterLastBackup(7),
            &DaysAfterLastBackup(30)
        ));
        assert!(!cleanup_needs_confirmation(
            &DaysAfterLastBackup(7),
            &DaysAfterLastBackup(7)
        ));
        assert!(!cleanup_needs_confirmation(
            &DaysAfterLastBackup(7),
            &NoCleanup
        ));
        assert!(!cleanup_needs_confirmation(&NoCleanup, &NoCleanup));
    }

    /// The confirmation names the folder and the delay, and says the backup is kept.
    #[test]
    fn confirm_body_names_folder_and_days() {
        assert_eq!(
            cleanup_confirm_body("~/Photos", 7),
            "Files in ~/Photos will be deleted from this computer 7 days after they're backed up. They stay in your backup."
        );
        assert!(cleanup_confirm_body("~/Photos", 1).contains("1 day after"));
    }

    /// A stored 0 from before the minimum existed asks the user to update it.
    #[test]
    fn stored_zero_label_asks_for_update() {
        assert_eq!(cleanup_policy_label(&CleanupType::NoCleanup), "No cleanup");
        assert_eq!(
            cleanup_policy_label(&CleanupType::DaysAfterLastBackup(30)),
            "Delete after 30 days"
        );
        assert!(
            cleanup_policy_label(&CleanupType::DaysAfterLastBackup(0))
                .contains("Minimum is 1 day; please update")
        );
    }
}

#[cfg(test)]
mod retention_and_gc_tests {
    use super::*;

    /// UX-SAFE-12: lowering the retention warns before saving; keeping or raising
    /// it, or not knowing the saved value yet, shows nothing.
    #[test]
    fn lowering_retention_warns() {
        let warning = retention_lowering_warning(Some(30), 7).expect("lowered");
        assert!(warning.contains("7 days"), "{warning}");
        assert!(warning.contains("30-day"), "{warning}");
        assert_eq!(retention_lowering_warning(Some(14), 14), None);
        assert_eq!(retention_lowering_warning(Some(14), 30), None);
        assert_eq!(retention_lowering_warning(None, 7), None);
    }

    /// UX-SAFE-12 / N8: the cleanup confirmation says it deletes for good and
    /// names the retention days when known.
    #[test]
    fn gc_confirm_names_days_and_permanence() {
        let msg = gc_confirm_message(Some(14));
        assert!(
            msg.contains("permanently deletes Bin items older than 14 days"),
            "{msg}"
        );
        assert!(msg.contains("can't be restored"), "{msg}");
        assert!(gc_confirm_message(None).contains("past the retention period"));
    }

    /// The offered retention choices stay inside the 7–30 days the server accepts.
    #[test]
    fn retention_options_match_server_bounds() {
        assert!(RETENTION_OPTIONS.iter().all(|(d, _)| (7..=30).contains(d)));
    }
}

#[cfg(test)]
mod settings_tabs_tests {
    use super::*;

    /// Each tab button gets a stable id built from its key; the tab panel's
    /// `aria-labelledby` uses the same function, so the two always match.
    #[test]
    fn tab_ids_are_derived_from_the_tab_key() {
        assert_eq!(
            settings_tab_id("infrastructure"),
            "settings-tab-infrastructure"
        );
        assert_eq!(settings_tab_id("system"), "settings-tab-system");
        assert_ne!(settings_tab_id("system"), SETTINGS_TABPANEL_ID);
    }
}

#[cfg(test)]
mod plan_gate_tests {
    //! The settings view gates "+ Add Config" and the auto-backup switch on the
    //! account's capabilities. These tests pin the rules: unknown capabilities
    //! never block, and the limit note text never names a plan or price.
    use super::*;

    /// Capabilities capped at `max` backup folders.
    fn caps(max: Option<u32>) -> Capabilities {
        Capabilities {
            max_backup_configs: max,
            ..Capabilities::unlimited()
        }
    }

    /// The schedule picker greys out options shorter than the account's
    /// minimum interval. With no minimum (self-hosted default, or capabilities
    /// not loaded yet) every option stays selectable.
    #[test]
    fn schedule_options_follow_min_interval() {
        // No minimum: even the shortest option is fine.
        assert!(schedule_option_allowed(None, 15));
        // Weekly minimum (604800 s): daily is too short, weekly is allowed.
        assert!(!schedule_option_allowed(Some(604_800), 1440));
        assert!(schedule_option_allowed(Some(604_800), 10_080));
        // A minimum of exactly one hour allows the 60-minute option.
        assert!(schedule_option_allowed(Some(3600), 60));
        assert!(!schedule_option_allowed(Some(3600), 30));
    }

    /// Unknown capabilities (loading or failed) are `None`, which `plan_gate`
    /// maps to `Unknown`: the button stays usable and the server decides.
    #[test]
    fn unknown_capabilities_never_block() {
        assert_eq!(config_limit_allowed(None, 5), None);
        assert_eq!(plan_gate(config_limit_allowed(None, 5)), PlanGate::Unknown);
    }

    /// Below the cap another folder is allowed; at the cap it is not.
    #[test]
    fn config_limit_follows_max_backup_configs() {
        assert_eq!(config_limit_allowed(Some(&caps(Some(1))), 0), Some(true));
        assert_eq!(config_limit_allowed(Some(&caps(Some(1))), 1), Some(false));
        assert_eq!(
            plan_gate(config_limit_allowed(Some(&caps(Some(1))), 1)),
            PlanGate::UpgradeRequired
        );
    }

    /// No cap (self-hosted default) never blocks, however many folders exist.
    #[test]
    fn unlimited_capabilities_always_allow() {
        assert_eq!(config_limit_allowed(Some(&caps(None)), 10_000), Some(true));
    }

    /// The default limit notes the UI shows are plan-free: they speak of "your
    /// plan" generically and quote no price. (The exact sentences are pinned in
    /// `api_types::capabilities` tests.)
    #[test]
    fn limit_note_defaults_name_no_plan() {
        for msg in [
            LimitKind::ScheduledBackups.default_message(None),
            LimitKind::MaxBackupConfigs.default_message(Some(1)),
            LimitKind::MaxBackupConfigs.default_message(None),
            LimitKind::ScheduleInterval.default_message(Some(604_800)),
        ] {
            let lower = msg.to_lowercase();
            for word in ["$", "€", "£", "price"] {
                assert!(!lower.contains(word), "{msg} mentions {word}");
            }
        }
    }
}

#[cfg(test)]
mod auto_backup_tests {
    use super::*;

    /// The staging bug: the switch showed off ("Scheduled backups aren't
    /// included") while "Next backup in 55 minutes" was still shown. With the
    /// plan blocking the switch the details are hidden, even if the saved
    /// setting still says on.
    #[test]
    fn schedule_details_hidden_when_the_plan_blocks_the_switch() {
        assert!(!shows_schedule_details(true, PlanGate::UpgradeRequired));
        assert!(!shows_schedule_details(false, PlanGate::UpgradeRequired));
    }

    /// An allowed or unknown plan (couldn't check: never treated as "not
    /// allowed", UX-PAY-02) shows the details whenever the schedule is on.
    #[test]
    fn schedule_details_follow_the_switch_when_not_blocked() {
        assert!(shows_schedule_details(true, PlanGate::Allowed));
        assert!(shows_schedule_details(true, PlanGate::Unknown));
        assert!(!shows_schedule_details(false, PlanGate::Allowed));
        assert!(!shows_schedule_details(false, PlanGate::Unknown));
    }
}

#[cfg(test)]
mod oauth_reauth_tests {
    use super::*;

    /// Each browser-OAuth storage reconnects through its own Tauri command
    /// (a Dropbox card must never start the Google flow); S3, SFTP and local
    /// folders have no Reconnect button.
    #[test]
    fn reauth_command_matches_provider() {
        assert_eq!(
            oauth_reauth_target(&RemoteStorageType::Dropbox),
            Some(("reauth_dropbox_storage", "Dropbox"))
        );
        assert_eq!(
            oauth_reauth_target(&RemoteStorageType::OneDrive),
            Some(("reauth_onedrive_storage", "OneDrive"))
        );
        assert_eq!(
            oauth_reauth_target(&RemoteStorageType::GoogleDrive),
            Some(("reauth_google_drive_storage", "Google Drive"))
        );
        assert_eq!(oauth_reauth_target(&RemoteStorageType::Aws), None);
        assert_eq!(oauth_reauth_target(&RemoteStorageType::Sftp), None);
        assert_eq!(
            oauth_reauth_target(&RemoteStorageType::LocalFilesystem),
            None
        );
    }
}
