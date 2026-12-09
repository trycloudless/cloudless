//! Closing the backup jobs an earlier app run left 'running'.
//!
//! A backup whose app was closed or crashed leaves its job 'running' on the server,
//! and the scheduler skips a config that has a running job ("backup already in
//! progress"). So once per app run, as soon as the current device is known and
//! before any backup can start, the device's leftover running jobs are failed.
//!
//! Only this device's jobs: the same account may be backing up on another computer
//! right now, and failing that job would be wrong (FIX-1).

use std::{collections::HashSet, sync::Mutex};

use api_types::backup_job::AbandonStaleBackupJobsRequest;
use tracing::info;
use uuid::Uuid;

use crate::{model::base::AppResult, ports::api::backup_job_api_port::BackupJobApiPort};

/// Remembers which devices were already cleaned up in this app process. Also used
/// for the device's leftover restore jobs (one instance per kind of job).
///
/// Once a device has been cleaned up, any job it has 'running' later in the same
/// process was started by this process and may be live (for example after Lock and
/// unlock), so it must not be failed again. Keyed by device so that signing in to
/// another account (another device id) in the same process still gets its cleanup.
#[derive(Debug, Default)]
pub struct StaleBackupJobCleanup {
    done: Mutex<HashSet<Uuid>>,
}

impl StaleBackupJobCleanup {
    /// Claims the cleanup of `device_id`. True for exactly one caller per device per
    /// process, even when called concurrently.
    pub fn claim(&self, device_id: Uuid) -> bool {
        // A poisoned lock only means another thread panicked while holding it; the
        // set itself is still valid.
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        done.insert(device_id)
    }

    /// Gives the claim back after a failed cleanup, so the next resolution retries.
    pub fn release(&self, device_id: Uuid) {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        done.remove(&device_id);
    }
}

/// Fails `device_id`'s backup jobs left 'running' by an earlier app run, once per
/// device per process. Returns the number of jobs failed, or `None` when this
/// device was already cleaned up in this process (nothing was sent).
///
/// Call it when the current device has just been resolved, before it is published
/// to the rest of the app (so no backup for it can have started in this process).
/// On error the claim is released so a later resolution tries again; the caller
/// logs the error and carries on, because a failed cleanup must never stop the app.
pub async fn abandon_stale_backup_jobs_once<A: BackupJobApiPort>(
    api: &A,
    cleanup: &StaleBackupJobCleanup,
    device_id: Uuid,
) -> AppResult<Option<u32>> {
    if !cleanup.claim(device_id) {
        return Ok(None);
    }
    match api
        .abandon_stale_jobs(AbandonStaleBackupJobsRequest { device_id })
        .await
    {
        Ok(response) => {
            info!(
                %device_id,
                count = response.count,
                "Closed this device's backup jobs left running by an earlier app run"
            );
            Ok(Some(response.count))
        }
        Err(e) => {
            cleanup.release(device_id);
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    /// Claims are per device: claiming device A doesn't claim device B (another
    /// account signed in later in the same process), and a released claim can be
    /// taken again.
    #[test]
    fn claims_are_per_device_and_can_be_released() {
        let cleanup = super::StaleBackupJobCleanup::default();
        let (a, b) = (uuid::Uuid::now_v7(), uuid::Uuid::now_v7());
        assert!(cleanup.claim(a));
        assert!(!cleanup.claim(a), "second claim for the same device fails");
        assert!(cleanup.claim(b), "another device still gets its claim");
        cleanup.release(a);
        assert!(cleanup.claim(a), "released claim can be taken again");
    }

    use api_types::backup_job::{
        AbandonStaleJobsResponse, CompleteBackupJobFileRequest, CompleteBackupJobRequest,
        CreateBackupJobFileRequest, CreateBackupJobFileResponse, CreateBackupJobRequest,
        CreateBackupJobResponse, GetBackupJobDetailRequest, GetBackupJobDetailResponse,
        GetLatestBackupJobResponse, GetResumableBackupJobRequest, GetResumableBackupJobResponse,
        ListBackupJobsRequest, ListBackupJobsResponse, LogCleanupFilesRequest,
    };
    use async_trait::async_trait;

    use super::*;
    use crate::ports::api::{ApiClientError, ApiResult};

    /// Records every cleanup request; fails while `fail` is set.
    #[derive(Default)]
    struct MockBackupJobApi {
        requests: Mutex<Vec<AbandonStaleBackupJobsRequest>>,
        fail: Mutex<bool>,
    }

    impl MockBackupJobApi {
        /// The cleanup requests sent so far, in order.
        fn requests(&self) -> Vec<AbandonStaleBackupJobsRequest> {
            self.requests.lock().expect("lock").clone()
        }
        /// Makes the next calls fail (true) or succeed (false).
        fn set_fail(&self, fail: bool) {
            *self.fail.lock().expect("lock") = fail;
        }
    }

    /// Error for port methods these tests never expect to be called.
    fn unused<T>() -> ApiResult<T> {
        Err(ApiClientError::InvalidUrl("not used in this test".into()))
    }

    #[async_trait]
    impl BackupJobApiPort for MockBackupJobApi {
        async fn create_job(
            &self,
            _: CreateBackupJobRequest,
        ) -> ApiResult<CreateBackupJobResponse> {
            unused()
        }
        async fn create_job_file(
            &self,
            _: CreateBackupJobFileRequest,
        ) -> ApiResult<CreateBackupJobFileResponse> {
            unused()
        }
        async fn complete_job_file(&self, _: CompleteBackupJobFileRequest) -> ApiResult<()> {
            unused()
        }
        async fn complete_job(&self, _: CompleteBackupJobRequest) -> ApiResult<()> {
            unused()
        }
        async fn list_jobs(&self, _: ListBackupJobsRequest) -> ApiResult<ListBackupJobsResponse> {
            unused()
        }
        async fn get_job_detail(
            &self,
            _: GetBackupJobDetailRequest,
        ) -> ApiResult<GetBackupJobDetailResponse> {
            unused()
        }
        async fn get_latest_job(&self) -> ApiResult<GetLatestBackupJobResponse> {
            unused()
        }
        async fn get_resumable_job(
            &self,
            _: GetResumableBackupJobRequest,
        ) -> ApiResult<GetResumableBackupJobResponse> {
            unused()
        }
        async fn log_cleanup_files(&self, _: LogCleanupFilesRequest) -> ApiResult<()> {
            unused()
        }
        async fn abandon_stale_jobs(
            &self,
            req: AbandonStaleBackupJobsRequest,
        ) -> ApiResult<AbandonStaleJobsResponse> {
            self.requests.lock().expect("lock").push(req);
            if *self.fail.lock().expect("lock") {
                // What an old server's empty 404 or a dropped connection looks like
                // to the caller: some client error.
                return Err(ApiClientError::InvalidUrl("server said 404".into()));
            }
            Ok(AbandonStaleJobsResponse { count: 2 })
        }
    }

    /// The request names the device being resolved, and nothing else: the server
    /// must only ever be asked about this device's jobs.
    #[tokio::test]
    async fn sends_the_resolved_device_and_returns_the_count() {
        let api = MockBackupJobApi::default();
        let cleanup = StaleBackupJobCleanup::default();
        let device_id = Uuid::now_v7();

        let count = abandon_stale_backup_jobs_once(&api, &cleanup, device_id)
            .await
            .expect("cleanup succeeds");

        assert_eq!(count, Some(2));
        assert_eq!(
            api.requests(),
            vec![AbandonStaleBackupJobsRequest { device_id }]
        );
    }

    /// A second resolution of the same device in the same process (Lock, then
    /// unlock) must not clean up again: a backup this process started meanwhile
    /// could be live, and it would be failed.
    #[tokio::test]
    async fn runs_only_once_per_device_per_process() {
        let api = MockBackupJobApi::default();
        let cleanup = StaleBackupJobCleanup::default();
        let device_id = Uuid::now_v7();

        abandon_stale_backup_jobs_once(&api, &cleanup, device_id)
            .await
            .expect("first cleanup");
        let second = abandon_stale_backup_jobs_once(&api, &cleanup, device_id)
            .await
            .expect("second call is a no-op");

        assert_eq!(second, None, "second call must not clean up");
        assert_eq!(api.requests().len(), 1, "only one request was sent");
    }

    /// Another device id in the same process (signed in to another account) still
    /// gets its own cleanup.
    #[tokio::test]
    async fn another_device_gets_its_own_cleanup() {
        let api = MockBackupJobApi::default();
        let cleanup = StaleBackupJobCleanup::default();
        let (first, second) = (Uuid::now_v7(), Uuid::now_v7());

        abandon_stale_backup_jobs_once(&api, &cleanup, first)
            .await
            .expect("first device");
        let count = abandon_stale_backup_jobs_once(&api, &cleanup, second)
            .await
            .expect("second device");

        assert_eq!(count, Some(2));
        assert_eq!(
            api.requests(),
            vec![
                AbandonStaleBackupJobsRequest { device_id: first },
                AbandonStaleBackupJobsRequest { device_id: second },
            ]
        );
    }

    /// A failed cleanup (old server without the endpoint, network down) is returned
    /// for the caller to log, and is retried at the next resolution instead of
    /// being marked done.
    #[tokio::test]
    async fn failure_is_reported_and_retried_next_time() {
        let api = MockBackupJobApi::default();
        let cleanup = StaleBackupJobCleanup::default();
        let device_id = Uuid::now_v7();

        api.set_fail(true);
        let first = abandon_stale_backup_jobs_once(&api, &cleanup, device_id).await;
        assert!(first.is_err(), "the failure must reach the caller");

        api.set_fail(false);
        let retry = abandon_stale_backup_jobs_once(&api, &cleanup, device_id)
            .await
            .expect("retry succeeds");

        assert_eq!(retry, Some(2), "the retry really cleaned up");
        assert_eq!(api.requests().len(), 2);
    }

    /// Concurrent resolutions of one device (two commands racing) send one request.
    #[test]
    fn claim_is_exclusive_per_device() {
        let cleanup = StaleBackupJobCleanup::default();
        let device_id = Uuid::now_v7();
        assert!(cleanup.claim(device_id));
        assert!(!cleanup.claim(device_id));
        cleanup.release(device_id);
        assert!(
            cleanup.claim(device_id),
            "released claims can be taken again"
        );
    }
}
