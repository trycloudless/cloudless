//! Recovery export use cases.
//!
//! `export_page` is deliberately not gated by plan, capabilities (decision D3:
//! every plan gets server-free recovery) or the account's
//! `recovery_export_enabled` setting (the client reads the setting and decides).

use std::collections::HashMap;

use api_types::{
    chunk::ChunkStorageMeta,
    recovery_export::{
        GetRecoveryExportSettingsResponse, RECOVERY_EXPORT_MAX_CHUNK_REFS_PER_PAGE,
        RECOVERY_EXPORT_MAX_VERSIONS_PER_PAGE, RecoveryExportChunk, RecoveryExportPageRequest,
        RecoveryExportPageResponse, RecoveryExportVersion, RecoveryExportVersionState,
        UpdateRecoveryExportSettingsRequest,
    },
};
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::core::{
    CoreError, CoreResult,
    ports::recovery_export::{
        ExportChunkRow, ExportPageQuery, ExportPageRows, ExportVersionRow, RecoveryExportRepo,
    },
    recovery_export::env::RecoveryExportEnv,
};

/// Returns one page of the recovery export of `request.storage_id`.
///
/// The repository reads the page from one snapshot; this function checks every
/// version's chunk list and leaves out (and counts) any version it cannot export
/// exactly. A version with a missing or unreadable chunk is never exported with
/// a placeholder: a recovery tool would then fail or write wrong data later,
/// with no server left to ask.
pub async fn export_page<E: RecoveryExportEnv>(
    env: E,
    user_id: Uuid,
    request: RecoveryExportPageRequest,
) -> CoreResult<RecoveryExportPageResponse> {
    let generated_at = Utc::now();
    let query = ExportPageQuery {
        storage_id: request.storage_id,
        cursor: request.cursor,
        max_versions: RECOVERY_EXPORT_MAX_VERSIONS_PER_PAGE,
        max_chunk_refs: RECOVERY_EXPORT_MAX_CHUNK_REFS_PER_PAGE,
    };
    let rows = env
        .recovery_export_repo()
        .load_export_page(user_id, query)
        .await?;
    assemble_page(user_id, request.storage_id, generated_at, rows)
}

/// Reads the caller's recovery export setting.
pub async fn get_settings<E: RecoveryExportEnv>(
    env: E,
    user_id: Uuid,
) -> CoreResult<GetRecoveryExportSettingsResponse> {
    let enabled = env
        .recovery_export_repo()
        .get_recovery_export_enabled(user_id)
        .await?;
    Ok(GetRecoveryExportSettingsResponse { enabled })
}

/// Turns the caller's recovery export on or off. Turning it off only tells the
/// app to stop writing; nothing is deleted from storage by the server.
pub async fn update_settings<E: RecoveryExportEnv>(
    env: E,
    user_id: Uuid,
    request: UpdateRecoveryExportSettingsRequest,
) -> CoreResult<()> {
    env.recovery_export_repo()
        .set_recovery_export_enabled(user_id, request.enabled)
        .await
}

/// Why a version was left out of the export. Logged by name only (ids, never
/// names, keys or metadata contents).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SkipReason {
    /// Fewer chunk rows joined than the version references (a chunk of another
    /// storage or user, or a row gone).
    MissingChunks,
    /// Chunk indexes are not exactly 0, 1, 2, ...
    ChunkIndexGap,
    /// `chunks.storage_meta` does not deserialize.
    UnreadableStorageMeta,
    /// A stored number is out of range for the export (negative size, ...).
    OutOfRange,
}

impl SkipReason {
    /// Stable label for logs.
    fn as_str(self) -> &'static str {
        match self {
            SkipReason::MissingChunks => "missing_chunks",
            SkipReason::ChunkIndexGap => "chunk_index_gap",
            SkipReason::UnreadableStorageMeta => "unreadable_storage_meta",
            SkipReason::OutOfRange => "out_of_range",
        }
    }
}

/// Builds the API page from the repository rows.
///
/// `next_cursor` is the id of the last selected version, skipped or not, so a
/// skipped version is never fetched again and never stalls paging.
fn assemble_page(
    user_id: Uuid,
    storage_id: Uuid,
    generated_at: DateTime<Utc>,
    rows: ExportPageRows,
) -> CoreResult<RecoveryExportPageResponse> {
    let ExportPageRows {
        devices,
        configs,
        versions: version_rows,
        chunks,
        has_more,
        stale_uploading,
    } = rows;

    // Paging must always move forward: "more" with nothing selected would end
    // the client's loop early and silently drop the rest.
    if has_more && version_rows.is_empty() {
        return Err(CoreError::internal(
            "recovery export page selected no version but more remain",
        ));
    }
    let next_cursor = if has_more {
        version_rows.last().map(|v| v.id)
    } else {
        None
    };

    let mut chunks_by_version: HashMap<Uuid, Vec<ExportChunkRow>> = HashMap::new();
    for chunk in chunks {
        chunks_by_version
            .entry(chunk.version_id)
            .or_default()
            .push(chunk);
    }

    let mut skipped_versions = stale_uploading;
    let mut versions = Vec::with_capacity(version_rows.len());
    for row in version_rows {
        let id = row.id;
        let version_chunks = chunks_by_version.remove(&id).unwrap_or_default();
        match build_version(row, version_chunks) {
            Ok(version) => versions.push(version),
            Err(reason) => {
                tracing::warn!(
                    %user_id,
                    %storage_id,
                    version_id = %id,
                    reason = reason.as_str(),
                    "Recovery export left out a version it cannot export exactly"
                );
                skipped_versions = skipped_versions.saturating_add(1);
            }
        }
    }

    Ok(RecoveryExportPageResponse {
        generated_at,
        devices,
        configs,
        versions,
        skipped_versions,
        next_cursor,
    })
}

/// Turns one version row and its chunk rows (ordered by chunk index) into the
/// API version, or says why it cannot be exported exactly.
fn build_version(
    row: ExportVersionRow,
    chunks: Vec<ExportChunkRow>,
) -> Result<RecoveryExportVersion, SkipReason> {
    let expected = usize::try_from(row.chunk_count).map_err(|_| SkipReason::OutOfRange)?;
    if chunks.len() != expected {
        return Err(SkipReason::MissingChunks);
    }

    let mut out = Vec::with_capacity(chunks.len());
    for (position, chunk) in chunks.into_iter().enumerate() {
        if usize::try_from(chunk.chunk_index).ok() != Some(position) {
            return Err(SkipReason::ChunkIndexGap);
        }
        let storage_meta: ChunkStorageMeta = serde_json::from_value(chunk.storage_meta)
            .map_err(|_| SkipReason::UnreadableStorageMeta)?;
        out.push(RecoveryExportChunk {
            hash: chunk.hash,
            size: u64::try_from(chunk.size).map_err(|_| SkipReason::OutOfRange)?,
            storage_meta,
        });
    }

    Ok(RecoveryExportVersion {
        id: row.id,
        config_id: row.config_id,
        device_id: row.device_id,
        encrypted_name: row.encrypted_name,
        name_nonce: row.name_nonce,
        version: u32::try_from(row.version).map_err(|_| SkipReason::OutOfRange)?,
        size: u64::try_from(row.size).map_err(|_| SkipReason::OutOfRange)?,
        modified_at: row.modified_at,
        state: if row.in_bin {
            RecoveryExportVersionState::Bin
        } else {
            RecoveryExportVersionState::Active
        },
        chunks: out,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::{
        chunk::ChunkObjectStoreMeta,
        recovery_export::{RecoveryExportConfig, RecoveryExportDevice},
    };
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    // ---------------------------------------------------------------------------
    // Fake repo: hands back canned rows and records what it was asked for, so the
    // tests can check what the application forwards (user, storage, cursor,
    // limits) and how it turns rows into a page.
    // ---------------------------------------------------------------------------

    #[derive(Default)]
    struct Calls {
        load: Option<(Uuid, ExportPageQuery)>,
        set_enabled: Option<(Uuid, bool)>,
        get_enabled: Option<Uuid>,
    }

    #[derive(Clone)]
    struct FakeRepo {
        page: Arc<Mutex<Option<CoreResult<ExportPageRows>>>>,
        enabled: bool,
        calls: Arc<Mutex<Calls>>,
    }

    #[async_trait]
    impl RecoveryExportRepo for FakeRepo {
        async fn load_export_page(
            &self,
            user_id: Uuid,
            query: ExportPageQuery,
        ) -> CoreResult<ExportPageRows> {
            self.calls.lock().unwrap().load = Some((user_id, query));
            self.page
                .lock()
                .unwrap()
                .take()
                .expect("test set up a page")
        }

        async fn get_recovery_export_enabled(&self, user_id: Uuid) -> CoreResult<bool> {
            self.calls.lock().unwrap().get_enabled = Some(user_id);
            Ok(self.enabled)
        }

        async fn set_recovery_export_enabled(
            &self,
            user_id: Uuid,
            enabled: bool,
        ) -> CoreResult<()> {
            self.calls.lock().unwrap().set_enabled = Some((user_id, enabled));
            Ok(())
        }
    }

    #[derive(Clone)]
    struct FakeEnv {
        repo: FakeRepo,
    }

    impl RecoveryExportEnv for FakeEnv {
        type Repo = FakeRepo;
        fn recovery_export_repo(&self) -> &Self::Repo {
            &self.repo
        }
    }

    /// Env whose repo answers `load_export_page` with `page`.
    fn env_with(page: CoreResult<ExportPageRows>) -> FakeEnv {
        FakeEnv {
            repo: FakeRepo {
                page: Arc::new(Mutex::new(Some(page))),
                enabled: true,
                calls: Arc::new(Mutex::new(Calls::default())),
            },
        }
    }

    /// A readable v2-style storage_meta value, as the backup writes it.
    fn good_meta(key: &str) -> serde_json::Value {
        serde_json::to_value(ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
            key: key.to_string(),
            hash: "00".to_string(),
            encryption: None,
        }))
        .expect("serialises")
    }

    /// An active version row with `chunk_count` chunks.
    fn version_row(chunk_count: i64) -> ExportVersionRow {
        ExportVersionRow {
            id: Uuid::now_v7(),
            config_id: Uuid::now_v7(),
            device_id: Uuid::now_v7(),
            encrypted_name: vec![1, 2, 3],
            name_nonce: vec![4; 12],
            version: 1,
            size: 100,
            modified_at: Utc::now(),
            in_bin: false,
            chunk_count,
        }
    }

    /// Chunk rows 0..n for `version_id`, all readable.
    fn chunk_rows(version_id: Uuid, n: i32) -> Vec<ExportChunkRow> {
        (0..n)
            .map(|i| ExportChunkRow {
                version_id,
                chunk_index: i,
                hash: vec![i as u8; 32],
                size: 10 + i,
                storage_meta: good_meta(&format!("u/{i}")),
            })
            .collect()
    }

    /// The application forwards the caller, storage and cursor unchanged and asks
    /// for the documented page limits (500 versions / 5000 chunk refs).
    #[tokio::test]
    async fn forwards_user_storage_cursor_and_limits() {
        let env = env_with(Ok(ExportPageRows::default()));
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let cursor = Uuid::now_v7();
        export_page(
            env.clone(),
            user_id,
            RecoveryExportPageRequest {
                storage_id,
                cursor: Some(cursor),
            },
        )
        .await
        .expect("page");

        let calls = env.repo.calls.lock().unwrap();
        let (seen_user, query) = calls.load.expect("repo called");
        assert_eq!(seen_user, user_id);
        assert_eq!(query.storage_id, storage_id);
        assert_eq!(query.cursor, Some(cursor));
        assert_eq!(query.max_versions, 500);
        assert_eq!(query.max_chunk_refs, 5000);
    }

    /// A storage the repo cannot find for this user (unknown or someone else's)
    /// stays NotFound, so the route answers 404, never 500.
    #[tokio::test]
    async fn storage_not_found_passes_through() {
        let env = env_with(Err(CoreError::not_found("storage not found")));
        let err = export_page(
            env,
            Uuid::now_v7(),
            RecoveryExportPageRequest {
                storage_id: Uuid::now_v7(),
                cursor: None,
            },
        )
        .await
        .expect_err("must fail");
        assert!(matches!(err, CoreError::NotFound { .. }), "got {err:?}");
    }

    /// A good version comes out with its chunks in order and every field copied
    /// as stored, including storage_meta verbatim; bin rows get state "bin".
    #[test]
    fn exports_versions_with_inline_chunks() {
        let active = version_row(2);
        let mut binned = version_row(0);
        binned.in_bin = true;
        binned.version = 7;
        let mut chunks = chunk_rows(active.id, 2);
        chunks[1].storage_meta = good_meta("u/legacy-key");

        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                versions: vec![active.clone(), binned.clone()],
                chunks,
                ..Default::default()
            },
        )
        .expect("page");

        assert_eq!(page.skipped_versions, 0);
        assert_eq!(page.next_cursor, None, "last page");
        assert_eq!(page.versions.len(), 2);
        let v = &page.versions[0];
        assert_eq!(v.id, active.id);
        assert_eq!(v.config_id, active.config_id);
        assert_eq!(v.device_id, active.device_id);
        assert_eq!(v.encrypted_name, active.encrypted_name);
        assert_eq!(v.name_nonce, active.name_nonce);
        assert_eq!(v.size, 100);
        assert_eq!(v.modified_at, active.modified_at);
        assert_eq!(v.state, RecoveryExportVersionState::Active);
        assert_eq!(v.chunks.len(), 2);
        assert_eq!(v.chunks[0].hash, vec![0u8; 32]);
        assert_eq!(v.chunks[1].size, 11);
        assert_eq!(
            serde_json::to_value(&v.chunks[1].storage_meta).expect("ser"),
            good_meta("u/legacy-key")
        );
        assert_eq!(page.versions[1].state, RecoveryExportVersionState::Bin);
        assert_eq!(page.versions[1].version, 7);
        assert!(page.versions[1].chunks.is_empty(), "empty file");
    }

    /// An unreadable storage_meta never turns into a placeholder chunk: the whole
    /// version is left out and counted, and the other versions are unaffected.
    #[test]
    fn unreadable_storage_meta_is_counted_not_exported() {
        let bad = version_row(2);
        let good = version_row(1);
        let mut chunks = chunk_rows(bad.id, 2);
        chunks[1].storage_meta = serde_json::json!({"Unknown": {"x": 1}});
        chunks.extend(chunk_rows(good.id, 1));

        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                versions: vec![bad, good.clone()],
                chunks,
                ..Default::default()
            },
        )
        .expect("page");

        assert_eq!(page.skipped_versions, 1);
        assert_eq!(page.versions.len(), 1);
        assert_eq!(page.versions[0].id, good.id);
    }

    /// A version whose chunk rows do not add up (fewer than referenced, or a gap
    /// in the indexes) is left out and counted: restoring it would give a file
    /// with a hole.
    #[test]
    fn incomplete_chunk_lists_are_counted_not_exported() {
        let short = version_row(3);
        let gap = version_row(2);
        let mut chunks = chunk_rows(short.id, 2); // 2 of 3
        let mut gap_chunks = chunk_rows(gap.id, 2);
        gap_chunks[1].chunk_index = 5; // 0, 5
        chunks.extend(gap_chunks);

        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                versions: vec![short, gap],
                chunks,
                ..Default::default()
            },
        )
        .expect("page");

        assert_eq!(page.skipped_versions, 2);
        assert!(page.versions.is_empty());
    }

    /// Out-of-range stored numbers (here a negative chunk size) skip the version
    /// instead of wrapping around into a huge size.
    #[test]
    fn negative_numbers_are_counted_not_exported() {
        let v = version_row(1);
        let mut chunks = chunk_rows(v.id, 1);
        chunks[0].size = -1;
        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                versions: vec![v],
                chunks,
                ..Default::default()
            },
        )
        .expect("page");
        assert_eq!(page.skipped_versions, 1);
        assert!(page.versions.is_empty());
    }

    /// When more versions remain, next_cursor is the last selected version's id,
    /// even when that version was skipped, so paging always moves forward.
    #[test]
    fn next_cursor_is_the_last_selected_version_even_if_skipped() {
        let first = version_row(0);
        let last_bad = version_row(1); // no chunk rows -> skipped
        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                versions: vec![first, last_bad.clone()],
                has_more: true,
                ..Default::default()
            },
        )
        .expect("page");
        assert_eq!(page.next_cursor, Some(last_bad.id));
        assert_eq!(page.skipped_versions, 1);
    }

    /// "More remain" with no selected version would end paging early; it fails
    /// loudly instead.
    #[test]
    fn more_without_progress_is_an_error() {
        let err = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            Utc::now(),
            ExportPageRows {
                has_more: true,
                ..Default::default()
            },
        )
        .expect_err("must fail");
        assert!(matches!(err, CoreError::Internal { .. }), "got {err:?}");
    }

    /// Devices, configs and the stuck-uploading count from the repo are passed
    /// through; the stuck count is added to skipped_versions; generated_at is the
    /// request time.
    #[test]
    fn first_page_extras_and_stale_count_pass_through() {
        let device = RecoveryExportDevice {
            id: Uuid::now_v7(),
            display_name: None,
            platform: "linux".into(),
        };
        let config = RecoveryExportConfig {
            id: Uuid::now_v7(),
            device_id: device.id,
            display_name: "Docs".into(),
            encrypted_source_dir: vec![1],
            source_dir_nonce: vec![2],
        };
        let at = Utc::now();
        let page = assemble_page(
            Uuid::now_v7(),
            Uuid::now_v7(),
            at,
            ExportPageRows {
                devices: vec![device.clone()],
                configs: vec![config.clone()],
                stale_uploading: 3,
                ..Default::default()
            },
        )
        .expect("page");
        assert_eq!(page.generated_at, at);
        assert_eq!(page.devices, vec![device]);
        assert_eq!(page.configs, vec![config]);
        assert_eq!(page.skipped_versions, 3);
    }

    /// The settings use cases read and write the caller's own flag.
    #[tokio::test]
    async fn settings_read_and_write_the_callers_flag() {
        let env = env_with(Ok(ExportPageRows::default()));
        let user_id = Uuid::now_v7();
        let got = get_settings(env.clone(), user_id).await.expect("get");
        assert!(got.enabled);
        update_settings(
            env.clone(),
            user_id,
            UpdateRecoveryExportSettingsRequest { enabled: false },
        )
        .await
        .expect("update");
        let calls = env.repo.calls.lock().unwrap();
        assert_eq!(calls.get_enabled, Some(user_id));
        assert_eq!(calls.set_enabled, Some((user_id, false)));
    }
}
