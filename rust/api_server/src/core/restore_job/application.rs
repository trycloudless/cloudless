use api_types::restore_job::{
    AbandonStaleRestoreJobsRequest, AbandonStaleRestoreJobsResponse, CompleteRestoreJobFileRequest,
    CompleteRestoreJobRequest, CreateRestoreJobFileRequest, CreateRestoreJobFileResponse,
    CreateRestoreJobRequest, CreateRestoreJobResponse, GetLatestRestoreJobResponse,
    GetRestoreJobDetailResponse, GetResumableRestoreJobRequest, GetResumableRestoreJobResponse,
    ListRestoreJobsRequest, ListRestoreJobsResponse, ResumeRestoreJobRequest,
    ResumeRestoreJobResponse,
};
use uuid::Uuid;

use crate::core::{CoreResult, ports::RestoreJobRepo, restore_job::env::RestoreJobEnv};

pub async fn create_job<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: CreateRestoreJobRequest,
) -> CoreResult<CreateRestoreJobResponse> {
    env.restore_job_repo().create_job(user_id, req).await
}

pub async fn create_job_file<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: CreateRestoreJobFileRequest,
) -> CoreResult<CreateRestoreJobFileResponse> {
    env.restore_job_repo().create_job_file(user_id, req).await
}

pub async fn complete_job_file<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: CompleteRestoreJobFileRequest,
) -> CoreResult<()> {
    env.restore_job_repo().complete_job_file(user_id, req).await
}

pub async fn complete_job<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: CompleteRestoreJobRequest,
) -> CoreResult<()> {
    env.restore_job_repo().complete_job(user_id, req).await
}

pub async fn list_jobs<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: ListRestoreJobsRequest,
) -> CoreResult<ListRestoreJobsResponse> {
    env.restore_job_repo().list_jobs(user_id, req).await
}

pub async fn get_job_detail<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    job_id: Uuid,
) -> CoreResult<GetRestoreJobDetailResponse> {
    env.restore_job_repo().get_job_detail(user_id, job_id).await
}

pub async fn get_latest_job<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
) -> CoreResult<GetLatestRestoreJobResponse> {
    env.restore_job_repo().get_latest_job(user_id).await
}

/// Returns the device's most recent interrupted restore job, for the resume prompt.
pub async fn get_resumable_job<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: GetResumableRestoreJobRequest,
) -> CoreResult<GetResumableRestoreJobResponse> {
    env.restore_job_repo().get_resumable_job(user_id, req).await
}

/// Marks the device's leftover 'running' restore jobs as 'interrupted'.
pub async fn abandon_stale_jobs<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: AbandonStaleRestoreJobsRequest,
) -> CoreResult<AbandonStaleRestoreJobsResponse> {
    env.restore_job_repo()
        .abandon_stale_jobs(user_id, req)
        .await
}

/// Claims an interrupted restore job for resuming (interrupted → running).
pub async fn resume_job<E: RestoreJobEnv>(
    env: E,
    user_id: Uuid,
    req: ResumeRestoreJobRequest,
) -> CoreResult<ResumeRestoreJobResponse> {
    env.restore_job_repo().resume_job(user_id, req).await
}
