use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::email_template::application,
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::email_template::*;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    routing::get,
};

pub fn protected_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/", get(list_handler::<C>).post(create_handler::<C>))
        .route(
            "/{id}",
            get(get_handler::<C>)
                .put(update_handler::<C>)
                .delete(delete_handler::<C>),
        )
}

async fn list_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
) -> WebAppResult<Json<EmailTemplateListResponse>> {
    let templates = application::list_all(&env).await?;
    Ok(Json(EmailTemplateListResponse { templates }))
}

async fn get_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Path(id): Path<uuid::Uuid>,
) -> WebAppResult<Json<EmailTemplateResponse>> {
    let template = application::get_by_id(&env, id).await?;
    Ok(Json(template))
}

async fn create_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(_ctx): Extension<AuthContext>,
    Json(req): Json<CreateEmailTemplateRequest>,
) -> WebAppResult<Json<EmailTemplateResponse>> {
    let template = application::create_template(&env, req).await?;
    Ok(Json(template))
}

async fn update_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(_ctx): Extension<AuthContext>,
    Path(id): Path<uuid::Uuid>,
    Json(mut req): Json<UpdateEmailTemplateRequest>,
) -> WebAppResult<Json<EmailTemplateResponse>> {
    req.id = id;
    let template = application::update_template(&env, req).await?;
    Ok(Json(template))
}

async fn delete_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(_ctx): Extension<AuthContext>,
    Path(id): Path<uuid::Uuid>,
) -> WebAppResult<Json<DeleteEmailTemplateResponse>> {
    application::delete_template(&env, id).await?;
    Ok(Json(DeleteEmailTemplateResponse { success: true }))
}
