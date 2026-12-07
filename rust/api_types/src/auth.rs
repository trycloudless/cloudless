use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::capabilities::CapabilitiesResponse;
use crate::user::UserRole;

#[derive(Debug, Deserialize, Serialize)]
pub struct LoginRequest {
    pub email: String,
    pub password: String,
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
}

#[derive(Debug, Deserialize, Serialize, Clone)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

/// Body of `POST /auth/logout`: the refresh token of the session being signed out.
///
/// Holding the refresh token is what proves the caller owns the session, so the
/// route does not need a (possibly expired) access token. `Debug` never prints the
/// token.
#[derive(Deserialize, Serialize, Clone)]
pub struct LogoutRequest {
    pub refresh_token: String,
}

impl std::fmt::Debug for LogoutRequest {
    /// Prints only that a token is present, so a logged request cannot leak it.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogoutRequest")
            .field("refresh_token", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Serialize, Clone, Deserialize)]
pub struct LoginResponse {
    pub access_token: String,
    pub refresh_token: String,
    pub user_id: Uuid,
    pub name: String,
    pub email: String,
    #[serde(default)]
    pub role: UserRole,
    /// What the account may do, plus optional server-chosen plan display data.
    pub capabilities: CapabilitiesResponse,
    /// True when the user has never completed encryption setup (no DEK stored).
    /// The client should route directly to the encryption setup wizard instead of UnlockEncryption.
    pub encryption_setup_required: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The logout body carries a live refresh token; Debug output (logs, panics)
    /// must never contain it.
    #[test]
    fn logout_request_debug_redacts_refresh_token() {
        let req = LogoutRequest {
            refresh_token: "super-secret-refresh-token".to_string(),
        };
        let printed = format!("{req:?}");
        assert!(!printed.contains("super-secret-refresh-token"), "{printed}");
        assert!(printed.contains("<redacted>"), "{printed}");
    }

    /// The wire format is a plain `{"refresh_token": "..."}` object, the same shape
    /// as the refresh request, so any client can build it.
    #[test]
    fn logout_request_wire_format() {
        let json = serde_json::to_value(LogoutRequest {
            refresh_token: "t".to_string(),
        })
        .expect("serialize");
        assert_eq!(json, serde_json::json!({ "refresh_token": "t" }));
    }
}
