//! What the desktop app remembers about the recovery index it wrote to each
//! storage. Kept per account on the device (a JSON file in the desktop app),
//! never on the server and never in storage.
//!
//! Holds hashes and timestamps only: no keys, no names, no credentials.

use std::collections::BTreeMap;

use api_types::recovery_export::{RecoveryExportStatus, RecoveryExportStorageStatus};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Version of the state file layout. Bump on an incompatible change; a file
/// with another version is ignored (the next export simply rewrites).
pub const RECOVERY_EXPORT_STATE_VERSION: u32 = 1;

/// One account's recovery export state, per storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportState {
    pub version: u32,
    #[serde(default)]
    pub storages: BTreeMap<Uuid, StorageExportRecord>,
}

impl Default for RecoveryExportState {
    /// An empty state of the current layout version.
    fn default() -> Self {
        Self {
            version: RECOVERY_EXPORT_STATE_VERSION,
            storages: BTreeMap::new(),
        }
    }
}

/// The last export attempt and the last export that wrote an index, for one
/// storage. Unknown fields are ignored when reading, missing ones default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageExportRecord {
    /// Outcome of the latest attempt (or of the last written export after a
    /// skipped one). `None` before the first attempt.
    #[serde(default)]
    pub status: Option<RecoveryExportStatus>,
    /// Device time the index root was last written.
    #[serde(default)]
    pub last_success_at: Option<DateTime<Utc>>,
    /// Hex SHA-256 of the last written body without `generated_at` and
    /// `skipped_versions` (see the writer's unchanged check).
    #[serde(default)]
    pub body_hash: Option<String>,
    /// Hex SHA-256 of the keyfile written with it; `None` when no keyfile was
    /// written (the account had no recovery key).
    #[serde(default)]
    pub keyfile_hash: Option<String>,
    /// Server snapshot time of the last written index.
    #[serde(default)]
    pub generated_at: Option<DateTime<Utc>>,
    /// Versions the server skipped in the last written index.
    #[serde(default)]
    pub skipped_versions: u64,
    /// Message of the latest failure; cleared by a success. Never holds secrets.
    #[serde(default)]
    pub last_error: Option<String>,
}

impl StorageExportRecord {
    /// True once an index root was written for this storage (by this device,
    /// since the state was last cleared).
    pub fn has_written_index(&self) -> bool {
        self.last_success_at.is_some()
    }

    /// The user-facing view of this record.
    pub fn to_status(&self, storage_id: Uuid) -> RecoveryExportStorageStatus {
        RecoveryExportStorageStatus {
            storage_id,
            status: self.status,
            last_success_at: self.last_success_at,
            generated_at: self.generated_at,
            skipped_versions: self.skipped_versions,
            last_error: self.last_error.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A record written by a later version with extra fields, or an older one
    /// missing fields, still loads (unknown ignored, missing defaulted).
    #[test]
    fn record_tolerates_unknown_and_missing_fields() {
        let json = r#"{"status":"ready","future_field":1}"#;
        let record: StorageExportRecord = serde_json::from_str(json).expect("parses");
        assert_eq!(record.status, Some(RecoveryExportStatus::Ready));
        assert!(record.body_hash.is_none());
        assert!(!record.has_written_index());
    }

    /// The default state carries the current layout version and no storages.
    #[test]
    fn default_state_is_current_version_and_empty() {
        let state = RecoveryExportState::default();
        assert_eq!(state.version, RECOVERY_EXPORT_STATE_VERSION);
        assert!(state.storages.is_empty());
    }
}
