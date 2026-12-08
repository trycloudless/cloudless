use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::encrypted_dek::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::encrypted_dek::{
    GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
    StoreEncryptedDekResponse,
};
use axum::{Extension, Json, Router, extract::State, routing::post};

pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/store", post(store_encrypted_dek::<C>))
        .route("/create", post(create_encrypted_dek::<C>))
        .route("/get", post(get_encrypted_dek::<C>))
}

async fn store_encrypted_dek<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<StoreEncryptedDekRequest>,
) -> WebAppResult<Json<StoreEncryptedDekResponse>> {
    let response = application::store(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

/// `POST /api/encrypted_dek/create`: stores the key only if the account has none
/// of that type yet; `409 Conflict` otherwise (the existing key is unchanged).
/// `/store` keeps its upsert behaviour for older apps and deliberate replacement.
async fn create_encrypted_dek<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<StoreEncryptedDekRequest>,
) -> WebAppResult<Json<StoreEncryptedDekResponse>> {
    let response = application::create(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}

async fn get_encrypted_dek<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(payload): Json<GetEncryptedDekRequest>,
) -> WebAppResult<Json<GetEncryptedDekResponse>> {
    let response = application::get(env, ctx.user_id, payload).await?;
    Ok(Json(response))
}
