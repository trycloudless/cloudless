use std::sync::Arc;
use std::time::{Duration, Instant};

use api_types::{
    backup::{BACKUP_CANCELLED_MESSAGE, SOURCE_FOLDER_UNREADABLE_MESSAGE},
    backup_config::GetBackupConfigRequest,
    backup_job::{CompleteBackupJobFileRequest, CompleteBackupJobRequest, CreateBackupJobRequest},
    remote_storage::{
        GetRemoteStorageRequest, RemoteStorageConfig, RemoteStorageStatus,
        UpdateRemoteStorageStatusRequest,
    },
};
use chrono::Utc;
use futures::future::BoxFuture;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    adapters::{
        aes_gcm_encryptor::AesGcmEncryptor, dropbox_storage_adaptor::DropboxStorageAdaptor,
        google_drive_storage_adaptor::GoogleDriveStorageAdaptor,
        onedrive_storage_adaptor::OneDriveStorageAdaptor, s3_storage_adaptor::S3StorageAdaptor,
        sftp_storage_adaptor::SftpStorageAdaptor,
    },
    applications::backup::{
        api_retry::{
            API_RETRY_BACKOFF, ApiRetry, RepeatSafety, api_failure, is_connection_interrupted,
        },
        backup_candidates::find_backup_candidates,
        backup_config::{
            decrypt_backup_config, encrypt_create_job_file_request, unreadable_config_error,
        },
        backup_file::backup_file,
        cleanup::run_local_cleanup,
        env::BackupEnv,
        filesystem_scan::{
            FilesystemScanResult, ScanOptions, source_folder_unreadable_error,
            sync_filesystem_to_index,
        },
        version_conflict::ServerVersionCache,
    },
    applications::restore::storage_factory::ensure_supported_storage_type,
    domain::{dek::Dek, derived_keys::DerivedKeys},
    model::app_error::AppError,
    model::base::{AppResult, BackupFileEvent, EncryptedData},
    model::timing::{FileBackupTimings, duration_millis},
    ports::local_index::LocalIndexPort,
    ports::{
        Encryptor, api::backup_config_api_port::BackupConfigApiPort,
        api::backup_job_api_port::BackupJobApiPort,
        api::remote_storage_api_port::RemoteStorageApiPort, storage::StoragePort,
    },
};

pub use api_types::backup::BackupResult;

/// Job-file error for a file whose backup stream ended without `Completed`
/// (and without an error): it is recorded as failed and retried on a later run.
pub(crate) const FILE_BACKUP_INCOMPLETE_MESSAGE: &str =
    "The file's backup stopped before it completed";

/// Starts a backup job in a background task, returning a channel of progress events.
///
/// The caller receives `BackupResult` events as the backup progresses through
/// filesystem scanning, candidate detection, and per-file chunk upload.
///
/// Cancelling `cancel` stops the backup between files or mid-file (the file in
/// progress is abandoned and marked failed). Files finished before that stay backed
/// up; the job is stored as `failed` with [`BACKUP_CANCELLED_MESSAGE`] (never left
/// running) and the last event is `BackupResult::Cancelled`.
pub fn start_backup<E: BackupEnv + Send + Sync + 'static>(
    env: E,
    dek: Dek,
    derived_keys: DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    cancel: CancellationToken,
) -> mpsc::Receiver<BackupResult> {
    let (tx, rx) = mpsc::channel(32);

    tokio::spawn(async move {
        if let Err(reason) = run_backup(
            &tx,
            &env,
            &dek,
            &derived_keys,
            device_id,
            config_id,
            &cancel,
        )
        .await
        {
            error!(config_id = %config_id, error = %reason, "Backup failed");

            mark_storage_for_reconnect(env.remote_storage_api(), &reason).await;

            if tx
                .send(BackupResult::Failed {
                    reason: backup_failure_reason(&reason),
                    file_path: None,
                })
                .await
                .is_err()
            {
                error!(config_id = %config_id, "Backup result channel closed — UI may not receive failure notification");
            }
        }
    });

    rx
}

/// Text of the `BackupResult::Failed` event for `reason`, shown to the user as is.
///
/// A source folder that can't be read carries a message written for the user
/// (see `source_folder_unreadable_error`), so it is sent without the error
/// variant's "Not found:" / "Permission denied:" prefix. Every other error keeps
/// its full `Display` text, as before.
fn backup_failure_reason(reason: &AppError) -> String {
    match reason {
        AppError::NotFound { message, .. } | AppError::PermissionDenied { message, .. }
            if message.starts_with(SOURCE_FOLDER_UNREADABLE_MESSAGE) =>
        {
            message.clone()
        }
        other => other.to_string(),
    }
}

/// Fails a run that found nothing to back up because nothing in the folder could
/// be read: the scan saw no readable file at all but reported errors.
///
/// Without this the run would end `Completed` with zero files, which the UI
/// shows as "All files are up to date". A folder that is empty or unchanged
/// (no errors, or some readable files) still completes; unreadable files next to
/// readable ones stay counted as failed files, as before.
fn ensure_scan_read_something(
    scan_result: &FilesystemScanResult,
    source_directory: &str,
) -> AppResult<()> {
    let seen_files =
        scan_result.new_files + scan_result.modified_files + scan_result.unchanged_files;
    if seen_files == 0 && !scan_result.errors.is_empty() {
        return Err(source_folder_unreadable_error(
            source_directory,
            &format!(
                "None of its contents could be read ({} errors), so nothing was backed up.",
                scan_result.errors.len()
            ),
            true,
            None,
        ));
    }
    Ok(())
}

/// If the job failed because the storage rejected its credentials
/// (`AuthTokenExpired`: a revoked OAuth token, or S3 keys S3 says are invalid),
/// marks that storage `AuthTokenExpired` via the API so the UI prompts the user
/// to reconnect. Any other error (including an S3 `AccessDenied` policy denial,
/// which surfaces as `Internal`) leaves the storage status alone. A failure to
/// mark is logged; the job's own failure is still reported by the caller.
async fn mark_storage_for_reconnect<R: RemoteStorageApiPort + ?Sized>(
    remote_storage_api: &R,
    reason: &AppError,
) {
    let AppError::AuthTokenExpired { storage_id } = reason else {
        return;
    };
    let update_req = UpdateRemoteStorageStatusRequest {
        id: *storage_id,
        status: RemoteStorageStatus::AuthTokenExpired,
    };
    if let Err(e) = remote_storage_api.update_status(update_req).await {
        error!(
            storage_id = %storage_id,
            error = %e,
            "Failed to mark storage as AuthTokenExpired"
        );
    }
}

/// Outer backup orchestrator. Handles setup up to job creation, then delegates to
/// `run_backup_job`. If `run_backup_job` fails after the job was created, this
/// function marks the job as "failed" in the DB before propagating the error.
#[tracing::instrument(skip(tx, env, dek, derived_keys), fields(config_id = %config_id))]
async fn run_backup<E: BackupEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<BackupResult>,
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    cancel: &CancellationToken,
) -> AppResult<()> {
    // Fetch the backup config by ID and decrypt source directory
    let request = GetBackupConfigRequest { id: config_id };
    let config_response = env.backup_config_api().get_by_id(request).await?;
    let cleanup_type = config_response.config.cleanup_type.clone();
    // A folder that can't be read with this key stops here, before any job,
    // scan, upload or cleanup happens for it.
    let backup_config = decrypt_backup_config(config_response.config, &derived_keys.metadata_key)
        .map_err(unreadable_config_error)?;

    // Fetch the remote storage configuration
    let storage_request = GetRemoteStorageRequest {
        id: backup_config.storage_id,
    };
    let storage_response = env.remote_storage_api().get_by_id(storage_request).await?;
    let remote_storage = storage_response.storage;
    // A storage type added in a later version stops here, before any job, scan
    // or upload: this build can't open it.
    ensure_supported_storage_type(&remote_storage.storage_type)?;

    // Decrypt the storage config using DEK
    let encrypted_data: EncryptedData = remote_storage
        .config
        .try_into()
        .map_err(unreadable_config_error)?;
    let encryptor = AesGcmEncryptor::new(dek)?;
    let decrypted_storage_config = encryptor
        .decrypt(&encrypted_data)
        .map_err(unreadable_config_error)?;
    let storage_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_storage_config)?;

    let _ = tx
        .send(BackupResult::ConfigLoaded {
            config_id,
            storage_id: backup_config.storage_id,
        })
        .await;

    // Sync filesystem state into the local SQLite index
    let scan_options = ScanOptions {
        follow_symlinks: true,
        exclusions: backup_config.exclusion_config.clone(),
    };
    let scan_result = sync_filesystem_to_index(
        env,
        &backup_config.source_directory,
        derived_keys,
        &scan_options,
        config_id,
    )
    .await?;

    let _ = tx
        .send(BackupResult::IndexUpdated {
            files_updated: scan_result.new_files + scan_result.modified_files,
            files_failed: scan_result.errors.len(),
        })
        .await;

    // Find backup candidates from the local index (files that need backing up)
    let candidates =
        find_backup_candidates(env, &backup_config.source_directory, config_id).await?;

    let total_bytes: u64 = candidates.iter().map(|c| c.size as u64).sum();
    let total_files = candidates.len();

    let _ = tx
        .send(BackupResult::CandidatesFound {
            total_files,
            total_bytes,
        })
        .await;

    if candidates.is_empty() {
        // Nothing to upload is "up to date" only if the folder could be read.
        ensure_scan_read_something(&scan_result, &backup_config.source_directory)?;
        let _ = tx
            .send(BackupResult::Completed {
                total_files: 0,
                total_bytes: 0,
                uploaded_bytes: 0,
                deduplicated_bytes: 0,
            })
            .await;
        return Ok(());
    }

    // Cancelled during the scan: no job has been created yet, so there is nothing
    // to record on the server.
    if cancel.is_cancelled() {
        info!(config_id = %config_id, "Backup cancelled before any file was uploaded");
        let _ = tx
            .send(BackupResult::Cancelled { files_completed: 0 })
            .await;
        return Ok(());
    }

    let job_response = env
        .backup_job_api()
        .create_job(CreateBackupJobRequest {
            backup_config_id: config_id,
            started_at: Utc::now(),
        })
        .await?;
    let job_id = job_response.id;
    info!(job_id = %job_id, "Created new backup job");

    // Delegate to the file-loop runner. If it fails for any reason (e.g. OAuth
    // refresh error while creating a storage adaptor), mark the job as "failed"
    // in the DB so it does not stay stuck in "in_progress".
    if let Err(reason) = run_backup_job(
        tx,
        env,
        dek,
        derived_keys,
        device_id,
        config_id,
        job_id,
        backup_config.storage_id,
        backup_config.user_id,
        candidates,
        storage_config,
        cleanup_type,
        cancel,
    )
    .await
    {
        error!(job_id = %job_id, error = %reason, "Backup job failed — marking as failed in DB");
        // An absolute update of the job: safe to repeat after a network failure
        // (likely when the job failed because the connection was interrupted).
        let request = CompleteBackupJobRequest {
            id: job_id,
            status: "failed".to_string(),
            error_message: Some(reason.to_string()),
        };
        if let Err(e) = ApiRetry::new(&API_RETRY_BACKOFF, cancel.clone())
            .call("complete_job", RepeatSafety::Repeatable, || {
                env.backup_job_api().complete_job(request.clone())
            })
            .await
        {
            error!(job_id = %job_id, error = %e, "Failed to mark backup job as failed in DB");
        }
        return Err(reason);
    }

    Ok(())
}

/// Storage adapter shared by the files of a job.
type SharedStorage = Arc<dyn StoragePort>;

/// Builds the storage adapter of a job (see [`build_storage_adapter`]); tests pass
/// a builder pointed at a fake provider or one that fails.
type StorageBuilder<'a> = dyn Fn() -> BoxFuture<'a, AppResult<SharedStorage>> + Send + Sync + 'a;

/// Builds the storage adapter for the decrypted storage config. For OAuth storages
/// (Google Drive, OneDrive, Dropbox) this exchanges the refresh token for an access token,
/// and a revoked refresh token comes back as `AppError::AuthTokenExpired`.
async fn build_storage_adapter(
    storage_config: &RemoteStorageConfig,
    storage_id: Uuid,
) -> AppResult<SharedStorage> {
    Ok(match storage_config {
        RemoteStorageConfig::Aws(s3_creds) => Arc::new(
            S3StorageAdaptor::new(s3_creds.clone())
                .await?
                .with_storage_id(storage_id),
        ),
        RemoteStorageConfig::GoogleDrive(gdrive_creds) => {
            Arc::new(GoogleDriveStorageAdaptor::new(gdrive_creds.clone(), storage_id).await?)
        }
        RemoteStorageConfig::OneDrive(onedrive_creds) => {
            Arc::new(OneDriveStorageAdaptor::new(onedrive_creds.clone(), storage_id).await?)
        }
        RemoteStorageConfig::Dropbox(dropbox_creds) => {
            Arc::new(DropboxStorageAdaptor::new(dropbox_creds.clone(), storage_id).await?)
        }
        RemoteStorageConfig::LocalFilesystem(cfg) => Arc::new(
            crate::adapters::local_fs_storage_adaptor::LocalFsStorageAdaptor::new(&cfg.root_path)?,
        ),
        RemoteStorageConfig::Sftp(sftp_creds) => {
            Arc::new(SftpStorageAdaptor::new(sftp_creds.clone())?)
        }
    })
}

/// Runs the file loop of a created job against the storage described by
/// `storage_config` (see [`run_backup_job_with_storage`]).
#[allow(clippy::too_many_arguments)]
async fn run_backup_job<E: BackupEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<BackupResult>,
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    job_id: Uuid,
    storage_id: Uuid,
    user_id: Uuid,
    candidates: Vec<crate::model::backup_candidate::ClientBackupCandidate>,
    storage_config: RemoteStorageConfig,
    cleanup_type: api_types::backup_config::CleanupType,
    cancel: &CancellationToken,
) -> AppResult<()> {
    let build_storage = || -> BoxFuture<'_, AppResult<SharedStorage>> {
        Box::pin(build_storage_adapter(&storage_config, storage_id))
    };
    run_backup_job_with_storage(
        tx,
        env,
        dek,
        derived_keys,
        device_id,
        config_id,
        job_id,
        storage_id,
        user_id,
        candidates,
        &build_storage,
        &START_BUILD_BACKOFF,
        cleanup_type,
        cancel,
    )
    .await
}

/// Waits between the attempts to build the storage adapter at job start:
/// 3 attempts, about 7 s in total. Enough to ride out a brief provider or
/// network hiccup (e.g. a token endpoint 500); a real outage still fails the
/// job promptly with the provider's error.
const START_BUILD_BACKOFF: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(5)];

/// Builds the job's storage adapter, retrying after each wait in `backoff`.
///
/// Returns `Ok(None)` when `cancel` fires during a wait (the caller ends the job
/// as cancelled). A revoked refresh token (`AuthTokenExpired`) or an invalid
/// config (`Validation`) is returned at once: retrying cannot fix either, and
/// `AuthTokenExpired` must reach `start_backup` to mark the storage for reauth.
async fn build_storage_at_job_start(
    build_storage: &StorageBuilder<'_>,
    cancel: &CancellationToken,
    backoff: &[Duration],
) -> AppResult<Option<SharedStorage>> {
    let mut waits = backoff.iter();
    let mut attempt: u32 = 1;
    loop {
        let error = match build_storage().await {
            Ok(storage) => return Ok(Some(storage)),
            Err(e @ (AppError::AuthTokenExpired { .. } | AppError::Validation { .. })) => {
                return Err(e);
            }
            Err(e) => e,
        };
        let Some(wait) = waits.next() else {
            error!(attempt, error = %error, "Storage adaptor creation failed at job start");
            return Err(error);
        };
        warn!(
            attempt,
            retry_in_ms = duration_millis(*wait),
            error = %error,
            "Storage adaptor creation failed at job start, retrying"
        );
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(None),
            _ = tokio::time::sleep(*wait) => {}
        }
        attempt += 1;
    }
}

/// The file loop of a created job (see [`run_backup_job_with_retries`]), with
/// the production waits between retries of a failed API call.
#[allow(clippy::too_many_arguments)]
async fn run_backup_job_with_storage<E: BackupEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<BackupResult>,
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    job_id: Uuid,
    storage_id: Uuid,
    user_id: Uuid,
    candidates: Vec<crate::model::backup_candidate::ClientBackupCandidate>,
    build_storage: &StorageBuilder<'_>,
    start_backoff: &[Duration],
    cleanup_type: api_types::backup_config::CleanupType,
    cancel: &CancellationToken,
) -> AppResult<()> {
    run_backup_job_with_retries(
        tx,
        env,
        dek,
        derived_keys,
        device_id,
        config_id,
        job_id,
        storage_id,
        user_id,
        candidates,
        build_storage,
        start_backoff,
        &API_RETRY_BACKOFF,
        cleanup_type,
        cancel,
    )
    .await
}

/// Marks a job file failed with `error_message` and the counters reached so
/// far. Best-effort: the update is retried after a network failure (it is an
/// absolute update, safe to repeat) and a final failure is logged, so the
/// caller's own error or event still goes out. Leaving no file in `uploading`
/// matters because such a file counts as "in progress" until a stale-job
/// cleanup runs.
async fn mark_job_file_failed<E: BackupEnv>(
    env: &E,
    retry: &ApiRetry,
    request: CompleteBackupJobFileRequest,
) {
    let job_file_id = request.id;
    if let Err(api_err) = retry
        .call("complete_job_file", RepeatSafety::Repeatable, || {
            env.backup_job_api().complete_job_file(request.clone())
        })
        .await
    {
        error!(job_file_id = %job_file_id, error = %api_err, "Failed to mark job file as failed");
    }
}

/// The file loop of a created job: one job file per candidate, all files
/// uploaded through one storage adapter from `build_storage` (rebuilt only
/// after a failed file).
///
/// API calls that fail on the network are retried after the waits in
/// `api_backoff` (see [`ApiRetry`]); tests pass zeros. A call that still fails
/// on the network stops the job (every later call would fail the same way)
/// after the file in progress is marked failed, so no job file is left
/// `uploading`. Pressing Stop during a wait ends the job as cancelled.
#[allow(clippy::too_many_arguments)]
async fn run_backup_job_with_retries<E: BackupEnv + Send + Sync + 'static>(
    tx: &mpsc::Sender<BackupResult>,
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    job_id: Uuid,
    storage_id: Uuid,
    user_id: Uuid,
    candidates: Vec<crate::model::backup_candidate::ClientBackupCandidate>,
    build_storage: &StorageBuilder<'_>,
    start_backoff: &[Duration],
    api_backoff: &'static [Duration],
    cleanup_type: api_types::backup_config::CleanupType,
    cancel: &CancellationToken,
) -> AppResult<()> {
    let retry = ApiRetry::new(api_backoff, cancel.clone());
    // Backup each candidate file, skipping already completed ones
    let mut completed_files: usize = 0;
    let mut failed_files: usize = 0;
    let mut completed_bytes: u64 = 0;
    let mut total_uploaded_bytes: u64 = 0;
    let mut total_deduplicated_bytes: u64 = 0;
    // Shared by every file of this job: the server's version list is read at most
    // once, and only if some file's local version turns out to be behind the server.
    // It also carries `retry` into every file task.
    let server_versions = ServerVersionCache::with_retry(retry.clone());

    // One storage adapter for the whole job: one HTTP connection pool, one OAuth
    // access token (refreshed only when it is about to expire) and one folder
    // cache, instead of a new client, token refresh and folder lookups per file.
    // No job file exists yet, so a failed build leaves nothing in 'uploading'.
    let start_build_started = Instant::now();
    let Some(storage) = build_storage_at_job_start(build_storage, cancel, start_backoff).await?
    else {
        finish_cancelled_backup(tx, env, job_id, 0).await;
        return Ok(());
    };
    let mut shared_storage: Option<SharedStorage> = Some(storage);
    // Reported as the first file's `adapter_ms`; later files report ~0.
    let mut start_build_elapsed = Some(start_build_started.elapsed());

    for candidate in &candidates {
        // Between files: stop before creating the next job file.
        if cancel.is_cancelled() {
            finish_cancelled_backup(tx, env, job_id, completed_files).await;
            return Ok(());
        }
        let file_size = candidate.size as u64;
        // Wall time of the whole file, from the job file to the local index.
        let file_started = Instant::now();

        let _ = tx
            .send(BackupResult::FileStarted {
                file_path: candidate.path.clone(),
                file_size,
                base_version: candidate.base_version,
            })
            .await;

        // Create backup job file entry (encrypted)
        let job_file_started = Instant::now();
        let job_file_request =
            encrypt_create_job_file_request(job_id, &candidate.path, candidate.size, derived_keys)?;
        // The server inserts a new job file for every request (no unique key on
        // job and file), so a repeat after a lost answer would leave a second
        // file in `uploading`: it is sent again only when it provably never left
        // the device. No job file exists if this fails, so there is nothing to
        // mark.
        let created = retry
            .call("create_job_file", RepeatSafety::OnlyIfNotSent, || {
                env.backup_job_api()
                    .create_job_file(job_file_request.clone())
            })
            .await;
        let job_file_response = match created {
            Ok(response) => response,
            // Stop pressed during a retry wait.
            Err(_) if cancel.is_cancelled() => {
                finish_cancelled_backup(tx, env, job_id, completed_files).await;
                return Ok(());
            }
            Err(e) => return Err(api_failure(e)),
        };
        let job_file_id = job_file_response.id;
        let job_file_elapsed = job_file_started.elapsed();

        // The job's shared adapter, or (only after a failed file, see below) a
        // fresh one. If a fresh build fails (e.g. OAuth token refresh 500, or the
        // refresh token was revoked), mark the job file as failed before
        // propagating so it doesn't stay in 'uploading'.
        // Timed: the first file also carries the job-start build (token refresh).
        let adapter_started = Instant::now();
        let storage_result = match &shared_storage {
            Some(storage) => Ok(storage.clone()),
            None => build_storage().await,
        };
        let adapter_elapsed =
            start_build_elapsed.take().unwrap_or_default() + adapter_started.elapsed();
        let storage = match storage_result {
            Ok(s) => {
                shared_storage = Some(s.clone());
                s
            }
            Err(e) => {
                error!(
                    job_file_id = %job_file_id,
                    adapter_ms = duration_millis(adapter_elapsed),
                    error = %e,
                    "Storage adaptor creation failed — marking job file as failed"
                );
                mark_job_file_failed(
                    env,
                    &retry,
                    CompleteBackupJobFileRequest {
                        id: job_file_id,
                        uploaded_size: 0,
                        deduplicated_size: 0,
                        total_chunks: 0,
                        deduplicated_chunks: 0,
                        status: "failed".to_string(),
                        error_message: Some(e.to_string()),
                    },
                )
                .await;
                return Err(e);
            }
        };

        let mut chunk_rx = backup_file(
            env.clone_env(),
            storage,
            candidate.clone(),
            config_id,
            device_id,
            storage_id,
            user_id,
            dek.clone(),
            server_versions.clone(),
        );

        let mut bytes_uploaded: u64 = 0;
        let mut total_chunks: u32 = 0;
        let mut file_uploaded_bytes: u64 = 0;
        let mut file_deduplicated_bytes: u64 = 0;
        let mut file_deduplicated_chunks: i32 = 0;
        let mut file_failed = false;
        // Captured from the leading `VersionCreated` event so the local index can
        // record the real server-assigned file version id/number below, instead of
        // a placeholder.
        let mut version_info: Option<(Uuid, u32)> = None;
        // Set by `backup_file`'s final `Completed` event, with its step timings.
        // A stream that ends without it (e.g. the file task stopped) is a failed
        // file, never a backed-up one.
        let mut file_timings: Option<FileBackupTimings> = None;

        loop {
            // `biased`: an already-cancelled token wins over a ready chunk.
            let next = tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                next = chunk_rx.recv() => Some(next),
            };
            let result = match next {
                Some(Some(result)) => result,
                Some(None) => break,
                None => {
                    // Mid-file cancel: dropping chunk_rx stops backup_file at its next
                    // send. The partial version is never marked backed up locally, so
                    // the next backup picks this file up again.
                    drop(chunk_rx);
                    // The job is cancelled, so a network failure gets no retry wait.
                    mark_job_file_failed(
                        env,
                        &retry,
                        CompleteBackupJobFileRequest {
                            id: job_file_id,
                            uploaded_size: file_uploaded_bytes as i64,
                            deduplicated_size: file_deduplicated_bytes as i64,
                            total_chunks: total_chunks as i32,
                            deduplicated_chunks: file_deduplicated_chunks,
                            status: "failed".to_string(),
                            error_message: Some(BACKUP_CANCELLED_MESSAGE.to_string()),
                        },
                    )
                    .await;
                    finish_cancelled_backup(tx, env, job_id, completed_files).await;
                    return Ok(());
                }
            };
            match result {
                Ok(BackupFileEvent::VersionCreated {
                    file_version_id,
                    version,
                }) => {
                    // A second VersionCreated means the file is uploaded again
                    // into a new version (see `backup_file`): the last one is
                    // what gets recorded, and the file's counters start over.
                    if version_info.is_some() {
                        bytes_uploaded = 0;
                        total_chunks = 0;
                        file_uploaded_bytes = 0;
                        file_deduplicated_bytes = 0;
                        file_deduplicated_chunks = 0;
                    }
                    version_info = Some((file_version_id, version));
                }
                Ok(BackupFileEvent::Chunk(chunk_meta)) => {
                    bytes_uploaded += chunk_meta.size as u64;
                    total_chunks += 1;
                    file_uploaded_bytes += chunk_meta.uploaded_size as u64;
                    if chunk_meta.deduplicated {
                        file_deduplicated_bytes += chunk_meta.size as u64;
                        file_deduplicated_chunks += 1;
                    }

                    let _ = tx
                        .send(BackupResult::ChunkUploaded {
                            file_path: candidate.path.clone(),
                            chunk_index: chunk_meta.index,
                            chunk_size: chunk_meta.size,
                            uploaded_size: chunk_meta.uploaded_size,
                            deduplicated: chunk_meta.deduplicated,
                            bytes_uploaded,
                            file_size,
                        })
                        .await;
                }
                Ok(BackupFileEvent::Completed(timings)) => {
                    file_timings = Some(timings);
                }
                Err(e) => {
                    error!(
                        job_file_id = %job_file_id,
                        elapsed_ms = duration_millis(file_started.elapsed()),
                        error = %e,
                        "File backup failed"
                    );

                    // Complete the job file as failed
                    mark_job_file_failed(
                        env,
                        &retry,
                        CompleteBackupJobFileRequest {
                            id: job_file_id,
                            uploaded_size: file_uploaded_bytes as i64,
                            deduplicated_size: file_deduplicated_bytes as i64,
                            total_chunks: total_chunks as i32,
                            deduplicated_chunks: file_deduplicated_chunks,
                            status: "failed".to_string(),
                            error_message: Some(e.to_string()),
                        },
                    )
                    .await;

                    let _ = tx
                        .send(BackupResult::FileFailed {
                            file_path: candidate.path.clone(),
                            reason: e.to_string(),
                        })
                        .await;

                    // The storage rejected the credentials themselves (e.g. S3
                    // `InvalidAccessKeyId`): every later file would fail the
                    // same way. Fail the job so `start_backup` marks the storage
                    // for reconnect; files already backed up stay backed up.
                    if matches!(e, AppError::AuthTokenExpired { .. }) {
                        return Err(e);
                    }

                    // Stop pressed during a retry wait of this file's API call:
                    // the file is marked failed above; end as cancelled.
                    if cancel.is_cancelled() {
                        finish_cancelled_backup(tx, env, job_id, completed_files).await;
                        return Ok(());
                    }

                    // The connection to the API server stayed broken through the
                    // retries (phone locked or offline): every later file would
                    // fail the same way. Stop the job with the reason; the next
                    // run continues where this one stopped.
                    if is_connection_interrupted(&e) {
                        return Err(e);
                    }

                    // Continue to the next file instead of aborting the job
                    file_failed = true;
                    break;
                }
            }
        }

        if !file_failed && file_timings.is_none() {
            error!(
                job_file_id = %job_file_id,
                elapsed_ms = duration_millis(file_started.elapsed()),
                "File backup ended without completing"
            );
            mark_job_file_failed(
                env,
                &retry,
                CompleteBackupJobFileRequest {
                    id: job_file_id,
                    uploaded_size: file_uploaded_bytes as i64,
                    deduplicated_size: file_deduplicated_bytes as i64,
                    total_chunks: total_chunks as i32,
                    deduplicated_chunks: file_deduplicated_chunks,
                    status: "failed".to_string(),
                    error_message: Some(FILE_BACKUP_INCOMPLETE_MESSAGE.to_string()),
                },
            )
            .await;
            let _ = tx
                .send(BackupResult::FileFailed {
                    file_path: candidate.path.clone(),
                    reason: FILE_BACKUP_INCOMPLETE_MESSAGE.to_string(),
                })
                .await;
            file_failed = true;
        }

        if file_failed {
            failed_files += 1;
            // The next file gets a freshly built adapter, as every file did
            // before adapters were shared: a revoked refresh token then still
            // surfaces as `AuthTokenExpired` (job fails, storage marked for
            // reauth), and a broken connection or token is not reused.
            shared_storage = None;
            continue;
        }

        // Complete the job file as succeeded: an absolute update, safe to
        // repeat. A final failure is logged and the file still counts as backed
        // up (its version is complete on the server), as before.
        let completed_request = CompleteBackupJobFileRequest {
            id: job_file_id,
            uploaded_size: file_uploaded_bytes as i64,
            deduplicated_size: file_deduplicated_bytes as i64,
            total_chunks: total_chunks as i32,
            deduplicated_chunks: file_deduplicated_chunks,
            status: "completed".to_string(),
            error_message: None,
        };
        if let Err(api_err) = retry
            .call("complete_job_file", RepeatSafety::Repeatable, || {
                env.backup_job_api()
                    .complete_job_file(completed_request.clone())
            })
            .await
        {
            error!(job_file_id = %job_file_id, error = %api_err, "Failed to mark job file as completed");
        }

        // Mark the file as backed up in the local SQLite index so it won't be
        // picked as a candidate again on the next backup run. `version_info` is
        // guaranteed Some here: `backup_file` always sends `VersionCreated` as its
        // first event before any `Chunk`/error, and this point is only reached
        // when the stream ran to completion without taking the `Err` branch above.
        let Some((file_version_id, version)) = version_info else {
            error!(
                "Backup stream completed without a VersionCreated event — treating file as failed"
            );
            failed_files += 1;
            continue;
        };

        if let Err(e) = env
            .local_index()
            .mark_backed_up(config_id, &candidate.path, version as i32, file_version_id)
            .await
        {
            error!(error = %e, "Failed to mark file as backed up in local index");
        }

        log_file_backed_up(&FileBackedUpLog {
            job_file_id,
            version,
            file_size,
            chunks: total_chunks,
            uploaded_bytes: file_uploaded_bytes,
            deduplicated_chunks: file_deduplicated_chunks,
            elapsed: file_started.elapsed(),
            adapter: adapter_elapsed,
            job_file: job_file_elapsed,
            steps: file_timings.unwrap_or_default(),
        });

        completed_files += 1;
        completed_bytes += bytes_uploaded;
        total_uploaded_bytes += file_uploaded_bytes;
        total_deduplicated_bytes += file_deduplicated_bytes;

        let _ = tx
            .send(BackupResult::FileCompleted {
                file_path: candidate.path.clone(),
                total_chunks,
                uploaded_bytes: file_uploaded_bytes,
                deduplicated_bytes: file_deduplicated_bytes,
            })
            .await;
    }

    // Complete the backup job
    let (status, error_message) = if failed_files > 0 {
        (
            "completed_with_errors".to_string(),
            Some(format!("{failed_files} file(s) failed during backup")),
        )
    } else {
        ("completed".to_string(), None)
    };

    // Totals are recomputed by the server: safe to repeat.
    let complete_request = CompleteBackupJobRequest {
        id: job_id,
        status,
        error_message,
    };
    if let Err(api_err) = retry
        .call("complete_job", RepeatSafety::Repeatable, || {
            env.backup_job_api().complete_job(complete_request.clone())
        })
        .await
    {
        error!(job_id = %job_id, error = %api_err, "Failed to mark backup job as completed");
    }

    let _ = tx
        .send(BackupResult::Completed {
            total_files: completed_files,
            total_bytes: completed_bytes,
            uploaded_bytes: total_uploaded_bytes,
            deduplicated_bytes: total_deduplicated_bytes,
        })
        .await;

    let cleanup = run_local_cleanup(
        &cleanup_type,
        config_id,
        job_id,
        env.local_index(),
        env.backup_job_api(),
        derived_keys,
    )
    .await;

    let _ = tx
        .send(BackupResult::CleanupCompleted {
            files_deleted: cleanup.files_deleted,
            bytes_freed: cleanup.bytes_freed,
        })
        .await;

    Ok(())
}

/// Everything the one INFO line per backed-up file reports.
struct FileBackedUpLog {
    job_file_id: Uuid,
    version: u32,
    /// Plaintext size of the file.
    file_size: u64,
    chunks: u32,
    /// Bytes written to storage (compressed and encrypted); 0 for deduplicated chunks.
    uploaded_bytes: u64,
    deduplicated_chunks: i32,
    /// The whole file: job file, storage adapter, upload, completion, local index.
    elapsed: Duration,
    /// Building the storage adapter (includes an OAuth token refresh).
    adapter: Duration,
    /// Creating the (encrypted) job file entry on the server.
    job_file: Duration,
    /// The steps timed inside `backup_file`.
    steps: FileBackupTimings,
}

/// Writes the single INFO line for a file that was backed up.
///
/// One line per file keeps a long backup session inside the rotated app log,
/// and the step timings show which step is slow without a profiler. No path,
/// file name or storage key: users send this log to support.
fn log_file_backed_up(entry: &FileBackedUpLog) {
    info!(
        job_file_id = %entry.job_file_id,
        version = entry.version,
        file_size = entry.file_size,
        chunks = entry.chunks,
        uploaded_bytes = entry.uploaded_bytes,
        deduplicated_chunks = entry.deduplicated_chunks,
        elapsed_ms = duration_millis(entry.elapsed),
        adapter_ms = duration_millis(entry.adapter),
        job_file_ms = duration_millis(entry.job_file),
        version_ms = duration_millis(entry.steps.version),
        upload_ms = duration_millis(entry.steps.upload),
        register_ms = duration_millis(entry.steps.register),
        "File backed up"
    );
}

/// Ends a backup job the user cancelled: stores it as `failed` with
/// [`BACKUP_CANCELLED_MESSAGE`] (there is no `cancelled` status; the UI matches the
/// message) and sends the final `Cancelled` event. Local cleanup is skipped: it only
/// runs after a backup that finished.
async fn finish_cancelled_backup<E: BackupEnv>(
    tx: &mpsc::Sender<BackupResult>,
    env: &E,
    job_id: Uuid,
    files_completed: usize,
) {
    info!(job_id = %job_id, files_completed, "Backup cancelled by user");
    if let Err(api_err) = env
        .backup_job_api()
        .complete_job(CompleteBackupJobRequest {
            id: job_id,
            status: "failed".to_string(),
            error_message: Some(BACKUP_CANCELLED_MESSAGE.to_string()),
        })
        .await
    {
        error!(job_id = %job_id, error = %api_err, "Failed to mark cancelled backup job as failed");
    }
    if tx
        .send(BackupResult::Cancelled { files_completed })
        .await
        .is_err()
    {
        warn!(job_id = %job_id, "Backup result channel closed before the cancel was reported");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::{
        auth::*,
        backup_config::*,
        backup_job::*,
        chunk::{CreateChunkRequest, CreateChunkResponse, UpdateChunkStorageMetaRequest},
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
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use crate::adapters::sqlite_local_index::SqliteLocalIndex;
    use crate::model::local_index::LocalIndexEntry;
    use crate::ports::api::{
        ApiClientError, ApiResult, backup_config_api_port::BackupConfigApiPort,
        backup_job_api_port::BackupJobApiPort, chunk_api_port::ChunkApiPort,
        local_device_api_port::LocalDeviceApiPort,
        remote_file_version_api_port::RemoteFileVersionApiPort,
        remote_storage_api_port::RemoteStorageApiPort, user_api_port::UserApiPort,
    };

    // ---------------------------------------------------------------------------
    // Mocks — only the methods `run_backup_job` actually exercises do real work;
    // everything else is `unimplemented!()` per this codebase's mock convention.
    // ---------------------------------------------------------------------------

    #[derive(Clone)]
    struct MockFileVersionApi {
        /// The id/version handed back by the most recent `create()` call, so the
        /// test can assert the local index recorded the *real* server-assigned
        /// values rather than a placeholder.
        last_created: Arc<Mutex<Option<(Uuid, u32)>>>,
        /// When set, `create` checks `base_version` like the server does and
        /// `list_all_versions` answers from it (see [`JobVersionServer`]).
        server: Option<Arc<Mutex<JobVersionServer>>>,
    }

    /// Minimal server-side version state for job-level tests.
    #[derive(Default)]
    struct JobVersionServer {
        /// Real latest version per blind index (what the server's check uses).
        latest: HashMap<Vec<u8>, u32>,
        /// Latest version per blind index that the list endpoint shows; lower than
        /// `latest` models versions that were permanently deleted.
        listed: HashMap<Vec<u8>, u32>,
        list_calls: usize,
    }

    impl MockFileVersionApi {
        fn new() -> Self {
            Self {
                last_created: Arc::new(Mutex::new(None)),
                server: None,
            }
        }
        fn with_server(server: JobVersionServer) -> Self {
            Self {
                last_created: Arc::new(Mutex::new(None)),
                server: Some(Arc::new(Mutex::new(server))),
            }
        }
    }
    #[async_trait]
    impl RemoteFileVersionApiPort for MockFileVersionApi {
        async fn create(
            &self,
            request: CreateFileVersionRequest,
        ) -> ApiResult<CreateFileVersionResponse> {
            if let Some(server) = &self.server {
                let mut server = server.lock().unwrap();
                let current = server.latest.get(&request.name_blind_index).copied();
                if current != request.base_version {
                    return Err(ApiClientError::Api(api_types::error::ApiError::conflict(crate::applications::backup::version_conflict::BASE_VERSION_MISMATCH_MESSAGE)));
                }
                let version = current.map_or(1, |v| v + 1);
                server
                    .latest
                    .insert(request.name_blind_index.clone(), version);
                server
                    .listed
                    .insert(request.name_blind_index.clone(), version);
                let id = Uuid::now_v7();
                *self.last_created.lock().unwrap() = Some((id, version));
                return Ok(CreateFileVersionResponse { id, version });
            }
            let id = Uuid::now_v7();
            let version = request.base_version.map_or(1, |v| v + 1);
            *self.last_created.lock().unwrap() = Some((id, version));
            Ok(CreateFileVersionResponse { id, version })
        }
        async fn update_status(&self, _: UpdateFileVersionStatusRequest) -> ApiResult<()> {
            Ok(())
        }
        async fn list_backed_up_files(
            &self,
            _: ListBackedUpFilesRequest,
        ) -> ApiResult<ListBackedUpFilesResponse> {
            unimplemented!()
        }
        async fn list_all_versions(
            &self,
            _: ListAllVersionsRequest,
        ) -> ApiResult<ListAllVersionsResponse> {
            let Some(server) = &self.server else {
                unimplemented!()
            };
            let mut server = server.lock().unwrap();
            server.list_calls += 1;
            let versions = server
                .listed
                .iter()
                .map(|(blind, version)| RemoteFileVersion {
                    id: Uuid::now_v7(),
                    device_id: Uuid::nil(),
                    encrypted_name: vec![],
                    name_nonce: vec![],
                    name_blind_index: blind.clone(),
                    version: *version,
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
            if self.server.is_none() {
                unimplemented!()
            }
            Ok(ListBinVersionsResponse { files: vec![] })
        }
    }

    /// Accepts every chunk and remembers it, so `backup_file`'s check of a
    /// version's registered chunks sees what was registered.
    ///
    /// `other_data_in_first_version` models a version left by an earlier attempt
    /// with other chunks: slot 0 of the first version seen is refused and listed
    /// with another chunk id. `panic_on_version_read` stops the file task
    /// abruptly, without an error event.
    #[derive(Clone, Default)]
    struct MockChunkApi {
        registered: Arc<Mutex<Vec<CreateChunkRequest>>>,
        other_data_in_first_version: bool,
        first_version: Arc<Mutex<Option<Uuid>>>,
        panic_on_version_read: bool,
    }
    impl MockChunkApi {
        /// Whether `version_id` is the version whose slot 0 holds other data.
        fn holds_other_data(&self, version_id: Uuid) -> bool {
            if !self.other_data_in_first_version {
                return false;
            }
            *self.first_version.lock().unwrap().get_or_insert(version_id) == version_id
        }
    }
    #[async_trait]
    impl ChunkApiPort for MockChunkApi {
        async fn create(&self, request: CreateChunkRequest) -> ApiResult<CreateChunkResponse> {
            if self.holds_other_data(request.remote_file_version_id) {
                return Err(ApiClientError::Api(api_types::error::ApiError::conflict(
                    "chunk_index already registered with a different chunk for this file version",
                )));
            }
            self.registered.lock().unwrap().push(request);
            Ok(CreateChunkResponse {
                id: Uuid::now_v7(),
                existed_in_db: false,
            })
        }
        async fn get_chunks_for_version(
            &self,
            request: GetFileVersionChunksRequest,
        ) -> ApiResult<GetFileVersionChunksResponse> {
            if self.panic_on_version_read {
                panic!("file task stopped abruptly");
            }
            if self.holds_other_data(request.version_id) {
                return Ok(GetFileVersionChunksResponse {
                    chunks: vec![api_types::restore_file_info::RestoreChunkInfo {
                        chunk_id: Uuid::now_v7(),
                        chunk_index: 0,
                        hash: vec![0xEE; 32],
                        size: 3,
                        storage_meta: api_types::chunk::ChunkStorageMeta::ObjectStore(
                            api_types::chunk::ChunkObjectStoreMeta {
                                key: "earlier/attempt".to_string(),
                                hash: hex::encode([0xEE; 32]),
                                encryption: None,
                            },
                        ),
                    }],
                });
            }
            let chunks = self
                .registered
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.remote_file_version_id == request.version_id)
                .map(|c| api_types::restore_file_info::RestoreChunkInfo {
                    chunk_id: Uuid::now_v7(),
                    chunk_index: c.chunk_index,
                    hash: c.hash.clone(),
                    size: c.size as i64,
                    storage_meta: c.storage_meta.clone(),
                })
                .collect();
            Ok(GetFileVersionChunksResponse { chunks })
        }
        async fn update_storage_meta(&self, _: UpdateChunkStorageMetaRequest) -> ApiResult<()> {
            Ok(())
        }
    }

    #[derive(Clone)]
    struct MockBackupJobApi {
        completed_job_files: Arc<Mutex<Vec<CompleteBackupJobFileRequest>>>,
        completed_jobs: Arc<Mutex<Vec<CompleteBackupJobRequest>>>,
    }
    impl MockBackupJobApi {
        fn new() -> Self {
            Self {
                completed_job_files: Arc::new(Mutex::new(vec![])),
                completed_jobs: Arc::new(Mutex::new(vec![])),
            }
        }
    }
    #[async_trait]
    impl BackupJobApiPort for MockBackupJobApi {
        /// Hands out a fresh job id (used by the `start_backup` tests).
        async fn create_job(
            &self,
            _: CreateBackupJobRequest,
        ) -> ApiResult<CreateBackupJobResponse> {
            Ok(CreateBackupJobResponse { id: Uuid::now_v7() })
        }
        async fn create_job_file(
            &self,
            _: CreateBackupJobFileRequest,
        ) -> ApiResult<CreateBackupJobFileResponse> {
            Ok(CreateBackupJobFileResponse { id: Uuid::now_v7() })
        }
        async fn complete_job_file(&self, request: CompleteBackupJobFileRequest) -> ApiResult<()> {
            self.completed_job_files.lock().unwrap().push(request);
            Ok(())
        }
        async fn complete_job(&self, request: CompleteBackupJobRequest) -> ApiResult<()> {
            self.completed_jobs.lock().unwrap().push(request);
            Ok(())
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
    struct TestEnv {
        file_version_api: MockFileVersionApi,
        chunk_api: MockChunkApi,
        backup_job_api: MockBackupJobApi,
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
        type BackupJobApi = MockBackupJobApi;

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
            &self.backup_job_api
        }
    }

    /// Regression test for an incidental bug fixed alongside server-assigned
    /// versioning: `run_backup_job` used to call `mark_backed_up` with a fresh
    /// `Uuid::now_v7()` instead of the real server-assigned `file_version_id`,
    /// which made the local index's `remote_file_id` column meaningless. This
    /// asserts the local index now records the exact `(id, version)` pair the
    /// mock file-version API returned via the `VersionCreated` event.
    #[tokio::test]
    async fn test_run_backup_job_marks_backed_up_with_server_assigned_version_and_id() {
        let storage_dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let file_path = source_dir.path().join("file.txt");
        let data = b"backup job regression test content";
        std::fs::write(&file_path, data).unwrap();
        let path_str = file_path.to_str().unwrap().to_string();

        let config_id = Uuid::now_v7();
        let device_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let user_id = Uuid::now_v7();
        let job_id = Uuid::now_v7();
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();

        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();
        // A pre-existing local index row is required — `mark_backed_up` is an
        // UPDATE, not an upsert, mirroring how a real backup run first records
        // the file via filesystem scan before ever attempting to back it up.
        local_index
            .upsert_file(&LocalIndexEntry {
                backup_config_id: config_id,
                path: path_str.clone(),
                size: data.len() as i64,
                mtime: Utc::now(),
                content_hash: None,
                encrypted_name: vec![1, 2, 3],
                encrypted_name_nonce: vec![4, 5, 6],
                blind_index: vec![7, 8, 9],
                remote_file_id: None,
                last_backed_up_version: None,
                synced_at: None,
            })
            .await
            .unwrap();

        let file_version_api = MockFileVersionApi::new();
        let env = TestEnv {
            file_version_api: file_version_api.clone(),
            chunk_api: MockChunkApi::default(),
            backup_job_api: MockBackupJobApi::new(),
            local_index,
        };

        let candidate = crate::model::backup_candidate::ClientBackupCandidate {
            path: path_str.clone(),
            size: data.len() as i64,
            mtime: Utc::now(),
            base_version: Some(5),
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: vec![7, 8, 9],
            remote_file_id: None,
        };

        let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_str().unwrap().to_string(),
        });

        let (tx, mut rx) = mpsc::channel(32);
        // Drain the progress channel concurrently so `run_backup_job` never
        // blocks on a full buffer.
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });

        let result = run_backup_job(
            &tx,
            &env,
            &dek,
            &derived_keys,
            device_id,
            config_id,
            job_id,
            storage_id,
            user_id,
            vec![candidate],
            storage_config,
            api_types::backup_config::CleanupType::NoCleanup,
            &CancellationToken::new(),
        )
        .await;
        drop(tx);
        drain.await.unwrap();

        assert!(result.is_ok(), "run_backup_job failed: {:?}", result);

        let (expected_id, expected_version) = file_version_api
            .last_created
            .lock()
            .unwrap()
            .expect("MockFileVersionApi::create should have been called");
        assert_eq!(
            expected_version, 6,
            "server-assigned version should be base_version(5) + 1"
        );

        let entry = env
            .local_index
            .get_by_path(config_id, &path_str)
            .await
            .unwrap()
            .expect("local index entry should still exist");
        assert_eq!(
            entry.remote_file_id,
            Some(expected_id),
            "local index must record the real server-assigned file_version_id, not a placeholder"
        );
        assert_eq!(
            entry.last_backed_up_version,
            Some(expected_version as i32),
            "local index must record the real server-assigned version"
        );
        assert!(entry.synced_at.is_some());
    }

    /// The app log keeps a long backup session only if each file writes few
    /// lines. Backing up one file through `run_backup_job` must write exactly
    /// one INFO-or-above line (event or span), `File backed up`, carrying the
    /// file's counters and step timings, and no DEBUG-or-above `Chunk...` line.
    /// No line may contain the file's path or name: users send this log to support.
    #[tokio::test]
    async fn one_backed_up_file_writes_exactly_one_info_line_with_timings() {
        let capture = crate::test_log_capture::LogCapture::default();
        let _guard = capture.install();

        let storage_dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let file_path = source_dir.path().join("private-name.txt");
        let data = b"one info line per file";
        std::fs::write(&file_path, data).unwrap();
        let path_str = file_path.to_str().unwrap().to_string();
        let config_id = Uuid::now_v7();
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();
        local_index
            .upsert_file(&LocalIndexEntry {
                backup_config_id: config_id,
                path: path_str.clone(),
                size: data.len() as i64,
                mtime: Utc::now(),
                content_hash: None,
                encrypted_name: vec![1, 2, 3],
                encrypted_name_nonce: vec![4, 5, 6],
                blind_index: vec![7, 8, 9],
                remote_file_id: None,
                last_backed_up_version: None,
                synced_at: None,
            })
            .await
            .unwrap();
        let env = TestEnv {
            file_version_api: MockFileVersionApi::new(),
            chunk_api: MockChunkApi::default(),
            backup_job_api: MockBackupJobApi::new(),
            local_index,
        };
        let candidate = crate::model::backup_candidate::ClientBackupCandidate {
            path: path_str.clone(),
            size: data.len() as i64,
            mtime: Utc::now(),
            base_version: None,
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: vec![7, 8, 9],
            remote_file_id: None,
        };
        let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_str().unwrap().to_string(),
        });

        let (tx, mut rx) = mpsc::channel(32);
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let result = run_backup_job(
            &tx,
            &env,
            &dek,
            &derived_keys,
            Uuid::now_v7(),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            vec![candidate],
            storage_config,
            api_types::backup_config::CleanupType::NoCleanup,
            &CancellationToken::new(),
        )
        .await;
        drop(tx);
        drain.await.unwrap();
        assert!(result.is_ok(), "run_backup_job failed: {result:?}");

        let lines = capture.core_lines();
        let info_or_above: Vec<_> = lines.iter().filter(|l| l.is_info_or_above()).collect();
        assert_eq!(
            info_or_above.len(),
            1,
            "exactly one INFO-or-above line per file, got {info_or_above:?}"
        );
        let line = info_or_above[0];
        assert_eq!(line.level, tracing::Level::INFO);
        assert_eq!(line.message, "File backed up");
        for field in [
            "version=1",
            &format!("file_size={}", data.len()),
            "chunks=1",
            "uploaded_bytes=",
            "deduplicated_chunks=0",
            "elapsed_ms=",
            "adapter_ms=",
            "job_file_ms=",
            "version_ms=",
            "upload_ms=",
            "register_ms=",
        ] {
            assert!(
                line.fields.contains(field),
                "missing `{field}` in {}",
                line.fields
            );
        }

        let chunk_at_debug: Vec<_> = lines
            .iter()
            .filter(|l| l.is_debug_or_above() && l.message.starts_with("Chunk"))
            .collect();
        assert!(
            chunk_at_debug.is_empty(),
            "chunk lines must be TRACE: {chunk_at_debug:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.level == tracing::Level::TRACE && l.message == "Chunk registered"),
            "sanity: the capture saw the TRACE chunk lines"
        );
        assert!(
            capture
                .lines()
                .iter()
                .all(|l| !l.fields.contains("private-name") && !l.message.contains("private-name")),
            "no line may contain the file name or path"
        );
    }

    /// The local index is behind the server for two files in one job.
    ///
    /// - `a.txt`: the index has no version, the server is at 3. The job adopts 3,
    ///   uploads the file as version 4, and only then records 4 in the index.
    /// - `b.txt`: the index says 1, the server is really at 4 but lists only 2
    ///   (versions 3..4 were permanently deleted). The retry with 2 is refused, so
    ///   the file fails with the clear message and the index keeps saying 1: a file
    ///   is never marked backed up without a new version being uploaded.
    ///
    /// Both conflicts share a single read of the version list, and the job ends
    /// "completed_with_errors" with only `a.txt` counted.
    #[tokio::test]
    async fn job_recovers_files_behind_the_server_and_never_marks_unuploaded_files() {
        let storage_dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let config_id = Uuid::now_v7();
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();

        // (file name, blind index, local base version)
        let files: [(&str, Vec<u8>, Option<u32>); 2] =
            [("a.txt", vec![0xA], None), ("b.txt", vec![0xB], Some(1))];
        let mut candidates = vec![];
        for (name, blind, base) in &files {
            let path = source_dir.path().join(name);
            std::fs::write(&path, format!("content of {name}")).unwrap();
            let path = path.to_str().unwrap().to_string();
            local_index
                .upsert_file(&LocalIndexEntry {
                    backup_config_id: config_id,
                    path: path.clone(),
                    size: 12,
                    mtime: Utc::now(),
                    content_hash: None,
                    encrypted_name: vec![1],
                    encrypted_name_nonce: vec![2],
                    blind_index: blind.clone(),
                    remote_file_id: None,
                    last_backed_up_version: base.map(|v| v as i32),
                    synced_at: None,
                })
                .await
                .unwrap();
            candidates.push(crate::model::backup_candidate::ClientBackupCandidate {
                path,
                size: 12,
                mtime: Utc::now(),
                base_version: *base,
                encrypted_name: vec![1],
                encrypted_name_nonce: vec![2],
                blind_index: blind.clone(),
                remote_file_id: None,
            });
        }

        let server = JobVersionServer {
            latest: HashMap::from([(vec![0xA], 3), (vec![0xB], 4)]),
            listed: HashMap::from([(vec![0xA], 3), (vec![0xB], 2)]),
            list_calls: 0,
        };
        let file_version_api = MockFileVersionApi::with_server(server);
        let backup_job_api = MockBackupJobApi::new();
        let env = TestEnv {
            file_version_api: file_version_api.clone(),
            chunk_api: MockChunkApi::default(),
            backup_job_api: backup_job_api.clone(),
            local_index,
        };

        let (tx, mut rx) = mpsc::channel(64);
        let collected = tokio::spawn(async move {
            let mut events = vec![];
            while let Some(e) = rx.recv().await {
                events.push(e);
            }
            events
        });
        run_backup_job(
            &tx,
            &env,
            &dek,
            &derived_keys,
            Uuid::now_v7(),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            candidates.clone(),
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_str().unwrap().to_string(),
            }),
            api_types::backup_config::CleanupType::NoCleanup,
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        drop(tx);
        let events = collected.await.unwrap();

        // a.txt: uploaded as version 4, recorded only after the upload.
        let a = env
            .local_index
            .get_by_path(config_id, &candidates[0].path)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(a.last_backed_up_version, Some(4));

        // b.txt: failed, index untouched.
        let b = env
            .local_index
            .get_by_path(config_id, &candidates[1].path)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(b.last_backed_up_version, Some(1));
        assert!(b.synced_at.is_none());
        assert!(events.iter().any(|e| matches!(e,
            BackupResult::FileFailed { file_path, reason }
                if *file_path == candidates[1].path
                    && reason.contains(crate::applications::backup::version_conflict::UNRESOLVED_VERSION_CONFLICT_MESSAGE))));

        // One read of the version list for the whole job.
        assert_eq!(
            file_version_api
                .server
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .list_calls,
            1
        );

        // Job file statuses and the job outcome.
        let job_files = backup_job_api.completed_job_files.lock().unwrap();
        let statuses: Vec<&str> = job_files.iter().map(|f| f.status.as_str()).collect();
        assert_eq!(statuses, vec!["completed", "failed"]);
        assert_eq!(
            backup_job_api.completed_jobs.lock().unwrap()[0].status,
            "completed_with_errors"
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { total_files: 1, .. }))
        );
    }

    /// D5: the user presses Cancel while a backup is running.
    ///
    /// Two files are queued. The test plays the UI: as soon as it sees the first
    /// `FileCompleted` it cancels. Expected:
    /// - the event stream ends with `Cancelled { files_completed: 1 }`;
    /// - the job is completed as `failed` with "Cancelled by user" (never left running);
    /// - file 1 stays backed up in the local index, file 2 does not (so the next
    ///   backup picks it up again).
    #[tokio::test]
    async fn backup_cancelled_after_first_file_ends_failed_with_cancelled_message() {
        let storage_dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let config_id = Uuid::now_v7();
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();

        // Two source files, each with the local index row a scan would have created.
        let mut candidates = Vec::new();
        let mut paths = Vec::new();
        for name in ["first.txt", "second.txt"] {
            let path = source_dir.path().join(name);
            let data = format!("content of {name}");
            std::fs::write(&path, &data).unwrap();
            let path_str = path.to_str().unwrap().to_string();
            local_index
                .upsert_file(&LocalIndexEntry {
                    backup_config_id: config_id,
                    path: path_str.clone(),
                    size: data.len() as i64,
                    mtime: Utc::now(),
                    content_hash: None,
                    encrypted_name: vec![1],
                    encrypted_name_nonce: vec![2],
                    blind_index: vec![3],
                    remote_file_id: None,
                    last_backed_up_version: None,
                    synced_at: None,
                })
                .await
                .unwrap();
            candidates.push(crate::model::backup_candidate::ClientBackupCandidate {
                path: path_str.clone(),
                size: data.len() as i64,
                mtime: Utc::now(),
                base_version: None,
                encrypted_name: vec![1],
                encrypted_name_nonce: vec![2],
                blind_index: vec![3],
                remote_file_id: None,
            });
            paths.push(path_str);
        }

        let backup_job_api = MockBackupJobApi::new();
        let env = TestEnv {
            file_version_api: MockFileVersionApi::new(),
            chunk_api: MockChunkApi::default(),
            backup_job_api: backup_job_api.clone(),
            local_index,
        };
        let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_str().unwrap().to_string(),
        });

        // Capacity 1 keeps the engine at most one event ahead of the "UI", so the
        // cancel lands while file 2 is in progress, not after it finished.
        let (tx, mut rx) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let ui_cancel = cancel.clone();
        let ui = async move {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                if matches!(event, BackupResult::FileCompleted { .. }) {
                    ui_cancel.cancel();
                }
                events.push(event);
            }
            events
        };
        let engine = async {
            let result = run_backup_job(
                &tx,
                &env,
                &dek,
                &derived_keys,
                Uuid::now_v7(),
                config_id,
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                candidates,
                storage_config,
                api_types::backup_config::CleanupType::NoCleanup,
                &cancel,
            )
            .await;
            drop(tx);
            result
        };
        let (result, events) = tokio::join!(engine, ui);
        assert!(result.is_ok(), "a cancel is not an error: {result:?}");

        // The last event is the Cancelled terminal event, counting file 1 only.
        assert!(
            matches!(
                events.last(),
                Some(BackupResult::Cancelled { files_completed: 1 })
            ),
            "expected Cancelled {{ files_completed: 1 }} last, got {:?}",
            events.last()
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { .. })),
            "a cancelled backup must not also report Completed"
        );

        // The job is ended exactly once, as failed with the cancel message.
        let jobs = backup_job_api.completed_jobs.lock().unwrap().clone();
        assert_eq!(jobs.len(), 1, "job must be completed exactly once");
        assert_eq!(jobs[0].status, "failed");
        assert_eq!(
            jobs[0].error_message.as_deref(),
            Some(BACKUP_CANCELLED_MESSAGE)
        );

        // File 1 is backed up; file 2 is not, so the next run retries it.
        let first = env
            .local_index
            .get_by_path(config_id, &paths[0])
            .await
            .unwrap()
            .unwrap();
        assert!(first.last_backed_up_version.is_some());
        let second = env
            .local_index
            .get_by_path(config_id, &paths[1])
            .await
            .unwrap()
            .unwrap();
        assert!(second.last_backed_up_version.is_none());
    }

    /// Runs a one-file job for `data` with `chunk_api`; returns the env, the
    /// file's path and the job-file results.
    async fn run_one_file_job(
        data: &[u8],
        chunk_api: MockChunkApi,
    ) -> (
        TestEnv,
        String,
        Vec<CompleteBackupJobFileRequest>,
        tempfile::TempDir,
    ) {
        let storage_dir = tempfile::tempdir().unwrap();
        let source_dir = tempfile::tempdir().unwrap();
        let file_path = source_dir.path().join("file.bin");
        std::fs::write(&file_path, data).unwrap();
        let path = file_path.to_str().unwrap().to_string();
        let config_id = Uuid::from_u128(10);
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();
        let mtime = Utc::now();
        local_index
            .upsert_file(&LocalIndexEntry {
                backup_config_id: config_id,
                path: path.clone(),
                size: data.len() as i64,
                mtime,
                content_hash: None,
                encrypted_name: vec![1, 2, 3],
                encrypted_name_nonce: vec![4, 5, 6],
                blind_index: vec![7, 8, 9],
                remote_file_id: None,
                last_backed_up_version: None,
                synced_at: None,
            })
            .await
            .unwrap();
        let env = TestEnv {
            file_version_api: MockFileVersionApi::new(),
            chunk_api,
            backup_job_api: MockBackupJobApi::new(),
            local_index,
        };
        let candidate = crate::model::backup_candidate::ClientBackupCandidate {
            path: path.clone(),
            size: data.len() as i64,
            mtime,
            base_version: None,
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: vec![7, 8, 9],
            remote_file_id: None,
        };
        let (tx, mut rx) = mpsc::channel(32);
        let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
        run_backup_job(
            &tx,
            &env,
            &dek,
            &derived_keys,
            Uuid::now_v7(),
            config_id,
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            vec![candidate],
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_str().unwrap().to_string(),
            }),
            api_types::backup_config::CleanupType::NoCleanup,
            &CancellationToken::new(),
        )
        .await
        .expect("job runs");
        drop(tx);
        drain.await.unwrap();
        let job_files = env
            .backup_job_api
            .completed_job_files
            .lock()
            .unwrap()
            .clone();
        (env, path, job_files, storage_dir)
    }

    /// The replayed version holds other chunks, so `backup_file` uploads the
    /// file into a new version and sends a second `VersionCreated`. The job
    /// records the second version in the local index, and the job file counts
    /// only that version's chunks.
    #[tokio::test]
    async fn job_records_the_new_version_when_the_file_moves_to_one() {
        let chunk_api = MockChunkApi {
            other_data_in_first_version: true,
            ..MockChunkApi::default()
        };
        let (env, path, job_files, _storage) =
            run_one_file_job(b"file content", chunk_api.clone()).await;

        let (second_id, second_version) = env
            .file_version_api
            .last_created
            .lock()
            .unwrap()
            .expect("created");
        let first = chunk_api
            .first_version
            .lock()
            .unwrap()
            .expect("first version");
        assert_ne!(first, second_id);
        let entry = env
            .local_index
            .get_by_path(Uuid::from_u128(10), &path)
            .await
            .unwrap()
            .expect("entry");
        assert_eq!(entry.remote_file_id, Some(second_id));
        assert_eq!(entry.last_backed_up_version, Some(second_version as i32));
        assert_eq!(job_files.len(), 1);
        assert_eq!(job_files[0].status, "completed");
        assert_eq!(job_files[0].total_chunks, 1, "only the new version's chunk");
    }

    /// A file task that stops without an error and without `Completed` (here a
    /// panic) is a failed file: the job file is failed with a clear message and
    /// the local index does not mark the file backed up.
    #[tokio::test]
    async fn file_stream_ending_without_completed_is_a_failed_file() {
        let chunk_api = MockChunkApi {
            panic_on_version_read: true,
            ..MockChunkApi::default()
        };
        let (env, path, job_files, _storage) = run_one_file_job(b"file content", chunk_api).await;

        assert_eq!(job_files.len(), 1);
        assert_eq!(job_files[0].status, "failed");
        assert_eq!(
            job_files[0].error_message.as_deref(),
            Some(FILE_BACKUP_INCOMPLETE_MESSAGE)
        );
        let entry = env
            .local_index
            .get_by_path(Uuid::from_u128(10), &path)
            .await
            .unwrap()
            .expect("entry");
        assert!(entry.last_backed_up_version.is_none());
        assert!(entry.synced_at.is_none());
    }

    // -----------------------------------------------------------------------
    // One storage adapter per job, measured against a fake Google Drive.
    // -----------------------------------------------------------------------

    use crate::adapters::fake_google_drive::FakeGoogleDrive;
    use crate::adapters::oauth_access_token::{Clock, system_clock};
    use api_types::remote_storage::GoogleDriveCredentials;

    /// `n` small source files with distinct content (no dedup between them),
    /// each with the local index row a scan would have created.
    struct JobFixture {
        env: TestEnv,
        candidates: Vec<crate::model::backup_candidate::ClientBackupCandidate>,
        paths: Vec<String>,
        config_id: Uuid,
        _source_dir: tempfile::TempDir,
    }

    async fn job_fixture(n: usize) -> JobFixture {
        let source_dir = tempfile::tempdir().unwrap();
        let config_id = Uuid::now_v7();
        let local_index = SqliteLocalIndex::open_in_memory().await.unwrap();
        let mut candidates = Vec::new();
        let mut paths = Vec::new();
        for i in 0..n {
            let path = source_dir.path().join(format!("file-{i}.txt"));
            let data = format!("distinct content of file number {i}");
            std::fs::write(&path, &data).unwrap();
            let path_str = path.to_str().unwrap().to_string();
            local_index
                .upsert_file(&LocalIndexEntry {
                    backup_config_id: config_id,
                    path: path_str.clone(),
                    size: data.len() as i64,
                    mtime: Utc::now(),
                    content_hash: None,
                    encrypted_name: vec![1],
                    encrypted_name_nonce: vec![2],
                    blind_index: vec![3],
                    remote_file_id: None,
                    last_backed_up_version: None,
                    synced_at: None,
                })
                .await
                .unwrap();
            candidates.push(crate::model::backup_candidate::ClientBackupCandidate {
                path: path_str.clone(),
                size: data.len() as i64,
                mtime: Utc::now(),
                base_version: None,
                encrypted_name: vec![1],
                encrypted_name_nonce: vec![2],
                blind_index: vec![3],
                remote_file_id: None,
            });
            paths.push(path_str);
        }
        JobFixture {
            env: TestEnv {
                file_version_api: MockFileVersionApi::new(),
                chunk_api: MockChunkApi::default(),
                backup_job_api: MockBackupJobApi::new(),
                local_index,
            },
            candidates,
            paths,
            config_id,
            _source_dir: source_dir,
        }
    }

    /// Fake Google Drive credentials (no real secret: the fake accepts anything).
    fn fake_drive_creds() -> GoogleDriveCredentials {
        GoogleDriveCredentials {
            client_id: "fake-client".to_string(),
            client_secret: None,
            refresh_token: "fake-refresh".to_string(),
            root_folder_id: "root".to_string(),
            google_user_id: None,
            google_user_email: None,
        }
    }

    /// Runs the real job loop over `fixture`'s files, uploading to `fake` through
    /// real `GoogleDriveStorageAdaptor`s. Returns the job result and all events.
    async fn run_drive_job(
        fixture: &JobFixture,
        fake: &FakeGoogleDrive,
        cancel: &CancellationToken,
    ) -> (AppResult<()>, Vec<BackupResult>) {
        run_drive_job_with_clock(fixture, fake, cancel, system_clock()).await
    }

    /// [`run_drive_job`] with the clock the adaptor uses for token expiry.
    async fn run_drive_job_with_clock(
        fixture: &JobFixture,
        fake: &FakeGoogleDrive,
        cancel: &CancellationToken,
        clock: Clock,
    ) -> (AppResult<()>, Vec<BackupResult>) {
        let endpoints = fake.endpoints();
        let storage_id = Uuid::now_v7();
        let build = || -> BoxFuture<'_, AppResult<SharedStorage>> {
            let endpoints = endpoints.clone();
            let clock = clock.clone();
            Box::pin(async move {
                let adaptor = GoogleDriveStorageAdaptor::new_with_clock(
                    fake_drive_creds(),
                    storage_id,
                    endpoints,
                    clock,
                )
                .await?;
                Ok(Arc::new(adaptor) as SharedStorage)
            })
        };
        run_job_with_builder(fixture, storage_id, &build, cancel).await
    }

    /// Runs the real job loop over `fixture`'s files for storage `storage_id`,
    /// with storage adapters from `build`. Returns the job result and all events.
    async fn run_job_with_builder(
        fixture: &JobFixture,
        storage_id: Uuid,
        build: &StorageBuilder<'_>,
        cancel: &CancellationToken,
    ) -> (AppResult<()>, Vec<BackupResult>) {
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let (tx, mut rx) = mpsc::channel(32);
        let drain = tokio::spawn(async move {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                events.push(event);
            }
            events
        });
        let result = run_backup_job_with_storage(
            &tx,
            &fixture.env,
            &dek,
            &derived_keys,
            Uuid::now_v7(),
            fixture.config_id,
            Uuid::now_v7(),
            storage_id,
            Uuid::now_v7(),
            fixture.candidates.clone(),
            build,
            &[Duration::from_millis(10), Duration::from_millis(10)],
            api_types::backup_config::CleanupType::NoCleanup,
            cancel,
        )
        .await;
        drop(tx);
        (result, drain.await.unwrap())
    }

    /// Prints what the fake provider saw (read with `--nocapture`).
    fn print_counts(label: &str, files: usize, fake: &FakeGoogleDrive) {
        fake.with_state(|s| {
            eprintln!(
                "{label}: files={files} connections={} token_requests={} folder_searches={} folder_creates={} file_searches={} uploads={} unauthorized={}",
                s.connections,
                s.token_requests,
                s.folder_searches,
                s.folder_creates,
                s.file_searches,
                s.uploads,
                s.unauthorized
            );
        });
    }

    /// Job files the fake job API was told about, by status.
    fn job_file_statuses(env: &TestEnv) -> Vec<String> {
        env.backup_job_api
            .completed_job_files
            .lock()
            .unwrap()
            .iter()
            .map(|f| f.status.clone())
            .collect()
    }

    /// PERF-1 measurement and regression test. Backs up 20 small files to the fake
    /// Drive through the real job loop. Before adapters were shared per job the
    /// provider saw, for 20 files: 20 connections, 20 token requests, 40 folder
    /// searches (2 per file). Now: one connection, one token request and one
    /// lookup per folder for the whole job. The per-file requests that remain
    /// are the real work: an `exists` search and an upload (search + create).
    #[tokio::test]
    async fn drive_job_builds_one_adapter_and_refreshes_the_token_once() {
        const FILES: usize = 20;
        let fake = FakeGoogleDrive::start().await;
        let fixture = job_fixture(FILES).await;
        let (result, events) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        assert!(result.is_ok(), "job failed: {result:?}");
        print_counts("drive job", FILES, &fake);
        fake.with_state(|s| {
            assert_eq!(
                s.token_requests, 1,
                "one token refresh per job, not per file"
            );
            assert_eq!(
                s.connections, 1,
                "one HTTP connection pool reused for the job"
            );
            assert_eq!(
                s.folder_searches, 2,
                "app folder and user folder, once each"
            );
            assert_eq!(
                s.folder_creates, 2,
                "the fake starts empty: both are created"
            );
            assert_eq!(
                s.file_searches,
                2 * FILES,
                "exists check + pre-upload search"
            );
            assert_eq!(s.uploads, FILES);
            assert_eq!(s.unauthorized, 0);
        });
        assert!(events.iter().any(|e| matches!(
            e,
            BackupResult::Completed { total_files, .. } if *total_files == FILES
        )));
        assert_eq!(job_file_statuses(&fixture.env), vec!["completed"; FILES]);
        for path in &fixture.paths {
            let entry = fixture
                .env
                .local_index
                .get_by_path(fixture.config_id, path)
                .await
                .unwrap()
                .unwrap();
            assert!(entry.last_backed_up_version.is_some());
        }
    }

    /// The token endpoint answers 500 twice when the job starts: the adapter build
    /// is retried after a short wait and the job then completes normally.
    #[tokio::test]
    async fn job_start_retries_a_failed_adapter_build() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.fail_token_requests = 2);
        let fixture = job_fixture(3).await;
        let (result, _) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        assert!(result.is_ok(), "job failed: {result:?}");
        fake.with_state(|s| assert_eq!(s.token_requests, 3, "2 failures, then success"));
        assert_eq!(job_file_statuses(&fixture.env), vec!["completed"; 3]);
    }

    /// The token endpoint keeps answering 500: after the retries the job fails
    /// with Google's readable error, and no job file was ever created, so none is
    /// left in 'uploading' (the job itself is marked failed by `run_backup`).
    #[tokio::test]
    async fn job_start_fails_cleanly_when_the_adapter_never_builds() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.fail_token_requests = usize::MAX);
        let fixture = job_fixture(3).await;
        let (result, events) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        let err = result.expect_err("job must fail");
        assert!(
            err.to_string()
                .contains("Google Drive is temporarily unavailable"),
            "unexpected error: {err}"
        );
        fake.with_state(|s| assert_eq!(s.token_requests, 3, "3 attempts in total"));
        assert!(job_file_statuses(&fixture.env).is_empty());
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, BackupResult::FileStarted { .. })),
            "no file is started without a storage adapter"
        );
    }

    /// A revoked refresh token at job start is not retried: it fails at once with
    /// `AuthTokenExpired` so `start_backup` marks the storage for reauth.
    #[tokio::test]
    async fn job_start_with_a_revoked_refresh_token_fails_with_auth_token_expired() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.reject_refresh_token = true);
        let fixture = job_fixture(2).await;
        let (result, _) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        assert!(matches!(result, Err(AppError::AuthTokenExpired { .. })));
        fake.with_state(|s| assert_eq!(s.token_requests, 1, "no retry for a revoked token"));
        assert!(job_file_statuses(&fixture.env).is_empty());
    }

    /// Cancel pressed while the job waits to retry the adapter build: the wait
    /// stops at once (the production wait is seconds; this one is a minute, so a
    /// slow stop would time the test out), the job ends as cancelled.
    #[tokio::test]
    async fn cancel_during_the_adapter_build_backoff_stops_promptly() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.fail_token_requests = usize::MAX);
        let fixture = job_fixture(2).await;
        let endpoints = fake.endpoints();
        let build = || -> BoxFuture<'_, AppResult<SharedStorage>> {
            let endpoints = endpoints.clone();
            Box::pin(async move {
                let adaptor = GoogleDriveStorageAdaptor::new_with_endpoints(
                    fake_drive_creds(),
                    Uuid::now_v7(),
                    endpoints,
                )
                .await?;
                Ok(Arc::new(adaptor) as SharedStorage)
            })
        };
        let cancel = CancellationToken::new();
        let canceller = cancel.clone();
        let state = fake.state.clone();
        // Cancel as soon as the first build attempt has failed.
        tokio::spawn(async move {
            while state.lock().unwrap().token_requests == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            canceller.cancel();
        });
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let (tx, mut rx) = mpsc::channel(32);
        let drain = tokio::spawn(async move {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                events.push(event);
            }
            events
        });
        let started = Instant::now();
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            run_backup_job_with_storage(
                &tx,
                &fixture.env,
                &dek,
                &derived_keys,
                Uuid::now_v7(),
                fixture.config_id,
                Uuid::now_v7(),
                Uuid::now_v7(),
                Uuid::now_v7(),
                fixture.candidates.clone(),
                &build,
                &[Duration::from_secs(60), Duration::from_secs(60)],
                api_types::backup_config::CleanupType::NoCleanup,
                &cancel,
            ),
        )
        .await
        .expect("cancel must stop the backoff wait promptly");
        drop(tx);
        let events = drain.await.unwrap();
        assert!(result.is_ok(), "a cancel is not an error: {result:?}");
        assert!(started.elapsed() < Duration::from_secs(10));
        assert!(matches!(
            events.last(),
            Some(BackupResult::Cancelled { files_completed: 0 })
        ));
        let jobs = fixture
            .env
            .backup_job_api
            .completed_jobs
            .lock()
            .unwrap()
            .clone();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "failed");
        assert_eq!(
            jobs[0].error_message.as_deref(),
            Some(BACKUP_CANCELLED_MESSAGE)
        );
        assert!(job_file_statuses(&fixture.env).is_empty());
        fake.with_state(|s| assert_eq!(s.token_requests, 1, "no attempt after the cancel"));
    }

    /// The user revokes CloudLess's Google access in the middle of a job. The
    /// current access token stops working (401) and the refresh is refused: that
    /// file fails, the next file gets a fresh adapter (as before adapters were
    /// shared), whose build reports `AuthTokenExpired`, so the job fails and the
    /// storage gets marked for reauth exactly as before. Every job file created
    /// is completed (none left in 'uploading').
    #[tokio::test]
    async fn access_revoked_mid_job_still_fails_the_job_with_auth_token_expired() {
        let fake = FakeGoogleDrive::start().await;
        let fixture = job_fixture(4).await;
        // File 1 takes 2 folder searches + 2 folder creates + 2 file searches +
        // 1 upload = 7 Drive requests; request 8 (file 2's first) gets a 401.
        // Every refresh after the job's first token is refused (access revoked).
        fake.with_state(|s| {
            s.revoke_tokens_after_drive_requests = Some(7);
            s.max_tokens_issued = Some(1);
        });
        let (result, events) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        assert!(
            matches!(result, Err(AppError::AuthTokenExpired { .. })),
            "expected AuthTokenExpired, got {result:?}"
        );
        // File 1 completed; file 2 failed on the refused refresh; file 3's fresh
        // adapter build failed -> its job file is failed and the job stops.
        assert_eq!(
            job_file_statuses(&fixture.env),
            vec!["completed", "failed", "failed"]
        );
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackupResult::FileFailed { .. }))
        );
    }

    // -----------------------------------------------------------------------
    // S3 keys rejected vs. S3 policy denial, through the real job loop.
    // -----------------------------------------------------------------------

    use crate::adapters::fake_s3_denial::{DenyingS3, adaptor_for, start_denying_s3};

    /// Records `update_status` calls; every other method is unused here.
    #[derive(Default)]
    struct RecordingRemoteStorageApi {
        status_updates: Mutex<Vec<UpdateRemoteStorageStatusRequest>>,
    }

    #[async_trait]
    impl RemoteStorageApiPort for RecordingRemoteStorageApi {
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
            request: UpdateRemoteStorageStatusRequest,
        ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
            self.status_updates.lock().unwrap().push(request);
            Ok(UpdateRemoteStorageStatusResponse { success: true })
        }
        async fn reauth(
            &self,
            _: ReauthRemoteStorageRequest,
        ) -> ApiResult<ReauthRemoteStorageResponse> {
            unimplemented!()
        }
    }

    /// Runs the real job loop over `fixture` against the S3 stub, with adaptors
    /// bound to `storage_id` exactly as `build_storage_adapter` binds them, then
    /// applies `start_backup`'s failure handling (`mark_storage_for_reconnect`)
    /// to the job result. Returns the result, the events and the status updates
    /// the remote storage API received.
    async fn run_s3_job(
        fixture: &JobFixture,
        stub: &DenyingS3,
        storage_id: Uuid,
    ) -> (
        AppResult<()>,
        Vec<BackupResult>,
        Vec<UpdateRemoteStorageStatusRequest>,
    ) {
        let endpoint = stub.endpoint.clone();
        let build = || -> BoxFuture<'_, AppResult<SharedStorage>> {
            let endpoint = endpoint.clone();
            Box::pin(async move {
                Ok(Arc::new(adaptor_for(&endpoint).with_storage_id(storage_id)) as SharedStorage)
            })
        };
        let (result, events) =
            run_job_with_builder(fixture, storage_id, &build, &CancellationToken::new()).await;
        let api = RecordingRemoteStorageApi::default();
        if let Err(reason) = &result {
            mark_storage_for_reconnect(&api, reason).await;
        }
        let updates = api.status_updates.into_inner().unwrap();
        (result, events, updates)
    }

    /// S3 keys deleted, deactivated or with a rotated secret mid-job: file 1 is
    /// uploaded (HEAD 404 + PUT), then S3 answers `InvalidAccessKeyId`. The file
    /// that hits it fails, the job stops there instead of failing every remaining
    /// file one by one, and the storage is marked `AuthTokenExpired`: the
    /// existing reconnect flow (red card + S3 reconnect form in Settings) takes
    /// over. File 1 stays backed up.
    #[tokio::test]
    async fn s3_keys_rejected_mid_job_fail_the_job_and_mark_the_storage_for_reconnect() {
        let stub = start_denying_s3("InvalidAccessKeyId", 2).await;
        let fixture = job_fixture(4).await;
        let storage_id = Uuid::now_v7();

        let (result, events, updates) = run_s3_job(&fixture, &stub, storage_id).await;

        assert!(
            matches!(result, Err(AppError::AuthTokenExpired { storage_id: id }) if id == storage_id),
            "expected AuthTokenExpired for this storage, got {result:?}"
        );
        assert_eq!(updates.len(), 1, "storage marked exactly once");
        assert_eq!(updates[0].id, storage_id);
        assert_eq!(updates[0].status, RemoteStorageStatus::AuthTokenExpired);
        // File 1 completed, file 2 failed on the rejected keys, files 3-4 never
        // started (no job files left 'uploading', no pointless requests).
        assert_eq!(job_file_statuses(&fixture.env), vec!["completed", "failed"]);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, BackupResult::FileStarted { .. }))
                .count(),
            2
        );
        // File 1: HEAD + PUT. File 2: HEAD (403, no body) + the ranged GET that
        // reads the code. Nothing after that.
        assert_eq!(stub.methods(), ["HEAD", "PUT", "HEAD", "GET"]);
        let entry = fixture
            .env
            .local_index
            .get_by_path(fixture.config_id, &fixture.paths[0])
            .await
            .unwrap()
            .expect("entry");
        assert!(
            entry.last_backed_up_version.is_some(),
            "file 1 stays backed up"
        );
    }

    /// Wrong secret from the very first request (`SignatureDoesNotMatch`): the
    /// first file fails, the job stops and the storage is marked for reconnect.
    #[tokio::test]
    async fn s3_signature_mismatch_from_the_start_marks_the_storage_for_reconnect() {
        let stub = start_denying_s3("SignatureDoesNotMatch", 0).await;
        let fixture = job_fixture(3).await;
        let storage_id = Uuid::now_v7();

        let (result, _, updates) = run_s3_job(&fixture, &stub, storage_id).await;

        assert!(matches!(result, Err(AppError::AuthTokenExpired { .. })));
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].id, storage_id);
        assert_eq!(job_file_statuses(&fixture.env), vec!["failed"]);
    }

    /// A policy denial (`AccessDenied`) with valid keys, e.g. a bucket policy or
    /// a KMS key policy, is NOT a reconnect: new keys would not fix it. Every
    /// file still fails loudly with the error, the job ends
    /// `completed_with_errors` as for any other per-file failure, and the
    /// storage status is left alone (no `update_status` call).
    #[tokio::test]
    async fn s3_access_denied_fails_the_files_but_never_marks_the_storage() {
        let stub = start_denying_s3("AccessDenied", 2).await;
        let fixture = job_fixture(3).await;
        let storage_id = Uuid::now_v7();

        let (result, events, updates) = run_s3_job(&fixture, &stub, storage_id).await;

        assert!(
            result.is_ok(),
            "per-file failures, not a job error: {result:?}"
        );
        assert!(
            updates.is_empty(),
            "storage must not be marked: {updates:?}"
        );
        assert_eq!(
            job_file_statuses(&fixture.env),
            vec!["completed", "failed", "failed"]
        );
        let jobs = fixture
            .env
            .backup_job_api
            .completed_jobs
            .lock()
            .unwrap()
            .clone();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "completed_with_errors");
        let reasons: Vec<&String> = events
            .iter()
            .filter_map(|e| match e {
                BackupResult::FileFailed { reason, .. } => Some(reason),
                _ => None,
            })
            .collect();
        assert_eq!(reasons.len(), 2);
        assert!(
            reasons.iter().all(|r| r.contains("unexpected s3 error")),
            "{reasons:?}"
        );
    }

    /// `mark_storage_for_reconnect` marks only on `AuthTokenExpired`, with that
    /// error's storage id; `Internal` (S3 policy denial), `PermissionDenied`
    /// and `Network` errors leave the status alone.
    #[tokio::test]
    async fn mark_storage_for_reconnect_only_marks_auth_token_expired() {
        let api = RecordingRemoteStorageApi::default();
        for reason in [
            AppError::Internal {
                message: "unexpected s3 error".into(),
                source: None,
            },
            AppError::PermissionDenied {
                message: "s3 rejected the access keys (InvalidAccessKeyId)".into(),
                source: None,
            },
            AppError::Network {
                message: "temporary s3 network failure".into(),
                source: None,
            },
        ] {
            mark_storage_for_reconnect(&api, &reason).await;
        }
        assert!(api.status_updates.lock().unwrap().is_empty());

        let storage_id = Uuid::now_v7();
        mark_storage_for_reconnect(&api, &AppError::AuthTokenExpired { storage_id }).await;
        let updates = api.status_updates.lock().unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!(updates[0].id, storage_id);
        assert_eq!(updates[0].status, RemoteStorageStatus::AuthTokenExpired);
    }

    /// A job that runs longer than the access token lives (about one hour). The
    /// clock jumps one hour ahead after the 10th upload: the next request finds
    /// the token about to expire, refreshes it once, and the job completes.
    /// No 401 is needed: the refresh happens before the token runs out.
    #[tokio::test]
    async fn token_expiring_mid_job_is_refreshed_once_and_the_job_completes() {
        const FILES: usize = 20;
        let fake = FakeGoogleDrive::start().await;
        let fixture = job_fixture(FILES).await;
        let base = Instant::now();
        let state = fake.state.clone();
        let clock: Clock = Arc::new(move || {
            if state.lock().unwrap().uploads >= 10 {
                base + Duration::from_secs(3600)
            } else {
                base
            }
        });
        let (result, _) =
            run_drive_job_with_clock(&fixture, &fake, &CancellationToken::new(), clock).await;
        assert!(result.is_ok(), "job failed: {result:?}");
        print_counts("token expiry mid-job", FILES, &fake);
        fake.with_state(|s| {
            assert_eq!(
                s.token_requests, 2,
                "the job's token plus one refresh at expiry"
            );
            assert_eq!(s.unauthorized, 0, "refreshed before it expired");
            assert_eq!(s.uploads, FILES);
        });
        assert_eq!(job_file_statuses(&fixture.env), vec!["completed"; FILES]);
    }

    /// Google rejects the access token in the middle of the job (401, e.g. the
    /// token was invalidated early). The request that got the 401 refreshes the
    /// token once and is retried; no file fails and the job completes.
    #[tokio::test]
    async fn a_401_mid_job_refreshes_once_and_retries_the_request() {
        const FILES: usize = 10;
        let fake = FakeGoogleDrive::start().await;
        let fixture = job_fixture(FILES).await;
        // Well into the job (file 1 uses 7 Drive requests, later files 3 each).
        fake.with_state(|s| s.revoke_tokens_after_drive_requests = Some(20));
        let (result, _) = run_drive_job(&fixture, &fake, &CancellationToken::new()).await;
        assert!(result.is_ok(), "job failed: {result:?}");
        print_counts("401 mid-job", FILES, &fake);
        fake.with_state(|s| {
            assert_eq!(s.unauthorized, 1);
            assert_eq!(
                s.token_requests, 2,
                "the job's token plus one refresh on the 401"
            );
            assert_eq!(s.uploads, FILES);
        });
        assert_eq!(job_file_statuses(&fixture.env), vec!["completed"; FILES]);
    }

    // ── Source folder that can't be read (SCAN-1) ─────────────────────────────
    //
    // A missing or unreadable source folder used to scan as empty, wipe the
    // folder's local index and end `Completed`, shown as "All files are up to
    // date". These tests drive `start_backup` end to end (config fetch, scan,
    // candidates, job) against mocks and a local-filesystem storage.

    /// Config API that serves one backup config, encrypted like the server has it.
    #[derive(Clone)]
    struct FixedBackupConfigApi {
        config: BackupConfig,
    }
    #[async_trait]
    impl BackupConfigApiPort for FixedBackupConfigApi {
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
            Ok(GetBackupConfigResponse {
                config: self.config.clone(),
            })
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

    /// Storage API that serves one storage, its config encrypted with the DEK.
    #[derive(Clone)]
    struct FixedRemoteStorageApi {
        storage: RemoteStorageEntity,
    }
    #[async_trait]
    impl RemoteStorageApiPort for FixedRemoteStorageApi {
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
            Ok(GetRemoteStorageResponse {
                storage: self.storage.clone(),
            })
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

    /// `TestEnv` plus a fixed backup config and storage, so `start_backup` can
    /// run from the very start.
    #[derive(Clone)]
    struct RunEnv {
        inner: TestEnv,
        config_api: FixedBackupConfigApi,
        storage_api: FixedRemoteStorageApi,
    }

    impl BackupEnv for RunEnv {
        type UserApi = StubUserApi;
        type BackupConfigApi = FixedBackupConfigApi;
        type LocalIndex = SqliteLocalIndex;
        type LocalDeviceApi = StubLocalDeviceApi;
        type RemoteStorageApi = FixedRemoteStorageApi;
        type RemoteFileVersionApi = MockFileVersionApi;
        type ChunkApi = MockChunkApi;
        type BackupJobApi = MockBackupJobApi;

        fn clone_env(&self) -> Self {
            self.clone()
        }
        fn user_api(&self) -> &Self::UserApi {
            &StubUserApi
        }
        fn backup_config_api(&self) -> &Self::BackupConfigApi {
            &self.config_api
        }
        fn local_index(&self) -> &Self::LocalIndex {
            &self.inner.local_index
        }
        fn local_device_api(&self) -> &Self::LocalDeviceApi {
            &StubLocalDeviceApi
        }
        fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
            &self.storage_api
        }
        fn remote_file_version_api(&self) -> &Self::RemoteFileVersionApi {
            &self.inner.file_version_api
        }
        fn chunk_api(&self) -> &Self::ChunkApi {
            &self.inner.chunk_api
        }
        fn backup_job_api(&self) -> &Self::BackupJobApi {
            &self.inner.backup_job_api
        }
    }

    /// Everything one `start_backup` run needs; the temp dirs live as long as it.
    struct RunFixture {
        env: RunEnv,
        dek: Dek,
        derived_keys: DerivedKeys,
        config_id: Uuid,
        _storage_dir: tempfile::TempDir,
    }

    /// Builds a run of the folder `source_directory` (which need not exist)
    /// backed up to a fresh local-filesystem storage.
    async fn run_fixture(source_directory: &str) -> RunFixture {
        let dek = Dek::generate().unwrap();
        let derived_keys = DerivedKeys::derive(&dek).unwrap();
        let config_id = Uuid::now_v7();
        let storage_id = Uuid::now_v7();
        let user_id = Uuid::now_v7();
        let storage_dir = tempfile::tempdir().unwrap();

        let source = crate::domain::metadata_crypto::encrypt_file_path(
            source_directory,
            &derived_keys.metadata_key,
            &derived_keys.index_key,
        )
        .unwrap();
        let config = BackupConfig {
            id: config_id,
            user_id,
            storage_id,
            local_device_id: Uuid::now_v7(),
            encrypted_source_dir: source.encrypted_name,
            source_dir_nonce: source.nonce,
            source_dir_blind_index: source.blind_index,
            created_at: None,
            cleanup_type: CleanupType::NoCleanup,
            encrypted_exclusion_config: None,
            exclusion_config_nonce: None,
        };

        let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_str().unwrap().to_string(),
        });
        let encrypted = AesGcmEncryptor::new(&dek)
            .unwrap()
            .encrypt(&serde_json::to_vec(&storage_config).unwrap())
            .unwrap();
        let storage = RemoteStorageEntity {
            id: storage_id,
            user_id,
            name: "local".to_string(),
            storage_type: RemoteStorageType::LocalFilesystem,
            config: encrypted.into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };

        RunFixture {
            env: RunEnv {
                inner: TestEnv {
                    file_version_api: MockFileVersionApi::new(),
                    chunk_api: MockChunkApi::default(),
                    backup_job_api: MockBackupJobApi::new(),
                    local_index: SqliteLocalIndex::open_in_memory().await.unwrap(),
                },
                config_api: FixedBackupConfigApi { config },
                storage_api: FixedRemoteStorageApi { storage },
            },
            dek,
            derived_keys,
            config_id,
            _storage_dir: storage_dir,
        }
    }

    /// Runs `start_backup` for the fixture and collects every event it sends.
    async fn run_to_end(f: &RunFixture) -> Vec<BackupResult> {
        let mut rx = start_backup(
            f.env.clone(),
            f.dek.clone(),
            f.derived_keys.clone(),
            Uuid::now_v7(),
            f.config_id,
            CancellationToken::new(),
        );
        let mut events = vec![];
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    }

    /// The `Failed` reason in `events`, if any.
    fn failed_reason(events: &[BackupResult]) -> Option<String> {
        events.iter().find_map(|e| match e {
            BackupResult::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
    }

    /// A seeded index row for `path`, as an earlier scan would have left it.
    fn index_row(config_id: Uuid, path: &str) -> LocalIndexEntry {
        LocalIndexEntry {
            backup_config_id: config_id,
            path: path.to_string(),
            size: 5,
            mtime: Utc::now(),
            content_hash: None,
            encrypted_name: vec![1],
            encrypted_name_nonce: vec![2],
            blind_index: vec![3],
            remote_file_id: None,
            last_backed_up_version: None,
            synced_at: None,
        }
    }

    /// The bug: a folder whose drive is unplugged ended `Completed` ("All files
    /// are up to date") and lost its index. Now the run ends `Failed` with a
    /// plain-words reason (no "Not found:" prefix), never `Completed`, creates
    /// no job, and the index rows from earlier runs are kept.
    #[tokio::test]
    async fn backup_of_missing_folder_fails_and_keeps_index() {
        let parent = tempfile::tempdir().unwrap();
        let missing = parent.path().join("unplugged-drive");
        let missing_str = missing.to_str().unwrap().to_string();
        let f = run_fixture(&missing_str).await;
        let backed_up = format!("{missing_str}/a.txt");
        f.env
            .local_index()
            .upsert_file(&index_row(f.config_id, &backed_up))
            .await
            .unwrap();

        let events = run_to_end(&f).await;

        let reason = failed_reason(&events).expect("a missing folder must fail the backup");
        assert!(
            reason.starts_with(SOURCE_FOLDER_UNREADABLE_MESSAGE),
            "reason is shown to the user as is: {reason}"
        );
        assert!(reason.contains(&missing_str), "{reason}");
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { .. })),
            "a missing folder must never report Completed: {events:?}"
        );
        // Failed before any job: nothing was recorded on the server.
        assert!(
            f.env
                .inner
                .backup_job_api
                .completed_jobs
                .lock()
                .unwrap()
                .is_empty()
        );
        let rows = f.env.local_index().list_all(f.config_id).await.unwrap();
        assert_eq!(rows.len(), 1, "the folder's index must be left untouched");
        assert_eq!(rows[0].path, backed_up);
    }

    /// A folder with nothing readable in it (its only sub-folder is locked)
    /// fails instead of reporting "up to date".
    #[cfg(unix)]
    #[tokio::test]
    async fn backup_of_folder_with_nothing_readable_fails() {
        use std::os::unix::fs::PermissionsExt;

        let source = tempfile::tempdir().unwrap();
        let locked = source.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        std::fs::write(locked.join("a.txt"), b"hello").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Running as root ignores the mode bits; the case can't be produced then.
        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }
        let f = run_fixture(source.path().to_str().unwrap()).await;

        let events = run_to_end(&f).await;
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let reason = failed_reason(&events).expect("nothing readable must fail the backup");
        assert!(
            reason.starts_with(SOURCE_FOLDER_UNREADABLE_MESSAGE),
            "{reason}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { .. }))
        );
    }

    /// A readable empty folder is still "up to date": `Completed` with zero
    /// files and no failure.
    #[tokio::test]
    async fn backup_of_empty_folder_still_completes_up_to_date() {
        let source = tempfile::tempdir().unwrap();
        let f = run_fixture(source.path().to_str().unwrap()).await;

        let events = run_to_end(&f).await;

        assert_eq!(failed_reason(&events), None, "{events:?}");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { total_files: 0, .. })),
            "{events:?}"
        );
    }

    /// A readable folder with a file backs it up as before.
    #[tokio::test]
    async fn backup_of_readable_folder_with_files_is_unchanged() {
        let source = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("a.txt"), b"hello").unwrap();
        let f = run_fixture(source.path().to_str().unwrap()).await;

        let events = run_to_end(&f).await;

        assert_eq!(failed_reason(&events), None, "{events:?}");
        assert!(
            events
                .iter()
                .any(|e| matches!(e, BackupResult::Completed { total_files: 1, .. })),
            "{events:?}"
        );
    }

    /// Only source-folder errors drop the variant prefix; other errors keep
    /// their full text, as before.
    #[test]
    fn failure_reason_is_plain_only_for_source_folder_errors() {
        let folder = source_folder_unreadable_error("/x", "It isn't a folder.", false, None);
        assert_eq!(
            backup_failure_reason(&folder),
            format!("{SOURCE_FOLDER_UNREADABLE_MESSAGE}: /x. It isn't a folder.")
        );
        let other = AppError::NotFound {
            message: "Backup config".to_string(),
            source: None,
        };
        assert_eq!(backup_failure_reason(&other), "Not found: Backup config");
    }

    /// Job-level tests of the API retries, in
    /// `backup_job/tests/api_retries.rs`.
    mod api_retries;
}
