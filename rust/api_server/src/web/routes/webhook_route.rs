use std::collections::HashMap;

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};

use crate::core::ports::capabilities::CapabilityProvider;
use crate::{app_env::AppEnv, core::subscription::payment_application};

/// Public routes — no JWT auth middleware.
///
/// The path stays `/dodo` because it is the URL registered in the Dodo
/// dashboard for the hosted service; the handler itself is provider-agnostic.
pub fn create_router<C: CapabilityProvider>() -> Router<AppEnv<C>> {
    Router::new().route("/dodo", post(billing_webhook_handler::<C>))
}

/// Receive a payment-provider webhook event.
///
/// Uses raw `Bytes` to preserve the exact body for HMAC verification.
/// Converts headers to a plain `HashMap<String, String>` before passing to
/// the application layer — the active `PaymentWebhookVerifier` extracts only
/// the headers it needs.
/// Responds 200 quickly; heavy processing runs in a background task.
async fn billing_webhook_handler<C: CapabilityProvider>(
    State(env): State<AppEnv<C>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, crate::core::CoreError> {
    // Convert axum HeaderMap to a plain HashMap for the provider-agnostic verifier.
    let headers: HashMap<String, String> = headers
        .iter()
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| (name.as_str().to_lowercase(), v.to_string()))
        })
        .collect();

    payment_application::handle_webhook(&env, headers, &body).await?;

    Ok(StatusCode::OK)
}
