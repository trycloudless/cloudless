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
//! the backup learn the server's latest version number for the file, adopt it as
//! the new `base_version`, and retry exactly once with a new idempotency key.
//! The server keeps enforcing both checks on the retry, nothing is overwritten or
//! removed, and the file is still uploaded as a brand-new version.
//!
//! Servers from 0.4.2 on send a machine-readable `code` and the file's
//! `latest_version` with these conflicts. Older servers send only the message.
//! So the client:
//!
//! 1. classifies by `code` when present, else by the exact message;
//! 2. uses `latest_version` when present, else lists the folder's versions once
//!    per job ([`ServerVersionCache`]).

use std::{collections::HashMap, sync::Arc};

pub use api_types::error::{BASE_VERSION_MISMATCH_MESSAGE, IDEMPOTENCY_KEY_REUSED_MESSAGE};
use api_types::{
    error::{ApiError, ConflictCode},
    remote_file_version::{ListAllVersionsRequest, ListBinVersionsRequest},
};
use chrono::{DateTime, Utc};
use tokio::sync::OnceCell;
use uuid::Uuid;

use crate::{
    applications::backup::{
        api_retry::{ApiRetry, RepeatSafety, api_failure},
        env::BackupEnv,
    },
    model::app_error::AppError,
    ports::api::{ApiClientError, remote_file_version_api_port::RemoteFileVersionApiPort},
};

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
/// A `code` from the server decides on its own: a code that is not one of the
/// two version conflicts (including one this client doesn't know) is never
/// treated as one, whatever the message says. Without a code (older servers)
/// matching is on the exact server message. Both cases share the 409 wire path
/// with unrelated conflicts, and a wrong match would retry something that must
/// not be retried, so anything unrecognised is "not a version conflict".
pub fn classify_version_conflict(error: &ApiClientError) -> Option<VersionConflict> {
    match error {
        ApiClientError::Api(ApiError::Conflict {
            code: Some(code), ..
        }) => match code {
            ConflictCode::IdempotencyKeyReused => Some(VersionConflict::IdempotencyKeyReused),
            ConflictCode::BaseVersionMismatch => Some(VersionConflict::BaseVersionMismatch),
            ConflictCode::Unknown => None,
        },
        ApiClientError::Api(ApiError::Conflict {
            message,
            code: None,
            ..
        }) => match message.as_str() {
            IDEMPOTENCY_KEY_REUSED_MESSAGE => Some(VersionConflict::IdempotencyKeyReused),
            BASE_VERSION_MISMATCH_MESSAGE => Some(VersionConflict::BaseVersionMismatch),
            _ => None,
        },
        _ => None,
    }
}

/// The file's latest version as the server reported it with a version conflict.
///
/// `None` when the error is not a version conflict, when the server is older
/// and didn't send it, or when the server has no version of the file. In all
/// of those cases the caller lists the folder's versions instead, which gives
/// the same answer the old way.
pub fn reported_latest_version(error: &ApiClientError) -> Option<u32> {
    classify_version_conflict(error)?;
    match error {
        ApiClientError::Api(ApiError::Conflict { latest_version, .. }) => *latest_version,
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
///
/// It also carries the job's retry policy for API calls ([`ApiRetry`]), since it
/// is the one value already handed to every file of the job.
#[derive(Clone, Default)]
pub struct ServerVersionCache {
    latest: Arc<OnceCell<Result<LatestVersions, String>>>,
    retry: ApiRetry,
}

impl ServerVersionCache {
    /// Creates an empty cache for one backup job, with the production retry
    /// waits and no cancel (see [`ServerVersionCache::with_retry`]).
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates an empty cache for one backup job whose API calls are retried
    /// with `retry` (the job's waits and cancel token).
    pub(crate) fn with_retry(retry: ApiRetry) -> Self {
        Self {
            latest: Arc::default(),
            retry,
        }
    }

    /// The job's retry policy for API calls.
    pub(crate) fn api_retry(&self) -> &ApiRetry {
        &self.retry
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
                fetch_latest_versions(env, backup_config_id, &self.retry)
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
/// Both are reads, so a network failure is retried with `retry`.
async fn fetch_latest_versions<E: BackupEnv>(
    env: &E,
    backup_config_id: Uuid,
    retry: &ApiRetry,
) -> Result<LatestVersions, AppError> {
    let api = env.remote_file_version_api();
    let live = retry
        .call("list_all_versions", RepeatSafety::Repeatable, || {
            api.list_all_versions(ListAllVersionsRequest { backup_config_id })
        })
        .await
        .map_err(api_failure)?;
    let bin = retry
        .call("list_bin_versions", RepeatSafety::Repeatable, || {
            api.list_bin_versions(ListBinVersionsRequest { backup_config_id })
        })
        .await
        .map_err(api_failure)?;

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
        let conflict = |m: &str| ApiClientError::Api(ApiError::conflict(m));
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

    /// A conflict from a server that sends codes.
    fn coded(code: ConflictCode, message: &str, latest: Option<u32>) -> ApiClientError {
        ApiClientError::Api(ApiError::Conflict {
            message: message.to_string(),
            code: Some(code),
            latest_version: latest,
        })
    }

    /// With a code, the code decides: a known code is classified even if the
    /// message were ever reworded, and an unknown code is never a version
    /// conflict even if the message matches one (a newer server's new kind of
    /// conflict must not be retried).
    #[test]
    fn code_takes_precedence_over_the_message() {
        assert_eq!(
            classify_version_conflict(&coded(
                ConflictCode::BaseVersionMismatch,
                "reworded text",
                None
            )),
            Some(VersionConflict::BaseVersionMismatch)
        );
        assert_eq!(
            classify_version_conflict(&coded(
                ConflictCode::IdempotencyKeyReused,
                "reworded text",
                None
            )),
            Some(VersionConflict::IdempotencyKeyReused)
        );
        assert_eq!(
            classify_version_conflict(&coded(
                ConflictCode::Unknown,
                BASE_VERSION_MISMATCH_MESSAGE,
                Some(3)
            )),
            None
        );
    }

    /// The reported latest version is used only for a version conflict, and is
    /// `None` from an older server (no field), so the caller falls back to
    /// listing versions.
    #[test]
    fn reported_latest_version_only_for_version_conflicts() {
        assert_eq!(
            reported_latest_version(&coded(
                ConflictCode::BaseVersionMismatch,
                BASE_VERSION_MISMATCH_MESSAGE,
                Some(5)
            )),
            Some(5)
        );
        assert_eq!(
            reported_latest_version(&coded(
                ConflictCode::IdempotencyKeyReused,
                IDEMPOTENCY_KEY_REUSED_MESSAGE,
                Some(2)
            )),
            Some(2)
        );
        // Older server: message only.
        assert_eq!(
            reported_latest_version(&ApiClientError::Api(ApiError::conflict(
                BASE_VERSION_MISMATCH_MESSAGE
            ))),
            None
        );
        // Not a version conflict: a number in the body is ignored.
        assert_eq!(
            reported_latest_version(&coded(ConflictCode::Unknown, "other", Some(9))),
            None
        );
        assert_eq!(
            reported_latest_version(&ApiClientError::InvalidUrl("x".into())),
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
