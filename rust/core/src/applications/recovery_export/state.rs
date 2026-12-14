//! Single-flight per storage and the state transitions of the export record.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use api_types::recovery_export::RecoveryExportStatus;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::model::recovery_export::StorageExportRecord;

/// Key of one export flight: (account, storage).
type FlightKey = (Uuid, Uuid);

/// Registry of running exports, shared by every trigger of the app.
///
/// At most one export per (account, storage) runs at a time. A trigger that
/// arrives while one runs does not start a second export; it asks the running
/// one to run once more when it finishes, so the newest data still gets
/// written. Also serialises read-modify-write of the account state, since
/// exports of different storages share one state file.
#[derive(Debug, Clone, Default)]
pub struct ExportFlights {
    /// Running flights; the value is "another run was requested meanwhile".
    running: Arc<Mutex<HashMap<FlightKey, bool>>>,
    /// Held while loading, changing and saving the account state.
    state_lock: Arc<tokio::sync::Mutex<()>>,
}

impl ExportFlights {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Locks the flight map. A poisoned lock only means another thread
    /// panicked while holding it; the map itself is still consistent (every
    /// change is a single insert or remove), so it is used as is.
    fn map(&self) -> MutexGuard<'_, HashMap<FlightKey, bool>> {
        self.running
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Starts an export flight, or returns `None` when one is running for this
    /// storage. In that case the running flight is asked to run again.
    pub(crate) fn try_begin(&self, user_id: Uuid, storage_id: Uuid) -> Option<FlightGuard> {
        let key = (user_id, storage_id);
        let mut map = self.map();
        if let Some(rerun) = map.get_mut(&key) {
            *rerun = true;
            return None;
        }
        map.insert(key, false);
        Some(FlightGuard {
            flights: self.clone(),
            key,
        })
    }

    /// Like [`Self::try_begin`] but does not ask a running flight to run
    /// again. Used by the removal, which must not race an export and must not
    /// cause one either.
    pub(crate) fn try_begin_exclusive(
        &self,
        user_id: Uuid,
        storage_id: Uuid,
    ) -> Option<FlightGuard> {
        let key = (user_id, storage_id);
        let mut map = self.map();
        if map.contains_key(&key) {
            return None;
        }
        map.insert(key, false);
        Some(FlightGuard {
            flights: self.clone(),
            key,
        })
    }

    /// True while an export or removal of this storage runs.
    pub fn is_running(&self, user_id: Uuid, storage_id: Uuid) -> bool {
        self.map().contains_key(&(user_id, storage_id))
    }

    /// Serialises changes to the account state file.
    pub(crate) async fn lock_state(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.state_lock.lock().await
    }
}

/// A running flight. Dropping it (also on cancellation or panic) ends the
/// flight, so a storage can never stay "running" forever.
#[derive(Debug)]
pub(crate) struct FlightGuard {
    flights: ExportFlights,
    key: FlightKey,
}

impl FlightGuard {
    /// True (and clears the request) when another trigger asked for a run
    /// while this one was running.
    pub(crate) fn take_rerun(&self) -> bool {
        let mut map = self.flights.map();
        match map.get_mut(&self.key) {
            Some(rerun) if *rerun => {
                *rerun = false;
                true
            }
            _ => false,
        }
    }
}

impl Drop for FlightGuard {
    /// Ends the flight.
    fn drop(&mut self) {
        self.flights.map().remove(&self.key);
    }
}

/// Status after a written (or unchanged) index: `Ready` only when a keyfile
/// was written with it.
fn written_status(keyfile_hash: &Option<String>) -> RecoveryExportStatus {
    if keyfile_hash.is_some() {
        RecoveryExportStatus::Ready
    } else {
        RecoveryExportStatus::NeedsRecoveryKey
    }
}

/// Records a complete export: root, keyfile (if any) and HOW-TO all written.
pub(crate) fn record_written(
    record: &mut StorageExportRecord,
    now: DateTime<Utc>,
    body_hash: String,
    keyfile_hash: Option<String>,
    generated_at: DateTime<Utc>,
    skipped_versions: u64,
) {
    record.status = Some(written_status(&keyfile_hash));
    record.last_success_at = Some(now);
    record.body_hash = Some(body_hash);
    record.keyfile_hash = keyfile_hash;
    record.generated_at = Some(generated_at);
    record.skipped_versions = skipped_versions;
    record.last_error = None;
}

/// Records an export whose root was written but whose keyfile or HOW-TO put
/// failed. The index is new, but the hashes are cleared so the next trigger
/// writes everything again instead of skipping.
pub(crate) fn record_partial_write(
    record: &mut StorageExportRecord,
    now: DateTime<Utc>,
    generated_at: DateTime<Utc>,
    skipped_versions: u64,
    error: String,
) {
    record.status = Some(RecoveryExportStatus::OutOfDate);
    record.last_success_at = Some(now);
    record.body_hash = None;
    record.keyfile_hash = None;
    record.generated_at = Some(generated_at);
    record.skipped_versions = skipped_versions;
    record.last_error = Some(error);
}

/// Records a failed attempt. An index written earlier stays in storage, so the
/// status is `OutOfDate` then; otherwise `Failed`. The success fields are kept.
pub(crate) fn record_failure(record: &mut StorageExportRecord, error: String) {
    record.status = Some(if record.has_written_index() {
        RecoveryExportStatus::OutOfDate
    } else {
        RecoveryExportStatus::Failed
    });
    record.last_error = Some(error);
}

/// Records an attempt that found nothing changed since the last written index:
/// the stored index is current again (this also clears an earlier failure).
pub(crate) fn record_unchanged(record: &mut StorageExportRecord) {
    record.status = Some(written_status(&record.keyfile_hash));
    record.last_error = None;
}

/// Records that the account setting is off (nothing was written).
pub(crate) fn record_disabled(record: &mut StorageExportRecord) {
    record.status = Some(RecoveryExportStatus::Disabled);
    record.last_error = None;
}

/// Records that the server has no export route (nothing was written).
pub(crate) fn record_not_supported(record: &mut StorageExportRecord) {
    record.status = Some(RecoveryExportStatus::NotSupported);
    record.last_error = None;
}

/// In-memory [`crate::ports::recovery_export_state::RecoveryExportStateStore`]
/// for tests. Can be told to fail saves.
#[cfg(test)]
pub(crate) mod memory_store {
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
    };

    use async_trait::async_trait;
    use uuid::Uuid;

    use crate::{
        model::{base::AppResult, recovery_export::RecoveryExportState},
        ports::recovery_export_state::RecoveryExportStateStore,
    };

    /// Per-account states held in memory.
    #[derive(Debug, Clone, Default)]
    pub(crate) struct InMemoryStateStore {
        states: Arc<Mutex<HashMap<Uuid, RecoveryExportState>>>,
        fail_saves: Arc<AtomicBool>,
    }

    impl InMemoryStateStore {
        /// The saved state of `user_id` (default when none).
        pub(crate) fn get(&self, user_id: Uuid) -> RecoveryExportState {
            self.states
                .lock()
                .expect("test lock")
                .get(&user_id)
                .cloned()
                .unwrap_or_default()
        }

        /// Makes every following save fail.
        pub(crate) fn fail_saves(&self) {
            self.fail_saves.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl RecoveryExportStateStore for InMemoryStateStore {
        async fn load(&self, user_id: Uuid) -> AppResult<RecoveryExportState> {
            Ok(self.get(user_id))
        }

        async fn save(&self, user_id: Uuid, state: &RecoveryExportState) -> AppResult<()> {
            if self.fail_saves.load(Ordering::SeqCst) {
                return Err(crate::model::app_error::AppError::Internal {
                    message: "test: save failed".to_string(),
                    source: None,
                });
            }
            self.states
                .lock()
                .expect("test lock")
                .insert(user_id, state.clone());
            Ok(())
        }
    }
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    fn at(secs: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(secs, 0).expect("valid time")
    }

    /// A second trigger while a flight runs does not start another flight, but
    /// asks the running one to run again exactly once.
    #[test]
    fn busy_flight_requests_one_rerun() {
        let flights = ExportFlights::new();
        let (user, storage) = (Uuid::now_v7(), Uuid::now_v7());
        let guard = flights
            .try_begin(user, storage)
            .expect("first flight starts");
        assert!(flights.try_begin(user, storage).is_none());
        assert!(flights.try_begin(user, storage).is_none());
        assert!(guard.take_rerun(), "two triggers collapse into one rerun");
        assert!(!guard.take_rerun(), "the rerun request was consumed");
        drop(guard);
        assert!(!flights.is_running(user, storage));
        assert!(flights.try_begin(user, storage).is_some());
    }

    /// Other storages and other accounts are independent flights.
    #[test]
    fn flights_are_per_account_and_storage() {
        let flights = ExportFlights::new();
        let (user, storage) = (Uuid::now_v7(), Uuid::now_v7());
        let _a = flights.try_begin(user, storage).expect("starts");
        assert!(flights.try_begin(user, Uuid::now_v7()).is_some());
        assert!(flights.try_begin(Uuid::now_v7(), storage).is_some());
    }

    /// The exclusive start (removal) neither runs beside an export nor makes
    /// the export run again.
    #[test]
    fn exclusive_flight_does_not_request_rerun() {
        let flights = ExportFlights::new();
        let (user, storage) = (Uuid::now_v7(), Uuid::now_v7());
        let guard = flights.try_begin(user, storage).expect("starts");
        assert!(flights.try_begin_exclusive(user, storage).is_none());
        assert!(!guard.take_rerun());
    }

    /// Ready needs a keyfile; without one the status says a recovery key is
    /// needed, and a success clears an old error.
    #[test]
    fn written_record_status_depends_on_keyfile() {
        let mut record = StorageExportRecord {
            last_error: Some("old".to_string()),
            ..Default::default()
        };
        record_written(&mut record, at(10), "b".into(), None, at(5), 2);
        assert_eq!(record.status, Some(RecoveryExportStatus::NeedsRecoveryKey));
        assert_eq!(record.last_error, None);
        assert_eq!(record.skipped_versions, 2);
        record_written(&mut record, at(20), "b".into(), Some("k".into()), at(15), 0);
        assert_eq!(record.status, Some(RecoveryExportStatus::Ready));
        assert_eq!(record.last_success_at, Some(at(20)));
        assert_eq!(record.generated_at, Some(at(15)));
    }

    /// A failure before any success is Failed; after one it is OutOfDate, and
    /// the success fields survive.
    #[test]
    fn failure_status_depends_on_earlier_success() {
        let mut record = StorageExportRecord::default();
        record_failure(&mut record, "boom".into());
        assert_eq!(record.status, Some(RecoveryExportStatus::Failed));

        record_written(&mut record, at(10), "b".into(), Some("k".into()), at(5), 0);
        record_failure(&mut record, "boom".into());
        assert_eq!(record.status, Some(RecoveryExportStatus::OutOfDate));
        assert_eq!(record.body_hash.as_deref(), Some("b"));
        assert_eq!(record.last_error.as_deref(), Some("boom"));

        // Nothing changed since: the index in storage is current again.
        record_unchanged(&mut record);
        assert_eq!(record.status, Some(RecoveryExportStatus::Ready));
        assert_eq!(record.last_error, None);
    }

    /// A partial write keeps the new times but drops the hashes, so the next
    /// export cannot be skipped.
    #[test]
    fn partial_write_forces_a_rewrite() {
        let mut record = StorageExportRecord::default();
        record_written(&mut record, at(10), "b".into(), Some("k".into()), at(5), 0);
        record_partial_write(&mut record, at(30), at(25), 1, "keyfile".into());
        assert_eq!(record.status, Some(RecoveryExportStatus::OutOfDate));
        assert_eq!(record.body_hash, None);
        assert_eq!(record.keyfile_hash, None);
        assert_eq!(record.last_success_at, Some(at(30)));
        assert_eq!(record.generated_at, Some(at(25)));
    }

    /// Disabled and NotSupported keep what was written before.
    #[test]
    fn disabled_and_not_supported_keep_success_fields() {
        let mut record = StorageExportRecord::default();
        record_written(&mut record, at(10), "b".into(), Some("k".into()), at(5), 0);
        record_disabled(&mut record);
        assert_eq!(record.status, Some(RecoveryExportStatus::Disabled));
        assert!(record.has_written_index());
        record_not_supported(&mut record);
        assert_eq!(record.status, Some(RecoveryExportStatus::NotSupported));
        assert_eq!(record.body_hash.as_deref(), Some("b"));
    }
}
