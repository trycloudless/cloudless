//! Per-account JSON file holding the recovery export state
//! (`<data dir>/accounts/<user id>/recovery-export.json`).
//!
//! A file instead of a table in the local SQLite index: the state is small,
//! rewritten whole, and must not need a schema migration. Writes go to a
//! temporary file that is flushed to disk and then renamed over the old one, so
//! a crash leaves either the old or the new state, never half of one.

use std::{
    io::Write,
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    adapters::account_local_index::account_dir,
    model::{
        app_error::AppError,
        base::AppResult,
        recovery_export::{RECOVERY_EXPORT_STATE_VERSION, RecoveryExportState},
    },
    ports::recovery_export_state::RecoveryExportStateStore,
};

/// File name of the state inside an account's directory.
pub const RECOVERY_EXPORT_STATE_FILE_NAME: &str = "recovery-export.json";

/// [`RecoveryExportStateStore`] over one JSON file per account under `data_dir`.
#[derive(Debug, Clone)]
pub struct JsonFileRecoveryExportState {
    data_dir: PathBuf,
}

impl JsonFileRecoveryExportState {
    /// A store rooted at the app's data directory (the one holding `accounts/`).
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.into(),
        }
    }

    /// Path of `user_id`'s state file.
    pub fn path_for(&self, user_id: Uuid) -> PathBuf {
        account_dir(&self.data_dir, user_id).join(RECOVERY_EXPORT_STATE_FILE_NAME)
    }
}

#[async_trait]
impl RecoveryExportStateStore for JsonFileRecoveryExportState {
    /// Reads the account's state; missing, unreadable, corrupt or other-version
    /// files give the empty state (logged), so a bad file never blocks exports.
    async fn load(&self, user_id: Uuid) -> AppResult<RecoveryExportState> {
        let path = self.path_for(user_id);
        tokio::task::spawn_blocking(move || read_state(&path))
            .await
            .map_err(join_error)
    }

    /// Replaces the account's state atomically.
    async fn save(&self, user_id: Uuid, state: &RecoveryExportState) -> AppResult<()> {
        let path = self.path_for(user_id);
        let bytes = serde_json::to_vec_pretty(state)?;
        tokio::task::spawn_blocking(move || write_atomic(&path, &bytes))
            .await
            .map_err(join_error)??;
        Ok(())
    }
}

/// A blocking task that panicked or was cancelled.
fn join_error(e: tokio::task::JoinError) -> AppError {
    AppError::Internal {
        message: "recovery export state task failed".to_string(),
        source: Some(Box::new(e)),
    }
}

/// Reads and checks the state file at `path`. Never fails: problems are
/// logged (without the path's user id beyond what the log already has) and
/// the empty state is returned.
fn read_state(path: &Path) -> RecoveryExportState {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return RecoveryExportState::default();
        }
        Err(e) => {
            tracing::warn!(error = %e, "Recovery export state unreadable; starting empty");
            return RecoveryExportState::default();
        }
    };
    match serde_json::from_slice::<RecoveryExportState>(&bytes) {
        Ok(state) if state.version == RECOVERY_EXPORT_STATE_VERSION => state,
        Ok(state) => {
            tracing::warn!(
                version = state.version,
                "Recovery export state has another version; starting empty"
            );
            RecoveryExportState::default()
        }
        Err(e) => {
            tracing::warn!(error = %e, "Recovery export state is corrupt; starting empty");
            RecoveryExportState::default()
        }
    }
}

/// Writes `bytes` to `path` through a flushed temporary file and a rename, so
/// a crash leaves either the old or the new file, never half of one. Also used
/// by the desktop app for other small per-account JSON files.
///
/// The temporary file is `path` with the extension `json.tmp`. Callers must
/// serialise saves of one path (the writer's state lock here), so one temp
/// name is enough.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "state path has no parent")
    })?;
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    // Persist the rename itself where the platform allows opening a directory.
    #[cfg(unix)]
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! The store must survive bad files and keep accounts apart.
    use super::*;
    use crate::model::recovery_export::StorageExportRecord;
    use api_types::recovery_export::RecoveryExportStatus;

    /// A state with one Ready storage.
    fn sample() -> (Uuid, RecoveryExportState) {
        let storage = Uuid::now_v7();
        let mut state = RecoveryExportState::default();
        state.storages.insert(
            storage,
            StorageExportRecord {
                status: Some(RecoveryExportStatus::Ready),
                body_hash: Some("ab".to_string()),
                ..Default::default()
            },
        );
        (storage, state)
    }

    /// Nothing saved yet: the empty state, and no file is created by reading.
    #[tokio::test]
    async fn missing_file_loads_empty() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let user = Uuid::now_v7();
        assert_eq!(
            store.load(user).await.expect("load"),
            RecoveryExportState::default()
        );
        assert!(!store.path_for(user).exists());
    }

    /// Save then load returns the same state, at the per-account path, and
    /// leaves no temporary file behind.
    #[tokio::test]
    async fn save_then_load_round_trips_without_temp_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let user = Uuid::now_v7();
        let (_, state) = sample();

        store.save(user, &state).await.expect("save");

        assert_eq!(store.load(user).await.expect("load"), state);
        let path = store.path_for(user);
        assert!(path.ends_with(format!("accounts/{user}/{RECOVERY_EXPORT_STATE_FILE_NAME}")));
        assert!(!path.with_extension("json.tmp").exists());
    }

    /// A second save replaces the first completely.
    #[tokio::test]
    async fn save_replaces_previous_state() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let user = Uuid::now_v7();
        let (_, state) = sample();
        store.save(user, &state).await.expect("save");

        store
            .save(user, &RecoveryExportState::default())
            .await
            .expect("save");

        assert!(store.load(user).await.expect("load").storages.is_empty());
    }

    /// A stale temp file from a crash before the rename does not affect the
    /// state, and the next save overwrites it.
    #[tokio::test]
    async fn stale_temp_file_is_ignored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let user = Uuid::now_v7();
        let (_, state) = sample();
        store.save(user, &state).await.expect("save");
        let tmp = store.path_for(user).with_extension("json.tmp");
        std::fs::write(&tmp, b"half a fi").expect("write temp");

        assert_eq!(store.load(user).await.expect("load"), state);
        store
            .save(user, &state)
            .await
            .expect("save over stale temp");
        assert!(!tmp.exists());
    }

    /// Two accounts on one computer never see each other's state.
    #[tokio::test]
    async fn accounts_are_isolated() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let (alice, bob) = (Uuid::now_v7(), Uuid::now_v7());
        let (_, state) = sample();

        store.save(alice, &state).await.expect("save");

        assert_eq!(store.load(alice).await.expect("load"), state);
        assert!(store.load(bob).await.expect("load").storages.is_empty());
        assert_ne!(store.path_for(alice), store.path_for(bob));
    }

    /// A corrupt file or one of another version loads as empty (and is
    /// logged), and the next save fixes it.
    #[tokio::test]
    async fn corrupt_or_other_version_file_is_ignored() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = JsonFileRecoveryExportState::new(dir.path());
        let user = Uuid::now_v7();
        let path = store.path_for(user);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");

        std::fs::write(&path, b"{not json").expect("write");
        assert_eq!(
            store.load(user).await.expect("load"),
            RecoveryExportState::default()
        );

        std::fs::write(&path, br#"{"version": 99, "storages": {}}"#).expect("write");
        assert_eq!(
            store.load(user).await.expect("load"),
            RecoveryExportState::default()
        );

        let (_, state) = sample();
        store.save(user, &state).await.expect("save");
        assert_eq!(store.load(user).await.expect("load"), state);
    }
}
