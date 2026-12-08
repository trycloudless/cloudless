use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::gc::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::gc::{
    ConfirmChunkDeletionsRequest, ConfirmChunkDeletionsResponse, GcCollectRequest,
    GcCollectResponse, GcRunDetailResponse, GetGcRunDetailRequest, GetRetentionSettingsResponse,
    ListGcRunsRequest, ListGcRunsResponse, UpdateRetentionSettingsRequest,
};
use axum::{Extension, Json, Router, extract::State, routing::post};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/collect", post(collect_handler::<C>))
        .route(
            "/confirm_chunk_deletions",
            post(confirm_chunk_deletions_handler::<C>),
        )
        .route("/list_runs", post(list_runs_handler::<C>))
        .route("/run_detail", post(run_detail_handler::<C>))
        .route(
            "/retention_settings",
            post(get_retention_settings_handler::<C>),
        )
        .route(
            "/update_retention_settings",
            post(update_retention_settings_handler::<C>),
        )
}

async fn collect_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(_request): Json<GcCollectRequest>,
) -> WebAppResult<Json<GcCollectResponse>> {
    let response = application::collect(env, ctx.user_id).await?;
    Ok(Json(response))
}

async fn confirm_chunk_deletions_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<ConfirmChunkDeletionsRequest>,
) -> WebAppResult<Json<ConfirmChunkDeletionsResponse>> {
    let response = application::confirm_chunk_deletions(env, ctx.user_id, request).await?;
    Ok(Json(response))
}

async fn list_runs_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<ListGcRunsRequest>,
) -> WebAppResult<Json<ListGcRunsResponse>> {
    let response = application::list_gc_runs(env, ctx.user_id, request).await?;
    Ok(Json(response))
}

async fn run_detail_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<GetGcRunDetailRequest>,
) -> WebAppResult<Json<GcRunDetailResponse>> {
    let response = application::get_gc_run_detail(env, ctx.user_id, request).await?;
    Ok(Json(response))
}

async fn get_retention_settings_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<GetRetentionSettingsResponse>> {
    let response = application::get_retention_settings(env, ctx.user_id).await?;
    Ok(Json(response))
}

async fn update_retention_settings_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<UpdateRetentionSettingsRequest>,
) -> WebAppResult<Json<()>> {
    application::update_retention_settings(env, ctx.user_id, request).await?;
    Ok(Json(()))
}
