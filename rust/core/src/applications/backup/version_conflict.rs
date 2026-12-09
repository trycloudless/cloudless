//! Recovery when the local index is behind the server's version history.
//!
//! The `base_version` of a new file version comes from the local index. When the
//! server already holds versions the index doesn't know about (the index was
//! rebuilt, an older copy of it was restored, or an upload was interrupted and the
//! file then changed), the server refuses the create request with one of two
//! conflicts:
//!
//! - the idempotency key was already used with a different request, or
//! - `base_version` does not match the server's latest version of the file.
//!
//! Without help the same request is refused again on every run. This module lets
//! the backup read the server's latest version number for the file once, adopt it
//! as the new `base_version`, and retry exactly once with a new idempotency key.
//! The server keeps enforcing both checks on the retry, nothing is overwritten or
//! removed, and the file is still uploaded as a brand-new version.

use std::{collections::HashMap, sync::Arc};

use api_types::{
    error::ApiError,
    remote_file_version::{ListAllVersionsRequest, ListBinVersionsRequest},
};
use chrono::{DateTime, Utc};
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::{
    applications::backup::env::BackupEnv,
    model::app_error::AppError,
    ports::api::{ApiClientError, remote_file_version_api_port::RemoteFileVersionApiPort},
};

/// Server message for an idempotency key reused with a different request body.
/// Mirrors the text the server sends with its 409 for file-version creation.
pub const IDEMPOTENCY_KEY_REUSED_MESSAGE: &str =
    "idempotency key was already used with a different request";

/// Server message for a `base_version` that is not the file's latest version.
/// Mirrors the text the server sends with its 409 for file-version creation.
pub const BASE_VERSION_MISMATCH_MESSAGE: &str =
    "base_version does not match the current server version for this file";

/// Shown for a file whose version history still doesn't line up after the one retry.
pub const UNRESOLVED_VERSION_CONFLICT_MESSAGE: &str = "This file was not backed up: the server's versions of it don't match this computer's records, even after checking the server. Its existing backups are unchanged.";

/// The two create conflicts that mean "the local index is behind the server".
///
/// Every other conflict (a retired device, a plan limit, anything new) is not a
/// version mismatch, so it must reach the user unchanged and is never retried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionConflict {
    /// The deterministic key for this `base_version` was used for a different body.
    IdempotencyKeyReused,
    /// The server's latest version of the file is not the `base_version` sent.
    BaseVersionMismatch,
}

/// Returns which version conflict an API error is, or `None` for any other error.
///
/// Matching is on the exact server message: both cases share the 409 wire path
/// with unrelated conflicts, and a wrong match would retry something that must not
/// be retried, so unknown text is treated as "not a version conflict".
pub fn classify_version_conflict(error: &ApiClientError) -> Option<VersionConflict> {
    match error {
        ApiClientError::Api(ApiError::Conflict { message }) => match message.as_str() {
            IDEMPOTENCY_KEY_REUSED_MESSAGE => Some(VersionConflict::IdempotencyKeyReused),
            BASE_VERSION_MISMATCH_MESSAGE => Some(VersionConflict::BaseVersionMismatch),
            _ => None,
        },
        _ => None,
    }
}

/// Idempotency key for the single retry with an adopted `base_version`.
///
/// It uses a prefix the normal key never uses, so it can't collide with a key an
/// earlier run sent for the same file. Like the normal key it is deterministic (in
/// the adopted version and the file's size and modification time), so the same
/// request sent twice is recognised by the server as one. A later run that finds
/// the server further ahead adopts the newer number and so gets a new key.
pub fn adopted_version_idempotency_key(
    backup_config_id: Uuid,
    name_blind_index: &[u8],
    adopted_base_version: Option<u32>,
    size: i64,
    mtime: DateTime<Utc>,
) -> Uuid {
    let name = format!(
        "fv-adopt:{}:{}:{:?}:{}:{}",
        backup_config_id,
        hex::encode(name_blind_index),
        adopted_base_version,
        size,
        mtime.timestamp_nanos_opt().unwrap_or(mtime.timestamp()),
    );
    Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes())
}

/// Highest version number per file that the server lists for one backup folder.
type LatestVersions = HashMap<Vec<u8>, u32>;

/// Latest server version of every file in the folder, read at most once per job.
///
/// A folder can hold tens of thousands of files, so the list is fetched only when
/// the first version conflict of the job happens and then shared by every later
/// conflict of the same job. A failed fetch is remembered as well: the job doesn't
/// retry the listing for each file, and those files fail with the reason.
///
/// Cloning shares the same cache.
#[derive(Clone, Default)]
pub struct ServerVersionCache {
    latest: Arc<OnceCell<Result<LatestVersions, String>>>,
}

impl ServerVersionCache {
    /// Creates an empty cache for one backup job.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the server's latest version of one file, `None` when it lists none.
    ///
    /// Both live versions and versions in the bin are counted: a version in the
    /// bin still holds its number on the server, so adopting a lower number would
    /// only be refused again. Versions that were permanently deleted are not
    /// listed by any endpoint; a file whose newest versions are all deleted keeps
    /// conflicting and fails with [`UNRESOLVED_VERSION_CONFLICT_MESSAGE`].
    pub async fn latest_version<E: BackupEnv>(
        &self,
        env: &E,
        backup_config_id: Uuid,
        name_blind_index: &[u8],
    ) -> Result<Option<u32>, AppError> {
        let latest = self
            .latest
            .get_or_init(|| async {
                fetch_latest_versions(env, backup_config_id)
                    .await
                    .map_err(|e| e.to_string())
            })
            .await;
        match latest {
            Ok(map) => Ok(map.get(name_blind_index).copied()),
            Err(reason) => Err(AppError::Network {
                message: format!(
                    "Could not read this folder's versions from the server to resolve a version conflict: {reason}"
                ),
                source: None,
            }),
        }
    }
}

/// Reads live and bin versions of a folder and keeps the highest number per file.
async fn fetch_latest_versions<E: BackupEnv>(
    env: &E,
    backup_config_id: Uuid,
) -> Result<LatestVersions, AppError> {
    let api = env.remote_file_version_api();
    let live = api
        .list_all_versions(ListAllVersionsRequest { backup_config_id })
        .await?;
    let bin = api
        .list_bin_versions(ListBinVersionsRequest { backup_config_id })
        .await?;

    let mut latest = LatestVersions::new();
    let mut record = |blind_index: &[u8], version: u32| {
        let entry = latest.entry(blind_index.to_vec()).or_insert(version);
        if version > *entry {
            *entry = version;
        }
    };
    for v in &live.versions {
        record(&v.name_blind_index, v.version);
    }
    for file in &bin.files {
        for v in &file.versions {
            record(&file.blind_index, v.version);
        }
    }
    tracing::info!(
        backup_config_id = %backup_config_id,
        files = latest.len(),
        "Read the server's latest file versions to resolve a version conflict"
    );
    Ok(latest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    /// Only the two exact version-conflict messages are recognised; a retired
    /// device, a plan limit or any other error must never be retried.
    #[test]
    fn only_the_two_version_conflicts_are_recognised() {
        let conflict = |m: &str| {
            ApiClientError::Api(ApiError::Conflict {
                message: m.to_string(),
            })
        };
        assert_eq!(
            classify_version_conflict(&conflict(IDEMPOTENCY_KEY_REUSED_MESSAGE)),
            Some(VersionConflict::IdempotencyKeyReused)
        );
        assert_eq!(
            classify_version_conflict(&conflict(BASE_VERSION_MISMATCH_MESSAGE)),
            Some(VersionConflict::BaseVersionMismatch)
        );
        assert_eq!(
            classify_version_conflict(&conflict(api_types::local_device::RETIRED_DEVICE_MESSAGE)),
            None
        );
        assert_eq!(classify_version_conflict(&conflict("something else")), None);
        assert_eq!(
            classify_version_conflict(&ApiClientError::InvalidUrl("x".into())),
            None
        );
    }

    /// The retry key never equals the normal key for any base version, and it is
    /// stable for the same inputs (so a crash after the retry replays, not duplicates).
    #[test]
    fn adopted_key_is_stable_and_distinct_from_earlier_keys() {
        let config = Uuid::now_v7();
        let blind = [7u8; 32];
        let mtime = Utc.with_ymd_and_hms(2026, 3, 1, 10, 0, 0).unwrap();

        let a = adopted_version_idempotency_key(config, &blind, Some(4), 100, mtime);
        let b = adopted_version_idempotency_key(config, &blind, Some(4), 100, mtime);
        assert_eq!(a, b, "same inputs must give the same key");

        // A different adopted base, size or mtime is a different request.
        assert_ne!(
            a,
            adopted_version_idempotency_key(config, &blind, Some(5), 100, mtime)
        );
        assert_ne!(
            a,
            adopted_version_idempotency_key(config, &blind, Some(4), 101, mtime)
        );
        assert_ne!(
            a,
            adopted_version_idempotency_key(
                config,
                &blind,
                Some(4),
                100,
                mtime + chrono::Duration::seconds(1)
            )
        );
    }
}
