//! The decrypted index body: everything needed to restore a storage's files.
//!
//! Serialised as JSON (then zstd, then split into encrypted parts). Byte strings
//! are standard base64 with padding. Unknown fields are ignored when reading, so
//! a later writer can add optional fields without breaking v1 readers.
//!
//! Names and source folders stay encrypted with the metadata key exactly as the
//! server stores them; the reader decrypts them with `metadata_crypto`.

use api_types::chunk::ChunkStorageMeta;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::error::{RecoveryIndexError, RecoveryIndexResult};

/// The complete index of one storage at one point in time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecoveryIndexBody {
    /// Account the data belongs to.
    pub user_id: Uuid,
    /// Storage record this index describes.
    pub storage_id: Uuid,
    /// Server time the snapshot was taken (orders the slots).
    pub generated_at: DateTime<Utc>,
    /// Versions the server could not export (for example unreadable chunk
    /// metadata, or stuck uploading). Non-zero means the index is incomplete.
    pub skipped_versions: u64,
    pub devices: Vec<IndexDevice>,
    pub configs: Vec<IndexConfig>,
    /// Every chunk referenced by a version, each listed once.
    pub chunks: Vec<IndexChunk>,
    pub versions: Vec<IndexVersion>,
}

/// A device that owns backup configs on this storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDevice {
    pub id: Uuid,
    pub display_name: Option<String>,
    pub platform: String,
}

/// A backup config (one source folder of one device) on this storage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexConfig {
    pub id: Uuid,
    pub device_id: Uuid,
    pub display_name: String,
    /// Source folder path, encrypted with the metadata key.
    #[serde(with = "b64")]
    pub encrypted_source_dir: Vec<u8>,
    #[serde(with = "b64")]
    pub source_dir_nonce: Vec<u8>,
}

/// A chunk object. `storage_meta` is the server's value verbatim (object key and,
/// for chunks written before format v2, the legacy nonce), so the normal restore
/// code reads legacy and v2 chunks unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexChunk {
    /// Chunk id (plaintext SHA-256 for legacy chunks, keyed HMAC for v2).
    #[serde(with = "b64")]
    pub hash: Vec<u8>,
    /// Plaintext size in bytes.
    pub size: u64,
    pub storage_meta: ChunkStorageMeta,
}

/// Whether a version is live or in the bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionState {
    Active,
    Bin,
}

/// One version of one file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexVersion {
    pub id: Uuid,
    pub config_id: Uuid,
    pub device_id: Uuid,
    /// File path relative to the source folder, encrypted with the metadata key.
    #[serde(with = "b64")]
    pub encrypted_name: Vec<u8>,
    #[serde(with = "b64")]
    pub name_nonce: Vec<u8>,
    /// Per-file version number, 1, 2, 3, ...
    pub version: u32,
    /// Plaintext file size in bytes.
    pub size: u64,
    /// The file's modification time on the device when it was backed up.
    pub modified_at: DateTime<Utc>,
    pub state: VersionState,
    /// Indexes into [`RecoveryIndexBody::chunks`], in file order.
    pub chunk_refs: Vec<u32>,
}

impl RecoveryIndexBody {
    /// Checks the references inside the body: every chunk ref points at a listed
    /// chunk, every version's config and device are listed. A reader must not
    /// guess what a dangling reference meant.
    pub fn validate(&self) -> RecoveryIndexResult<()> {
        let chunk_count = self.chunks.len();
        for (position, version) in self.versions.iter().enumerate() {
            if let Some(bad) = version
                .chunk_refs
                .iter()
                .find(|r| usize::try_from(**r).map_or(true, |r| r >= chunk_count))
            {
                return Err(RecoveryIndexError::Inconsistent(format!(
                    "version {position} references chunk {bad} of {chunk_count}"
                )));
            }
            if !self.configs.iter().any(|c| c.id == version.config_id) {
                return Err(RecoveryIndexError::Inconsistent(format!(
                    "version {position} references an unlisted config"
                )));
            }
            if !self.devices.iter().any(|d| d.id == version.device_id) {
                return Err(RecoveryIndexError::Inconsistent(format!(
                    "version {position} references an unlisted device"
                )));
            }
        }
        for (position, config) in self.configs.iter().enumerate() {
            if !self.devices.iter().any(|d| d.id == config.device_id) {
                return Err(RecoveryIndexError::Inconsistent(format!(
                    "config {position} references an unlisted device"
                )));
            }
        }
        Ok(())
    }
}

/// Serde helper: `Vec<u8>` as a standard base64 string with padding.
pub(crate) mod b64 {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer, de::Error};

    /// Writes the bytes as base64.
    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    /// Reads a base64 string. The error does not echo the input.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD
            .decode(text.as_bytes())
            .map_err(|_| D::Error::custom("invalid base64"))
    }
}
