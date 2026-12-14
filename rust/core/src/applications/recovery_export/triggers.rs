//! Pure helpers that decide which storages to export after an event. The app
//! (Tauri layer, scheduler hook) calls them and spawns the exports in the
//! background; they never touch the original operation's result.

use std::{collections::BTreeSet, sync::Arc};

use api_types::{backup::BackupResult, backup_config::BackupConfigWithRemoteStorage};
use uuid::Uuid;

use crate::model::recovery_export::RecoveryExportState;

/// Called by the scheduler at the end of a backup cycle with the storages that
/// got new data in it (see [`BackupExportTracker`]). Never called with an empty
/// list. Must return quickly: spawn the export, do not run it inline.
pub type BackupCycleHook = Arc<dyn Fn(Vec<Uuid>) + Send + Sync>;

/// A hook that does nothing, for callers that export no recovery data.
pub fn no_backup_cycle_hook() -> BackupCycleHook {
    Arc::new(|_| {})
}

/// Watches the events of one or more backups and collects the storages whose
/// index changed: at least one file stored (`FileCompleted`) or moved to the
/// bin by the cleanup (`CleanupCompleted` with deleted files).
///
/// Each backup starts with `ConfigLoaded`, which names its storage; events
/// before it are ignored.
#[derive(Debug, Default, Clone)]
pub struct BackupExportTracker {
    current_storage: Option<Uuid>,
    changed: BTreeSet<Uuid>,
}

impl BackupExportTracker {
    /// A tracker that has seen nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds one backup event.
    pub fn observe(&mut self, event: &BackupResult) {
        match event {
            BackupResult::ConfigLoaded { storage_id, .. } => {
                self.current_storage = Some(*storage_id);
            }
            BackupResult::FileCompleted { .. } => self.mark_current(),
            BackupResult::CleanupCompleted { files_deleted, .. } if *files_deleted > 0 => {
                self.mark_current()
            }
            _ => {}
        }
    }

    /// Marks the storage of the backup in progress as changed.
    fn mark_current(&mut self) {
        if let Some(storage_id) = self.current_storage {
            self.changed.insert(storage_id);
        }
    }

    /// Storages that got new data, sorted, each once.
    pub fn changed_storages(&self) -> Vec<Uuid> {
        self.changed.iter().copied().collect()
    }
}

/// The storages this device backs up to, sorted, each once. Only these are
/// exported from this device: a local or SFTP storage may be reachable from
/// one device only, and one upgraded device with a config on a shared cloud
/// storage covers every device's files in it.
///
/// Inactive configs count too: their files are still in the storage.
pub fn storages_for_device(configs: &[BackupConfigWithRemoteStorage]) -> Vec<Uuid> {
    unique_sorted(configs.iter().map(|c| c.storage_id))
}

/// `ids` sorted, each once.
fn unique_sorted(ids: impl IntoIterator<Item = Uuid>) -> Vec<Uuid> {
    ids.into_iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Of `storages`, the ones with no successfully written index recorded yet
/// (the unlock trigger exports only these).
pub fn storages_without_export(storages: &[Uuid], state: &RecoveryExportState) -> Vec<Uuid> {
    storages
        .iter()
        .copied()
        .filter(|id| {
            state
                .storages
                .get(id)
                .is_none_or(|record| !record.has_written_index())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::Utc;

    use super::*;
    use crate::model::recovery_export::StorageExportRecord;

    fn file_completed() -> BackupResult {
        BackupResult::FileCompleted {
            file_path: "a".to_string(),
            total_chunks: 1,
            uploaded_bytes: 1,
            deduplicated_bytes: 0,
        }
    }

    /// A backup that stored a file marks its storage; one that only listed
    /// candidates and completed does not.
    #[test]
    fn tracker_marks_storages_that_stored_files() {
        let (changed, unchanged) = (Uuid::now_v7(), Uuid::now_v7());
        let mut tracker = BackupExportTracker::new();
        for event in [
            BackupResult::ConfigLoaded {
                config_id: Uuid::now_v7(),
                storage_id: unchanged,
            },
            BackupResult::Completed {
                total_files: 0,
                total_bytes: 0,
                uploaded_bytes: 0,
                deduplicated_bytes: 0,
            },
            BackupResult::ConfigLoaded {
                config_id: Uuid::now_v7(),
                storage_id: changed,
            },
            file_completed(),
            file_completed(),
            BackupResult::Failed {
                reason: "later failure".to_string(),
                file_path: None,
            },
        ] {
            tracker.observe(&event);
        }
        // The later failure does not undo files already stored.
        assert_eq!(tracker.changed_storages(), vec![changed]);
    }

    /// The cleanup moving files to the bin changes the index too; a cleanup
    /// that deleted nothing does not.
    #[test]
    fn tracker_counts_cleanup_with_deleted_files() {
        let storage = Uuid::now_v7();
        let mut tracker = BackupExportTracker::new();
        tracker.observe(&BackupResult::ConfigLoaded {
            config_id: Uuid::now_v7(),
            storage_id: storage,
        });
        tracker.observe(&BackupResult::CleanupCompleted {
            files_deleted: 0,
            bytes_freed: 0,
        });
        assert!(tracker.changed_storages().is_empty());
        tracker.observe(&BackupResult::CleanupCompleted {
            files_deleted: 2,
            bytes_freed: 10,
        });
        assert_eq!(tracker.changed_storages(), vec![storage]);
    }

    /// A file event before any ConfigLoaded has no storage and is ignored.
    #[test]
    fn tracker_ignores_events_before_config_loaded() {
        let mut tracker = BackupExportTracker::new();
        tracker.observe(&file_completed());
        assert!(tracker.changed_storages().is_empty());
    }

    /// Several configs on one storage export it once; the list is sorted.
    #[test]
    fn device_storages_are_unique_and_sorted() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        assert_eq!(unique_sorted([b, a, b, a]), vec![a, b]);
        assert!(storages_for_device(&[]).is_empty());
    }

    /// Unlock exports only storages never exported; a failed first attempt
    /// still counts as "never exported".
    #[test]
    fn storages_without_export_skips_exported_ones() {
        let (exported, failed, fresh) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let mut state = RecoveryExportState::default();
        state.storages.insert(
            exported,
            StorageExportRecord {
                last_success_at: Some(Utc::now()),
                ..Default::default()
            },
        );
        state.storages.insert(
            failed,
            StorageExportRecord {
                last_error: Some("boom".to_string()),
                ..Default::default()
            },
        );
        assert_eq!(
            storages_without_export(&[exported, failed, fresh], &state),
            vec![failed, fresh]
        );
    }
}
