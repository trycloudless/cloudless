use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackupResult {
    ConfigLoaded {
        config_id: Uuid,
        storage_id: Uuid,
    },
    IndexUpdated {
        files_updated: usize,
        files_failed: usize,
    },
    CandidatesFound {
        total_files: usize,
        total_bytes: u64,
    },
    FileStarted {
        file_path: String,
        file_size: u64,
        /// Last version the client observed for this file, `None` if it has
        /// never been backed up before. The server assigns the actual version
        /// once the file version is created — see `ChunkUploaded`/`FileCompleted`
        /// for events that happen after that point.
        base_version: Option<u32>,
    },
    ChunkUploaded {
        file_path: String,
        chunk_index: u32,
        chunk_size: u32,
        uploaded_size: u32,
        deduplicated: bool,
        bytes_uploaded: u64,
        file_size: u64,
    },
    FileCompleted {
        file_path: String,
        total_chunks: u32,
        uploaded_bytes: u64,
        deduplicated_bytes: u64,
    },
    /// A single file failed but the backup job continues with the next file.
    FileFailed {
        file_path: String,
        reason: String,
    },
    Completed {
        total_files: usize,
        total_bytes: u64,
        uploaded_bytes: u64,
        deduplicated_bytes: u64,
    },
    CleanupCompleted {
        files_deleted: usize,
        bytes_freed: u64,
    },
    Failed {
        reason: String,
        file_path: Option<String>,
    },
    /// The user cancelled the backup (D5). The job is stored as `failed` with
    /// [`BACKUP_CANCELLED_MESSAGE`]; files finished before the cancel stay backed up.
    Cancelled {
        /// Files fully backed up before the cancel took effect.
        files_completed: usize,
    },
}

/// `error_message` stored on a backup job the user cancelled. There is no
/// `cancelled` job status (that would need a migration, D9.12), so the UI matches
/// this text to show "Cancelled" instead of "Failed".
pub const BACKUP_CANCELLED_MESSAGE: &str = "Cancelled by user";

/// Start of the `BackupResult::Failed` reason for a backup whose source folder
/// could not be read (missing, unplugged drive, not a folder, no permission, or
/// nothing in it readable). The full reason is this text, the folder path and a
/// plain-words hint; it is shown to the user as is.
pub const SOURCE_FOLDER_UNREADABLE_MESSAGE: &str = "Source folder can't be read";

/// Marker in the reason of a backup (and of its job and file entries) that
/// stopped because the connection to the CloudLess server kept failing after
/// the in-run retries, typically because the phone was locked or went offline.
/// The full reason is this text followed by the network error; the phone UI
/// matches it to show a plain "run the backup again" message.
pub const API_CONNECTION_INTERRUPTED_MESSAGE: &str =
    "The connection to the CloudLess server was interrupted";
