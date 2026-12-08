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
    Conflict {
        message: String,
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
            ApiError::Conflict { message } => write!(f, "{}", message),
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
