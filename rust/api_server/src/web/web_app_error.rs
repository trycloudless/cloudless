use api_types::error::ApiError;
use axum::{
    Json,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::error::Error;

use crate::core::CoreError;

pub type WebAppResult<T> = Result<T, CoreError>;

/// Formats the full error chain: "message -> cause1 -> cause2 -> ..."
pub(crate) fn format_error_chain(err: &dyn Error) -> String {
    let mut chain = err.to_string();
    let mut current = err.source();
    while let Some(cause) = current {
        chain.push_str(" -> ");
        chain.push_str(&cause.to_string());
        current = cause.source();
    }
    chain
}

impl IntoResponse for CoreError {
    fn into_response(self) -> Response {
        let error_chain = format_error_chain(&self);

        let (status, api_error) = match &self {
            CoreError::NotFound { message, .. } => {
                tracing::warn!(error = %error_chain, "Not found");
                (
                    StatusCode::NOT_FOUND,
                    ApiError::NotFound {
                        resource: message.clone(),
                    },
                )
            }
            CoreError::Validation { message, .. } => {
                tracing::warn!(error = %error_chain, "Validation error");
                (
                    StatusCode::BAD_REQUEST,
                    ApiError::Validation {
                        message: message.clone(),
                    },
                )
            }
            CoreError::Authentication { .. } => {
                tracing::warn!(error = %error_chain, "Authentication error");
                (StatusCode::UNAUTHORIZED, ApiError::Unauthorized)
            }
            CoreError::Forbidden { .. } => {
                tracing::warn!(error = %error_chain, "Forbidden");
                (StatusCode::FORBIDDEN, ApiError::Forbidden)
            }
            CoreError::Conflict {
                message,
                code,
                latest_version,
                ..
            } => {
                tracing::warn!(error = %error_chain, code = ?code, "Conflict");
                (
                    StatusCode::CONFLICT,
                    ApiError::Conflict {
                        message: message.clone(),
                        code: *code,
                        latest_version: *latest_version,
                    },
                )
            }
            CoreError::LimitReached {
                limit,
                allowed,
                message,
                upgrade_url,
            } => {
                tracing::info!(limit = ?limit, allowed = ?allowed, "Limit reached");
                (
                    StatusCode::CONFLICT,
                    ApiError::LimitReached {
                        limit: *limit,
                        allowed: *allowed,
                        message: message.clone(),
                        upgrade_url: upgrade_url.clone(),
                    },
                )
            }
            CoreError::Database { .. } => {
                tracing::error!(error = %error_chain, "Database error");
                (StatusCode::INTERNAL_SERVER_ERROR, ApiError::Internal)
            }
            CoreError::ExternalService { .. } => {
                tracing::error!(error = %error_chain, "External service error");
                (StatusCode::BAD_GATEWAY, ApiError::Internal)
            }
            CoreError::Internal { .. } => {
                tracing::error!(error = %error_chain, "Internal error");
                (StatusCode::INTERNAL_SERVER_ERROR, ApiError::Internal)
            }
        };

        (status, Json(api_error)).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::capabilities::LimitKind;
    use api_types::error::ConflictCode;

    /// A limit refusal becomes HTTP 409 with the `LimitReached` body, keeping
    /// the server's message and upgrade URL.
    #[tokio::test]
    async fn limit_reached_maps_to_409_with_body() {
        let resp = CoreError::limit_reached(
            LimitKind::MaxDevices,
            Some(1),
            Some("One computer.".into()),
            Some("https://example.com/up".into()),
        )
        .into_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .expect("body");
        let json: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(json["type"], "LimitReached");
        assert_eq!(json["data"]["limit"], "max_devices");
        assert_eq!(json["data"]["allowed"], 1);
        assert_eq!(json["data"]["message"], "One computer.");
        assert_eq!(json["data"]["upgrade_url"], "https://example.com/up");
    }

    /// Reads a response body as JSON.
    async fn body_json(resp: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .expect("body");
        serde_json::from_slice(&bytes).expect("json")
    }

    /// A base_version conflict becomes HTTP 409 with the unchanged message
    /// (what older clients match on) plus the code and the server's latest
    /// version (what newer clients use).
    #[tokio::test]
    async fn coded_conflict_maps_to_409_with_code_and_latest_version() {
        let resp =
            CoreError::coded_conflict(ConflictCode::BaseVersionMismatch, Some(4)).into_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let json = body_json(resp).await;
        assert_eq!(json["type"], "Conflict");
        assert_eq!(
            json["data"]["message"],
            api_types::error::BASE_VERSION_MISMATCH_MESSAGE
        );
        assert_eq!(json["data"]["code"], "base_version_mismatch");
        assert_eq!(json["data"]["latest_version"], 4);
    }

    /// A conflict without a code keeps the exact body older servers sent:
    /// only `message`, no `code` or `latest_version` keys.
    #[tokio::test]
    async fn plain_conflict_body_is_unchanged() {
        let resp = CoreError::conflict("busy").into_response();
        assert_eq!(resp.status(), StatusCode::CONFLICT);
        let json = body_json(resp).await;
        assert_eq!(
            json,
            serde_json::json!({"type": "Conflict", "data": {"message": "busy"}})
        );
    }

    /// NotFound becomes HTTP 404 with the `NotFound` body the client parses into
    /// `AppError::NotFound`; the device lookup relies on this to tell the desktop
    /// app that a computer is not registered yet.
    #[tokio::test]
    async fn not_found_maps_to_404_with_body() {
        let resp = CoreError::not_found("device not found").into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let json = body_json(resp).await;
        assert_eq!(
            json,
            serde_json::json!({"type": "NotFound", "data": {"resource": "device not found"}})
        );
        // The same body must parse back into the shared error type.
        let parsed: api_types::error::ApiError =
            serde_json::from_value(json).expect("client parses the body");
        assert!(matches!(
            parsed,
            api_types::error::ApiError::NotFound { .. }
        ));
    }

    /// A coded conflict for a file with no versions omits `latest_version`.
    #[tokio::test]
    async fn coded_conflict_without_latest_version_omits_it() {
        let resp =
            CoreError::coded_conflict(ConflictCode::IdempotencyKeyReused, None).into_response();
        let json = body_json(resp).await;
        assert_eq!(json["data"]["code"], "idempotency_key_reused");
        assert!(json["data"].get("latest_version").is_none());
    }
}
