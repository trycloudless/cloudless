//! Shared rules for the encryption password.
//!
//! The encryption password protects the Data Encryption Key (DEK). CloudLess cannot
//! reset it, so the client applies one rule everywhere a *new* password is chosen
//! (initial setup, change password, change after recovery). The rule lives here so
//! the core library and the Leptos UI (which does not depend on core) share one
//! definition.
//!
//! The rule is deliberately not applied when *unlocking*: accounts created before the
//! rule existed may have shorter passwords and must still be able to unlock.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Minimum number of characters (Unicode scalar values, not bytes) in a new
/// encryption password.
pub const MIN_ENCRYPTION_PASSWORD_CHARS: usize = 12;

/// Why a proposed new encryption password was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordRuleError {
    /// The password has fewer than [`MIN_ENCRYPTION_PASSWORD_CHARS`] characters.
    TooShort {
        /// Number of characters the password actually has.
        actual: usize,
        /// Minimum number of characters required.
        min: usize,
    },
}

impl fmt::Display for PasswordRuleError {
    /// User-facing message, shown as-is by the UI and returned by core as a
    /// validation error.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PasswordRuleError::TooShort { min, .. } => {
                write!(f, "Encryption password must be at least {min} characters")
            }
        }
    }
}

impl std::error::Error for PasswordRuleError {}

/// Check a proposed *new* encryption password against the shared rule.
///
/// Characters are counted with `chars()` so multi-byte characters count once, and the
/// password is not trimmed: spaces are characters the user typed and will need to
/// type again to unlock.
pub fn validate_new_encryption_password(password: &str) -> Result<(), PasswordRuleError> {
    let actual = password.chars().count();
    if actual < MIN_ENCRYPTION_PASSWORD_CHARS {
        return Err(PasswordRuleError::TooShort {
            actual,
            min: MIN_ENCRYPTION_PASSWORD_CHARS,
        });
    }
    Ok(())
}

/// Whether a recovery-key flow creates the account's first key or replaces one.
///
/// Sent by the UI to the desktop app's `begin_recovery_key` command. `Create` refuses
/// to overwrite an existing key; `Replace` swaps it only after the new key has been
/// confirmed by the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryKeyMode {
    /// The account has no recovery key yet.
    Create,
    /// Replace the existing recovery key.
    Replace,
}

/// Request for `begin_recovery_key`: generate a key in memory, store nothing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeginRecoveryKeyRequest {
    pub mode: RecoveryKeyMode,
}

/// Response for `begin_recovery_key`: the key to show the user (`CLRK-...`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BeginRecoveryKeyResponse {
    pub recovery_key: String,
}

/// Request for `confirm_recovery_key`: the key as the user typed it back.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfirmRecoveryKeyRequest {
    pub recovery_key: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty password is the most obvious rejection.
    #[test]
    fn empty_password_is_rejected() {
        assert_eq!(
            validate_new_encryption_password(""),
            Err(PasswordRuleError::TooShort { actual: 0, min: 12 })
        );
    }

    /// 11 characters is one short of the rule: rejected.
    #[test]
    fn eleven_chars_is_rejected() {
        assert!(validate_new_encryption_password("abcdefghijk").is_err());
    }

    /// Exactly 12 characters is the boundary and must be accepted.
    #[test]
    fn twelve_chars_is_accepted() {
        assert_eq!(validate_new_encryption_password("abcdefghijkl"), Ok(()));
    }

    /// Multi-byte characters count once each. Twelve "é" is 24 bytes but 12 chars,
    /// so it passes; eleven is 22 bytes (more than 12) but must still fail.
    #[test]
    fn counts_characters_not_bytes() {
        assert_eq!(validate_new_encryption_password(&"é".repeat(12)), Ok(()));
        assert!(validate_new_encryption_password(&"é".repeat(11)).is_err());
    }

    /// Twelve emoji (4 bytes each) are 12 characters and pass.
    #[test]
    fn twelve_emoji_is_accepted() {
        assert_eq!(validate_new_encryption_password(&"🔒".repeat(12)), Ok(()));
    }

    /// Spaces are not trimmed: they are part of the password the user will type.
    /// Ten letters plus two spaces is 12 characters and passes.
    #[test]
    fn surrounding_spaces_count() {
        assert_eq!(validate_new_encryption_password(" abcdefghij "), Ok(()));
    }

    /// The mode is sent as snake_case strings, matching the UI's JSON.
    #[test]
    fn recovery_key_mode_serialises_as_snake_case() {
        let json = serde_json::to_string(&BeginRecoveryKeyRequest {
            mode: RecoveryKeyMode::Replace,
        })
        .ok();
        assert_eq!(json.as_deref(), Some(r#"{"mode":"replace"}"#));
        let parsed: Option<BeginRecoveryKeyRequest> =
            serde_json::from_str(r#"{"mode":"create"}"#).ok();
        assert_eq!(parsed.map(|r| r.mode), Some(RecoveryKeyMode::Create));
    }

    /// The message names the minimum so the UI can show it unchanged.
    #[test]
    fn error_message_names_the_minimum() {
        let err = validate_new_encryption_password("short").err();
        assert_eq!(
            err.map(|e| e.to_string()),
            Some("Encryption password must be at least 12 characters".to_string())
        );
    }
}
