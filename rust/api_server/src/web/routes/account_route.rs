//! Account-level endpoints that aren't tied to one device or resource.

use axum::{Extension, Json, Router, extract::State, routing::get};

use api_types::capabilities::CapabilitiesResponse;

use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::capabilities::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};

/// Routes under `/api/account` (behind `jwt_auth`).
pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new().route("/capabilities", get(get_capabilities_handler::<C>))
}

/// `GET /api/account/capabilities`: what the signed-in account may do, plus
/// optional plan display data chosen by the server.
async fn get_capabilities_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<CapabilitiesResponse>> {
    let resp = application::get_capabilities(&env, ctx.user_id).await?;
    Ok(Json(resp))
}
