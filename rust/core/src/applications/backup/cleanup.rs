/// Post-backup local file cleanup.
///
/// After a successful backup job, deletes local files that have been safely
/// backed up for at least N days according to their `synced_at` timestamp.
/// File names are encrypted before reporting to the server so plaintext paths
/// never leave the device.
use api_types::backup_config::CleanupType;
use api_types::backup_job::{CleanupFileEntry, LogCleanupFilesRequest};
use chrono::{DateTime, Utc};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    domain::derived_keys::DerivedKeys,
    domain::metadata_crypto::encrypt_file_path,
    model::local_index::LocalIndexEntry,
    ports::{api::backup_job_api_port::BackupJobApiPort, local_index::LocalIndexPort},
};

pub struct CleanupResult {
    pub files_deleted: usize,
    pub bytes_freed: u64,
}

/// Deletes locally-present files that have been backed up for at least the
/// configured threshold, then logs the deletions to the server.
///
/// Each file's size and mtime are re-checked against the index immediately before
/// deletion; files that changed since the backup are kept. Errors deleting
/// individual files are logged but do not abort the run — the cleanup result
/// (including `bytes_freed`) reflects only files this run actually removed.
pub async fn run_local_cleanup<L: LocalIndexPort, J: BackupJobApiPort>(
    cleanup_type: &CleanupType,
    config_id: Uuid,
    job_id: Uuid,
    local_index: &L,
    backup_job_api: &J,
    derived_keys: &DerivedKeys,
) -> CleanupResult {
    let days = match cleanup_type {
        CleanupType::NoCleanup => {
            return CleanupResult {
                files_deleted: 0,
                bytes_freed: 0,
            };
        }
        CleanupType::DaysAfterLastBackup(d) => effective_cleanup_days(*d),
    };

    let threshold = Utc::now() - chrono::Duration::days(days as i64);

    let candidates = match local_index
        .find_cleanup_candidates(config_id, threshold)
        .await
    {
        Ok(c) => c,
        Err(e) => {
            error!(config_id = %config_id, error = %e, "Failed to query cleanup candidates");
            return CleanupResult {
                files_deleted: 0,
                bytes_freed: 0,
            };
        }
    };

    if candidates.is_empty() {
        return CleanupResult {
            files_deleted: 0,
            bytes_freed: 0,
        };
    }

    let mut deleted_entries: Vec<CleanupFileEntry> = Vec::new();
    let mut bytes_freed: u64 = 0;

    for entry in &candidates {
        // The index says this file was backed up with a given size and mtime. If the
        // file on disk no longer matches, it changed after the backup and deleting it
        // would lose data that exists nowhere else.
        if !file_matches_index(entry).await {
            continue;
        }

        match tokio::fs::remove_file(&entry.path).await {
            Ok(()) => {
                info!(
                    size = entry.size,
                    "Deleted local file after backup threshold"
                );
                bytes_freed += entry.size.unsigned_abs();

                let encrypted = match encrypt_file_path(
                    &entry.path,
                    &derived_keys.metadata_key,
                    &derived_keys.index_key,
                ) {
                    Ok(e) => e,
                    Err(err) => {
                        warn!(error = %err, "Failed to encrypt path for cleanup log; skipping server record");
                        continue;
                    }
                };

                deleted_entries.push(CleanupFileEntry {
                    encrypted_name: encrypted.encrypted_name,
                    name_nonce: encrypted.nonce,
                    blind_index: encrypted.blind_index,
                    size: entry.size,
                });
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Removed by someone else between the check and the remove: this run
                // freed nothing, so it is not counted.
                warn!("File already absent during cleanup");
            }
            Err(e) => {
                error!(error = %e, "Failed to delete local file during cleanup");
            }
        }
    }

    let files_deleted = deleted_entries.len();

    if !deleted_entries.is_empty()
        && let Err(e) = backup_job_api
            .log_cleanup_files(LogCleanupFilesRequest {
                job_id,
                files: deleted_entries,
            })
            .await
    {
        error!(job_id = %job_id, error = %e, "Failed to log cleanup files to server");
    }

    CleanupResult {
        files_deleted,
        bytes_freed,
    }
}

/// Turn the stored "delete after N days" value into the threshold actually used.
///
/// New values are validated to 1..=3650 before they are saved, but configs saved
/// before that rule may hold 0, which would delete files the moment they are backed
/// up. Treat 0 as 1 so there is always at least a day to notice a bad backup.
fn effective_cleanup_days(days: u16) -> u16 {
    if days == 0 {
        warn!("Stored cleanup days is 0; treating it as 1 day");
        return 1;
    }
    days
}

/// Re-read a cleanup candidate's metadata right before deletion and check it still
/// matches the size and modification time the local index recorded at backup time.
///
/// Returns `false` (and logs why) when the file changed, is missing, is not a regular
/// file, or its metadata cannot be read: in every such case the safe choice is to keep
/// it. The mtime comparison is exact, the same check the filesystem scan uses to
/// decide whether a file is unchanged.
async fn file_matches_index(entry: &LocalIndexEntry) -> bool {
    let metadata = match tokio::fs::metadata(&entry.path).await {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            warn!("File already absent during cleanup");
            return false;
        }
        Err(e) => {
            warn!(error = %e, "Could not read file metadata before cleanup; keeping file");
            return false;
        }
    };

    if !metadata.is_file() {
        warn!("Cleanup candidate is no longer a regular file; keeping it");
        return false;
    }

    let size = metadata.len();
    let mtime = match metadata.modified() {
        Ok(t) => DateTime::<Utc>::from(t),
        Err(e) => {
            warn!(error = %e, "File has no modified time; keeping it");
            return false;
        }
    };

    if size != entry.size.unsigned_abs() || mtime != entry.mtime {
        warn!(
            indexed_size = entry.size,
            current_size = size,
            "File changed since it was backed up; skipping cleanup"
        );
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::dek::Dek;
    use crate::model::base::AppResult;
    use crate::ports::api::{ApiResult, backup_job_api_port::BackupJobApiPort};
    use api_types::backup_job::{
        AbandonStaleBackupJobsRequest, AbandonStaleJobsResponse, CompleteBackupJobFileRequest,
        CompleteBackupJobRequest, CreateBackupJobFileRequest, CreateBackupJobFileResponse,
        CreateBackupJobRequest, CreateBackupJobResponse, GetBackupJobDetailRequest,
        GetBackupJobDetailResponse, GetLatestBackupJobResponse, GetResumableBackupJobRequest,
        GetResumableBackupJobResponse, ListBackupJobsRequest, ListBackupJobsResponse,
        LogCleanupFilesRequest,
    };
    use async_trait::async_trait;
    use chrono::{Duration, Utc};
    use std::sync::{Arc, Mutex};
    use zeroize::Zeroizing;

    struct StubIndex {
        candidates: Vec<LocalIndexEntry>,
    }

    #[async_trait]
    impl crate::ports::local_index::LocalIndexPort for StubIndex {
        async fn upsert_file(&self, _: &LocalIndexEntry) -> AppResult<()> {
            unimplemented!()
        }
        async fn get_by_path(&self, _: Uuid, _: &str) -> AppResult<Option<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn list_all(&self, _: Uuid) -> AppResult<Vec<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn list_by_prefix(&self, _: Uuid, _: &str) -> AppResult<Vec<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn remove_missing(&self, _: Uuid, _: &str, _: &[String]) -> AppResult<u64> {
            unimplemented!()
        }
        async fn mark_backed_up(&self, _: Uuid, _: &str, _: i32, _: Uuid) -> AppResult<()> {
            unimplemented!()
        }
        async fn clear_all(&self, _: Uuid) -> AppResult<()> {
            unimplemented!()
        }
        async fn find_cleanup_candidates(
            &self,
            _: Uuid,
            _: chrono::DateTime<Utc>,
        ) -> AppResult<Vec<LocalIndexEntry>> {
            Ok(self.candidates.clone())
        }
    }

    #[derive(Default)]
    struct SpyJobApi {
        logged: Arc<Mutex<Vec<LogCleanupFilesRequest>>>,
    }

    #[async_trait]
    impl BackupJobApiPort for SpyJobApi {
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
        async fn log_cleanup_files(&self, req: LogCleanupFilesRequest) -> ApiResult<()> {
            self.logged.lock().unwrap().push(req);
            Ok(())
        }
        async fn abandon_stale_jobs(
            &self,
            _: AbandonStaleBackupJobsRequest,
        ) -> ApiResult<AbandonStaleJobsResponse> {
            unimplemented!()
        }
    }

    fn test_keys() -> DerivedKeys {
        let dek = Dek {
            key: Zeroizing::new([42u8; 32]),
        };
        DerivedKeys::derive(&dek).unwrap()
    }

    #[tokio::test]
    async fn no_cleanup_returns_zero() {
        let index = StubIndex { candidates: vec![] };
        let api = SpyJobApi::default();
        let keys = test_keys();
        let result = run_local_cleanup(
            &CleanupType::NoCleanup,
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(api.logged.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_candidates_skips_log_call() {
        let index = StubIndex { candidates: vec![] };
        let api = SpyJobApi::default();
        let keys = test_keys();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;
        assert_eq!(result.files_deleted, 0);
        assert!(api.logged.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn deletes_file_and_logs_to_server() {
        use tempfile::NamedTempFile;
        let keys = test_keys();
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_str().unwrap().to_string();
        // Keep the path but drop the handle so we own the file
        let path_owned = path.clone();
        drop(tmp);
        // Write something so the file actually exists
        std::fs::write(&path_owned, b"hello").unwrap();

        let encrypted = crate::domain::metadata_crypto::encrypt_file_path(
            &path_owned,
            &keys.metadata_key,
            &keys.index_key,
        )
        .unwrap();
        let entry = LocalIndexEntry {
            backup_config_id: Uuid::now_v7(),
            path: path_owned.clone(),
            size: 5,
            // Must match the file on disk, or cleanup treats it as changed and keeps it.
            mtime: disk_mtime(&path_owned),
            content_hash: None,
            encrypted_name: encrypted.encrypted_name,
            encrypted_name_nonce: encrypted.nonce,
            blind_index: encrypted.blind_index,
            remote_file_id: Some(Uuid::now_v7()),
            last_backed_up_version: Some(1),
            synced_at: Some(Utc::now() - Duration::days(10)),
        };

        let index = StubIndex {
            candidates: vec![entry],
        };
        let api = SpyJobApi::default();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;

        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.bytes_freed, 5);
        assert!(
            !std::path::Path::new(&path_owned).exists(),
            "file should be deleted"
        );
        let logged = api.logged.lock().unwrap();
        assert_eq!(logged.len(), 1);
        assert_eq!(logged[0].files.len(), 1);
        assert_eq!(logged[0].files[0].size, 5);
    }

    #[tokio::test]
    async fn server_log_failure_does_not_abort_cleanup() {
        use tempfile::NamedTempFile;
        let keys = test_keys();
        let tmp = NamedTempFile::new().unwrap();
        let path = tmp.path().to_str().unwrap().to_string();
        drop(tmp);
        std::fs::write(&path, b"data").unwrap();

        let encrypted = crate::domain::metadata_crypto::encrypt_file_path(
            &path,
            &keys.metadata_key,
            &keys.index_key,
        )
        .unwrap();
        let entry = LocalIndexEntry {
            backup_config_id: Uuid::now_v7(),
            path: path.clone(),
            size: 4,
            mtime: disk_mtime(&path),
            content_hash: None,
            encrypted_name: encrypted.encrypted_name,
            encrypted_name_nonce: encrypted.nonce,
            blind_index: encrypted.blind_index,
            remote_file_id: Some(Uuid::now_v7()),
            last_backed_up_version: Some(1),
            synced_at: Some(Utc::now() - Duration::days(10)),
        };

        struct FailingJobApi;
        #[async_trait]
        impl BackupJobApiPort for FailingJobApi {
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
            async fn list_jobs(
                &self,
                _: ListBackupJobsRequest,
            ) -> ApiResult<ListBackupJobsResponse> {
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
                Err(crate::ports::api::ApiClientError::InvalidUrl(
                    "server down".into(),
                ))
            }
            async fn abandon_stale_jobs(
                &self,
                _: AbandonStaleBackupJobsRequest,
            ) -> ApiResult<AbandonStaleJobsResponse> {
                unimplemented!()
            }
        }

        let index = StubIndex {
            candidates: vec![entry],
        };
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &FailingJobApi,
            &keys,
        )
        .await;

        // Cleanup result is still reported even though server log failed
        assert_eq!(result.files_deleted, 1);
        assert_eq!(result.bytes_freed, 4);
        assert!(!std::path::Path::new(&path).exists());
    }

    /// A file that is already gone when cleanup runs was not freed by this run, so
    /// it must not inflate `bytes_freed` (it used to be counted as freed).
    #[tokio::test]
    async fn nonexistent_file_is_not_counted_as_freed() {
        use crate::domain::metadata_crypto::encrypt_file_path;
        let keys = test_keys();
        let encrypted = encrypt_file_path(
            "/nonexistent/ghost.txt",
            &keys.metadata_key,
            &keys.index_key,
        )
        .unwrap();

        let entry = LocalIndexEntry {
            backup_config_id: Uuid::now_v7(),
            path: "/nonexistent/ghost.txt".into(),
            size: 512,
            mtime: Utc::now(),
            content_hash: None,
            encrypted_name: encrypted.encrypted_name,
            encrypted_name_nonce: encrypted.nonce,
            blind_index: encrypted.blind_index,
            remote_file_id: Some(Uuid::now_v7()),
            last_backed_up_version: Some(1),
            synced_at: Some(Utc::now() - Duration::days(10)),
        };

        let index = StubIndex {
            candidates: vec![entry],
        };
        let api = SpyJobApi::default();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;
        // NotFound means this run removed nothing: no bytes freed, no file deleted,
        // nothing logged to the server.
        assert_eq!(result.bytes_freed, 0);
        assert_eq!(result.files_deleted, 0);
        assert!(api.logged.lock().unwrap().is_empty());
    }

    /// Read a file's modification time the same way the filesystem scan does, so a
    /// test index entry looks exactly like one the scanner would have written.
    fn disk_mtime(path: &str) -> chrono::DateTime<Utc> {
        let modified = std::fs::metadata(path).unwrap().modified().unwrap();
        chrono::DateTime::<Utc>::from(modified)
    }

    /// Build an index entry for `path` that was backed up 10 days ago, using the
    /// given size and mtime as "what the index recorded at backup time".
    fn indexed_entry(
        path: &str,
        size: i64,
        mtime: chrono::DateTime<Utc>,
        keys: &DerivedKeys,
    ) -> LocalIndexEntry {
        let encrypted = crate::domain::metadata_crypto::encrypt_file_path(
            path,
            &keys.metadata_key,
            &keys.index_key,
        )
        .unwrap();
        LocalIndexEntry {
            backup_config_id: Uuid::now_v7(),
            path: path.to_string(),
            size,
            mtime,
            content_hash: None,
            encrypted_name: encrypted.encrypted_name,
            encrypted_name_nonce: encrypted.nonce,
            blind_index: encrypted.blind_index,
            remote_file_id: Some(Uuid::now_v7()),
            last_backed_up_version: Some(1),
            synced_at: Some(Utc::now() - Duration::days(10)),
        }
    }

    /// The user edited the file after it was backed up (new content, new size,
    /// new mtime). The backup holds the old content only, so deleting the file
    /// would lose the edit: cleanup must keep it and report nothing freed.
    #[tokio::test]
    async fn file_changed_after_indexing_is_kept() {
        let keys = test_keys();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("edited.txt");
        let path_str = path.to_str().unwrap().to_string();
        std::fs::write(&path, b"old").unwrap();

        // Index recorded the original 3-byte file with an mtime an hour in the past.
        let indexed_mtime = disk_mtime(&path_str) - Duration::hours(1);
        let entry = indexed_entry(&path_str, 3, indexed_mtime, &keys);

        // The file is then rewritten with different content.
        std::fs::write(&path, b"new and longer content").unwrap();

        let index = StubIndex {
            candidates: vec![entry],
        };
        let api = SpyJobApi::default();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;

        assert!(path.exists(), "changed file must not be deleted");
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
        assert!(api.logged.lock().unwrap().is_empty());
    }

    /// Same size but a different mtime (e.g. touched or rewritten with same-length
    /// content) also counts as changed: both size and mtime must match.
    #[tokio::test]
    async fn file_with_same_size_but_different_mtime_is_kept() {
        let keys = test_keys();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("touched.txt");
        let path_str = path.to_str().unwrap().to_string();
        std::fs::write(&path, b"abcd").unwrap();

        let entry = indexed_entry(
            &path_str,
            4,
            disk_mtime(&path_str) - Duration::seconds(30),
            &keys,
        );
        let index = StubIndex {
            candidates: vec![entry],
        };
        let api = SpyJobApi::default();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;

        assert!(path.exists(), "mtime mismatch must keep the file");
        assert_eq!(result.files_deleted, 0);
        assert_eq!(result.bytes_freed, 0);
    }

    /// Mixed run: one unchanged file (deleted), one already-gone file (NotFound),
    /// one changed file (kept). Only the unchanged file's bytes count as freed and
    /// only it is reported to the server.
    #[tokio::test]
    async fn bytes_freed_counts_only_files_actually_removed() {
        let keys = test_keys();
        let dir = tempfile::tempdir().unwrap();

        let unchanged = dir.path().join("unchanged.txt");
        let unchanged_str = unchanged.to_str().unwrap().to_string();
        std::fs::write(&unchanged, b"0123456789").unwrap();
        let unchanged_entry = indexed_entry(&unchanged_str, 10, disk_mtime(&unchanged_str), &keys);

        let gone_str = dir.path().join("gone.txt").to_str().unwrap().to_string();
        let gone_entry = indexed_entry(&gone_str, 1000, Utc::now(), &keys);

        let changed = dir.path().join("changed.txt");
        let changed_str = changed.to_str().unwrap().to_string();
        std::fs::write(&changed, b"xx").unwrap();
        let changed_entry = indexed_entry(&changed_str, 99, disk_mtime(&changed_str), &keys);

        let index = StubIndex {
            candidates: vec![unchanged_entry, gone_entry, changed_entry],
        };
        let api = SpyJobApi::default();
        let result = run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(7),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &keys,
        )
        .await;

        assert!(!unchanged.exists(), "unchanged file is deleted");
        assert!(changed.exists(), "size mismatch keeps the file");
        assert_eq!(result.files_deleted, 1);
        assert_eq!(
            result.bytes_freed, 10,
            "gone and kept files are not counted"
        );
        let logged = api.logged.lock().unwrap();
        assert_eq!(logged.len(), 1);
        assert_eq!(logged[0].files.len(), 1);
        assert_eq!(logged[0].files[0].size, 10);
    }

    /// Records the threshold passed to `find_cleanup_candidates` so tests can check
    /// which "delete after" value was actually used.
    struct ThresholdSpyIndex {
        seen: Arc<Mutex<Option<chrono::DateTime<Utc>>>>,
    }

    #[async_trait]
    impl crate::ports::local_index::LocalIndexPort for ThresholdSpyIndex {
        async fn upsert_file(&self, _: &LocalIndexEntry) -> AppResult<()> {
            unimplemented!()
        }
        async fn get_by_path(&self, _: Uuid, _: &str) -> AppResult<Option<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn list_all(&self, _: Uuid) -> AppResult<Vec<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn list_by_prefix(&self, _: Uuid, _: &str) -> AppResult<Vec<LocalIndexEntry>> {
            unimplemented!()
        }
        async fn remove_missing(&self, _: Uuid, _: &str, _: &[String]) -> AppResult<u64> {
            unimplemented!()
        }
        async fn mark_backed_up(&self, _: Uuid, _: &str, _: i32, _: Uuid) -> AppResult<()> {
            unimplemented!()
        }
        async fn clear_all(&self, _: Uuid) -> AppResult<()> {
            unimplemented!()
        }
        async fn find_cleanup_candidates(
            &self,
            _: Uuid,
            threshold: chrono::DateTime<Utc>,
        ) -> AppResult<Vec<LocalIndexEntry>> {
            *self.seen.lock().unwrap() = Some(threshold);
            Ok(vec![])
        }
    }

    /// Run cleanup with `days` and return the threshold the index was queried with.
    async fn threshold_used_for(days: u16) -> chrono::DateTime<Utc> {
        let seen = Arc::new(Mutex::new(None));
        let index = ThresholdSpyIndex { seen: seen.clone() };
        let api = SpyJobApi::default();
        run_local_cleanup(
            &CleanupType::DaysAfterLastBackup(days),
            Uuid::now_v7(),
            Uuid::now_v7(),
            &index,
            &api,
            &test_keys(),
        )
        .await;
        seen.lock().unwrap().expect("index must be queried")
    }

    /// A legacy config storing 0 days must not mean "delete immediately": it is
    /// treated as 1 day, so the query threshold is about one day ago, the same as
    /// for an explicit 1.
    #[tokio::test]
    async fn stored_zero_days_behaves_as_one_day() {
        let zero = threshold_used_for(0).await;
        let one = threshold_used_for(1).await;
        let one_day_ago = Utc::now() - Duration::days(1);
        assert!(
            (zero - one_day_ago).num_seconds().abs() < 60,
            "0 days must use a ~1 day threshold, got {zero}"
        );
        assert!((zero - one).num_seconds().abs() < 60);
    }

    /// The helper itself: only 0 is rewritten; other values pass through.
    #[test]
    fn effective_cleanup_days_maps_zero_to_one() {
        assert_eq!(effective_cleanup_days(0), 1);
        assert_eq!(effective_cleanup_days(1), 1);
        assert_eq!(effective_cleanup_days(3650), 3650);
    }
}
