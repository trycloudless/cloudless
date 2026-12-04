//! Finding and discarding interrupted restores (the "Resume interrupted restore?"
//! prompt). Resuming itself is `restore_job::resume_restore`.
//!
//! A restore whose app was closed, or whose connection dropped, leaves its job
//! 'running' on the server. At app start nothing can be running for this device, so
//! those jobs are moved to 'interrupted' and offered for resume.

use api_types::restore_job::{
    AbandonStaleRestoreJobsRequest, CompleteRestoreJobRequest, GetResumableRestoreJobRequest,
    InterruptedRestoreSummary,
};
use tracing::info;
use uuid::Uuid;

use crate::{
    applications::restore::resume::interrupted_restore_summary, model::base::AppResult,
    ports::api::restore_job_api_port::RestoreJobApiPort,
};

/// Returns this device's most recent interrupted restore, if any.
///
/// `abandon_stale` must be true only once per app process, before any restore has
/// started in it: it marks this device's 'running' jobs 'interrupted', which would be
/// wrong for a restore that is live right now.
pub async fn find_interrupted_restore<A: RestoreJobApiPort>(
    api: &A,
    device_id: Uuid,
    abandon_stale: bool,
) -> AppResult<Option<InterruptedRestoreSummary>> {
    if abandon_stale {
        let abandoned = api
            .abandon_stale_jobs(AbandonStaleRestoreJobsRequest { device_id })
            .await?;
        info!(
            count = abandoned.count,
            "Marked stale restore jobs as interrupted"
        );
    }
    let resumable = api
        .get_resumable_job(GetResumableRestoreJobRequest { device_id })
        .await?;
    Ok(resumable.job.as_ref().map(interrupted_restore_summary))
}

/// The user chose not to resume: the job is closed as failed with a clear reason, so
/// it stops being offered and its history still shows what was left unrestored.
pub async fn discard_interrupted_restore<A: RestoreJobApiPort>(
    api: &A,
    job_id: Uuid,
) -> AppResult<()> {
    api.complete_job(CompleteRestoreJobRequest {
        id: job_id,
        status: "failed".to_string(),
        error_message: Some("Interrupted restore discarded by user".to_string()),
    })
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use api_types::restore_job::{
        AbandonStaleRestoreJobsResponse, CompleteRestoreJobFileRequest,
        CreateRestoreJobFileRequest, CreateRestoreJobFileResponse, CreateRestoreJobRequest,
        CreateRestoreJobResponse, GetLatestRestoreJobResponse, GetRestoreJobDetailRequest,
        GetRestoreJobDetailResponse, GetResumableRestoreJobResponse, ListRestoreJobsRequest,
        ListRestoreJobsResponse, RestoreJobSummary, ResumableRestoreJob, ResumableRestoreJobFile,
        ResumeRestoreJobRequest, ResumeRestoreJobResponse,
    };
    use async_trait::async_trait;
    use chrono::Utc;

    use super::*;
    use crate::ports::api::{ApiClientError, ApiResult};

    /// Records the calls this module makes; everything else is unused here.
    #[derive(Default)]
    struct MockRestoreJobApi {
        calls: Mutex<Vec<String>>,
        resumable: Option<ResumableRestoreJob>,
        completed: Mutex<Vec<CompleteRestoreJobRequest>>,
    }

    /// Error for port methods these tests never expect to be called.
    fn unused<T>() -> ApiResult<T> {
        Err(ApiClientError::InvalidUrl("not used in this test".into()))
    }

    #[async_trait]
    impl RestoreJobApiPort for MockRestoreJobApi {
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
        async fn complete_job_file(&self, _: CompleteRestoreJobFileRequest) -> ApiResult<()> {
            unused()
        }
        async fn complete_job(&self, req: CompleteRestoreJobRequest) -> ApiResult<()> {
            self.calls.lock().expect("lock").push("complete_job".into());
            self.completed.lock().expect("lock").push(req);
            Ok(())
        }
        async fn list_jobs(&self, _: ListRestoreJobsRequest) -> ApiResult<ListRestoreJobsResponse> {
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
            self.calls
                .lock()
                .expect("lock")
                .push("get_resumable_job".into());
            Ok(GetResumableRestoreJobResponse {
                job: self.resumable.clone(),
            })
        }
        async fn abandon_stale_jobs(
            &self,
            _: AbandonStaleRestoreJobsRequest,
        ) -> ApiResult<AbandonStaleRestoreJobsResponse> {
            self.calls
                .lock()
                .expect("lock")
                .push("abandon_stale_jobs".into());
            Ok(AbandonStaleRestoreJobsResponse { count: 1 })
        }
        async fn resume_job(
            &self,
            _: ResumeRestoreJobRequest,
        ) -> ApiResult<ResumeRestoreJobResponse> {
            unused()
        }
    }

    /// An interrupted job with one 9-byte pending file.
    fn interrupted_job() -> ResumableRestoreJob {
        ResumableRestoreJob {
            job: RestoreJobSummary {
                id: Uuid::now_v7(),
                backup_config_id: Uuid::now_v7(),
                overwrite_behavior: "skip_if_exists".into(),
                destination_type: "original_path".into(),
                destination_storage_id: None,
                destination_prefix: None,
                status: "interrupted".into(),
                total_files: 3,
                original_bytes: 30,
                restored_bytes: 20,
                started_at: Utc::now(),
                completed_at: None,
            },
            pending_files: vec![ResumableRestoreJobFile {
                id: Uuid::now_v7(),
                remote_file_version_id: Uuid::now_v7(),
                version: 1,
                encrypted_name: vec![1],
                name_nonce: vec![2],
                original_size: 9,
            }],
        }
    }

    /// First check of the process: stale jobs are abandoned *before* the lookup, so a
    /// job left 'running' by the previous app run is found as interrupted.
    #[tokio::test]
    async fn first_check_abandons_stale_jobs_then_looks_up() {
        let job = interrupted_job();
        let api = MockRestoreJobApi {
            resumable: Some(job.clone()),
            ..Default::default()
        };

        let summary = find_interrupted_restore(&api, Uuid::now_v7(), true)
            .await
            .expect("ok")
            .expect("a job to resume");

        assert_eq!(
            *api.calls.lock().expect("lock"),
            vec!["abandon_stale_jobs", "get_resumable_job"]
        );
        assert_eq!(summary.job_id, job.job.id);
        assert_eq!(summary.pending_files, 1);
        assert_eq!(summary.pending_bytes, 9);
    }

    /// Later checks in the same process never abandon: a restore may be live now.
    #[tokio::test]
    async fn later_checks_do_not_abandon() {
        let api = MockRestoreJobApi::default();

        let summary = find_interrupted_restore(&api, Uuid::now_v7(), false)
            .await
            .expect("ok");

        assert!(summary.is_none());
        assert_eq!(*api.calls.lock().expect("lock"), vec!["get_resumable_job"]);
    }

    /// Discarding closes the job as failed with a reason the history can show.
    #[tokio::test]
    async fn discard_marks_job_failed_with_reason() {
        let api = MockRestoreJobApi::default();
        let job_id = Uuid::now_v7();

        discard_interrupted_restore(&api, job_id).await.expect("ok");

        let completed = api.completed.lock().expect("lock");
        assert_eq!(completed.len(), 1);
        assert_eq!(completed[0].id, job_id);
        assert_eq!(completed[0].status, "failed");
        assert!(
            completed[0]
                .error_message
                .as_deref()
                .is_some_and(|m| m.contains("discarded"))
        );
    }
}
