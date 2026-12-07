use std::collections::HashMap;

use api_types::{
    chunk::ChunkStorageMeta,
    gc::{
        ConfirmChunkDeletionsRequest, ConfirmChunkDeletionsResponse, GcCollectResponse,
        GcRunDetailResponse, GetGcRunDetailRequest, GetRetentionSettingsResponse,
        ListGcRunsRequest, ListGcRunsResponse, OrphanedChunkInfo, UpdateRetentionSettingsRequest,
    },
    remote_storage::{GetRemoteStorageRequest, RemoteStorageConfig},
};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    adapters::aes_gcm_encryptor::AesGcmEncryptor,
    applications::{
        gc::env::GcEnv,
        restore::storage_factory::{StorageLayout, create_storage_port},
    },
    domain::dek::Dek,
    model::{
        app_error::AppError,
        base::{AppResult, EncryptedData},
        file::ObjectKey,
    },
    ports::{
        Encryptor,
        api::{gc_api_port::GcApiPort, remote_storage_api_port::RemoteStorageApiPort},
        storage::StoragePort,
    },
};

/// Summary of a completed GC run, returned to the caller.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct GcSummary {
    pub gc_run_id: Uuid,
    pub versions_deleted: u64,
    pub chunks_deleted: u64,
    pub storage_freed_bytes: i64,
}

/// Run garbage collection: server collect -> client S3 delete -> server confirm.
///
/// The server identifies expired bin versions and orphaned chunks. The client
/// then deletes orphaned chunks from S3 (since the server cannot access encrypted
/// storage credentials), and confirms the deletions back to the server.
///
/// The confirm always happens once collect succeeded, because it is what closes
/// the run on the server. A storage that can't be fetched, decrypted or opened is
/// skipped (its chunks are retried next run), and after the confirm `run_gc`
/// returns an error naming it, so the problem is never silent.
pub async fn run_gc<E: GcEnv>(env: &E, dek: &Dek) -> AppResult<GcSummary> {
    // ── Phase A: Server marks expired versions as Deleted, returns orphaned chunks ──
    info!("Starting GC: calling server collect");
    let collect_response: GcCollectResponse = env.gc_api().collect().await?;
    let gc_run_id = collect_response.gc_run_id;
    let versions_deleted = collect_response.versions_deleted;

    info!(
        gc_run_id = %gc_run_id,
        versions_deleted = versions_deleted,
        orphaned_chunks = collect_response.orphaned_chunks.len(),
        "GC collect complete"
    );

    if collect_response.orphaned_chunks.is_empty() {
        // Nothing to delete from storage, but the server still holds this run as
        // "running" until it is confirmed. An empty confirm marks it completed.
        let confirm_response = confirm_gc_run(env, gc_run_id, versions_deleted, Vec::new()).await?;
        info!(
            gc_run_id = %gc_run_id,
            versions_deleted = versions_deleted,
            "GC complete: no orphaned chunks"
        );
        return Ok(GcSummary {
            gc_run_id,
            versions_deleted,
            chunks_deleted: confirm_response.chunks_deleted,
            storage_freed_bytes: confirm_response.storage_freed_bytes,
        });
    }

    // ── Phase B: Client deletes orphaned chunks from storage ───────
    // Group chunks by storage_id so we build one storage adapter per remote storage.
    let mut chunks_by_storage: HashMap<Uuid, Vec<&OrphanedChunkInfo>> = HashMap::new();
    for chunk in &collect_response.orphaned_chunks {
        chunks_by_storage
            .entry(chunk.storage_id)
            .or_default()
            .push(chunk);
    }

    let mut successfully_deleted: Vec<Uuid> = Vec::new();
    // Storages that could not be fetched, decrypted or opened. Their chunks are
    // skipped (not confirmed, so collected again next run), but the run must still
    // be confirmed below or it stays "running" on the server forever.
    let mut storage_failures: Vec<StorageFailure> = Vec::new();

    for (storage_id, chunks) in &chunks_by_storage {
        let storage = match open_gc_storage(env, dek, *storage_id).await {
            Ok(storage) => storage,
            Err(e) => {
                error!(
                    gc_run_id = %gc_run_id,
                    storage_id = %storage_id,
                    chunks = chunks.len(),
                    error = %e,
                    "Could not open storage for GC; its orphaned chunks are kept for the next run"
                );
                storage_failures.push(StorageFailure {
                    storage_id: *storage_id,
                    chunks: chunks.len(),
                    error: e,
                });
                continue;
            }
        };

        for chunk in chunks {
            let object_key = match &chunk.storage_meta {
                ChunkStorageMeta::ObjectStore(s3_meta) => ObjectKey::new(s3_meta.key.clone()),
            };

            match storage.delete(&object_key).await {
                Ok(()) => {
                    info!(chunk_id = %chunk.chunk_id, "Deleted orphaned chunk from storage");
                    successfully_deleted.push(chunk.chunk_id);
                }
                Err(e) => {
                    // Log but continue — failed chunks will be retried on next GC run
                    warn!(
                        chunk_id = %chunk.chunk_id,
                        error = %e,
                        "Failed to delete orphaned chunk from storage, will retry next GC"
                    );
                }
            }
        }
    }

    // ── Phase C: Confirm deletions with server ────────────────────
    // Always confirm, even when every storage delete failed: the server only marks
    // the run completed on confirm. Chunks not listed here keep their rows and are
    // returned again by the next GC run's collect.
    info!(
        count = successfully_deleted.len(),
        "Confirming chunk deletions with server"
    );
    let confirm_response =
        confirm_gc_run(env, gc_run_id, versions_deleted, successfully_deleted).await?;

    let failed_count = (collect_response.orphaned_chunks.len() as u64)
        .saturating_sub(confirm_response.chunks_deleted);
    if failed_count > 0 {
        error!(
            failed = failed_count,
            "Some orphaned chunks could not be deleted from storage"
        );
    }

    info!(
        gc_run_id = %gc_run_id,
        versions_deleted = versions_deleted,
        chunks_deleted = confirm_response.chunks_deleted,
        storage_freed_bytes = confirm_response.storage_freed_bytes,
        "GC complete"
    );

    // The run is recorded, but a storage that could not be opened is a failure the
    // user must see (e.g. a disconnected drive or an expired sign-in), not a success.
    if let Some(error) =
        storage_failures_error(gc_run_id, confirm_response.chunks_deleted, storage_failures)
    {
        return Err(error);
    }

    Ok(GcSummary {
        gc_run_id,
        versions_deleted,
        chunks_deleted: confirm_response.chunks_deleted,
        storage_freed_bytes: confirm_response.storage_freed_bytes,
    })
}

/// A storage GC could not use this run, with how many orphaned chunks it held.
#[derive(Debug)]
struct StorageFailure {
    storage_id: Uuid,
    chunks: usize,
    error: AppError,
}

/// Fetch one storage's encrypted config from the server, decrypt it with the DEK
/// and open a storage adapter for chunk deletes. Every step can fail (server
/// unreachable, wrong key, missing or unmounted local folder, expired sign-in);
/// the error is returned so `run_gc` can skip this storage and still close the run.
async fn open_gc_storage<E: GcEnv>(
    env: &E,
    dek: &Dek,
    storage_id: Uuid,
) -> AppResult<Box<dyn StoragePort>> {
    let storage_response = env
        .remote_storage_api()
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await?;
    let encrypted_data: EncryptedData = storage_response.storage.config.try_into()?;
    let decrypted_config = AesGcmEncryptor::new(dek)?.decrypt(&encrypted_data)?;
    let storage_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;
    create_storage_port(&storage_config, storage_id, StorageLayout::BackupChunks).await
}

/// Turn the storages GC could not open into one error, or `None` if there were
/// none. The message names the run, what was deleted, and each failed storage
/// with its chunk count and cause. The first failure's error kind is kept (via
/// [`prepend_error_context`]) so, for example, an expired Google Drive sign-in
/// still reaches the app as `AuthTokenExpired` and prompts a reconnect.
fn storage_failures_error(
    gc_run_id: Uuid,
    chunks_deleted: u64,
    failures: Vec<StorageFailure>,
) -> Option<AppError> {
    let mut failures = failures.into_iter();
    let first = failures.next()?;
    let mut details = vec![format!(
        "storage {} ({} chunks)",
        first.storage_id, first.chunks
    )];
    for failure in failures {
        details.push(format!(
            "storage {} ({} chunks): {}",
            failure.storage_id, failure.chunks, failure.error
        ));
    }
    let context = format!(
        "GC run {gc_run_id} finished and deleted {chunks_deleted} orphaned chunks, but \
         {count} storage(s) could not be opened, so their chunks were not deleted and \
         will be retried next run: {list}.",
        count = details.len(),
        list = details.join("; "),
    );
    Some(prepend_error_context(first.error, &context))
}

/// Tell the server which chunks this run deleted from storage, which also marks
/// the GC run completed (an empty `chunk_ids` list is valid and only closes the run).
///
/// If the call fails, the run stays "running" on the server and nothing this run
/// did is recorded there, so it must not be reported as a clean success. The error
/// is logged and returned with the run id, the number of expired versions the
/// server already deleted during collect, and the number of chunks removed from
/// storage, so that outcome is not lost. Chunks removed from storage but not
/// confirmed are returned again by the next collect; deleting them again is harmless.
async fn confirm_gc_run<E: GcEnv>(
    env: &E,
    gc_run_id: Uuid,
    versions_deleted: u64,
    chunk_ids: Vec<Uuid>,
) -> AppResult<ConfirmChunkDeletionsResponse> {
    let chunks_removed_from_storage = chunk_ids.len();
    match env
        .gc_api()
        .confirm_chunk_deletions(ConfirmChunkDeletionsRequest {
            gc_run_id,
            chunk_ids,
        })
        .await
    {
        Ok(response) => Ok(response),
        Err(e) => {
            let error = AppError::from(e);
            error!(
                gc_run_id = %gc_run_id,
                versions_deleted = versions_deleted,
                chunks_removed_from_storage = chunks_removed_from_storage,
                error = %error,
                "Failed to confirm GC run with server"
            );
            let context = format!(
                "GC run {gc_run_id} could not be recorded as completed: {versions_deleted} \
                 expired versions were deleted and {chunks_removed_from_storage} orphaned \
                 chunks were removed from storage, but confirming with the server failed. \
                 Run garbage collection again."
            );
            Err(prepend_error_context(error, &context))
        }
    }
}

/// Prefix an error's message with `context` while keeping its variant and source,
/// so callers that branch on the kind (e.g. `PermissionDenied` -> sign-in prompt)
/// behave as before. Variants without a message are returned unchanged.
fn prepend_error_context(error: AppError, context: &str) -> AppError {
    let join = |message: String| format!("{context} Cause: {message}");
    match error {
        AppError::NotFound { message, source } => AppError::NotFound {
            message: join(message),
            source,
        },
        AppError::PermissionDenied { message, source } => AppError::PermissionDenied {
            message: join(message),
            source,
        },
        AppError::Network { message, source } => AppError::Network {
            message: join(message),
            source,
        },
        AppError::Validation { message, source } => AppError::Validation {
            message: join(message),
            source,
        },
        AppError::Internal { message, source } => AppError::Internal {
            message: join(message),
            source,
        },
        AppError::Conflict { message, source } => AppError::Conflict {
            message: join(message),
            source,
        },
        AppError::Integrity { message, source } => AppError::Integrity {
            message: join(message),
            source,
        },
        // The limit sentence is shown as-is next to an upgrade link; no prefix.
        other @ (AppError::AuthTokenExpired { .. } | AppError::LimitReached { .. }) => other,
    }
}

/// List recent GC runs.
pub async fn list_gc_runs<E: GcEnv>(
    env: &E,
    request: ListGcRunsRequest,
) -> AppResult<ListGcRunsResponse> {
    Ok(env.gc_api().list_runs(request).await?)
}

/// Get detailed info for a specific GC run.
pub async fn get_gc_run_detail<E: GcEnv>(
    env: &E,
    request: GetGcRunDetailRequest,
) -> AppResult<GcRunDetailResponse> {
    Ok(env.gc_api().get_run_detail(request).await?)
}

/// Get the user's retention settings.
pub async fn get_retention_settings<E: GcEnv>(env: &E) -> AppResult<GetRetentionSettingsResponse> {
    Ok(env.gc_api().get_retention_settings().await?)
}

/// Update the user's bin retention period.
pub async fn update_retention_settings<E: GcEnv>(
    env: &E,
    request: UpdateRetentionSettingsRequest,
) -> AppResult<()> {
    Ok(env.gc_api().update_retention_settings(request).await?)
}

#[cfg(test)]
mod tests {
    //! Tests for `run_gc`'s contract with the server: every GC run must end with a
    //! `confirm_chunk_deletions` call, because that call is what moves the server's
    //! `gc_runs` row from "running" to "completed". Before this was enforced, a run
    //! with no orphaned chunks (or where every storage delete failed) skipped the
    //! confirm and stayed "Running" in GC history forever.

    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use api_types::{
        chunk::ChunkObjectStoreMeta,
        common::Base64EncryptedData,
        error::ApiError,
        gc::{
            ConfirmChunkDeletionsRequest, ConfirmChunkDeletionsResponse, GcCollectResponse,
            GcRunDetailResponse, GetGcRunDetailRequest, GetRetentionSettingsResponse,
            ListGcRunsRequest, ListGcRunsResponse, OrphanedChunkInfo,
            UpdateRetentionSettingsRequest,
        },
        remote_storage::{
            CreateRemoteStorageRequest, CreateRemoteStorageResponse, GetRemoteStorageRequest,
            GetRemoteStorageResponse, ListRemoteStoragesResponse, LocalFilesystemConfig,
            ReauthRemoteStorageRequest, ReauthRemoteStorageResponse, RemoteStorageConfig,
            RemoteStorageEntity, RemoteStorageType, UpdateRemoteStorageStatusRequest,
            UpdateRemoteStorageStatusResponse,
        },
    };
    use async_trait::async_trait;
    use chrono::Utc;
    use uuid::Uuid;

    use super::*;
    use crate::{
        adapters::local_fs_storage_adaptor::LocalFsStorageAdaptor,
        ports::api::{ApiClientError, ApiResult},
    };

    /// How the mock server answers `confirm_chunk_deletions`.
    #[derive(Clone)]
    enum ConfirmBehaviour {
        /// Succeed and report every confirmed chunk as `size_per_chunk` bytes.
        Succeed { size_per_chunk: i64 },
        /// Fail with the given server error (the run stays "running" server-side).
        Fail(ApiError),
    }

    /// Mock GC API: returns a fixed collect response and records every confirm call.
    #[derive(Clone)]
    struct MockGcApi {
        collect_response: GcCollectResponse,
        confirm_behaviour: ConfirmBehaviour,
        confirm_calls: Arc<Mutex<Vec<ConfirmChunkDeletionsRequest>>>,
    }

    /// Any call a test does not expect: fail loudly rather than return made-up data.
    fn unused<T>() -> ApiResult<T> {
        panic!("unexpected API call in GC test")
    }

    #[async_trait]
    impl GcApiPort for MockGcApi {
        async fn collect(&self) -> ApiResult<GcCollectResponse> {
            Ok(self.collect_response.clone())
        }
        async fn confirm_chunk_deletions(
            &self,
            request: ConfirmChunkDeletionsRequest,
        ) -> ApiResult<ConfirmChunkDeletionsResponse> {
            let confirmed = request.chunk_ids.len();
            self.confirm_calls
                .lock()
                .expect("confirm_calls lock")
                .push(request);
            match &self.confirm_behaviour {
                ConfirmBehaviour::Succeed { size_per_chunk } => Ok(ConfirmChunkDeletionsResponse {
                    chunks_deleted: confirmed as u64,
                    storage_freed_bytes: confirmed as i64 * size_per_chunk,
                }),
                ConfirmBehaviour::Fail(error) => Err(ApiClientError::Api(error.clone())),
            }
        }
        async fn list_runs(&self, _: ListGcRunsRequest) -> ApiResult<ListGcRunsResponse> {
            unused()
        }
        async fn get_run_detail(&self, _: GetGcRunDetailRequest) -> ApiResult<GcRunDetailResponse> {
            unused()
        }
        async fn get_retention_settings(&self) -> ApiResult<GetRetentionSettingsResponse> {
            unused()
        }
        async fn update_retention_settings(
            &self,
            _: UpdateRetentionSettingsRequest,
        ) -> ApiResult<()> {
            unused()
        }
    }

    /// Mock remote storage API: serves the storages in `configs` (config encrypted
    /// as the real server stores it); any other id is a server "not found".
    #[derive(Clone)]
    struct MockRemoteStorageApi {
        configs: HashMap<Uuid, Base64EncryptedData>,
    }

    #[async_trait]
    impl RemoteStorageApiPort for MockRemoteStorageApi {
        async fn create(
            &self,
            _: CreateRemoteStorageRequest,
        ) -> ApiResult<CreateRemoteStorageResponse> {
            unused()
        }
        async fn get_by_id(
            &self,
            request: GetRemoteStorageRequest,
        ) -> ApiResult<GetRemoteStorageResponse> {
            let config = self.configs.get(&request.id).ok_or_else(|| {
                ApiClientError::Api(ApiError::NotFound {
                    resource: "remote storage".to_string(),
                })
            })?;
            Ok(GetRemoteStorageResponse {
                storage: RemoteStorageEntity {
                    id: request.id,
                    user_id: Uuid::now_v7(),
                    name: "test storage".to_string(),
                    storage_type: RemoteStorageType::LocalFilesystem,
                    config: config.clone(),
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            })
        }
        async fn list(&self) -> ApiResult<ListRemoteStoragesResponse> {
            unused()
        }
        async fn update_status(
            &self,
            _: UpdateRemoteStorageStatusRequest,
        ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
            unused()
        }
        async fn reauth(
            &self,
            _: ReauthRemoteStorageRequest,
        ) -> ApiResult<ReauthRemoteStorageResponse> {
            unused()
        }
    }

    struct MockEnv {
        gc_api: MockGcApi,
        remote_storage_api: MockRemoteStorageApi,
    }

    impl GcEnv for MockEnv {
        type GcApi = MockGcApi;
        type RemoteStorageApi = MockRemoteStorageApi;
        fn gc_api(&self) -> &Self::GcApi {
            &self.gc_api
        }
        fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
            &self.remote_storage_api
        }
    }

    /// Everything one test needs: the env, the DEK, the storage directory (kept
    /// alive for the test) and a handle on the recorded confirm calls.
    struct Fixture {
        env: MockEnv,
        dek: Dek,
        storage_dir: tempfile::TempDir,
        confirm_calls: Arc<Mutex<Vec<ConfirmChunkDeletionsRequest>>>,
    }

    impl Fixture {
        /// Build a fixture whose collect returns `versions_deleted` and one orphan
        /// per key in `orphan_keys`, all on a single local-filesystem storage.
        fn new(versions_deleted: u64, orphan_keys: &[&str], confirm: ConfirmBehaviour) -> Self {
            let dek = Dek::generate().expect("generate DEK");
            let storage_dir = tempfile::tempdir().expect("storage dir");
            let storage_id = Uuid::now_v7();
            let encrypted_config = encrypt_local_config(&dek, storage_dir.path());
            let orphaned_chunks = orphan_keys
                .iter()
                .map(|key| orphan(storage_id, key))
                .collect();
            let confirm_calls = Arc::new(Mutex::new(Vec::new()));
            Self {
                env: MockEnv {
                    gc_api: MockGcApi {
                        collect_response: GcCollectResponse {
                            gc_run_id: Uuid::now_v7(),
                            versions_deleted,
                            orphaned_chunks,
                        },
                        confirm_behaviour: confirm,
                        confirm_calls: confirm_calls.clone(),
                    },
                    remote_storage_api: MockRemoteStorageApi {
                        configs: HashMap::from([(storage_id, encrypted_config)]),
                    },
                },
                dek,
                storage_dir,
                confirm_calls,
            }
        }

        /// The single storage `new` registered.
        fn storage_id(&self) -> Uuid {
            *self
                .env
                .remote_storage_api
                .configs
                .keys()
                .next()
                .expect("one storage")
        }

        /// Replace the storage's stored config with `config` (e.g. one encrypted
        /// with a different key).
        fn set_config(&mut self, config: Base64EncryptedData) {
            let id = self.storage_id();
            self.env.remote_storage_api.configs.insert(id, config);
        }

        /// Add a second local storage on `root` with one orphan per key.
        fn add_storage(&mut self, root: &std::path::Path, keys: &[&str]) -> Uuid {
            let storage_id = Uuid::now_v7();
            self.env
                .remote_storage_api
                .configs
                .insert(storage_id, encrypt_local_config(&self.dek, root));
            self.add_orphans_on(storage_id, keys);
            storage_id
        }

        /// Add orphans on `storage_id`, which may not be registered at all.
        fn add_orphans_on(&mut self, storage_id: Uuid, keys: &[&str]) {
            let orphans = &mut self.env.gc_api.collect_response.orphaned_chunks;
            orphans.extend(keys.iter().map(|key| orphan(storage_id, key)));
        }

        fn gc_run_id(&self) -> Uuid {
            self.env.gc_api.collect_response.gc_run_id
        }

        fn orphan_ids(&self) -> Vec<Uuid> {
            self.env
                .gc_api
                .collect_response
                .orphaned_chunks
                .iter()
                .map(|c| c.chunk_id)
                .collect()
        }

        /// Write an object under `key` so the storage delete for it succeeds.
        async fn put_object(&self, key: &str) {
            put_object_in(self.storage_dir.path(), key).await;
        }

        /// Make `key` undeletable: a directory where the object file should be,
        /// so the adapter's delete fails with a real error.
        fn block_object(&self, key: &str) {
            std::fs::create_dir_all(self.storage_dir.path().join(key)).expect("block dir");
        }

        fn confirm_calls(&self) -> Vec<ConfirmChunkDeletionsRequest> {
            self.confirm_calls
                .lock()
                .expect("confirm_calls lock")
                .clone()
        }
    }

    /// Encrypt a local-folder storage config for `root` with `dek`.
    fn encrypt_local_config(dek: &Dek, root: &std::path::Path) -> Base64EncryptedData {
        let config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: root.to_string_lossy().to_string(),
        });
        AesGcmEncryptor::new(dek)
            .expect("encryptor")
            .encrypt(&serde_json::to_vec(&config).expect("serialize config"))
            .expect("encrypt config")
            .into()
    }

    /// An orphaned 100-byte chunk at `key` on `storage_id`.
    fn orphan(storage_id: Uuid, key: &str) -> OrphanedChunkInfo {
        OrphanedChunkInfo {
            chunk_id: Uuid::now_v7(),
            storage_id,
            size: 100,
            storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                key: key.to_string(),
                hash: "unused".to_string(),
                encryption: None,
            }),
        }
    }

    /// Write an object under `key` in the local storage at `root`.
    async fn put_object_in(root: &std::path::Path, key: &str) {
        let root = root.to_string_lossy().to_string();
        LocalFsStorageAdaptor::new(&root)
            .expect("local storage")
            .put(&ObjectKey::new(key.to_string()), b"ciphertext".to_vec())
            .await
            .expect("put object");
    }

    /// The original bug: collect finds expired versions but no orphaned chunks.
    /// GC must still confirm (with an empty list) so the server closes the run;
    /// before the fix `run_gc` returned early and the confirm list stayed empty.
    #[tokio::test]
    async fn no_orphans_still_confirms_with_empty_list_to_close_the_run() {
        let fx = Fixture::new(
            3,
            &[],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );

        let summary = run_gc(&fx.env, &fx.dek).await.expect("GC succeeds");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1, "exactly one confirm closes the run");
        assert_eq!(calls[0].gc_run_id, fx.gc_run_id());
        assert!(
            calls[0].chunk_ids.is_empty(),
            "nothing was deleted from storage"
        );
        assert_eq!(summary.gc_run_id, fx.gc_run_id());
        assert_eq!(summary.versions_deleted, 3);
        assert_eq!(summary.chunks_deleted, 0);
        assert_eq!(summary.storage_freed_bytes, 0);
    }

    /// No orphans, and the confirm call fails (e.g. server down). The run is still
    /// "running" server-side, so GC must NOT report success; the error must name the
    /// run and the versions already deleted so that outcome is not lost.
    /// Before the fix this returned Ok without ever talking to the server.
    #[tokio::test]
    async fn no_orphans_confirm_failure_is_an_error_that_keeps_the_summary() {
        let fx = Fixture::new(3, &[], ConfirmBehaviour::Fail(ApiError::Internal));

        let err = run_gc(&fx.env, &fx.dek)
            .await
            .expect_err("an unrecorded run must not be reported as success");

        assert_eq!(fx.confirm_calls().len(), 1, "confirm was attempted");
        assert!(matches!(err, AppError::Internal { .. }), "got {err:?}");
        let text = err.to_string();
        assert!(
            text.contains(&fx.gc_run_id().to_string()),
            "run id missing: {text}"
        );
        assert!(
            text.contains("3 expired versions"),
            "versions missing: {text}"
        );
        assert!(
            text.contains("0 orphaned chunks"),
            "chunk count missing: {text}"
        );
    }

    /// The confirm error keeps its kind: a 401 must still surface as
    /// PermissionDenied so the app shows its sign-in prompt, not a generic error.
    #[tokio::test]
    async fn confirm_failure_keeps_the_error_kind() {
        let fx = Fixture::new(1, &[], ConfirmBehaviour::Fail(ApiError::Unauthorized));

        let err = run_gc(&fx.env, &fx.dek).await.expect_err("must fail");

        assert!(
            matches!(err, AppError::PermissionDenied { .. }),
            "got {err:?}"
        );
        assert!(err.to_string().contains(&fx.gc_run_id().to_string()));
    }

    /// Second path to the same bug: there are orphans, but every storage delete
    /// fails (here a directory sits where each object should be, so the local
    /// adapter's delete errors). GC must still confirm with an empty list so the
    /// run completes; the chunk rows stay on the server and are collected again
    /// next run. Before the fix the confirm was skipped when nothing was deleted.
    #[tokio::test]
    async fn all_storage_deletes_failing_still_confirms_with_empty_list() {
        let fx = Fixture::new(
            0,
            &["chunks/blocked-1", "chunks/blocked-2"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        fx.block_object("chunks/blocked-1");
        fx.block_object("chunks/blocked-2");

        let summary = run_gc(&fx.env, &fx.dek).await.expect("GC succeeds");

        let calls = fx.confirm_calls();
        assert_eq!(
            calls.len(),
            1,
            "the run is closed even though nothing was deleted"
        );
        assert!(
            calls[0].chunk_ids.is_empty(),
            "failed deletes are not confirmed"
        );
        assert_eq!(summary.chunks_deleted, 0);
    }

    /// Mixed outcome: only chunks actually removed from storage are confirmed, and
    /// the summary reflects what the server recorded.
    #[tokio::test]
    async fn only_successfully_deleted_chunks_are_confirmed() {
        let fx = Fixture::new(
            2,
            &["chunks/present", "chunks/blocked"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        fx.put_object("chunks/present").await;
        fx.block_object("chunks/blocked");
        let present_id = fx.orphan_ids()[0];

        let summary = run_gc(&fx.env, &fx.dek).await.expect("GC succeeds");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].chunk_ids, vec![present_id]);
        assert_eq!(summary.versions_deleted, 2);
        assert_eq!(summary.chunks_deleted, 1);
        assert_eq!(summary.storage_freed_bytes, 100);
    }

    /// Chunks were removed from storage but confirm failed: the error must say how
    /// many were removed, so the user and logs know the run did real work that the
    /// server has not recorded yet.
    #[tokio::test]
    async fn confirm_failure_after_deletes_reports_chunks_removed() {
        let fx = Fixture::new(
            0,
            &["chunks/present"],
            ConfirmBehaviour::Fail(ApiError::Internal),
        );
        fx.put_object("chunks/present").await;

        let err = run_gc(&fx.env, &fx.dek).await.expect_err("must fail");

        let text = err.to_string();
        assert!(
            text.contains("1 orphaned chunks"),
            "chunk count missing: {text}"
        );
        assert!(
            text.contains(&fx.gc_run_id().to_string()),
            "run id missing: {text}"
        );
    }

    // ── SMALL-1: storage problems must not leave the run "running" ──

    /// Local folder storage: a chunk whose object is already gone (an earlier run
    /// deleted it but its confirm failed) counts as deleted and is confirmed, so
    /// the server finally drops its row instead of returning it every run.
    #[tokio::test]
    async fn already_missing_object_on_local_storage_counts_as_deleted() {
        let fx = Fixture::new(
            0,
            &["user-1/present", "user-1/gone"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        fx.put_object("user-1/present").await; // also creates the user-1/ folder

        let summary = run_gc(&fx.env, &fx.dek).await.expect("GC succeeds");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].chunk_ids, fx.orphan_ids());
        assert_eq!(summary.chunks_deleted, 2);
    }

    /// The local storage folder is gone (drive unplugged): opening the storage
    /// fails. That is a failure, never "already deleted": nothing is confirmed as
    /// removed, the run is still closed with an empty confirm, and `run_gc`
    /// returns an error naming the run and the storage. Before the fix the error
    /// returned early and the run stayed "running".
    #[tokio::test]
    async fn missing_storage_root_closes_run_and_fails_loudly() {
        let fx = Fixture::new(
            1,
            &["user-1/a"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        fx.put_object("user-1/a").await;
        std::fs::remove_dir_all(fx.storage_dir.path()).expect("remove root");

        let err = run_gc(&fx.env, &fx.dek)
            .await
            .expect_err("a storage that can't be opened is a failure");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1, "the run is still closed");
        assert!(
            calls[0].chunk_ids.is_empty(),
            "nothing confirmed as deleted"
        );
        assert!(matches!(err, AppError::NotFound { .. }), "got {err:?}");
        let text = err.to_string();
        assert!(text.contains(&fx.gc_run_id().to_string()), "{text}");
        assert!(text.contains(&fx.storage_id().to_string()), "{text}");
        assert!(text.contains("retried next run"), "{text}");
    }

    /// The stored config can't be decrypted with this DEK: same outcome, the run
    /// is closed and the error is returned.
    #[tokio::test]
    async fn undecryptable_storage_config_closes_run_and_fails() {
        let mut fx = Fixture::new(
            0,
            &["user-1/a"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        let other_dek = Dek::generate().expect("other DEK");
        fx.set_config(encrypt_local_config(&other_dek, fx.storage_dir.path()));

        let err = run_gc(&fx.env, &fx.dek).await.expect_err("must fail");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].chunk_ids.is_empty());
        assert!(err.to_string().contains(&fx.gc_run_id().to_string()));
    }

    /// One storage can't be fetched from the server (unknown id), another works:
    /// the working storage's chunks are still deleted and confirmed, the run is
    /// closed, and the error reports the failed storage and its chunk count.
    #[tokio::test]
    async fn unfetchable_storage_does_not_block_other_storages() {
        let mut fx = Fixture::new(
            0,
            &["user-1/a"],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        fx.put_object("user-1/a").await;
        let good_id = fx.orphan_ids()[0];
        let unknown_storage = Uuid::now_v7();
        fx.add_orphans_on(unknown_storage, &["user-1/x", "user-1/y"]);

        let err = run_gc(&fx.env, &fx.dek).await.expect_err("must fail");

        let calls = fx.confirm_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].chunk_ids, vec![good_id]);
        let text = err.to_string();
        assert!(text.contains("deleted 1 orphaned chunks"), "{text}");
        assert!(
            text.contains(&format!("storage {unknown_storage} (2 chunks)")),
            "{text}"
        );
    }

    /// Two storages fail: both are listed in one error, with the first one's kind.
    #[tokio::test]
    async fn every_failed_storage_is_listed() {
        let mut fx = Fixture::new(
            0,
            &[],
            ConfirmBehaviour::Succeed {
                size_per_chunk: 100,
            },
        );
        let gone = tempfile::tempdir().expect("dir");
        let gone_root = gone.path().to_path_buf();
        drop(gone); // the folder no longer exists
        let missing_root_storage = fx.add_storage(&gone_root, &["user-1/a"]);
        let unknown_storage = Uuid::now_v7();
        fx.add_orphans_on(unknown_storage, &["user-1/b"]);

        let err = run_gc(&fx.env, &fx.dek).await.expect_err("must fail");

        assert_eq!(fx.confirm_calls().len(), 1);
        let text = err.to_string();
        assert!(text.contains("2 storage(s)"), "{text}");
        assert!(text.contains(&missing_root_storage.to_string()), "{text}");
        assert!(text.contains(&unknown_storage.to_string()), "{text}");
    }

    /// `prepend_error_context` adds the context and keeps the variant; the one
    /// variant without a message passes through untouched.
    #[test]
    fn prepend_error_context_keeps_variant_and_adds_context() {
        let err = prepend_error_context(
            AppError::Network {
                message: "connection refused".to_string(),
                source: None,
            },
            "GC run X failed.",
        );
        match err {
            AppError::Network { message, .. } => {
                assert_eq!(message, "GC run X failed. Cause: connection refused");
            }
            other => panic!("variant changed: {other:?}"),
        }

        let storage_id = Uuid::now_v7();
        let err = prepend_error_context(AppError::AuthTokenExpired { storage_id }, "ctx");
        assert!(matches!(err, AppError::AuthTokenExpired { storage_id: id } if id == storage_id));
    }
}
