use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::local_device::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::local_device::{
    CreateLocalDeviceRequest, CreateLocalDeviceResponse, GetLocalDeviceByPhysicalIdRequest,
    GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
    GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ListDevicesByPlatformRequest,
    ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
};
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, header::USER_AGENT},
    routing::post,
};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/create", post(create_local_device::<C>))
        .route("/get", post(get_local_device::<C>))
        .route("/get-or-create", post(get_or_create_local_device::<C>))
        .route("/list-by-platform", post(list_devices_by_platform::<C>))
        .route("/list-all", post(list_all_devices::<C>))
        .route("/replace", post(replace_local_device::<C>))
}

async fn create_local_device<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<CreateLocalDeviceRequest>,
) -> WebAppResult<Json<CreateLocalDeviceResponse>> {
    let user = application::create_local_device(env, ctx.user_id, payload).await?;
    Ok(Json(user))
}

async fn get_local_device<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<GetLocalDeviceByPhysicalIdRequest>,
) -> WebAppResult<Json<GetLocalDeviceByPhysicalIdResponse>> {
    let device = application::get_by_physical_id(env, ctx.user_id, payload).await?;
    Ok(Json(device))
}

async fn get_or_create_local_device<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<GetOrCreateLocalDeviceRequest>,
) -> WebAppResult<Json<GetOrCreateLocalDeviceResponse>> {
    let device = application::get_or_create(env, ctx.user_id, payload).await?;
    Ok(Json(device))
}

async fn list_devices_by_platform<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<ListDevicesByPlatformRequest>,
) -> WebAppResult<Json<ListDevicesByPlatformResponse>> {
    let response = application::list_by_platform(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn list_all_devices<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<ListAllDevicesResponse>> {
    let response = application::list_all(env, ctx.user_id).await?;
    Ok(Json(response))
}

/// `POST /api/local_device/replace`: retire one of the user's computers and register
/// this machine in its place (DEV-1). The User-Agent is kept on the security event.
async fn replace_local_device<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    headers: HeaderMap,
    Json(payload): Json<ReplaceLocalDeviceRequest>,
) -> WebAppResult<Json<ReplaceLocalDeviceResponse>> {
    let user_agent = headers
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let response = application::replace_device(env, ctx.user_id, payload, user_agent).await?;
    Ok(Json(response))
}
