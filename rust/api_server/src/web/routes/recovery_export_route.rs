//! Recovery export routes (server-free recovery).
//!
//! `POST /api/recovery_export/page` streams the data the desktop app writes into
//! the recovery index on the user's storage, one page at a time. The settings
//! routes read and change the user's "keep a recovery index" switch. The server
//! never gates the export on that switch: the app decides whether to write.

use api_types::recovery_export::{
    GetRecoveryExportSettingsResponse, RecoveryExportPageRequest, RecoveryExportPageResponse,
    UpdateRecoveryExportSettingsRequest,
};
use axum::{Extension, Json, Router, extract::State, routing::post};

use crate::{
    app_env::AppEnv,
    core::recovery_export::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};

/// Routes nested under `/api/recovery_export` (authenticated).
pub fn create_router() -> Router<AppEnv> {
    Router::new()
        .route("/page", post(page_handler))
        .route("/settings", post(get_settings_handler))
        .route("/settings/update", post(update_settings_handler))
}

/// One export page of a storage the caller owns; 404 for any other storage.
async fn page_handler(
    State(env): State<AppEnv>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<RecoveryExportPageRequest>,
) -> WebAppResult<Json<RecoveryExportPageResponse>> {
    let response = application::export_page(env, ctx.user_id, request).await?;
    Ok(Json(response))
}

/// The caller's recovery export setting (no request body, like GC retention).
async fn get_settings_handler(
    State(env): State<AppEnv>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<GetRecoveryExportSettingsResponse>> {
    let response = application::get_settings(env, ctx.user_id).await?;
    Ok(Json(response))
}

/// Turns the caller's recovery export setting on or off.
async fn update_settings_handler(
    State(env): State<AppEnv>,
    Extension(ctx): Extension<AuthContext>,
    Json(request): Json<UpdateRecoveryExportSettingsRequest>,
) -> WebAppResult<Json<()>> {
    application::update_settings(env, ctx.user_id, request).await?;
    Ok(Json(()))
}
