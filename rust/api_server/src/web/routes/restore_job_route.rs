use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::restore_job::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::restore_job::{
    AbandonStaleRestoreJobsRequest, AbandonStaleRestoreJobsResponse, CompleteRestoreJobFileRequest,
    CompleteRestoreJobRequest, CreateRestoreJobFileRequest, CreateRestoreJobFileResponse,
    CreateRestoreJobRequest, CreateRestoreJobResponse, GetLatestRestoreJobResponse,
    GetRestoreJobDetailRequest, GetRestoreJobDetailResponse, GetResumableRestoreJobRequest,
    GetResumableRestoreJobResponse, ListRestoreJobsRequest, ListRestoreJobsResponse,
    ResumeRestoreJobRequest, ResumeRestoreJobResponse,
};
use axum::{
    Extension, Json, Router,
    extract::State,
    routing::{get, post},
};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/create", post(create_job::<C>))
        .route("/file/create", post(create_job_file::<C>))
        .route("/file/complete", post(complete_job_file::<C>))
        .route("/complete", post(complete_job::<C>))
        .route("/list", post(list_jobs::<C>))
        .route("/detail", post(get_job_detail::<C>))
        .route("/latest", get(get_latest_job::<C>))
        .route("/resumable", post(get_resumable_job::<C>))
        .route("/abandon_stale", post(abandon_stale_jobs::<C>))
        .route("/resume", post(resume_job::<C>))
}

async fn create_job<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<CreateRestoreJobRequest>,
) -> WebAppResult<Json<CreateRestoreJobResponse>> {
    let response = application::create_job(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn create_job_file<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<CreateRestoreJobFileRequest>,
) -> WebAppResult<Json<CreateRestoreJobFileResponse>> {
    let response = application::create_job_file(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn complete_job_file<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<CompleteRestoreJobFileRequest>,
) -> WebAppResult<Json<()>> {
    application::complete_job_file(env, ctx.user_id, payload).await?;
    Ok(Json(()))
}

async fn complete_job<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<CompleteRestoreJobRequest>,
) -> WebAppResult<Json<()>> {
    application::complete_job(env, ctx.user_id, payload).await?;
    Ok(Json(()))
}

async fn list_jobs<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<ListRestoreJobsRequest>,
) -> WebAppResult<Json<ListRestoreJobsResponse>> {
    let response = application::list_jobs(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn get_job_detail<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<GetRestoreJobDetailRequest>,
) -> WebAppResult<Json<GetRestoreJobDetailResponse>> {
    let response = application::get_job_detail(env, ctx.user_id, payload.id).await?;
    Ok(Json(response))
}

async fn get_latest_job<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<GetLatestRestoreJobResponse>> {
    let response = application::get_latest_job(env, ctx.user_id).await?;
    Ok(Json(response))
}

async fn get_resumable_job<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<GetResumableRestoreJobRequest>,
) -> WebAppResult<Json<GetResumableRestoreJobResponse>> {
    let response = application::get_resumable_job(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn abandon_stale_jobs<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<AbandonStaleRestoreJobsRequest>,
) -> WebAppResult<Json<AbandonStaleRestoreJobsResponse>> {
    let response = application::abandon_stale_jobs(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn resume_job<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<ResumeRestoreJobRequest>,
) -> WebAppResult<Json<ResumeRestoreJobResponse>> {
    let response = application::resume_job(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}
