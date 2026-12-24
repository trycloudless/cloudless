//! Live progress card of a running backup, shared by the dashboard and the
//! Backup > Backups tab so both show the same numbers with the same words
//! (PROG-1). When no backup runs, the shared result panel shows instead.

use std::cell::RefCell;
use std::collections::HashSet;

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::backup_outcome_panel::{
    BackupOutcomePanel, CancelBackupButton, PanelState, panel_state,
};
use crate::backup_eta::{EtaDisplay, EtaEstimator, EtaSample};
use crate::components::common::{file_basename, tauri_invoke_no_args, use_ticking_now};
use crate::state::{
    BackupProgress, BackupProgressSignal, STORED_EXPLANATION, running_backup_label,
};

/// The running backup's line ("Backing up "Test Backup" from the Desktop
/// folder") and its full source folder for the hover title, looked up by
/// `active_config_id` in `configs`. Falls back to a generic line while the
/// config is not in the list.
pub(crate) fn running_backup_identity(
    bp: &BackupProgress,
    configs: &[DecryptedBackupConfigWithRemoteStorage],
) -> (String, Option<String>) {
    let config = bp
        .active_config_id
        .and_then(|id| configs.iter().find(|c| c.config_id == id));
    match config {
        Some(c) => (
            running_backup_label(Some(&c.display_name), Some(&c.source_directory)),
            Some(c.source_directory.clone()),
        ),
        None => (running_backup_label(None, None), None),
    }
}

thread_local! {
    /// Time-left estimator of the running backup. Kept outside the card so
    /// switching between the dashboard and the Backups tab (which remounts the
    /// card) does not restart the estimate. Reset whenever no backup runs.
    static ETA: RefCell<EtaEstimator> = RefCell::new(EtaEstimator::new());
}

/// The estimator's sample for `bp` at `now_ms`.
fn eta_sample(bp: &BackupProgress, now_ms: f64) -> EtaSample {
    EtaSample {
        now_ms,
        processed_bytes: bp.processed_bytes,
        total_bytes: bp.total_bytes,
        files_done: bp.completed_files + bp.failed_files,
        total_files: bp.total_files,
    }
}

/// "about 3 min left · 12.4 MB/s", the line under the stored figures.
pub(crate) fn eta_line(d: &EtaDisplay) -> String {
    format!("{} \u{b7} {}", capitalize_first(&d.time_left), d.rate)
}

/// First letter upper-case ("about" -> "About").
fn capitalize_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Time left and rate of the running backup (POLISH-1), for any view that
/// shows its progress. Fed on every progress event and every second (so a
/// stall is noticed); the shown text is throttled by the shared estimator,
/// which is reset whenever no backup runs.
pub(crate) fn use_backup_eta(
    backup_progress: ReadSignal<BackupProgress>,
) -> RwSignal<Option<EtaDisplay>> {
    let eta: RwSignal<Option<EtaDisplay>> = RwSignal::new(None);
    let tick = use_ticking_now(std::time::Duration::from_secs(1));
    Effect::new(move || {
        // Subscribe to the clock; read the real time (an event may arrive
        // between two ticks).
        tick.track();
        let now_ms = chrono::Utc::now().timestamp_millis() as f64;
        let shown = backup_progress.with(|bp| {
            ETA.with(|cell| {
                let mut est = cell.borrow_mut();
                if bp.is_running {
                    est.observe(eta_sample(bp, now_ms))
                } else {
                    *est = EtaEstimator::new();
                    None
                }
            })
        });
        if eta.get_untracked() != shown {
            eta.set(shown);
        }
    });
    eta
}

/// Live progress card, or the result panel when no backup is running.
///
/// `configs` is the config list the view already has; it names the running
/// backup. If the running config is not in it (the dashboard's list may not be
/// loaded yet, or the folder was just added), the card loads the list once per
/// backup and writes it into `configs`.
#[component]
pub(crate) fn LiveBackupProgressCard(
    /// Backup configs of the account, used to name the running backup.
    configs: RwSignal<Vec<DecryptedBackupConfigWithRemoteStorage>>,
    /// Classes of the card container (each view keeps its own look).
    card_class: &'static str,
) -> impl IntoView {
    let Some((backup_progress, _)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("LiveBackupProgressCard rendered without BackupProgressSignal");
        return ().into_any();
    };

    // Config ids already fetched for, so a config that is truly missing does
    // not cause a request on every progress event.
    let fetched: StoredValue<HashSet<Uuid>> = StoredValue::new(HashSet::new());
    Effect::new(move || {
        let bp = backup_progress.get();
        let Some(id) = bp.active_config_id.filter(|_| bp.is_running) else {
            return;
        };
        if configs.with(|list| list.iter().any(|c| c.config_id == id)) {
            return;
        }
        if !fetched
            .try_update_value(|set| set.insert(id))
            .unwrap_or(false)
        {
            return;
        }
        spawn_local(async move {
            match tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                "list_all_backup_configs",
            )
            .await
            {
                Ok(list) => {
                    let _ = configs.try_set(list);
                }
                // The card still works without the name: log, don't interrupt.
                Err(e) => leptos::logging::warn!(
                    "Backup progress: couldn't load the backup's name: {}",
                    e.user_message()
                ),
            }
        });
    });

    let eta = use_backup_eta(backup_progress);

    (move || {
        let bp = backup_progress.get();
        let eta_text = eta.get().as_ref().map(eta_line);
        // Finished (or idle): the shared result panel decides what to show.
        if panel_state(&bp) != PanelState::Running {
            return view! { <BackupOutcomePanel /> }.into_any();
        }

        let (backup_line, source_title) = configs.with(|list| running_backup_identity(&bp, list));
        let overall_pct = bp.processed_percent();
        let file_pct = if bp.current_file_size > 0 {
            (bp.current_file_uploaded as f64 / bp.current_file_size as f64 * 100.0).min(100.0)
        } else {
            0.0
        };
        let current_file_basename = file_basename(&bp.current_file);
        let current_file_full = bp.current_file.clone();
        let processed = bp.processed_text();

        view! {
            <div class=card_class data-testid="backup-progress-card">
                <div class="flex items-center justify-between gap-3 mb-1">
                    <span role="status" class="font-semibold">{bp.phase.clone()}</span>
                    <CancelBackupButton />
                </div>
                <div
                    class="text-sm text-text-secondary mb-3 truncate"
                    data-testid="backup-progress-name"
                    title=source_title
                >
                    {backup_line}
                </div>

                <div class="mb-4">
                    <div class="text-xs text-text-secondary mb-1" data-testid="backup-progress-files">
                        {bp.files_done_text()}
                    </div>
                    <shared_ui::display::ProgressBar value=overall_pct label="Backup progress" />
                </div>

                {if !bp.current_file.is_empty() {
                    view! {
                        <div>
                            <div class="text-xs text-text-secondary mb-1 truncate" title=current_file_full>
                                {current_file_basename}
                            </div>
                            <shared_ui::display::ProgressBar value=file_pct label="Current file progress" height_class="h-2" fill_class="bg-primary-light transition-all duration-300" />
                        </div>
                    }.into_any()
                } else {
                    ().into_any()
                }}

                <div class="flex flex-wrap gap-4 md:gap-6 mt-4 text-xs md:text-sm text-text-secondary">
                    {processed.map(|text| view! { <span data-testid="backup-progress-processed">{text}</span> })}
                    <span data-testid="backup-progress-stored">{bp.stored_text()}</span>
                </div>
                <div class="text-xs text-text-muted mt-1">{STORED_EXPLANATION}</div>
                {eta_text.map(|text| view! {
                    <div class="text-xs text-text-secondary mt-2" data-testid="backup-progress-eta">{text}</div>
                })}
            </div>
        }
        .into_any()
    })
    .into_any()
}

/// Progress bar and Cancel button of the backup running here, for the page of
/// its report (REP-1). Same pieces and command as [`LiveBackupProgressCard`]
/// ("x of y files", the overall bar, [`CancelBackupButton`]), without the
/// backup's name and the stored figures, which the report already shows.
/// Renders nothing when no backup runs; the caller decides it is this job's.
#[component]
pub(crate) fn LiveBackupProgressStrip() -> impl IntoView {
    let Some((backup_progress, _)) = use_context::<BackupProgressSignal>() else {
        leptos::logging::error!("LiveBackupProgressStrip rendered without BackupProgressSignal");
        return ().into_any();
    };
    (move || {
        let bp = backup_progress.get();
        if panel_state(&bp) != PanelState::Running {
            return ().into_any();
        }
        view! {
            <div class="mb-4" data-testid="report-live-progress">
                <div class="flex items-center justify-between gap-3 mb-1">
                    <span class="text-xs text-text-secondary" data-testid="report-live-files">
                        {bp.files_done_text()}
                    </span>
                    <CancelBackupButton />
                </div>
                <shared_ui::display::ProgressBar value=bp.processed_percent() label="Backup progress" />
            </div>
        }
        .into_any()
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::backup_config::CleanupType;
    use api_types::common::{Base64EncryptedData, EncryptionAlgorithm};
    use api_types::remote_storage::RemoteStorageType;

    /// A config named `name` backing up `source`.
    fn config(id: Uuid, name: &str, source: &str) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::now_v7(),
            source_directory: source.to_string(),
            config_id: id,
            display_name: name.to_string(),
            storage_type: RemoteStorageType::LocalFilesystem,
            config: Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: None,
            physical_device_id: None,
            is_active: true,
            cleanup_type: CleanupType::NoCleanup,
            exclusion_config: Default::default(),
        }
    }

    /// The card names the running config (not another one in the list) and
    /// keeps its full folder for the hover title.
    #[test]
    fn names_the_running_config() {
        let running = Uuid::now_v7();
        let configs = [
            config(Uuid::now_v7(), "Desktop", "/home/u/Desktop"),
            config(running, "Test Backup", "/home/u/Downloads"),
        ];
        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(running),
            ..BackupProgress::default()
        };
        let (line, title) = running_backup_identity(&bp, &configs);
        assert_eq!(line, "Backing up \"Test Backup\" from the Downloads folder");
        assert_eq!(title.as_deref(), Some("/home/u/Downloads"));
    }

    /// Before the config list has the running config, the card says a backup
    /// is in progress instead of naming the wrong one or nothing at all.
    #[test]
    fn falls_back_when_the_config_is_not_loaded() {
        let bp = BackupProgress {
            is_running: true,
            active_config_id: Some(Uuid::now_v7()),
            ..BackupProgress::default()
        };
        let (line, title) = running_backup_identity(&bp, &[]);
        assert_eq!(line, "Backup in progress");
        assert!(title.is_none());
    }

    /// The sample counts failed files as finished and passes the byte totals.
    #[test]
    fn eta_sample_counts_failed_files_as_done() {
        let bp = BackupProgress {
            completed_files: 7,
            failed_files: 2,
            total_files: 20,
            processed_bytes: 300,
            total_bytes: 900,
            ..BackupProgress::default()
        };
        let s = eta_sample(&bp, 1234.0);
        assert_eq!(s.files_done, 9);
        assert_eq!(s.total_files, 20);
        assert_eq!(s.processed_bytes, 300);
        assert_eq!(s.total_bytes, 900);
        assert_eq!(s.now_ms, 1234.0);
    }

    /// The line starts with a capital and joins time left and rate.
    #[test]
    fn eta_line_reads_as_a_sentence() {
        let d = EtaDisplay {
            time_left: "about 3 min left".into(),
            rate: "1.2 MB/s".into(),
        };
        assert_eq!(eta_line(&d), "About 3 min left \u{b7} 1.2 MB/s");
        assert_eq!(capitalize_first(""), "");
    }
}
