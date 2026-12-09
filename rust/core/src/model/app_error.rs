use std::error::Error;

use aes_gcm::aead::rand_core;
use sha2::digest::crypto_common;

use uuid::Uuid;

use crate::ports::api::ApiClientError;
use api_types::capabilities::LimitKind;
use api_types::error::ApiError;

#[derive(thiserror::Error, Debug)]
pub enum AppError {
    #[error("Not found: {message}")]
    NotFound {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Permission denied: {message}")]
    PermissionDenied {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Network error: {message}")]
    Network {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Validation error: {message}")]
    Validation {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Internal error: {message}")]
    Internal {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    /// Server rejected the request with a 409 (for example a stale `base_version`,
    /// a reused idempotency key with a different payload, or a retired device).
    /// File-version creation retries the two version conflicts once with the
    /// server's latest version (see `applications::backup::version_conflict`);
    /// everything that still ends up here is a failure of that one item.
    #[error("Conflict: {message}")]
    Conflict {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    /// The server refused because the account is at one of its capabilities.
    /// `message` is ready to show (the server's wording, or a plan-free
    /// default); `upgrade_url` is offered only when the server sent one.
    #[error("{message}")]
    LimitReached {
        limit: LimitKind,
        message: String,
        upgrade_url: Option<String>,
    },

    /// The OAuth refresh token for a remote storage has expired or been revoked.
    /// Callers should mark the storage as `AuthTokenExpired` via the API
    /// and surface a reauth prompt to the user.
    #[error("Auth token expired for storage {storage_id}")]
    AuthTokenExpired { storage_id: Uuid },

    /// Restored data failed verification: a hash mismatch, a chunk that would not
    /// decrypt or decompress, or a file whose length is wrong. Retrying cannot fix
    /// it, so a restore that hits this ends `failed` (not resumable) and says so
    /// loudly, instead of retrying corrupt data in a loop.
    #[error("Integrity check failed: {message}")]
    Integrity {
        message: String,
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl From<std::io::Error> for AppError {
    fn from(error: std::io::Error) -> Self {
        AppError::Internal {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<rand_core::Error> for AppError {
    fn from(error: rand_core::Error) -> Self {
        AppError::Internal {
            message: "Random number generation failed".to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<aes_gcm::Error> for AppError {
    fn from(error: aes_gcm::Error) -> Self {
        AppError::Internal {
            message: "Encryption failed".to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<argon2::Error> for AppError {
    fn from(error: argon2::Error) -> Self {
        AppError::Internal {
            message: "Key derivation failed".to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<argon2::password_hash::Error> for AppError {
    fn from(error: argon2::password_hash::Error) -> Self {
        AppError::Internal {
            message: format!("Password hash error: {}", error),
            source: None,
        }
    }
}
impl From<crypto_common::InvalidLength> for AppError {
    fn from(error: crypto_common::InvalidLength) -> Self {
        AppError::Internal {
            message: "Invalid key length".to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<rand::rand_core::OsError> for AppError {
    fn from(error: rand::rand_core::OsError) -> Self {
        AppError::Internal {
            message: "Random number generation failed".to_string(),
            source: Some(Box::new(error)),
        }
    }
}

impl From<ApiClientError> for AppError {
    fn from(error: ApiClientError) -> Self {
        match error {
            ApiClientError::Transport(e) => AppError::Network {
                message: e.to_string(),
                source: Some(Box::new(e)),
            },
            ApiClientError::InvalidUrl(msg) => AppError::Internal {
                message: format!("Invalid URL: {}", msg),
                source: None,
            },
            ApiClientError::Api(api_error) => match &api_error {
                ApiError::NotFound { .. } => AppError::NotFound {
                    message: api_error.to_string(),
                    source: None,
                },
                ApiError::Unauthorized | ApiError::Forbidden => AppError::PermissionDenied {
                    message: api_error.to_string(),
                    source: None,
                },
                ApiError::Validation { .. } => AppError::Validation {
                    message: api_error.to_string(),
                    source: None,
                },
                ApiError::Conflict { .. } => AppError::Conflict {
                    message: api_error.to_string(),
                    source: None,
                },
                ApiError::LimitReached {
                    limit, upgrade_url, ..
                } => AppError::LimitReached {
                    limit: *limit,
                    message: api_error.to_string(),
                    upgrade_url: upgrade_url.clone(),
                },
                _ => AppError::Internal {
                    message: api_error.to_string(),
                    source: None,
                },
            },
        }
    }
}

impl From<serde_json::Error> for AppError {
    fn from(error: serde_json::Error) -> Self {
        AppError::Internal {
            message: format!("JSON serialization error: {}", error),
            source: Some(Box::new(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server `LimitReached` keeps which limit was hit and the upgrade page,
    /// and carries the sentence to show (server wording wins over the default).
    #[test]
    fn api_limit_reached_maps_to_app_limit_reached() {
        let err: AppError = ApiClientError::Api(ApiError::LimitReached {
            limit: LimitKind::MaxDevices,
            allowed: Some(1),
            message: None,
            upgrade_url: Some("https://example.com/up".into()),
        })
        .into();
        match err {
            AppError::LimitReached {
                limit,
                message,
                upgrade_url,
            } => {
                assert_eq!(limit, LimitKind::MaxDevices);
                assert_eq!(message, "Your plan includes up to 1 computer.");
                assert_eq!(upgrade_url.as_deref(), Some("https://example.com/up"));
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }

        let err: AppError = ApiClientError::Api(ApiError::LimitReached {
            limit: LimitKind::MaxBackupConfigs,
            allowed: Some(1),
            message: Some("Server wording.".into()),
            upgrade_url: None,
        })
        .into();
        assert_eq!(err.to_string(), "Server wording.");
    }

    /// Plain conflicts (stale version, idempotency mismatch) stay `Conflict`.
    #[test]
    fn api_conflict_stays_conflict() {
        let err: AppError = ApiClientError::Api(ApiError::Conflict {
            message: "stale".into(),
        })
        .into();
        assert!(matches!(err, AppError::Conflict { .. }));
    }
}
