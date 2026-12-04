use api_types::backup::BackupResult;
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

#[derive(Debug, Clone)]
pub struct SessionInfo {
    pub user_id: Option<Uuid>,
    pub user_name: String,
    pub user_email: String,
    pub physical_device_id: String,
    pub device_display_name: Option<String>,
    pub device_platform: String,
    pub local_device_id: Option<Uuid>,
    pub storage_id: Option<Uuid>,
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
    /// One-shot notice shown on the unlock screen, e.g. when encryption setup found
    /// the account was already set up. The unlock form shows it once and clears it.
    pub unlock_notice: Option<String>,
    /// Temporary: plaintext password held in memory during the email verification
    /// step so we can auto-login immediately after the code is confirmed.
    /// Cleared as soon as login succeeds or the user leaves the verification screen.
    pub pending_password: String,
}

impl Default for SessionInfo {
    fn default() -> Self {
        Self {
            user_id: None,
            user_name: String::new(),
            user_email: String::new(),
            physical_device_id: String::new(),
            device_display_name: None,
            device_platform: String::new(),
            local_device_id: None,
            storage_id: None,
            config_id: None,
            source_directory: None,
            storage_type: None,
            device_registered: false,
            storage_configured: false,
            returning_user: false,
            is_first_time_setup: false,
            encryption_ready_banner: false,
            unlock_notice: None,
            pending_password: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RestoreProgress {
    pub phase: String,
    pub current_file: String,
    pub total_files: usize,
    pub completed_files: usize,
    pub total_bytes: u64,
    pub restored_bytes: u64,
    pub current_file_size: u64,
    pub current_file_restored: u64,
    pub is_running: bool,
}

impl Default for RestoreProgress {
    fn default() -> Self {
        Self {
            phase: "Idle".to_string(),
            current_file: String::new(),
            total_files: 0,
            completed_files: 0,
            total_bytes: 0,
            restored_bytes: 0,
            current_file_size: 0,
            current_file_restored: 0,
            is_running: false,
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
pub type SchedulerSignal = (ReadSignal<SchedulerState>, WriteSignal<SchedulerState>);
/// Active tab within the Settings view. Values: "system", "infrastructure", "security", "data", "preferences".
pub type SettingsTabSignal = (ReadSignal<&'static str>, WriteSignal<&'static str>);
/// A config_id to auto-select in FilesView when the user clicks a config in the system tray.
/// Set by the navigate-to-config event listener; consumed and cleared by FilesView on mount.
pub type TrayNavSignal = RwSignal<Option<Uuid>>;
/// True after the user has successfully unlocked encryption; false on lock or logout.
/// All data-fetching Effects gate on this to avoid firing before the DEK is available.
pub type IsUnlockedSignal = RwSignal<bool>;

#[cfg(test)]
mod tests {
    use super::*;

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
