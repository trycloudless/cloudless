use api_types::capabilities::LimitKind;
use api_types::error::ApiError;
use cloudless_core::adapters::account_local_index::INDEX_NOT_OPEN_MESSAGE;
use cloudless_core::model::app_error::AppError;
use cloudless_core::ports::api::ApiClientError;
use serde::Serialize;
use std::fmt;

/// Error returned by every Tauri command. Sent to the UI as
/// `{"code": "...", "message": "...", "user_facing"?: true, "network"?: true,
/// "limit"?: "...", "upgrade_url"?: "...", "reason"?: "..."}`.
///
/// `UserFacing` and `Network` are sent with code `"internal"` plus a flag, so an
/// older UI build that only knows the five codes still parses them (UX-COPY-01).
/// `PermissionNotGranted` is sent like `UserFacing` plus
/// `"reason": "permission_not_granted"`, so an older UI shows its curated message
/// as-is while a newer one offers a calm "Try again" instead of a red error.
#[derive(Debug)]
pub enum TauriError {
    NotFound {
        message: String,
    },
    Unauthorized {
        message: String,
    },
    Validation {
        message: String,
    },
    /// Unexpected failure; the message is technical and the UI shows a generic text.
    Internal {
        message: String,
    },
    Conflict {
        message: String,
    },
    /// A curated message that is safe and useful to show the user as-is.
    UserFacing {
        message: String,
    },
    /// The API or the network could not be reached; the UI says "check your connection".
    Network {
        message: String,
    },
    /// The account's capabilities don't allow this. `message` is plan-free and
    /// safe to show as-is; `upgrade_url` is the page the server offered, if any.
    LimitReached {
        limit: LimitKind,
        message: String,
        upgrade_url: Option<String>,
    },
    /// The user finished the provider's sign-in but did not grant a permission
    /// CloudLess needs (e.g. left the Google Drive box unticked). Nothing was
    /// registered; `message` is curated and tells the user how to try again.
    PermissionNotGranted {
        message: String,
    },
}

/// Wire value of the `reason` key for [`TauriError::PermissionNotGranted`].
pub const PERMISSION_NOT_GRANTED_REASON: &str = "permission_not_granted";

impl TauriError {
    /// A message written for the user (shown as-is by the UI).
    pub fn user_facing(message: impl Into<String>) -> Self {
        Self::UserFacing {
            message: message.into(),
        }
    }

    /// The user did not grant a permission the provider's consent screen asked
    /// for. Logged exactly as the plain string error it replaces ("Command failed"
    /// at error level), so the desktop log does not change.
    pub fn permission_not_granted(message: impl Into<String>) -> Self {
        let message = message.into();
        tracing::error!(message = %message, "Command failed");
        Self::PermissionNotGranted { message }
    }

    /// The command needs the encryption key, but the app is locked. Expected after
    /// Lock or before unlock, so it is logged at debug level only.
    pub fn not_unlocked() -> Self {
        tracing::debug!("Command skipped: encryption not unlocked");
        Self::user_facing(NOT_UNLOCKED_MESSAGE)
    }

    /// Wire form: (code, message, user_facing, network).
    fn wire(&self) -> (&'static str, &str, bool, bool) {
        match self {
            Self::NotFound { message } => ("not_found", message, false, false),
            Self::Unauthorized { message } => ("unauthorized", message, false, false),
            Self::Validation { message } => ("validation", message, false, false),
            Self::Internal { message } => ("internal", message, false, false),
            Self::Conflict { message } => ("conflict", message, false, false),
            Self::UserFacing { message } => ("internal", message, true, false),
            Self::Network { message } => ("internal", message, false, true),
            Self::LimitReached { message, .. } => ("limit_reached", message, false, false),
            Self::PermissionNotGranted { message } => ("internal", message, true, false),
        }
    }
}

/// Shown when a command needs the encryption key while the app is locked.
pub const NOT_UNLOCKED_MESSAGE: &str =
    "CloudLess is locked. Unlock it with your encryption password and try again.";

impl Serialize for TauriError {
    /// Serialises as a flat object; the flags are only present when true.
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let (code, message, user_facing, network) = self.wire();
        let (limit, upgrade_url) = match self {
            Self::LimitReached {
                limit, upgrade_url, ..
            } => (Some(limit), upgrade_url.as_deref()),
            _ => (None, None),
        };
        let reason = match self {
            Self::PermissionNotGranted { .. } => Some(PERMISSION_NOT_GRANTED_REASON),
            _ => None,
        };
        let len = 2
            + usize::from(reason.is_some())
            + usize::from(user_facing)
            + usize::from(network)
            + usize::from(limit.is_some())
            + usize::from(upgrade_url.is_some());
        let mut map = serializer.serialize_map(Some(len))?;
        map.serialize_entry("code", code)?;
        map.serialize_entry("message", message)?;
        if user_facing {
            map.serialize_entry("user_facing", &true)?;
        }
        if network {
            map.serialize_entry("network", &true)?;
        }
        if let Some(limit) = limit {
            map.serialize_entry("limit", limit)?;
        }
        if let Some(url) = upgrade_url {
            map.serialize_entry("upgrade_url", url)?;
        }
        if let Some(reason) = reason {
            map.serialize_entry("reason", reason)?;
        }
        map.end()
    }
}

impl fmt::Display for TauriError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.wire().1)
    }
}

impl From<AppError> for TauriError {
    fn from(e: AppError) -> Self {
        tracing::error!(error = ?e, "Command failed");
        match e {
            AppError::NotFound { message, .. } => Self::NotFound { message },
            AppError::PermissionDenied { message, .. } => Self::Unauthorized { message },
            AppError::Validation { message, .. } => Self::Validation { message },
            AppError::Conflict { message, .. } => Self::Conflict { message },
            AppError::AuthTokenExpired { storage_id } => Self::Unauthorized {
                message: format!("Auth token expired for storage {}", storage_id),
            },
            AppError::Network { message, .. } => Self::Network { message },
            AppError::LimitReached {
                limit,
                message,
                upgrade_url,
            } => Self::LimitReached {
                limit,
                message,
                upgrade_url,
            },
            AppError::Internal { message, .. } | AppError::Integrity { message, .. } => {
                Self::Internal { message }
            }
        }
    }
}

impl From<ApiClientError> for TauriError {
    fn from(e: ApiClientError) -> Self {
        tracing::error!(error = ?e, "API client error");
        match e {
            ApiClientError::Api(api_err) => match &api_err {
                ApiError::NotFound { .. } => Self::NotFound {
                    message: api_err.to_string(),
                },
                ApiError::Unauthorized | ApiError::Forbidden => Self::Unauthorized {
                    message: api_err.to_string(),
                },
                ApiError::Validation { .. } => Self::Validation {
                    message: api_err.to_string(),
                },
                ApiError::Conflict { .. } => Self::Conflict {
                    message: api_err.to_string(),
                },
                ApiError::LimitReached {
                    limit, upgrade_url, ..
                } => Self::LimitReached {
                    limit: *limit,
                    message: api_err.to_string(),
                    upgrade_url: upgrade_url.clone(),
                },
                _ => Self::Internal {
                    message: api_err.to_string(),
                },
            },
            ApiClientError::Transport(e) => Self::Network {
                message: e.to_string(),
            },
            other => Self::Internal {
                message: other.to_string(),
            },
        }
    }
}

impl From<serde_json::Error> for TauriError {
    fn from(e: serde_json::Error) -> Self {
        tracing::error!(error = %e, "Serialization failed");
        Self::user_facing("Failed to process data. Please try again.")
    }
}

impl From<argon2::password_hash::Error> for TauriError {
    fn from(e: argon2::password_hash::Error) -> Self {
        tracing::error!(error = %e, "Password hash failed");
        Self::user_facing("Encryption operation failed. Please try again.")
    }
}

impl From<std::io::Error> for TauriError {
    fn from(e: std::io::Error) -> Self {
        tracing::error!(error = %e, "IO operation failed");
        Self::Internal {
            message: format!("File operation failed: {}", e),
        }
    }
}

impl From<String> for TauriError {
    fn from(s: String) -> Self {
        if is_expected_state_error(&s) {
            tracing::debug!(message = %s, "Command skipped (expected state)");
        } else {
            tracing::error!(message = %s, "Command failed");
        }
        Self::Internal { message: s }
    }
}

impl From<&str> for TauriError {
    fn from(s: &str) -> Self {
        if is_expected_state_error(s) {
            tracing::debug!(message = %s, "Command skipped (expected state)");
        } else {
            tracing::error!(message = %s, "Command failed");
        }
        Self::Internal {
            message: s.to_string(),
        }
    }
}

/// True for core's "this account's local file index isn't open" error.
///
/// The index opens lazily, when a backup or an index rebuild starts (see
/// [`crate::account_state`]); unlocking does not open it. Until then a read
/// such as `count_protected_files` gets this error: an expected state, not a
/// failure.
pub(crate) fn is_index_not_open(e: &AppError) -> bool {
    matches!(e, AppError::Validation { message, .. } if message == INDEX_NOT_OPEN_MESSAGE)
}

/// Converts the error of a local-index read for the UI. With `quiet` (phone
/// builds) the "index isn't open" error is logged at debug as "not ready"
/// instead of "Command failed" at error level, because the phone asks for the
/// protected counts on every launch, before any backup has opened the index.
/// The wire form is the same either way; every other error goes through
/// `From<AppError>` unchanged.
pub(crate) fn index_read_error(e: AppError, quiet: bool) -> TauriError {
    if quiet && is_index_not_open(&e) {
        tracing::debug!("Command skipped: local file index not open yet");
        return TauriError::Validation {
            message: INDEX_NOT_OPEN_MESSAGE.to_string(),
        };
    }
    e.into()
}

fn is_expected_state_error(msg: &str) -> bool {
    msg.contains("Encryption not unlocked")
        || msg.contains("Derived keys not available")
        || msg.contains("Device not registered")
}

pub type TauriResult<T> = Result<T, TauriError>;

#[cfg(test)]
mod tests {
    use super::*;

    /// The five classic codes keep their wire form exactly (old UI builds parse them).
    #[test]
    fn classic_codes_serialise_unchanged() {
        let v = serde_json::to_value(TauriError::Conflict {
            message: "x".into(),
        })
        .expect("serialise");
        assert_eq!(v, serde_json::json!({"code": "conflict", "message": "x"}));
    }

    /// UserFacing and Network go out as code "internal" plus a flag, so a UI that
    /// doesn't know the flag still sees a valid Internal error.
    #[test]
    fn new_kinds_are_internal_with_a_flag() {
        let v = serde_json::to_value(TauriError::user_facing("Nice text")).expect("serialise");
        assert_eq!(
            v,
            serde_json::json!({"code": "internal", "message": "Nice text", "user_facing": true})
        );
        let v = serde_json::to_value(TauriError::Network {
            message: "dns".into(),
        })
        .expect("serialise");
        assert_eq!(
            v,
            serde_json::json!({"code": "internal", "message": "dns", "network": true})
        );
    }

    /// Core network errors become Network (shown as "check your connection"),
    /// while internal and integrity errors stay Internal (generic text).
    #[test]
    fn app_errors_map_to_network_or_internal() {
        let net = TauriError::from(AppError::Network {
            message: "timeout".into(),
            source: None,
        });
        assert!(matches!(net, TauriError::Network { .. }));
        let internal = TauriError::from(AppError::Internal {
            message: "boom".into(),
            source: None,
        });
        assert!(matches!(internal, TauriError::Internal { .. }));
    }

    /// The locked message is user-facing and tells the user what to do.
    #[test]
    fn not_unlocked_is_user_facing() {
        let e = TauriError::not_unlocked();
        assert!(
            matches!(e, TauriError::UserFacing { ref message } if message == NOT_UNLOCKED_MESSAGE)
        );
    }
    /// A limit refusal goes out as code "limit_reached" with the limit kind and,
    /// only when the server offered one, the upgrade URL. No plan name or price
    /// is ever added here: the message is whatever core/server produced.
    #[test]
    fn limit_reached_serialises_kind_and_optional_url() {
        let v = serde_json::to_value(TauriError::LimitReached {
            limit: LimitKind::MaxDevices,
            message: "Your plan includes up to 1 computer.".into(),
            upgrade_url: Some("https://example.com/up".into()),
        })
        .expect("serialise");
        assert_eq!(
            v,
            serde_json::json!({
                "code": "limit_reached",
                "message": "Your plan includes up to 1 computer.",
                "limit": "max_devices",
                "upgrade_url": "https://example.com/up"
            })
        );

        // Without an upgrade URL the key is omitted entirely (self-hosted).
        let v = serde_json::to_value(TauriError::LimitReached {
            limit: LimitKind::ScheduledBackups,
            message: "m".into(),
            upgrade_url: None,
        })
        .expect("serialise");
        assert_eq!(
            v,
            serde_json::json!({"code": "limit_reached", "message": "m", "limit": "scheduled_backups"})
        );
    }

    /// Core's LimitReached keeps its kind, message and URL through the mapping.
    #[test]
    fn app_limit_reached_maps_to_tauri_limit_reached() {
        let e = TauriError::from(AppError::LimitReached {
            limit: LimitKind::ReplaceCooldown,
            message: "wait".into(),
            upgrade_url: None,
        });
        assert!(matches!(
            e,
            TauriError::LimitReached { limit: LimitKind::ReplaceCooldown, ref message, upgrade_url: None }
                if message == "wait"
        ));
    }

    /// "Permission not granted" goes out as code "internal" + `user_facing` (so an
    /// older UI that doesn't know `reason` shows the curated message as-is) plus
    /// `reason: "permission_not_granted"` for a newer UI to offer "Try again".
    #[test]
    fn permission_not_granted_is_user_facing_with_a_reason() {
        let v = serde_json::to_value(TauriError::permission_not_granted("Tick the box."))
            .expect("serialise");
        assert_eq!(
            v,
            serde_json::json!({
                "code": "internal",
                "message": "Tick the box.",
                "user_facing": true,
                "reason": "permission_not_granted"
            })
        );
        // Display is the curated message, like every other variant.
        assert_eq!(
            TauriError::permission_not_granted("Tick the box.").to_string(),
            "Tick the box."
        );
    }

    /// No other variant carries a `reason` key, so older error shapes are unchanged.
    #[test]
    fn other_variants_have_no_reason_key() {
        let v = serde_json::to_value(TauriError::user_facing("x")).expect("serialise");
        assert!(v.get("reason").is_none());
    }

    /// Core's "index isn't open" error, as `count_protected_files` returns it
    /// before any backup of this launch has opened the index.
    fn index_not_open() -> AppError {
        AppError::Validation {
            message: INDEX_NOT_OPEN_MESSAGE.to_string(),
            source: None,
        }
    }

    /// Only that exact validation counts as "not open"; another validation
    /// message or another kind of error is a real failure.
    #[test]
    fn index_not_open_is_recognised_exactly() {
        assert!(is_index_not_open(&index_not_open()));
        let other = AppError::Validation {
            message: "Folder name is empty".to_string(),
            source: None,
        };
        assert!(!is_index_not_open(&other));
        let internal = AppError::Internal {
            message: INDEX_NOT_OPEN_MESSAGE.to_string(),
            source: None,
        };
        assert!(!is_index_not_open(&internal));
    }

    /// Quiet (phone) or not (desktop), the UI gets the same answer for "not
    /// open": only the log level differs, so the desktop is unchanged.
    #[test]
    fn index_read_error_keeps_the_wire_form() {
        let quiet = serde_json::to_value(index_read_error(index_not_open(), true)).expect("q");
        let loud = serde_json::to_value(index_read_error(index_not_open(), false)).expect("l");
        assert_eq!(quiet, loud);
        assert_eq!(quiet["code"], "validation");
        assert_eq!(quiet["message"], INDEX_NOT_OPEN_MESSAGE);
    }

    /// Other errors are converted exactly as before, quiet or not.
    #[test]
    fn index_read_error_passes_other_errors_through() {
        let e = || AppError::Internal {
            message: "disk I/O error".to_string(),
            source: None,
        };
        let quiet = serde_json::to_value(index_read_error(e(), true)).expect("q");
        let plain = serde_json::to_value(TauriError::from(e())).expect("p");
        assert_eq!(quiet, plain);
        assert_eq!(quiet["code"], "internal");
    }
}
