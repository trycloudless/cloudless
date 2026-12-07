use crate::core::ports::capabilities::CapabilityProvider;
use crate::{
    app_env::AppEnv,
    core::{
        ports::UserRepo,
        subscription::{application, payment_application},
    },
    web::{routes::AuthContext, web_app_error::WebAppResult},
};
use api_types::subscription::{
    CheckoutStatusResponse, CreateCheckoutRequest, CreateCheckoutResponse, CreatePortalResponse,
    SubscriptionHistoryResponse,
};
use api_types::user::UserRole;
use axum::{
    Extension, Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::get,
    routing::post,
};

/// Protected routes always mounted regardless of billing mode: subscription
/// history and checkout session polling (harmless when billing is disabled).
/// What the account may do is served by `/api/account/capabilities` instead.
pub fn protected_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/history", get(get_history_handler::<C>))
        .route(
            "/checkout/{checkout_id}/status",
            get(checkout_status_handler::<C>),
        )
}

/// Payment routes, mounted only when `RouterOptions::enable_checkout_routes`
/// is set (hosted deployments). The public server never mounts them, so
/// callers receive 404.
pub fn payment_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new()
        .route("/checkout", post(checkout_handler::<C>))
        .route("/portal", post(portal_handler::<C>))
}

/// Admin routes (behind jwt_auth middleware — caller must hold SuperAdmin role).
pub fn admin_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new().route("/{user_id}/reconcile", post(reconcile_handler::<C>))
}

async fn reconcile_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Path(user_id): Path<uuid::Uuid>,
) -> WebAppResult<StatusCode> {
    let caller = env.user_repo.find_by_id(ctx.user_id).await?;
    if caller.role != UserRole::SuperAdmin {
        return Err(crate::core::CoreError::forbidden(
            "Super admin access required",
        ));
    }
    payment_application::reconcile_subscription(&env, user_id).await?;
    Ok(StatusCode::OK)
}

/// Get the current user's full subscription change history.
async fn get_history_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<SubscriptionHistoryResponse>> {
    let resp = application::get_history(&env, ctx.user_id).await?;
    Ok(Json(resp))
}

/// Create a hosted checkout session for the requested tier with the active payment provider.
///
/// The client opens the returned `checkout_url` in the system browser.
/// Entitlement changes happen only after webhook delivery.
async fn checkout_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Json(req): Json<CreateCheckoutRequest>,
) -> WebAppResult<Json<CreateCheckoutResponse>> {
    let user = env.user_repo.find_by_id(ctx.user_id).await?;
    let resp =
        payment_application::create_checkout(&env, ctx.user_id, user.email, user.name, req.tier)
            .await?;
    Ok(Json(resp))
}

/// Create a customer portal session with the active payment provider.
///
/// The client opens the returned `portal_url` in the system browser.
async fn portal_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
) -> WebAppResult<Json<CreatePortalResponse>> {
    let resp = payment_application::create_portal(&env, ctx.user_id).await?;
    Ok(Json(resp))
}

/// Return the current status of a checkout session.
///
/// Used by the billing return page to show real-time feedback instead of a
/// static "processing" message. Scoped to the authenticated user's own sessions.
async fn checkout_status_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    Extension(ctx): Extension<AuthContext>,
    Path(checkout_id): Path<uuid::Uuid>,
) -> WebAppResult<Json<CheckoutStatusResponse>> {
    use crate::core::ports::SubscriptionRepo;
    let status = env
        .subscription_repo
        .get_checkout_session_status(checkout_id, ctx.user_id)
        .await?
        .unwrap_or_else(|| "pending".to_string());
    Ok(Json(CheckoutStatusResponse { status }))
}
