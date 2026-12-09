use serde::{Deserialize, Serialize};
use std::fmt;

use crate::capabilities::LimitKind;

/// Error body returned by every API endpoint, tagged by `type` with the
/// variant's fields under `data`.
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(tag = "type", content = "data")]
pub enum ApiError {
    NotFound {
        resource: String,
    },
    Unauthorized,
    Forbidden,
    Validation {
        message: String,
    },
    /// The request conflicts with the server's state (HTTP 409).
    ///
    /// `message` is always present and is what older clients match on. Servers
    /// from 0.4.2 on also send `code` for the conflicts listed in
    /// [`ConflictCode`], and `latest_version` for a file-version conflict. Both
    /// are left out of the JSON when absent, so older clients and servers see
    /// the same body as before.
    Conflict {
        message: String,
        /// Machine-readable reason; absent from older servers and for
        /// conflicts without a code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code: Option<ConflictCode>,
        /// The server's latest version number of the file, for
        /// [`ConflictCode::BaseVersionMismatch`] and
        /// [`ConflictCode::IdempotencyKeyReused`] on file-version creation.
        /// Absent when the server has no version of the file, and from older
        /// servers.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latest_version: Option<u32>,
    },
    /// The request would go over one of the account's capabilities (HTTP 409).
    /// Clients show `message` (or a plan-free default for `limit`) and offer
    /// `upgrade_url` only when the server sent one.
    LimitReached {
        /// Which capability was hit.
        limit: LimitKind,
        /// The capability's value (count, days or seconds), when it has one.
        #[serde(default)]
        allowed: Option<u32>,
        /// Server-chosen wording; replaces the client's default sentence.
        #[serde(default)]
        message: Option<String>,
        /// Web page where the user can get more; absent on self-hosted servers.
        #[serde(default)]
        upgrade_url: Option<String>,
    },
    Internal, // generic, no details leaked
}

/// Server message for an idempotency key reused with a different request body
/// (file-version and chunk creation). Clients without [`ConflictCode`] support
/// match this text exactly, so it must never change.
pub const IDEMPOTENCY_KEY_REUSED_MESSAGE: &str =
    "idempotency key was already used with a different request";

/// Server message for a file-version `base_version` that is not the file's
/// latest version on the server. Clients without [`ConflictCode`] support match
/// this text exactly, so it must never change.
pub const BASE_VERSION_MISMATCH_MESSAGE: &str =
    "base_version does not match the current server version for this file";

/// Machine-readable reason for an [`ApiError::Conflict`].
///
/// Serialized in snake_case. A code this client doesn't know parses as
/// [`ConflictCode::Unknown`], so a newer server can add codes without breaking
/// older clients that have this field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictCode {
    /// The idempotency key was already used with a different request body.
    IdempotencyKeyReused,
    /// `base_version` is not the file's latest version on the server.
    BaseVersionMismatch,
    /// A code added by a newer server. Never sent by this server.
    #[serde(other)]
    Unknown,
}

impl ConflictCode {
    /// The message the server sends with this code. `Unknown` has none.
    pub fn message(self) -> Option<&'static str> {
        match self {
            ConflictCode::IdempotencyKeyReused => Some(IDEMPOTENCY_KEY_REUSED_MESSAGE),
            ConflictCode::BaseVersionMismatch => Some(BASE_VERSION_MISMATCH_MESSAGE),
            ConflictCode::Unknown => None,
        }
    }
}

impl ApiError {
    /// A conflict with only a message (no code, no latest version), as every
    /// conflict was before codes were added.
    pub fn conflict(message: impl Into<String>) -> Self {
        ApiError::Conflict {
            message: message.into(),
            code: None,
            latest_version: None,
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::NotFound { resource } => {
                write!(f, "The requested {} was not found.", resource)
            }
            ApiError::Unauthorized => {
                write!(f, "Your session has expired. Please sign in again.")
            }
            ApiError::Forbidden => {
                write!(f, "You don't have permission to perform this action.")
            }
            ApiError::Validation { message } => write!(f, "{}", message),
            ApiError::Conflict { message, .. } => write!(f, "{}", message),
            ApiError::LimitReached {
                limit,
                allowed,
                message,
                ..
            } => match message {
                Some(message) => write!(f, "{}", message),
                None => write!(f, "{}", limit.default_message(*allowed)),
            },
            ApiError::Internal => write!(f, "Something went wrong. Please try again."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two conflict messages are byte-identical to what servers and clients
    /// have always sent and matched. Changing either breaks older clients'
    /// version-conflict recovery: never edit these expected strings.
    #[test]
    fn conflict_messages_are_unchanged() {
        assert_eq!(
            IDEMPOTENCY_KEY_REUSED_MESSAGE,
            "idempotency key was already used with a different request"
        );
        assert_eq!(
            BASE_VERSION_MISMATCH_MESSAGE,
            "base_version does not match the current server version for this file"
        );
        assert_eq!(
            ConflictCode::IdempotencyKeyReused.message(),
            Some(IDEMPOTENCY_KEY_REUSED_MESSAGE)
        );
        assert_eq!(
            ConflictCode::BaseVersionMismatch.message(),
            Some(BASE_VERSION_MISMATCH_MESSAGE)
        );
        assert_eq!(ConflictCode::Unknown.message(), None);
    }

    /// A conflict without code or latest version serializes exactly as before
    /// the fields existed (`{"type":"Conflict","data":{"message":...}}`), so an
    /// older client sees no difference.
    #[test]
    fn conflict_without_extras_keeps_the_old_wire_shape() {
        let json = serde_json::to_string(&ApiError::conflict("busy")).expect("serialize");
        assert_eq!(json, r#"{"type":"Conflict","data":{"message":"busy"}}"#);
    }

    /// The new fields serialize under `data` in snake_case.
    #[test]
    fn conflict_with_code_and_latest_version_wire_shape() {
        let err = ApiError::Conflict {
            message: BASE_VERSION_MISMATCH_MESSAGE.into(),
            code: Some(ConflictCode::BaseVersionMismatch),
            latest_version: Some(7),
        };
        let json = serde_json::to_value(&err).expect("serialize");
        assert_eq!(json["type"], "Conflict");
        assert_eq!(json["data"]["message"], BASE_VERSION_MISMATCH_MESSAGE);
        assert_eq!(json["data"]["code"], "base_version_mismatch");
        assert_eq!(json["data"]["latest_version"], 7);
    }

    /// New client, old server: a body with only `message` parses, with no code
    /// and no latest version, so the client falls back to the message.
    #[test]
    fn conflict_from_an_old_server_parses_without_extras() {
        let json = r#"{"type":"Conflict","data":{"message":"base_version does not match the current server version for this file"}}"#;
        let err: ApiError = serde_json::from_str(json).expect("parse");
        match err {
            ApiError::Conflict {
                message,
                code,
                latest_version,
            } => {
                assert_eq!(message, BASE_VERSION_MISMATCH_MESSAGE);
                assert_eq!(code, None);
                assert_eq!(latest_version, None);
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
    }

    /// Old client, new server: the old client's type had only `message`, and
    /// serde ignores unknown fields, so a body with `code` and
    /// `latest_version` still parses to the same message. Modelled with a copy
    /// of the old type.
    #[test]
    fn conflict_from_a_new_server_parses_in_an_old_client() {
        #[derive(Deserialize)]
        #[serde(tag = "type", content = "data")]
        enum OldApiError {
            Conflict { message: String },
        }
        let new_body = serde_json::to_string(&ApiError::Conflict {
            message: IDEMPOTENCY_KEY_REUSED_MESSAGE.into(),
            code: Some(ConflictCode::IdempotencyKeyReused),
            latest_version: Some(3),
        })
        .expect("serialize");
        let OldApiError::Conflict { message } =
            serde_json::from_str(&new_body).expect("old client parses the new body");
        assert_eq!(message, IDEMPOTENCY_KEY_REUSED_MESSAGE);
    }

    /// A code added by a later server parses as `Unknown` instead of failing
    /// the whole error body.
    #[test]
    fn unknown_conflict_code_parses_as_unknown() {
        let json = r#"{"type":"Conflict","data":{"message":"m","code":"something_new"}}"#;
        let err: ApiError = serde_json::from_str(json).expect("parse");
        assert!(matches!(
            err,
            ApiError::Conflict {
                code: Some(ConflictCode::Unknown),
                ..
            }
        ));
    }

    /// The wire shape clients parse: `type` tag plus the fields under `data`.
    #[test]
    fn limit_reached_wire_shape() {
        let err = ApiError::LimitReached {
            limit: LimitKind::MaxDevices,
            allowed: Some(1),
            message: None,
            upgrade_url: Some("https://example.com/up".into()),
        };
        let json = serde_json::to_value(&err).expect("serialize");
        assert_eq!(json["type"], "LimitReached");
        assert_eq!(json["data"]["limit"], "max_devices");
        assert_eq!(json["data"]["allowed"], 1);
        assert_eq!(json["data"]["upgrade_url"], "https://example.com/up");
    }

    /// Optional fields may be missing; the error still parses.
    #[test]
    fn limit_reached_parses_with_only_limit() {
        let json = r#"{"type":"LimitReached","data":{"limit":"scheduled_backups"}}"#;
        let err: ApiError = serde_json::from_str(json).expect("parse");
        assert!(matches!(
            err,
            ApiError::LimitReached {
                limit: LimitKind::ScheduledBackups,
                allowed: None,
                message: None,
                upgrade_url: None
            }
        ));
    }

    /// Display uses the server's message when present, else the default sentence.
    #[test]
    fn limit_reached_display_prefers_server_message() {
        let with_msg = ApiError::LimitReached {
            limit: LimitKind::MaxBackupConfigs,
            allowed: Some(1),
            message: Some("Custom wording.".into()),
            upgrade_url: None,
        };
        assert_eq!(with_msg.to_string(), "Custom wording.");
        let without = ApiError::LimitReached {
            limit: LimitKind::MaxBackupConfigs,
            allowed: Some(1),
            message: None,
            upgrade_url: None,
        };
        assert_eq!(
            without.to_string(),
            "Your plan includes up to 1 backup folder."
        );
    }
}
