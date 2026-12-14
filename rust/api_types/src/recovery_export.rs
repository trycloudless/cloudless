//! Request and response types for the recovery export endpoints.
//!
//! `POST /api/recovery_export/page` hands the desktop app everything it needs to
//! build the server-free recovery index of one storage (format spec:
//! `docs/recovery-format.md`, body types: `cloudless_core::domain::recovery_index::body`).
//! Field names and meanings map 1:1 onto the index body:
//!
//! | Here                           | Index body                                  |
//! |--------------------------------|---------------------------------------------|
//! | [`RecoveryExportDevice`]       | `IndexDevice`                               |
//! | [`RecoveryExportConfig`]       | `IndexConfig`                               |
//! | [`RecoveryExportVersion`]      | `IndexVersion` (chunks inline, not indexes) |
//! | [`RecoveryExportChunk`]        | `IndexChunk`                                |
//! | [`RecoveryExportVersionState`] | `VersionState`                              |
//!
//! Byte strings (hashes, nonces, encrypted names and source folders) are standard
//! base64 with padding on the wire, through the shared [`crate::base64_bytes`]
//! helper that the index body uses too, so the client copies them across without
//! re-encoding. Invalid base64 is a deserialisation error.
//!
//! The settings types carry the account-wide on/off switch for writing the index.
//! The status types at the end are client-side only: the desktop app records
//! what it wrote to each storage and shows it to the user.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::chunk::ChunkStorageMeta;

/// Most versions one export page carries.
pub const RECOVERY_EXPORT_MAX_VERSIONS_PER_PAGE: usize = 500;

/// Most chunk references one export page carries, unless a single version alone
/// has more (such a version gets a page of its own; a version is never split).
pub const RECOVERY_EXPORT_MAX_CHUNK_REFS_PER_PAGE: usize = 5000;

/// Asks for one page of the recovery export of a storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportPageRequest {
    /// The storage to export. Must belong to the caller; otherwise 404.
    pub storage_id: Uuid,
    /// `None` for the first page; then the previous page's `next_cursor`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Uuid>,
}

/// One page of the recovery export.
///
/// A client pages until `next_cursor` is `None`. It keeps the first page's
/// `generated_at` for the whole snapshot and adds up `skipped_versions` over all
/// pages. Each version carries its own chunks, so every page is self-consistent
/// even while backups run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportPageResponse {
    /// Server time when this page was requested.
    pub generated_at: DateTime<Utc>,
    /// First page only (empty on later pages): devices that own a config on this
    /// storage or a version on it. Retired devices are included.
    pub devices: Vec<RecoveryExportDevice>,
    /// First page only (empty on later pages): the caller's backup configs on
    /// this storage, plus any other config a version on this storage points at.
    pub configs: Vec<RecoveryExportConfig>,
    /// Versions in ascending id order.
    pub versions: Vec<RecoveryExportVersion>,
    /// Versions on this page range the server could not export (unreadable or
    /// incomplete chunk metadata); on the first page also the versions left
    /// `Uploading` for more than 24 hours. Non-zero means the index is incomplete.
    pub skipped_versions: u64,
    /// Pass back as `cursor` for the next page; `None` on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<Uuid>,
}

/// A device that owns backup configs or versions on the exported storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportDevice {
    pub id: Uuid,
    pub display_name: Option<String>,
    pub platform: String,
}

/// A backup config (one source folder of one device).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportConfig {
    pub id: Uuid,
    pub device_id: Uuid,
    pub display_name: String,
    /// Source folder path, encrypted with the metadata key (as stored).
    #[serde(with = "crate::base64_bytes")]
    pub encrypted_source_dir: Vec<u8>,
    #[serde(with = "crate::base64_bytes")]
    pub source_dir_nonce: Vec<u8>,
}

/// Whether a version is live or in the bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecoveryExportVersionState {
    /// UploadCompleted, VerifiedOnRemoteStorage or Restored.
    Active,
    /// MovedToBin.
    Bin,
}

/// One version of one file, with its chunks in file order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportVersion {
    pub id: Uuid,
    pub config_id: Uuid,
    pub device_id: Uuid,
    /// File path relative to the source folder, encrypted with the metadata key.
    #[serde(with = "crate::base64_bytes")]
    pub encrypted_name: Vec<u8>,
    #[serde(with = "crate::base64_bytes")]
    pub name_nonce: Vec<u8>,
    /// Per-file version number, 1, 2, 3, ...
    pub version: u32,
    /// Plaintext file size in bytes.
    pub size: u64,
    /// The file's modification time on the device when it was backed up.
    pub modified_at: DateTime<Utc>,
    pub state: RecoveryExportVersionState,
    /// Chunks in file order (chunk index 0, 1, 2, ...). Empty for an empty file.
    pub chunks: Vec<RecoveryExportChunk>,
}

/// A chunk object referenced by a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportChunk {
    /// Chunk id (plaintext SHA-256 for legacy chunks, keyed HMAC for v2).
    #[serde(with = "crate::base64_bytes")]
    pub hash: Vec<u8>,
    /// Plaintext size in bytes.
    pub size: u64,
    /// The server's value verbatim (object key and, for legacy chunks, the nonce).
    pub storage_meta: ChunkStorageMeta,
}

/// The caller's recovery export setting (`POST /api/recovery_export/settings`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetRecoveryExportSettingsResponse {
    /// When true the app writes the recovery index into the user's storage.
    pub enabled: bool,
}

/// Turns the recovery export on or off for the caller's account
/// (`POST /api/recovery_export/settings/update`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRecoveryExportSettingsRequest {
    pub enabled: bool,
}

/// What the desktop app last did with one storage's recovery index. Client-side
/// only (kept in a per-account file on the device, never sent to the server); it
/// lives here so the app and its UI share one type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryExportStatus {
    /// The index root and the recovery keyfile were both written: the storage
    /// can be restored without CloudLess.
    Ready,
    /// An earlier export is in storage, but the latest attempt failed, so the
    /// index may miss recent backups.
    OutOfDate,
    /// No usable export was written yet and the latest attempt failed.
    Failed,
    /// The index was written but the account has no recovery key, so nothing in
    /// storage can open it yet.
    NeedsRecoveryKey,
    /// The server predates the recovery export route.
    NotSupported,
    /// The account's recovery export setting is off.
    Disabled,
}

/// The recovery export state of one storage, as shown to the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportStorageStatus {
    pub storage_id: Uuid,
    /// `None` until the first export attempt for this storage on this device.
    pub status: Option<RecoveryExportStatus>,
    /// Device time of the last export that wrote an index root.
    pub last_success_at: Option<DateTime<Utc>>,
    /// Server time of the snapshot that was last written.
    pub generated_at: Option<DateTime<Utc>>,
    /// Versions the server could not export in the last written snapshot.
    pub skipped_versions: u64,
    /// Message of the last failure (no secrets, no file names).
    pub last_error: Option<String>,
}

/// Answer of the desktop `get_recovery_export_status` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryExportStatusResponse {
    /// The account setting. `true` also when the server predates the setting
    /// route (old servers count as on).
    pub enabled: bool,
    /// `false` when the server predates the setting route.
    pub setting_supported: bool,
    /// Storages this device has backup configs on, plus any with recorded state.
    pub storages: Vec<RecoveryExportStorageStatus>,
}

/// Answer of the desktop `remove_recovery_data` command: which recovery objects
/// were deleted from the storage and which could not be. Names only (they hold
/// the storage id and slot, never file names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoveRecoveryDataResponse {
    pub storage_id: Uuid,
    pub removed: Vec<String>,
    /// `(object name, error message)` for every object that could not be removed.
    pub failed: Vec<(String, String)>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::ChunkObjectStoreMeta;

    /// The first-page request omits the cursor on the wire, and a request
    /// without a cursor field still parses (cursor defaults to None).
    #[test]
    fn page_request_cursor_is_optional() {
        let storage_id = Uuid::now_v7();
        let first = RecoveryExportPageRequest {
            storage_id,
            cursor: None,
        };
        let json = serde_json::to_value(&first).expect("serialises");
        assert_eq!(json, serde_json::json!({ "storage_id": storage_id }));

        let parsed: RecoveryExportPageRequest =
            serde_json::from_value(serde_json::json!({ "storage_id": storage_id }))
                .expect("parses without cursor");
        assert_eq!(parsed, first);
    }

    /// The version state is lowercase on the wire, matching `VersionState` in the
    /// recovery index body (`"active"` / `"bin"`).
    #[test]
    fn version_state_is_lowercase() {
        assert_eq!(
            serde_json::to_value(RecoveryExportVersionState::Active).expect("ser"),
            serde_json::json!("active")
        );
        assert_eq!(
            serde_json::to_value(RecoveryExportVersionState::Bin).expect("ser"),
            serde_json::json!("bin")
        );
    }

    /// A sample page with every kind of byte field set to distinct bytes.
    fn sample_page() -> RecoveryExportPageResponse {
        let device_id = Uuid::now_v7();
        let config_id = Uuid::now_v7();
        RecoveryExportPageResponse {
            generated_at: Utc::now(),
            devices: vec![RecoveryExportDevice {
                id: device_id,
                display_name: Some("Laptop".into()),
                platform: "macos".into(),
            }],
            configs: vec![RecoveryExportConfig {
                id: config_id,
                device_id,
                display_name: "Documents".into(),
                encrypted_source_dir: vec![1, 2, 3],
                source_dir_nonce: vec![4; 12],
            }],
            versions: vec![RecoveryExportVersion {
                id: Uuid::now_v7(),
                config_id,
                device_id,
                encrypted_name: vec![0xFB, 0xFF],
                name_nonce: vec![7; 12],
                version: 3,
                size: 10,
                modified_at: Utc::now(),
                state: RecoveryExportVersionState::Bin,
                chunks: vec![RecoveryExportChunk {
                    hash: vec![0xAB; 32],
                    size: 10,
                    storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                        key: "u/abc".into(),
                        hash: "abc".into(),
                        encryption: None,
                    }),
                }],
            }],
            skipped_versions: 2,
            next_cursor: Some(Uuid::now_v7()),
        }
    }

    /// True if `value` contains, anywhere, a non-empty JSON array made only of
    /// numbers (the old `Vec<u8>` wire shape).
    fn has_number_array(value: &serde_json::Value) -> bool {
        match value {
            serde_json::Value::Array(items) => {
                (!items.is_empty() && items.iter().all(serde_json::Value::is_number))
                    || items.iter().any(has_number_array)
            }
            serde_json::Value::Object(map) => map.values().any(has_number_array),
            _ => false,
        }
    }

    /// A full page survives a JSON round trip unchanged, including the verbatim
    /// chunk storage metadata, so the client sees exactly what the server held.
    #[test]
    fn page_response_round_trips() {
        let page = sample_page();
        let json = serde_json::to_string(&page).expect("serialises");
        let back: RecoveryExportPageResponse = serde_json::from_str(&json).expect("parses");
        assert_eq!(back, page);
    }

    /// Every byte field is a standard, padded base64 string on the wire, the
    /// same encoding as the recovery index body, and no number arrays remain.
    #[test]
    fn byte_fields_are_base64_strings_not_number_arrays() {
        let json = serde_json::to_value(sample_page()).expect("serialises");
        assert!(!has_number_array(&json), "number array in {json}");

        let config = &json["configs"][0];
        assert_eq!(config["encrypted_source_dir"], "AQID");
        assert_eq!(config["source_dir_nonce"], "BAQEBAQEBAQEBAQE");
        let version = &json["versions"][0];
        // 0xFB 0xFF: standard alphabet ('+', '/') and padding.
        assert_eq!(version["encrypted_name"], "+/8=");
        assert_eq!(version["name_nonce"], "BwcHBwcHBwcHBwcH");
        assert_eq!(
            version["chunks"][0]["hash"],
            "q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s="
        );
    }

    /// A page whose byte field is not valid base64 (or still a number array) is
    /// refused when parsed, with the shared helper's error.
    #[test]
    fn invalid_base64_in_a_page_is_refused() {
        let mut json = serde_json::to_value(sample_page()).expect("serialises");
        json["versions"][0]["chunks"][0]["hash"] = serde_json::json!("q6ur!!");
        let err = serde_json::from_value::<RecoveryExportPageResponse>(json.clone())
            .expect_err("invalid base64 refused");
        assert!(
            err.to_string()
                .contains(crate::base64_bytes::INVALID_BASE64),
            "{err}"
        );

        json["versions"][0]["chunks"][0]["hash"] = serde_json::json!([1, 2, 3]);
        assert!(serde_json::from_value::<RecoveryExportPageResponse>(json).is_err());
    }

    /// The last page has no `next_cursor` field on the wire, and parsing a page
    /// without it gives `None` (the client stops paging).
    #[test]
    fn last_page_has_no_next_cursor() {
        let page = RecoveryExportPageResponse {
            generated_at: Utc::now(),
            devices: vec![],
            configs: vec![],
            versions: vec![],
            skipped_versions: 0,
            next_cursor: None,
        };
        let json = serde_json::to_value(&page).expect("serialises");
        assert!(json.get("next_cursor").is_none(), "got {json}");
        let back: RecoveryExportPageResponse = serde_json::from_value(json).expect("parses");
        assert_eq!(back.next_cursor, None);
    }

    /// The settings types are a bare `{ "enabled": bool }` object both ways.
    #[test]
    fn settings_shape() {
        let get = GetRecoveryExportSettingsResponse { enabled: true };
        assert_eq!(
            serde_json::to_value(get).expect("ser"),
            serde_json::json!({ "enabled": true })
        );
        let update: UpdateRecoveryExportSettingsRequest =
            serde_json::from_value(serde_json::json!({ "enabled": false })).expect("parses");
        assert!(!update.enabled);
    }
    /// The client-only status types use snake_case statuses and keep every
    /// field when sent to the UI and read back.
    #[test]
    fn status_types_round_trip() {
        assert_eq!(
            serde_json::to_value(RecoveryExportStatus::NeedsRecoveryKey).expect("ser"),
            serde_json::json!("needs_recovery_key")
        );
        assert_eq!(
            serde_json::to_value(RecoveryExportStatus::OutOfDate).expect("ser"),
            serde_json::json!("out_of_date")
        );
        let response = RecoveryExportStatusResponse {
            enabled: true,
            setting_supported: false,
            storages: vec![RecoveryExportStorageStatus {
                storage_id: Uuid::now_v7(),
                status: None,
                last_success_at: None,
                generated_at: None,
                skipped_versions: 2,
                last_error: Some("boom".to_string()),
            }],
        };
        let json = serde_json::to_string(&response).expect("ser");
        let back: RecoveryExportStatusResponse = serde_json::from_str(&json).expect("de");
        assert_eq!(back, response);

        let removed = RemoveRecoveryDataResponse {
            storage_id: Uuid::now_v7(),
            removed: vec!["HOW-TO-RECOVER.txt".to_string()],
            failed: vec![("recovery-key-v1".to_string(), "denied".to_string())],
        };
        let json = serde_json::to_string(&removed).expect("ser");
        assert_eq!(
            serde_json::from_str::<RemoveRecoveryDataResponse>(&json).expect("de"),
            removed
        );
    }
}
