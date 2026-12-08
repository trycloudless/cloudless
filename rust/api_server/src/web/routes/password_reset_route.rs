use crate::core::ports::capabilities::CapabilityProvider;
use crate::{app_env::AppEnv, core::password_reset::application, web::web_app_error::WebAppResult};
use api_types::password_reset::*;
use axum::{Json, Router, extract::State, routing::post};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/request", post(request_handler::<C>))
        .route("/confirm", post(confirm_handler::<C>))
}

async fn request_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Json(req): Json<PasswordResetRequest>,
) -> WebAppResult<Json<PasswordResetResponse>> {
    let response = application::request_reset(&env, req).await?;
    Ok(Json(response))
}

async fn confirm_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Json(req): Json<PasswordResetConfirmRequest>,
) -> WebAppResult<Json<PasswordResetConfirmResponse>> {
    let response = application::confirm_reset(&env, req).await?;
    Ok(Json(response))
}
