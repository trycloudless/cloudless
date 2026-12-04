use api_types::restore_job::{
    AbandonStaleRestoreJobsRequest, AbandonStaleRestoreJobsResponse, CompleteRestoreJobFileRequest,
    CompleteRestoreJobRequest, CreateRestoreJobFileRequest, CreateRestoreJobFileResponse,
    CreateRestoreJobRequest, CreateRestoreJobResponse, GetLatestRestoreJobResponse,
    GetRestoreJobDetailRequest, GetRestoreJobDetailResponse, GetResumableRestoreJobRequest,
    GetResumableRestoreJobResponse, ListRestoreJobsRequest, ListRestoreJobsResponse,
    ResumeRestoreJobRequest, ResumeRestoreJobResponse,
};
use async_trait::async_trait;

use crate::ports::api::ApiResult;

#[async_trait]
pub trait RestoreJobApiPort: Send + Sync {
    async fn create_job(&self, req: CreateRestoreJobRequest)
    -> ApiResult<CreateRestoreJobResponse>;
    async fn create_job_file(
        &self,
        req: CreateRestoreJobFileRequest,
    ) -> ApiResult<CreateRestoreJobFileResponse>;
    async fn complete_job_file(&self, req: CompleteRestoreJobFileRequest) -> ApiResult<()>;
    async fn complete_job(&self, req: CompleteRestoreJobRequest) -> ApiResult<()>;
    async fn list_jobs(&self, req: ListRestoreJobsRequest) -> ApiResult<ListRestoreJobsResponse>;
    async fn get_job_detail(
        &self,
        req: GetRestoreJobDetailRequest,
    ) -> ApiResult<GetRestoreJobDetailResponse>;
    async fn get_latest_job(&self) -> ApiResult<GetLatestRestoreJobResponse>;
    /// This device's most recent interrupted restore job, if any (for the resume prompt).
    async fn get_resumable_job(
        &self,
        req: GetResumableRestoreJobRequest,
    ) -> ApiResult<GetResumableRestoreJobResponse>;
    /// Marks this device's leftover 'running' jobs 'interrupted'. Once per app start.
    async fn abandon_stale_jobs(
        &self,
        req: AbandonStaleRestoreJobsRequest,
    ) -> ApiResult<AbandonStaleRestoreJobsResponse>;
    /// Claims an interrupted job for resuming (409 if it isn't interrupted).
    async fn resume_job(&self, req: ResumeRestoreJobRequest)
    -> ApiResult<ResumeRestoreJobResponse>;
}
