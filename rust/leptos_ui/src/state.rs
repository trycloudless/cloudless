use api_types::backup::BackupResult;
use api_types::restore::RestoreResult;
use api_types::scheduler::SchedulerEvent;
use leptos::prelude::*;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppPhase {
    Auth,
    EmailVerification,
    Setup(SetupStep),
    PolicyAcceptance,
    /// Full-screen "create a recovery key" reminder after unlock, for accounts that
    /// have none (D2b). Passes straight through to the dashboard when a key exists.
    RecoveryKeyReminder,
    Main(MainView),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    EncryptionPassword,
    /// Show, acknowledge and confirm the recovery key. Comes straight after the
    /// encryption password and cannot be skipped or stepped back from.
    RecoveryKey,
    Device,
    RemoteStorage,
    BackupConfig,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MainView {
    Dashboard,
    Files,
    Backup,
    BackupReports,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Login,
    Signup,
    ForgotPassword,
    UnlockEncryption,
}

#[derive(Debug, Clone)]
pub struct BackupProgress {
    pub phase: String,
    pub current_file: String,
    pub total_files: usize,
    pub completed_files: usize,
    pub failed_files: usize,
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub deduplicated_bytes: u64,
    pub completed_bytes: u64,
    /// Sum of original file sizes for files that have fully completed (not in-progress).
    /// Used to compute accurate storage savings mid-backup without conflating
    /// "not yet uploaded" files with actual dedup/compression savings.
    pub completed_original_bytes: u64,
    pub current_file_size: u64,
    pub current_file_uploaded: u64,
    pub is_running: bool,
    /// Which backup config is currently running, so per-card UI can check
    /// `active_config_id == Some(config_id)` rather than the global `is_running`.
    pub active_config_id: Option<Uuid>,
    /// How the last backup ended (UX-SAFE-04). `None` while running, before the
    /// first backup, and after the user dismisses the result panel.
    pub outcome: Option<BackupOutcome>,
    /// Local files removed by cleanup after the last backup. Kept separately so
    /// the cleanup event never replaces the outcome.
    pub cleaned_up_files: usize,
}

/// How a finished backup ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackupOutcome {
    /// Every candidate file was backed up.
    Succeeded,
    /// The job finished, but `failed` of `total` files could not be backed up.
    CompletedWithErrors { failed: usize, total: usize },
    /// The job stopped; the message is the reason from the backup engine.
    Failed(String),
    /// The user cancelled the backup (D5). Files finished before stay backed up.
    Cancelled,
}

impl BackupOutcome {
    /// Outcome of a job that finished with `failed` of `total` files failing.
    pub fn from_completed(failed: usize, total: usize) -> Self {
        if failed == 0 {
            BackupOutcome::Succeeded
        } else {
            BackupOutcome::CompletedWithErrors { failed, total }
        }
    }
}

/// Apply one backup engine event to the shared progress state.
///
/// Lives here (not inline in the event listener) so the rules are unit-tested:
/// in particular, a cleanup event after completion must not hide the outcome.
pub fn apply_backup_event(bp: &mut BackupProgress, event: BackupResult) {
    match event {
        BackupResult::ConfigLoaded { .. } => {
            // First event of every run (manual or scheduled): start from clean
            // counters so the outcome counts only this run's failures.
            bp.phase = "Config loaded".to_string();
            bp.outcome = None;
            bp.cleaned_up_files = 0;
            bp.total_files = 0;
            bp.total_bytes = 0;
            bp.completed_files = 0;
            bp.failed_files = 0;
            bp.uploaded_bytes = 0;
            bp.deduplicated_bytes = 0;
            bp.completed_bytes = 0;
            bp.completed_original_bytes = 0;
        }
        BackupResult::IndexUpdated { files_updated, .. } => {
            bp.phase = format!("Synced {} files", files_updated);
        }
        BackupResult::CandidatesFound {
            total_files,
            total_bytes,
        } => {
            bp.phase = "Uploading".to_string();
            bp.total_files = total_files;
            bp.total_bytes = total_bytes;
        }
        BackupResult::FileStarted {
            file_path,
            file_size,
            ..
        } => {
            bp.phase = "Uploading".to_string();
            bp.current_file = file_path;
            bp.current_file_size = file_size;
            bp.current_file_uploaded = 0;
        }
        BackupResult::ChunkUploaded {
            file_path,
            bytes_uploaded,
            ..
        } => {
            bp.current_file = file_path;
            bp.current_file_uploaded = bytes_uploaded;
            bp.uploaded_bytes = bp.completed_bytes + bytes_uploaded;
        }
        BackupResult::FileCompleted {
            uploaded_bytes,
            deduplicated_bytes,
            ..
        } => {
            bp.completed_files += 1;
            bp.completed_bytes += uploaded_bytes;
            bp.uploaded_bytes = bp.completed_bytes;
            bp.deduplicated_bytes += deduplicated_bytes;
            bp.completed_original_bytes += bp.current_file_size;
            bp.current_file_uploaded = bp.current_file_size;
        }
        BackupResult::FileFailed { .. } => {
            bp.phase = "Uploading".to_string();
            bp.failed_files += 1;
        }
        BackupResult::Completed { .. } => {
            bp.phase = "Completed".to_string();
            // Keep total_files/total_bytes from CandidatesFound (the full candidate set).
            // Completed sends only the succeeded counts; don't overwrite the totals.
            bp.completed_files = bp.total_files.saturating_sub(bp.failed_files);
            bp.outcome = Some(BackupOutcome::from_completed(
                bp.failed_files,
                bp.total_files,
            ));
            bp.is_running = false;
            bp.active_config_id = None;
        }
        BackupResult::CleanupCompleted { files_deleted, .. } => {
            // Recorded on its own field: the phase and outcome stay as they were.
            bp.cleaned_up_files = files_deleted;
        }
        BackupResult::Failed { reason, .. } => {
            bp.phase = format!("Failed: {}", reason);
            bp.outcome = Some(BackupOutcome::Failed(reason));
            bp.is_running = false;
            bp.active_config_id = None;
        }
        BackupResult::Cancelled { .. } => {
            bp.phase = "Cancelled".to_string();
            bp.outcome = Some(BackupOutcome::Cancelled);
            bp.is_running = false;
            bp.active_config_id = None;
        }
    }
}

impl Default for BackupProgress {
    fn default() -> Self {
        Self {
            phase: "Idle".to_string(),
            current_file: String::new(),
            total_files: 0,
            completed_files: 0,
            failed_files: 0,
            total_bytes: 0,
            uploaded_bytes: 0,
            deduplicated_bytes: 0,
            completed_bytes: 0,
            completed_original_bytes: 0,
            current_file_size: 0,
            current_file_uploaded: 0,
            is_running: false,
            active_config_id: None,
            outcome: None,
            cleaned_up_files: 0,
        }
    }
}

/// Result of loading data for a view (UX-SAFE-05).
///
/// Views keep this instead of a bare list plus a `loading` flag, so a failed load
/// can never be shown as an empty list ("No files yet").
#[derive(Debug, Clone, PartialEq)]
pub enum LoadState<T> {
    /// The request is in flight and nothing has loaded yet.
    Loading,
    /// The data loaded.
    Ready(T),
    /// The request failed; the message is user-facing.
    Failed(String),
}

impl<T> LoadState<T> {
    /// Build from a load result, keeping the error message for display.
    pub fn from_result<E: std::fmt::Display>(result: Result<T, E>) -> Self {
        match result {
            Ok(value) => Self::Ready(value),
            Err(e) => Self::Failed(e.to_string()),
        }
    }

    /// The loaded value, if any.
    pub fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }

    /// The error message, if the load failed.
    pub fn error(&self) -> Option<&str> {
        match self {
            Self::Failed(message) => Some(message),
            _ => None,
        }
    }

    /// True while nothing has loaded yet.
    pub fn is_loading(&self) -> bool {
        matches!(self, Self::Loading)
    }
}

impl<T> LoadState<Vec<T>> {
    /// True only when the list loaded and is empty. Use this, not `len() == 0`, to
    /// decide whether to show an empty-state message.
    pub fn is_empty_ready(&self) -> bool {
        matches!(self, Self::Ready(list) if list.is_empty())
    }
}

#[derive(Debug, Clone, Default)]
pub struct SessionInfo {
    pub user_id: Option<Uuid>,
    pub user_name: String,
    pub user_email: String,
    pub physical_device_id: String,
    pub device_display_name: Option<String>,
    pub device_platform: String,
    pub local_device_id: Option<Uuid>,
    pub storage_id: Option<Uuid>,
    /// Name of the storage connected during setup, for the wizard's
    /// "Connected: ..." view when the user comes back to the Storage step.
    pub storage_display_name: Option<String>,
    pub config_id: Option<Uuid>,
    pub source_directory: Option<String>,
    pub storage_type: Option<String>,
    pub device_registered: bool,
    pub storage_configured: bool,
    /// True when the user is returning (via UnlockForm) rather than going through
    /// the setup wizard for the first time. Used by DeviceRegistration to navigate
    /// to Dashboard instead of continuing the setup wizard.
    pub returning_user: bool,
    /// True when the user has just completed email verification (new account).
    /// PolicyAcceptance uses this to route to Setup(EncryptionPassword) instead
    /// of Dashboard once all pending policies are resolved.
    pub is_first_time_setup: bool,
    /// One-shot banner shown after encryption setup routes to the next setup step.
    pub encryption_ready_banner: bool,
    /// This computer was replaced by another one (DEV-1): restoring works, backing
    /// up doesn't. Mirrors the Tauri `restore_only` flag and drives the restore-only
    /// banner and the disabled backup buttons.
    pub restore_only: bool,
    /// What the desktop Device screen shows after unlock (DEV-1): "new computer or
    /// replace", "must replace" or "this computer was replaced". `None` = the
    /// first-run registration form of the setup wizard.
    pub device_step: Option<api_types::local_device::DeviceStep>,
    /// One-shot notice shown on the unlock screen, e.g. when encryption setup found
    /// the account was already set up. The unlock form shows it once and clears it.
    pub unlock_notice: Option<String>,
    /// Temporary: plaintext password held in memory during the email verification
    /// step so we can auto-login immediately after the code is confirmed.
    /// Cleared as soon as login succeeds or the user leaves the verification screen.
    pub pending_password: String,
}

#[derive(Debug, Clone)]
pub struct RestoreProgress {
    pub phase: String,
    pub current_file: String,
    pub total_files: usize,
    pub completed_files: usize,
    /// Files left alone because they already existed (`Skip existing`). Not
    /// counted in `completed_files` (UX-FILES-01).
    pub skipped_files: usize,
    pub total_bytes: u64,
    pub restored_bytes: u64,
    pub current_file_size: u64,
    pub current_file_restored: u64,
    pub is_running: bool,
    /// How the last restore ended. `None` while running, before the first
    /// restore, and after the user dismisses it. Replaces matching on
    /// `phase.starts_with("Failed")`.
    pub outcome: Option<RestoreOutcome>,
}

impl RestoreProgress {
    /// Files the restore has dealt with so far: restored plus skipped. Drives
    /// the progress bar, since a skipped file is still one fewer to go.
    pub fn processed_files(&self) -> usize {
        self.completed_files + self.skipped_files
    }

    /// Overall progress in percent (0 until the total is known).
    pub fn overall_percent(&self) -> f64 {
        if self.total_files == 0 {
            0.0
        } else {
            (self.processed_files() as f64 / self.total_files as f64 * 100.0).min(100.0)
        }
    }

    /// "3 / 5 files", plus how many were skipped when any were, so skipped
    /// files are never presented as restored (UX-FILES-01).
    pub fn file_count_text(&self) -> String {
        let base = format!("{} / {} files", self.processed_files(), self.total_files);
        if self.skipped_files == 0 {
            base
        } else {
            format!("{base} ({} skipped, already there)", self.skipped_files)
        }
    }
    /// [`Self::file_count_text`], or `None` while the total is still 0 (the
    /// engine hasn't reported it yet), so the UI never shows "0 / 0 files"
    /// (UX-COPY-06).
    pub fn known_file_count_text(&self) -> Option<String> {
        (self.total_files > 0).then(|| self.file_count_text())
    }
}

/// How a finished restore ended (UX-SAFE-04, D5, D6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// Every selected file was restored (or skipped because it already existed).
    Succeeded,
    /// Stopped by an error retrying cannot fix (integrity). Job is `failed`.
    Failed(String),
    /// Stopped by a network, storage or sign-in error. Job is `interrupted`,
    /// so Resume retries the failed file and the pending ones.
    Interrupted(String),
    /// The user cancelled. Job is `interrupted`, so Resume is offered.
    Cancelled,
}

impl RestoreOutcome {
    /// Whether the job can be resumed from the interrupted-restore banner.
    pub fn is_resumable(&self) -> bool {
        matches!(
            self,
            RestoreOutcome::Interrupted(_) | RestoreOutcome::Cancelled
        )
    }

    /// Whether this outcome needs the user's attention (sidebar badge, red/amber).
    pub fn needs_attention(&self) -> bool {
        !matches!(self, RestoreOutcome::Succeeded)
    }

    /// Reason text for failures, `None` for success and cancel.
    pub fn reason(&self) -> Option<&str> {
        match self {
            RestoreOutcome::Failed(r) | RestoreOutcome::Interrupted(r) => Some(r),
            RestoreOutcome::Succeeded | RestoreOutcome::Cancelled => None,
        }
    }
}

/// Apply one restore engine event to the shared progress state. Pure, so the
/// outcome rules are unit-tested.
pub fn apply_restore_event(rp: &mut RestoreProgress, event: RestoreResult) {
    match event {
        RestoreResult::ConfigLoaded { .. } => {
            rp.phase = "Config loaded".to_string();
            rp.outcome = None;
        }
        RestoreResult::VerifyingChunks {
            total_files,
            total_chunks,
        } => {
            rp.phase = format!("Verifying {} chunks", total_chunks);
            rp.total_files = total_files;
        }
        RestoreResult::ChunkVerified { .. } => {}
        RestoreResult::IntegrityCheckComplete { .. } => {
            rp.phase = "Downloading".to_string();
        }
        RestoreResult::FileStarted {
            file_path,
            file_size,
            ..
        } => {
            rp.current_file = file_path;
            rp.current_file_size = file_size;
            rp.current_file_restored = 0;
        }
        RestoreResult::ChunkDownloaded {
            file_path,
            bytes_restored,
            ..
        } => {
            rp.current_file = file_path;
            rp.current_file_restored = bytes_restored;
        }
        RestoreResult::FileCompleted { restored_bytes, .. } => {
            rp.completed_files += 1;
            rp.restored_bytes += restored_bytes;
            rp.current_file_restored = rp.current_file_size;
        }
        RestoreResult::FileSkipped { .. } => {
            rp.skipped_files += 1;
        }
        RestoreResult::Completed {
            total_files,
            total_bytes,
            skipped_files,
        } => {
            rp.phase = "Completed".to_string();
            // The selection is everything restored plus everything skipped.
            rp.total_files = total_files + skipped_files;
            rp.total_bytes = total_bytes;
            rp.completed_files = total_files;
            rp.skipped_files = skipped_files;
            rp.is_running = false;
            rp.outcome = Some(RestoreOutcome::Succeeded);
        }
        RestoreResult::Failed { reason, .. } => {
            rp.phase = format!("Failed: {}", reason);
            rp.is_running = false;
            rp.outcome = Some(RestoreOutcome::Failed(reason));
        }
        RestoreResult::Interrupted { reason, .. } => {
            rp.phase = format!("Interrupted: {}", reason);
            rp.is_running = false;
            rp.outcome = Some(RestoreOutcome::Interrupted(reason));
        }
        RestoreResult::Cancelled { .. } => {
            rp.phase = "Cancelled".to_string();
            rp.is_running = false;
            rp.outcome = Some(RestoreOutcome::Cancelled);
        }
    }
}

impl Default for RestoreProgress {
    fn default() -> Self {
        Self {
            phase: "Idle".to_string(),
            current_file: String::new(),
            total_files: 0,
            completed_files: 0,
            skipped_files: 0,
            total_bytes: 0,
            restored_bytes: 0,
            current_file_size: 0,
            current_file_restored: 0,
            is_running: false,
            outcome: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SchedulerState {
    pub enabled: bool,
    pub interval_minutes: u64,
    pub next_backup_at: Option<String>,
}

impl Default for SchedulerState {
    fn default() -> Self {
        Self {
            enabled: false,
            interval_minutes: 60,
            next_backup_at: None,
        }
    }
}

pub type PhaseSignal = (ReadSignal<AppPhase>, WriteSignal<AppPhase>);
pub type AuthModeSignal = (ReadSignal<AuthMode>, WriteSignal<AuthMode>);
pub type BackupProgressSignal = (ReadSignal<BackupProgress>, WriteSignal<BackupProgress>);
pub type RestoreProgressSignal = (ReadSignal<RestoreProgress>, WriteSignal<RestoreProgress>);
pub type SessionSignal = (ReadSignal<SessionInfo>, WriteSignal<SessionInfo>);
/// Apply one auto-backup scheduler event to the shared scheduler state.
///
/// A scheduler that is turned off (by the user, or because the account's
/// capabilities no longer include scheduled backups) has no next backup, so
/// `StateChanged { enabled: false }` also clears `next_backup_at`; otherwise the
/// "Next backup in ..." line would stay on screen for a schedule that is gone.
pub fn apply_scheduler_event(ss: &mut SchedulerState, event: SchedulerEvent) {
    match event {
        SchedulerEvent::NextBackupAt { timestamp } => {
            ss.next_backup_at = Some(timestamp);
        }
        SchedulerEvent::StateChanged {
            enabled,
            interval_secs,
        } => {
            ss.enabled = enabled;
            ss.interval_minutes = interval_secs / 60;
            if !enabled {
                ss.next_backup_at = None;
            }
        }
        _ => {}
    }
}

pub type SchedulerSignal = (ReadSignal<SchedulerState>, WriteSignal<SchedulerState>);
/// Active tab within the Settings view. Values: "system", "infrastructure", "security", "data", "preferences".
pub type SettingsTabSignal = (ReadSignal<&'static str>, WriteSignal<&'static str>);
/// A config_id to auto-select in FilesView when the user clicks a config in the system tray.
/// Set by the navigate-to-config event listener; consumed and cleared by FilesView on mount.
pub type TrayNavSignal = RwSignal<Option<Uuid>>;
/// True after the user has successfully unlocked encryption; false on lock or logout.
/// All data-fetching Effects gate on this to avoid firing before the DEK is available.
pub type IsUnlockedSignal = RwSignal<bool>;

/// Set to `true` to ask Settings > Backups to open the add-folder wizard; the
/// Backups section opens it and clears the flag (UX-NAV-01). A newtype so it
/// can't collide with another `RwSignal<bool>` context.
#[derive(Clone, Copy)]
pub struct OpenConfigWizardSignal(pub RwSignal<bool>);

/// The tab id of Settings > Backups, where folders are added.
pub const SETTINGS_BACKUPS_TAB: &str = "system";

/// Sends the user to Settings > Backups with the add-folder wizard open
/// (UX-NAV-01). Used by every "Add folder to protect" button so they all land
/// in the same place, whatever Settings tab was used last.
#[derive(Clone, Copy)]
pub struct AddFolderNav {
    pub(crate) set_phase: WriteSignal<AppPhase>,
    pub(crate) set_tab: WriteSignal<&'static str>,
    pub(crate) open_wizard: OpenConfigWizardSignal,
}

impl AddFolderNav {
    /// Reads the three signals from context. Logs and returns `None` if one is
    /// missing (a wiring bug); callers then fall back to plain navigation.
    pub fn from_context() -> Option<Self> {
        let nav = use_context::<PhaseSignal>()
            .zip(use_context::<SettingsTabSignal>())
            .zip(use_context::<OpenConfigWizardSignal>());
        if nav.is_none() {
            leptos::logging::error!("AddFolderNav: phase, settings tab or wizard context missing");
        }
        nav.map(|(((_, set_phase), (_, set_tab)), open_wizard)| Self {
            set_phase,
            set_tab,
            open_wizard,
        })
    }

    /// Selects the Backups tab, asks for the wizard, then shows Settings. The
    /// tab and flag are set first so Settings renders the right tab at once.
    pub fn go(&self) {
        self.set_tab.set(SETTINGS_BACKUPS_TAB);
        self.open_wizard.0.set(true);
        self.set_phase.set(AppPhase::Main(MainView::Settings));
    }
}

/// Runs `nav.go()`, or just opens Settings if the context was missing.
pub fn go_to_add_folder(nav: Option<AddFolderNav>, set_phase: WriteSignal<AppPhase>) {
    match nav {
        Some(nav) => nav.go(),
        None => set_phase.set(AppPhase::Main(MainView::Settings)),
    }
}

/// Toasts on screen (UX-FAIL-01). Push through [`show_toast`], not directly.
pub type ToastSignal = RwSignal<Vec<shared_ui::display::ToastItem>>;

thread_local! {
    /// The app's toast signal, so [`show_toast`] works in async code that has
    /// lost its reactive owner. WASM is single-threaded, so one slot is enough.
    static GLOBAL_TOASTS: std::cell::Cell<Option<ToastSignal>> = const { std::cell::Cell::new(None) };
}

/// Register the app-wide toast signal. Called once by `App` next to `provide_context`.
pub fn register_toasts(toasts: ToastSignal) {
    GLOBAL_TOASTS.with(|t| t.set(Some(toasts)));
}

/// How long a non-error toast stays before it is removed automatically. Error
/// toasts stay until dismissed, so a failure is never missed.
pub const TOAST_TIMEOUT_MS: u32 = 6000;

/// Add a toast to `toasts`, giving it the next free id, and return that id.
/// Pure (no timers), so it can be unit tested; [`show_toast`] adds the timer.
pub fn push_toast(
    toasts: &mut Vec<shared_ui::display::ToastItem>,
    tone: shared_ui::display::ToastTone,
    message: impl Into<String>,
    action: Option<shared_ui::display::ToastAction>,
) -> u64 {
    let id = toasts.iter().map(|t| t.id).max().map_or(1, |max| max + 1);
    toasts.push(shared_ui::display::ToastItem {
        id,
        tone,
        message: message.into(),
        action,
    });
    id
}

/// Show a toast from anywhere under `App`. Logs an error (and shows nothing) if
/// the context is missing, so a wiring mistake is visible in the console.
pub fn show_toast(tone: shared_ui::display::ToastTone, message: impl Into<String>) {
    show_toast_with_action(tone, message, None);
}

/// [`show_toast`] with an optional button, e.g. "Undo" after a move to the Bin
/// (UX-SAFE-11). The toast still expires after [`TOAST_TIMEOUT_MS`] unless it is
/// an error.
pub fn show_toast_with_action(
    tone: shared_ui::display::ToastTone,
    message: impl Into<String>,
    action: Option<shared_ui::display::ToastAction>,
) {
    let message = message.into();
    // After an `.await` inside `spawn_local` the reactive owner may be gone, so
    // `use_context` can miss. Fall back to the signal `App` registered.
    let Some(toasts) = use_context::<ToastSignal>().or_else(|| GLOBAL_TOASTS.with(|t| t.get()))
    else {
        leptos::logging::error!("show_toast without ToastSignal context: {message}");
        return;
    };
    let mut id = 0;
    toasts.update(|list| id = push_toast(list, tone, message, action));
    if tone != shared_ui::display::ToastTone::Error {
        leptos::prelude::set_timeout(
            move || {
                let _ = toasts.try_update(|list| list.retain(|t| t.id != id));
            },
            std::time::Duration::from_millis(u64::from(TOAST_TIMEOUT_MS)),
        );
    }
}

/// Shorthand for an error toast (UX-FAIL-01): use it in every `Err` branch of an
/// action that has no inline place for the message.
pub fn show_error_toast(message: impl Into<String>) {
    show_toast(shared_ui::display::ToastTone::Error, message);
}

/// The session after sign out (D8): everything about the user is cleared, but
/// the facts about this machine (`physical_device_id`, `device_platform`) are
/// kept, because they are read once at start-up and the next login needs them.
pub fn signed_out_session(current: &SessionInfo) -> SessionInfo {
    SessionInfo {
        physical_device_id: current.physical_device_id.clone(),
        device_platform: current.device_platform.clone(),
        ..SessionInfo::default()
    }
}

impl SessionInfo {
    /// Makes `id` this session's device after the desktop device step (DEV-1) and
    /// closes the step. `restore_only` is true when this computer was replaced
    /// (browse and restore only); every path that picks the device sets it, so a
    /// stale value from an earlier unlock never survives.
    pub fn use_device(
        &mut self,
        id: Uuid,
        physical_device_id: String,
        display_name: Option<String>,
        restore_only: bool,
    ) {
        self.local_device_id = Some(id);
        self.physical_device_id = physical_device_id;
        self.device_display_name = display_name;
        self.device_registered = true;
        self.restore_only = restore_only;
        self.device_step = None;
    }
}

/// The signals Lock and Sign out change, captured once while a component is
/// being created. Event handlers run outside the reactive owner, where
/// `use_context` can't be relied on, so callers take this up front
/// (`let session_controls = SessionControls::from_context();`) and call
/// [`SessionControls::lock`] / [`SessionControls::sign_out`] from the handler.
#[derive(Clone, Copy)]
pub struct SessionControls {
    phase: Option<PhaseSignal>,
    auth_mode: Option<AuthModeSignal>,
    session: Option<SessionSignal>,
    is_unlocked: Option<IsUnlockedSignal>,
}

impl SessionControls {
    /// Reads the app contexts. Missing ones are logged and then skipped when used.
    pub fn from_context() -> Self {
        let controls = Self {
            phase: use_context::<PhaseSignal>(),
            auth_mode: use_context::<AuthModeSignal>(),
            session: use_context::<SessionSignal>(),
            is_unlocked: use_context::<IsUnlockedSignal>(),
        };
        if controls.phase.is_none() || controls.auth_mode.is_none() || controls.session.is_none() {
            leptos::logging::error!("SessionControls: app contexts missing");
        }
        controls
    }

    /// Lock the app (D8): the backend stops the scheduler and forgets the keys
    /// (`lock_app`), then the UI goes to the unlock screen. If the backend call
    /// fails the UI stays where it is and shows the error, so it never claims to
    /// be locked while keys are still cached.
    pub fn lock(self) {
        leptos::task::spawn_local(async move {
            match crate::components::common::tauri_invoke_no_args::<()>("lock_app").await {
                Ok(()) => {
                    if let Some(is_unlocked) = self.is_unlocked {
                        is_unlocked.set(false);
                    }
                    if let Some((_, set_auth_mode)) = self.auth_mode {
                        set_auth_mode.set(AuthMode::UnlockEncryption);
                    }
                    if let Some((_, set_phase)) = self.phase {
                        set_phase.set(AppPhase::Auth);
                    }
                }
                Err(e) => show_error_toast(format!("Couldn't lock the app: {}", e.user_message())),
            }
        });
    }

    /// Sign out (D8): the backend stops the scheduler, forgets the keys and the
    /// login tokens (`sign_out`), then the UI resets the session (keeping the
    /// device fields, see [`signed_out_session`]) and shows Login. On failure the
    /// UI stays signed in and shows the error.
    pub fn sign_out(self) {
        leptos::task::spawn_local(async move {
            match crate::components::common::tauri_invoke_no_args::<()>("sign_out").await {
                Ok(()) => {
                    if let Some((get_session, set_session)) = self.session {
                        let next = signed_out_session(&get_session.get_untracked());
                        set_session.set(next);
                    }
                    if let Some(is_unlocked) = self.is_unlocked {
                        is_unlocked.set(false);
                    }
                    if let Some((_, set_auth_mode)) = self.auth_mode {
                        set_auth_mode.set(AuthMode::Login);
                    }
                    if let Some((_, set_phase)) = self.phase {
                        set_phase.set(AppPhase::Auth);
                    }
                }
                Err(e) => show_error_toast(format!("Couldn't sign out: {}", e.user_message())),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The scheduler stopped because scheduled backups are no longer allowed: the
    /// state says off and the next backup time is gone, so Settings can't show
    /// "Next backup in ..." for it.
    #[test]
    fn scheduler_turned_off_clears_next_backup_time() {
        let mut ss = SchedulerState {
            enabled: true,
            interval_minutes: 60,
            next_backup_at: Some("2026-12-11T10:00:00Z".into()),
        };
        apply_scheduler_event(
            &mut ss,
            SchedulerEvent::StateChanged {
                enabled: false,
                interval_secs: 3600,
            },
        );
        assert!(!ss.enabled);
        assert_eq!(ss.next_backup_at, None);
    }

    /// A longer minimum interval keeps the schedule on with the new interval and
    /// keeps the next backup time (a fresh one follows from the scheduler).
    #[test]
    fn scheduler_interval_change_keeps_it_on() {
        let mut ss = SchedulerState::default();
        apply_scheduler_event(
            &mut ss,
            SchedulerEvent::NextBackupAt {
                timestamp: "2026-12-11T10:00:00Z".into(),
            },
        );
        apply_scheduler_event(
            &mut ss,
            SchedulerEvent::StateChanged {
                enabled: true,
                interval_secs: 4 * 3600,
            },
        );
        assert!(ss.enabled);
        assert_eq!(ss.interval_minutes, 240);
        assert_eq!(ss.next_backup_at.as_deref(), Some("2026-12-11T10:00:00Z"));
    }

    /// DEV-1: picking a device closes the device step and sets restore-only
    /// exactly as asked, so a replaced computer's flag can't leak into the next
    /// unlock (or the other way round).
    #[test]
    fn use_device_sets_device_and_restore_only_and_closes_step() {
        let mut session = SessionInfo {
            restore_only: true,
            device_step: Some(api_types::local_device::DeviceStep::RegisterNew),
            ..SessionInfo::default()
        };
        let id = Uuid::now_v7();
        session.use_device(id, "machine-1".into(), Some("Studio".into()), false);
        assert_eq!(session.local_device_id, Some(id));
        assert_eq!(session.physical_device_id, "machine-1");
        assert_eq!(session.device_display_name.as_deref(), Some("Studio"));
        assert!(session.device_registered);
        assert!(!session.restore_only);
        assert!(session.device_step.is_none());

        session.use_device(id, "machine-1".into(), None, true);
        assert!(session.restore_only);
    }

    /// D8: sign out clears the user but keeps the machine's identity, which the
    /// next login needs and which is only read at start-up.
    #[test]
    fn signed_out_session_keeps_device_fields() {
        let current = SessionInfo {
            user_id: Some(Uuid::now_v7()),
            user_email: "a@b.c".into(),
            physical_device_id: "machine-1".into(),
            device_platform: "macos".into(),
            storage_configured: true,
            ..SessionInfo::default()
        };
        let next = signed_out_session(&current);
        assert_eq!(next.physical_device_id, "machine-1");
        assert_eq!(next.device_platform, "macos");
        assert_eq!(next.user_id, None);
        assert!(next.user_email.is_empty());
        assert!(!next.storage_configured);
        assert!(!next.restore_only);
        assert!(next.device_step.is_none());
    }

    /// D5/D6: a cancel and a resumable failure both offer Resume; an integrity
    /// failure does not; a new run clears the previous outcome.
    #[test]
    fn restore_outcomes_follow_engine_events() {
        let mut rp = RestoreProgress::default();
        apply_restore_event(
            &mut rp,
            RestoreResult::Interrupted {
                reason: "Network error".into(),
                file_path: None,
            },
        );
        assert_eq!(
            rp.outcome,
            Some(RestoreOutcome::Interrupted("Network error".into()))
        );
        assert!(
            rp.outcome
                .as_ref()
                .is_some_and(RestoreOutcome::is_resumable)
        );
        assert!(!rp.is_running);

        apply_restore_event(
            &mut rp,
            RestoreResult::ConfigLoaded {
                storage_id: uuid::Uuid::now_v7(),
            },
        );
        assert_eq!(rp.outcome, None, "a new run clears the old outcome");

        apply_restore_event(&mut rp, RestoreResult::Cancelled { files_completed: 1 });
        assert_eq!(rp.outcome, Some(RestoreOutcome::Cancelled));
        assert!(RestoreOutcome::Cancelled.is_resumable());

        apply_restore_event(
            &mut rp,
            RestoreResult::Failed {
                reason: "Hash mismatch".into(),
                file_path: None,
            },
        );
        let failed = rp.outcome.clone().expect("outcome set");
        assert!(!failed.is_resumable(), "integrity failures are not retried");
        assert!(failed.needs_attention());
        assert_eq!(failed.reason(), Some("Hash mismatch"));
        assert!(!RestoreOutcome::Succeeded.needs_attention());
    }

    /// UX-FILES-01: skipped files advance the progress bar but are counted as
    /// skipped, not restored; the final event keeps the two numbers apart.
    #[test]
    fn skipped_files_are_not_counted_as_restored() {
        let mut rp = RestoreProgress {
            is_running: true,
            total_files: 4,
            ..RestoreProgress::default()
        };
        apply_restore_event(
            &mut rp,
            RestoreResult::FileSkipped {
                file_path: "/a".into(),
            },
        );
        apply_restore_event(
            &mut rp,
            RestoreResult::FileCompleted {
                file_path: "/b".into(),
                total_chunks: 1,
                restored_bytes: 10,
            },
        );
        assert_eq!(rp.completed_files, 1);
        assert_eq!(rp.skipped_files, 1);
        assert_eq!(rp.overall_percent(), 50.0);
        assert_eq!(
            rp.file_count_text(),
            "2 / 4 files (1 skipped, already there)"
        );

        apply_restore_event(
            &mut rp,
            RestoreResult::Completed {
                total_files: 2,
                total_bytes: 20,
                skipped_files: 2,
            },
        );
        assert_eq!(rp.completed_files, 2);
        assert_eq!(rp.skipped_files, 2);
        assert_eq!(rp.total_files, 4, "the selection is restored + skipped");
        assert_eq!(rp.outcome, Some(RestoreOutcome::Succeeded));
    }

    /// UX-COPY-06: a restore that has just started (total not known yet) shows
    /// no "0 / 0 files"; once the total is known, the count appears.
    #[test]
    fn file_count_hidden_until_the_total_is_known() {
        let mut rp = RestoreProgress {
            is_running: true,
            phase: "Starting...".to_string(),
            ..RestoreProgress::default()
        };
        assert_eq!(rp.known_file_count_text(), None);
        rp.total_files = 3;
        assert_eq!(rp.known_file_count_text().as_deref(), Some("0 / 3 files"));
    }

    /// D5: a cancelled backup ends with the Cancelled outcome and stops running.
    #[test]
    fn cancelled_backup_has_cancelled_outcome() {
        let mut bp = BackupProgress {
            is_running: true,
            ..BackupProgress::default()
        };
        apply_backup_event(&mut bp, BackupResult::Cancelled { files_completed: 2 });
        assert_eq!(bp.outcome, Some(BackupOutcome::Cancelled));
        assert!(!bp.is_running);
    }

    /// UX-FAIL-01: toasts get increasing ids, even after one was dismissed, so the
    /// Dismiss button and the expiry timer always remove the right toast.
    #[test]
    fn push_toast_assigns_unique_ids() {
        use shared_ui::display::ToastTone;
        let mut toasts = Vec::new();
        let a = push_toast(&mut toasts, ToastTone::Error, "a", None);
        let b = push_toast(&mut toasts, ToastTone::Info, "b", None);
        assert_eq!((a, b), (1, 2));
        toasts.retain(|t| t.id != a);
        let c = push_toast(&mut toasts, ToastTone::Success, "c", None);
        assert_eq!(c, 3);
        assert_eq!(toasts.len(), 2);
        assert_eq!(toasts[1].message, "c");
        assert!(toasts.iter().all(|t| t.action.is_none()));
    }

    /// A failed load is never "empty": the empty-state message must not appear.
    #[test]
    fn failed_load_is_not_empty() {
        let state: LoadState<Vec<u8>> = LoadState::from_result(Err("offline"));
        assert!(!state.is_empty_ready());
        assert_eq!(state.error(), Some("offline"));
        assert!(state.ready().is_none());
    }

    /// Only a successful, empty result counts as empty.
    #[test]
    fn ready_empty_list_is_empty() {
        let state: LoadState<Vec<u8>> = LoadState::from_result::<String>(Ok(vec![]));
        assert!(state.is_empty_ready());
        assert!(state.error().is_none());
    }

    /// Loading is neither empty nor failed.
    #[test]
    fn loading_is_neither_empty_nor_failed() {
        let state: LoadState<Vec<u8>> = LoadState::Loading;
        assert!(state.is_loading());
        assert!(!state.is_empty_ready());
        assert!(state.error().is_none());
    }
}

#[cfg(test)]
mod add_folder_nav_tests {
    use super::*;

    /// UX-NAV-01: "Add folder to protect" lands on Settings > Backups with the
    /// wizard requested, even if the user last used the Security tab.
    #[test]
    fn add_folder_nav_selects_backups_tab_and_requests_the_wizard() {
        let owner = Owner::new();
        owner.with(|| {
            let (phase, set_phase) = signal(AppPhase::Auth);
            let (tab, set_tab) = signal("security");
            let open = OpenConfigWizardSignal(RwSignal::new(false));
            let nav = AddFolderNav {
                set_phase,
                set_tab,
                open_wizard: open,
            };
            nav.go();
            assert_eq!(tab.get_untracked(), SETTINGS_BACKUPS_TAB);
            assert!(open.0.get_untracked());
            assert!(matches!(
                phase.get_untracked(),
                AppPhase::Main(MainView::Settings)
            ));
        });
    }

    /// Without the context the button still opens Settings (no dead click).
    #[test]
    fn go_to_add_folder_without_context_still_opens_settings() {
        let owner = Owner::new();
        owner.with(|| {
            let (phase, set_phase) = signal(AppPhase::Auth);
            go_to_add_folder(None, set_phase);
            assert!(matches!(
                phase.get_untracked(),
                AppPhase::Main(MainView::Settings)
            ));
        });
    }
}
