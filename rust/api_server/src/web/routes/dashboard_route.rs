use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::dashboard::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::dashboard::GetDashboardStatsResponse;
use axum::{Extension, Json, Router, extract::State, routing::get};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new().route("/stats", get(get_stats::<C>))
}

async fn get_stats<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<GetDashboardStatsResponse>> {
    let response = application::get_stats(env, ctx.user_id).await?;
    Ok(Json(response))
}
