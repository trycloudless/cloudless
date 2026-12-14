//! Repository port for the recovery export (server-free recovery, REC).
//!
//! The repository returns raw rows read from one consistent database snapshot;
//! the application layer (`core::recovery_export::application`) turns them into
//! the API page, checks each version's chunk list and counts what it skips.

use api_types::recovery_export::{RecoveryExportConfig, RecoveryExportDevice};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::core::CoreResult;

/// What page of a storage's export to load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExportPageQuery {
    pub storage_id: Uuid,
    /// Load versions with an id strictly greater than this; `None` = from the start.
    pub cursor: Option<Uuid>,
    /// Page limits, see [`select_page_len`].
    pub max_versions: usize,
    pub max_chunk_refs: usize,
}

impl ExportPageQuery {
    /// The first page (no cursor) also carries devices, configs and the count
    /// of versions stuck uploading.
    pub fn is_first_page(&self) -> bool {
        self.cursor.is_none()
    }
}

/// One exportable file version as stored (status already filtered).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportVersionRow {
    pub id: Uuid,
    pub config_id: Uuid,
    pub device_id: Uuid,
    pub encrypted_name: Vec<u8>,
    pub name_nonce: Vec<u8>,
    pub version: i32,
    pub size: i64,
    pub modified_at: DateTime<Utc>,
    /// True for MovedToBin, false for the active statuses.
    pub in_bin: bool,
    /// Number of `remote_file_version_chunks` rows of this version.
    pub chunk_count: i64,
}

/// One chunk reference of a selected version, joined with its chunk row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportChunkRow {
    pub version_id: Uuid,
    pub chunk_index: i32,
    pub hash: Vec<u8>,
    pub size: i32,
    /// `chunks.storage_meta` as stored; parsed (and checked) by the application.
    pub storage_meta: serde_json::Value,
}

/// Everything one page needs, read from a single snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportPageRows {
    /// First page only.
    pub devices: Vec<RecoveryExportDevice>,
    /// First page only.
    pub configs: Vec<RecoveryExportConfig>,
    /// The selected versions, ascending id.
    pub versions: Vec<ExportVersionRow>,
    /// Chunk references of `versions`, ordered by version id then chunk index.
    /// Only chunks of the same user and storage are joined, so a reference to
    /// any other chunk is missing here (and the application skips the version).
    pub chunks: Vec<ExportChunkRow>,
    /// True when exportable versions exist after the last selected one.
    pub has_more: bool,
    /// First page only: versions left `Uploading` for more than 24 hours.
    pub stale_uploading: u64,
}

#[async_trait]
pub trait RecoveryExportRepo {
    /// Loads one export page of `query.storage_id` for `user_id` from a single
    /// read-only snapshot. NotFound ("storage not found") when the storage does
    /// not exist or belongs to another user; the two cannot be told apart.
    async fn load_export_page(
        &self,
        user_id: Uuid,
        query: ExportPageQuery,
    ) -> CoreResult<ExportPageRows>;

    /// Reads `users.recovery_export_enabled` for the caller.
    async fn get_recovery_export_enabled(&self, user_id: Uuid) -> CoreResult<bool>;

    /// Writes `users.recovery_export_enabled` for the caller.
    async fn set_recovery_export_enabled(&self, user_id: Uuid, enabled: bool) -> CoreResult<()>;
}

/// How many of the leading candidate versions go on one page, given each one's
/// chunk count (candidates in page order).
///
/// Why: a page closes at `max_versions` versions or `max_chunk_refs` chunk
/// references, whichever comes first, and a version is never split across pages,
/// so a client always gets a version together with its whole chunk list. The
/// first version is always taken, even if it alone exceeds `max_chunk_refs`, so a
/// huge version gets a page of its own instead of blocking the export.
pub fn select_page_len(chunk_counts: &[u64], max_versions: usize, max_chunk_refs: usize) -> usize {
    let mut taken = 0usize;
    let mut refs = 0u64;
    let max_refs = u64::try_from(max_chunk_refs).unwrap_or(u64::MAX);
    for &count in chunk_counts.iter().take(max_versions) {
        let next = refs.saturating_add(count);
        if taken > 0 && next > max_refs {
            break;
        }
        refs = next;
        taken += 1;
    }
    taken
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small versions: the page closes at the version limit.
    #[test]
    fn closes_at_the_version_limit() {
        let counts = vec![1u64; 10];
        assert_eq!(select_page_len(&counts, 4, 5000), 4);
    }

    /// Fewer candidates than the limit: all of them fit.
    #[test]
    fn takes_everything_when_it_fits() {
        assert_eq!(select_page_len(&[3, 0, 2], 500, 5000), 3);
        assert_eq!(select_page_len(&[], 500, 5000), 0);
    }

    /// The chunk-ref limit is inclusive: reaching it exactly still fits, one
    /// more reference moves that version to the next page.
    #[test]
    fn closes_at_the_chunk_ref_limit_without_splitting() {
        assert_eq!(select_page_len(&[4, 6], 500, 10), 2, "exactly 10 fits");
        assert_eq!(select_page_len(&[4, 7], 500, 10), 1, "11 does not");
        assert_eq!(select_page_len(&[4, 7, 1], 500, 10), 1, "no skipping ahead");
    }

    /// A version with more chunks than the limit is never dropped: as the first
    /// candidate it gets a page of its own; behind another version it waits for
    /// the next page.
    #[test]
    fn huge_version_gets_its_own_page() {
        assert_eq!(select_page_len(&[12_000, 1], 500, 5000), 1);
        assert_eq!(select_page_len(&[1, 12_000], 500, 5000), 1);
    }

    /// Versions without chunks (empty files) never close a page on their own.
    #[test]
    fn empty_versions_count_only_against_the_version_limit() {
        assert_eq!(select_page_len(&[5000, 0, 0, 1], 500, 5000), 3);
    }

    /// A zero version limit selects nothing (defensive; callers pass 500).
    #[test]
    fn zero_version_limit_selects_nothing() {
        assert_eq!(select_page_len(&[1, 2], 0, 5000), 0);
    }
}
