use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileVersionStatus {
    Uploading,
    UploadCompleted,
    UploadFailed(String),
    VerifiedOnRemoteStorage,
    VerifiedOnRemoteStorageFailed(String),
    /// Soft-deleted — version is hidden from file browser but recoverable
    /// during the retention period. Timestamp tracked via `status_history`.
    MovedToBin,
    /// Restored from bin — treated as active (shown in file browser, excluded from GC).
    Restored,
    /// Permanently deleted — chunks cleaned up, version is a tombstone.
    Deleted,
}

/// User-facing label for a file version's status (UX-COPY-02). Replaces the
/// `Debug` text (`UploadFailed("…")`, `VerifiedOnRemoteStorage`) the file
/// browser used to show. Failure details stay out of the label: they are
/// technical and may name storage internals.
pub fn display_version_status(status: &FileVersionStatus) -> &'static str {
    match status {
        FileVersionStatus::Uploading => "Uploading",
        FileVersionStatus::UploadCompleted => "Uploaded",
        FileVersionStatus::UploadFailed(_) => "Upload failed",
        FileVersionStatus::VerifiedOnRemoteStorage => "Backed up",
        FileVersionStatus::VerifiedOnRemoteStorageFailed(_) => "Verification failed",
        FileVersionStatus::MovedToBin => "In Bin",
        FileVersionStatus::Restored => "Backed up",
        FileVersionStatus::Deleted => "Deleted",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileVersionStatusHistory(pub Vec<(DateTime<Utc>, FileVersionStatus)>);

pub struct FileVersionEntity {
    pub id: Uuid,
    pub file_id: Uuid,
    pub version: u32,
    pub storage_id: Uuid,
    pub size: u64,
    pub status: FileVersionStatus,
    pub status_history: FileVersionStatusHistory,
    // pub mtime: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateFileVersionRequest {
    pub backup_config_id: Uuid,
    pub device_id: Uuid,
    pub storage_id: Uuid,
    pub size: i64,
    pub status: FileVersionStatus,
    pub local_file_updated_at: DateTime<Utc>,
    /// Last version the client observed for this file. `None` means the client
    /// believes no version exists yet. The server assigns the actual next
    /// version and rejects the request with a conflict if this is stale.
    pub base_version: Option<u32>,
    /// Deterministically derived by the client so that a repeated attempt
    /// (e.g. the next scheduled backup run re-picking up the same candidate)
    /// reuses the same key instead of creating a duplicate request.
    pub idempotency_key: Uuid,
    pub encrypted_name: Vec<u8>,
    pub name_nonce: Vec<u8>,
    pub name_blind_index: Vec<u8>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CreateFileVersionResponse {
    pub id: Uuid,
    /// The version number assigned by the server.
    pub version: u32,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UpdateFileVersionStatusRequest {
    pub id: Uuid,
    pub status: FileVersionStatus,
}

// ── File browsing types ────────────────────────────────────────────

/// Default page size for file listing pagination.
pub const DEFAULT_PAGE_SIZE: i64 = 50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListBackedUpFilesRequest {
    pub backup_config_id: Uuid,
    /// Cursor for keyset pagination: the `blind_index` of the last file
    /// from the previous page. `None` for the first page.
    #[serde(default)]
    pub cursor: Option<Vec<u8>>,
    /// Maximum number of *files* (not versions) to return. Defaults to 50.
    #[serde(default = "default_page_size")]
    pub limit: i64,
}

fn default_page_size() -> i64 {
    DEFAULT_PAGE_SIZE
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListBackedUpFilesResponse {
    pub files: Vec<BackedUpFile>,
    /// Whether more files are available after this page.
    pub has_more: bool,
    /// The cursor to pass in the next request. `None` if no more pages.
    pub next_cursor: Option<Vec<u8>>,
    /// Total number of distinct files (for display, e.g. "showing 50 of 1,234").
    /// Only populated on the first page (when `cursor` is `None`).
    #[serde(default)]
    pub total_files: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackedUpFile {
    pub file_id: Uuid,
    pub encrypted_name: Vec<u8>,
    pub name_nonce: Vec<u8>,
    pub blind_index: Vec<u8>,
    /// Decrypted file path. Empty when received from the server;
    /// populated by the client after decrypting `encrypted_name`.
    #[serde(default)]
    pub path: String,
    pub size: i64,
    pub file_updated_at: DateTime<Utc>,
    pub versions: Vec<FileVersionSummary>,
}

impl FileVersionStatus {
    /// Whether a version in this status can be restored: its upload finished (and
    /// was possibly verified), or it came back from the bin. Uploading, failed,
    /// binned and deleted versions are not restorable (N3).
    pub fn is_restorable(&self) -> bool {
        matches!(
            self,
            FileVersionStatus::UploadCompleted
                | FileVersionStatus::VerifiedOnRemoteStorage
                | FileVersionStatus::Restored
        )
    }
}

impl BackedUpFile {
    /// The newest version that can be restored (N2): highest version number among
    /// restorable versions, whatever order the list arrives in. `None` when no
    /// version is restorable yet (for example, the only version is still uploading).
    pub fn latest_restorable_version(&self) -> Option<&FileVersionSummary> {
        self.versions
            .iter()
            .filter(|v| v.status.is_restorable())
            .max_by_key(|v| v.version)
    }
}

// ── Recovery types ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListAllVersionsRequest {
    pub backup_config_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListAllVersionsResponse {
    pub versions: Vec<RemoteFileVersion>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteFileVersion {
    pub id: Uuid,
    pub device_id: Uuid,
    pub encrypted_name: Vec<u8>,
    pub name_nonce: Vec<u8>,
    pub name_blind_index: Vec<u8>,
    pub version: u32,
    pub size: i64,
    pub status: FileVersionStatus,
    pub local_file_updated_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileVersionSummary {
    pub version_id: Uuid,
    pub version: u32,
    pub size: i64,
    pub status: FileVersionStatus,
    pub created_at: DateTime<Utc>,
}

// ── Bin (soft-delete) types ────────────────────────────────────────

/// Move a single file version to bin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveVersionToBinRequest {
    pub version_id: Uuid,
}

/// Move ALL versions of a file (identified by blind index) to bin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MoveAllVersionsToBinRequest {
    pub backup_config_id: Uuid,
    pub name_blind_index: Vec<u8>,
}

/// Restore a single file version from bin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreVersionFromBinRequest {
    pub version_id: Uuid,
}

/// List versions currently in bin for a backup config.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListBinVersionsRequest {
    pub backup_config_id: Uuid,
}

/// Response containing binned files (reuses BackedUpFile).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListBinVersionsResponse {
    pub files: Vec<BackedUpFile>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// A version summary with the given number and status.
    fn version(number: u32, status: FileVersionStatus) -> FileVersionSummary {
        FileVersionSummary {
            version_id: Uuid::now_v7(),
            version: number,
            size: 10,
            status,
            created_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, number, 0).unwrap(),
        }
    }

    /// A file with the given versions, in the given order.
    fn file(versions: Vec<FileVersionSummary>) -> BackedUpFile {
        BackedUpFile {
            file_id: Uuid::now_v7(),
            encrypted_name: Vec::new(),
            name_nonce: Vec::new(),
            blind_index: Vec::new(),
            path: "/a.txt".to_string(),
            size: 10,
            file_updated_at: Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
            versions,
        }
    }

    /// The UI used `versions.last()`, which is the OLDEST version when the server
    /// sends newest first. The helper must return the highest version number
    /// whatever the order.
    #[test]
    fn newest_first_input_returns_highest_version() {
        let f = file(vec![
            version(3, FileVersionStatus::VerifiedOnRemoteStorage),
            version(2, FileVersionStatus::UploadCompleted),
            version(1, FileVersionStatus::UploadCompleted),
        ]);
        assert_eq!(f.latest_restorable_version().map(|v| v.version), Some(3));
    }

    /// A newer version that is still uploading (or failed) is skipped: restore
    /// uses the newest version that is actually complete.
    #[test]
    fn incomplete_newer_version_is_skipped() {
        let f = file(vec![
            version(1, FileVersionStatus::UploadCompleted),
            version(2, FileVersionStatus::UploadFailed("network".to_string())),
            version(3, FileVersionStatus::Uploading),
        ]);
        assert_eq!(f.latest_restorable_version().map(|v| v.version), Some(1));
    }

    /// Only an uploading version ⇒ nothing to restore.
    #[test]
    fn uploading_only_returns_none() {
        let f = file(vec![version(1, FileVersionStatus::Uploading)]);
        assert!(f.latest_restorable_version().is_none());
    }

    /// Restorable statuses: completed, verified and back-from-bin. Everything else
    /// (uploading, failed, verify failed, in bin, deleted) is not.
    #[test]
    fn restorable_statuses() {
        assert!(FileVersionStatus::UploadCompleted.is_restorable());
        assert!(FileVersionStatus::VerifiedOnRemoteStorage.is_restorable());
        assert!(FileVersionStatus::Restored.is_restorable());
        assert!(!FileVersionStatus::Uploading.is_restorable());
        assert!(!FileVersionStatus::UploadFailed(String::new()).is_restorable());
        assert!(!FileVersionStatus::VerifiedOnRemoteStorageFailed(String::new()).is_restorable());
        assert!(!FileVersionStatus::MovedToBin.is_restorable());
        assert!(!FileVersionStatus::Deleted.is_restorable());
    }

    /// Every status gets a plain label and none leaks the Debug form or the
    /// failure detail string (UX-COPY-02).
    #[test]
    fn version_status_labels_are_plain_text() {
        assert_eq!(
            display_version_status(&FileVersionStatus::VerifiedOnRemoteStorage),
            "Backed up"
        );
        assert_eq!(
            display_version_status(&FileVersionStatus::Restored),
            "Backed up"
        );
        assert_eq!(
            display_version_status(&FileVersionStatus::MovedToBin),
            "In Bin"
        );
        let failed = FileVersionStatus::UploadFailed("S3 503 SlowDown".into());
        assert_eq!(display_version_status(&failed), "Upload failed");
        assert!(!display_version_status(&failed).contains("503"));
    }
}
