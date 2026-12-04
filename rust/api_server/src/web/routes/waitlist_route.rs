//! Public waitlist endpoint: `POST /api/waitlist/signup`.
//!
//! Unauthenticated by design (pre-launch marketing form). Only a create endpoint
//! exists; there is no public read, list or delete route.

use api_types::waitlist::{JoinWaitlistRequest, JoinWaitlistResponse};
use axum::{Json, Router, extract::DefaultBodyLimit, extract::State, routing::post};

use crate::{app_env::AppEnv, core::waitlist::application, web::web_app_error::WebAppResult};

/// Maximum accepted request body for a signup, in bytes.
///
/// Caps are in characters, so the largest valid request (every field at its cap,
/// all 4-byte UTF-8 where allowed) is about 18 KiB of JSON. 32 KiB leaves headroom
/// while stopping oversized bodies long before axum's 2 MiB default.
pub const WAITLIST_BODY_LIMIT_BYTES: usize = 32 * 1024;

/// Public routes — mounted outside the JWT middleware.
pub fn public_router() -> Router<AppEnv> {
    Router::new()
        .route("/signup", post(join_waitlist_handler))
        .layer(DefaultBodyLimit::max(WAITLIST_BODY_LIMIT_BYTES))
}

/// Records a waitlist signup. Returns `200 {"accepted":true}` for both new and repeat
/// signups, `400` for invalid input, `413` for oversized bodies and `422` for
/// bodies that are not the expected JSON shape.
async fn join_waitlist_handler(
    State(env): State<AppEnv>,
    Json(req): Json<JoinWaitlistRequest>,
) -> WebAppResult<Json<JoinWaitlistResponse>> {
    let response = application::join_waitlist(&env, req).await?;
    Ok(Json(response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::waitlist::{
        WAITLIST_CONSENT_VERSION_MAX_LEN, WAITLIST_EMAIL_MAX_LEN, WAITLIST_LANDING_PATH_MAX_LEN,
        WAITLIST_LANGUAGE_MAX_LEN, WAITLIST_REFERRER_MAX_LEN, WAITLIST_USER_AGENT_MAX_LEN,
        WAITLIST_UTM_MAX_LEN, WaitlistComputer,
    };

    /// Guards the body limit against future field-cap increases: a request with
    /// every field at its maximum length must still fit under the limit, otherwise
    /// legitimate signups would get 413. Free-text fields use a 4-byte character
    /// (worst case UTF-8); ASCII-only fields (email, consent, language) use ASCII.
    #[test]
    fn body_limit_fits_largest_valid_request() {
        let wide = |n: usize| Some("😀".repeat(n));
        let max = JoinWaitlistRequest {
            email: "e".repeat(WAITLIST_EMAIL_MAX_LEN),
            computer: Some(WaitlistComputer::Windows),
            consent_version: "c".repeat(WAITLIST_CONSENT_VERSION_MAX_LEN),
            utm_source: wide(WAITLIST_UTM_MAX_LEN),
            utm_medium: wide(WAITLIST_UTM_MAX_LEN),
            utm_campaign: wide(WAITLIST_UTM_MAX_LEN),
            utm_content: wide(WAITLIST_UTM_MAX_LEN),
            utm_term: wide(WAITLIST_UTM_MAX_LEN),
            referrer: wide(WAITLIST_REFERRER_MAX_LEN),
            landing_path: wide(WAITLIST_LANDING_PATH_MAX_LEN),
            user_agent: wide(WAITLIST_USER_AGENT_MAX_LEN),
            language: Some("g".repeat(WAITLIST_LANGUAGE_MAX_LEN)),
        };
        let size = serde_json::to_vec(&max).unwrap().len();
        assert!(
            size < WAITLIST_BODY_LIMIT_BYTES,
            "largest valid request is {size} bytes, limit is {WAITLIST_BODY_LIMIT_BYTES}"
        );
    }
}
