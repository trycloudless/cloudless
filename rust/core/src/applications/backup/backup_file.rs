use std::{collections::HashMap, path::PathBuf, time::Instant};

use api_types::{
    chunk::{
        ChunkObjectStoreMeta, ChunkStatus, ChunkStatusWithTime, ChunkStorageMeta,
        CreateChunkRequest, CreateChunkResponse, UpdateChunkStorageMetaRequest,
    },
    error::ApiError,
    remote_file_version::{
        CreateFileVersionRequest, FileVersionStatus, UpdateFileVersionStatusRequest,
    },
    restore_file_info::GetFileVersionChunksRequest,
};
use chrono::Utc;
use tokio::sync::mpsc;
use tracing::{debug, trace, warn};
use uuid::Uuid;

use crate::{
    adapters::{
        fixed_size_chunker::{BACKUP_CHUNK_SIZE, FixedSizeChunker},
        zstd_compressor::ZstdCompressor,
    },
    applications::backup::{
        api_retry::{ApiRetry, RepeatSafety, api_failure},
        chunk_lock::chunk_locks,
        env::BackupEnv,
        version_conflict::{
            ServerVersionCache, UNRESOLVED_VERSION_CONFLICT_MESSAGE, VersionConflict,
            adopted_version_idempotency_key, classify_version_conflict, reported_latest_version,
        },
    },
    domain::{
        chunk_codec::ChunkCodec,
        chunk_format_v2::{CHUNK_ID_LEN, ChunkIdScheme, ChunkKeysV2, seal_chunk_v2},
        dek::Dek,
    },
    model::app_error::AppError,
    model::backup_candidate::ClientBackupCandidate,
    model::base::{AppResult, BackupFileEvent, Chunk, ChunkMeta},
    model::file::ObjectKey,
    model::timing::FileBackupTimings,
    ports::{
        AsyncChunker, Compressor,
        api::chunk_api_port::ChunkApiPort,
        api::remote_file_version_api_port::RemoteFileVersionApiPort,
        api::{ApiClientError, ApiResult},
        storage::StoragePort,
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
///
/// `chunk_id` is the id the chunk is registered under: the keyed v2 id for chunks
/// this app writes, the plaintext SHA-256 for legacy chunks.
fn chunk_idempotency_key(
    remote_file_version_id: Uuid,
    chunk_index: i32,
    chunk_id: &[u8; CHUNK_ID_LEN],
) -> Uuid {
    let name = format!(
        "chunk:{}:{}:{}",
        remote_file_version_id,
        chunk_index,
        hex::encode(chunk_id)
    );
    Uuid::new_v5(&Uuid::NAMESPACE_OID, name.as_bytes())
}

/// The storage object name of a chunk: `{user_id}/{hex(chunk_id)}`.
///
/// `chunk_id` is the keyed v2 id for chunks this app writes (legacy chunks were
/// named by the plaintext SHA-256). Flat on purpose (one level under the user
/// id): OneDrive and Dropbox list objects as `{user_id}/{name}`, and GC deletes by this
/// exact key from `storage_meta.key`.
fn chunk_object_key(user_id: Uuid, chunk_id: &[u8; CHUNK_ID_LEN]) -> ObjectKey {
    ObjectKey::new(format!("{}/{}", user_id, hex::encode(chunk_id)))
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
    // Creating a version is idempotent (deterministic key, same request), so a
    // network failure is retried.
    let retry = server_versions.api_retry();
    let first_attempt = retry
        .call("create_file_version", RepeatSafety::Repeatable, || {
            send_create_file_version(
                env,
                candidate,
                backup_config_id,
                device_id,
                storage_id,
                candidate.base_version,
                idempotency_key,
            )
        })
        .await;
    let error = match first_attempt {
        Ok(created) => return Ok(created),
        Err(error) => error,
    };
    let Some(conflict) = classify_version_conflict(&error) else {
        return Err(api_failure(error));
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
    match retry
        .call("create_file_version", RepeatSafety::Repeatable, || {
            send_create_file_version(
                env,
                candidate,
                backup_config_id,
                device_id,
                storage_id,
                adopted,
                retry_key,
            )
        })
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
            None => Err(api_failure(retry_error)),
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
    trace!(
        version = response.version,
        version_id = %response.id,
        "File version created"
    );
    Ok((response.id, response.version))
}

/// Uploads one chunk as a v2 object unless an object with its name already exists.
///
/// The name is derived from the keyed chunk id, so an existing object is the same
/// plaintext under the same DEK and the upload is skipped (deduplicated). Whether
/// the existing object is actually readable is decided by the DB row, not by
/// storage: see the stale-object handling in [`backup_file`].
///
/// Returns `(uploaded_size, deduplicated)`; `uploaded_size` is 0 when deduplicated.
async fn upload_or_deduplicate_chunk(
    storage: &dyn StoragePort,
    compressor: &ZstdCompressor,
    keys: &ChunkKeysV2,
    chunk_id: &[u8; CHUNK_ID_LEN],
    key: &ObjectKey,
    data: &[u8],
) -> AppResult<(u32, bool)> {
    if storage.exists(key).await? {
        trace!(key = %key.as_str(), "Chunk deduplicated (exists in storage)");
        return Ok((0u32, true));
    }
    let size = put_v2_object(storage, compressor, keys, chunk_id, key, data).await?;
    trace!(key = %key.as_str(), uploaded_size = size, original_size = data.len(), "Chunk uploaded");
    Ok((size, false))
}

/// Compresses `data` with zstd, seals it as a complete v2 object and writes it in
/// one put. Returns the object size.
///
/// A v2 object carries its own nonce in its header, so the object alone is
/// enough to read it back: the DB row needs no encryption metadata, and a later
/// write of the same chunk can never leave a row that points at the wrong nonce.
async fn put_v2_object(
    storage: &dyn StoragePort,
    compressor: &ZstdCompressor,
    keys: &ChunkKeysV2,
    chunk_id: &[u8; CHUNK_ID_LEN],
    key: &ObjectKey,
    data: &[u8],
) -> AppResult<u32> {
    let compressed = compressor.compress(data)?;
    let object = seal_chunk_v2(keys, ChunkIdScheme::HmacSha256, chunk_id, &compressed)?;
    let size = object.len() as u32;
    storage.put(key, object).await?;
    Ok(size)
}

/// The storage metadata registered for a v2 chunk: its object name and id, and
/// no encryption metadata (the object's header holds the nonce).
fn v2_storage_meta(storage_key: &ObjectKey, chunk_id: &[u8; CHUNK_ID_LEN]) -> ChunkStorageMeta {
    ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
        key: storage_key.as_str().to_string(),
        hash: hex::encode(chunk_id),
        encryption: None,
    })
}

/// Registers a processed chunk in the API server under its keyed chunk id.
///
/// After a chunk has been uploaded (or deduplicated), this creates the chunk row
/// (keyed by `(chunk_id, user, storage)`) and claims slot `chunk_index` of the
/// file version for it. Returns the raw API result so the caller can tell a
/// conflict on that slot apart from other failures (see [`adopt_registered_slot`]).
///
/// A network failure is retried by `retry` with the same request: its status
/// history carries a timestamp that is part of the server's idempotency
/// fingerprint, so a rebuilt request would be refused as a different payload
/// for the same key after a lost answer.
#[allow(
    clippy::too_many_arguments,
    reason = "the chunk's identity, its slot and the job's retry policy"
)]
async fn register_chunk<E: BackupEnv>(
    env: &E,
    retry: &ApiRetry,
    chunk_id: &[u8; CHUNK_ID_LEN],
    size: usize,
    storage_key: &ObjectKey,
    storage_id: Uuid,
    file_version_id: Uuid,
    chunk_index: i32,
) -> ApiResult<CreateChunkResponse> {
    let create_chunk_request = CreateChunkRequest {
        hash: chunk_id.to_vec(),
        size: size as u64,
        storage_id,
        remote_file_version_id: file_version_id,
        chunk_index,
        storage_meta: v2_storage_meta(storage_key, chunk_id),
        status_history: vec![ChunkStatusWithTime {
            timestamp: Utc::now(),
            status: ChunkStatus::Verified,
        }],
        idempotency_key: chunk_idempotency_key(file_version_id, chunk_index, chunk_id),
    };
    let response = retry
        .call("create_chunk", RepeatSafety::Repeatable, || {
            env.chunk_api().create(create_chunk_request.clone())
        })
        .await?;
    trace!(
        chunk_index,
        storage_key = %storage_key.as_str(),
        existed_in_db = response.existed_in_db,
        "Chunk registered"
    );
    Ok(response)
}

/// Chunk ids already registered for one file version, by chunk index.
///
/// Read from the server at most once per file, the first time a chunk
/// registration is refused with a conflict.
type RegisteredSlots = HashMap<i32, Vec<u8>>;

/// What a file version's slot holds, compared with the chunk being registered.
#[derive(Debug, PartialEq, Eq)]
enum SlotState {
    /// The slot holds exactly this plaintext, under the returned chunk id
    /// (legacy SHA-256 or keyed v2 id).
    Same([u8; CHUNK_ID_LEN]),
    /// The slot holds other bytes: an earlier attempt cut the file differently
    /// (another chunk size) or read other content.
    Other,
    /// Nothing is registered at this index.
    Empty,
}

/// Decides what a chunk index already registered for this file version holds,
/// compared with `data`, reading the version's chunks from the server once.
///
/// This is the resume path: a retried file version replays the same version id
/// (its idempotency key is deterministic), and an earlier attempt may have
/// registered some of its chunks already, possibly under a different chunk id
/// for the same bytes (a legacy SHA-256 id written by an older app). The server
/// refuses a different chunk id in a claimed slot, so the slot is kept as it is
/// when its id matches this plaintext under either scheme ([`SlotState::Same`]).
/// A slot with other bytes ([`SlotState::Other`]) can never be completed, so the
/// caller moves the upload to a new version (see [`upload_version_chunks`]).
async fn adopt_registered_slot<E: BackupEnv>(
    env: &E,
    codec: &ChunkCodec,
    slots: &mut Option<RegisteredSlots>,
    file_version_id: Uuid,
    chunk_index: i32,
    data: &[u8],
) -> AppResult<SlotState> {
    if slots.is_none() {
        let response = env
            .chunk_api()
            .get_chunks_for_version(GetFileVersionChunksRequest {
                version_id: file_version_id,
            })
            .await?;
        *slots = Some(
            response
                .chunks
                .into_iter()
                .map(|c| (c.chunk_index, c.hash))
                .collect(),
        );
    }
    let Some(registered) = slots.as_ref().and_then(|s| s.get(&chunk_index)) else {
        return Ok(SlotState::Empty);
    };
    match <[u8; CHUNK_ID_LEN]>::try_from(registered.as_slice()) {
        Ok(id) if codec.plaintext_matches_id(data, &id) => Ok(SlotState::Same(id)),
        _ => Ok(SlotState::Other),
    }
}

/// Reads the chunks registered for `file_version_id` into `slots`, once per
/// file (no-op when already read), retrying a network failure with `retry` (a
/// read). [`adopt_registered_slot`] then works from the cached slots.
async fn read_registered_slots<E: BackupEnv>(
    env: &E,
    retry: &ApiRetry,
    slots: &mut Option<RegisteredSlots>,
    file_version_id: Uuid,
) -> AppResult<()> {
    if slots.is_some() {
        return Ok(());
    }
    let response = retry
        .call("get_chunks_for_version", RepeatSafety::Repeatable, || {
            env.chunk_api()
                .get_chunks_for_version(GetFileVersionChunksRequest {
                    version_id: file_version_id,
                })
        })
        .await
        .map_err(api_failure)?;
    *slots = Some(
        response
            .chunks
            .into_iter()
            .map(|c| (c.chunk_index, c.hash))
            .collect(),
    );
    Ok(())
}

/// Result of [`backup_chunk`] when no error occurred.
#[derive(Debug)]
enum ChunkOutcome {
    /// The chunk is registered in its slot (uploaded, deduplicated or kept).
    Registered(ChunkMeta),
    /// The slot was claimed by an earlier attempt with other bytes, so this
    /// version can never hold the file's current chunks.
    SlotHoldsOtherData,
}

/// True when `error` is a 409 from the server (any conflict code).
fn is_conflict(error: &ApiClientError) -> bool {
    matches!(error, ApiClientError::Api(ApiError::Conflict { .. }))
}

/// Uploads (or deduplicates) and registers one chunk of a file version.
///
/// Every name for the chunk comes from one keyed id,
/// `chunk_id = HMAC(chunk-id key, plaintext)`: the object name, `chunks.hash`,
/// `storage_meta.hash`, the idempotency key and the in-process chunk lock. The
/// object is sealed as v2 and registered with no encryption metadata.
///
/// When the server refuses the registration with a conflict, the version's
/// registered chunks are checked (see [`adopt_registered_slot`]): a slot that
/// already holds this plaintext is kept and the chunk counts as deduplicated; a
/// slot holding other bytes is reported as [`ChunkOutcome::SlotHoldsOtherData`];
/// a conflict on an empty slot fails the chunk with the server's error.
///
/// Storage time (existence check, compress, encrypt, put) is added to
/// `timings.upload` and server time (registration, slot read, metadata patch) to
/// `timings.register`.
#[allow(
    clippy::too_many_arguments,
    reason = "one call site; the arguments are the per-file context of the upload loop"
)]
async fn backup_chunk<E: BackupEnv>(
    env: &E,
    retry: &ApiRetry,
    storage: &dyn StoragePort,
    compressor: &ZstdCompressor,
    codec: &ChunkCodec,
    slots: &mut Option<RegisteredSlots>,
    chunk: &Chunk,
    user_id: Uuid,
    storage_id: Uuid,
    file_version_id: Uuid,
    chunk_index: i32,
    timings: &mut FileBackupTimings,
) -> AppResult<ChunkOutcome> {
    let keys = codec.v2_keys();
    let chunk_id = keys.chunk_id(&chunk.data);
    let object_key = chunk_object_key(user_id, &chunk_id);
    let original_size = chunk.data.len() as u32;

    // A slot known (from an earlier conflict in this file) to hold this plaintext
    // already: nothing to upload or register.
    if let Some(registered) = slots.as_ref().and_then(|s| s.get(&chunk_index))
        && let Ok(registered) = <[u8; CHUNK_ID_LEN]>::try_from(registered.as_slice())
        && codec.plaintext_matches_id(&chunk.data, &registered)
    {
        trace!(chunk_index, "Chunk slot already registered with this data");
        return Ok(ChunkOutcome::Registered(ChunkMeta {
            index: chunk.index,
            hash: registered,
            size: original_size,
            uploaded_size: 0,
            deduplicated: true,
        }));
    }

    // Another job in this app may be uploading the same chunk to the same storage
    // right now. Hold the chunk's lock from the existence check until it is
    // registered, so the same object is not uploaded twice (see `chunk_lock`).
    let _chunk_guard = chunk_locks().lock(storage_id, object_key.as_str()).await;

    let upload_started = Instant::now();
    let (mut uploaded_size, deduplicated) = upload_or_deduplicate_chunk(
        storage,
        compressor,
        keys,
        &chunk_id,
        &object_key,
        &chunk.data,
    )
    .await?;
    timings.upload += upload_started.elapsed();

    let register_started = Instant::now();
    let registered = register_chunk(
        env,
        retry,
        &chunk_id,
        chunk.data.len(),
        &object_key,
        storage_id,
        file_version_id,
        chunk_index,
    )
    .await;
    let response = match registered {
        Ok(response) => {
            timings.register += register_started.elapsed();
            response
        }
        Err(error) if is_conflict(&error) => {
            let slot = match read_registered_slots(env, retry, slots, file_version_id).await {
                Ok(()) => {
                    adopt_registered_slot(
                        env,
                        codec,
                        slots,
                        file_version_id,
                        chunk_index,
                        &chunk.data,
                    )
                    .await
                }
                Err(e) => Err(e),
            };
            timings.register += register_started.elapsed();
            match slot? {
                SlotState::Same(registered) => {
                    warn!(
                        chunk_index,
                        version_id = %file_version_id,
                        "Chunk slot was registered by an earlier attempt with the same data; keeping it"
                    );
                    return Ok(ChunkOutcome::Registered(ChunkMeta {
                        index: chunk.index,
                        hash: registered,
                        size: original_size,
                        uploaded_size,
                        deduplicated: true,
                    }));
                }
                SlotState::Other => {
                    warn!(
                        chunk_index,
                        version_id = %file_version_id,
                        "Chunk slot was registered by an earlier attempt with other data"
                    );
                    return Ok(ChunkOutcome::SlotHoldsOtherData);
                }
                SlotState::Empty => return Err(api_failure(error)),
            }
        }
        Err(error) => return Err(api_failure(error)),
    };

    let mut meta = ChunkMeta {
        index: chunk.index,
        hash: chunk_id,
        size: original_size,
        uploaded_size,
        deduplicated,
    };

    // The object existed in storage but the DB had no row for it (e.g. storage
    // kept objects from an earlier DB lifetime). Storage is untrusted, so the
    // object is replaced: write the whole v2 object first, then patch the row.
    // The fresh row already says the same thing; the patch makes the order
    // explicit and clears any metadata a stale row could carry.
    if deduplicated && !response.existed_in_db {
        warn!(
            chunk_index,
            "Chunk object exists in storage but not in the DB. Re-uploading."
        );
        let reupload_started = Instant::now();
        uploaded_size = put_v2_object(
            storage,
            compressor,
            keys,
            &chunk_id,
            &object_key,
            &chunk.data,
        )
        .await?;
        timings.upload += reupload_started.elapsed();
        let patch_started = Instant::now();
        // An absolute update of the row: safe to repeat.
        retry
            .call(
                "update_chunk_storage_meta",
                RepeatSafety::Repeatable,
                || {
                    env.chunk_api()
                        .update_storage_meta(UpdateChunkStorageMetaRequest {
                            chunk_id: response.id,
                            storage_meta: v2_storage_meta(&object_key, &chunk_id),
                        })
                },
            )
            .await
            .map_err(api_failure)?;
        timings.register += patch_started.elapsed();
        meta.deduplicated = false;
        meta.uploaded_size = uploaded_size;
    }

    Ok(ChunkOutcome::Registered(meta))
}

/// Error message for a file version whose registered chunks still do not match
/// the file after the upload was moved to a new version once.
pub(crate) const VERSION_CHUNKS_MISMATCH_MESSAGE: &str =
    "The file version's registered chunks do not match the file; it was not marked as backed up";

/// Whether the chunks registered for `file_version_id` are exactly `expected`:
/// indices `0..n` with no gap or extra index, and at each index the chunk id and
/// size this upload produced or kept. Checked before a version is marked
/// complete, so a version with missing, extra or mixed chunks is never marked
/// backed up.
async fn version_chunks_match<E: BackupEnv>(
    env: &E,
    retry: &ApiRetry,
    file_version_id: Uuid,
    expected: &[([u8; CHUNK_ID_LEN], u32)],
) -> AppResult<bool> {
    let mut registered = retry
        .call("get_chunks_for_version", RepeatSafety::Repeatable, || {
            env.chunk_api()
                .get_chunks_for_version(GetFileVersionChunksRequest {
                    version_id: file_version_id,
                })
        })
        .await
        .map_err(api_failure)?
        .chunks;
    registered.sort_by_key(|c| c.chunk_index);
    Ok(registered.len() == expected.len()
        && registered
            .iter()
            .zip(expected)
            .enumerate()
            .all(|(i, (chunk, (id, size)))| {
                usize::try_from(chunk.chunk_index).ok() == Some(i)
                    && chunk.hash.as_slice() == id.as_slice()
                    && chunk.size == i64::from(*size)
            }))
}

/// How uploading one file version's chunks ended.
#[derive(Debug, PartialEq, Eq)]
enum VersionUpload {
    /// Every chunk is registered and the version holds exactly these chunks.
    Complete,
    /// The version holds chunks of an earlier attempt that differ from the
    /// file's current chunks: the upload must continue on a new version.
    NeedsNewVersion,
    /// An error was sent to the caller, or the caller stopped listening. The
    /// version stays `Uploading` and is not marked complete.
    Stopped,
}

/// Per-file context shared by every version upload attempt of one file.
struct FileUploadContext<'a, E, S> {
    env: &'a E,
    /// The job's retry policy for API calls.
    retry: &'a ApiRetry,
    storage: &'a S,
    compressor: &'a ZstdCompressor,
    codec: &'a ChunkCodec,
    path: &'a PathBuf,
    user_id: Uuid,
    storage_id: Uuid,
}

/// Chunks the file from the start and uploads and registers every chunk into
/// `file_version_id`, sending a `Chunk` event per registered chunk.
///
/// Chunks are exactly [`BACKUP_CHUNK_SIZE`] bytes except the last. Stops at the
/// first error (sent to the caller) and as soon as a slot turns out to hold
/// other data ([`VersionUpload::NeedsNewVersion`]). After the last chunk, the
/// version's registered chunks are compared with what was produced (see
/// [`version_chunks_match`]); a mismatch also asks for a new version.
///
/// Time spent per step is added to `timings` (the final check counts as
/// registration).
async fn upload_version_chunks<E: BackupEnv, S: StoragePort>(
    ctx: &FileUploadContext<'_, E, S>,
    file_version_id: Uuid,
    tx: &mpsc::Sender<AppResult<BackupFileEvent>>,
    timings: &mut FileBackupTimings,
) -> VersionUpload {
    let mut chunk_rx = FixedSizeChunker::new(BACKUP_CHUNK_SIZE).stream_chunks(ctx.path.clone());
    let mut slots: Option<RegisteredSlots> = None;
    let mut produced: Vec<([u8; CHUNK_ID_LEN], u32)> = Vec::new();
    while let Some(chunk_result) = chunk_rx.recv().await {
        let result = match chunk_result {
            Ok(chunk) => match i32::try_from(chunk.index) {
                Ok(chunk_index) => {
                    backup_chunk(
                        ctx.env,
                        ctx.retry,
                        ctx.storage,
                        ctx.compressor,
                        ctx.codec,
                        &mut slots,
                        &chunk,
                        ctx.user_id,
                        ctx.storage_id,
                        file_version_id,
                        chunk_index,
                        timings,
                    )
                    .await
                }
                Err(_) => Err(AppError::Validation {
                    message: "file has too many chunks".to_string(),
                    source: None,
                }),
            },
            Err(e) => Err(e),
        };
        match result {
            Ok(ChunkOutcome::Registered(meta)) => {
                produced.push((meta.hash, meta.size));
                if tx.send(Ok(BackupFileEvent::Chunk(meta))).await.is_err() {
                    // Receiver dropped (e.g. cancelled): never mark the version complete.
                    return VersionUpload::Stopped;
                }
            }
            Ok(ChunkOutcome::SlotHoldsOtherData) => return VersionUpload::NeedsNewVersion,
            Err(e) => {
                // The version stays Uploading; the caller (backup_job) marks the
                // job file as failed and a later run tries again.
                let _ = tx.send(Err(e)).await;
                return VersionUpload::Stopped;
            }
        }
    }
    let check_started = Instant::now();
    let chunks_match = version_chunks_match(ctx.env, ctx.retry, file_version_id, &produced).await;
    timings.register += check_started.elapsed();
    match chunks_match {
        Ok(true) => VersionUpload::Complete,
        Ok(false) => {
            warn!(version_id = %file_version_id, chunks = produced.len(), "Registered chunks do not match the file");
            VersionUpload::NeedsNewVersion
        }
        Err(e) => {
            let _ = tx.send(Err(e)).await;
            VersionUpload::Stopped
        }
    }
}

/// Backs up a single file by chunking, compressing, encrypting, and uploading it to remote storage.
///
/// This is the core file-level backup routine. It works as follows:
///
/// 1. Creates a new `RemoteFileVersion` entry with status `Uploading` to track this upload.
/// 2. Splits the file into fixed-size chunks using `FixedSizeChunker`: every chunk is exactly
///    [`BACKUP_CHUNK_SIZE`] (4 MiB) except the last, whatever sizes the file reads return.
/// 3. For each chunk, computes its keyed chunk id (HMAC-SHA256 under a key derived from the
///    DEK) and checks whether an object with that name already exists in remote storage. If
///    it does, it is marked as deduplicated and the upload is skipped.
/// 4. For new chunks: compresses with zstd (level 4), seals the result as a v2 object
///    (header with the nonce, AES-256-GCM under the derived chunk key), and uploads it.
/// 5. Registers each chunk in the API server under its chunk id, with no encryption metadata
///    (see [`backup_chunk`]).
/// 6. Streams `ChunkMeta` results back through an `mpsc` channel so the caller can track
///    progress in real time (bytes uploaded, deduplication stats, etc.).
///
/// The function spawns a background tokio task and returns a receiver immediately, making it
/// non-blocking for the caller. If the receiver is dropped, the background task stops gracefully
/// and the version is not marked complete.
///
/// Resume: when the version (replayed from an interrupted attempt) holds chunks that differ from
/// the file's chunks now, for example ones an older app cut at other boundaries, the file is
/// uploaded again into a new version on top of it and a second `VersionCreated` is sent. This
/// happens at most once per call. Before a version is marked complete, its registered chunks are
/// checked against the uploaded ones (see [`version_chunks_match`]).
///
/// `server_versions` is the job's shared cache of the server's latest file versions,
/// used only when the create request hits a version conflict (see `create_file_version`).
#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
///
/// Logging: this function writes no INFO line on success; the backup job writes
/// one line per file with the [`FileBackupTimings`] sent in `Completed`. The span
/// is DEBUG so it does not add an INFO line per file to the app log.
#[tracing::instrument(level = "debug", skip(env, storage, dek, candidate, server_versions), fields(base_version = ?candidate.base_version, size = candidate.size))]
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
        let mut timings = FileBackupTimings::default();
        let version_started = Instant::now();
        let created = create_file_version(
            &env,
            &candidate,
            backup_config_id,
            device_id,
            storage_id,
            &server_versions,
        )
        .await;
        timings.version += version_started.elapsed();
        let (mut file_version_id, mut version) = match created {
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

        debug!(file_size = candidate.size, version, "Backing up file");

        let path = PathBuf::from(&candidate.path);
        let compressor = ZstdCompressor::new(4);

        let codec = match ChunkCodec::new(&dek) {
            Ok(codec) => codec,
            Err(e) => {
                tracing::error!(error = %e, "Failed to derive chunk keys for backup");
                let _ = tx.send(Err(e)).await;
                return;
            }
        };
        let ctx = FileUploadContext {
            env: &env,
            retry: server_versions.api_retry(),
            storage: &storage,
            compressor: &compressor,
            codec: &codec,
            path: &path,
            user_id,
            storage_id,
        };

        // At most one move to a new version per call, so a file can never loop.
        let mut moved_to_new_version = false;
        loop {
            match upload_version_chunks(&ctx, file_version_id, &tx, &mut timings).await {
                VersionUpload::Complete => break,
                VersionUpload::Stopped => return,
                VersionUpload::NeedsNewVersion if moved_to_new_version => {
                    tracing::error!(version_id = %file_version_id, "Registered chunks still do not match the file on the new version");
                    let _ = tx
                        .send(Err(AppError::Conflict {
                            message: VERSION_CHUNKS_MISMATCH_MESSAGE.to_string(),
                            source: None,
                        }))
                        .await;
                    return;
                }
                VersionUpload::NeedsNewVersion => {
                    moved_to_new_version = true;
                    // The version holds chunks of an earlier attempt that differ
                    // from the file's chunks now (e.g. an older app cut the file
                    // into smaller chunks). It is left as it is (never marked
                    // complete) and the file is uploaded again into a new version
                    // on top of it, through the normal create path: same API,
                    // deterministic idempotency key, same conflict recovery.
                    warn!(
                        version_id = %file_version_id,
                        version,
                        "File version holds chunks of an earlier attempt that differ from the file; uploading into a new version"
                    );
                    let on_top = ClientBackupCandidate {
                        base_version: Some(version),
                        ..candidate.clone()
                    };
                    let version_started = Instant::now();
                    let created = create_file_version(
                        &env,
                        &on_top,
                        backup_config_id,
                        device_id,
                        storage_id,
                        &server_versions,
                    )
                    .await;
                    timings.version += version_started.elapsed();
                    match created {
                        Ok((id, number)) => {
                            file_version_id = id;
                            version = number;
                        }
                        Err(e) => {
                            tracing::error!(error = %e, "Failed to create a new file version");
                            let _ = tx.send(Err(e)).await;
                            return;
                        }
                    }
                    // The caller records the last VersionCreated and restarts
                    // the file's progress from it.
                    if tx
                        .send(Ok(BackupFileEvent::VersionCreated {
                            file_version_id,
                            version,
                        }))
                        .await
                        .is_err()
                    {
                        return;
                    }
                }
            }
        }

        // Mark the file version as UploadCompleted, then VerifiedOnRemoteStorage.
        // The server appends each status without checking the order, so a late
        // repeat of UploadCompleted could land after Verified and move the version
        // back: it is sent again only when it provably never left the device.
        // Verified is the final status, so repeating it is harmless.
        let version_started = Instant::now();
        let retry = server_versions.api_retry();
        if let Err(e) = retry
            .call(
                "update_status_upload_completed",
                RepeatSafety::OnlyIfNotSent,
                || {
                    env.remote_file_version_api()
                        .update_status(UpdateFileVersionStatusRequest {
                            id: file_version_id,
                            status: FileVersionStatus::UploadCompleted,
                        })
                },
            )
            .await
        {
            tracing::error!(version_id = %file_version_id, error = %e, "Failed to mark file version as UploadCompleted");
        }

        if let Err(e) = retry
            .call("update_status_verified", RepeatSafety::Repeatable, || {
                env.remote_file_version_api()
                    .update_status(UpdateFileVersionStatusRequest {
                        id: file_version_id,
                        status: FileVersionStatus::VerifiedOnRemoteStorage,
                    })
            })
            .await
        {
            tracing::error!(version_id = %file_version_id, error = %e, "Failed to mark file version as VerifiedOnRemoteStorage");
        }

        timings.version += version_started.elapsed();

        let _ = tx.send(Ok(BackupFileEvent::Completed(timings))).await;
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
        restore_file_info::{GetFileVersionChunksResponse, RestoreChunkInfo},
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
        /// `put:{key}` per write; shared with a [`MockChunkApi`] to check order.
        log: Arc<Mutex<Vec<String>>>,
        /// When set, `exists` always answers false: models two writers that both
        /// checked storage before either uploaded.
        hide_existing: bool,
    }
    impl MockStorage {
        fn new() -> Self {
            Self {
                existing_keys: Arc::new(Mutex::new(HashMap::new())),
                log: Arc::new(Mutex::new(vec![])),
                hide_existing: false,
            }
        }
        fn with_existing_key(key: &str) -> Self {
            let storage = Self::new();
            storage.insert(key, vec![]);
            storage
        }
        fn stored_keys(&self) -> Vec<String> {
            self.existing_keys.lock().unwrap().keys().cloned().collect()
        }
        /// The bytes stored under `key`; panics when there are none.
        fn object(&self, key: &str) -> Vec<u8> {
            self.existing_keys
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .expect("object stored")
        }
        /// Stores `data` under `key` directly, as an earlier writer would have.
        fn insert(&self, key: &str, data: Vec<u8>) {
            self.existing_keys
                .lock()
                .unwrap()
                .insert(key.to_string(), data);
        }
    }
    #[async_trait]
    impl StoragePort for MockStorage {
        async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
            self.log
                .lock()
                .unwrap()
                .push(format!("put:{}", key.as_str()));
            self.existing_keys
                .lock()
                .unwrap()
                .insert(key.as_str().to_string(), data);
            Ok(())
        }
        async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
            self.existing_keys
                .lock()
                .unwrap()
                .get(key.as_str())
                .cloned()
                .ok_or_else(|| AppError::NotFound {
                    message: format!("no object {}", key.as_str()),
                    source: None,
                })
        }
        async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
            Ok(())
        }
        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            Ok(vec![])
        }
        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            Ok(!self.hide_existing
                && self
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
    ///
    /// Like the real server, a file is identified by `(backup_config_id,
    /// name_blind_index)`: the same path on two devices (two backup configs) has
    /// two independent version histories. Helpers without a config id use
    /// [`FAKE_DEFAULT_CONFIG`], the id `run_backup` and `start_backup` send.
    #[derive(Default)]
    struct FakeVersionServer {
        /// Version rows per `(backup_config_id, blind index)`, in creation order.
        rows: HashMap<FakeFileKey, Vec<(u32, FakeRow)>>,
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

    /// Identity of a file on the fake server: `(backup_config_id, name_blind_index)`.
    type FakeFileKey = (Uuid, Vec<u8>);

    /// Backup config id the single-device helpers (`run_backup`, `start_backup`,
    /// `with_rows`, `max_version`) use.
    const FAKE_DEFAULT_CONFIG: Uuid = Uuid::from_u128(1);

    impl FakeVersionServer {
        /// Adds existing version rows for one file, e.g. `&[(1, Live), (2, Bin)]`.
        fn with_rows(mut self, blind_index: &[u8], rows: &[(u32, FakeRow)]) -> Self {
            self.rows
                .entry((FAKE_DEFAULT_CONFIG, blind_index.to_vec()))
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
            backup_config_id: Uuid,
            blind_index: &[u8],
        ) -> ApiResult<CreateFileVersionResponse> {
            let message = code.message().expect("known code").to_string();
            if self.reports_conflict_details {
                Err(ApiClientError::Api(ApiError::Conflict {
                    message,
                    code: Some(code),
                    latest_version: self.max_version_in(backup_config_id, blind_index),
                }))
            } else {
                Err(ApiClientError::Api(ApiError::conflict(message)))
            }
        }

        /// Highest version number of a file of the default backup config over
        /// every row.
        fn max_version(&self, blind_index: &[u8]) -> Option<u32> {
            self.max_version_in(FAKE_DEFAULT_CONFIG, blind_index)
        }

        /// Highest version number of the file `(backup_config_id, blind_index)`
        /// over every row; other backup configs' rows never count.
        fn max_version_in(&self, backup_config_id: Uuid, blind_index: &[u8]) -> Option<u32> {
            self.rows
                .get(&(backup_config_id, blind_index.to_vec()))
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
                        request.backup_config_id,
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
            let file = (request.backup_config_id, request.name_blind_index.clone());
            let max = self.max_version_in(file.0, &file.1);
            if max != request.base_version {
                return self.version_conflict(ConflictCode::BaseVersionMismatch, file.0, &file.1);
            }
            let version = max.map_or(1, |v| v + 1);
            let id = Uuid::now_v7();
            self.rows
                .entry(file)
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
                .flat_map(|((_, blind), rows)| {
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
        /// Every status update, in order: `(version id, status)`.
        statuses: Arc<Mutex<Vec<(Uuid, FileVersionStatus)>>>,
    }
    impl MockFileVersionApi {
        fn new() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(false)),
                server: None,
                statuses: Arc::new(Mutex::new(vec![])),
            }
        }
        fn new_always_conflicting() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(true)),
                server: None,
                statuses: Arc::new(Mutex::new(vec![])),
            }
        }
        fn with_server(server: FakeVersionServer) -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                fail_with_conflict: Arc::new(Mutex::new(false)),
                server: Some(Arc::new(Mutex::new(server))),
                statuses: Arc::new(Mutex::new(vec![])),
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
        async fn update_status(&self, request: UpdateFileVersionStatusRequest) -> ApiResult<()> {
            self.statuses
                .lock()
                .unwrap()
                .push((request.id, request.status));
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

    /// Fake `remote_file_version_chunks`: `(version, chunk_index)` -> chunk id.
    type FakeSlots = HashMap<(Uuid, i32), Vec<u8>>;

    /// One row of the fake `chunks` table.
    #[derive(Clone)]
    struct FakeChunkRow {
        id: Uuid,
        size: i64,
        storage_meta: ChunkStorageMeta,
    }

    /// In-memory stand-in for the server's chunk endpoints, with the rules the
    /// backup relies on (see `PgChunkRepo::create`):
    /// - a stored idempotency key replays its stored response;
    /// - one row per chunk id (`ON CONFLICT DO NOTHING`: an existing row keeps its
    ///   storage metadata, and `existed_in_db` says so);
    /// - one chunk per `(version, chunk_index)` slot: a different chunk id in a
    ///   claimed slot is a 409 and nothing of the request is kept (the server's
    ///   transaction rolls back);
    /// - `update_storage_meta` overwrites the row's metadata.
    #[derive(Clone)]
    struct MockChunkApi {
        /// Every accepted (not replayed, not refused) create request, in order.
        created: Arc<Mutex<Vec<CreateChunkRequest>>>,
        rows: Arc<Mutex<HashMap<Vec<u8>, FakeChunkRow>>>,
        slots: Arc<Mutex<FakeSlots>>,
        idempotency: Arc<Mutex<HashMap<Uuid, CreateChunkResponse>>>,
        meta_updates: Arc<Mutex<Vec<UpdateChunkStorageMetaRequest>>>,
        version_reads: Arc<Mutex<usize>>,
        /// `patch:{key}` per storage-meta update; may be shared with a [`MockStorage`].
        log: Arc<Mutex<Vec<String>>>,
    }
    impl MockChunkApi {
        fn new() -> Self {
            Self {
                created: Arc::new(Mutex::new(vec![])),
                rows: Arc::new(Mutex::new(HashMap::new())),
                slots: Arc::new(Mutex::new(HashMap::new())),
                idempotency: Arc::new(Mutex::new(HashMap::new())),
                meta_updates: Arc::new(Mutex::new(vec![])),
                version_reads: Arc::new(Mutex::new(0)),
                log: Arc::new(Mutex::new(vec![])),
            }
        }
        /// Puts a row in place directly, as an earlier writer (e.g. an older app
        /// writing legacy chunks) would have; `slot` also claims a version slot.
        fn seed_row(
            &self,
            hash: &[u8],
            size: i64,
            storage_meta: ChunkStorageMeta,
            slot: Option<(Uuid, i32)>,
        ) {
            self.rows.lock().unwrap().insert(
                hash.to_vec(),
                FakeChunkRow {
                    id: Uuid::now_v7(),
                    size,
                    storage_meta,
                },
            );
            if let Some(slot) = slot {
                self.slots.lock().unwrap().insert(slot, hash.to_vec());
            }
        }
        /// The row for chunk id `hash`; panics when there is none.
        fn row(&self, hash: &[u8]) -> FakeChunkRow {
            self.rows
                .lock()
                .unwrap()
                .get(hash)
                .cloned()
                .expect("chunk row")
        }
    }
    #[async_trait]
    impl ChunkApiPort for MockChunkApi {
        async fn create(&self, request: CreateChunkRequest) -> ApiResult<CreateChunkResponse> {
            if let Some(stored) = self
                .idempotency
                .lock()
                .unwrap()
                .get(&request.idempotency_key)
            {
                return Ok(stored.clone());
            }
            let mut rows = self.rows.lock().unwrap();
            let mut slots = self.slots.lock().unwrap();
            let slot = (request.remote_file_version_id, request.chunk_index);
            if let Some(held) = slots.get(&slot)
                && *held != request.hash
            {
                return Err(ApiClientError::Api(ApiError::conflict(
                    "chunk_index already registered with a different chunk for this file version",
                )));
            }
            let existed_in_db = rows.contains_key(&request.hash);
            let id = rows
                .entry(request.hash.clone())
                .or_insert_with(|| FakeChunkRow {
                    id: Uuid::now_v7(),
                    size: request.size as i64,
                    storage_meta: request.storage_meta.clone(),
                })
                .id;
            slots.insert(slot, request.hash.clone());
            let response = CreateChunkResponse { id, existed_in_db };
            self.idempotency
                .lock()
                .unwrap()
                .insert(request.idempotency_key, response.clone());
            self.created.lock().unwrap().push(request);
            Ok(response)
        }
        async fn get_chunks_for_version(
            &self,
            request: GetFileVersionChunksRequest,
        ) -> ApiResult<GetFileVersionChunksResponse> {
            *self.version_reads.lock().unwrap() += 1;
            let rows = self.rows.lock().unwrap();
            let mut chunks: Vec<RestoreChunkInfo> = self
                .slots
                .lock()
                .unwrap()
                .iter()
                .filter(|((version, _), _)| *version == request.version_id)
                .map(|((_, index), hash)| {
                    let row = rows.get(hash).expect("slot points at a row");
                    RestoreChunkInfo {
                        chunk_id: row.id,
                        chunk_index: *index,
                        hash: hash.clone(),
                        size: row.size,
                        storage_meta: row.storage_meta.clone(),
                    }
                })
                .collect();
            chunks.sort_by_key(|c| c.chunk_index);
            Ok(GetFileVersionChunksResponse { chunks })
        }
        async fn update_storage_meta(
            &self,
            request: UpdateChunkStorageMetaRequest,
        ) -> ApiResult<()> {
            let ChunkStorageMeta::ObjectStore(meta) = &request.storage_meta;
            self.log.lock().unwrap().push(format!("patch:{}", meta.key));
            for row in self.rows.lock().unwrap().values_mut() {
                if row.id == request.chunk_id {
                    row.storage_meta = request.storage_meta.clone();
                }
            }
            self.meta_updates.lock().unwrap().push(request);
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
        async fn request_password_reset(
            &self,
            _: api_types::password_reset::PasswordResetRequest,
        ) -> ApiResult<api_types::password_reset::PasswordResetResponse> {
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
            other => panic!("expected VersionCreated as the first event, got {other:?}"),
        };

        let mut chunks = vec![];
        let mut completed = false;
        while let Some(result) = rx.recv().await {
            assert!(!completed, "Completed must be the last event");
            match result.expect("chunk should succeed") {
                BackupFileEvent::VersionCreated { .. } => {
                    panic!("VersionCreated must only be sent once")
                }
                BackupFileEvent::Chunk(meta) => chunks.push(meta),
                BackupFileEvent::Completed(_) => completed = true,
            }
        }
        assert!(completed, "a finished backup ends with Completed");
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

    /// Log volume per file (the app log rotates at a fixed size, so every line
    /// per file shortens the history a support log can show).
    ///
    /// `backup_file` itself must write no INFO-or-above line on success (the
    /// backup job writes the one line per file, see `backup_job`), its span
    /// must not be INFO, and the per-chunk lines (`Chunk uploaded`, `Chunk
    /// registered`, ...) must be TRACE so the app's DEBUG filter drops them.
    /// The test also checks the capture saw the TRACE chunk lines, so it can
    /// not pass because nothing was captured. `Completed` carries the timings.
    #[tokio::test]
    async fn backup_file_logs_no_info_line_and_chunk_lines_only_at_trace() {
        let capture = crate::test_log_capture::LogCapture::default();
        let _guard = capture.install();

        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("private-name.txt");
        std::fs::write(&file_path, b"log volume test content").unwrap();
        let env = make_env().await;
        let candidate = make_candidate(file_path.to_str().unwrap(), 23);

        let mut rx = backup_file(
            env.clone(),
            MockStorage::new(),
            candidate,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Dek::generate().unwrap(),
            ServerVersionCache::new(),
        );
        let mut completed = None;
        while let Some(event) = rx.recv().await {
            if let BackupFileEvent::Completed(timings) = event.expect("backup should succeed") {
                completed = Some(timings);
            }
        }
        assert!(
            completed.is_some(),
            "the stream ends with Completed(timings)"
        );

        let lines = capture.core_lines();
        let info_or_above: Vec<_> = lines.iter().filter(|l| l.is_info_or_above()).collect();
        assert!(
            info_or_above.is_empty(),
            "backup_file must not write INFO lines on success: {info_or_above:?}"
        );
        let chunk_at_debug: Vec<_> = lines
            .iter()
            .filter(|l| l.is_debug_or_above() && l.message.starts_with("Chunk"))
            .collect();
        assert!(
            chunk_at_debug.is_empty(),
            "chunk lines must be TRACE: {chunk_at_debug:?}"
        );
        // The span is written at its own level: DEBUG, so it is no INFO line.
        assert!(
            lines.iter().any(|l| l.is_span
                && l.message == "backup_file"
                && l.level == tracing::Level::DEBUG),
            "expected the backup_file span at DEBUG, got {lines:?}"
        );
        // Sanity: the capture works and saw the per-chunk lines at TRACE.
        assert!(
            lines
                .iter()
                .any(|l| l.level == tracing::Level::TRACE && l.message == "Chunk uploaded"),
            "expected a TRACE `Chunk uploaded` line, got {lines:?}"
        );
        assert!(
            lines
                .iter()
                .all(|l| !l.fields.contains("private-name") && !l.message.contains("private-name")),
            "no line may contain the file name"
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
            other => panic!("VersionCreated must be sent before any other event, got {other:?}"),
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds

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
            server.rows[&(FAKE_DEFAULT_CONFIG, BLIND.to_vec())],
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
            FAKE_DEFAULT_CONFIG,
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
            env.file_version_api.server().rows[&(FAKE_DEFAULT_CONFIG, BLIND.to_vec())],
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
        let ids = (FAKE_DEFAULT_CONFIG, Uuid::now_v7(), Uuid::now_v7());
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
            env.file_version_api.server().rows[&(FAKE_DEFAULT_CONFIG, BLIND.to_vec())].len(),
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
            FAKE_DEFAULT_CONFIG,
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
            FAKE_DEFAULT_CONFIG,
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
            FAKE_DEFAULT_CONFIG,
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds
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
        assert_eq!(
            server.rows[&(FAKE_DEFAULT_CONFIG, BLIND.to_vec())].len(),
            7,
            "only one row added"
        );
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
            FAKE_DEFAULT_CONFIG,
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
            FAKE_DEFAULT_CONFIG,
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
            FAKE_DEFAULT_CONFIG,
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
        let config_id = FAKE_DEFAULT_CONFIG; // the config `with_rows` seeds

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
        let ids = (FAKE_DEFAULT_CONFIG, Uuid::now_v7(), Uuid::now_v7());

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

    // ---------------------------------------------------------------------
    // Chunk format v2 on the write path
    // ---------------------------------------------------------------------

    use crate::{
        adapters::aes_gcm_encryptor::AesGcmEncryptor,
        applications::restore::restore_file::restore_single_chunk,
        domain::chunk_format_v2::{ChunkHeaderV2, MAGIC},
        ports::Encryptor,
        test_fixtures::{legacy, v2},
    };
    use api_types::chunk::ChunkEncryptionMeta;
    use sha2::{Digest, Sha256};

    /// Runs `backup_file` for `candidate` to completion; returns the version id
    /// and the chunk events. Panics on any error.
    async fn run_backup(
        env: &TestEnv,
        storage: &MockStorage,
        candidate: &ClientBackupCandidate,
        storage_id: Uuid,
        user_id: Uuid,
        dek: &Dek,
    ) -> (Uuid, Vec<ChunkMeta>) {
        let mut rx = backup_file(
            env.clone(),
            storage.clone(),
            candidate.clone(),
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            storage_id,
            user_id,
            dek.clone(),
            ServerVersionCache::new(),
        );
        let (version_id, _, chunks) = drain_events(&mut rx).await;
        (version_id, chunks)
    }

    /// Restores a version the way restore does: reads its registered chunks from
    /// the server and opens each one with `restore_single_chunk`.
    async fn restore_version(
        env: &TestEnv,
        storage: &MockStorage,
        dek: &Dek,
        version_id: Uuid,
    ) -> Vec<u8> {
        let codec = ChunkCodec::new(dek).expect("codec");
        let compressor = ZstdCompressor::new(4);
        let chunks = env
            .chunk_api
            .get_chunks_for_version(GetFileVersionChunksRequest { version_id })
            .await
            .expect("chunks")
            .chunks;
        let mut out = vec![];
        for chunk in &chunks {
            let (data, _) = restore_single_chunk(storage, &codec, &compressor, chunk)
                .await
                .expect("chunk restores");
            out.extend_from_slice(&data);
        }
        out
    }

    /// The storage metadata an older app registered for a legacy chunk.
    fn legacy_meta(key: &str, sha: &[u8; 32], nonce: Vec<u8>) -> ChunkStorageMeta {
        ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
            key: key.to_string(),
            hash: hex::encode(sha),
            encryption: Some(ChunkEncryptionMeta {
                nonce,
                algorithm: api_types::common::EncryptionAlgorithm::Aes256Gcm,
            }),
        })
    }

    /// Writes `data` as an older app did: a legacy object at the SHA-256 name in
    /// `storage` and its row (with the nonce) in `chunks`; `slot` also claims a
    /// slot of a file version. Returns the SHA-256 id.
    fn seed_legacy_chunk(
        storage: &MockStorage,
        chunks: &MockChunkApi,
        dek: &Dek,
        user_id: Uuid,
        data: &[u8],
        slot: Option<(Uuid, i32)>,
    ) -> [u8; 32] {
        let sha: [u8; 32] = Sha256::digest(data).into();
        let key = chunk_object_key(user_id, &sha);
        let compressed = ZstdCompressor::new(4).compress(data).expect("compress");
        let sealed = AesGcmEncryptor::new(dek)
            .expect("encryptor")
            .encrypt(&compressed)
            .expect("encrypt");
        storage.insert(key.as_str(), sealed.ciphertext);
        chunks.seed_row(
            &sha,
            data.len() as i64,
            legacy_meta(key.as_str(), &sha, sealed.nonce),
            slot,
        );
        sha
    }

    /// Writes `data` to a temp file and returns (dir guard, candidate).
    fn temp_candidate(data: &[u8]) -> (tempfile::TempDir, ClientBackupCandidate) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.bin");
        std::fs::write(&path, data).unwrap();
        let candidate = make_candidate(path.to_str().unwrap(), data.len() as i64);
        (dir, candidate)
    }

    /// Three chunks with different contents: 9 MiB of a repeating ramp and a
    /// short tail, cut into 4 MiB, 4 MiB and the rest.
    fn multi_chunk_data() -> Vec<u8> {
        let mut data: Vec<u8> = (0..9 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
        data.extend_from_slice(b"tail of the file, in its own chunk");
        data
    }

    /// One chunk id, followed from the plaintext to every place it names the
    /// chunk. With the fixture DEK and plaintext the id is the stage-1 golden
    /// keyed id, and the same id is: the object name, `chunks.hash`,
    /// `storage_meta.hash`, the input of the idempotency key, the `ChunkMeta`
    /// hash, and what restore verifies against. The object is a v2 object with
    /// the HMAC id scheme and the row carries no encryption metadata.
    #[tokio::test]
    async fn one_chunk_id_names_object_row_idempotency_key_and_restore() {
        let (_dir, candidate) = temp_candidate(legacy::CHUNK_PLAINTEXT);
        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = legacy::dek();
        let user_id = legacy::USER_ID;
        let storage_id = Uuid::now_v7();

        let (version_id, chunks) =
            run_backup(&env, &storage, &candidate, storage_id, user_id, &dek).await;

        let id: [u8; 32] = legacy::unhex(v2::CHUNK_ID_HEX).try_into().unwrap();
        let expected_key = format!("{user_id}/{}", v2::CHUNK_ID_HEX);

        // Object name: the keyed id, not the plaintext SHA-256.
        assert_eq!(storage.stored_keys(), vec![expected_key.clone()]);
        assert_ne!(expected_key, legacy::CHUNK_OBJECT_KEY);
        // The object is a complete v2 object (magic, HMAC id scheme).
        let object = storage.object(&expected_key);
        assert_eq!(object[..4], MAGIC);
        let (header, _) = ChunkHeaderV2::parse(&object).expect("v2 header");
        assert_eq!(header.id_scheme, ChunkIdScheme::HmacSha256);

        // Registration: hash, storage_meta.hash, key and idempotency key all use the id.
        let created = env.chunk_api.created.lock().unwrap().clone();
        assert_eq!(created.len(), 1);
        assert_eq!(created[0].hash, id.to_vec());
        let ChunkStorageMeta::ObjectStore(meta) = &created[0].storage_meta;
        assert_eq!(meta.hash, v2::CHUNK_ID_HEX);
        assert_eq!(meta.key, expected_key);
        assert!(meta.encryption.is_none(), "v2 rows carry no nonce");
        assert_eq!(
            created[0].idempotency_key,
            chunk_idempotency_key(version_id, 0, &id)
        );
        assert_eq!(chunks[0].hash, id);

        // Restore reads the object back and verifies it against the same id.
        assert_eq!(
            restore_version(&env, &storage, &dek, version_id).await,
            legacy::CHUNK_PLAINTEXT
        );
    }

    /// An object already at the chunk's name but no DB row (storage kept objects
    /// from an earlier DB lifetime): the whole v2 object is written first, then
    /// the row is patched (no encryption metadata), and the chunk restores.
    #[tokio::test]
    async fn stale_object_is_rewritten_as_v2_before_the_row_is_patched() {
        let data = b"stale object content";
        let (_dir, candidate) = temp_candidate(data);
        let env = make_env().await;
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let id = ChunkCodec::new(&dek).unwrap().v2_keys().chunk_id(data);
        let key = chunk_object_key(user_id, &id);

        // Unreadable bytes at the right name, sharing one log with the chunk API.
        let storage = MockStorage::new();
        storage.insert(key.as_str(), b"not a chunk".to_vec());
        let env = TestEnv {
            chunk_api: MockChunkApi {
                log: storage.log.clone(),
                ..env.chunk_api.clone()
            },
            ..env
        };

        let (version_id, chunks) =
            run_backup(&env, &storage, &candidate, Uuid::now_v7(), user_id, &dek).await;

        assert!(!chunks[0].deduplicated);
        assert!(chunks[0].uploaded_size > 0);
        // Order: the object write comes before the row patch.
        assert_eq!(
            *storage.log.lock().unwrap(),
            vec![
                format!("put:{}", key.as_str()),
                format!("patch:{}", key.as_str())
            ]
        );
        let updates = env.chunk_api.meta_updates.lock().unwrap().clone();
        let ChunkStorageMeta::ObjectStore(meta) = &updates[0].storage_meta;
        assert!(meta.encryption.is_none());
        assert_eq!(meta.hash, hex::encode(id));
        assert_eq!(
            restore_version(&env, &storage, &dek, version_id).await,
            data
        );
    }

    /// The same plaintext was already stored by an older app as a legacy chunk
    /// (SHA-256 name, row with a nonce). The new app names chunks by the keyed
    /// id, so it writes a new v2 object and row; the legacy object and row are
    /// left exactly as they were, and versions on either side still restore.
    #[tokio::test]
    async fn same_plaintext_already_stored_as_legacy_is_written_as_v2_alongside() {
        let data = b"content an older app already backed up";
        let (_dir, candidate) = temp_candidate(data);
        let env = make_env().await;
        let storage = MockStorage::new();
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let legacy_version = Uuid::now_v7();
        let sha = seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            data,
            Some((legacy_version, 0)),
        );
        let legacy_key = chunk_object_key(user_id, &sha);
        let legacy_object = storage.object(legacy_key.as_str());

        let (version_id, chunks) =
            run_backup(&env, &storage, &candidate, Uuid::now_v7(), user_id, &dek).await;

        let id = ChunkCodec::new(&dek).unwrap().v2_keys().chunk_id(data);
        assert!(!chunks[0].deduplicated, "a legacy object is not reused");
        assert_eq!(chunks[0].hash, id);
        assert_eq!(storage.stored_keys().len(), 2);
        assert_eq!(storage.object(legacy_key.as_str()), legacy_object);
        let ChunkStorageMeta::ObjectStore(legacy_row) = env.chunk_api.row(&sha).storage_meta;
        assert!(legacy_row.encryption.is_some(), "legacy row untouched");
        let ChunkStorageMeta::ObjectStore(new_row) = env.chunk_api.row(&id).storage_meta;
        assert!(new_row.encryption.is_none());

        assert_eq!(
            restore_version(&env, &storage, &dek, version_id).await,
            data
        );
        assert_eq!(
            restore_version(&env, &storage, &dek, legacy_version).await,
            data
        );
    }

    /// Two writers of the same chunk that both found no object (two apps, or no
    /// shared lock): both upload, the second object replaces the first, and the
    /// row keeps the first writer's metadata (`ON CONFLICT DO NOTHING`). With v2
    /// that is harmless: each object carries its own nonce, so both versions
    /// still restore from whichever object is in storage.
    #[tokio::test]
    async fn two_writers_of_the_same_chunk_both_stay_restorable() {
        let data = b"chunk written by two writers";
        let (_dir, first) = temp_candidate(data);
        let mut second = first.clone();
        second.blind_index = vec![9, 9, 9];
        let env = make_env().await;
        let storage = MockStorage {
            hide_existing: true,
            ..MockStorage::new()
        };
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();

        let (version_a, _) = run_backup(&env, &storage, &first, storage_id, user_id, &dek).await;
        let key = storage.stored_keys().remove(0);
        let object_a = storage.object(&key);
        let (version_b, chunks_b) =
            run_backup(&env, &storage, &second, storage_id, user_id, &dek).await;

        assert!(!chunks_b[0].deduplicated, "the second writer uploaded too");
        assert_ne!(storage.object(&key), object_a, "fresh nonce, new bytes");
        assert_eq!(storage.log.lock().unwrap().len(), 2);
        assert_eq!(env.chunk_api.rows.lock().unwrap().len(), 1);
        assert_eq!(restore_version(&env, &storage, &dek, version_a).await, data);
        assert_eq!(restore_version(&env, &storage, &dek, version_b).await, data);
    }

    /// Resume of a version an older app started: it registered chunks 0 and 1 as
    /// legacy chunks (SHA-256 ids) and stopped. The retry replays the same version
    /// id (deterministic idempotency key); the server refuses a different id in
    /// slot 0, so the client reads the version's chunks once, sees slot 0 holds
    /// the same plaintext and keeps it. Slot 1 is answered from that same read
    /// without uploading anything, and the later chunks are written as v2. The
    /// version ends up with mixed legacy and v2 chunks and restores in full.
    #[tokio::test]
    async fn resumed_version_with_legacy_chunks_keeps_them_and_writes_the_rest_as_v2() {
        let data = multi_chunk_data();
        let (_dir, candidate) = temp_candidate(&data);
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let versions = MockFileVersionApi::with_server(FakeVersionServer::default());

        // Learn the version id the server hands out for this file (the older
        // app's attempt), using a throwaway chunk API and storage.
        let probe = TestEnv {
            file_version_api: versions.clone(),
            ..make_env().await
        };
        let (version_id, probe_chunks) = run_backup(
            &probe,
            &MockStorage::new(),
            &candidate,
            storage_id,
            user_id,
            &dek,
        )
        .await;
        // Chunk boundaries as the chunker cuts them (4 MiB, then the rest).
        let mut bounds = vec![0usize];
        for chunk in &probe_chunks {
            bounds.push(bounds.last().unwrap() + chunk.size as usize);
        }
        assert!(probe_chunks.len() >= 3);

        // What the older app left behind: chunks 0 and 1 as legacy chunks.
        let env = TestEnv {
            file_version_api: versions,
            ..make_env().await
        };
        let storage = MockStorage::new();
        let chunk0 = &data[bounds[0]..bounds[1]];
        let sha0 = seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            chunk0,
            Some((version_id, 0)),
        );
        let chunk1 = &data[bounds[1]..bounds[2]];
        let sha1 = seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            chunk1,
            Some((version_id, 1)),
        );
        let codec = ChunkCodec::new(&dek).unwrap();
        let v2_key1 = chunk_object_key(user_id, &codec.v2_keys().chunk_id(chunk1));

        let (resumed_id, chunks) =
            run_backup(&env, &storage, &candidate, storage_id, user_id, &dek).await;

        assert_eq!(resumed_id, version_id, "the retry replays the same version");
        // One read when slot 0 was refused, one to check the finished version.
        assert_eq!(*env.chunk_api.version_reads.lock().unwrap(), 2);
        assert_eq!(chunks.len(), probe_chunks.len());
        assert!(chunks[0].deduplicated, "slot 0 kept as registered");
        assert_eq!(chunks[0].hash, sha0);
        // Slot 1 came from the cached read: no upload at all for it.
        assert!(chunks[1].deduplicated);
        assert_eq!(chunks[1].uploaded_size, 0);
        assert_eq!(chunks[1].hash, sha1);
        assert!(
            !storage
                .stored_keys()
                .contains(&v2_key1.as_str().to_string())
        );
        for (i, chunk) in chunks.iter().enumerate().skip(2) {
            let id = codec.v2_keys().chunk_id(&data[bounds[i]..bounds[i + 1]]);
            assert_eq!(chunk.hash, id, "chunk {i} is written as v2");
        }
        // Only the later chunks were registered; the refused v2 request for
        // slot 0 left no row (its uploaded object stays unreferenced).
        let created = env.chunk_api.created.lock().unwrap().clone();
        assert_eq!(created.len(), chunks.len() - 2);
        assert!(created.iter().all(|c| c.chunk_index > 1));
        assert_eq!(env.chunk_api.rows.lock().unwrap().len(), chunks.len());

        assert_eq!(
            restore_version(&env, &storage, &dek, version_id).await,
            data
        );
    }

    // ---------------------------------------------------------------------
    // Resume of a version whose slots hold other chunks (e.g. 2 MiB chunks)
    // ---------------------------------------------------------------------

    const MIB: usize = 1024 * 1024;

    /// Starts `backup_file` with the ids `run_backup` uses, so requests match a
    /// probe run's and the fake server replays them.
    fn start_backup(
        env: &TestEnv,
        storage: &MockStorage,
        candidate: &ClientBackupCandidate,
        storage_id: Uuid,
        user_id: Uuid,
        dek: &Dek,
    ) -> mpsc::Receiver<AppResult<BackupFileEvent>> {
        backup_file(
            env.clone(),
            storage.clone(),
            candidate.clone(),
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            storage_id,
            user_id,
            dek.clone(),
            ServerVersionCache::new(),
        )
    }

    /// Everything one `backup_file` call sent, split up: the `VersionCreated`
    /// events in order, the chunk events (with the version they followed), and
    /// the error that ended the stream, if any.
    struct Events {
        versions: Vec<(Uuid, u32)>,
        chunks: Vec<(Uuid, ChunkMeta)>,
        error: Option<AppError>,
        /// Whether the stream ended with `Completed`.
        completed: bool,
    }

    /// Drains a `backup_file` stream into [`Events`]; asserts nothing follows an error.
    async fn collect_events(mut rx: mpsc::Receiver<AppResult<BackupFileEvent>>) -> Events {
        let mut events = Events {
            versions: vec![],
            chunks: vec![],
            error: None,
            completed: false,
        };
        while let Some(event) = rx.recv().await {
            assert!(events.error.is_none(), "nothing may follow an error");
            assert!(!events.completed, "nothing may follow Completed");
            match event {
                Ok(BackupFileEvent::VersionCreated {
                    file_version_id,
                    version,
                }) => events.versions.push((file_version_id, version)),
                Ok(BackupFileEvent::Chunk(meta)) => {
                    let (current, _) = *events.versions.last().expect("chunk before any version");
                    events.chunks.push((current, meta));
                }
                Ok(BackupFileEvent::Completed(_)) => events.completed = true,
                Err(e) => events.error = Some(e),
            }
        }
        events
    }

    /// Writes `data` as this branch wrote chunks before full-size chunking: a v2
    /// object at the keyed-id name and its row (no encryption metadata); `slot`
    /// also claims a slot of a file version. Returns the keyed id.
    fn seed_v2_chunk(
        storage: &MockStorage,
        chunks: &MockChunkApi,
        dek: &Dek,
        user_id: Uuid,
        data: &[u8],
        slot: Option<(Uuid, i32)>,
    ) -> [u8; 32] {
        let codec = ChunkCodec::new(dek).expect("codec");
        let id = codec.v2_keys().chunk_id(data);
        let key = chunk_object_key(user_id, &id);
        let compressed = ZstdCompressor::new(4).compress(data).expect("compress");
        let object = seal_chunk_v2(codec.v2_keys(), ChunkIdScheme::HmacSha256, &id, &compressed)
            .expect("seal");
        storage.insert(key.as_str(), object);
        chunks.seed_row(&id, data.len() as i64, v2_storage_meta(&key, &id), slot);
        id
    }

    /// The file version the first, interrupted attempt created for `candidate`:
    /// the same create request goes to `versions`' fake server through a probe run
    /// with a throwaway chunk API and storage. The probe's status updates are
    /// forgotten, so the version counts as never completed.
    async fn interrupted_version(
        versions: &MockFileVersionApi,
        candidate: &ClientBackupCandidate,
        storage_id: Uuid,
        user_id: Uuid,
        dek: &Dek,
    ) -> Uuid {
        let probe = TestEnv {
            file_version_api: versions.clone(),
            ..make_env().await
        };
        let (version_id, _) = run_backup(
            &probe,
            &MockStorage::new(),
            candidate,
            storage_id,
            user_id,
            dek,
        )
        .await;
        versions.statuses.lock().unwrap().clear();
        version_id
    }

    /// Status updates per version id, in order.
    fn statuses_of(env: &TestEnv, version_id: Uuid) -> Vec<FileVersionStatus> {
        env.file_version_api
            .statuses
            .lock()
            .unwrap()
            .iter()
            .filter(|(id, _)| *id == version_id)
            .map(|(_, s)| s.clone())
            .collect()
    }

    /// Upgrade with an unfinished upload: an earlier app (`legacy`: SHA-256
    /// ids, or this branch before full-size chunks: v2 ids) registered the first
    /// two 2 MiB chunks of a 9 MiB file and stopped. The new app replays the same
    /// version, cuts 4 MiB chunks, finds slot 0 holding other bytes and uploads
    /// the file again into a new version on top of it. That version completes
    /// with exactly 4 MiB, 4 MiB and the rest, and restores byte-identical; the
    /// old version is left as it was and never marked complete. A second run
    /// (e.g. the app stopped before recording the result) replays both versions
    /// and creates no third one.
    async fn resume_of_2mib_partial_moves_to_new_version(legacy: bool) {
        let data = multi_chunk_data();
        let (_dir, candidate) = temp_candidate(&data);
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let versions = MockFileVersionApi::with_server(FakeVersionServer::default());
        let old_version =
            interrupted_version(&versions, &candidate, storage_id, user_id, &dek).await;

        let env = TestEnv {
            file_version_api: versions,
            ..make_env().await
        };
        let storage = MockStorage::new();
        for (slot, piece) in [&data[..2 * MIB], &data[2 * MIB..4 * MIB]]
            .iter()
            .enumerate()
        {
            let slot = Some((old_version, slot as i32));
            if legacy {
                seed_legacy_chunk(&storage, &env.chunk_api, &dek, user_id, piece, slot);
            } else {
                seed_v2_chunk(&storage, &env.chunk_api, &dek, user_id, piece, slot);
            }
        }

        // Create requests so far: the interrupted attempt's.
        let creates = || env.file_version_api.created.lock().unwrap().len();
        let creates_before = creates();
        let events = collect_events(start_backup(
            &env, &storage, &candidate, storage_id, user_id, &dek,
        ))
        .await;

        assert!(events.error.is_none(), "{:?}", events.error);
        assert!(events.completed);
        assert_eq!(events.versions.len(), 2, "replayed version, then a new one");
        assert_eq!(events.versions[0], (old_version, 1));
        let (new_version, number) = events.versions[1];
        assert_eq!(number, 2);
        // Every chunk event belongs to the new version: slot 0 of the old one was
        // refused before anything was reported for it.
        assert!(events.chunks.iter().all(|(v, _)| *v == new_version));
        let sizes: Vec<u32> = events.chunks.iter().map(|(_, c)| c.size).collect();
        assert_eq!(
            sizes,
            vec![
                4 * MIB as u32,
                4 * MIB as u32,
                (data.len() - 8 * MIB) as u32
            ]
        );
        assert_eq!(
            restore_version(&env, &storage, &dek, new_version).await,
            data
        );

        // Only the new version is marked complete; the old one keeps its chunks.
        assert!(statuses_of(&env, old_version).is_empty());
        assert_eq!(
            statuses_of(&env, new_version),
            vec![
                FileVersionStatus::UploadCompleted,
                FileVersionStatus::VerifiedOnRemoteStorage
            ]
        );
        let old_chunks = env
            .chunk_api
            .get_chunks_for_version(GetFileVersionChunksRequest {
                version_id: old_version,
            })
            .await
            .unwrap()
            .chunks;
        assert_eq!(
            old_chunks.iter().map(|c| c.size).collect::<Vec<_>>(),
            vec![2 * MIB as i64; 2]
        );
        assert_eq!(
            creates() - creates_before,
            2,
            "the replay and the new version"
        );

        // A second run with the same scan result replays both versions.
        let again = collect_events(start_backup(
            &env, &storage, &candidate, storage_id, user_id, &dek,
        ))
        .await;
        assert!(again.error.is_none(), "{:?}", again.error);
        assert!(again.completed);
        assert_eq!(again.versions, vec![(old_version, 1), (new_version, 2)]);
        assert_eq!(
            env.file_version_api
                .server()
                .max_version(&candidate.blind_index),
            Some(2)
        );
        assert_eq!(
            creates() - creates_before,
            4,
            "two more requests, both replayed"
        );
        assert_eq!(
            restore_version(&env, &storage, &dek, new_version).await,
            data
        );
    }

    /// See [`resume_of_2mib_partial_moves_to_new_version`]: legacy chunks.
    #[tokio::test]
    async fn legacy_2mib_partial_version_resumes_into_new_version_and_restores() {
        resume_of_2mib_partial_moves_to_new_version(true).await;
    }

    /// See [`resume_of_2mib_partial_moves_to_new_version`]: v2 chunks.
    #[tokio::test]
    async fn v2_2mib_partial_version_resumes_into_new_version_and_restores() {
        resume_of_2mib_partial_moves_to_new_version(false).await;
    }

    /// Upgrade with an unfinished upload, and the file edited before the next
    /// run: the scan gives it a new size, mtime and name nonce, so the replayed
    /// key is refused as reused, the unfinished version is adopted as the base
    /// (the existing conflict recovery) and the edit becomes a fresh version
    /// with only 4 MiB chunks. It completes and restores the edited bytes; the
    /// unfinished version is never marked complete.
    #[tokio::test]
    async fn legacy_2mib_partial_then_edit_completes_on_a_fresh_version() {
        let before = multi_chunk_data();
        let (dir, candidate) = temp_candidate(&before);
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let versions = MockFileVersionApi::with_server(FakeVersionServer::default());
        let old_version =
            interrupted_version(&versions, &candidate, storage_id, user_id, &dek).await;
        let env = TestEnv {
            file_version_api: versions,
            ..make_env().await
        };
        let storage = MockStorage::new();
        for (slot, piece) in [&before[..2 * MIB], &before[2 * MIB..4 * MIB]]
            .iter()
            .enumerate()
        {
            seed_legacy_chunk(
                &storage,
                &env.chunk_api,
                &dek,
                user_id,
                piece,
                Some((old_version, slot as i32)),
            );
        }

        // The edit: other bytes, another size, a later mtime, a new name nonce.
        let mut after = before.clone();
        after[0] ^= 0xFF;
        after.extend_from_slice(&[7u8; 5 * MIB]);
        std::fs::write(dir.path().join("file.bin"), &after).unwrap();
        let edited = ClientBackupCandidate {
            size: after.len() as i64,
            mtime: candidate.mtime + chrono::Duration::minutes(5),
            encrypted_name_nonce: vec![9, 9, 9],
            ..candidate.clone()
        };

        let mut rx = start_backup(&env, &storage, &edited, storage_id, user_id, &dek);
        let (new_version, number, chunks) = drain_events(&mut rx).await;

        assert_ne!(new_version, old_version);
        assert_eq!(number, 2);
        assert!(
            chunks[..chunks.len() - 1]
                .iter()
                .all(|c| c.size == 4 * MIB as u32)
        );
        assert_eq!(
            restore_version(&env, &storage, &dek, new_version).await,
            after
        );
        assert!(statuses_of(&env, old_version).is_empty());
        assert_eq!(statuses_of(&env, new_version).len(), 2);
    }

    /// No loop: the file moves to a new version at most once per run. Run 2
    /// finds slot 0 of the replayed version holding other bytes and completes on
    /// version 2. In run 3 (another chunk API whose state disagrees with the
    /// file for both versions), the new version's slot 0 holds other bytes too:
    /// the file fails with a clear error after exactly two create requests, and
    /// no version is marked complete.
    #[tokio::test]
    async fn moving_to_a_new_version_happens_at_most_once_per_run() {
        let data = b"what the file holds now";
        let (_dir, candidate) = temp_candidate(data);
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let versions = MockFileVersionApi::with_server(FakeVersionServer::default());
        let v1 = interrupted_version(&versions, &candidate, storage_id, user_id, &dek).await;

        // Run 2: slot 0 holds other bytes, the file completes on version 2.
        let env = TestEnv {
            file_version_api: versions.clone(),
            ..make_env().await
        };
        let storage = MockStorage::new();
        seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            b"what the file held before",
            Some((v1, 0)),
        );
        let run2 = collect_events(start_backup(
            &env, &storage, &candidate, storage_id, user_id, &dek,
        ))
        .await;
        assert!(run2.error.is_none(), "{:?}", run2.error);
        assert!(run2.completed);
        let (v2, _) = run2.versions[1];
        assert_eq!(restore_version(&env, &storage, &dek, v2).await, data);

        // Run 3: both versions disagree with the file.
        versions.statuses.lock().unwrap().clear();
        let creates_before = versions.created.lock().unwrap().len();
        let env = TestEnv {
            file_version_api: versions.clone(),
            ..make_env().await
        };
        let storage = MockStorage::new();
        seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            b"other bytes one",
            Some((v1, 0)),
        );
        seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            b"other bytes two",
            Some((v2, 0)),
        );
        let run3 = collect_events(start_backup(
            &env, &storage, &candidate, storage_id, user_id, &dek,
        ))
        .await;

        assert_eq!(run3.versions, vec![(v1, 1), (v2, 2)]);
        assert!(!run3.completed);
        match run3.error {
            Some(AppError::Conflict { message, .. }) => {
                assert_eq!(message, VERSION_CHUNKS_MISMATCH_MESSAGE)
            }
            other => panic!("expected the mismatch error, got {other:?}"),
        }
        assert_eq!(versions.created.lock().unwrap().len() - creates_before, 2);
        assert!(
            versions.statuses.lock().unwrap().is_empty(),
            "nothing marked complete"
        );
    }

    /// The check before completion: every chunk registered fine, but the version
    /// also holds a chunk at an index past the end of the file (left by an
    /// earlier attempt). Such a version is never marked complete; the file is
    /// uploaded into a new version, which completes.
    #[tokio::test]
    async fn version_with_an_extra_registered_chunk_is_not_marked_complete() {
        let data = b"one small chunk";
        let (_dir, candidate) = temp_candidate(data);
        let dek = Dek::generate().unwrap();
        let user_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let versions = MockFileVersionApi::with_server(FakeVersionServer::default());
        let v1 = interrupted_version(&versions, &candidate, storage_id, user_id, &dek).await;
        let env = TestEnv {
            file_version_api: versions,
            ..make_env().await
        };
        let storage = MockStorage::new();
        seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            user_id,
            b"leftover",
            Some((v1, 1)),
        );

        let events = collect_events(start_backup(
            &env, &storage, &candidate, storage_id, user_id, &dek,
        ))
        .await;

        assert!(events.error.is_none(), "{:?}", events.error);
        assert!(events.completed);
        assert_eq!(events.versions.len(), 2);
        let (v2, _) = events.versions[1];
        assert!(statuses_of(&env, v1).is_empty());
        assert_eq!(statuses_of(&env, v2).len(), 2);
        assert_eq!(restore_version(&env, &storage, &dek, v2).await, data);
    }

    /// Storage for [`dropped_receiver_never_marks_the_version_complete`] that
    /// makes the interleaving of `backup_file` and the test deterministic.
    ///
    /// The second `put` (chunk index 1) tells the test it has arrived
    /// (`reached`) and then waits for `release`, so the backup task cannot run
    /// ahead of the test, whatever the event channel buffers or the scheduler
    /// does. `backup_file` owns this value, so `_task_alive` is dropped exactly
    /// when the spawned task ends: the test awaits that instead of sleeping.
    struct GatedStorage {
        inner: MockStorage,
        puts: Arc<Mutex<usize>>,
        reached: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        _task_alive: tokio::sync::oneshot::Sender<()>,
    }
    #[async_trait]
    impl StoragePort for GatedStorage {
        async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
            let nth = {
                let mut puts = self.puts.lock().unwrap();
                *puts += 1;
                *puts
            };
            if nth == 2 {
                // `notify_one` keeps a permit if the test is not waiting yet,
                // and so does `release`: no lost wake-up either way.
                self.reached.notify_one();
                self.release.notified().await;
            }
            self.inner.put(key, data).await
        }
        async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
            self.inner.get(key).await
        }
        async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
            self.inner.delete(key).await
        }
        async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            self.inner.list(prefix).await
        }
        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            self.inner.exists(key).await
        }
    }

    /// A caller that stops listening mid-file (e.g. a cancelled job) leaves the
    /// version `Uploading`: it is never marked complete with missing chunks.
    ///
    /// Deterministic: the upload of chunk 1 is held (see [`GatedStorage`]) until
    /// the test has dropped the receiver, and the test then waits for the
    /// backup task itself to end. The chunk already in flight when the caller
    /// stops is still uploaded and registered (its send then fails); nothing
    /// after it is, and the version gets no status update.
    #[tokio::test]
    async fn dropped_receiver_never_marks_the_version_complete() {
        // Three chunks: 4 MiB, 4 MiB, and the rest.
        let data = multi_chunk_data();
        let (_dir, candidate) = temp_candidate(&data);
        let env = make_env().await;
        let puts = Arc::new(Mutex::new(0));
        let reached = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (task_alive, task_ended) = tokio::sync::oneshot::channel::<()>();
        let storage = GatedStorage {
            inner: MockStorage::new(),
            puts: puts.clone(),
            reached: reached.clone(),
            release: release.clone(),
            _task_alive: task_alive,
        };
        let dek = Dek::generate().unwrap();
        let mut rx = backup_file(
            env.clone(),
            storage,
            candidate.clone(),
            Uuid::from_u128(1),
            Uuid::from_u128(2),
            Uuid::now_v7(),
            Uuid::now_v7(),
            dek,
            ServerVersionCache::new(),
        );
        assert!(matches!(
            rx.recv().await,
            Some(Ok(BackupFileEvent::VersionCreated { .. }))
        ));
        assert!(matches!(
            rx.recv().await,
            Some(Ok(BackupFileEvent::Chunk(_)))
        ));

        // The task is now held inside the upload of chunk 1: only chunk 0 is
        // registered and nothing can have run ahead.
        reached.notified().await;
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 1);

        // Stop listening, then let the in-flight upload finish.
        drop(rx);
        release.notify_one();

        // Wait for the backup task to end (it drops the storage, and with it
        // the oneshot sender). An error here only means "sender dropped".
        assert!(task_ended.await.is_err(), "nothing sends on this channel");

        // Chunk 1 was in flight, so it was uploaded and registered; its send
        // failed and the task stopped: chunk 2 was never uploaded.
        assert_eq!(
            *puts.lock().unwrap(),
            2,
            "no upload after the caller stopped"
        );
        assert_eq!(env.chunk_api.created.lock().unwrap().len(), 2);
        // The version is never marked UploadCompleted / Verified.
        assert!(env.file_version_api.statuses.lock().unwrap().is_empty());
    }

    /// A slot learned from an earlier conflict in the same file is reused without
    /// another upload: `adopt_registered_slot` reads the version once and answers
    /// for every index from that read, matching either id scheme, and tells a
    /// slot with other bytes apart from an empty one.
    #[tokio::test]
    async fn adopt_registered_slot_reads_the_version_once() {
        let env = make_env().await;
        let dek = Dek::generate().unwrap();
        let codec = ChunkCodec::new(&dek).unwrap();
        let version_id = Uuid::now_v7();
        let storage = MockStorage::new();
        seed_legacy_chunk(
            &storage,
            &env.chunk_api,
            &dek,
            Uuid::now_v7(),
            b"a",
            Some((version_id, 0)),
        );
        let id_b = codec.v2_keys().chunk_id(b"b");
        env.chunk_api.seed_row(
            &id_b,
            1,
            v2_storage_meta(&ObjectKey::new("u/b".to_string()), &id_b),
            Some((version_id, 1)),
        );
        let mut slots = None;

        let a = adopt_registered_slot(&env, &codec, &mut slots, version_id, 0, b"a").await;
        let b = adopt_registered_slot(&env, &codec, &mut slots, version_id, 1, b"b").await;
        let wrong = adopt_registered_slot(&env, &codec, &mut slots, version_id, 1, b"x").await;
        let empty = adopt_registered_slot(&env, &codec, &mut slots, version_id, 2, b"a").await;

        assert_eq!(a.unwrap(), SlotState::Same(Sha256::digest(b"a").into()));
        assert_eq!(b.unwrap(), SlotState::Same(id_b));
        assert_eq!(wrong.unwrap(), SlotState::Other);
        assert_eq!(empty.unwrap(), SlotState::Empty);
        assert_eq!(*env.chunk_api.version_reads.lock().unwrap(), 1);
    }

    /// S3 regression scenarios (credential denial and reconnect, two devices on
    /// one bucket) on this module's fakes. Lives in
    /// `backup_file/tests/s3_regressions.rs`.
    mod s3_regressions;
}
