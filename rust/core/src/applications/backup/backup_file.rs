use std::path::PathBuf;

use api_types::{
    chunk::{
        ChunkEncryptionMeta, ChunkObjectStoreMeta, ChunkStatus, ChunkStatusWithTime,
        ChunkStorageMeta, CreateChunkRequest, CreateChunkResponse, UpdateChunkStorageMetaRequest,
    },
    remote_file_version::{
        CreateFileVersionRequest, FileVersionStatus, UpdateFileVersionStatusRequest,
    },
};
use chrono::Utc;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::{
    adapters::{
        aes_gcm_encryptor::AesGcmEncryptor, fixed_size_chunker::FixedSizeChunker,
        zstd_compressor::ZstdCompressor,
    },
    applications::backup::{
        chunk_lock::chunk_locks,
        env::BackupEnv,
        version_conflict::{
            ServerVersionCache, UNRESOLVED_VERSION_CONFLICT_MESSAGE, VersionConflict,
            adopted_version_idempotency_key, classify_version_conflict, reported_latest_version,
        },
    },
    domain::dek::Dek,
    model::app_error::AppError,
    model::backup_candidate::ClientBackupCandidate,
    model::base::{AppResult, BackupFileEvent, ChunkMeta},
    model::file::ObjectKey,
    ports::{
        AsyncChunker, Compressor, Encryptor, api::ApiResult, api::chunk_api_port::ChunkApiPort,
        api::remote_file_version_api_port::RemoteFileVersionApiPort, storage::StoragePort,
    },
};

/// Deterministically derives the idempotency key for a file-version creation request.
///
/// Must be deterministic (not random-per-attempt): a "retry" here isn't an in-process
/// loop, it's the *next scheduled backup run* picking the same unsynced candidate back
/// up from a fresh process with no memory of the previous attempt. The same file
/// identity + observed base_version always yields the same key, so a crashed/restarted
/// attempt is recognized server-side as a retry of the same intent rather than a new one.
fn file_version_idempotency_key(
    backup_config_id: Uuid,
    name_blind_index: &[u8],
    base_version: Option<u32>,
) -> Uuid {
    let name = format!(
        "fv:{}:{}:{:?}",
        backup_config_id,
        hex::encode(name_blind_index),
        base_version
    );
    Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes())
}

/// Deterministically derives the idempotency key for a chunk registration request.
/// See `file_version_idempotency_key` for why this must be deterministic, not random.
fn chunk_idempotency_key(remote_file_version_id: Uuid, chunk_index: i32, hash: &[u8; 32]) -> Uuid {
    let name = format!(
        "chunk:{}:{}:{}",
        remote_file_version_id,
        chunk_index,
        hex::encode(hash)
    );
    Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes())
}

/// The storage object name of a chunk: `{user_id}/{hex(hash)}`.
///
/// Flat on purpose (one level under the user id): OneDrive lists objects as
/// `{user_id}/{name}`, and GC deletes by this exact key from `storage_meta.key`.
fn chunk_object_key(user_id: Uuid, hash: &[u8; 32]) -> ObjectKey {
    ObjectKey::new(format!("{}/{}", user_id, hex::encode(hash)))
}

/// Creates a remote file version entry with `Uploading` status to track an in-progress backup.
///
/// This is the first step of backing up a file — it registers the intent to upload a new
/// version so the server can track the upload lifecycle (Uploading → Completed/Failed). The
/// server assigns the actual version number based on `base_version` (optimistic concurrency);
/// returns both the new version id and the server-assigned version number.
///
/// When the server refuses the request because the local index is behind its version
/// history (see [`version_conflict`](crate::applications::backup::version_conflict)), the
/// server's latest version of the file is taken from the conflict when the server sends it,
/// else read once per job through `server_versions`; it is adopted as `base_version`, and the request is sent once more with a new idempotency
/// key. The adopted number is only the precondition of the new version: the file is still
/// uploaded in full afterwards, and the server still checks both the key and the base.
/// Any other error, and a second version conflict, fails the file.
async fn create_file_version<E: BackupEnv>(
    env: &E,
    candidate: &ClientBackupCandidate,
    backup_config_id: Uuid,
    device_id: Uuid,
    storage_id: Uuid,
    server_versions: &ServerVersionCache,
) -> AppResult<(Uuid, u32)> {
    let idempotency_key = file_version_idempotency_key(
        backup_config_id,
        &candidate.blind_index,
        candidate.base_version,
    );
    let first_attempt = send_create_file_version(
        env,
        candidate,
        backup_config_id,
        device_id,
        storage_id,
        candidate.base_version,
        idempotency_key,
    )
    .await;
    let error = match first_attempt {
        Ok(created) => return Ok(created),
        Err(error) => error,
    };
    let Some(conflict) = classify_version_conflict(&error) else {
        return Err(error.into());
    };

    // Newer servers report the file's latest version with the conflict; older
    // ones don't, and then the folder's versions are listed (once per job).
    let adopted = match reported_latest_version(&error) {
        Some(reported) => Some(reported),
        None => {
            server_versions
                .latest_version(env, backup_config_id, &candidate.blind_index)
                .await?
        }
    };
    // The server already refused this exact base: sending it again can only be refused.
    if conflict == VersionConflict::BaseVersionMismatch && adopted == candidate.base_version {
        warn!(
            ?conflict,
            local_base_version = ?candidate.base_version,
            server_latest_version = ?adopted,
            "Version conflict not resolvable from the versions the server lists"
        );
        return Err(unresolved_version_conflict());
    }
    warn!(
        ?conflict,
        local_base_version = ?candidate.base_version,
        server_latest_version = ?adopted,
        "Local index is behind the server: retrying once with the server's latest version"
    );

    let retry_key = adopted_version_idempotency_key(
        backup_config_id,
        &candidate.blind_index,
        adopted,
        candidate.size,
        candidate.mtime,
    );
    match send_create_file_version(
        env,
        candidate,
        backup_config_id,
        device_id,
        storage_id,
        adopted,
        retry_key,
    )
    .await
    {
        Ok(created) => Ok(created),
        Err(retry_error) => match classify_version_conflict(&retry_error) {
            Some(second) => {
                warn!(
                    conflict = ?second,
                    adopted_base_version = ?adopted,
                    "Version conflict persists after adopting the server's latest version"
                );
                Err(unresolved_version_conflict())
            }
            None => Err(retry_error.into()),
        },
    }
}

/// The error for a file whose version conflict could not be resolved.
fn unresolved_version_conflict() -> AppError {
    AppError::Conflict {
        message: UNRESOLVED_VERSION_CONFLICT_MESSAGE.to_string(),
        source: None,
    }
}

/// Sends one create request for `candidate` with the given base version and key.
///
/// Returns the raw API error so the caller can tell a version conflict apart from
/// every other failure before converting it.
async fn send_create_file_version<E: BackupEnv>(
    env: &E,
    candidate: &ClientBackupCandidate,
    backup_config_id: Uuid,
    device_id: Uuid,
    storage_id: Uuid,
    base_version: Option<u32>,
    idempotency_key: Uuid,
) -> ApiResult<(Uuid, u32)> {
    let create_request = CreateFileVersionRequest {
        backup_config_id,
        device_id,
        storage_id,
        size: candidate.size,
        status: FileVersionStatus::Uploading,
        local_file_updated_at: candidate.mtime,
        base_version,
        idempotency_key,
        encrypted_name: candidate.encrypted_name.clone(),
        name_nonce: candidate.encrypted_name_nonce.clone(),
        name_blind_index: candidate.blind_index.clone(),
    };
    let response = env.remote_file_version_api().create(create_request).await?;
    debug!(
        version = response.version,
        version_id = %response.id,
        "File version created"
    );
    Ok((response.id, response.version))
}

/// Checks if a chunk with the same SHA-256 hash already exists in storage. If it does,
/// the upload is skipped (deduplicated), saving bandwidth and storage costs. Otherwise,
/// the chunk data is compressed with zstd, encrypted with AES-256-GCM, and uploaded.
///
/// Returns `(uploaded_size, deduplicated, encryption_meta)`:
/// - `uploaded_size`: bytes written to storage (0 if deduplicated)
/// - `deduplicated`: true if the chunk was already present in storage
/// - `encryption_meta`: nonce + algorithm used to encrypt (None if deduplicated)
async fn upload_or_deduplicate_chunk(
    storage: &dyn StoragePort,
    compressor: &ZstdCompressor,
    encryptor: &AesGcmEncryptor,
    key: &ObjectKey,
    data: &[u8],
) -> AppResult<(u32, bool, Option<ChunkEncryptionMeta>)> {
    if storage.exists(key).await? {
        debug!(key = %key.as_str(), "Chunk deduplicated (exists in storage)");
        return Ok((0u32, true, None));
    }
    let compressed_data = compressor.compress(data)?;
    let encrypted_data = encryptor.encrypt(&compressed_data)?;
    let size = encrypted_data.ciphertext.len() as u32;
    storage.put(key, encrypted_data.ciphertext).await?;
    debug!(key = %key.as_str(), uploaded_size = size, original_size = data.len(), "Chunk uploaded");
    Ok((
        size,
        false,
        Some(ChunkEncryptionMeta {
            nonce: encrypted_data.nonce,
            algorithm: encrypted_data.algorithm,
        }),
    ))
}

/// Re-encrypts and uploads a chunk that exists in storage but not in the DB.
///
/// This handles the edge case where S3 has stale chunks from a previous DB lifetime
/// (e.g. DB was reset but S3 was not cleaned). The chunk must be re-encrypted and
/// re-uploaded so the nonce in the new DB row matches the ciphertext in storage.
async fn reupload_chunk(
    storage: &dyn StoragePort,
    compressor: &ZstdCompressor,
    encryptor: &AesGcmEncryptor,
    key: &ObjectKey,
    data: &[u8],
) -> AppResult<Option<ChunkEncryptionMeta>> {
    let compressed_data = compressor.compress(data)?;
    let encrypted_data = encryptor.encrypt(&compressed_data)?;
    storage.put(key, encrypted_data.ciphertext).await?;
    Ok(Some(ChunkEncryptionMeta {
        nonce: encrypted_data.nonce,
        algorithm: encrypted_data.algorithm,
    }))
}

/// Registers a processed chunk in the API server and returns the server response plus chunk metadata.
///
/// After a chunk has been uploaded (or deduplicated), this function creates the chunk
/// record on the server with its storage location (S3 key), hash, size, and status.
/// Returns both the server response (which includes `existed_in_db`) and the `ChunkMeta`
/// for progress tracking.
#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
async fn register_chunk<E: BackupEnv>(
    env: &E,
    chunk: &crate::model::base::Chunk,
    storage_key: &ObjectKey,
    storage_id: Uuid,
    file_version_id: Uuid,
    chunk_index: i32,
    uploaded_size: u32,
    deduplicated: bool,
    encryption: Option<ChunkEncryptionMeta>,
) -> AppResult<(CreateChunkResponse, ChunkMeta)> {
    let original_size = chunk.data.len() as u32;

    let create_chunk_request = CreateChunkRequest {
        hash: chunk.hash.to_vec(),
        size: chunk.data.len() as u64,
        storage_id,
        remote_file_version_id: file_version_id,
        chunk_index,
        storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
            key: storage_key.as_str().to_string(),
            hash: chunk.hash_string(),
            encryption,
        }),
        status_history: vec![ChunkStatusWithTime {
            timestamp: Utc::now(),
            status: ChunkStatus::Verified,
        }],
        idempotency_key: chunk_idempotency_key(file_version_id, chunk_index, &chunk.hash),
    };
    let response = env.chunk_api().create(create_chunk_request).await?;

    debug!(
        chunk_index,
        storage_key = %storage_key.as_str(),
        deduplicated,
        existed_in_db = response.existed_in_db,
        "Chunk registered"
    );

    let meta = ChunkMeta {
        index: chunk.index,
        hash: chunk.hash,
        size: original_size,
        uploaded_size,
        deduplicated,
    };

    Ok((response, meta))
}

/// Backs up a single file by chunking, compressing, encrypting, and uploading it to remote storage.
///
/// This is the core file-level backup routine. It works as follows:
///
/// 1. Creates a new `RemoteFileVersion` entry with status `Uploading` to track this upload.
/// 2. Splits the file into fixed-size chunks (4 MiB each) using `FixedSizeChunker`.
/// 3. For each chunk, checks if the chunk already exists in remote storage (content-addressable
///    deduplication via SHA-256 hash). If the chunk exists, it is marked as deduplicated and
///    the upload is skipped, saving bandwidth and storage costs.
/// 4. For new chunks: compresses with zstd (level 4), encrypts with AES-256-GCM using the
///    provided DEK, then uploads the ciphertext to remote storage.
/// 5. Registers each chunk in the API server with its storage metadata and status.
/// 6. Streams `ChunkMeta` results back through an `mpsc` channel so the caller can track
///    progress in real time (bytes uploaded, deduplication stats, etc.).
///
/// The function spawns a background tokio task and returns a receiver immediately, making it
/// non-blocking for the caller. If the receiver is dropped, the background task stops gracefully.
///
/// `server_versions` is the job's shared cache of the server's latest file versions,
/// used only when the create request hits a version conflict (see `create_file_version`).
#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
#[tracing::instrument(skip(env, storage, dek, candidate, server_versions), fields(base_version = ?candidate.base_version, size = candidate.size))]
pub fn backup_file<E, S>(
    env: E,
    storage: S,
    candidate: ClientBackupCandidate,
    backup_config_id: Uuid,
    device_id: Uuid,
    storage_id: Uuid,
    user_id: Uuid,
    dek: Dek,
    server_versions: ServerVersionCache,
) -> mpsc::Receiver<AppResult<BackupFileEvent>>
where
    E: BackupEnv + Send + Sync + 'static,
    S: StoragePort + 'static,
{
    let (tx, rx) = mpsc::channel(16);

    tokio::spawn(async move {
        let (file_version_id, version) = match create_file_version(
            &env,
            &candidate,
            backup_config_id,
            device_id,
            storage_id,
            &server_versions,
        )
        .await
        {
            Ok(result) => result,
            Err(e) => {
                tracing::error!(error = %e, "Failed to create file version");
                let _ = tx.send(Err(e)).await;
                return;
            }
        };

        if tx
            .send(Ok(BackupFileEvent::VersionCreated {
                file_version_id,
                version,
            }))
            .await
            .is_err()
        {
            // Receiver dropped before chunk work started.
            return;
        }

        info!(file_size = candidate.size, version, "Backing up file");

        let path = PathBuf::from(&candidate.path);
        let chunker = FixedSizeChunker::new(4 * 1024 * 1024);
        let mut chunk_rx = chunker.stream_chunks(path);
        let compressor = ZstdCompressor::new(4);

        let encryptor = match AesGcmEncryptor::new(&dek) {
            Ok(enc) => enc,
            Err(e) => {
                tracing::error!(error = %e, "Failed to create encryptor for backup");
                let _ = tx.send(Err(e)).await;
                return;
            }
        };

        let mut chunk_index: i32 = 0;
        let mut chunk_error = false;
        while let Some(chunk_result) = chunk_rx.recv().await {
            let result = async {
                let chunk = chunk_result?;
                let hash_key = chunk_object_key(user_id, &chunk.hash);

                // Another job in this app may be uploading the same chunk to the same
                // storage right now. Hold the chunk's lock from the existence check
                // until it is registered, so the two never both upload it with
                // different nonces (see `chunk_lock`).
                let _chunk_guard = chunk_locks().lock(storage_id, hash_key.as_str()).await;

                let (uploaded_size, deduplicated, encryption) = upload_or_deduplicate_chunk(
                    &storage,
                    &compressor,
                    &encryptor,
                    &hash_key,
                    &chunk.data,
                )
                .await?;

                let (response, mut meta) = register_chunk(
                    &env,
                    &chunk,
                    &hash_key,
                    storage_id,
                    file_version_id,
                    chunk_index,
                    uploaded_size,
                    deduplicated,
                    encryption,
                )
                .await?;

                // Edge case: S3 has a stale chunk (from a previous DB lifetime) but the DB
                // didn't have it. The dedup path skipped encryption, but the DB row was freshly
                // inserted with encryption: None. Re-encrypt, re-upload, and patch the DB row.
                if deduplicated && !response.existed_in_db {
                    tracing::warn!(
                        chunk_index,
                        hash = %hash_key.as_str(),
                        "Stale S3 chunk detected (exists in S3 but not in DB). Re-uploading."
                    );
                    let fresh_encryption =
                        reupload_chunk(&storage, &compressor, &encryptor, &hash_key, &chunk.data)
                            .await?;
                    let updated_meta = ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                        key: hash_key.as_str().to_string(),
                        hash: chunk.hash_string(),
                        encryption: fresh_encryption,
                    });
                    env.chunk_api()
                        .update_storage_meta(UpdateChunkStorageMetaRequest {
                            chunk_id: response.id,
                            storage_meta: updated_meta,
                        })
                        .await?;
                    meta.deduplicated = false;
                }

                Ok(meta)
            }
            .await;

            if result.is_err() {
                chunk_error = true;
            }
            chunk_index += 1;

            if tx.send(result.map(BackupFileEvent::Chunk)).await.is_err() {
                // Receiver dropped, stop processing
                break;
            }
        }
        if chunk_error {
            // Leave status as Uploading — the caller (backup_job) will mark
            // the job file as failed. The next backup run will reset via ON CONFLICT.
            return;
        }

        info!(total_chunks = chunk_index, "File backup completed");

        // Mark the file version as UploadCompleted, then VerifiedOnRemoteStorage.
        if let Err(e) = env
            .remote_file_version_api()
            .update_status(UpdateFileVersionStatusRequest {
                id: file_version_id,
                status: FileVersionStatus::UploadCompleted,
            })
            .await
        {
            tracing::error!(version_id = %file_version_id, error = %e, "Failed to mark file version as UploadCompleted");
        }

        if let Err(e) = env
            .remote_file_version_api()
            .update_status(UpdateFileVersionStatusRequest {
                id: file_version_id,
                status: FileVersionStatus::VerifiedOnRemoteStorage,
            })
            .await
        {
            tracing::error!(version_id = %file_version_id, error = %e, "Failed to mark file version as VerifiedOnRemoteStorage");
        }
    });

    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::{
        auth::*,
        backup_config::*,
        backup_job::*,
        chunk::{CreateChunkResponse, UpdateChunkStorageMetaRequest},
        email_verification::{
            ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
            VerifyEmailResponse,
        },
        local_device::*,
        remote_file_version::*,
        remote_storage::*,
        restore_file_info::{GetFileVersionChunksRequest, GetFileVersionChunksResponse},
        user::*,
    };
    use async_trait::async_trait;
    use chrono::TimeZone;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use crate::adapters::sqlite_local_index::SqliteLocalIndex;
    use crate::model::app_error::AppError;
    use crate::ports::api::{
        ApiClientError, ApiResult, backup_config_api_port::BackupConfigApiPort,
        backup_job_api_port::BackupJobApiPort, chunk_api_port::ChunkApiPort,
        local_device_api_port::LocalDeviceApiPort,
        remote_file_version_api_port::RemoteFileVersionApiPort,
        remote_storage_api_port::RemoteStorageApiPort, user_api_port::UserApiPort,
    };
    use api_types::error::{ApiError, ConflictCode};

    #[derive(Clone)]
    struct MockStorage {
        existing_keys: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }
    impl MockStorage {
        fn new() -> Self {
            Self {
                existing_keys: Arc::new(Mutex::new(HashMap::new())),
            }
        }
        fn with_existing_key(key: &str) -> Self {
            let mut map = HashMap::new();
            map.insert(key.to_string(), vec![]);
            Self {
                existing_keys: Arc::new(Mutex::new(map)),
            }
        }
        fn stored_keys(&self) -> Vec<String> {
            self.existing_keys.lock().unwrap().keys().cloned().collect()
        }
    }
    #[async_trait]
    impl StoragePort for MockStorage {
        async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
            self.existing_keys
                .lock()
                .unwrap()
                .insert(key.as_str().to_string(), data);
            Ok(())
        }
        async fn get(&self, _key: &ObjectKey) -> AppResult<Vec<u8>> {
            Ok(vec![])
        }
        async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
            Ok(())
        }
        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            Ok(vec![])
        }
        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            Ok(self
                .existing_keys
                .lock()
                .unwrap()
                .contains_key(key.as_str()))
        }
    }

    /// State of one version row in [`FakeVersionServer`].
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum FakeRow {
        /// Listed by `list_all_versions` (any non-bin, non-deleted status).
        Live,
        /// Listed only by `list_bin_versions`.
        Bin,
        /// Listed by no endpoint, but still counts for the server's latest version.
        Deleted,
    }

    /// In-memory stand-in for the server's file-version create and list endpoints.
    ///
    /// It applies the same checks in the same order as the real server: the
    /// idempotency key first (same body replays, different body is a 409), then a
    /// retired device, then a plan limit, then `base_version` against the highest
    /// version of the file over *all* rows, deleted ones included. Messages are the
    /// server's exact texts, so the client's classification is tested for real.
    #[derive(Default)]
    struct FakeVersionServer {
        /// Version rows per blind index, in creation order.
        rows: HashMap<Vec<u8>, Vec<(u32, FakeRow)>>,
        /// idempotency key -> (request fingerprint, stored response).
        idempotency: HashMap<Uuid, (String, Uuid, u32)>,
        retired_device: bool,
        limit_reached: bool,
        fail_listing: bool,
        list_all_calls: usize,
        list_bin_calls: usize,
        /// Behave like a server from 0.4.2 on: version conflicts carry a `code`
        /// and the file's `latest_version`. Off by default, like older servers
        /// that send only the message.
        reports_conflict_details: bool,
    }

    impl FakeVersionServer {
        /// Adds existing version rows for one file, e.g. `&[(1, Live), (2, Bin)]`.
        fn with_rows(mut self, blind_index: &[u8], rows: &[(u32, FakeRow)]) -> Self {
            self.rows
                .entry(blind_index.to_vec())
                .or_default()
                .extend_from_slice(rows);
            self
        }

        /// Records that `key` was already used for some other request body.
        fn with_used_key(mut self, key: Uuid) -> Self {
            self.idempotency
                .insert(key, ("an earlier request".to_string(), Uuid::now_v7(), 0));
            self
        }

        /// Makes this fake answer like a server that sends conflict codes and
        /// the file's latest version.
        fn reporting_conflict_details(mut self) -> Self {
            self.reports_conflict_details = true;
            self
        }

        /// A version conflict as this fake's server version would send it.
        fn version_conflict(
            &self,
            code: ConflictCode,
            blind_index: &[u8],
        ) -> ApiResult<CreateFileVersionResponse> {
            let message = code.message().expect("known code").to_string();
            if self.reports_conflict_details {
                Err(ApiClientError::Api(ApiError::Conflict {
                    message,
                    code: Some(code),
                    latest_version: self.max_version(blind_index),
                }))
            } else {
                Err(ApiClientError::Api(ApiError::conflict(message)))
            }
        }

        /// Highest version number of a file over every row.
        fn max_version(&self, blind_index: &[u8]) -> Option<u32> {
            self.rows
                .get(blind_index)
                .and_then(|rows| rows.iter().map(|(v, _)| *v).max())
        }

        /// Server-side create, see the type docs for the order of checks.
        fn create(
            &mut self,
            request: &CreateFileVersionRequest,
        ) -> ApiResult<CreateFileVersionResponse> {
            let conflict = |m: &str| Err(ApiClientError::Api(ApiError::conflict(m)));
            let fingerprint = serde_json::to_string(request).unwrap();
            if let Some((stored, id, version)) = self.idempotency.get(&request.idempotency_key) {
                if *stored != fingerprint {
                    return self.version_conflict(
                        ConflictCode::IdempotencyKeyReused,
                        &request.name_blind_index,
                    );
                }
                return Ok(CreateFileVersionResponse {
                    id: *id,
                    version: *version,
                });
            }
            if self.retired_device {
                return conflict(api_types::local_device::RETIRED_DEVICE_MESSAGE);
            }
            if self.limit_reached {
                return Err(ApiClientError::Api(ApiError::LimitReached {
                    limit: api_types::capabilities::LimitKind::HistoryDays,
                    allowed: None,
                    message: None,
                    upgrade_url: None,
                }));
            }
            let max = self.max_version(&request.name_blind_index);
            if max != request.base_version {
                return self.version_conflict(
                    ConflictCode::BaseVersionMismatch,
                    &request.name_blind_index,
                );
            }
            let version = max.map_or(1, |v| v + 1);
            let id = Uuid::now_v7();
            self.rows
                .entry(request.name_blind_index.clone())
                .or_default()
                .push((version, FakeRow::Live));
            self.idempotency
                .insert(request.idempotency_key, (fingerprint, id, version));
            Ok(CreateFileVersionResponse { id, version })
        }

        /// Rows of one kind, as `(blind_index, version)` pairs.
        fn rows_of(&self, kind: FakeRow) -> Vec<(Vec<u8>, u32)> {
            self.rows
                .iter()
                .flat_map(|(blind, rows)| {
                    rows.iter()
                        .filter(move |(_, k)| *k == kind)
                        .map(move |(v, _)| (blind.clone(), *v))
                })
                .collect()
        }
    }

    #[derive(Clone)]
    struct MockFileVersionApi {
        created: Arc<Mutex<Vec<CreateFileVersionRequest>>>,
        /// When set, `create` always returns a 409 Conflict instead of succeeding —
        /// used to test that `backup_file` surfaces the conflict without touching chunks.
        fail_with_conflict: Arc<Mutex<bool>>,
        /// When set, create and list calls are answered by this fake server instead.
        /// Every create attempt (accepted or refused) is still recorded in `created`.
        server: Option<Arc<Mutex<FakeVersionServer>>>,
    }
    impl MockFileVersionApi {
        fn new() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(false)),
                server: None,
            }
        }
        fn new_always_conflicting() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(true)),
                server: None,
            }
        }
        fn with_server(server: FakeVersionServer) -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(false)),
                server: Some(Arc::new(Mutex::new(server))),
            }
        }
        /// The fake server; panics if this mock was not built with one.
        fn server(&self) -> std::sync::MutexGuard<'_, FakeVersionServer> {
            self.server
                .as_ref()
                .expect("built with_server")
                .lock()
                .unwrap()
        }
    }
    #[async_trait]
    impl RemoteFileVersionApiPort for MockFileVersionApi {
        async fn create(
            &self,
            request: CreateFileVersionRequest,
        ) -> ApiResult<CreateFileVersionResponse> {
            if let Some(server) = &self.server {
                let result = server.lock().unwrap().create(&request);
                self.created.lock().unwrap().push(request);
                return result;
            }
            if *self.fail_with_conflict.lock().unwrap() {
                return Err(ApiClientError::Api(ApiError::conflict(
                    "stale base_version",
                )));
            }
            let version = request.base_version.map_or(1, |v| v + 1);
            self.created.lock().unwrap().push(request);
            Ok(CreateFileVersionResponse {
                id: Uuid::now_v7(),
                version,
            })
        }
        async fn update_status(&self, _: UpdateFileVersionStatusRequest) -> ApiResult<()> {
            Ok(())
        }
        async fn list_backed_up_files(
            &self,
            _: ListBackedUpFilesRequest,
        ) -> ApiResult<ListBackedUpFilesResponse> {
            Ok(ListBackedUpFilesResponse {
                files: vec![],
                has_more: false,
                next_cursor: None,
                total_files: Some(0),
            })
        }
        async fn list_all_versions(
            &self,
            _: ListAllVersionsRequest,
        ) -> ApiResult<ListAllVersionsResponse> {
            let Some(server) = &self.server else {
                return Ok(ListAllVersionsResponse { versions: vec![] });
            };
            let mut server = server.lock().unwrap();
            server.list_all_calls += 1;
            if server.fail_listing {
                return Err(ApiClientError::Api(ApiError::Internal));
            }
            let versions = server
                .rows_of(FakeRow::Live)
                .into_iter()
                .map(|(blind, version)| RemoteFileVersion {
                    id: Uuid::now_v7(),
                    device_id: Uuid::nil(),
                    encrypted_name: vec![],
                    name_nonce: vec![],
                    name_blind_index: blind,
                    version,
                    size: 0,
                    status: FileVersionStatus::VerifiedOnRemoteStorage,
                    local_file_updated_at: Utc::now(),
                    created_at: Utc::now(),
                })
                .collect();
            Ok(ListAllVersionsResponse { versions })
        }
        async fn move_to_bin(&self, _: MoveVersionToBinRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn move_all_to_bin(&self, _: MoveAllVersionsToBinRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn restore_from_bin(&self, _: RestoreVersionFromBinRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn list_bin_versions(
            &self,
            _: ListBinVersionsRequest,
        ) -> ApiResult<ListBinVersionsResponse> {
            let Some(server) = &self.server else {
                unimplemented!()
            };
            let mut server = server.lock().unwrap();
            server.list_bin_calls += 1;
            if server.fail_listing {
                return Err(ApiClientError::Api(ApiError::Internal));
            }
            let files = server
                .rows_of(FakeRow::Bin)
                .into_iter()
                .map(|(blind, version)| BackedUpFile {
                    file_id: Uuid::now_v7(),
                    encrypted_name: vec![],
                    name_nonce: vec![],
                    blind_index: blind,
                    path: String::new(),
                    size: 0,
                    file_updated_at: Utc::now(),
                    versions: vec![FileVersionSummary {
                        version_id: Uuid::now_v7(),
                        version,
                        size: 0,
                        status: FileVersionStatus::MovedToBin,
                        created_at: Utc::now(),
                    }],
                })
                .collect();
            Ok(ListBinVersionsResponse { files })
        }
    }

    #[derive(Clone)]
    struct MockChunkApi {
        created: Arc<Mutex<Vec<CreateChunkRequest>>>,
        known_hashes: Arc<Mutex<std::collections::HashSet<Vec<u8>>>>,
    }
    impl MockChunkApi {
        fn new() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                known_hashes: Arc::new(Mutex::new(std::collections::HashSet::new())),
            }
        }
    }
    #[async_trait]
    impl ChunkApiPort for MockChunkApi {
        async fn create(&self, request: CreateChunkRequest) -> ApiResult<CreateChunkResponse> {
            let existed_in_db = !self
                .known_hashes
                .lock()
                .unwrap()
                .insert(request.hash.clone());
            self.created.lock().unwrap().push(request);
            Ok(CreateChunkResponse {
                id: Uuid::now_v7(),
                existed_in_db,
            })
        }
        async fn get_chunks_for_version(
            &self,
            _: GetFileVersionChunksRequest,
        ) -> ApiResult<GetFileVersionChunksResponse> {
            unimplemented!()
        }
        async fn update_storage_meta(&self, _: UpdateChunkStorageMetaRequest) -> ApiResult<()> {
            Ok(())
        }
    }

    #[derive(Clone)]
    struct StubUserApi;
    #[async_trait]
    impl UserApiPort for StubUserApi {
        async fn logout(&self, _: &str) -> ApiResult<()> {
            unimplemented!()
        }
        async fn create_user(&self, _: UserCreateRequest) -> ApiResult<UserCreateResponse> {
            unimplemented!()
        }
        async fn login(&self, _: LoginRequest) -> ApiResult<LoginResponse> {
            unimplemented!()
        }
        async fn get_me(&self, _: &str) -> ApiResult<UserInfo> {
            unimplemented!()
        }
        async fn list_all_users(
            &self,
            _: &str,
            _: u32,
            _: u32,
        ) -> ApiResult<AdminUserListResponse> {
            unimplemented!()
        }
        async fn verify_email(&self, _: VerifyEmailRequest) -> ApiResult<VerifyEmailResponse> {
            unimplemented!()
        }
        async fn resend_verification(
            &self,
            _: ResendVerificationRequest,
        ) -> ApiResult<ResendVerificationResponse> {
            unimplemented!()
        }

        async fn refresh(&self, _: &str) -> ApiResult<Tokens> {
            unimplemented!()
        }
    }
    #[derive(Clone)]
    struct StubBackupConfigApi;
    #[async_trait]
    impl BackupConfigApiPort for StubBackupConfigApi {
        async fn create(
            &self,
            _: CreateBackupConfigRequest,
        ) -> ApiResult<CreateBackupConfigResponse> {
            unimplemented!()
        }
        async fn list_with_remote_storage(
            &self,
            _: ListBackupConfigWithRemoteStorageRequest,
        ) -> ApiResult<ListBackupConfigWithRemoteStorageResponse> {
            unimplemented!()
        }
        async fn get_by_id(&self, _: GetBackupConfigRequest) -> ApiResult<GetBackupConfigResponse> {
            unimplemented!()
        }
        async fn list_all(&self) -> ApiResult<ListAllBackupConfigsResponse> {
            unimplemented!()
        }
        async fn toggle_active(
            &self,
            _: ToggleBackupConfigRequest,
        ) -> ApiResult<ToggleBackupConfigResponse> {
            unimplemented!()
        }
        async fn rename(
            &self,
            _: RenameBackupConfigRequest,
        ) -> ApiResult<RenameBackupConfigResponse> {
            unimplemented!()
        }
        async fn update_cleanup_type(
            &self,
            _: UpdateCleanupTypeRequest,
        ) -> ApiResult<UpdateCleanupTypeResponse> {
            unimplemented!()
        }
        async fn update_exclusion_config(
            &self,
            _: UpdateExclusionConfigRequest,
        ) -> ApiResult<UpdateExclusionConfigResponse> {
            unimplemented!()
        }
    }
    #[derive(Clone)]
    struct StubLocalDeviceApi;
    #[async_trait]
    impl LocalDeviceApiPort for StubLocalDeviceApi {
        async fn create(
            &self,
            _: CreateLocalDeviceRequest,
        ) -> ApiResult<CreateLocalDeviceResponse> {
            unimplemented!()
        }
        async fn get_by_physical_id(
            &self,
            _: GetLocalDeviceByPhysicalIdRequest,
        ) -> ApiResult<GetLocalDeviceByPhysicalIdResponse> {
            unimplemented!()
        }
        async fn get_or_create(
            &self,
            _: GetOrCreateLocalDeviceRequest,
        ) -> ApiResult<GetOrCreateLocalDeviceResponse> {
            unimplemented!()
        }
        async fn list_by_platform(
            &self,
            _: ListDevicesByPlatformRequest,
        ) -> ApiResult<ListDevicesByPlatformResponse> {
            unimplemented!()
        }
        async fn list_all(&self) -> ApiResult<ListAllDevicesResponse> {
            unimplemented!()
        }
        async fn replace(
            &self,
            _: api_types::local_device::ReplaceLocalDeviceRequest,
        ) -> ApiResult<api_types::local_device::ReplaceLocalDeviceResponse> {
            unimplemented!()
        }
    }
    #[derive(Clone)]
    struct StubRemoteStorageApi;
    #[async_trait]
    impl RemoteStorageApiPort for StubRemoteStorageApi {
        async fn create(
            &self,
            _: CreateRemoteStorageRequest,
        ) -> ApiResult<CreateRemoteStorageResponse> {
            unimplemented!()
        }
        async fn get_by_id(
            &self,
            _: GetRemoteStorageRequest,
        ) -> ApiResult<GetRemoteStorageResponse> {
            unimplemented!()
        }
        async fn list(&self) -> ApiResult<ListRemoteStoragesResponse> {
            unimplemented!()
        }
        async fn update_status(
            &self,
            _: UpdateRemoteStorageStatusRequest,
        ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
            unimplemented!()
        }
        async fn reauth(
            &self,
            _: ReauthRemoteStorageRequest,
        ) -> ApiResult<ReauthRemoteStorageResponse> {
            unimplemented!()
        }
    }
    #[derive(Clone)]
    struct StubBackupJobApi;
    #[async_trait]
    impl BackupJobApiPort for StubBackupJobApi {
        async fn create_job(
            &self,
            _: CreateBackupJobRequest,
        ) -> ApiResult<CreateBackupJobResponse> {
            unimplemented!()
        }
        async fn create_job_file(
            &self,
            _: CreateBackupJobFileRequest,
        ) -> ApiResult<CreateBackupJobFileResponse> {
            unimplemented!()
        }
        async fn complete_job_file(&self, _: CompleteBackupJobFileRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn complete_job(&self, _: CompleteBackupJobRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn list_jobs(&self, _: ListBackupJobsRequest) -> ApiResult<ListBackupJobsResponse> {
            unimplemented!()
        }
        async fn get_job_detail(
            &self,
            _: GetBackupJobDetailRequest,
        ) -> ApiResult<GetBackupJobDetailResponse> {
            unimplemented!()
        }
        async fn get_latest_job(&self) -> ApiResult<GetLatestBackupJobResponse> {
            unimplemented!()
        }
        async fn get_resumable_job(
            &self,
            _: GetResumableBackupJobRequest,
        ) -> ApiResult<GetResumableBackupJobResponse> {
            unimplemented!()
        }
        async fn log_cleanup_files(&self, _: LogCleanupFilesRequest) -> ApiResult<()> {
            unimplemented!()
        }
        async fn abandon_stale_jobs(
            &self,
            _: AbandonStaleBackupJobsRequest,
        ) -> ApiResult<AbandonStaleJobsResponse> {
            unimplemented!()
        }
    }

    #[derive(Clone)]
    struct TestEnv {
        file_version_api: MockFileVersionApi,
        chunk_api: MockChunkApi,
        local_index: SqliteLocalIndex,
    }

    impl BackupEnv for TestEnv {
        type UserApi = StubUserApi;
        type BackupConfigApi = StubBackupConfigApi;
        type LocalIndex = SqliteLocalIndex;
        type LocalDeviceApi = StubLocalDeviceApi;
        type RemoteStorageApi = StubRemoteStorageApi;
        type RemoteFileVersionApi = MockFileVersionApi;
        type ChunkApi = MockChunkApi;
        type BackupJobApi = StubBackupJobApi;

        fn clone_env(&self) -> Self {
            self.clone()
        }
        fn user_api(&self) -> &Self::UserApi {
            &StubUserApi
        }
        fn backup_config_api(&self) -> &Self::BackupConfigApi {
            &StubBackupConfigApi
        }
        fn local_index(&self) -> &Self::LocalIndex {
            &self.local_index
        }
        fn local_device_api(&self) -> &Self::LocalDeviceApi {
            &StubLocalDeviceApi
        }
        fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
            &StubRemoteStorageApi
        }
        fn remote_file_version_api(&self) -> &Self::RemoteFileVersionApi {
            &self.file_version_api
        }
        fn chunk_api(&self) -> &Self::ChunkApi {
            &self.chunk_api
        }
        fn backup_job_api(&self) -> &Self::BackupJobApi {
            &StubBackupJobApi
        }
    }

    fn make_candidate(file_path: &str, size: i64) -> ClientBackupCandidate {
        ClientBackupCandidate {
            path: file_path.to_string(),
            size,
            mtime: Utc::now(),
            base_version: None,
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: vec![7, 8, 9],
            remote_file_id: None,
        }
    }

    async fn make_env() -> TestEnv {
        TestEnv {
            file_version_api: MockFileVersionApi::new(),
            chunk_api: MockChunkApi::new(),
            local_index: SqliteLocalIndex::open_in_memory().await.unwrap(),
        }
    }

    /// Drains a `backup_file` event stream for the happy path: asserts `VersionCreated`
    /// is the first event (before any chunk work), then collects the remaining `Chunk`
    /// events in order. Panics on any error or a second `VersionCreated` — tests that
    /// expect an error read the raw receiver directly instead of using this helper.
    async fn drain_events(
        rx: &mut mpsc::Receiver<AppResult<BackupFileEvent>>,
    ) -> (Uuid, u32, Vec<ChunkMeta>) {
        let first = rx
            .recv()
            .await
            .expect("channel closed before any event")
            .expect("first event should not be an error");
        let (file_version_id, version) = match first {
            BackupFileEvent::VersionCreated {
                file_version_id,
                version,
            } => (file_version_id, version),
            BackupFileEvent::Chunk(_) => panic!("expected VersionCreated as the first event"),
        };

        let mut chunks = vec![];
        while let Some(result) = rx.recv().await {
            match result.expect("chunk should succeed") {
                BackupFileEvent::VersionCreated { .. } => {
                    panic!("VersionCreated must only be sent once")
                }
                BackupFileEvent::Chunk(meta) => chunks.push(meta),
            }
        }
        (file_version_id, version, chunks)
    }

    #[tokio::test]
    async fn test_backup_small_file_single_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("small.txt");
        let data = b"hello world backup test";
        std::fs::write(&file_path, data).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage.clone(),
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );

        let (_, _, chunks) = drain_events(&mut rx).await;

        assert_eq!(chunks.len(), 1);
        assert_eq!(chunks[0].index, 0);
        assert_eq!(chunks[0].size, data.len() as u32);
        assert!(!chunks[0].deduplicated);
        assert!(chunks[0].uploaded_size > 0);
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 1);
        assert_eq!(storage.stored_keys().len(), 1);
        let key = storage.stored_keys().into_iter().next().unwrap();
        assert!(
            key.starts_with(&format!("{}/", user_id)),
            "storage key should be namespaced under user_id"
        );
    }

    #[tokio::test]
    async fn test_backup_large_file_multiple_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("large.bin");
        let data = vec![0xABu8; 5 * 1024 * 1024];
        std::fs::write(&file_path, &data).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage.clone(),
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );

        let (_, _, chunks) = drain_events(&mut rx).await;

        assert!(chunks.len() >= 2);
        for (i, chunk) in chunks.iter().enumerate() {
            assert_eq!(chunk.index, i as u32);
        }
        let total_size: u32 = chunks.iter().map(|c| c.size).sum();
        assert_eq!(total_size, data.len() as u32);
        assert!(!chunks[0].deduplicated);
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), chunks.len());
        assert!(!storage.stored_keys().is_empty());
    }

    #[tokio::test]
    async fn test_backup_deduplicates_existing_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("dedup.txt");
        let data = b"dedup test content";
        std::fs::write(&file_path, data).unwrap();

        let env = make_env().await;
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let storage = MockStorage::new();
        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage.clone(),
            candidate.clone(),
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek.clone(),
            ServerVersionCache::new(),
        );
        while let Some(result) = rx.recv().await {
            result.unwrap();
        }

        let keys = storage.stored_keys();
        assert_eq!(keys.len(), 1);
        let storage_with_existing = MockStorage::with_existing_key(&keys[0]);

        let mut rx2 = backup_file(
            env.clone(),
            storage_with_existing,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );
        let (_, _, second_chunks) = drain_events(&mut rx2).await;

        assert_eq!(second_chunks.len(), 1);
        assert!(second_chunks[0].deduplicated);
        assert_eq!(second_chunks[0].uploaded_size, 0);
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn test_backup_reuploads_stale_s3_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("stale.txt");
        let data = b"stale chunk test content";
        std::fs::write(&file_path, data).unwrap();

        let env1 = make_env().await;
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let storage = MockStorage::new();
        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env1.clone(),
            storage.clone(),
            candidate.clone(),
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek.clone(),
            ServerVersionCache::new(),
        );
        while let Some(result) = rx.recv().await {
            result.unwrap();
        }
        let keys = storage.stored_keys();
        assert_eq!(keys.len(), 1);

        let env2 = make_env().await;
        let storage_with_existing = MockStorage::with_existing_key(&keys[0]);
        let mut rx2 = backup_file(
            env2.clone(),
            storage_with_existing,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );
        let (_, _, chunks) = drain_events(&mut rx2).await;

        assert_eq!(chunks.len(), 1);
        assert!(!chunks[0].deduplicated);
        assert_eq!(env2.chunk_api.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn test_backup_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("empty.txt");
        std::fs::File::create(&file_path).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), 0);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage.clone(),
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );
        let (_, _, chunks) = drain_events(&mut rx).await;

        assert_eq!(chunks.len(), 0);
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 0);
        assert_eq!(storage.stored_keys().len(), 0);
    }

    #[tokio::test]
    async fn test_backup_nonexistent_file_returns_error() {
        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate("/tmp/nonexistent_backup_test_file_xyz.bin", 100);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env,
            storage,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );

        let mut got_error = false;
        while let Some(result) = rx.recv().await {
            if result.is_err() {
                got_error = true;
                break;
            }
        }
        assert!(got_error);
    }

    #[tokio::test]
    async fn test_file_version_created_with_correct_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("meta.txt");
        let data = b"metadata test";
        std::fs::write(&file_path, data).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let candidate = ClientBackupCandidate {
            path: file_path.to_str().unwrap().to_string(),
            size: data.len() as i64,
            mtime: Utc::now(),
            base_version: Some(3),
            encrypted_name: vec![10, 20],
            encrypted_name_nonce: vec![30, 40],
            blind_index: vec![50, 60],
            remote_file_id: None,
        };

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );
        while rx.recv().await.is_some() {}

        let created = env.file_version_api.created.lock().unwrap();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].device_id, device_id);
        assert_eq!(created[0].storage_id, storage_id);
        assert_eq!(created[0].base_version, Some(3));
        assert_eq!(created[0].size, data.len() as i64);
        assert_eq!(created[0].status, FileVersionStatus::Uploading);
        assert_eq!(created[0].encrypted_name, vec![10, 20]);
        assert_eq!(created[0].name_nonce, vec![30, 40]);
        assert_eq!(created[0].name_blind_index, vec![50, 60]);
    }

    #[tokio::test]
    async fn test_chunk_entries_have_correct_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("chunks_meta.bin");
        let data = vec![0x42u8; 5 * 1024 * 1024];
        std::fs::write(&file_path, &data).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);

        let user_id = Uuid::now_v7();
        let mut rx = backup_file(
            env.clone(),
            storage,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );
        while let Some(r) = rx.recv().await {
            r.unwrap();
        }

        let created_chunks = env.chunk_api.created.lock().unwrap();
        assert!(created_chunks.len() >= 2);
        for (i, chunk) in created_chunks.iter().enumerate() {
            assert_eq!(chunk.chunk_index, i as i32);
            assert_eq!(chunk.storage_id, storage_id);
        }
        let total_size: u64 = created_chunks.iter().map(|c| c.size).sum();
        assert_eq!(total_size, data.len() as u64);
    }

    #[tokio::test]
    async fn test_backup_file_emits_version_created_before_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("order.txt");
        let data = b"order test content";
        std::fs::write(&file_path, data).unwrap();

        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let user_id = Uuid::now_v7();

        let mut rx = backup_file(
            env.clone(),
            storage,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );

        // The very first event on the channel must be VersionCreated, before any
        // chunk work has happened — callers rely on this to record the real
        // file_version_id/version before any chunk data hits the wire.
        let first = rx
            .recv()
            .await
            .expect("expected an event")
            .expect("first event should not be an error");
        match first {
            BackupFileEvent::VersionCreated { version, .. } => assert_eq!(version, 1),
            BackupFileEvent::Chunk(_) => {
                panic!("VersionCreated must be sent before any Chunk event")
            }
        }

        let mut saw_chunk = false;
        while let Some(result) = rx.recv().await {
            if let BackupFileEvent::Chunk(_) = result.expect("chunk should succeed") {
                saw_chunk = true;
            }
        }
        assert!(
            saw_chunk,
            "expected at least one Chunk event after VersionCreated"
        );
    }

    #[tokio::test]
    async fn test_backup_file_surfaces_conflict_error_without_chunk_processing() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("conflict.txt");
        let data = b"conflict test content";
        std::fs::write(&file_path, data).unwrap();

        // The mock file-version API always returns 409 Conflict — simulating a
        // stale base_version. No chunk work should ever happen in this case.
        let env = TestEnv {
            file_version_api: MockFileVersionApi::new_always_conflicting(),
            chunk_api: MockChunkApi::new(),
            local_index: SqliteLocalIndex::open_in_memory().await.unwrap(),
        };
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let candidate = make_candidate(file_path.to_str().unwrap(), data.len() as i64);
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let user_id = Uuid::now_v7();

        let mut rx = backup_file(
            env.clone(),
            storage,
            candidate,
            Uuid::now_v7(),
            device_id,
            storage_id,
            user_id,
            dek,
            ServerVersionCache::new(),
        );

        let first = rx.recv().await.expect("expected a conflict event");
        assert!(
            matches!(first, Err(AppError::Conflict { .. })),
            "expected a Conflict error, got {:?}",
            first
        );
        assert!(
            rx.recv().await.is_none(),
            "no chunk events should be sent after a version-creation conflict"
        );
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 0);
    }

    /// Same inputs must always derive the same key (so a crashed/restarted backup
    /// run is recognized as a retry of the same intent), and any changed input
    /// must derive a different key (so genuinely different requests never collide).
    #[test]
    fn test_create_file_version_idempotency_key_is_deterministic() {
        let backup_config_id = Uuid::now_v7();
        let blind_index = vec![1, 2, 3, 4];

        let key_a = file_version_idempotency_key(backup_config_id, &blind_index, Some(2));
        let key_b = file_version_idempotency_key(backup_config_id, &blind_index, Some(2));
        assert_eq!(key_a, key_b, "identical inputs must derive identical keys");

        let key_different_base_version =
            file_version_idempotency_key(backup_config_id, &blind_index, Some(3));
        assert_ne!(key_a, key_different_base_version);

        let key_different_config =
            file_version_idempotency_key(Uuid::now_v7(), &blind_index, Some(2));
        assert_ne!(key_a, key_different_config);

        let key_none_base_version =
            file_version_idempotency_key(backup_config_id, &blind_index, None);
        assert_ne!(key_a, key_none_base_version);
    }

    /// Golden: a legacy chunk's object name is `{user_id}/{hex(SHA-256)}` of the
    /// plaintext, with the exact fixture values. GC and restore look objects up
    /// by this name, so it must not change for legacy chunks.
    #[test]
    fn legacy_chunk_object_key_golden() {
        use crate::test_fixtures::legacy::{
            CHUNK_OBJECT_KEY, CHUNK_PLAINTEXT, CHUNK_SHA256_HEX, USER_ID,
        };
        use sha2::{Digest, Sha256};

        let hash: [u8; 32] = Sha256::digest(CHUNK_PLAINTEXT).into();
        assert_eq!(hex::encode(hash), CHUNK_SHA256_HEX);
        assert_eq!(chunk_object_key(USER_ID, &hash).as_str(), CHUNK_OBJECT_KEY);
    }

    /// Golden: the chunk registration idempotency key for fixed inputs (UUIDv5 of
    /// `chunk:{version_id}:{index}:{hex(hash)}` in the OID namespace). The value
    /// was computed independently (Python `uuid.uuid5`). A retry after an app
    /// update must still send the same key for a legacy chunk.
    #[test]
    fn legacy_chunk_idempotency_key_golden() {
        use crate::test_fixtures::legacy::{CHUNK_SHA256_HEX, unhex};

        let version_id = Uuid::from_u128(0x0190a1b2_c3d4_7e5f_8a9b_0c1d2e3f4a5c);
        let hash: [u8; 32] = unhex(CHUNK_SHA256_HEX)
            .try_into()
            .expect("fixture hash is 32 bytes");
        assert_eq!(
            chunk_idempotency_key(version_id, 3, &hash).to_string(),
            "419a23a0-e0b2-5ae2-be3d-e24d1e304276"
        );
    }

    /// See `test_create_file_version_idempotency_key_is_deterministic` for why
    /// determinism (not randomness) matters here.
    #[test]
    fn test_register_chunk_idempotency_key_is_deterministic() {
        let file_version_id = Uuid::now_v7();
        let hash = [7u8; 32];

        let key_a = chunk_idempotency_key(file_version_id, 0, &hash);
        let key_b = chunk_idempotency_key(file_version_id, 0, &hash);
        assert_eq!(key_a, key_b, "identical inputs must derive identical keys");

        let key_different_index = chunk_idempotency_key(file_version_id, 1, &hash);
        assert_ne!(key_a, key_different_index);

        let mut different_hash = hash;
        different_hash[0] ^= 0xFF;
        let key_different_hash = chunk_idempotency_key(file_version_id, 0, &different_hash);
        assert_ne!(key_a, key_different_hash);
    }

    // ── Local index behind the server ──────────────────────────────────
    //
    // The tests below run `create_file_version` / `backup_file` against
    // `FakeVersionServer`, which applies the server's idempotency and
    // base_version checks with the server's exact messages.

    use FakeRow::{Bin, Deleted, Live};

    /// Blind index of the file used by the version-conflict tests.
    const BLIND: [u8; 3] = [7, 8, 9];

    /// Environment whose file-version API is the given fake server.
    async fn env_with_server(server: FakeVersionServer) -> TestEnv {
        TestEnv {
            file_version_api: MockFileVersionApi::with_server(server),
            chunk_api: MockChunkApi::new(),
            local_index: SqliteLocalIndex::open_in_memory().await.unwrap(),
        }
    }

    /// Candidate for `BLIND` with the given local base version; the scan-time
    /// fields (size, mtime, encrypted name) are fixed so tests can vary them.
    fn conflict_candidate(
        path: &str,
        size: i64,
        base_version: Option<u32>,
    ) -> ClientBackupCandidate {
        ClientBackupCandidate {
            path: path.to_string(),
            size,
            mtime: Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap(),
            base_version,
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: BLIND.to_vec(),
            remote_file_id: None,
        }
    }

    /// Writes a small real file so `backup_file` has something to chunk and upload.
    fn write_file(dir: &tempfile::TempDir, name: &str, data: &[u8]) -> String {
        let path = dir.path().join(name);
        std::fs::write(&path, data).unwrap();
        path.to_str().unwrap().to_string()
    }

    /// Index lost or rebuilt: the local index has no version (base None) while the
    /// server has versions 1..3. The first request is refused (base mismatch), the
    /// server's latest version 3 is adopted, and the file is uploaded in full as
    /// the new version 4. Existing versions are untouched.
    #[tokio::test]
    async fn empty_index_with_existing_server_versions_uploads_a_new_version() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"content after the index was rebuilt";
        let path = write_file(&dir, "a.txt", data);
        let server =
            FakeVersionServer::default().with_rows(&BLIND, &[(1, Live), (2, Live), (3, Live)]);
        let env = env_with_server(server).await;
        let config_id = Uuid::now_v7();

        let mut rx = backup_file(
            env.clone(),
            MockStorage::new(),
            conflict_candidate(&path, data.len() as i64, None),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Dek::generate().unwrap(),
            ServerVersionCache::new(),
        );
        let (_, version, chunks) = drain_events(&mut rx).await;

        // A real new version with its data uploaded, not a "mark as done".
        assert_eq!(version, 4);
        assert_eq!(chunks.len(), 1);
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 1);

        // Two attempts: the refused one with base None, the retry with base 3
        // and the retry-only key.
        let created = env.file_version_api.created.lock().unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(created[0].base_version, None);
        assert_eq!(created[1].base_version, Some(3));
        assert_eq!(
            created[1].idempotency_key,
            adopted_version_idempotency_key(
                config_id,
                &BLIND,
                Some(3),
                data.len() as i64,
                created[1].local_file_updated_at
            )
        );
        drop(created);

        // Versions 1..3 are still there, plus the new one.
        let server = env.file_version_api.server();
        assert_eq!(
            server.rows[&BLIND.to_vec()],
            vec![(1, Live), (2, Live), (3, Live), (4, Live)]
        );
    }

    /// Stale index: the local index says version 2 but the server is at 5. The
    /// retry adopts 5 and the server assigns 6.
    #[tokio::test]
    async fn stale_index_adopts_the_server_latest_version() {
        let server = FakeVersionServer::default().with_rows(
            &BLIND,
            &[(1, Live), (2, Live), (3, Live), (4, Live), (5, Live)],
        );
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(2)),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("the retry with the adopted version is accepted");

        assert_eq!(version, 6);
        let created = env.file_version_api.created.lock().unwrap();
        assert_eq!(created.len(), 2);
        assert_eq!(created[1].base_version, Some(5));
    }

    /// Interrupted upload, then the file changes.
    ///
    /// Run 1 created version 3 (status Uploading) from base 2 and then stopped,
    /// so the index still says 2. Without recovery, run 2 sends the same key
    /// (same file, same base 2) with a different body (new size, mtime, name
    /// nonce), and the server refuses it as a reused key on every run. With
    /// recovery the server's version 3 is adopted and the file becomes version 4;
    /// the unfinished version 3 is kept as it is, never overwritten.
    #[tokio::test]
    async fn interrupted_upload_then_edit_recovers_instead_of_failing_every_run() {
        let server = FakeVersionServer::default().with_rows(&BLIND, &[(1, Live), (2, Live)]);
        let env = env_with_server(server).await;
        let config_id = Uuid::now_v7();
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        // Run 1: version 3 is created, then the app stops before the upload ends.
        let before_edit = conflict_candidate("/unused", 100, Some(2));
        let (_, v3) = create_file_version(
            &env,
            &before_edit,
            config_id,
            device_id,
            storage_id,
            &ServerVersionCache::new(),
        )
        .await
        .unwrap();
        assert_eq!(v3, 3);

        // The file is edited. The scan gives it a new size, mtime and name nonce;
        // the index still says base 2 because run 1 never finished.
        let mut after_edit = before_edit.clone();
        after_edit.size = 250;
        after_edit.mtime += chrono::Duration::minutes(5);
        after_edit.encrypted_name_nonce = vec![9, 9, 9];

        // Confirms the failure mode: the plain request alone is refused as a reused
        // key, and it would be refused the same way on every later run.
        let key = file_version_idempotency_key(config_id, &BLIND, Some(2));
        let plain = send_create_file_version(
            &env,
            &after_edit,
            config_id,
            device_id,
            storage_id,
            Some(2),
            key,
        )
        .await;
        assert_eq!(
            classify_version_conflict(&plain.unwrap_err()),
            Some(VersionConflict::IdempotencyKeyReused)
        );

        // Run 2 with recovery: version 3 is adopted and the edit becomes version 4.
        let (_, v4) = create_file_version(
            &env,
            &after_edit,
            config_id,
            device_id,
            storage_id,
            &ServerVersionCache::new(),
        )
        .await
        .expect("recovered");
        assert_eq!(v4, 4);
        assert_eq!(
            env.file_version_api.server().rows[&BLIND.to_vec()],
            vec![(1, Live), (2, Live), (3, Live), (4, Live)],
            "the unfinished version 3 stays; nothing is overwritten or removed"
        );
    }

    /// Interrupted upload without an edit: the same request is sent again and
    /// the server replays its stored answer (same version id). No conflict, so
    /// the version list is never read.
    #[tokio::test]
    async fn interrupted_upload_without_edit_replays_without_reading_versions() {
        let server = FakeVersionServer::default().with_rows(&BLIND, &[(1, Live)]);
        let env = env_with_server(server).await;
        let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let candidate = conflict_candidate("/unused", 100, Some(1));

        let first = create_file_version(
            &env,
            &candidate,
            ids.0,
            ids.1,
            ids.2,
            &ServerVersionCache::new(),
        )
        .await
        .unwrap();
        let again = create_file_version(
            &env,
            &candidate,
            ids.0,
            ids.1,
            ids.2,
            &ServerVersionCache::new(),
        )
        .await
        .unwrap();

        assert_eq!(first, again, "the server replays the same version");
        let server = env.file_version_api.server();
        assert_eq!(server.list_all_calls, 0);
        assert_eq!(server.list_bin_calls, 0);
    }

    /// Server latest lower than local, with a previously used key: the index
    /// says 7, the server only has versions 1..3 (the higher ones were removed),
    /// and the key for base 7 was already used for another request. The first
    /// attempt is refused as a reused key; the server's 3 is adopted even though
    /// it is lower than the local number, and the new version is 4.
    #[tokio::test]
    async fn server_latest_lower_than_local_with_used_key_adopts_the_lower_version() {
        let config_id = Uuid::now_v7();
        let used_key = file_version_idempotency_key(config_id, &BLIND, Some(7));
        let server = FakeVersionServer::default()
            .with_rows(&BLIND, &[(1, Live), (2, Live), (3, Live)])
            .with_used_key(used_key);
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(7)),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("recovered with the server's lower version");

        assert_eq!(version, 4);
        let created = env.file_version_api.created.lock().unwrap();
        assert_eq!(created[0].idempotency_key, used_key);
        assert_eq!(created[1].base_version, Some(3));
        assert_ne!(created[1].idempotency_key, used_key);
    }

    /// Versions in the bin still hold their numbers on the server, so they count:
    /// live versions end at 3 but the bin holds 4..6, so 6 is adopted, not 3.
    #[tokio::test]
    async fn versions_in_the_bin_count_for_the_adopted_version() {
        let config_id = Uuid::now_v7();
        let server = FakeVersionServer::default()
            .with_rows(
                &BLIND,
                &[
                    (1, Live),
                    (2, Live),
                    (3, Live),
                    (4, Bin),
                    (5, Bin),
                    (6, Bin),
                ],
            )
            .with_used_key(file_version_idempotency_key(config_id, &BLIND, Some(5)));
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(5)),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .unwrap();

        assert_eq!(version, 7);
    }

    /// A retry that still conflicts fails the file with a clear message and no
    /// further attempts: the file's newest versions (4..6) were permanently
    /// deleted, which no endpoint lists, so the adopted 3 is refused again.
    /// No chunk is uploaded and no version is created.
    #[tokio::test]
    async fn retry_that_still_conflicts_fails_the_file_clearly() {
        let dir = tempfile::tempdir().unwrap();
        let data = b"unresolvable";
        let path = write_file(&dir, "b.txt", data);
        let config_id = Uuid::now_v7();
        let server = FakeVersionServer::default()
            .with_rows(
                &BLIND,
                &[
                    (1, Live),
                    (2, Live),
                    (3, Live),
                    (4, Deleted),
                    (5, Deleted),
                    (6, Deleted),
                ],
            )
            .with_used_key(file_version_idempotency_key(config_id, &BLIND, Some(5)));
        let env = env_with_server(server).await;

        let mut rx = backup_file(
            env.clone(),
            MockStorage::new(),
            conflict_candidate(&path, data.len() as i64, Some(5)),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Dek::generate().unwrap(),
            ServerVersionCache::new(),
        );

        match rx.recv().await {
            Some(Err(AppError::Conflict { message, .. })) => {
                assert_eq!(message, UNRESOLVED_VERSION_CONFLICT_MESSAGE)
            }
            other => panic!("expected the unresolved conflict, got {other:?}"),
        }
        assert!(rx.recv().await.is_none(), "no VersionCreated, no chunks");
        assert_eq!(
            env.file_version_api.created.lock().unwrap().len(),
            2,
            "exactly one retry"
        );
        assert!(env.chunk_api.created.lock().unwrap().is_empty());
        assert_eq!(
            env.file_version_api.server().rows[&BLIND.to_vec()].len(),
            6,
            "no version was added or removed"
        );
    }

    /// A base mismatch where the server lists exactly the base we sent (here:
    /// nothing at all, every version deleted) can't be fixed by sending that base
    /// again, so there is no retry: one attempt, then the clear message.
    #[tokio::test]
    async fn base_mismatch_with_nothing_new_to_adopt_does_not_retry() {
        let server = FakeVersionServer::default().with_rows(&BLIND, &[(1, Deleted)]);
        let env = env_with_server(server).await;

        let err = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, None),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, AppError::Conflict { ref message, .. } if message == UNRESOLVED_VERSION_CONFLICT_MESSAGE)
        );
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
    }

    /// New client, old server: the conflict has only the message, so the
    /// client lists the folder's versions (once) to find the latest one.
    #[tokio::test]
    async fn old_server_conflict_falls_back_to_listing_versions() {
        let server = FakeVersionServer::default().with_rows(&BLIND, &[(1, Live), (2, Live)]);
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(1)),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("recovered through the version list");

        assert_eq!(version, 3);
        let server = env.file_version_api.server();
        assert_eq!(server.list_all_calls, 1);
        assert_eq!(server.list_bin_calls, 1);
    }

    /// New client, new server, stale index: the base mismatch carries the
    /// server's latest version (5), which is adopted directly. The folder's
    /// versions are never listed.
    #[tokio::test]
    async fn new_server_base_mismatch_adopts_reported_version_without_listing() {
        let server = FakeVersionServer::default()
            .with_rows(
                &BLIND,
                &[(1, Live), (2, Live), (3, Live), (4, Live), (5, Live)],
            )
            .reporting_conflict_details();
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(2)),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("the retry with the reported version is accepted");

        assert_eq!(version, 6);
        let created = env.file_version_api.created.lock().unwrap();
        assert_eq!(created.len(), 2, "one refused attempt, one retry");
        assert_eq!(created[1].base_version, Some(5));
        drop(created);
        let server = env.file_version_api.server();
        assert_eq!(server.list_all_calls, 0);
        assert_eq!(server.list_bin_calls, 0);
    }

    /// New server, reused idempotency key: the conflict carries the latest
    /// version (3, lower than the local 7), which is adopted without listing.
    #[tokio::test]
    async fn new_server_reused_key_adopts_reported_version_without_listing() {
        let config_id = Uuid::now_v7();
        let used_key = file_version_idempotency_key(config_id, &BLIND, Some(7));
        let server = FakeVersionServer::default()
            .with_rows(&BLIND, &[(1, Live), (2, Live), (3, Live)])
            .with_used_key(used_key)
            .reporting_conflict_details();
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(7)),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("recovered with the reported version");

        assert_eq!(version, 4);
        assert_eq!(
            env.file_version_api.created.lock().unwrap()[1].base_version,
            Some(3)
        );
        assert_eq!(env.file_version_api.server().list_all_calls, 0);
    }

    /// The server's number counts versions no endpoint lists (here 4..6 were
    /// permanently deleted). An old server can't resolve this (see
    /// `retry_that_still_conflicts_fails_the_file_clearly`); with the reported
    /// version the retry uses 6 and the file becomes version 7. Versions 1..3
    /// are untouched.
    #[tokio::test]
    async fn new_server_reported_version_counts_versions_no_endpoint_lists() {
        let config_id = Uuid::now_v7();
        let server = FakeVersionServer::default()
            .with_rows(
                &BLIND,
                &[
                    (1, Live),
                    (2, Live),
                    (3, Live),
                    (4, Deleted),
                    (5, Deleted),
                    (6, Deleted),
                ],
            )
            .with_used_key(file_version_idempotency_key(config_id, &BLIND, Some(5)))
            .reporting_conflict_details();
        let env = env_with_server(server).await;

        let (_, version) = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, Some(5)),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .expect("resolved with the reported version");

        assert_eq!(version, 7);
        let server = env.file_version_api.server();
        assert_eq!(server.rows[&BLIND.to_vec()].len(), 7, "only one row added");
        assert_eq!(server.list_all_calls, 0);
    }

    /// A retired device on a new server is still not a version conflict: no
    /// code is sent for it, so it reaches the caller unchanged.
    #[tokio::test]
    async fn new_server_retired_device_conflict_is_not_retried() {
        let server = FakeVersionServer {
            retired_device: true,
            reports_conflict_details: true,
            ..Default::default()
        };
        let env = env_with_server(server).await;

        let err = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, None),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .unwrap_err();

        assert!(
            matches!(err, AppError::Conflict { ref message, .. } if message == api_types::local_device::RETIRED_DEVICE_MESSAGE),
            "got {err:?}"
        );
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
    }

    /// A retired device is a conflict too, but not a version conflict: it reaches
    /// the caller unchanged, with one attempt and without reading the version list.
    #[tokio::test]
    async fn retired_device_conflict_is_not_retried() {
        let server = FakeVersionServer {
            retired_device: true,
            ..Default::default()
        };
        let env = env_with_server(server).await;

        let err = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, None),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .unwrap_err();

        assert!(matches!(err, AppError::Conflict { ref message, .. }
            if message == api_types::local_device::RETIRED_DEVICE_MESSAGE));
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
        assert_eq!(env.file_version_api.server().list_all_calls, 0);
    }

    /// A plan limit is never retried and never triggers a version read.
    #[tokio::test]
    async fn limit_reached_is_not_retried() {
        let server = FakeVersionServer {
            limit_reached: true,
            ..Default::default()
        };
        let env = env_with_server(server).await;

        let err = create_file_version(
            &env,
            &conflict_candidate("/unused", 10, None),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &ServerVersionCache::new(),
        )
        .await
        .unwrap_err();

        assert!(matches!(err, AppError::LimitReached { .. }), "got {err:?}");
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 1);
        assert_eq!(env.file_version_api.server().list_all_calls, 0);
    }

    /// The version list is read once per job, however many files conflict: the
    /// cache is shared, so three conflicting files cause one read of each list.
    #[tokio::test]
    async fn version_list_is_read_once_for_many_conflicting_files() {
        let blinds: [&[u8]; 3] = [&[1], &[2], &[3]];
        let mut server = FakeVersionServer::default();
        for b in blinds {
            server = server.with_rows(b, &[(1, Live), (2, Live)]);
        }
        let env = env_with_server(server).await;
        let cache = ServerVersionCache::new();
        let config_id = Uuid::now_v7();

        for b in blinds {
            let mut candidate = conflict_candidate("/unused", 10, None);
            candidate.blind_index = b.to_vec();
            let (_, version) = create_file_version(
                &env,
                &candidate,
                config_id,
                Uuid::now_v7(),
                Uuid::now_v7(),
                &cache,
            )
            .await
            .unwrap();
            assert_eq!(version, 3);
        }

        let server = env.file_version_api.server();
        assert_eq!(server.list_all_calls, 1);
        assert_eq!(server.list_bin_calls, 1);
    }

    /// If reading the version list fails, the file fails with that reason, and the
    /// failure is remembered for the job: a second conflicting file doesn't read again.
    #[tokio::test]
    async fn failed_version_read_fails_the_file_and_is_not_repeated() {
        let mut server = FakeVersionServer::default().with_rows(&BLIND, &[(1, Live)]);
        server.fail_listing = true;
        let env = env_with_server(server).await;
        let cache = ServerVersionCache::new();
        let candidate = conflict_candidate("/unused", 10, None);
        let ids = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        for _ in 0..2 {
            let err = create_file_version(&env, &candidate, ids.0, ids.1, ids.2, &cache)
                .await
                .unwrap_err();
            assert!(matches!(err, AppError::Network { .. }), "got {err:?}");
        }
        assert_eq!(env.file_version_api.server().list_all_calls, 1);
        // Nothing was retried without a version to adopt.
        assert_eq!(env.file_version_api.created.lock().unwrap().len(), 2);
    }

    /// The retry key can never equal a key the normal path would send for the
    /// same file, whatever base version that path used.
    #[test]
    fn adopted_key_never_matches_a_normal_key() {
        let config_id = Uuid::now_v7();
        let mtime = Utc.with_ymd_and_hms(2026, 5, 1, 12, 0, 0).unwrap();
        for base in [None, Some(1), Some(3), Some(42)] {
            let adopted = adopted_version_idempotency_key(config_id, &BLIND, base, 10, mtime);
            for normal_base in [None, Some(1), Some(3), Some(42)] {
                assert_ne!(
                    adopted,
                    file_version_idempotency_key(config_id, &BLIND, normal_base)
                );
            }
        }
    }
}
