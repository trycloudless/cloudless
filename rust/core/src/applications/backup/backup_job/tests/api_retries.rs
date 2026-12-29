//! Job-level tests of the API retries (see `api_retry`): the phone was locked
//! or went offline while a backup ran, so API calls fail on the network for a
//! while. The real job loop runs against the usual mocks, wrapped in fakes that
//! fail chosen calls with real network errors first.
//!
//! "Never sent" failures are a refused connection (no server work happened);
//! "maybe sent" failures are a connection closed before the answer.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};

use api_types::backup::API_CONNECTION_INTERRUPTED_MESSAGE;

use super::*;
use crate::adapters::api::test_network_errors::{closed_connection_error, connect_error};
use crate::adapters::local_fs_storage_adaptor::LocalFsStorageAdaptor;

/// How a faulty call fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    /// The connection could not be opened: the server never saw the call.
    NotSent,
    /// The server applied the call, then the connection closed before the
    /// answer arrived (the phone-lock case).
    AppliedThenClosed,
    /// The connection closed before the server applied the call.
    ClosedBeforeApplied,
    /// The server answered 500.
    Server500,
}

/// Failures to hand out, one per call, in order; calls after the queue is
/// empty succeed.
#[derive(Clone, Default)]
struct FaultQueue(Arc<Mutex<VecDeque<Fault>>>);

impl FaultQueue {
    /// A queue of `n` times `fault`.
    fn repeat(fault: Fault, n: usize) -> Self {
        Self(Arc::new(Mutex::new(
            std::iter::repeat_n(fault, n).collect(),
        )))
    }

    /// The fault for the next call, if any.
    fn next(&self) -> Option<Fault> {
        self.0.lock().unwrap().pop_front()
    }
}

/// The error a client sees for `fault`.
async fn fault_error(fault: Fault) -> ApiClientError {
    match fault {
        Fault::NotSent => connect_error().await,
        Fault::AppliedThenClosed | Fault::ClosedBeforeApplied => closed_connection_error().await,
        Fault::Server500 => ApiClientError::Api(api_types::error::ApiError::Internal),
    }
}

/// The backup job API of a server whose connection breaks: like
/// [`MockBackupJobApi`], plus it records every job file it created (the server
/// inserts one per request) and fails `create_job_file` / `complete_job_file`
/// as queued.
#[derive(Clone)]
struct FlakyBackupJobApi {
    inner: MockBackupJobApi,
    create_job_file_faults: FaultQueue,
    complete_job_file_faults: FaultQueue,
    create_job_file_calls: Arc<AtomicUsize>,
    /// Ids of the job files the server holds.
    created_job_files: Arc<Mutex<Vec<Uuid>>>,
}

#[async_trait]
impl BackupJobApiPort for FlakyBackupJobApi {
    async fn create_job(&self, r: CreateBackupJobRequest) -> ApiResult<CreateBackupJobResponse> {
        self.inner.create_job(r).await
    }
    async fn create_job_file(
        &self,
        _: CreateBackupJobFileRequest,
    ) -> ApiResult<CreateBackupJobFileResponse> {
        self.create_job_file_calls.fetch_add(1, Ordering::SeqCst);
        let fault = self.create_job_file_faults.next();
        if matches!(
            fault,
            Some(Fault::NotSent | Fault::ClosedBeforeApplied | Fault::Server500)
        ) {
            return Err(fault_error(fault.unwrap_or(Fault::NotSent)).await);
        }
        let id = Uuid::now_v7();
        self.created_job_files.lock().unwrap().push(id);
        match fault {
            Some(f) => Err(fault_error(f).await),
            None => Ok(CreateBackupJobFileResponse { id }),
        }
    }
    async fn complete_job_file(&self, r: CompleteBackupJobFileRequest) -> ApiResult<()> {
        if let Some(fault) = self.complete_job_file_faults.next() {
            return Err(fault_error(fault).await);
        }
        self.inner.complete_job_file(r).await
    }
    async fn complete_job(&self, r: CompleteBackupJobRequest) -> ApiResult<()> {
        self.inner.complete_job(r).await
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

/// The chunk API of a server whose connection breaks: like [`MockChunkApi`],
/// but `create` fails as queued (before the server applies it) and counts its
/// calls.
#[derive(Clone, Default)]
struct FlakyChunkApi {
    inner: MockChunkApi,
    create_faults: FaultQueue,
    create_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ChunkApiPort for FlakyChunkApi {
    async fn create(&self, r: CreateChunkRequest) -> ApiResult<CreateChunkResponse> {
        self.create_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(fault) = self.create_faults.next() {
            return Err(fault_error(fault).await);
        }
        self.inner.create(r).await
    }
    async fn get_chunks_for_version(
        &self,
        r: GetFileVersionChunksRequest,
    ) -> ApiResult<GetFileVersionChunksResponse> {
        self.inner.get_chunks_for_version(r).await
    }
    async fn update_storage_meta(&self, r: UpdateChunkStorageMetaRequest) -> ApiResult<()> {
        self.inner.update_storage_meta(r).await
    }
}

/// [`TestEnv`] with the flaky backup job and chunk APIs.
#[derive(Clone)]
struct FlakyEnv {
    base: TestEnv,
    backup_job_api: FlakyBackupJobApi,
    chunk_api: FlakyChunkApi,
}

impl BackupEnv for FlakyEnv {
    type UserApi = StubUserApi;
    type BackupConfigApi = StubBackupConfigApi;
    type LocalIndex = SqliteLocalIndex;
    type LocalDeviceApi = StubLocalDeviceApi;
    type RemoteStorageApi = StubRemoteStorageApi;
    type RemoteFileVersionApi = MockFileVersionApi;
    type ChunkApi = FlakyChunkApi;
    type BackupJobApi = FlakyBackupJobApi;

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
        &self.base.local_index
    }
    fn local_device_api(&self) -> &Self::LocalDeviceApi {
        &StubLocalDeviceApi
    }
    fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
        &StubRemoteStorageApi
    }
    fn remote_file_version_api(&self) -> &Self::RemoteFileVersionApi {
        &self.base.file_version_api
    }
    fn chunk_api(&self) -> &Self::ChunkApi {
        &self.chunk_api
    }
    fn backup_job_api(&self) -> &Self::BackupJobApi {
        &self.backup_job_api
    }
}

/// `n` source files and a flaky env whose calls fail as queued.
struct FlakyFixture {
    env: FlakyEnv,
    job: JobFixture,
    storage_dir: tempfile::TempDir,
}

async fn flaky_fixture(
    n: usize,
    create_job_file: FaultQueue,
    chunk_create: FaultQueue,
) -> FlakyFixture {
    let job = job_fixture(n).await;
    let env = FlakyEnv {
        base: job.env.clone(),
        backup_job_api: FlakyBackupJobApi {
            inner: job.env.backup_job_api.clone(),
            create_job_file_faults: create_job_file,
            complete_job_file_faults: FaultQueue::default(),
            create_job_file_calls: Arc::default(),
            created_job_files: Arc::default(),
        },
        chunk_api: FlakyChunkApi {
            inner: job.env.chunk_api.clone(),
            create_faults: chunk_create,
            create_calls: Arc::default(),
        },
    };
    FlakyFixture {
        env,
        job,
        storage_dir: tempfile::tempdir().unwrap(),
    }
}

/// No waits between retries, so the tests don't sleep.
static NO_WAIT: [Duration; 3] = [Duration::ZERO; 3];

/// Runs the real job loop over the fixture's files into a local folder, with
/// `api_backoff` between API retries. Returns the job result and all events.
async fn run_flaky_job(
    f: &FlakyFixture,
    api_backoff: &'static [Duration],
    cancel: &CancellationToken,
) -> (AppResult<()>, Vec<BackupResult>) {
    let root = f.storage_dir.path().to_str().unwrap().to_string();
    let build = move || -> BoxFuture<'_, AppResult<SharedStorage>> {
        let root = root.clone();
        Box::pin(async move { Ok(Arc::new(LocalFsStorageAdaptor::new(&root)?) as SharedStorage) })
    };
    let dek = Dek::generate().unwrap();
    let derived_keys = DerivedKeys::derive(&dek).unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    let drain = tokio::spawn(async move {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    });
    let result = run_backup_job_with_retries(
        &tx,
        &f.env,
        &dek,
        &derived_keys,
        Uuid::now_v7(),
        f.job.config_id,
        Uuid::now_v7(),
        Uuid::now_v7(),
        Uuid::now_v7(),
        f.job.candidates.clone(),
        &build,
        &[],
        api_backoff,
        api_types::backup_config::CleanupType::NoCleanup,
        cancel,
    )
    .await;
    drop(tx);
    (result, drain.await.unwrap())
}

/// Job files the server still holds as `uploading`: created but never
/// completed (as failed or completed).
fn uploading_job_files(f: &FlakyFixture) -> Vec<Uuid> {
    let completed: Vec<Uuid> = f
        .job
        .env
        .backup_job_api
        .completed_job_files
        .lock()
        .unwrap()
        .iter()
        .map(|r| r.id)
        .collect();
    f.env
        .backup_job_api
        .created_job_files
        .lock()
        .unwrap()
        .iter()
        .filter(|id| !completed.contains(id))
        .copied()
        .collect()
}

/// The number of `create_job_file` calls the server received.
fn create_job_file_calls(f: &FlakyFixture) -> usize {
    f.env
        .backup_job_api
        .create_job_file_calls
        .load(Ordering::SeqCst)
}

/// The number of job files the server holds.
fn created_job_files(f: &FlakyFixture) -> usize {
    f.env.backup_job_api.created_job_files.lock().unwrap().len()
}

/// One refused connection while creating the first job file: the call is sent
/// again on a new connection and the job completes. The server holds exactly
/// one job file per file (the refused call never reached it).
#[tokio::test]
async fn job_survives_one_network_failure() {
    let f = flaky_fixture(
        2,
        FaultQueue::repeat(Fault::NotSent, 1),
        FaultQueue::default(),
    )
    .await;
    let (result, events) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(matches!(
        events
            .iter()
            .rev()
            .find(|e| matches!(e, BackupResult::Completed { .. })),
        Some(BackupResult::Completed { total_files: 2, .. })
    ));
    assert_eq!(create_job_file_calls(&f), 3, "2 files + 1 retry");
    assert_eq!(
        created_job_files(&f),
        2,
        "a retried create never makes two files"
    );
    assert_eq!(
        job_file_statuses(&f.job.env),
        vec!["completed", "completed"]
    );
    assert!(uploading_job_files(&f).is_empty());
}

/// Three failures in a row (the whole backoff) on a job file and on a chunk
/// registration are still ridden out.
#[tokio::test]
async fn job_survives_three_network_failures_in_a_row() {
    let f = flaky_fixture(
        2,
        FaultQueue::repeat(Fault::NotSent, 3),
        // A chunk registration may be resent even if the server applied it
        // (idempotency key), so "closed" failures are retried too.
        FaultQueue::repeat(Fault::ClosedBeforeApplied, 3),
    )
    .await;
    let (result, _) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(create_job_file_calls(&f), 5, "2 files + 3 retries");
    assert_eq!(created_job_files(&f), 2);
    assert_eq!(
        f.env.chunk_api.create_calls.load(Ordering::SeqCst),
        5,
        "2 chunks + 3 retries"
    );
    assert_eq!(
        job_file_statuses(&f.job.env),
        vec!["completed", "completed"]
    );
    assert!(uploading_job_files(&f).is_empty());
}

/// The connection never comes back while a chunk is registered: after the
/// last retry the file is marked failed (no job file left `uploading`) and the
/// job stops with the "connection interrupted" reason instead of failing every
/// later file the same way.
#[tokio::test]
async fn exhausted_retries_stop_the_job_with_the_interruption_reason() {
    let f = flaky_fixture(
        3,
        FaultQueue::default(),
        FaultQueue::repeat(Fault::ClosedBeforeApplied, 4),
    )
    .await;
    let (result, events) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    let error = result.expect_err("the job fails");
    assert!(is_connection_interrupted(&error), "{error}");
    let reason = backup_failure_reason(&error);
    assert!(
        reason.contains(API_CONNECTION_INTERRUPTED_MESSAGE),
        "{reason}"
    );
    assert_eq!(
        f.env.chunk_api.create_calls.load(Ordering::SeqCst),
        4,
        "1 + 3 retries"
    );
    assert_eq!(
        job_file_statuses(&f.job.env),
        vec!["failed"],
        "later files not started"
    );
    assert_eq!(created_job_files(&f), 1);
    assert!(
        uploading_job_files(&f).is_empty(),
        "no job file left uploading"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, BackupResult::FileFailed { .. }))
    );
}

/// The job file was created on the server but the answer was lost. Creating
/// it again would leave a second job file, so the call is not repeated: the
/// job fails with the interruption reason after one call. (The server's row is
/// unknown to the device; it is left for the stale-job cleanup.)
#[tokio::test]
async fn create_job_file_is_not_repeated_when_it_may_have_reached_the_server() {
    let f = flaky_fixture(
        2,
        FaultQueue::repeat(Fault::AppliedThenClosed, 1),
        FaultQueue::default(),
    )
    .await;
    let (result, _) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    let error = result.expect_err("the job fails");
    assert!(is_connection_interrupted(&error), "{error}");
    assert_eq!(create_job_file_calls(&f), 1, "never sent twice");
    assert_eq!(created_job_files(&f), 1, "no second job file");
}

/// A server error (500) is an answer, not a network failure: it is never
/// retried, and fails as before (a job file create stops the job with the
/// server's error; a chunk registration fails only that file).
#[tokio::test]
async fn server_errors_are_not_retried() {
    let f = flaky_fixture(
        2,
        FaultQueue::repeat(Fault::Server500, 1),
        FaultQueue::default(),
    )
    .await;
    let (result, _) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    let error = result.expect_err("the job fails");
    assert!(!is_connection_interrupted(&error), "{error}");
    assert_eq!(create_job_file_calls(&f), 1);

    let f = flaky_fixture(
        2,
        FaultQueue::default(),
        FaultQueue::repeat(Fault::Server500, 1),
    )
    .await;
    let (result, _) = run_flaky_job(&f, &NO_WAIT, &CancellationToken::new()).await;
    assert!(
        result.is_ok(),
        "one failed file does not fail the job: {result:?}"
    );
    assert_eq!(
        f.env.chunk_api.create_calls.load(Ordering::SeqCst),
        2,
        "no retry"
    );
    assert_eq!(job_file_statuses(&f.job.env), vec!["failed", "completed"]);
    assert!(uploading_job_files(&f).is_empty());
}

/// Pressing Stop while a chunk registration waits for its retry ends the job
/// promptly as cancelled, with the file in progress marked failed.
#[tokio::test]
async fn cancel_during_an_api_retry_wait_stops_promptly() {
    static LONG: [Duration; 3] = [Duration::from_secs(60); 3];
    let f = flaky_fixture(
        2,
        FaultQueue::default(),
        FaultQueue::repeat(Fault::NotSent, 10),
    )
    .await;
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    let calls = f.env.chunk_api.create_calls.clone();
    // Cancel as soon as the first chunk registration has failed.
    let watcher = tokio::spawn(async move {
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        canceller.cancel();
    });
    let started = Instant::now();
    let (result, events) =
        tokio::time::timeout(Duration::from_secs(10), run_flaky_job(&f, &LONG, &cancel))
            .await
            .expect("cancel must stop the retry wait promptly");
    let _ = watcher.await;
    assert!(result.is_ok(), "a cancel is not an error: {result:?}");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(matches!(
        events.last(),
        Some(BackupResult::Cancelled { files_completed: 0 })
    ));
    assert_eq!(
        f.env.chunk_api.create_calls.load(Ordering::SeqCst),
        1,
        "no attempt after the cancel"
    );
    assert_eq!(job_file_statuses(&f.job.env), vec!["failed"]);
    assert!(uploading_job_files(&f).is_empty());
    let jobs = f
        .job
        .env
        .backup_job_api
        .completed_jobs
        .lock()
        .unwrap()
        .clone();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0].error_message.as_deref(),
        Some(BACKUP_CANCELLED_MESSAGE)
    );
}

/// Pressing Stop while a job file create waits for its retry ends the job as
/// cancelled; no job file exists, so none is left `uploading`.
#[tokio::test]
async fn cancel_during_a_create_job_file_retry_wait_stops_promptly() {
    static LONG: [Duration; 3] = [Duration::from_secs(60); 3];
    let f = flaky_fixture(
        2,
        FaultQueue::repeat(Fault::NotSent, 10),
        FaultQueue::default(),
    )
    .await;
    let cancel = CancellationToken::new();
    let canceller = cancel.clone();
    let calls = f.env.backup_job_api.create_job_file_calls.clone();
    let watcher = tokio::spawn(async move {
        while calls.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        canceller.cancel();
    });
    let (result, events) =
        tokio::time::timeout(Duration::from_secs(10), run_flaky_job(&f, &LONG, &cancel))
            .await
            .expect("cancel must stop the retry wait promptly");
    let _ = watcher.await;
    assert!(result.is_ok(), "{result:?}");
    assert!(matches!(
        events.last(),
        Some(BackupResult::Cancelled { files_completed: 0 })
    ));
    assert_eq!(create_job_file_calls(&f), 1);
    assert_eq!(created_job_files(&f), 0);
}
