use api_types::{
    backup_config::GetBackupConfigRequest,
    chunk::ChunkStorageMeta,
    remote_file_version::ListAllVersionsRequest,
    remote_storage::{
        GetRemoteStorageRequest, RemoteStorageConfig, RemoteStorageStatus,
        UpdateRemoteStorageStatusRequest,
    },
    restore::RestoreResult,
    restore_file_info::{GetFileVersionChunksRequest, RestoreChunkInfo},
    restore_job::{
        CompleteRestoreJobFileRequest, CompleteRestoreJobRequest, CreateRestoreJobFileRequest,
        CreateRestoreJobRequest, OverwriteBehavior, RestoreDestination, ResumeRestoreJobRequest,
    },
};
use chrono::Utc;
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{debug, error, info, warn};
use uuid::Uuid;

use crate::{
    adapters::{aes_gcm_encryptor::AesGcmEncryptor, zstd_compressor::ZstdCompressor},
    applications::{
        backup::backup_config::decrypt_backup_config,
        restore::{
            already_restored::{
                find_restored_local_copy, find_restored_remote_copy, local_keep_both_candidate,
            },
            env::RestoreEnv,
            restore_file::{restore_file_with_modified_time, restore_single_chunk},
            resume::{RegisteredFile, resume_plan},
            storage_factory::{StorageLayout, create_storage_port, ensure_supported_storage_type},
        },
    },
    domain::{
        chunk_codec::ChunkCodec, dek::Dek, derived_keys::DerivedKeys,
        metadata_crypto::encrypt_file_path, restore_path::validate_relative_restore_path,
    },
    model::app_error::AppError,
    model::base::{AppResult, EncryptedData},
    model::file::ObjectKey,
    ports::{
        Encryptor, api::backup_config_api_port::BackupConfigApiPort,
        api::chunk_api_port::ChunkApiPort,
        api::remote_file_version_api_port::RemoteFileVersionApiPort,
        api::remote_storage_api_port::RemoteStorageApiPort,
        api::restore_job_api_port::RestoreJobApiPort, storage::StoragePort,
    },
};

pub use api_types::restore::RestoreResult as RestoreResultType;

/// A file selected for restore, provided by the caller (UI / Tauri command).
#[derive(Debug, Clone)]
pub struct RestoreFileSelection {
    pub version_id: Uuid,
    pub file_path: String,
    pub size: i64,
    pub version: u32,
}

enum RestoreTarget {
    Local { base_dest: PathBuf },
    ConfiguredStorage { storage: Box<dyn StoragePort> },
}

enum RemoteConflictDecision {
    Write(ObjectKey),
    Skip,
}

enum RemoteRestoreOutcome {
    Restored {
        bytes_restored: u64,
        chunks_completed: u32,
        destination_key: ObjectKey,
    },
    /// Not written: the file is already at `destination_key` (SkipIfExists found
    /// something there, or a "Keep both" resume found the copy the interrupted
    /// run wrote).
    Skipped { destination_key: ObjectKey },
    /// The user cancelled while the file was downloading; nothing was written.
    Cancelled,
}

/// The modified time each selected version's file had when it was backed up, keyed
/// by version id, so restored files keep their original time instead of the time of
/// the restore (galleries and file managers sort files without metadata by it).
///
/// The time is the `local_file_updated_at` the backup recorded on the file version
/// (plaintext metadata on the server, like the size), read with one
/// `list_all_versions` call for the config; it does not depend on a local index,
/// so it is also there on a new device.
///
/// Best effort: if the listing fails, the map is empty and every file is restored
/// with the restore time, exactly as before this lookup existed. A version missing
/// from the listing simply gets no time. Neither case fails the restore.
async fn original_modified_times<E: RestoreEnv>(
    env: &E,
    backup_config_id: Uuid,
    files: &[RegisteredFile],
) -> HashMap<Uuid, SystemTime> {
    let wanted: HashSet<Uuid> = files.iter().map(|f| f.selection.version_id).collect();
    if wanted.is_empty() {
        return HashMap::new();
    }
    match env
        .remote_file_version_api()
        .list_all_versions(ListAllVersionsRequest { backup_config_id })
        .await
    {
        Ok(response) => modified_times_for(&wanted, response.versions),
        Err(e) => {
            warn!(
                error = %e,
                "Could not look up the original modified times; restored files get the restore time"
            );
            HashMap::new()
        }
    }
}

/// Keeps the recorded modified time of each wanted version (pure, for testing).
fn modified_times_for(
    wanted: &HashSet<Uuid>,
    versions: Vec<api_types::remote_file_version::RemoteFileVersion>,
) -> HashMap<Uuid, SystemTime> {
    versions
        .into_iter()
        .filter(|v| wanted.contains(&v.id))
        .map(|v| (v.id, SystemTime::from(v.local_file_updated_at)))
        .collect()
}

/// `error_message` stored on a restore job the user cancelled. The job ends
/// `interrupted` (there is no `cancelled` status) so it can be resumed later.
pub const RESTORE_CANCELLED_MESSAGE: &str = "Restore cancelled by user";

/// Starts a restore job that downloads, decrypts, decompresses, and reassembles
/// the selected file versions.
///
/// This is the top-level entry point for restore, mirroring `start_backup` from backup_job.rs.
/// It spawns a background tokio task and returns an mpsc receiver that streams `RestoreResult`
/// events for progress tracking.
///
/// High-level flow:
/// 1. Fetch and decrypt storage config (same as backup)
/// 2. Pre-restore integrity check — verify all required chunks exist in remote storage
/// 3. Create restore job in DB
/// 4. For each selected file: fetch chunks, download+decrypt+decompress, write atomically
/// 5. Complete restore job
///
/// `device_id` is the device running the restore. It is stored on the job so stale-job
/// cleanup and resume only ever touch restores that wrote to this device's disk.
///
/// Cancelling `cancel` stops the restore at the next file or chunk boundary: the file
/// in progress is discarded (its `.cloudless.tmp` is deleted), the job ends
/// `interrupted` with its remaining files still pending, and the last event is
/// `RestoreResult::Cancelled`.
#[allow(clippy::too_many_arguments)]
pub fn start_restore<E: RestoreEnv + Send + Sync + 'static>(
    env: E,
    dek: Dek,
    device_id: Uuid,
    config_id: Uuid,
    file_selections: Vec<RestoreFileSelection>,
    destination: RestoreDestination,
    overwrite_behavior: OverwriteBehavior,
    cancel: CancellationToken,
) -> mpsc::Receiver<RestoreResult> {
    let (tx, rx) = mpsc::channel(32);

    tokio::spawn(async move {
        let result = run_restore(
            &tx,
            &env,
            &dek,
            device_id,
            config_id,
            &file_selections,
            &destination,
            &overwrite_behavior,
            &cancel,
        )
        .await;
        report_restore_failure(&tx, &env, config_id, result).await;
    });

    rx
}

/// Resumes an interrupted restore job: claims it on the server (interrupted → running),
/// then restores only its pending files, with the job's original destination and
/// overwrite behaviour, updating the same job record. Streams the same events as
/// [`start_restore`].
///
/// Files restored before the interruption are not touched again. A pending file that
/// was in fact written just before the interruption (written, but the completion
/// never reached the server) is handled by the job's overwrite behaviour: skipped
/// with SkipIfExists, rewritten with Overwrite, and written as a second copy with
/// KeepBoth.
///
/// `cancel` behaves as in [`start_restore`]: the job goes back to `interrupted`.
pub fn resume_restore<E: RestoreEnv + Send + Sync + 'static>(
    env: E,
    dek: Dek,
    device_id: Uuid,
    job_id: Uuid,
    cancel: CancellationToken,
) -> mpsc::Receiver<RestoreResult> {
    let (tx, rx) = mpsc::channel(32);

    tokio::spawn(async move {
        let result = run_resume(&tx, &env, &dek, device_id, job_id, &cancel).await;
        // config_id is only used for logging here; the job id identifies the restore.
        report_restore_failure(&tx, &env, job_id, result).await;
    });

    rx
}

/// Reports a restore or resume that failed before its job was running (errors after
/// that are classified and reported by [`record_job_failure`]): logs it, flags
/// expired storage auth so the UI can prompt for reauth, and sends a final `Failed`
/// event. No-op on success.
async fn report_restore_failure<E: RestoreEnv>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    config_id: Uuid,
    result: AppResult<()>,
) {
    {
        if let Err(reason) = result {
            error!(config_id = %config_id, error = %reason, "Restore failed");
            flag_expired_storage(env, &reason).await;

            if tx
                .send(RestoreResult::Failed {
                    reason: reason.to_string(),
                    file_path: None,
                })
                .await
                .is_err()
            {
                error!(config_id = %config_id, "Restore result channel closed — UI may not receive failure notification");
            }
        }
    }
}

/// If `error` says a storage's OAuth token expired, marks that storage
/// `AuthTokenExpired` via the API so the UI prompts the user to reauthorise.
/// Failures to do so are logged: the restore error itself is still reported.
async fn flag_expired_storage<E: RestoreEnv>(env: &E, error: &AppError) {
    if let AppError::AuthTokenExpired { storage_id } = error {
        let update_req = UpdateRemoteStorageStatusRequest {
            id: *storage_id,
            status: RemoteStorageStatus::AuthTokenExpired,
        };
        if let Err(e) = env.remote_storage_api().update_status(update_req).await {
            error!(
                storage_id = %storage_id,
                error = %e,
                "Failed to mark storage as AuthTokenExpired"
            );
        }
    }
}

/// Whether a restore that stopped on `error` can be resumed (job `interrupted`)
/// or must end `failed` (D6).
///
/// Resumable: anything that can go away on its own or once the user acts — network
/// drops, storage or API errors, expired sign-in, a full or read-only disk. Not
/// resumable: [`AppError::Integrity`] (corrupt or tampered data; retrying would
/// restore the same bad bytes) and [`AppError::Validation`] (the request itself is
/// wrong, e.g. an unsafe path). Matched exhaustively so a new error variant has to
/// be classified on purpose.
pub(crate) fn restore_failure_is_resumable(error: &AppError) -> bool {
    match error {
        AppError::Integrity { .. } | AppError::Validation { .. } => false,
        AppError::Network { .. }
        | AppError::NotFound { .. }
        | AppError::PermissionDenied { .. }
        | AppError::Internal { .. }
        | AppError::Conflict { .. }
        | AppError::AuthTokenExpired { .. }
        // Clears once the account's limits change.
        | AppError::LimitReached { .. } => true,
    }
}

/// Ends a job the user cancelled: stores it as `interrupted` with
/// [`RESTORE_CANCELLED_MESSAGE`] (files not yet restored stay pending, so it can be
/// resumed) and sends the final `Cancelled` event.
async fn finish_cancelled<E: RestoreEnv>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    job_id: Uuid,
    files_completed: usize,
) {
    info!(job_id = %job_id, files_completed, "Restore cancelled by user");
    if let Err(api_err) = env
        .restore_job_api()
        .complete_job(CompleteRestoreJobRequest {
            id: job_id,
            status: "interrupted".to_string(),
            error_message: Some(RESTORE_CANCELLED_MESSAGE.to_string()),
        })
        .await
    {
        // The job stays 'running'; the next app start marks it 'interrupted'.
        error!(job_id = %job_id, error = %api_err, "Failed to mark cancelled restore job as interrupted");
    }
    if tx
        .send(RestoreResult::Cancelled { files_completed })
        .await
        .is_err()
    {
        warn!(job_id = %job_id, "Restore result channel closed before the cancel was reported");
    }
}

/// The backup a restore reads from: its decrypted config, storage config and keys.
struct RestoreSource {
    backup_config: api_types::backup_config::DecryptedBackupConfig,
    storage_config: RemoteStorageConfig,
    derived_keys: DerivedKeys,
}

/// Fetches and decrypts the backup config and its storage config, then announces
/// `ConfigLoaded`. Shared by a new restore and a resumed one.
async fn load_restore_source<E: RestoreEnv>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    dek: &Dek,
    config_id: Uuid,
) -> AppResult<RestoreSource> {
    info!("Fetching backup config and storage config");
    let config_response = env
        .backup_config_api()
        .get_by_id(GetBackupConfigRequest { id: config_id })
        .await?;
    let derived_keys = DerivedKeys::derive(dek)?;
    let backup_config = decrypt_backup_config(config_response.config, &derived_keys.metadata_key)?;

    let storage_response = env
        .remote_storage_api()
        .get_by_id(GetRemoteStorageRequest {
            id: backup_config.storage_id,
        })
        .await?;
    let remote_storage = storage_response.storage;
    // A storage type added in a later version can't be read by this build.
    ensure_supported_storage_type(&remote_storage.storage_type)?;

    // Decrypt storage config using DEK
    let encrypted_data: EncryptedData = remote_storage.config.try_into()?;
    let encryptor = AesGcmEncryptor::new(dek)?;
    let decrypted_config = encryptor.decrypt(&encrypted_data)?;
    let storage_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;

    let _ = tx
        .send(RestoreResult::ConfigLoaded {
            storage_id: backup_config.storage_id,
        })
        .await;

    Ok(RestoreSource {
        backup_config,
        storage_config,
        derived_keys,
    })
}

#[tracing::instrument(skip(tx, env, dek, file_selections), fields(config_id = %config_id, num_files = file_selections.len()))]
#[allow(clippy::too_many_arguments)]
async fn run_restore<E: RestoreEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    dek: &Dek,
    device_id: Uuid,
    config_id: Uuid,
    file_selections: &[RestoreFileSelection],
    destination: &RestoreDestination,
    overwrite_behavior: &OverwriteBehavior,
    cancel: &CancellationToken,
) -> AppResult<()> {
    // ── 1. Fetch backup config + remote storage config ────────────
    let source = load_restore_source(tx, env, dek, config_id).await?;

    // Cancelled before any job exists: nothing to record, just say so.
    if cancel.is_cancelled() {
        let _ = tx
            .send(RestoreResult::Cancelled { files_completed: 0 })
            .await;
        return Ok(());
    }

    let (destination_type, destination_storage_id, destination_prefix) =
        restore_destination_metadata(destination, source.backup_config.user_id);

    // ── 2. Create restore job in DB (early, so failures are recorded) ──
    let job_response = env
        .restore_job_api()
        .create_job(CreateRestoreJobRequest {
            backup_config_id: config_id,
            overwrite_behavior: overwrite_behavior.clone(),
            destination_type,
            destination_storage_id,
            destination_prefix,
            started_at: Utc::now(),
            device_id: Some(device_id),
        })
        .await?;
    let job_id = job_response.id;

    // From here on, any failure must be recorded against this job.
    let result = async {
        // Register every file as 'pending' before restoring any, so if the restore is
        // interrupted the job knows exactly which files are left to resume.
        let files = register_job_files(env, job_id, file_selections, &source.derived_keys).await?;
        run_restore_inner(
            tx,
            env,
            dek,
            &source,
            &files,
            destination,
            overwrite_behavior,
            job_id,
            false,
            cancel,
        )
        .await
    }
    .await;
    record_job_failure(tx, env, job_id, result).await;
    Ok(())
}

/// Claims an interrupted job and restores its pending files (see [`resume_restore`]).
async fn run_resume<E: RestoreEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    dek: &Dek,
    device_id: Uuid,
    job_id: Uuid,
    cancel: &CancellationToken,
) -> AppResult<()> {
    // Claiming first means a second resume of the same job fails with 409 here,
    // before anything is written.
    let claimed = env
        .restore_job_api()
        .resume_job(ResumeRestoreJobRequest {
            id: job_id,
            device_id,
        })
        .await?
        .job;
    info!(job_id = %job_id, pending = claimed.pending_files.len(), "Resuming interrupted restore");

    // The job is 'running' again: from here on, failures are recorded against it.
    let result = async {
        let source = load_restore_source(tx, env, dek, claimed.job.backup_config_id).await?;
        let plan = resume_plan(&claimed, &source.derived_keys.metadata_key)?;
        run_restore_inner(
            tx,
            env,
            dek,
            &source,
            &plan.files,
            &plan.destination,
            &plan.overwrite_behavior,
            job_id,
            true,
            cancel,
        )
        .await
    }
    .await;
    record_job_failure(tx, env, job_id, result).await;
    Ok(())
}

/// Creates one 'pending' restore_job_files row per selected file (path encrypted),
/// returning each selection paired with its row id.
async fn register_job_files<E: RestoreEnv>(
    env: &E,
    job_id: Uuid,
    file_selections: &[RestoreFileSelection],
    derived_keys: &DerivedKeys,
) -> AppResult<Vec<RegisteredFile>> {
    let mut files = Vec::with_capacity(file_selections.len());
    for selection in file_selections {
        let encrypted = encrypt_file_path(
            &selection.file_path,
            &derived_keys.metadata_key,
            &derived_keys.index_key,
        )?;
        let response = env
            .restore_job_api()
            .create_job_file(CreateRestoreJobFileRequest {
                job_id,
                remote_file_version_id: selection.version_id,
                encrypted_name: encrypted.encrypted_name,
                name_nonce: encrypted.nonce,
                blind_index: encrypted.blind_index,
                original_size: selection.size,
            })
            .await?;
        files.push(RegisteredFile {
            selection: selection.clone(),
            job_file_id: response.id,
        });
    }
    Ok(files)
}

/// Records and reports an error that stopped a running job. No-op on success.
///
/// The error is classified by [`restore_failure_is_resumable`]: resumable errors end
/// the job `interrupted` and send `Interrupted`, integrity errors end it `failed` and
/// send `Failed`. Expired storage auth is flagged for reauth. If the server can't be
/// reached (connection lost) the job stays 'running'; the next app start marks it
/// 'interrupted' so the user can resume it.
async fn record_job_failure<E: RestoreEnv>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    job_id: Uuid,
    result: AppResult<()>,
) {
    let Err(e) = result else {
        return;
    };
    let resumable = restore_failure_is_resumable(&e);
    error!(job_id = %job_id, error = %e, resumable, "Restore stopped");
    flag_expired_storage(env, &e).await;

    let reason = e.to_string();
    let status = if resumable { "interrupted" } else { "failed" };
    if let Err(api_err) = env
        .restore_job_api()
        .complete_job(CompleteRestoreJobRequest {
            id: job_id,
            status: status.to_string(),
            error_message: Some(reason.clone()),
        })
        .await
    {
        error!(job_id = %job_id, status, error = %api_err, "Failed to record restore job outcome");
    }

    let event = if resumable {
        RestoreResult::Interrupted {
            reason,
            file_path: None,
        }
    } else {
        RestoreResult::Failed {
            reason,
            file_path: None,
        }
    };
    if tx.send(event).await.is_err() {
        error!(job_id = %job_id, "Restore result channel closed — UI may not receive failure notification");
    }
}

/// Records a finished file (completed or skipped) on the server.
///
/// Errors are returned, not just logged: the job record is how an interrupted restore
/// knows what is left, so if progress can't be saved (e.g. the connection dropped)
/// the restore stops here rather than carry on with a record that no longer matches
/// the disk.
async fn record_file_done<E: RestoreEnv>(
    env: &E,
    req: CompleteRestoreJobFileRequest,
) -> AppResult<()> {
    env.restore_job_api().complete_job_file(req).await?;
    Ok(())
}

/// Reason recorded for a file whose backed-up chunks do not add up to its size.
pub(crate) const INCOMPLETE_VERSION_MESSAGE: &str = "Backup of this version is incomplete";

/// Whether a version's chunks (plaintext `size` per chunk) add up exactly to the
/// version's recorded size.
///
/// A shortfall means the backup stopped before every chunk was recorded, so restoring
/// would produce a truncated file. A negative chunk size is corrupt metadata and also
/// counts as incomplete. Summed as `i128` so no realistic input can overflow.
fn version_chunks_cover_size(expected_size: i64, chunks: &[RestoreChunkInfo]) -> bool {
    if chunks.iter().any(|chunk| chunk.size < 0) {
        return false;
    }
    let total: i128 = chunks.iter().map(|chunk| i128::from(chunk.size)).sum();
    total == i128::from(expected_size)
}

/// What to record about a file that failed to restore.
struct FileFailure<'a> {
    job_file_id: Uuid,
    file_path: &'a str,
    restored_size: i64,
    total_chunks: i32,
    destination_path: Option<String>,
    reason: String,
    /// See [`restore_failure_is_resumable`]: decides `interrupted` vs `failed`.
    resumable: bool,
}

impl FileFailure<'_> {
    /// Fills `reason` and `resumable` from the error that stopped the file.
    fn with_error(self, error: &AppError) -> Self {
        Self {
            reason: error.to_string(),
            resumable: restore_failure_is_resumable(error),
            ..self
        }
    }
}

/// The single per-file failure path: marks the job file failed, tells the UI, and
/// ends the whole job (a failed file stops the restore). A resumable failure (D6)
/// ends the job `interrupted` and sends `Interrupted`, so Resume retries this file
/// and the rest; an integrity failure ends it `failed` and sends `Failed`.
///
/// Server errors are logged rather than returned: the restore has already failed and
/// the original reason is what the user needs to see.
async fn fail_file_and_job<E: RestoreEnv>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    job_id: Uuid,
    failure: FileFailure<'_>,
) {
    let FileFailure {
        job_file_id,
        file_path,
        restored_size,
        total_chunks,
        destination_path,
        reason,
        resumable,
    } = failure;

    if let Err(api_err) = env
        .restore_job_api()
        .complete_job_file(CompleteRestoreJobFileRequest {
            id: job_file_id,
            restored_size,
            total_chunks,
            status: "failed".to_string(),
            destination_path,
            error_message: Some(reason.clone()),
        })
        .await
    {
        error!(job_file_id = %job_file_id, error = %api_err, "Failed to mark restore job file as failed");
    }

    let event = if resumable {
        RestoreResult::Interrupted {
            reason: reason.clone(),
            file_path: Some(file_path.to_string()),
        }
    } else {
        RestoreResult::Failed {
            reason: reason.clone(),
            file_path: Some(file_path.to_string()),
        }
    };
    if tx.send(event).await.is_err() {
        error!(file_path = %file_path, error = %reason, "Restore file failed and result channel closed");
    }

    let status = if resumable { "interrupted" } else { "failed" };
    if let Err(api_err) = env
        .restore_job_api()
        .complete_job(CompleteRestoreJobRequest {
            id: job_id,
            status: status.to_string(),
            error_message: Some(reason),
        })
        .await
    {
        error!(job_id = %job_id, status, error = %api_err, "Failed to record restore job outcome");
    }
}

/// Inner restore logic, called after the job is created in the DB.
/// Any error returned will be recorded against the job by the caller.
///
/// `cancel` is checked between files and chunks (and raced against the chunk in
/// flight); on cancel the job is ended via [`finish_cancelled`] and `Ok` is returned.
#[tracing::instrument(skip_all, fields(job_id = %job_id))]
#[allow(clippy::too_many_arguments)]
async fn run_restore_inner<E: RestoreEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<RestoreResult>,
    env: &E,
    dek: &Dek,
    source: &RestoreSource,
    files: &[RegisteredFile],
    destination: &RestoreDestination,
    overwrite_behavior: &OverwriteBehavior,
    job_id: Uuid,
    resuming: bool,
    cancel: &CancellationToken,
) -> AppResult<()> {
    let backup_config = &source.backup_config;
    let storage_config = &source.storage_config;
    // ── Pre-restore integrity check ────────────────────────────
    info!("Starting pre-restore integrity check");
    // Fetch chunks for every selected file version and verify they exist in storage.
    let storage_type = match storage_config {
        RemoteStorageConfig::Aws(_) => "S3",
        RemoteStorageConfig::GoogleDrive(_) => "GoogleDrive",
        RemoteStorageConfig::OneDrive(_) => "OneDrive",
        RemoteStorageConfig::Dropbox(_) => "Dropbox",
        RemoteStorageConfig::LocalFilesystem(_) => "LocalFilesystem",
        RemoteStorageConfig::Sftp(_) => "Sftp",
    };
    info!(storage_type, "Creating storage adaptor for integrity check");
    let storage = create_storage_port(
        storage_config,
        backup_config.storage_id,
        StorageLayout::BackupChunks,
    )
    .await?;
    info!("Storage adaptor created successfully");

    let mut file_chunks = Vec::with_capacity(files.len());
    let mut total_chunks: usize = 0;

    for RegisteredFile {
        selection,
        job_file_id,
    } in files
    {
        if cancel.is_cancelled() {
            finish_cancelled(tx, env, job_id, 0).await;
            return Ok(());
        }
        let chunks_response = env
            .chunk_api()
            .get_chunks_for_version(GetFileVersionChunksRequest {
                version_id: selection.version_id,
            })
            .await?;
        debug!(
            file_path = %selection.file_path,
            version_id = %selection.version_id,
            num_chunks = chunks_response.chunks.len(),
            "Fetched chunks for file version"
        );
        total_chunks += chunks_response.chunks.len();
        file_chunks.push((selection, *job_file_id, chunks_response.chunks));
    }

    let _ = tx
        .send(RestoreResult::VerifyingChunks {
            total_files: files.len(),
            total_chunks,
        })
        .await;

    let mut available: usize = 0;
    let mut missing: usize = 0;

    for (selection, _, chunks) in &file_chunks {
        for chunk_info in chunks {
            if cancel.is_cancelled() {
                finish_cancelled(tx, env, job_id, 0).await;
                return Ok(());
            }
            let key = match &chunk_info.storage_meta {
                ChunkStorageMeta::ObjectStore(s3) => ObjectKey::new(s3.key.clone()),
            };
            let exists = storage.exists(&key).await?;

            let _ = tx
                .send(RestoreResult::ChunkVerified {
                    file_path: selection.file_path.clone(),
                    chunk_index: chunk_info.chunk_index as u32,
                    available: exists,
                })
                .await;

            if exists {
                available += 1;
            } else {
                missing += 1;
            }
        }
    }

    let _ = tx
        .send(RestoreResult::IntegrityCheckComplete {
            total_chunks,
            available,
            missing,
        })
        .await;

    info!(total_chunks, available, missing, "Integrity check complete");

    // Chunks the database says exist but storage does not have: the backup is
    // damaged, and resuming would not bring them back.
    if missing > 0 {
        return Err(crate::model::app_error::AppError::Integrity {
            message: format!(
                "Pre-restore integrity check failed: {missing} of {total_chunks} chunks missing from storage"
            ),
            source: None,
        });
    }

    // ── Resolve destination writer ────────────────────────────
    let restore_target = match destination {
        RestoreDestination::RemoteStorage { storage_id } => {
            let destination_response = env
                .remote_storage_api()
                .get_by_id(GetRemoteStorageRequest { id: *storage_id })
                .await?;
            // Never write restored files to a storage this build doesn't know.
            ensure_supported_storage_type(&destination_response.storage.storage_type)?;
            let encrypted_data: EncryptedData = destination_response.storage.config.try_into()?;
            let encryptor = AesGcmEncryptor::new(dek)?;
            let decrypted_config = encryptor.decrypt(&encrypted_data)?;
            let destination_config: RemoteStorageConfig =
                serde_json::from_slice(&decrypted_config)?;
            let destination_storage = create_storage_port(
                &destination_config,
                *storage_id,
                StorageLayout::RestoredFiles,
            )
            .await?;
            RestoreTarget::ConfiguredStorage {
                storage: destination_storage,
            }
        }
        _ => RestoreTarget::Local {
            base_dest: resolve_base_destination(destination),
        },
    };

    // Original modified times, only needed when files are written to local disk
    // (objects in a configured storage get the storage's own upload time).
    let modified_times = match &restore_target {
        RestoreTarget::Local { .. } => original_modified_times(env, backup_config.id, files).await,
        RestoreTarget::ConfiguredStorage { .. } => HashMap::new(),
    };

    // ── Restore each file ──────────────────────────────────────
    info!(job_id = %job_id, "Starting file restores");
    let mut completed_files: usize = 0;
    // Skipped files (already at the destination) are reported separately and
    // never counted as restored (UX-FILES-01).
    let mut skipped_files: usize = 0;
    let mut completed_bytes: u64 = 0;

    for (selection, job_file_id, chunks) in file_chunks {
        // Between files: stop before starting the next one. This file's row (and
        // every later one) stays pending, so Resume picks up exactly here.
        if cancel.is_cancelled() {
            finish_cancelled(tx, env, job_id, completed_files).await;
            return Ok(());
        }
        let file_size = selection.size as u64;
        let num_chunks = chunks.len() as u32;

        let _ = tx
            .send(RestoreResult::FileStarted {
                file_path: selection.file_path.clone(),
                file_size,
                version: selection.version,
            })
            .await;

        // A version whose chunks do not add up to its size was never fully backed
        // up. Fail it before anything is written, so neither the destination nor a
        // `.cloudless.tmp` file is created for data that cannot be restored whole.
        if !version_chunks_cover_size(selection.size, &chunks) {
            error!(
                file_path = %selection.file_path,
                version_id = %selection.version_id,
                expected_size = selection.size,
                num_chunks,
                "Backup of this version is incomplete; not restoring it"
            );
            fail_file_and_job(
                tx,
                env,
                job_id,
                FileFailure {
                    job_file_id,
                    file_path: &selection.file_path,
                    restored_size: 0,
                    total_chunks: 0,
                    destination_path: None,
                    reason: INCOMPLETE_VERSION_MESSAGE.to_string(),
                    // Chunks that were never backed up will not appear on a retry.
                    resumable: false,
                },
            )
            .await;
            return Ok(());
        }

        if let RestoreTarget::ConfiguredStorage {
            storage: destination_storage,
        } = &restore_target
        {
            match restore_file_to_configured_storage(
                tx,
                storage.as_ref(),
                destination_storage.as_ref(),
                &chunks,
                selection,
                backup_config.user_id,
                &backup_config.source_directory,
                dek,
                overwrite_behavior,
                resuming,
                cancel,
            )
            .await
            {
                Ok(RemoteRestoreOutcome::Restored {
                    bytes_restored,
                    chunks_completed,
                    destination_key,
                }) => {
                    record_file_done(
                        env,
                        CompleteRestoreJobFileRequest {
                            id: job_file_id,
                            restored_size: bytes_restored as i64,
                            total_chunks: chunks_completed as i32,
                            status: "completed".to_string(),
                            destination_path: Some(destination_key.as_str().to_string()),
                            error_message: None,
                        },
                    )
                    .await?;

                    completed_files += 1;
                    completed_bytes += bytes_restored;
                    let _ = tx
                        .send(RestoreResult::FileCompleted {
                            file_path: selection.file_path.clone(),
                            total_chunks: num_chunks,
                            restored_bytes: bytes_restored,
                        })
                        .await;
                }
                Ok(RemoteRestoreOutcome::Cancelled) => {
                    // Nothing was written to the destination; the row stays pending.
                    finish_cancelled(tx, env, job_id, completed_files).await;
                    return Ok(());
                }
                Ok(RemoteRestoreOutcome::Skipped { destination_key }) => {
                    record_file_done(
                        env,
                        CompleteRestoreJobFileRequest {
                            id: job_file_id,
                            restored_size: 0,
                            total_chunks: 0,
                            status: "skipped".to_string(),
                            destination_path: Some(destination_key.as_str().to_string()),
                            error_message: None,
                        },
                    )
                    .await?;
                    skipped_files += 1;
                    let _ = tx
                        .send(RestoreResult::FileSkipped {
                            file_path: selection.file_path.clone(),
                        })
                        .await;
                }
                Err(e) => {
                    flag_expired_storage(env, &e).await;
                    fail_file_and_job(
                        tx,
                        env,
                        job_id,
                        FileFailure {
                            job_file_id,
                            file_path: &selection.file_path,
                            restored_size: 0,
                            total_chunks: 0,
                            destination_path: None,
                            reason: String::new(),
                            resumable: true,
                        }
                        .with_error(&e),
                    )
                    .await;
                    return Ok(());
                }
            }
            continue;
        }

        let RestoreTarget::Local { base_dest } = &restore_target else {
            unreachable!("configured storage restore handled above");
        };

        // "Keep both" resume: the drop may have landed after the interrupted run
        // wrote this file but before the server recorded it. If a copy proven to be
        // this version (size and every chunk hash) is already at the destination,
        // record it as skipped instead of writing a duplicate `name (n).ext`.
        if resuming && matches!(overwrite_behavior, OverwriteBehavior::KeepBoth) {
            let desired = resolve_file_destination(
                base_dest,
                &selection.file_path,
                &backup_config.source_directory,
                destination,
                &OverwriteBehavior::Overwrite,
            );
            let codec = ChunkCodec::new(dek)?;
            if let Some(existing) =
                find_restored_local_copy(&desired, &chunks, &codec, selection.size).await?
            {
                record_file_done(
                    env,
                    CompleteRestoreJobFileRequest {
                        id: job_file_id,
                        restored_size: 0,
                        total_chunks: 0,
                        status: "skipped".to_string(),
                        destination_path: Some(existing.to_string_lossy().to_string()),
                        error_message: None,
                    },
                )
                .await?;
                skipped_files += 1;
                info!(file_path = %selection.file_path, "Already restored before the interruption, skipped (KeepBoth resume)");
                let _ = tx
                    .send(RestoreResult::FileSkipped {
                        file_path: selection.file_path.clone(),
                    })
                    .await;
                continue;
            }
        }

        // Determine destination path for this file
        let dest_path = resolve_file_destination(
            base_dest,
            &selection.file_path,
            &backup_config.source_directory,
            destination,
            overwrite_behavior,
        );
        let dest_path_string = dest_path.to_string_lossy().to_string();

        // "Skip if exists" must leave any file already at the destination alone. Because
        // restores are written atomically (temp file + rename), a file that exists is
        // complete, so re-running an interrupted restore with SkipIfExists resumes it.
        let dest_exists = tokio::fs::try_exists(&dest_path).await?;
        if skip_existing_local_file(overwrite_behavior, dest_exists) {
            record_file_done(
                env,
                CompleteRestoreJobFileRequest {
                    id: job_file_id,
                    restored_size: 0,
                    total_chunks: 0,
                    status: "skipped".to_string(),
                    destination_path: Some(dest_path_string),
                    error_message: None,
                },
            )
            .await?;
            skipped_files += 1;
            info!(file_path = %selection.file_path, "Destination exists, skipped (SkipIfExists)");
            let _ = tx
                .send(RestoreResult::FileSkipped {
                    file_path: selection.file_path.clone(),
                })
                .await;
            continue;
        }

        // Build a new source storage client for this file so the spawned local
        // restore task can own it.
        let file_storage = create_storage_port(
            storage_config,
            backup_config.storage_id,
            StorageLayout::BackupChunks,
        )
        .await?;

        let mut chunk_rx = restore_file_with_modified_time(
            file_storage,
            env.file_writer().clone(),
            chunks,
            dest_path,
            modified_times.get(&selection.version_id).copied(),
            dek.clone(),
            cancel.clone(),
        );

        let mut bytes_restored: u64 = 0;
        let mut chunks_completed: u32 = 0;

        let mut file_failed = false;
        loop {
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                next = chunk_rx.recv() => Some(next),
            };
            let result = match next {
                Some(Some(result)) => result,
                // Stream closed: every chunk was written and the file committed.
                Some(None) => break,
                None => {
                    // restore_file sees the same token and makes the writer delete
                    // the temp file. Wait for the stream to close so that cleanup has
                    // finished before the job is reported as cancelled.
                    let committed = drain_after_cancel(&mut chunk_rx, num_chunks).await;
                    if committed {
                        // The last chunk landed just as the cancel arrived and the
                        // file was renamed into place: record it as restored.
                        record_file_done(
                            env,
                            CompleteRestoreJobFileRequest {
                                id: job_file_id,
                                restored_size: selection.size,
                                total_chunks: num_chunks as i32,
                                status: "completed".to_string(),
                                destination_path: Some(dest_path_string.clone()),
                                error_message: None,
                            },
                        )
                        .await?;
                        completed_files += 1;
                        let _ = tx
                            .send(RestoreResult::FileCompleted {
                                file_path: selection.file_path.clone(),
                                total_chunks: num_chunks,
                                restored_bytes: file_size,
                            })
                            .await;
                    }
                    finish_cancelled(tx, env, job_id, completed_files).await;
                    return Ok(());
                }
            };
            match result {
                Ok(chunk_meta) => {
                    bytes_restored += chunk_meta.size as u64;
                    chunks_completed += 1;

                    let _ = tx
                        .send(RestoreResult::ChunkDownloaded {
                            file_path: selection.file_path.clone(),
                            chunk_index: chunk_meta.index as u32,
                            chunk_size: chunk_meta.size,
                            bytes_restored,
                            file_size,
                        })
                        .await;
                }
                Err(e) => {
                    flag_expired_storage(env, &e).await;
                    fail_file_and_job(
                        tx,
                        env,
                        job_id,
                        FileFailure {
                            job_file_id,
                            file_path: &selection.file_path,
                            restored_size: bytes_restored as i64,
                            total_chunks: chunks_completed as i32,
                            destination_path: Some(dest_path_string.clone()),
                            reason: String::new(),
                            resumable: true,
                        }
                        .with_error(&e),
                    )
                    .await;
                    file_failed = true;
                    break;
                }
            }
        }

        if file_failed {
            return Ok(());
        }

        // Complete the job file as succeeded
        record_file_done(
            env,
            CompleteRestoreJobFileRequest {
                id: job_file_id,
                restored_size: bytes_restored as i64,
                total_chunks: num_chunks as i32,
                status: "completed".to_string(),
                destination_path: Some(dest_path_string),
                error_message: None,
            },
        )
        .await?;

        completed_files += 1;
        completed_bytes += bytes_restored;
        info!(file_path = %selection.file_path, bytes_restored, "File restore completed");

        let _ = tx
            .send(RestoreResult::FileCompleted {
                file_path: selection.file_path.clone(),
                total_chunks: num_chunks,
                restored_bytes: bytes_restored,
            })
            .await;
    }

    // ── 6. Complete restore job ───────────────────────────────────
    info!(job_id = %job_id, completed_files, skipped_files, completed_bytes, "Restore job completed");
    if let Err(api_err) = env
        .restore_job_api()
        .complete_job(CompleteRestoreJobRequest {
            id: job_id,
            status: "completed".to_string(),
            error_message: None,
        })
        .await
    {
        error!(job_id = %job_id, error = %api_err, "Failed to mark restore job as completed");
    }

    let _ = tx
        .send(RestoreResult::Completed {
            total_files: completed_files,
            total_bytes: completed_bytes,
            skipped_files,
        })
        .await;

    Ok(())
}

/// Reads `chunk_rx` to the end after a cancel and reports whether the file was
/// nevertheless committed (every chunk arrived and no error followed).
///
/// The stream closes only once restore_file's task, including the writer, has
/// finished, so on return the temp file has been either renamed or deleted.
async fn drain_after_cancel(
    chunk_rx: &mut mpsc::Receiver<
        AppResult<crate::applications::restore::restore_file::RestoreChunkMeta>,
    >,
    num_chunks: u32,
) -> bool {
    let mut chunks_seen: u32 = 0;
    let mut saw_error = false;
    while let Some(result) = chunk_rx.recv().await {
        match result {
            Ok(_) => chunks_seen += 1,
            Err(e) => {
                debug!(error = %e, "Partial file discarded after cancel");
                saw_error = true;
            }
        }
    }
    !saw_error && chunks_seen == num_chunks
}

/// Converts a restore destination into metadata persisted with the restore job.
fn restore_destination_metadata(
    destination: &RestoreDestination,
    user_id: Uuid,
) -> (String, Option<Uuid>, Option<String>) {
    match destination {
        RestoreDestination::OriginalPath => ("original_path".to_string(), None, None),
        RestoreDestination::DownloadFolder => ("download_folder".to_string(), None, None),
        RestoreDestination::CustomPath(path) => {
            ("custom_path".to_string(), None, Some(path.clone()))
        }
        RestoreDestination::RemoteStorage { storage_id } => (
            "configured_storage".to_string(),
            Some(*storage_id),
            Some(format!("cloudless-restored/{user_id}")),
        ),
    }
}

/// Restores one file directly into configured storage after resolving remote
/// conflict behavior against the destination key.
#[allow(
    clippy::too_many_arguments,
    reason = "existing signature; changing it is out of scope for a lint-only fix"
)]
async fn restore_file_to_configured_storage(
    tx: &mpsc::Sender<RestoreResult>,
    source_storage: &dyn StoragePort,
    destination_storage: &dyn StoragePort,
    chunks: &[RestoreChunkInfo],
    selection: &RestoreFileSelection,
    user_id: Uuid,
    source_directory: &str,
    dek: &Dek,
    overwrite_behavior: &OverwriteBehavior,
    resuming: bool,
    cancel: &CancellationToken,
) -> AppResult<RemoteRestoreOutcome> {
    let desired_key = remote_restore_key(user_id, &selection.file_path, source_directory)?;
    let codec = ChunkCodec::new(dek)?;

    // "Keep both" resume: a copy the interrupted run already wrote (proven by size
    // and chunk hashes) is reported as skipped rather than written again under a
    // new `name (n).ext` key. See `already_restored`.
    if resuming
        && matches!(overwrite_behavior, OverwriteBehavior::KeepBoth)
        && let Some(existing) = find_restored_remote_copy(
            destination_storage,
            &desired_key,
            chunks,
            &codec,
            selection.size,
        )
        .await?
    {
        return Ok(RemoteRestoreOutcome::Skipped {
            destination_key: existing,
        });
    }

    let decision =
        resolve_remote_conflict_key(destination_storage, &desired_key, overwrite_behavior).await?;

    let RemoteConflictDecision::Write(destination_key) = decision else {
        return Ok(RemoteRestoreOutcome::Skipped {
            destination_key: desired_key,
        });
    };

    let compressor = ZstdCompressor::new(4);
    let file_size = selection.size as u64;
    let mut file_data = Vec::new();
    let mut bytes_restored = 0_u64;
    let mut chunks_completed = 0_u32;

    for chunk_info in chunks {
        // The file is assembled in memory and written in one put at the end, so
        // stopping here leaves nothing behind at the destination.
        let restored = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(RemoteRestoreOutcome::Cancelled),
            restored = restore_single_chunk(source_storage, &codec, &compressor, chunk_info) => restored,
        };
        let (decompressed_data, chunk_meta) = restored?;
        bytes_restored += chunk_meta.size as u64;
        chunks_completed += 1;
        file_data.extend_from_slice(&decompressed_data);

        let _ = tx
            .send(RestoreResult::ChunkDownloaded {
                file_path: selection.file_path.clone(),
                chunk_index: chunk_meta.index as u32,
                chunk_size: chunk_meta.size,
                bytes_restored,
                file_size,
            })
            .await;
    }

    destination_storage.put(&destination_key, file_data).await?;

    Ok(RemoteRestoreOutcome::Restored {
        bytes_restored,
        chunks_completed,
        destination_key,
    })
}

/// Builds the configured-storage restore key under
/// `cloudless-restored/{user_id}/` while preserving the source-relative path.
fn remote_restore_key(
    user_id: Uuid,
    original_file_path: &str,
    source_directory: &str,
) -> AppResult<ObjectKey> {
    let relative = original_file_path
        .strip_prefix(source_directory)
        .unwrap_or(original_file_path)
        .trim_start_matches(['/', '\\']);
    let normalized = relative.replace('\\', "/");
    validate_relative_restore_path(&normalized)?;
    Ok(ObjectKey::new(format!(
        "cloudless-restored/{user_id}/{normalized}"
    )))
}

/// Applies remote overwrite behavior using the destination storage `exists`
/// operation as the only conflict check.
async fn resolve_remote_conflict_key(
    destination_storage: &dyn StoragePort,
    desired_key: &ObjectKey,
    overwrite_behavior: &OverwriteBehavior,
) -> AppResult<RemoteConflictDecision> {
    match overwrite_behavior {
        OverwriteBehavior::Overwrite => Ok(RemoteConflictDecision::Write(desired_key.clone())),
        OverwriteBehavior::SkipIfExists => {
            if destination_storage.exists(desired_key).await? {
                Ok(RemoteConflictDecision::Skip)
            } else {
                Ok(RemoteConflictDecision::Write(desired_key.clone()))
            }
        }
        OverwriteBehavior::KeepBoth => {
            if !destination_storage.exists(desired_key).await? {
                return Ok(RemoteConflictDecision::Write(desired_key.clone()));
            }

            const MAX_KEEP_BOTH_ATTEMPTS: u32 = 10_000;
            for counter in 1..=MAX_KEEP_BOTH_ATTEMPTS {
                let candidate = with_keep_both_suffix(desired_key, counter);
                if !destination_storage.exists(&candidate).await? {
                    return Ok(RemoteConflictDecision::Write(candidate));
                }
            }

            Ok(RemoteConflictDecision::Write(ObjectKey::new(format!(
                "{} ({})",
                desired_key.as_str(),
                Uuid::now_v7()
            ))))
        }
    }
}

/// Adds a ` (counter)` suffix before the file extension for keep-both restore.
pub(crate) fn with_keep_both_suffix(key: &ObjectKey, counter: u32) -> ObjectKey {
    let raw = key.as_str();
    let (parent, name) = raw.rsplit_once('/').unwrap_or(("", raw));
    let (stem, ext) = name
        .rsplit_once('.')
        .map(|(s, e)| (s.to_string(), format!(".{e}")))
        .unwrap_or_else(|| (name.to_string(), String::new()));
    let renamed = format!("{stem} ({counter}){ext}");
    if parent.is_empty() {
        ObjectKey::new(renamed)
    } else {
        ObjectKey::new(format!("{parent}/{renamed}"))
    }
}

/// Resolves the base destination directory from the user's chosen `RestoreDestination`.
fn resolve_base_destination(destination: &RestoreDestination) -> PathBuf {
    match destination {
        RestoreDestination::OriginalPath => PathBuf::from("/"),
        RestoreDestination::DownloadFolder => dirs::download_dir().unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("/tmp"))
                .join("Downloads")
        }),
        RestoreDestination::CustomPath(path) => PathBuf::from(path),
        RestoreDestination::RemoteStorage { .. } => PathBuf::from("/"),
    }
}

/// Decides whether a local restore should skip a file because it already exists.
///
/// Only `SkipIfExists` skips; `Overwrite` replaces the file and `KeepBoth` has already
/// picked a free name in `resolve_file_destination`. Kept pure (existence is passed in)
/// so the rule is unit-testable without a filesystem.
fn skip_existing_local_file(overwrite_behavior: &OverwriteBehavior, dest_exists: bool) -> bool {
    matches!(overwrite_behavior, OverwriteBehavior::SkipIfExists) && dest_exists
}

/// Determines the final file path, preserving folder structure relative to
/// the backup source directory, and applying overwrite behavior.
fn resolve_file_destination(
    base_dest: &Path,
    original_file_path: &str,
    source_directory: &str,
    destination: &RestoreDestination,
    overwrite_behavior: &OverwriteBehavior,
) -> PathBuf {
    let dest_path = match destination {
        // For OriginalPath, write back to the exact original location.
        RestoreDestination::OriginalPath => PathBuf::from(original_file_path),
        // For DownloadFolder or CustomPath, preserve the relative path from the source directory.
        _ => {
            let relative = original_file_path
                .strip_prefix(source_directory)
                .unwrap_or(original_file_path)
                .trim_start_matches('/');
            base_dest.join(relative)
        }
    };

    match overwrite_behavior {
        OverwriteBehavior::Overwrite | OverwriteBehavior::SkipIfExists => dest_path,
        OverwriteBehavior::KeepBoth => {
            if dest_path.exists() {
                // Generate a unique name by appending a counter: file (1).ext, file (2).ext, ...
                // (same names `already_restored` checks on a "Keep both" resume).
                let stem = dest_path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string();
                let ext = dest_path
                    .extension()
                    .map(|e| format!(".{}", e.to_string_lossy()))
                    .unwrap_or_default();
                let parent = dest_path.parent().unwrap_or(base_dest);

                const MAX_KEEP_BOTH_ATTEMPTS: u32 = 10_000;
                for counter in 1..=MAX_KEEP_BOTH_ATTEMPTS {
                    let candidate = local_keep_both_candidate(&dest_path, counter);
                    if !candidate.exists() {
                        return candidate;
                    }
                }
                // Exhausted all attempts — fall back to a UUID-suffixed name

                parent.join(format!("{stem} ({}){ext}", Uuid::now_v7()))
            } else {
                dest_path
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::storage::StoragePort;
    use async_trait::async_trait;
    use std::collections::HashSet;
    use std::sync::Mutex;

    /// Minimal destination storage mock for testing remote restore conflict
    /// behavior without touching a real provider.
    struct MockDestinationStorage {
        existing: Mutex<HashSet<String>>,
    }

    impl MockDestinationStorage {
        /// Creates a mock storage with the provided keys marked as existing.
        fn with_existing(keys: &[&str]) -> Self {
            Self {
                existing: Mutex::new(keys.iter().map(|k| k.to_string()).collect()),
            }
        }
    }

    #[async_trait]
    impl StoragePort for MockDestinationStorage {
        async fn put(&self, key: &ObjectKey, _data: Vec<u8>) -> AppResult<()> {
            self.existing
                .lock()
                .unwrap()
                .insert(key.as_str().to_string());
            Ok(())
        }

        async fn get(&self, _key: &ObjectKey) -> AppResult<Vec<u8>> {
            unimplemented!()
        }

        async fn delete(&self, _key: &ObjectKey) -> AppResult<()> {
            unimplemented!()
        }

        async fn list(&self, _prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
            unimplemented!()
        }

        async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
            Ok(self.existing.lock().unwrap().contains(key.as_str()))
        }
    }

    // --- Tests: resolve_base_destination ---

    /// Tests that OriginalPath resolves to root ("/").
    #[test]
    fn test_resolve_base_destination_original_path() {
        let dest = resolve_base_destination(&RestoreDestination::OriginalPath);
        assert_eq!(dest, PathBuf::from("/"));
    }

    /// Tests that DownloadFolder resolves to a Downloads directory.
    #[test]
    fn test_resolve_base_destination_download_folder() {
        let dest = resolve_base_destination(&RestoreDestination::DownloadFolder);
        // Should end with "Downloads" regardless of platform home dir
        let path_str = dest.to_string_lossy();
        assert!(
            path_str.ends_with("Downloads"),
            "Expected path ending with 'Downloads', got: {path_str}"
        );
    }

    /// Tests that CustomPath resolves to the exact path provided.
    #[test]
    fn test_resolve_base_destination_custom_path() {
        let dest = resolve_base_destination(&RestoreDestination::CustomPath("/tmp/restore".into()));
        assert_eq!(dest, PathBuf::from("/tmp/restore"));
    }

    // --- Tests: resolve_file_destination ---

    /// Tests that OriginalPath restores to the exact original file path.
    #[test]
    fn test_resolve_file_destination_original_path() {
        let base = PathBuf::from("/");
        let dest = resolve_file_destination(
            &base,
            "/home/user/docs/file.txt",
            "/home/user/docs",
            &RestoreDestination::OriginalPath,
            &OverwriteBehavior::Overwrite,
        );
        assert_eq!(dest, PathBuf::from("/home/user/docs/file.txt"));
    }

    /// Tests that CustomPath preserves relative structure from source directory.
    #[test]
    fn test_resolve_file_destination_custom_path_preserves_relative() {
        let base = PathBuf::from("/tmp/restore");
        let dest = resolve_file_destination(
            &base,
            "/home/user/docs/subdir/file.txt",
            "/home/user/docs",
            &RestoreDestination::CustomPath("/tmp/restore".into()),
            &OverwriteBehavior::Overwrite,
        );
        assert_eq!(dest, PathBuf::from("/tmp/restore/subdir/file.txt"));
    }

    /// Tests that DownloadFolder preserves relative structure from source directory.
    #[test]
    fn test_resolve_file_destination_download_folder_relative() {
        let base = PathBuf::from("/Users/test/Downloads");
        let dest = resolve_file_destination(
            &base,
            "/backup/source/deep/nested/file.rs",
            "/backup/source",
            &RestoreDestination::DownloadFolder,
            &OverwriteBehavior::SkipIfExists,
        );
        assert_eq!(
            dest,
            PathBuf::from("/Users/test/Downloads/deep/nested/file.rs")
        );
    }

    /// Tests that OverwriteBehavior::Overwrite returns the path as-is (no renaming).
    #[test]
    fn test_resolve_file_destination_overwrite_returns_same_path() {
        let base = PathBuf::from("/tmp/restore");
        let dest = resolve_file_destination(
            &base,
            "/src/main.rs",
            "/src",
            &RestoreDestination::CustomPath("/tmp/restore".into()),
            &OverwriteBehavior::Overwrite,
        );
        assert_eq!(dest, PathBuf::from("/tmp/restore/main.rs"));
    }

    /// SkipIfExists skips only when the destination already exists. Before this rule
    /// existed, local restores ignored SkipIfExists and overwrote the user's file.
    #[test]
    fn test_skip_existing_local_file_only_for_skip_if_exists_and_existing() {
        assert!(skip_existing_local_file(
            &OverwriteBehavior::SkipIfExists,
            true
        ));
        assert!(!skip_existing_local_file(
            &OverwriteBehavior::SkipIfExists,
            false
        ));
    }

    /// Overwrite and KeepBoth never skip: Overwrite replaces the file and KeepBoth has
    /// already chosen a non-conflicting name.
    #[test]
    fn test_skip_existing_local_file_never_for_overwrite_or_keep_both() {
        for exists in [true, false] {
            assert!(!skip_existing_local_file(
                &OverwriteBehavior::Overwrite,
                exists
            ));
            assert!(!skip_existing_local_file(
                &OverwriteBehavior::KeepBoth,
                exists
            ));
        }
    }

    /// Tests that SkipIfExists returns the path as-is (caller decides whether to skip).
    #[test]
    fn test_resolve_file_destination_skip_if_exists_returns_same_path() {
        let base = PathBuf::from("/tmp/restore");
        let dest = resolve_file_destination(
            &base,
            "/src/lib.rs",
            "/src",
            &RestoreDestination::CustomPath("/tmp/restore".into()),
            &OverwriteBehavior::SkipIfExists,
        );
        assert_eq!(dest, PathBuf::from("/tmp/restore/lib.rs"));
    }

    /// Tests that KeepBoth returns the original path when the file does not exist.
    #[test]
    fn test_resolve_file_destination_keep_both_no_conflict() {
        let base = PathBuf::from("/tmp/restore-nonexistent-dir-xyz");
        let dest = resolve_file_destination(
            &base,
            "/src/file.txt",
            "/src",
            &RestoreDestination::CustomPath("/tmp/restore-nonexistent-dir-xyz".into()),
            &OverwriteBehavior::KeepBoth,
        );
        // File doesn't exist, so path is returned as-is
        assert_eq!(
            dest,
            PathBuf::from("/tmp/restore-nonexistent-dir-xyz/file.txt")
        );
    }

    /// Tests that files outside the source directory still get a reasonable path.
    #[test]
    fn test_resolve_file_destination_file_outside_source() {
        let base = PathBuf::from("/tmp/restore");
        let dest = resolve_file_destination(
            &base,
            "/other/path/file.txt",
            "/home/user/docs",
            &RestoreDestination::CustomPath("/tmp/restore".into()),
            &OverwriteBehavior::Overwrite,
        );
        // File path doesn't start with source_directory, so full path is used as relative
        assert_eq!(dest, PathBuf::from("/tmp/restore/other/path/file.txt"));
    }

    /// Tests RestoreFileSelection struct construction and field access.
    #[test]
    fn test_restore_file_selection_construction() {
        let selection = RestoreFileSelection {
            version_id: Uuid::now_v7(),
            file_path: "/home/user/photo.jpg".into(),
            size: 5_000_000,
            version: 3,
        };
        assert_eq!(selection.file_path, "/home/user/photo.jpg");
        assert_eq!(selection.size, 5_000_000);
        assert_eq!(selection.version, 3);
    }

    /// Tests that configured-storage restore keys are user-scoped and preserve
    /// the source-relative path under `cloudless-restored`.
    #[test]
    fn remote_restore_key_uses_cloudless_restored_user_prefix() {
        let user_id = Uuid::now_v7();

        let key = remote_restore_key(
            user_id,
            "/Users/test/Documents/tax/2025.pdf",
            "/Users/test/Documents",
        )
        .unwrap();

        assert_eq!(
            key.as_str(),
            format!("cloudless-restored/{user_id}/tax/2025.pdf")
        );
    }

    /// Tests that paths outside the configured source directory still become a
    /// safe relative key under the user-scoped restore prefix.
    #[test]
    fn remote_restore_key_handles_paths_outside_source_directory() {
        let user_id = Uuid::now_v7();

        let key =
            remote_restore_key(user_id, "/other/path/file.txt", "/Users/test/Documents").unwrap();

        assert_eq!(
            key.as_str(),
            format!("cloudless-restored/{user_id}/other/path/file.txt")
        );
    }

    /// Tests that traversal-like relative paths are rejected before storage
    /// adapters see them.
    #[test]
    fn remote_restore_key_rejects_parent_segments() {
        let user_id = Uuid::now_v7();

        let result = remote_restore_key(
            user_id,
            "/Users/test/Documents/../secret.txt",
            "/Users/test/Documents",
        );

        assert!(result.is_err());
    }

    /// Tests that keep-both conflict handling appends the counter before the
    /// extension using destination `exists` checks.
    #[tokio::test]
    async fn resolve_remote_conflict_key_keep_both_renames_before_extension() {
        let storage = MockDestinationStorage::with_existing(&[
            "cloudless-restored/user/report.pdf",
            "cloudless-restored/user/report (1).pdf",
        ]);
        let desired = ObjectKey::new("cloudless-restored/user/report.pdf".to_string());

        let decision =
            resolve_remote_conflict_key(&storage, &desired, &OverwriteBehavior::KeepBoth)
                .await
                .unwrap();

        match decision {
            RemoteConflictDecision::Write(key) => {
                assert_eq!(key.as_str(), "cloudless-restored/user/report (2).pdf");
            }
            RemoteConflictDecision::Skip => panic!("keep-both should not skip"),
        }
    }

    /// Tests that skip-if-exists returns a skip decision without choosing a new
    /// key when the destination object already exists.
    #[tokio::test]
    async fn resolve_remote_conflict_key_skip_existing_returns_skip() {
        let storage = MockDestinationStorage::with_existing(&["cloudless-restored/user/file.txt"]);
        let desired = ObjectKey::new("cloudless-restored/user/file.txt".to_string());

        let decision =
            resolve_remote_conflict_key(&storage, &desired, &OverwriteBehavior::SkipIfExists)
                .await
                .unwrap();

        assert!(matches!(decision, RemoteConflictDecision::Skip));
    }

    // ── Incomplete versions (chunk sizes do not add up to the file size) ─────

    /// Pure check: the chunks must add up exactly to the version size; short, long,
    /// or negative-size chunk lists are all incomplete. An empty file with no
    /// chunks is complete.
    #[test]
    fn version_chunks_cover_size_requires_exact_sum() {
        fn chunk(size: i64) -> RestoreChunkInfo {
            RestoreChunkInfo {
                chunk_id: Uuid::now_v7(),
                chunk_index: 0,
                hash: vec![],
                size,
                storage_meta: ChunkStorageMeta::ObjectStore(
                    api_types::chunk::ChunkObjectStoreMeta {
                        key: "k".into(),
                        hash: "h".into(),
                        encryption: None,
                    },
                ),
            }
        }
        assert!(version_chunks_cover_size(30, &[chunk(10), chunk(20)]));
        assert!(version_chunks_cover_size(0, &[]));
        assert!(
            !version_chunks_cover_size(31, &[chunk(10), chunk(20)]),
            "short"
        );
        assert!(
            !version_chunks_cover_size(29, &[chunk(10), chunk(20)]),
            "long"
        );
        assert!(!version_chunks_cover_size(10, &[]), "no chunks recorded");
        assert!(
            !version_chunks_cover_size(10, &[chunk(15), chunk(-5)]),
            "negative size is corrupt even if the sum matches"
        );
    }

    /// Only the selected versions are kept, each with the time recorded at backup;
    /// versions that were not selected are dropped, and a selected version missing
    /// from the listing simply has no entry (it is restored with the restore time).
    #[test]
    fn modified_times_for_keeps_only_selected_versions() {
        use api_types::remote_file_version::{FileVersionStatus, RemoteFileVersion};
        use chrono::TimeZone;
        let version = |id: Uuid, secs: i64| RemoteFileVersion {
            id,
            device_id: Uuid::now_v7(),
            encrypted_name: vec![],
            name_nonce: vec![],
            name_blind_index: vec![],
            version: 1,
            size: 1,
            status: FileVersionStatus::UploadCompleted,
            local_file_updated_at: Utc.timestamp_opt(secs, 0).single().expect("time"),
            created_at: Utc::now(),
        };
        let selected = Uuid::now_v7();
        let not_listed = Uuid::now_v7();
        let other = Uuid::now_v7();
        let wanted: HashSet<Uuid> = [selected, not_listed].into_iter().collect();

        let times = modified_times_for(&wanted, vec![version(other, 1), version(selected, 1_000)]);

        assert_eq!(times.len(), 1);
        assert_eq!(
            times.get(&selected),
            Some(&(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000)))
        );
        assert!(!times.contains_key(&not_listed));
    }

    mod incomplete_version {
        use super::super::*;
        use crate::adapters::local_fs_restore_file_writer::{
            LocalFsRestoreFileWriter, temp_path_for,
        };
        use crate::ports::api::{
            ApiClientError, ApiResult, remote_file_version_api_port::RemoteFileVersionApiPort,
        };
        use crate::ports::{Compressor, Encryptor};
        use api_types::{
            backup_config::*,
            chunk::{
                ChunkEncryptionMeta, ChunkObjectStoreMeta, CreateChunkRequest, CreateChunkResponse,
                UpdateChunkStorageMetaRequest,
            },
            common::EncryptionAlgorithm,
            remote_file_version::*,
            remote_storage::{
                CreateRemoteStorageRequest, CreateRemoteStorageResponse, GetRemoteStorageResponse,
                ListRemoteStoragesResponse, LocalFilesystemConfig, ReauthRemoteStorageRequest,
                ReauthRemoteStorageResponse, UpdateRemoteStorageStatusResponse,
            },
            restore_file_info::GetFileVersionChunksResponse,
            restore_job::*,
        };
        use async_trait::async_trait;
        use sha2::{Digest, Sha256};
        use std::sync::{Arc, Mutex};

        /// Error for port methods the restore loop never calls in these tests.
        fn unused<T>() -> ApiResult<T> {
            Err(ApiClientError::InvalidUrl("not used in this test".into()))
        }

        /// One mock implementing every API port the restore env needs. Only the
        /// chunk listing and the restore-job completion calls are real: the chunk
        /// listing returns `chunks`, and completion calls are recorded so tests can
        /// check what was reported to the server.
        #[derive(Clone, Default)]
        struct MockApis {
            chunks: Vec<RestoreChunkInfo>,
            /// Chunks per version id; used instead of `chunks` when the version is listed.
            version_chunks: std::collections::HashMap<Uuid, Vec<RestoreChunkInfo>>,
            files_done: Arc<Mutex<Vec<CompleteRestoreJobFileRequest>>>,
            jobs_done: Arc<Mutex<Vec<CompleteRestoreJobRequest>>>,
            /// What `list_all_versions` returns. Empty means the call fails, as in
            /// the tests written before restore looked up original modified times.
            versions: Vec<RemoteFileVersion>,
        }

        #[async_trait]
        impl ChunkApiPort for MockApis {
            async fn create(&self, _: CreateChunkRequest) -> ApiResult<CreateChunkResponse> {
                unused()
            }
            async fn get_chunks_for_version(
                &self,
                req: GetFileVersionChunksRequest,
            ) -> ApiResult<GetFileVersionChunksResponse> {
                let chunks = self
                    .version_chunks
                    .get(&req.version_id)
                    .cloned()
                    .unwrap_or_else(|| self.chunks.clone());
                Ok(GetFileVersionChunksResponse { chunks })
            }
            async fn update_storage_meta(&self, _: UpdateChunkStorageMetaRequest) -> ApiResult<()> {
                unused()
            }
        }

        #[async_trait]
        impl RestoreJobApiPort for MockApis {
            async fn create_job(
                &self,
                _: CreateRestoreJobRequest,
            ) -> ApiResult<CreateRestoreJobResponse> {
                unused()
            }
            async fn create_job_file(
                &self,
                _: CreateRestoreJobFileRequest,
            ) -> ApiResult<CreateRestoreJobFileResponse> {
                unused()
            }
            async fn complete_job_file(&self, req: CompleteRestoreJobFileRequest) -> ApiResult<()> {
                self.files_done.lock().expect("lock").push(req);
                Ok(())
            }
            async fn complete_job(&self, req: CompleteRestoreJobRequest) -> ApiResult<()> {
                self.jobs_done.lock().expect("lock").push(req);
                Ok(())
            }
            async fn list_jobs(
                &self,
                _: ListRestoreJobsRequest,
            ) -> ApiResult<ListRestoreJobsResponse> {
                unused()
            }
            async fn get_job_detail(
                &self,
                _: GetRestoreJobDetailRequest,
            ) -> ApiResult<GetRestoreJobDetailResponse> {
                unused()
            }
            async fn get_latest_job(&self) -> ApiResult<GetLatestRestoreJobResponse> {
                unused()
            }
            async fn get_resumable_job(
                &self,
                _: GetResumableRestoreJobRequest,
            ) -> ApiResult<GetResumableRestoreJobResponse> {
                unused()
            }
            async fn abandon_stale_jobs(
                &self,
                _: AbandonStaleRestoreJobsRequest,
            ) -> ApiResult<AbandonStaleRestoreJobsResponse> {
                unused()
            }
            async fn resume_job(
                &self,
                _: ResumeRestoreJobRequest,
            ) -> ApiResult<ResumeRestoreJobResponse> {
                unused()
            }
        }

        #[async_trait]
        impl BackupConfigApiPort for MockApis {
            async fn create(
                &self,
                _: CreateBackupConfigRequest,
            ) -> ApiResult<CreateBackupConfigResponse> {
                unused()
            }
            async fn list_with_remote_storage(
                &self,
                _: ListBackupConfigWithRemoteStorageRequest,
            ) -> ApiResult<ListBackupConfigWithRemoteStorageResponse> {
                unused()
            }
            async fn get_by_id(
                &self,
                _: GetBackupConfigRequest,
            ) -> ApiResult<GetBackupConfigResponse> {
                unused()
            }
            async fn list_all(&self) -> ApiResult<ListAllBackupConfigsResponse> {
                unused()
            }
            async fn toggle_active(
                &self,
                _: ToggleBackupConfigRequest,
            ) -> ApiResult<ToggleBackupConfigResponse> {
                unused()
            }
            async fn rename(
                &self,
                _: RenameBackupConfigRequest,
            ) -> ApiResult<RenameBackupConfigResponse> {
                unused()
            }
            async fn update_cleanup_type(
                &self,
                _: UpdateCleanupTypeRequest,
            ) -> ApiResult<UpdateCleanupTypeResponse> {
                unused()
            }
            async fn update_exclusion_config(
                &self,
                _: UpdateExclusionConfigRequest,
            ) -> ApiResult<UpdateExclusionConfigResponse> {
                unused()
            }
        }

        #[async_trait]
        impl RemoteStorageApiPort for MockApis {
            async fn create(
                &self,
                _: CreateRemoteStorageRequest,
            ) -> ApiResult<CreateRemoteStorageResponse> {
                unused()
            }
            async fn get_by_id(
                &self,
                _: GetRemoteStorageRequest,
            ) -> ApiResult<GetRemoteStorageResponse> {
                unused()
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

        #[async_trait]
        impl RemoteFileVersionApiPort for MockApis {
            async fn create(
                &self,
                _: CreateFileVersionRequest,
            ) -> ApiResult<CreateFileVersionResponse> {
                unused()
            }
            async fn update_status(&self, _: UpdateFileVersionStatusRequest) -> ApiResult<()> {
                unused()
            }
            async fn list_backed_up_files(
                &self,
                _: ListBackedUpFilesRequest,
            ) -> ApiResult<ListBackedUpFilesResponse> {
                unused()
            }
            async fn list_all_versions(
                &self,
                _: ListAllVersionsRequest,
            ) -> ApiResult<ListAllVersionsResponse> {
                if self.versions.is_empty() {
                    return unused();
                }
                Ok(ListAllVersionsResponse {
                    versions: self.versions.clone(),
                })
            }
            async fn move_to_bin(&self, _: MoveVersionToBinRequest) -> ApiResult<()> {
                unused()
            }
            async fn move_all_to_bin(&self, _: MoveAllVersionsToBinRequest) -> ApiResult<()> {
                unused()
            }
            async fn restore_from_bin(&self, _: RestoreVersionFromBinRequest) -> ApiResult<()> {
                unused()
            }
            async fn list_bin_versions(
                &self,
                _: ListBinVersionsRequest,
            ) -> ApiResult<ListBinVersionsResponse> {
                unused()
            }
        }

        /// Restore env backed by `MockApis` and the real local-disk writer, so the
        /// test sees exactly what a real restore would leave on disk.
        #[derive(Clone)]
        struct MockEnv {
            apis: MockApis,
            writer: LocalFsRestoreFileWriter,
        }

        impl RestoreEnv for MockEnv {
            type BackupConfigApi = MockApis;
            type RemoteStorageApi = MockApis;
            type RemoteFileVersionApi = MockApis;
            type ChunkApi = MockApis;
            type RestoreJobApi = MockApis;
            type FileWriter = LocalFsRestoreFileWriter;

            fn clone_env(&self) -> Self {
                self.clone()
            }
            fn backup_config_api(&self) -> &MockApis {
                &self.apis
            }
            fn remote_storage_api(&self) -> &MockApis {
                &self.apis
            }
            fn remote_file_version_api(&self) -> &MockApis {
                &self.apis
            }
            fn chunk_api(&self) -> &MockApis {
                &self.apis
            }
            fn restore_job_api(&self) -> &MockApis {
                &self.apis
            }
            fn file_writer(&self) -> &LocalFsRestoreFileWriter {
                &self.writer
            }
        }

        /// What a restore of one file left behind.
        struct Outcome {
            dest: PathBuf,
            apis: MockApis,
            events: Vec<RestoreResult>,
            // Kept alive so the temp dirs exist until the test's assertions run.
            _dirs: (tempfile::TempDir, tempfile::TempDir),
        }

        /// Back up `content` as one real (compressed + encrypted) chunk in a local
        /// filesystem "remote", then restore it with the version size claimed to be
        /// `claimed_size` into a custom destination folder.
        async fn restore_one_file(content: &[u8], claimed_size: i64) -> Outcome {
            restore_one_file_with(
                content,
                claimed_size,
                &OverwriteBehavior::Overwrite,
                false,
                &[],
            )
            .await
        }

        /// Like [`restore_one_file`], with the overwrite behaviour, whether this run
        /// is a resume, and files already in the destination folder (name, bytes)
        /// before the restore starts.
        async fn restore_one_file_with(
            content: &[u8],
            claimed_size: i64,
            overwrite_behavior: &OverwriteBehavior,
            resuming: bool,
            preexisting: &[(&str, &[u8])],
        ) -> Outcome {
            restore_one_file_full(
                content,
                claimed_size,
                overwrite_behavior,
                resuming,
                preexisting,
                None,
            )
            .await
        }

        /// Like [`restore_one_file_with`]; when `original_mtime` is `Some`, the
        /// server's version listing reports it as the time the file had at backup
        /// (next to an unrelated version with another time, which must be ignored).
        /// When `None`, the listing fails, as in the older tests.
        async fn restore_one_file_full(
            content: &[u8],
            claimed_size: i64,
            overwrite_behavior: &OverwriteBehavior,
            resuming: bool,
            preexisting: &[(&str, &[u8])],
            original_mtime: Option<chrono::DateTime<Utc>>,
        ) -> Outcome {
            let dek = Dek::generate().expect("dek");
            let storage_dir = tempfile::tempdir().expect("storage dir");
            let dest_dir = tempfile::tempdir().expect("dest dir");
            for (name, bytes) in preexisting {
                std::fs::write(dest_dir.path().join(name), bytes).expect("preexisting file");
            }
            let storage_id = Uuid::now_v7();
            let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_string_lossy().to_string(),
            });

            // Store the chunk exactly as backup would: hash plaintext, compress, encrypt.
            let compressed = ZstdCompressor::new(4).compress(content).expect("compress");
            let encrypted = AesGcmEncryptor::new(&dek)
                .expect("encryptor")
                .encrypt(&compressed)
                .expect("encrypt");
            let key = "chunks/only-chunk".to_string();
            create_storage_port(&storage_config, storage_id, StorageLayout::BackupChunks)
                .await
                .expect("storage")
                .put(&ObjectKey::new(key.clone()), encrypted.ciphertext)
                .await
                .expect("put chunk");

            let chunk = RestoreChunkInfo {
                chunk_id: Uuid::now_v7(),
                chunk_index: 0,
                hash: Sha256::digest(content).to_vec(),
                size: content.len() as i64,
                storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                    key,
                    hash: "unused".into(),
                    encryption: Some(ChunkEncryptionMeta {
                        nonce: encrypted.nonce,
                        algorithm: EncryptionAlgorithm::Aes256Gcm,
                    }),
                }),
            };

            let version_id = Uuid::now_v7();
            let versions = match original_mtime {
                Some(mtime) => vec![
                    listed_version(Uuid::now_v7(), Utc::now()),
                    listed_version(version_id, mtime),
                ],
                None => vec![],
            };
            let apis = MockApis {
                chunks: vec![chunk],
                versions,
                ..Default::default()
            };
            let env = MockEnv {
                apis: apis.clone(),
                writer: LocalFsRestoreFileWriter,
            };
            let source = RestoreSource {
                backup_config: DecryptedBackupConfig {
                    id: Uuid::now_v7(),
                    user_id: Uuid::now_v7(),
                    storage_id,
                    local_device_id: Uuid::now_v7(),
                    source_directory: "/src".into(),
                    created_at: None,
                    cleanup_type: CleanupType::NoCleanup,
                    exclusion_config: BackupExclusionConfig::default(),
                },
                storage_config,
                derived_keys: DerivedKeys::derive(&dek).expect("keys"),
            };
            let files = vec![RegisteredFile {
                selection: RestoreFileSelection {
                    version_id,
                    file_path: "/src/photo.txt".into(),
                    size: claimed_size,
                    version: 1,
                },
                job_file_id: Uuid::now_v7(),
            }];
            let destination =
                RestoreDestination::CustomPath(dest_dir.path().to_string_lossy().to_string());

            let (tx, mut rx) = mpsc::channel(64);
            run_restore_inner(
                &tx,
                &env,
                &dek,
                &source,
                &files,
                &destination,
                overwrite_behavior,
                Uuid::now_v7(),
                resuming,
                &CancellationToken::new(),
            )
            .await
            .expect("per-file failures are recorded, not returned");
            drop(tx);
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                events.push(event);
            }

            Outcome {
                dest: dest_dir.path().join("photo.txt"),
                apis,
                events,
                _dirs: (storage_dir, dest_dir),
            }
        }

        /// The version claims 20 bytes but its only chunk holds 11: the backup never
        /// finished. The file must be failed with "Backup of this version is
        /// incomplete" through the normal failure path (job file + job marked failed,
        /// `Failed` event sent), and nothing may be written: no destination file and
        /// no `<dest>.cloudless.tmp`. Without the check, the 11-byte chunk would be
        /// restored as a complete-looking file.
        #[tokio::test]
        async fn size_mismatch_fails_file_without_touching_destination() {
            let out = restore_one_file(b"hello world", 20).await;

            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done.len(), 1);
            assert_eq!(files_done[0].status, "failed");
            assert_eq!(
                files_done[0].error_message.as_deref(),
                Some("Backup of this version is incomplete")
            );
            assert_eq!(files_done[0].destination_path, None);

            let jobs_done = out.apis.jobs_done.lock().expect("lock");
            assert_eq!(jobs_done.len(), 1);
            assert_eq!(jobs_done[0].status, "failed");

            assert!(out.events.iter().any(|e| matches!(
                e,
                RestoreResult::Failed { reason, file_path: Some(_) }
                    if reason == "Backup of this version is incomplete"
            )));

            assert!(!out.dest.exists(), "destination must not be created");
            assert!(
                !temp_path_for(&out.dest).exists(),
                "no .cloudless.tmp file may be created"
            );
        }

        /// Control for the test above, using the same harness: when the size matches,
        /// the file is restored and the job completes. This proves the mismatch test
        /// fails because of the size check and not because the harness is broken.
        #[tokio::test]
        async fn matching_size_restores_file() {
            let out = restore_one_file(b"hello world", 11).await;

            assert_eq!(std::fs::read(&out.dest).expect("restored"), b"hello world");
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done.len(), 1);
            assert_eq!(files_done[0].status, "completed");
            let jobs_done = out.apis.jobs_done.lock().expect("lock");
            assert_eq!(jobs_done[0].status, "completed");
        }

        /// Names of the files in the destination folder, sorted.
        fn dest_names(out: &Outcome) -> Vec<String> {
            let dir = out.dest.parent().expect("dest dir");
            let mut names: Vec<String> = std::fs::read_dir(dir)
                .expect("read dest dir")
                .map(|e| e.expect("entry").file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        }

        /// SMALL-1: the network dropped after the interrupted run wrote
        /// `photo.txt` but before the server recorded it. Resuming with "Keep both"
        /// must see that the file there is exactly this version and record it as
        /// skipped, not write a duplicate `photo (1).txt`.
        #[tokio::test]
        async fn keep_both_resume_skips_file_already_written() {
            let out = restore_one_file_with(
                b"hello world",
                11,
                &OverwriteBehavior::KeepBoth,
                true,
                &[("photo.txt", b"hello world")],
            )
            .await;

            assert_eq!(dest_names(&out), vec!["photo.txt".to_string()]);
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done.len(), 1);
            assert_eq!(files_done[0].status, "skipped");
            assert_eq!(
                files_done[0].destination_path.as_deref(),
                Some(out.dest.to_string_lossy().as_ref())
            );
            assert!(
                out.events
                    .iter()
                    .any(|e| matches!(e, RestoreResult::FileSkipped { .. }))
            );
            let jobs_done = out.apis.jobs_done.lock().expect("lock");
            assert_eq!(jobs_done[0].status, "completed");
        }

        /// The user's own, different `photo.txt` was there, so the interrupted run
        /// wrote `photo (1).txt`. Resume finds that copy and leaves both files as
        /// they are: no `photo (2).txt`, and the user's file is untouched.
        #[tokio::test]
        async fn keep_both_resume_finds_copy_next_to_user_file() {
            let out = restore_one_file_with(
                b"hello world",
                11,
                &OverwriteBehavior::KeepBoth,
                true,
                &[
                    ("photo.txt", b"users file!"),
                    ("photo (1).txt", b"hello world"),
                ],
            )
            .await;

            assert_eq!(
                dest_names(&out),
                vec!["photo (1).txt".to_string(), "photo.txt".to_string()]
            );
            assert_eq!(std::fs::read(&out.dest).expect("user file"), b"users file!");
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "skipped");
            assert!(
                files_done[0]
                    .destination_path
                    .as_deref()
                    .is_some_and(|p| p.ends_with("photo (1).txt"))
            );
        }

        /// A same-sized file with different bytes is not proof: resume keeps both,
        /// writing `photo (1).txt` and leaving the existing file untouched.
        #[tokio::test]
        async fn keep_both_resume_with_different_content_keeps_both() {
            let out = restore_one_file_with(
                b"hello world",
                11,
                &OverwriteBehavior::KeepBoth,
                true,
                &[("photo.txt", b"HELLO WORLD")],
            )
            .await;

            assert_eq!(
                dest_names(&out),
                vec!["photo (1).txt".to_string(), "photo.txt".to_string()]
            );
            assert_eq!(std::fs::read(&out.dest).expect("existing"), b"HELLO WORLD");
            let copy = out.dest.with_file_name("photo (1).txt");
            assert_eq!(std::fs::read(copy).expect("restored"), b"hello world");
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "completed");
        }

        /// A fresh (not resumed) "Keep both" restore is unchanged: even an identical
        /// file at the destination gets a `photo (1).txt` copy next to it, because
        /// that is what the user asked for.
        #[tokio::test]
        async fn keep_both_fresh_restore_still_keeps_both() {
            let out = restore_one_file_with(
                b"hello world",
                11,
                &OverwriteBehavior::KeepBoth,
                false,
                &[("photo.txt", b"hello world")],
            )
            .await;

            assert_eq!(
                dest_names(&out),
                vec!["photo (1).txt".to_string(), "photo.txt".to_string()]
            );
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "completed");
        }

        // ── Original modified time ─────────────────────────────────────

        /// A version as `list_all_versions` returns it, with the given id and the
        /// modified time the file had at backup.
        fn listed_version(id: Uuid, mtime: chrono::DateTime<Utc>) -> RemoteFileVersion {
            RemoteFileVersion {
                id,
                device_id: Uuid::now_v7(),
                encrypted_name: vec![],
                name_nonce: vec![],
                name_blind_index: vec![],
                version: 1,
                size: 11,
                status: FileVersionStatus::UploadCompleted,
                local_file_updated_at: mtime,
                created_at: Utc::now(),
            }
        }

        /// The time the photo had when it was backed up: 2019-03-04 05:06:07 UTC.
        fn photo_taken_at() -> chrono::DateTime<Utc> {
            use chrono::TimeZone;
            Utc.with_ymd_and_hms(2019, 3, 4, 5, 6, 7)
                .single()
                .expect("valid date")
        }

        /// Whether the file at `path` has `expected` as its modified time, up to
        /// filesystem resolution (2 s covers FAT; APFS/ext4/NTFS are finer).
        fn has_mtime(path: &Path, expected: chrono::DateTime<Utc>) -> bool {
            let actual = std::fs::metadata(path)
                .expect("metadata")
                .modified()
                .expect("mtime");
            let expected = SystemTime::from(expected);
            let diff = actual
                .duration_since(expected)
                .or_else(|_| expected.duration_since(actual))
                .expect("one order works");
            diff < std::time::Duration::from_secs(2)
        }

        /// End to end through the restore loop: a file restored to a folder where
        /// nothing exists gets the modified time recorded at backup, not "now".
        /// The unrelated version in the listing (modified "now") is not used.
        #[tokio::test]
        async fn restored_file_keeps_original_modified_time() {
            let out = restore_one_file_full(
                b"hello world",
                11,
                &OverwriteBehavior::Overwrite,
                false,
                &[],
                Some(photo_taken_at()),
            )
            .await;

            assert_eq!(std::fs::read(&out.dest).expect("restored"), b"hello world");
            assert!(has_mtime(&out.dest, photo_taken_at()));
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "completed");
        }

        /// "Overwrite": the user's existing file is replaced, and the replacement
        /// carries the original time (not the old file's time, not "now").
        #[tokio::test]
        async fn overwrite_keeps_original_modified_time() {
            let out = restore_one_file_full(
                b"hello world",
                11,
                &OverwriteBehavior::Overwrite,
                false,
                &[("photo.txt", b"edited since")],
                Some(photo_taken_at()),
            )
            .await;

            assert_eq!(std::fs::read(&out.dest).expect("restored"), b"hello world");
            assert!(has_mtime(&out.dest, photo_taken_at()));
        }

        /// "Keep both": the restored copy `photo (1).txt` gets the original time;
        /// the user's own `photo.txt` keeps its content and its own (recent) time.
        #[tokio::test]
        async fn keep_both_copy_keeps_original_modified_time() {
            let out = restore_one_file_full(
                b"hello world",
                11,
                &OverwriteBehavior::KeepBoth,
                false,
                &[("photo.txt", b"HELLO WORLD")],
                Some(photo_taken_at()),
            )
            .await;

            let copy = out.dest.with_file_name("photo (1).txt");
            assert_eq!(std::fs::read(&copy).expect("restored"), b"hello world");
            assert!(has_mtime(&copy, photo_taken_at()));
            assert_eq!(std::fs::read(&out.dest).expect("existing"), b"HELLO WORLD");
            assert!(has_mtime(&out.dest, Utc::now()), "user's file untouched");
        }

        /// "Skip if exists" writes nothing, so the existing file's time is untouched.
        #[tokio::test]
        async fn skip_if_exists_leaves_existing_modified_time() {
            let out = restore_one_file_full(
                b"hello world",
                11,
                &OverwriteBehavior::SkipIfExists,
                false,
                &[("photo.txt", b"HELLO WORLD")],
                Some(photo_taken_at()),
            )
            .await;

            assert!(has_mtime(&out.dest, Utc::now()));
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "skipped");
        }

        /// The version listing fails (server error, or an older server): the file
        /// is still restored completely, just with the restore time, as before.
        #[tokio::test]
        async fn failed_time_lookup_still_restores_with_restore_time() {
            let out = restore_one_file_full(
                b"hello world",
                11,
                &OverwriteBehavior::Overwrite,
                false,
                &[],
                None,
            )
            .await;

            assert_eq!(std::fs::read(&out.dest).expect("restored"), b"hello world");
            assert!(has_mtime(&out.dest, Utc::now()));
            let files_done = out.apis.files_done.lock().expect("lock");
            assert_eq!(files_done[0].status, "completed");
        }

        /// How one file of a multi-file test restore is stored.
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Stored {
            /// Stored correctly.
            Good,
            /// The chunk object can't be read (a directory sits at its key), like a
            /// storage or transport error: retrying later may work.
            Unreadable,
            /// The chunk reads and decrypts but its plaintext hash doesn't match the
            /// database: corrupt data, retrying can't help.
            WrongHash,
        }

        /// What a multi-file restore left behind.
        struct ManyOutcome {
            dest_dir: PathBuf,
            files: Vec<RegisteredFile>,
            apis: MockApis,
            events: Vec<RestoreResult>,
            result: AppResult<()>,
            _dirs: (tempfile::TempDir, tempfile::TempDir),
        }

        impl ManyOutcome {
            /// Ids of job files the server would still hand to `resume_job`: the
            /// server's `pending_files` returns every row not `completed`/`skipped`
            /// (pg_restore_job_repo.rs), and a row only changes through
            /// `complete_job_file`, so this mirrors that query over the mock's record.
            fn resumable_file_ids(&self) -> Vec<Uuid> {
                let done = self.apis.files_done.lock().expect("lock");
                self.files
                    .iter()
                    .map(|f| f.job_file_id)
                    .filter(|id| {
                        !done.iter().any(|d| {
                            d.id == *id && (d.status == "completed" || d.status == "skipped")
                        })
                    })
                    .collect()
            }

            /// Every `*.cloudless.tmp` file left anywhere in the destination folder.
            fn temp_files_left(&self) -> Vec<PathBuf> {
                std::fs::read_dir(&self.dest_dir)
                    .expect("read dest")
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.to_string_lossy().ends_with(".cloudless.tmp"))
                    .collect()
            }
        }

        /// Back up one single-chunk file per entry of `stored` (named file1.txt,
        /// file2.txt, ...) into a local filesystem "remote", then restore them all
        /// into a custom folder. If `cancel_on_first_file_completed` is set, the test
        /// plays the UI and cancels as soon as it sees the first `FileCompleted`.
        ///
        /// The event channel has capacity 1 and the engine and "UI" run on the same
        /// task, so the engine is at most one event ahead: the cancel lands right
        /// after file 1, before file 2 is written.
        async fn restore_many(
            stored: &[Stored],
            cancel_on_first_file_completed: bool,
        ) -> ManyOutcome {
            restore_many_with(
                stored,
                cancel_on_first_file_completed,
                OverwriteBehavior::Overwrite,
                &[],
            )
            .await
        }

        /// Like `restore_many`, but restores with `overwrite` and first writes a
        /// placeholder at the destination of each (1-based) file number listed in
        /// `already_present`, as if the user already had those files.
        async fn restore_many_with(
            stored: &[Stored],
            cancel_on_first_file_completed: bool,
            overwrite: OverwriteBehavior,
            already_present: &[usize],
        ) -> ManyOutcome {
            let dek = Dek::generate().expect("dek");
            let storage_dir = tempfile::tempdir().expect("storage dir");
            let dest_dir = tempfile::tempdir().expect("dest dir");
            for n in already_present {
                std::fs::write(dest_dir.path().join(format!("file{n}.txt")), b"user copy")
                    .expect("pre-existing destination file");
            }
            let storage_id = Uuid::now_v7();
            let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_string_lossy().to_string(),
            });
            let storage =
                create_storage_port(&storage_config, storage_id, StorageLayout::BackupChunks)
                    .await
                    .expect("storage");

            let mut version_chunks = std::collections::HashMap::new();
            let mut files = Vec::new();
            for (i, how) in stored.iter().enumerate() {
                let content = format!("content of file {}", i + 1).into_bytes();
                let compressed = ZstdCompressor::new(4).compress(&content).expect("compress");
                let encrypted = AesGcmEncryptor::new(&dek)
                    .expect("encryptor")
                    .encrypt(&compressed)
                    .expect("encrypt");
                let key = format!("chunks/chunk-{}", i + 1);
                storage
                    .put(&ObjectKey::new(key.clone()), encrypted.ciphertext)
                    .await
                    .expect("put chunk");
                if *how == Stored::Unreadable {
                    // Swap the object for a directory: `exists` still says yes (so the
                    // pre-restore check passes) but reading it fails with an I/O error.
                    let on_disk = std::fs::read_dir(storage_dir.path())
                        .expect("storage root")
                        .flatten()
                        .map(|e| e.path())
                        .collect::<Vec<_>>();
                    let path = find_file_named(&on_disk, &format!("chunk-{}", i + 1))
                        .expect("chunk file on disk");
                    std::fs::remove_file(&path).expect("remove chunk");
                    std::fs::create_dir(&path).expect("dir in its place");
                }
                let hash = if *how == Stored::WrongHash {
                    Sha256::digest(b"something else").to_vec()
                } else {
                    Sha256::digest(&content).to_vec()
                };
                let version_id = Uuid::now_v7();
                version_chunks.insert(
                    version_id,
                    vec![RestoreChunkInfo {
                        chunk_id: Uuid::now_v7(),
                        chunk_index: 0,
                        hash,
                        size: content.len() as i64,
                        storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                            key,
                            hash: "unused".into(),
                            encryption: Some(ChunkEncryptionMeta {
                                nonce: encrypted.nonce,
                                algorithm: EncryptionAlgorithm::Aes256Gcm,
                            }),
                        }),
                    }],
                );
                files.push(RegisteredFile {
                    selection: RestoreFileSelection {
                        version_id,
                        file_path: format!("/src/file{}.txt", i + 1),
                        size: content.len() as i64,
                        version: 1,
                    },
                    job_file_id: Uuid::now_v7(),
                });
            }

            let apis = MockApis {
                version_chunks,
                ..Default::default()
            };
            let env = MockEnv {
                apis: apis.clone(),
                writer: LocalFsRestoreFileWriter,
            };
            let source = RestoreSource {
                backup_config: DecryptedBackupConfig {
                    id: Uuid::now_v7(),
                    user_id: Uuid::now_v7(),
                    storage_id,
                    local_device_id: Uuid::now_v7(),
                    source_directory: "/src".into(),
                    created_at: None,
                    cleanup_type: CleanupType::NoCleanup,
                    exclusion_config: BackupExclusionConfig::default(),
                },
                storage_config,
                derived_keys: DerivedKeys::derive(&dek).expect("keys"),
            };
            let destination =
                RestoreDestination::CustomPath(dest_dir.path().to_string_lossy().to_string());

            let cancel = CancellationToken::new();
            let ui_cancel = cancel.clone();
            let (tx, mut rx) = mpsc::channel(1);
            let ui = async move {
                let mut events = Vec::new();
                while let Some(event) = rx.recv().await {
                    if cancel_on_first_file_completed
                        && matches!(event, RestoreResult::FileCompleted { .. })
                    {
                        ui_cancel.cancel();
                    }
                    events.push(event);
                }
                events
            };
            let engine = async {
                let result = run_restore_inner(
                    &tx,
                    &env,
                    &dek,
                    &source,
                    &files,
                    &destination,
                    &overwrite,
                    Uuid::now_v7(),
                    false,
                    &cancel,
                )
                .await;
                drop(tx);
                result
            };
            let (result, events) = tokio::join!(engine, ui);

            ManyOutcome {
                dest_dir: dest_dir.path().to_path_buf(),
                files,
                apis,
                events,
                result,
                _dirs: (storage_dir, dest_dir),
            }
        }

        /// Finds the file called `name` under any of `roots` (searching subfolders),
        /// so the test doesn't depend on how the local adapter lays out keys.
        fn find_file_named(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
            for root in roots {
                if root.file_name().is_some_and(|n| n == name) && root.is_file() {
                    return Some(root.clone());
                }
                if root.is_dir() {
                    let children: Vec<PathBuf> = std::fs::read_dir(root)
                        .ok()?
                        .flatten()
                        .map(|e| e.path())
                        .collect();
                    if let Some(found) = find_file_named(&children, name) {
                        return Some(found);
                    }
                }
            }
            None
        }

        /// D5: the user cancels a 3-file restore right after file 1 finished.
        /// Expected: the last event is `Cancelled { files_completed: 1 }`; the job is
        /// recorded `interrupted` with the cancel message (so it can be resumed);
        /// file 1 is restored; files 2 and 3 are still pending for Resume; and no
        /// `.cloudless.tmp` file is left in the destination.
        #[tokio::test]
        async fn restore_cancelled_after_first_file_is_interrupted_and_resumable() {
            let out = restore_many(&[Stored::Good, Stored::Good, Stored::Good], true).await;
            assert!(
                out.result.is_ok(),
                "a cancel is not an error: {:?}",
                out.result
            );

            assert!(
                matches!(
                    out.events.last(),
                    Some(RestoreResult::Cancelled { files_completed: 1 })
                ),
                "last event: {:?}",
                out.events.last()
            );
            assert!(
                !out.events
                    .iter()
                    .any(|e| matches!(e, RestoreResult::Completed { .. })),
                "a cancelled restore must not also report Completed"
            );

            let jobs = out.apis.jobs_done.lock().expect("lock").clone();
            assert_eq!(jobs.len(), 1, "job ended exactly once");
            assert_eq!(jobs[0].status, "interrupted");
            assert_eq!(
                jobs[0].error_message.as_deref(),
                Some(RESTORE_CANCELLED_MESSAGE)
            );

            assert!(out.dest_dir.join("file1.txt").exists(), "file 1 restored");
            assert!(!out.dest_dir.join("file2.txt").exists());
            assert!(!out.dest_dir.join("file3.txt").exists());
            assert_eq!(
                out.resumable_file_ids(),
                vec![out.files[1].job_file_id, out.files[2].job_file_id],
                "files 2 and 3 are what Resume restores"
            );
            assert!(
                out.temp_files_left().is_empty(),
                "{:?}",
                out.temp_files_left()
            );
        }

        /// UX-FILES-01: with SkipIfExists, files already at the destination are
        /// skipped and must be reported as skipped, not as restored. Before this,
        /// the engine counted skips in `total_files` and the UI said "3 files
        /// restored" when only one was written.
        ///
        /// Setup: three good files; file1 and file3 already exist at the destination.
        /// Expected: `Completed { total_files: 1, skipped_files: 2 }`, the user's
        /// copies untouched, and file2 restored.
        #[tokio::test]
        async fn skipped_files_are_reported_separately_from_restored_files() {
            let out = restore_many_with(
                &[Stored::Good, Stored::Good, Stored::Good],
                false,
                OverwriteBehavior::SkipIfExists,
                &[1, 3],
            )
            .await;
            assert!(out.result.is_ok(), "{:?}", out.result);

            match out.events.last() {
                Some(RestoreResult::Completed {
                    total_files,
                    skipped_files,
                    ..
                }) => {
                    assert_eq!(*total_files, 1, "only file2 was actually restored");
                    assert_eq!(*skipped_files, 2, "file1 and file3 were skipped");
                }
                other => panic!("expected Completed, got {other:?}"),
            }
            assert_eq!(
                std::fs::read(out.dest_dir.join("file1.txt")).expect("file1"),
                b"user copy",
                "a skipped file is never overwritten"
            );
            assert_eq!(
                std::fs::read(out.dest_dir.join("file2.txt")).expect("file2"),
                b"content of file 2"
            );
        }

        /// D6: file 2 of 3 can't be read from storage (a transport/storage error).
        /// The job must end `interrupted`, not `failed`, the UI gets `Interrupted`
        /// naming the file, and Resume would restore files 2 and 3 (file 1 is done).
        #[tokio::test]
        async fn storage_error_on_second_file_interrupts_job_for_resume() {
            let out = restore_many(&[Stored::Good, Stored::Unreadable, Stored::Good], false).await;
            assert!(out.result.is_ok(), "{:?}", out.result);

            let jobs = out.apis.jobs_done.lock().expect("lock").clone();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].status, "interrupted");
            assert!(out.events.iter().any(|e| matches!(
                e,
                RestoreResult::Interrupted { file_path: Some(p), .. } if p == "/src/file2.txt"
            )));
            assert!(
                !out.events
                    .iter()
                    .any(|e| matches!(e, RestoreResult::Failed { .. })),
                "a storage error is not reported as a final failure"
            );
            assert_eq!(
                out.resumable_file_ids(),
                vec![out.files[1].job_file_id, out.files[2].job_file_id]
            );
            assert!(out.temp_files_left().is_empty());
        }

        /// D6: file 2's data fails its hash check (corrupt backup). Retrying would
        /// restore the same bad bytes, so the job ends `failed` and the UI gets
        /// `Failed`, never `Interrupted`.
        #[tokio::test]
        async fn integrity_failure_fails_job() {
            let out = restore_many(&[Stored::Good, Stored::WrongHash, Stored::Good], false).await;
            assert!(out.result.is_ok(), "{:?}", out.result);

            let jobs = out.apis.jobs_done.lock().expect("lock").clone();
            assert_eq!(jobs.len(), 1);
            assert_eq!(jobs[0].status, "failed");
            assert!(out.events.iter().any(|e| matches!(
                e,
                RestoreResult::Failed { file_path: Some(p), .. } if p == "/src/file2.txt"
            )));
            assert!(
                !out.events
                    .iter()
                    .any(|e| matches!(e, RestoreResult::Interrupted { .. }))
            );
            assert!(!out.dest_dir.join("file2.txt").exists());
            assert!(out.temp_files_left().is_empty());
        }
    }

    /// D6 classification: only integrity and validation errors are final; every
    /// error that can clear up on its own (network, storage, expired sign-in) is
    /// resumable.
    #[test]
    fn restore_failure_classification() {
        let integrity = AppError::Integrity {
            message: "hash mismatch".into(),
            source: None,
        };
        let validation = AppError::Validation {
            message: "unsafe path".into(),
            source: None,
        };
        let network = AppError::Network {
            message: "connection reset".into(),
            source: None,
        };
        let expired = AppError::AuthTokenExpired {
            storage_id: Uuid::now_v7(),
        };
        let storage = AppError::Internal {
            message: "storage read failed".into(),
            source: None,
        };
        assert!(!restore_failure_is_resumable(&integrity));
        assert!(!restore_failure_is_resumable(&validation));
        assert!(restore_failure_is_resumable(&network));
        assert!(restore_failure_is_resumable(&expired));
        assert!(restore_failure_is_resumable(&storage));
    }
}
