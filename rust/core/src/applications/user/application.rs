use api_types::{
    auth::{LoginRequest, LoginResponse},
    encrypted_dek::{DekKeyType, GetEncryptedDekRequest, StoreEncryptedDekRequest},
    encryption::validate_new_encryption_password,
    error::ApiError,
    user::{UserCreateRequest, UserCreateResponse},
};
use tracing::{debug, info, warn};

use crate::{
    applications::user::env::UserEnv,
    domain::{
        dek::Dek,
        kdf_settings::WrappedKeySalt,
        kek::Kek,
        recovery_key::{RecoveryKey, RecoverySecret},
    },
    model::{
        app_error::AppError,
        base::{AppResult, EncryptedData},
        log_redaction::mask_email,
    },
    ports::api::{
        ApiClientError,
        encrypted_dek_api_port::{CREATE_DEK_ROUTE_RESOURCE, EncryptedDekApiPort},
        user_api_port::{LOGOUT_ROUTE_RESOURCE, UserApiPort},
    },
};

pub async fn create_user<E: UserEnv>(
    env: &E,
    request: UserCreateRequest,
) -> AppResult<UserCreateResponse> {
    let user_api = env.user_api();
    let response = user_api.create_user(request).await?;
    info!(user_id = %response.id, email = %mask_email(&response.email), "User created");
    Ok(response)
}

pub async fn login<E: UserEnv>(env: &E, request: LoginRequest) -> AppResult<LoginResponse> {
    let user_api = env.user_api();
    let response = user_api.login(request).await?;
    info!(user_id = %response.user_id, email = %mask_email(&response.email), "User logged in");
    Ok(response)
}

/// Asks the server to email a password-reset link to `email` (the app's
/// API client and base URL, not a WebView `fetch`).
///
/// Returns `()` whatever the server says: the answer must be the same whether or
/// not the email has an account, so nothing the server sends back is passed on.
/// Only a failed request (network, server error) is an error.
pub async fn request_password_reset<E: UserEnv>(env: &E, email: String) -> AppResult<()> {
    let masked = mask_email(&email);
    env.user_api()
        .request_password_reset(api_types::password_reset::PasswordResetRequest { email })
        .await?;
    info!(email = %masked, "Password reset requested");
    Ok(())
}

/// How long sign-out waits for the server to revoke the session before giving up.
const REVOKE_SESSION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// What happened when sign-out asked the server to revoke the session. Returned for
/// logging and tests only: sign-out has already finished locally, whatever this is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionRevocation {
    /// The server revoked the refresh token (or it was already invalid).
    Revoked,
    /// The server has no logout route (servers up to v0.3.1). The token stays valid
    /// on the server until it expires, as before.
    Unsupported,
    /// Offline, timed out or a server error. The token stays valid until it expires.
    Failed(String),
}

/// Best-effort server side of sign-out: ask the server to revoke `refresh_token`.
///
/// Never returns an error and never panics, so it can never stop a sign-out: the
/// caller must already have cleared the tokens and keys locally before calling it.
/// The call is bounded by [`REVOKE_SESSION_TIMEOUT`]. Failures are logged as
/// warnings (not silently dropped) and returned as [`SessionRevocation`].
/// Lock must not call this: a locked app keeps its session.
pub async fn revoke_session<E: UserEnv>(env: &E, refresh_token: &str) -> SessionRevocation {
    revoke_session_within(env, refresh_token, REVOKE_SESSION_TIMEOUT).await
}

/// [`revoke_session`] with an explicit time limit (tests use a short one).
async fn revoke_session_within<E: UserEnv>(
    env: &E,
    refresh_token: &str,
    limit: std::time::Duration,
) -> SessionRevocation {
    let outcome = match tokio::time::timeout(limit, env.user_api().logout(refresh_token)).await {
        Ok(Ok(())) => SessionRevocation::Revoked,
        Ok(Err(ApiClientError::Api(ApiError::NotFound { resource })))
            if resource == LOGOUT_ROUTE_RESOURCE =>
        {
            SessionRevocation::Unsupported
        }
        Ok(Err(e)) => SessionRevocation::Failed(e.to_string()),
        Err(_) => SessionRevocation::Failed("timed out".to_string()),
    };
    match &outcome {
        SessionRevocation::Revoked => info!("Session revoked on the server"),
        SessionRevocation::Unsupported => {
            warn!("Server does not support sign-out revocation; session expires on its own")
        }
        SessionRevocation::Failed(reason) => {
            warn!(%reason, "Could not revoke the session on the server; signed out locally")
        }
    }
    outcome
}

pub async fn update_dek<E: UserEnv>(
    env: &E,
    dek: Dek,
    password: &str,
    key_type: DekKeyType,
) -> AppResult<()> {
    env.encrypted_dek_api()
        .store(password_wrapped_request(&dek, password, key_type.clone())?)
        .await?;

    info!(key_type = ?key_type, "DEK encrypted and stored");
    Ok(())
}

/// Encrypts `dek` with a key derived from `password` (fresh salt) and builds the
/// request that stores it as `key_type`.
///
/// The `salt` field is written in the PHC form with the key-derivation settings
/// (`$argon2id$v=19$m=19456,t=2,p=1$<salt>`; see `kdf_settings`), so the
/// settings can be raised later without locking anyone out. Apps older than
/// this form cannot unlock such a row.
fn password_wrapped_request(
    dek: &Dek,
    password: &str,
    key_type: DekKeyType,
) -> AppResult<StoreEncryptedDekRequest> {
    let salt = WrappedKeySalt::generate();
    let kek = Kek::derive_for(password, &salt)?;
    let encrypted = dek.encrypt_dek(&kek)?;
    Ok(StoreEncryptedDekRequest {
        key_type,
        encrypted_key: encrypted.into(),
        salt: salt.to_stored_string(),
    })
}

/// Stores a key only if the account has none of that type yet.
///
/// Uses the server's create-only route, which checks and inserts in one atomic
/// step, so two computers setting up at the same moment cannot overwrite each
/// other's key: the second gets `Conflict` (with `conflict_message`) and stores
/// nothing. Against a server without that route (v0.3.1 and older) it falls back
/// to what those servers allow: ask whether the key exists, store only on a
/// definite "not found". That fallback is exactly the earlier behaviour, so it is
/// never less safe than before, but it keeps the small race between the two
/// requests.
async fn create_key_once<E: UserEnv>(
    env: &E,
    request: StoreEncryptedDekRequest,
    conflict_message: &str,
) -> AppResult<()> {
    let conflict = || AppError::Conflict {
        message: conflict_message.to_string(),
        source: None,
    };
    match env.encrypted_dek_api().create(request.clone()).await {
        Ok(_) => Ok(()),
        Err(ApiClientError::Api(ApiError::Conflict { .. })) => Err(conflict()),
        Err(ApiClientError::Api(ApiError::NotFound { resource }))
            if resource == CREATE_DEK_ROUTE_RESOURCE =>
        {
            warn!(
                key_type = %request.key_type,
                "Server has no create-only key route; using check-then-store"
            );
            if key_type_exists(env, request.key_type.clone()).await? {
                return Err(conflict());
            }
            env.encrypted_dek_api().store(request).await?;
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

/// Fetches the `key_type` wrapped DEK and decrypts it with a key derived from
/// `password`.
///
/// The stored `salt` is parsed first ([`WrappedKeySalt::parse`]): a bare base64
/// salt uses the V1 settings, the PHC form uses the settings it records, and any
/// other value fails with the "update the app" message
/// (`kdf_settings::KEY_SETTINGS_UNSUPPORTED`) before any derivation. The row is
/// never rewritten here: a legacy row stays as it is until the password changes.
pub async fn unlock_dek<E: UserEnv>(
    env: &E,
    password: &str,
    key_type: DekKeyType,
) -> AppResult<Dek> {
    debug!(key_type = %key_type, "Fetching encrypted DEK");
    let dek_response = env
        .encrypted_dek_api()
        .get(GetEncryptedDekRequest {
            key_type: key_type.clone(),
        })
        .await?;

    let salt = WrappedKeySalt::parse(&dek_response.salt)?;
    let kek = Kek::derive_for(password, &salt)?;
    let encrypted_data: EncryptedData = dek_response.encrypted_key.try_into()?;
    let dek = Dek::decrypt_dek(&kek, &encrypted_data)?;
    info!(key_type = %key_type, "DEK unlocked");
    Ok(dek)
}

/// Salt sentinel stored alongside the recovery-encrypted DEK. HKDF does not use a
/// salt, but the server column is required, so a fixed marker is stored instead.
const RECOVERY_SALT_SENTINEL: &str = "recovery";

/// How [`store_recovery_key`] treats a recovery key that already exists on the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKeyStoreMode {
    /// Only store when the account has no recovery key yet. If one exists, return
    /// [`AppError::Conflict`] and store nothing, so a saved key is never replaced by
    /// accident (for example by a stale "Create" screen or a double submit).
    CreateOnly,
    /// Replace the existing recovery key. The server write is an upsert, so the old
    /// key stays valid until the new one has been stored.
    Replace,
}

/// Generate a fresh recovery secret in memory.
///
/// Pure with respect to the server: nothing is stored. The caller shows the secret to
/// the user and only calls [`store_recovery_key`] once the user has confirmed they
/// saved it. This split is what stops "show" from silently replacing a saved key.
pub fn new_recovery_secret() -> AppResult<RecoverySecret> {
    RecoverySecret::generate()
}

/// Message shown when the retyped recovery key is wrong. Deliberately the same for a
/// malformed entry and a well-formed but different key.
const RECOVERY_CONFIRM_MISMATCH: &str =
    "The recovery key you typed does not match. Check it and try again.";

/// Check that the recovery key the user typed back matches the secret they were shown.
///
/// The typed text is parsed with the normal display-string rules (case, dashes and
/// whitespace are ignored; the checksum must be valid), then the 32 secret bytes are
/// compared in constant time. Any mismatch or parse failure is a `Validation` error.
/// Callers store the key only after this returns `Ok`, which proves the user has a
/// working copy before the server's recovery key is created or replaced.
pub fn confirm_recovery_secret(expected: &RecoverySecret, typed: &str) -> AppResult<()> {
    let mismatch = || AppError::Validation {
        message: RECOVERY_CONFIRM_MISMATCH.to_string(),
        source: None,
    };
    let typed = RecoverySecret::from_display_string(typed).map_err(|_| mismatch())?;
    if constant_time_eq(&expected.bytes[..], &typed.bytes[..]) {
        Ok(())
    } else {
        Err(mismatch())
    }
}

/// Compare two byte slices without an early exit on the first differing byte, so the
/// time taken does not reveal how much of a secret matched.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

/// Encrypt the DEK with a key derived from `secret` and store it as the account's
/// recovery key.
///
/// With [`RecoveryKeyStoreMode::CreateOnly`] the server is asked first whether a
/// recovery key exists; if it does, nothing is stored and `Conflict` is returned. If
/// that check fails for any reason other than "not found", the error is returned and
/// nothing is stored: we never guess. The store itself is create-only
/// ([`create_key_once`]), so two clients creating at the same moment cannot both
/// succeed on a current server; on servers up to v0.3.1 the later write still wins.
pub async fn store_recovery_key<E: UserEnv>(
    env: &E,
    dek: &Dek,
    secret: &RecoverySecret,
    mode: RecoveryKeyStoreMode,
) -> AppResult<()> {
    const RECOVERY_EXISTS: &str = "A recovery key already exists for this account";
    if mode == RecoveryKeyStoreMode::CreateOnly
        && key_type_exists(env, DekKeyType::Recovery).await?
    {
        return Err(AppError::Conflict {
            message: RECOVERY_EXISTS.to_string(),
            source: None,
        });
    }

    let rk = RecoveryKey::derive(secret)?;
    let encrypted = rk.encrypt_dek(dek)?;
    let request = StoreEncryptedDekRequest {
        key_type: DekKeyType::Recovery,
        encrypted_key: encrypted.into(),
        salt: RECOVERY_SALT_SENTINEL.to_string(),
    };

    match mode {
        RecoveryKeyStoreMode::CreateOnly => {
            create_key_once(env, request, RECOVERY_EXISTS).await?;
        }
        RecoveryKeyStoreMode::Replace => {
            env.encrypted_dek_api().store(request).await?;
        }
    }

    info!(mode = ?mode, "Recovery key stored");
    Ok(())
}

/// Ask the server whether an encrypted DEK of `key_type` exists.
///
/// `Ok(false)` only for a definite "not found"; every other failure is returned as an
/// error so callers never treat "could not check" as "does not exist".
async fn key_type_exists<E: UserEnv>(env: &E, key_type: DekKeyType) -> AppResult<bool> {
    match env
        .encrypted_dek_api()
        .get(GetEncryptedDekRequest { key_type })
        .await
    {
        Ok(_) => Ok(true),
        Err(ApiClientError::Api(ApiError::NotFound { .. })) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Set up encryption for an account that has none yet, and return the new DEK.
///
/// Steps: check the password against the shared rule, then ask the server whether a
/// password-encrypted DEK already exists. If it does, return `Conflict` and do not
/// generate or store anything: storing would replace the account's key and make every
/// existing backup unreadable. Only a definite "not found" leads to generating a new
/// DEK; any other error is returned unchanged.
///
/// The new DEK is saved create-only ([`create_key_once`]): if another computer set
/// up encryption between the check and the save, the server refuses atomically, this
/// returns the same `Conflict`, and the other computer's key stays. On servers up to
/// v0.3.1 (no create route) the save falls back to the earlier check-then-store.
pub async fn setup_encryption<E: UserEnv>(env: &E, password: &str) -> AppResult<Dek> {
    validate_new_password(password)?;

    if key_type_exists(env, DekKeyType::Password).await? {
        return Err(AppError::Conflict {
            message: ENCRYPTION_ALREADY_SET_UP.to_string(),
            source: None,
        });
    }

    let dek = Dek::generate()?;
    let request = password_wrapped_request(&dek, password, DekKeyType::Password)?;
    create_key_once(env, request, ENCRYPTION_ALREADY_SET_UP).await?;
    info!("Encryption set up with a new DEK");
    Ok(dek)
}

/// `Conflict` message when encryption setup finds the account already has a key.
/// The UI shows its "already set up" path for this error.
pub const ENCRYPTION_ALREADY_SET_UP: &str = "Encryption is already set up for this account";

/// Map the shared password rule onto a core validation error.
fn validate_new_password(password: &str) -> AppResult<()> {
    validate_new_encryption_password(password).map_err(|e| AppError::Validation {
        message: e.to_string(),
        source: None,
    })
}

/// Unlock the DEK using a recovery key display string.
///
/// Parses the display string, derives the recovery key via HKDF, fetches the
/// recovery-encrypted DEK from the server, and decrypts it.
pub async fn unlock_with_recovery_key<E: UserEnv>(
    env: &E,
    recovery_key_string: &str,
) -> AppResult<Dek> {
    let rs = RecoverySecret::from_display_string(recovery_key_string)?;
    let rk = RecoveryKey::derive(&rs)?;

    debug!("Fetching recovery-encrypted DEK");
    let dek_response = env
        .encrypted_dek_api()
        .get(GetEncryptedDekRequest {
            key_type: DekKeyType::Recovery,
        })
        .await?;

    let encrypted_data: EncryptedData = dek_response.encrypted_key.try_into()?;
    let dek = rk.decrypt_dek(&encrypted_data)?;
    info!("DEK unlocked via recovery key");
    Ok(dek)
}

/// Re-encrypt the DEK with a new password-derived KEK and store it on the server.
///
/// This is used after recovery to set a new encryption password, or to change
/// the encryption password from settings.
/// The new password must pass the shared rule
/// ([`validate_new_encryption_password`]); nothing is stored otherwise.
pub async fn change_password<E: UserEnv>(env: &E, dek: &Dek, new_password: &str) -> AppResult<()> {
    validate_new_password(new_password)?;
    env.encrypted_dek_api()
        .store(password_wrapped_request(
            dek,
            new_password,
            DekKeyType::Password,
        )?)
        .await?;

    info!("Password changed — DEK re-encrypted with new KEK");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use uuid::Uuid;

    use crate::ports::api::{ApiClientError, ApiResult, user_api_port::UserApiPort};
    use api_types::auth::{LoginRequest, Tokens};
    use api_types::email_verification::{
        ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
        VerifyEmailResponse,
    };
    use api_types::user::{AdminUserListResponse, UserInfo, UserRole};

    struct MockUserApi {
        should_fail: bool,
        fail_message: Option<String>,
        logout_mode: LogoutMode,
        logout_calls: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl MockUserApi {
        fn new() -> Self {
            Self {
                should_fail: false,
                fail_message: None,
                logout_mode: LogoutMode::Ok,
                logout_calls: Default::default(),
            }
        }

        fn with_failure(message: &str) -> Self {
            Self {
                should_fail: true,
                fail_message: Some(message.to_string()),
                ..Self::new()
            }
        }

        fn with_logout(mode: LogoutMode) -> Self {
            Self {
                logout_mode: mode,
                ..Self::new()
            }
        }
    }

    #[async_trait]
    impl UserApiPort for MockUserApi {
        async fn create_user(&self, request: UserCreateRequest) -> ApiResult<UserCreateResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl(
                    self.fail_message.clone().unwrap_or_default(),
                ));
            }

            Ok(UserCreateResponse {
                id: Uuid::now_v7(),
                name: request.name,
                email: request.email,
                email_verified: true,
            })
        }

        async fn login(&self, _request: LoginRequest) -> ApiResult<api_types::auth::LoginResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl(
                    self.fail_message.clone().unwrap_or_default(),
                ));
            }

            Ok(api_types::auth::LoginResponse {
                access_token: "test-token".to_string(),
                refresh_token: "test-refresh".to_string(),
                user_id: Uuid::now_v7(),
                name: "Test User".to_string(),
                email: "test@example.com".to_string(),
                role: UserRole::User,
                capabilities: Default::default(),
                encryption_setup_required: false,
            })
        }

        async fn get_me(&self, _: &str) -> ApiResult<UserInfo> {
            unimplemented!()
        }
        async fn list_all_users(
            &self,
            _: &str,
            _: u32,
            _: u32,
        ) -> ApiResult<AdminUserListResponse> {
            unimplemented!()
        }
        async fn verify_email(&self, _: VerifyEmailRequest) -> ApiResult<VerifyEmailResponse> {
            unimplemented!()
        }
        async fn resend_verification(
            &self,
            _: ResendVerificationRequest,
        ) -> ApiResult<ResendVerificationResponse> {
            unimplemented!()
        }

        /// Fails like the other calls when `should_fail`; otherwise answers with a
        /// different text for a "known" email, so a test can prove the caller does
        /// not pass the server's text on.
        async fn request_password_reset(
            &self,
            request: api_types::password_reset::PasswordResetRequest,
        ) -> ApiResult<api_types::password_reset::PasswordResetResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl(
                    self.fail_message.clone().unwrap_or_default(),
                ));
            }
            let message = if request.email == "known@example.com" {
                "sent"
            } else {
                "no such account"
            };
            Ok(api_types::password_reset::PasswordResetResponse {
                message: message.to_string(),
            })
        }

        async fn refresh(&self, _: &str) -> ApiResult<Tokens> {
            unimplemented!()
        }

        /// Behaves per `logout_mode`; records the token it was asked to revoke.
        async fn logout(&self, refresh_token: &str) -> ApiResult<()> {
            if let Ok(mut seen) = self.logout_calls.lock() {
                seen.push(refresh_token.to_string());
            }
            match self.logout_mode {
                LogoutMode::Ok => Ok(()),
                LogoutMode::OldServer => Err(ApiClientError::Api(ApiError::NotFound {
                    resource: LOGOUT_ROUTE_RESOURCE.to_string(),
                })),
                LogoutMode::Offline => Err(ApiClientError::InvalidUrl("offline".to_string())),
                LogoutMode::Hang => {
                    std::future::pending::<()>().await;
                    Ok(())
                }
            }
        }
    }

    /// How [`MockUserApi::logout`] answers.
    #[derive(Clone, Copy)]
    enum LogoutMode {
        Ok,
        OldServer,
        Offline,
        Hang,
    }

    struct MockEncryptedDekApi {
        /// Simulates a server up to v0.3.1: `create` answers "route missing".
        create_unsupported: bool,
        /// `get` always answers NotFound, as if another computer stored its key
        /// just after our check (the race the create-only route closes).
        hide_from_get: bool,
        /// Number of `store` (upsert) calls, to prove which path was taken.
        store_calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        should_fail: bool,
        /// When true, `get` fails with a transport-style error (not NotFound) while
        /// `store` still works. Used to prove callers never treat "could not check"
        /// as "does not exist".
        fail_get_only: bool,
        storage: std::sync::Arc<
            std::sync::Mutex<
                std::collections::HashMap<String, (api_types::common::Base64EncryptedData, String)>,
            >,
        >,
    }

    impl MockEncryptedDekApi {
        fn new(should_fail: bool) -> Self {
            Self {
                create_unsupported: false,
                hide_from_get: false,
                store_calls: Default::default(),
                should_fail,
                fail_get_only: false,
                storage: std::sync::Arc::new(std::sync::Mutex::new(
                    std::collections::HashMap::new(),
                )),
            }
        }

        /// A mock whose `get` always fails with a non-NotFound error.
        fn with_failing_get() -> Self {
            Self {
                fail_get_only: true,
                ..Self::new(false)
            }
        }

        /// True when an encrypted DEK of `key_type` has been stored.
        fn has(&self, key_type: DekKeyType) -> bool {
            self.storage
                .lock()
                .unwrap()
                .contains_key(&key_type.to_string())
        }
    }

    #[async_trait]
    impl crate::ports::api::encrypted_dek_api_port::EncryptedDekApiPort for MockEncryptedDekApi {
        async fn store(
            &self,
            request: api_types::encrypted_dek::StoreEncryptedDekRequest,
        ) -> ApiResult<api_types::encrypted_dek::StoreEncryptedDekResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("store failed".to_string()));
            }
            self.store_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let key = request.key_type.to_string();
            self.storage
                .lock()
                .unwrap()
                .insert(key, (request.encrypted_key, request.salt));
            Ok(api_types::encrypted_dek::StoreEncryptedDekResponse { id: Uuid::now_v7() })
        }

        /// Mirrors the server's atomic create: insert only when absent, else 409.
        async fn create(
            &self,
            request: api_types::encrypted_dek::StoreEncryptedDekRequest,
        ) -> ApiResult<api_types::encrypted_dek::StoreEncryptedDekResponse> {
            if self.create_unsupported {
                return Err(ApiClientError::Api(ApiError::NotFound {
                    resource: CREATE_DEK_ROUTE_RESOURCE.to_string(),
                }));
            }
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("create failed".to_string()));
            }
            let mut storage = self.storage.lock().unwrap();
            let key = request.key_type.to_string();
            if storage.contains_key(&key) {
                return Err(ApiClientError::Api(ApiError::conflict("exists")));
            }
            storage.insert(key, (request.encrypted_key, request.salt));
            Ok(api_types::encrypted_dek::StoreEncryptedDekResponse { id: Uuid::now_v7() })
        }

        async fn get(
            &self,
            request: api_types::encrypted_dek::GetEncryptedDekRequest,
        ) -> ApiResult<api_types::encrypted_dek::GetEncryptedDekResponse> {
            if self.should_fail || self.fail_get_only {
                return Err(ApiClientError::InvalidUrl("get failed".to_string()));
            }
            let key = request.key_type.to_string();
            if self.hide_from_get {
                return Err(ApiClientError::Api(api_types::error::ApiError::NotFound {
                    resource: format!("encrypted_dek/{key}"),
                }));
            }
            let storage = self.storage.lock().unwrap();
            match storage.get(&key) {
                Some((encrypted_key, salt)) => {
                    Ok(api_types::encrypted_dek::GetEncryptedDekResponse {
                        encrypted_key: encrypted_key.clone(),
                        salt: salt.clone(),
                    })
                }
                None => Err(ApiClientError::Api(api_types::error::ApiError::NotFound {
                    resource: format!("encrypted_dek/{key}"),
                })),
            }
        }
    }

    struct MockUserEnv {
        user_api: MockUserApi,
        dek_api: MockEncryptedDekApi,
    }

    impl MockUserEnv {
        fn new(user_api: MockUserApi, dek_api: MockEncryptedDekApi) -> Self {
            Self { user_api, dek_api }
        }
    }

    impl UserEnv for MockUserEnv {
        type UserApi = MockUserApi;
        type EncryptedDekApi = MockEncryptedDekApi;

        fn user_api(&self) -> &Self::UserApi {
            &self.user_api
        }

        fn encrypted_dek_api(&self) -> &Self::EncryptedDekApi {
            &self.dek_api
        }
    }

    /// A reset request gives the same result for an email with an account and
    /// one without (the mock answers differently for the two; that text is never
    /// passed on), so the form can't be used to find out who has an account.
    #[tokio::test]
    async fn request_password_reset_same_result_for_known_and_unknown_email() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));

        let known = request_password_reset(&env, "known@example.com".to_string()).await;
        let unknown = request_password_reset(&env, "nobody@example.com".to_string()).await;

        assert!(matches!(known, Ok(())));
        assert!(matches!(unknown, Ok(())));
    }

    /// A request that never got an answer is an error, so the form can say
    /// "couldn't send" instead of claiming a link was sent.
    #[tokio::test]
    async fn request_password_reset_failure_is_an_error() {
        let env = MockUserEnv::new(
            MockUserApi::with_failure("server unreachable"),
            MockEncryptedDekApi::new(false),
        );
        let result = request_password_reset(&env, "known@example.com".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_create_user_success() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = UserCreateRequest {
            name: "Test User".to_string(),
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = create_user(&env, request).await;

        assert!(result.is_ok());
        let response = result.unwrap();
        assert_eq!(response.name, "Test User");
        assert_eq!(response.email, "test@example.com");
    }

    /// Golden: a wrapped DEK row in the legacy form (bare base64 salt, as every
    /// row stored so far has) unlocks to the fixed DEK. The row is given exactly
    /// as the server returns it (base64 nonce and ciphertext); the ciphertext was
    /// computed independently from the KEK known-answer value in `kek.rs`.
    /// Unlocking existing accounts depends on this; it must keep passing after
    /// the salt format gains a PHC form.
    #[cfg(not(feature = "e2e"))]
    #[tokio::test]
    async fn legacy_wrapped_dek_bare_salt_golden_unlocks() {
        use crate::test_fixtures::legacy::{
            DEK, WRAP_NONCE, WRAP_PASSWORD, WRAP_SALT, WRAPPED_DEK_HEX, unhex,
        };
        use base64::{Engine, engine::general_purpose::STANDARD};

        // The stored row, in its wire form.
        let row = api_types::common::Base64EncryptedData {
            nonce: "UFFSU1RVVldYWVpb".to_string(),
            ciphertext: "TJVc4V0S32/xUdM0MX10eRKQufo7BBowhFK35Qhntz5vPUJfNiQunaPB3zXMiyvl"
                .to_string(),
            algorithm: api_types::common::EncryptionAlgorithm::Aes256Gcm,
        };
        // The base64 strings are exactly the fixture bytes.
        assert_eq!(STANDARD.decode(&row.nonce).unwrap(), WRAP_NONCE.to_vec());
        assert_eq!(
            STANDARD.decode(&row.ciphertext).unwrap(),
            unhex(WRAPPED_DEK_HEX)
        );

        let dek_api = MockEncryptedDekApi::new(false);
        dek_api.storage.lock().unwrap().insert(
            DekKeyType::Password.to_string(),
            (row, WRAP_SALT.to_string()),
        );
        let env = MockUserEnv::new(MockUserApi::new(), dek_api);

        let dek = unlock_dek(&env, WRAP_PASSWORD, DekKeyType::Password)
            .await
            .expect("legacy row unlocks");
        assert_eq!(*dek.key, DEK);

        // A wrong password does not unlock it.
        assert!(
            unlock_dek(&env, "wrong password", DekKeyType::Password)
                .await
                .is_err()
        );
    }

    /// The legacy golden row's nonce and ciphertext in wire form (see
    /// `legacy_wrapped_dek_bare_salt_golden_unlocks`).
    #[cfg(not(feature = "e2e"))]
    fn golden_wrapped_row() -> api_types::common::Base64EncryptedData {
        api_types::common::Base64EncryptedData {
            nonce: "UFFSU1RVVldYWVpb".to_string(),
            ciphertext: "TJVc4V0S32/xUdM0MX10eRKQufo7BBowhFK35Qhntz5vPUJfNiQunaPB3zXMiyvl"
                .to_string(),
            algorithm: api_types::common::EncryptionAlgorithm::Aes256Gcm,
        }
    }

    /// Env whose server holds one password-wrapped row with `salt`.
    fn env_with_password_row(
        row: api_types::common::Base64EncryptedData,
        salt: &str,
    ) -> MockUserEnv {
        let dek_api = MockEncryptedDekApi::new(false);
        dek_api
            .storage
            .lock()
            .unwrap()
            .insert(DekKeyType::Password.to_string(), (row, salt.to_string()));
        MockUserEnv::new(MockUserApi::new(), dek_api)
    }

    /// The stored `salt` of the `key_type` row.
    fn stored_salt(env: &MockUserEnv, key_type: DekKeyType) -> String {
        env.dek_api
            .storage
            .lock()
            .unwrap()
            .get(&key_type.to_string())
            .map(|(_, salt)| salt.clone())
            .expect("row stored")
    }

    /// Golden, PHC form: the same wrapped key as the legacy golden row, with
    /// its salt written as `$argon2id$v=19$m=19456,t=2,p=1$<same salt text>`,
    /// unlocks to the same DEK. The derivation input and settings are
    /// unchanged; only how they are recorded differs.
    #[cfg(not(feature = "e2e"))]
    #[tokio::test]
    async fn phc_wrapped_dek_golden_unlocks() {
        use crate::test_fixtures::legacy::{DEK, WRAP_PASSWORD, WRAP_SALT};

        let phc = format!("$argon2id$v=19$m=19456,t=2,p=1${WRAP_SALT}");
        let env = env_with_password_row(golden_wrapped_row(), &phc);

        let dek = unlock_dek(&env, WRAP_PASSWORD, DekKeyType::Password)
            .await
            .expect("phc row unlocks");
        assert_eq!(*dek.key, DEK);
        assert!(
            unlock_dek(&env, "wrong password", DekKeyType::Password)
                .await
                .is_err()
        );
    }

    /// Unlocking a legacy row never rewrites it: no store call, and the salt
    /// stays the bare value.
    #[cfg(not(feature = "e2e"))]
    #[tokio::test]
    async fn unlocking_a_legacy_row_does_not_rewrap_it() {
        use crate::test_fixtures::legacy::{WRAP_PASSWORD, WRAP_SALT};

        let env = env_with_password_row(golden_wrapped_row(), WRAP_SALT);
        unlock_dek(&env, WRAP_PASSWORD, DekKeyType::Password)
            .await
            .expect("legacy row unlocks");

        assert_eq!(
            env.dek_api
                .store_calls
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
        assert_eq!(stored_salt(&env, DekKeyType::Password), WRAP_SALT);
    }

    /// A salt this version cannot parse (here: a different Argon2 version)
    /// fails with the "update the app" message, not a wrong-password error.
    #[tokio::test]
    async fn unknown_salt_form_asks_to_update_the_app() {
        use crate::domain::kdf_settings::is_unsupported_key_settings;

        let row = api_types::common::Base64EncryptedData {
            nonce: "UFFSU1RVVldYWVpb".to_string(),
            ciphertext: "AAAA".to_string(),
            algorithm: api_types::common::EncryptionAlgorithm::Aes256Gcm,
        };
        let env =
            env_with_password_row(row, "$argon2id$v=20$m=19456,t=2,p=1$c2FsdHNhbHRzYWx0c2FsdA");

        let err = unlock_dek(&env, "any password", DekKeyType::Password)
            .await
            .expect_err("refused");
        assert!(is_unsupported_key_settings(&err), "{err:?}");
        assert!(err.to_string().contains("Update the app"), "{err}");
    }

    /// Setting up encryption, changing the password and `update_dek` all store
    /// the salt in the PHC form with V1 settings, and the stored row unlocks
    /// with the password. The recovery row keeps its fixed marker.
    #[tokio::test]
    async fn new_wraps_are_stored_in_phc_form_and_unlock() {
        const PHC_V1_PREFIX: &str = "$argon2id$v=19$m=19456,t=2,p=1$";
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));

        // Setup.
        let dek = setup_encryption(&env, "Correct-Horse-9-Battery")
            .await
            .expect("setup succeeds");
        let salt = stored_salt(&env, DekKeyType::Password);
        assert!(salt.starts_with(PHC_V1_PREFIX), "{salt}");
        let unlocked = unlock_dek(&env, "Correct-Horse-9-Battery", DekKeyType::Password)
            .await
            .expect("unlocks");
        assert_eq!(*unlocked.key, *dek.key);

        // Password change: a new salt, still PHC, and only the new password works.
        change_password(&env, &dek, "Another-Strong-7-Phrase")
            .await
            .expect("change succeeds");
        let changed = stored_salt(&env, DekKeyType::Password);
        assert!(changed.starts_with(PHC_V1_PREFIX), "{changed}");
        assert_ne!(changed, salt);
        let unlocked = unlock_dek(&env, "Another-Strong-7-Phrase", DekKeyType::Password)
            .await
            .expect("unlocks with the new password");
        assert_eq!(*unlocked.key, *dek.key);

        // update_dek writes the same form.
        update_dek(
            &env,
            dek.clone(),
            "Third-Strong-5-Phrase",
            DekKeyType::Password,
        )
        .await
        .expect("update succeeds");
        assert!(stored_salt(&env, DekKeyType::Password).starts_with(PHC_V1_PREFIX));

        // Recovery rows are untouched by the new form.
        let secret = new_recovery_secret().expect("secret");
        store_recovery_key(&env, &dek, &secret, RecoveryKeyStoreMode::Replace)
            .await
            .expect("recovery stored");
        assert_eq!(
            stored_salt(&env, DekKeyType::Recovery),
            RECOVERY_SALT_SENTINEL
        );
        let recovered = unlock_with_recovery_key(&env, &secret.to_display_string())
            .await
            .expect("recovery unlocks");
        assert_eq!(*recovered.key, *dek.key);
    }

    #[tokio::test]
    async fn test_create_user_failure() {
        let mock_api = MockUserApi::with_failure("user creation failed");
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = UserCreateRequest {
            name: "Test User".to_string(),
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = create_user(&env, request).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_login_success() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = LoginRequest {
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = login(&env, request).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_dek_success() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        let result = update_dek(&env, dek, "password123", DekKeyType::Password).await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_update_dek_failure() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(true);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        let result = update_dek(&env, dek, "password123", DekKeyType::Password).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_login_failure() {
        let mock_api = MockUserApi::with_failure("invalid credentials");
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = LoginRequest {
            email: "test@example.com".to_string(),
            password: "wrong_password".to_string(),
        };

        let result = login(&env, request).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_create_user_returns_valid_uuid() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = UserCreateRequest {
            name: "Test User".to_string(),
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = create_user(&env, request).await.unwrap();

        // Verify the UUID is a valid v7 (timestamp-based)
        assert_eq!(result.id.get_version(), Some(uuid::Version::SortRand));
    }

    #[tokio::test]
    async fn test_login_returns_tokens() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = LoginRequest {
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = login(&env, request).await.unwrap();

        assert!(!result.access_token.is_empty());
        assert!(!result.refresh_token.is_empty());
    }

    #[tokio::test]
    async fn test_login_returns_user_info() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let request = LoginRequest {
            email: "test@example.com".to_string(),
            password: "password123".to_string(),
        };

        let result = login(&env, request).await.unwrap();

        assert_eq!(result.name, "Test User");
        assert_eq!(result.email, "test@example.com");
        assert_eq!(result.role, UserRole::User);
    }

    // --- Recovery key tests ---

    /// Test helper: generate a recovery secret, store it (replacing any existing
    /// one) and return its display string. Mirrors what the UI does after the user
    /// confirms the key, so the older recovery/rotation tests read the same as before.
    async fn generate_recovery_key(env: &MockUserEnv, dek: &Dek) -> AppResult<String> {
        let secret = new_recovery_secret()?;
        store_recovery_key(env, dek, &secret, RecoveryKeyStoreMode::Replace).await?;
        Ok(secret.to_display_string())
    }

    /// The exact display string confirms.
    #[test]
    fn test_confirm_recovery_secret_exact_match() {
        let secret = new_recovery_secret().unwrap();
        assert!(confirm_recovery_secret(&secret, &secret.to_display_string()).is_ok());
    }

    /// Lowercase, missing dashes and stray spaces are normalised, so a user who
    /// retypes the key casually is still accepted.
    #[test]
    fn test_confirm_recovery_secret_normalises_formatting() {
        let secret = new_recovery_secret().unwrap();
        let typed = format!(
            "  {}  ",
            secret.to_display_string().to_lowercase().replace('-', " ")
        );
        assert!(confirm_recovery_secret(&secret, &typed).is_ok());
    }

    /// A different valid key is rejected with a Validation error.
    #[test]
    fn test_confirm_recovery_secret_rejects_other_key() {
        let secret = new_recovery_secret().unwrap();
        let other = new_recovery_secret().unwrap();
        let result = confirm_recovery_secret(&secret, &other.to_display_string());
        assert!(matches!(result, Err(AppError::Validation { .. })));
    }

    /// Garbage and a key with one character changed (bad checksum) are both
    /// rejected with the same Validation error, never an Internal one.
    #[test]
    fn test_confirm_recovery_secret_rejects_malformed_input() {
        let secret = new_recovery_secret().unwrap();
        assert!(matches!(
            confirm_recovery_secret(&secret, "not a key"),
            Err(AppError::Validation { .. })
        ));
        let mut typo = secret.to_display_string();
        let last = typo.pop().unwrap();
        typo.push(if last == 'A' { 'B' } else { 'A' });
        assert!(matches!(
            confirm_recovery_secret(&secret, &typo),
            Err(AppError::Validation { .. })
        ));
    }

    /// The constant-time comparison still behaves like equality.
    #[test]
    fn test_constant_time_eq() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    /// Generating a secret talks to nobody: the mock would fail every call, yet
    /// generation still succeeds and nothing is stored. This is the property that
    /// stops "show recovery key" from replacing a saved key.
    #[tokio::test]
    async fn test_new_recovery_secret_stores_nothing() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(true));

        let secret = new_recovery_secret().unwrap();

        assert!(secret.to_display_string().starts_with("CLRK-"));
        assert!(!env.dek_api.has(DekKeyType::Recovery));
    }

    /// CreateOnly on an account with no recovery key stores it, and the stored key
    /// unlocks the same DEK.
    #[tokio::test]
    async fn test_store_recovery_key_create_only_when_none_exists() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let dek = Dek::generate().unwrap();
        let secret = new_recovery_secret().unwrap();

        store_recovery_key(&env, &dek, &secret, RecoveryKeyStoreMode::CreateOnly)
            .await
            .unwrap();

        let unlocked = unlock_with_recovery_key(&env, &secret.to_display_string())
            .await
            .unwrap();
        assert_eq!(unlocked.key[..], dek.key[..]);
    }

    /// CreateOnly when a recovery key already exists must return Conflict and leave
    /// the existing key working: the old key is never removed by a create.
    #[tokio::test]
    async fn test_store_recovery_key_create_only_conflicts_and_keeps_old_key() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let dek = Dek::generate().unwrap();
        let old = generate_recovery_key(&env, &dek).await.unwrap();

        let second = new_recovery_secret().unwrap();
        let result =
            store_recovery_key(&env, &dek, &second, RecoveryKeyStoreMode::CreateOnly).await;

        assert!(matches!(result, Err(AppError::Conflict { .. })));
        // The original key still unlocks; the rejected one does not.
        assert!(unlock_with_recovery_key(&env, &old).await.is_ok());
        assert!(
            unlock_with_recovery_key(&env, &second.to_display_string())
                .await
                .is_err()
        );
    }

    /// CreateOnly when the existence check fails (not a NotFound) must return the
    /// error and store nothing, rather than assuming there is no key.
    #[tokio::test]
    async fn test_store_recovery_key_create_only_propagates_check_error() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::with_failing_get());
        let dek = Dek::generate().unwrap();
        let secret = new_recovery_secret().unwrap();

        let result =
            store_recovery_key(&env, &dek, &secret, RecoveryKeyStoreMode::CreateOnly).await;

        assert!(matches!(result, Err(AppError::Internal { .. })));
        assert!(!env.dek_api.has(DekKeyType::Recovery));
    }

    /// Replace overwrites an existing key: the new key unlocks, the old does not.
    #[tokio::test]
    async fn test_store_recovery_key_replace_swaps_key() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let dek = Dek::generate().unwrap();
        let old = generate_recovery_key(&env, &dek).await.unwrap();

        let new_secret = new_recovery_secret().unwrap();
        store_recovery_key(&env, &dek, &new_secret, RecoveryKeyStoreMode::Replace)
            .await
            .unwrap();

        assert!(
            unlock_with_recovery_key(&env, &new_secret.to_display_string())
                .await
                .is_ok()
        );
        assert!(unlock_with_recovery_key(&env, &old).await.is_err());
    }

    /// A failed store surfaces as an error (never silently "succeeds").
    #[tokio::test]
    async fn test_store_recovery_key_api_failure() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(true));
        let dek = Dek::generate().unwrap();
        let secret = new_recovery_secret().unwrap();

        let result = store_recovery_key(&env, &dek, &secret, RecoveryKeyStoreMode::Replace).await;

        assert!(result.is_err());
    }

    /// First-time setup: no password key on the server, so a DEK is generated,
    /// stored, and unlockable with the same password.
    #[tokio::test]
    async fn test_setup_encryption_stores_new_dek_when_none_exists() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));

        let dek = setup_encryption(&env, "correct horse battery")
            .await
            .unwrap();

        let unlocked = unlock_dek(&env, "correct horse battery", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(unlocked.key[..], dek.key[..]);
    }

    /// Setup on an account that already has encryption must return Conflict and
    /// must NOT replace the stored key: the original password still unlocks the
    /// original DEK. Replacing it would make every existing backup unreadable.
    #[tokio::test]
    async fn test_setup_encryption_conflicts_when_key_exists() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let original = setup_encryption(&env, "original password").await.unwrap();

        let result = setup_encryption(&env, "a different password").await;

        assert!(matches!(result, Err(AppError::Conflict { .. })));
        let unlocked = unlock_dek(&env, "original password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(unlocked.key[..], original.key[..]);
    }

    /// If the existence check fails for a reason other than NotFound, setup returns
    /// that error and stores nothing.
    #[tokio::test]
    async fn test_setup_encryption_propagates_check_error() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::with_failing_get());

        let result = setup_encryption(&env, "long enough password").await;

        assert!(matches!(result, Err(AppError::Internal { .. })));
        assert!(!env.dek_api.has(DekKeyType::Password));
    }

    /// A password shorter than the shared rule is rejected before any server call.
    #[tokio::test]
    async fn test_setup_encryption_rejects_short_password() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));

        let result = setup_encryption(&env, "short").await;

        assert!(matches!(result, Err(AppError::Validation { .. })));
        assert!(!env.dek_api.has(DekKeyType::Password));
    }

    /// change_password applies the same rule and leaves the old password working
    /// when the new one is rejected.
    #[tokio::test]
    async fn test_change_password_rejects_short_password_and_keeps_old() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let dek = setup_encryption(&env, "original password").await.unwrap();

        let result = change_password(&env, &dek, "elevenchars").await;

        assert!(matches!(result, Err(AppError::Validation { .. })));
        assert!(
            unlock_dek(&env, "original password", DekKeyType::Password)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn test_unlock_with_recovery_key_success() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        let display = generate_recovery_key(&env, &dek).await.unwrap();

        let recovered = unlock_with_recovery_key(&env, &display).await.unwrap();
        assert_eq!(dek.key[..], recovered.key[..]);
    }

    #[tokio::test]
    async fn test_unlock_with_recovery_key_invalid_format() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let result = unlock_with_recovery_key(&env, "NOT-A-VALID-KEY").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_unlock_with_recovery_key_wrong_key() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        let _display1 = generate_recovery_key(&env, &dek).await.unwrap();

        // Generate a different recovery key string (not stored)
        let other_rs = crate::domain::recovery_key::RecoverySecret::generate().unwrap();
        let other_display = other_rs.to_display_string();

        let result = unlock_with_recovery_key(&env, &other_display).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_change_password_success() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        // First store DEK with initial password
        update_dek(&env, dek.clone(), "old_password", DekKeyType::Password)
            .await
            .unwrap();

        let result = change_password(&env, &dek, "new_password").await;
        assert!(result.is_ok());

        // Verify the new password works
        let unlocked = unlock_dek(&env, "new_password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(dek.key[..], unlocked.key[..]);
    }

    #[tokio::test]
    async fn test_full_recovery_flow() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        // 1. Setup: generate DEK, store with password, generate recovery key
        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "original_password", DekKeyType::Password)
            .await
            .unwrap();
        let recovery_display = generate_recovery_key(&env, &dek).await.unwrap();

        // 2. Recovery: unlock DEK with recovery key
        let recovered_dek = unlock_with_recovery_key(&env, &recovery_display)
            .await
            .unwrap();
        assert_eq!(dek.key[..], recovered_dek.key[..]);

        // 3. Set new password
        change_password(&env, &recovered_dek, "new_password")
            .await
            .unwrap();

        // 4. Verify new password works
        let unlocked = unlock_dek(&env, "new_password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(dek.key[..], unlocked.key[..]);
    }

    #[tokio::test]
    async fn test_recovery_preserves_dek() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        let original_key = dek.key.clone();

        let recovery_display = generate_recovery_key(&env, &dek).await.unwrap();
        let recovered = unlock_with_recovery_key(&env, &recovery_display)
            .await
            .unwrap();

        // DEK bytes must be identical — no re-encryption of files needed
        assert_eq!(original_key[..], recovered.key[..]);
    }

    #[tokio::test]
    async fn test_key_rotation_preserves_dek() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();

        // Generate first recovery key
        let display1 = generate_recovery_key(&env, &dek).await.unwrap();

        // Rotate: generate new recovery key (overwrites via upsert)
        let display2 = generate_recovery_key(&env, &dek).await.unwrap();

        // New key works
        let recovered = unlock_with_recovery_key(&env, &display2).await.unwrap();
        assert_eq!(dek.key[..], recovered.key[..]);

        // Old key fails (encrypted blob was overwritten)
        let old_result = unlock_with_recovery_key(&env, &display1).await;
        assert!(old_result.is_err());
    }

    #[tokio::test]
    async fn test_existing_data_accessible_after_password_change() {
        use crate::domain::derived_keys::DerivedKeys;
        use aes_gcm::{
            Aes256Gcm, Nonce,
            aead::{Aead, KeyInit},
        };

        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "old_password", DekKeyType::Password)
            .await
            .unwrap();

        // Encrypt test data with derived keys
        let keys_before = DerivedKeys::derive(&dek).unwrap();
        let cipher = Aes256Gcm::new_from_slice(&keys_before.content_key[..]).unwrap();
        let nonce = Nonce::from_slice(b"test_nonce12");
        let test_data = b"important backup data";
        let encrypted = cipher.encrypt(nonce, test_data.as_ref()).unwrap();

        // Change password
        change_password(&env, &dek, "new_password").await.unwrap();

        // Unlock with new password and re-derive keys
        let unlocked = unlock_dek(&env, "new_password", DekKeyType::Password)
            .await
            .unwrap();
        let keys_after = DerivedKeys::derive(&unlocked).unwrap();

        // Derived keys must be identical since DEK is unchanged
        assert_eq!(keys_before.content_key[..], keys_after.content_key[..]);
        assert_eq!(keys_before.metadata_key[..], keys_after.metadata_key[..]);
        assert_eq!(keys_before.index_key[..], keys_after.index_key[..]);

        // Decrypt original data with new derived keys
        let cipher2 = Aes256Gcm::new_from_slice(&keys_after.content_key[..]).unwrap();
        let decrypted = cipher2.decrypt(nonce, encrypted.as_ref()).unwrap();
        assert_eq!(decrypted, test_data);
    }

    #[tokio::test]
    async fn test_existing_data_accessible_after_recovery_key_rotation() {
        use crate::domain::derived_keys::DerivedKeys;
        use aes_gcm::{
            Aes256Gcm, Nonce,
            aead::{Aead, KeyInit},
        };

        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();

        // Encrypt test data with derived keys
        let keys = DerivedKeys::derive(&dek).unwrap();
        let cipher = Aes256Gcm::new_from_slice(&keys.content_key[..]).unwrap();
        let nonce = Nonce::from_slice(b"test_nonce12");
        let test_data = b"important backup data";
        let encrypted = cipher.encrypt(nonce, test_data.as_ref()).unwrap();

        // Generate and then rotate recovery key
        let _display1 = generate_recovery_key(&env, &dek).await.unwrap();
        let display2 = generate_recovery_key(&env, &dek).await.unwrap();

        // Recover with new key
        let recovered = unlock_with_recovery_key(&env, &display2).await.unwrap();

        // DEK is unchanged — derived keys are identical
        let keys_after = DerivedKeys::derive(&recovered).unwrap();
        assert_eq!(keys.content_key[..], keys_after.content_key[..]);

        // Original data still decryptable
        let cipher2 = Aes256Gcm::new_from_slice(&keys_after.content_key[..]).unwrap();
        let decrypted = cipher2.decrypt(nonce, encrypted.as_ref()).unwrap();
        assert_eq!(decrypted, test_data);
    }

    #[tokio::test]
    async fn test_change_encryption_password_wrong_current() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "correct_password", DekKeyType::Password)
            .await
            .unwrap();

        // Try to unlock with wrong password — should fail
        let result = unlock_dek(&env, "wrong_password", DekKeyType::Password).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_password_rotation_invalidates_old_password() {
        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "old_password", DekKeyType::Password)
            .await
            .unwrap();

        // Verify old password works before rotation
        let unlocked = unlock_dek(&env, "old_password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(dek.key[..], unlocked.key[..]);

        // Rotate password
        change_password(&env, &dek, "new_password").await.unwrap();

        // Old password must fail
        let old_result = unlock_dek(&env, "old_password", DekKeyType::Password).await;
        assert!(old_result.is_err());

        // New password works and produces same DEK
        let new_unlocked = unlock_dek(&env, "new_password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(dek.key[..], new_unlocked.key[..]);
    }

    #[tokio::test]
    async fn test_recovery_then_password_change_invalidates_old_password() {
        use crate::domain::derived_keys::DerivedKeys;

        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "original_password", DekKeyType::Password)
            .await
            .unwrap();
        let recovery_display = generate_recovery_key(&env, &dek).await.unwrap();

        // Simulate "forgot password" — recover via recovery key
        let recovered_dek = unlock_with_recovery_key(&env, &recovery_display)
            .await
            .unwrap();

        // Set new password after recovery
        change_password(&env, &recovered_dek, "reset_password")
            .await
            .unwrap();

        // Original password must fail
        let old_result = unlock_dek(&env, "original_password", DekKeyType::Password).await;
        assert!(old_result.is_err());

        // New password works
        let unlocked = unlock_dek(&env, "reset_password", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(dek.key[..], unlocked.key[..]);

        // Recovery key still works (independent of password)
        let recovered_again = unlock_with_recovery_key(&env, &recovery_display)
            .await
            .unwrap();
        assert_eq!(dek.key[..], recovered_again.key[..]);

        // Derived keys are identical across all unlock paths
        let keys_password = DerivedKeys::derive(&unlocked).unwrap();
        let keys_recovery = DerivedKeys::derive(&recovered_again).unwrap();
        assert_eq!(keys_password.content_key[..], keys_recovery.content_key[..]);
        assert_eq!(
            keys_password.metadata_key[..],
            keys_recovery.metadata_key[..]
        );
        assert_eq!(keys_password.index_key[..], keys_recovery.index_key[..]);
    }

    #[tokio::test]
    async fn test_password_and_recovery_key_rotation_together() {
        use crate::domain::derived_keys::DerivedKeys;
        use aes_gcm::{
            Aes256Gcm, Nonce,
            aead::{Aead, KeyInit},
        };

        let mock_api = MockUserApi::new();
        let dek_api = MockEncryptedDekApi::new(false);
        let env = MockUserEnv::new(mock_api, dek_api);

        let dek = Dek::generate().unwrap();
        update_dek(&env, dek.clone(), "password_v1", DekKeyType::Password)
            .await
            .unwrap();
        let rk_v1 = generate_recovery_key(&env, &dek).await.unwrap();

        // Encrypt test data before any rotation
        let keys = DerivedKeys::derive(&dek).unwrap();
        let cipher = Aes256Gcm::new_from_slice(&keys.content_key[..]).unwrap();
        let nonce = Nonce::from_slice(b"test_nonce12");
        let test_data = b"critical backup chunk data";
        let encrypted = cipher.encrypt(nonce, test_data.as_ref()).unwrap();

        // Rotate both password and recovery key
        change_password(&env, &dek, "password_v2_long")
            .await
            .unwrap();
        let rk_v2 = generate_recovery_key(&env, &dek).await.unwrap();

        // Old credentials fail
        let old_pw = unlock_dek(&env, "password_v1", DekKeyType::Password).await;
        assert!(old_pw.is_err());
        let old_rk = unlock_with_recovery_key(&env, &rk_v1).await;
        assert!(old_rk.is_err());

        // New credentials work and produce same DEK
        let unlocked_pw = unlock_dek(&env, "password_v2_long", DekKeyType::Password)
            .await
            .unwrap();
        let unlocked_rk = unlock_with_recovery_key(&env, &rk_v2).await.unwrap();
        assert_eq!(dek.key[..], unlocked_pw.key[..]);
        assert_eq!(dek.key[..], unlocked_rk.key[..]);

        // Previously encrypted data is still decryptable via both paths
        let keys_pw = DerivedKeys::derive(&unlocked_pw).unwrap();
        let keys_rk = DerivedKeys::derive(&unlocked_rk).unwrap();

        let cipher_pw = Aes256Gcm::new_from_slice(&keys_pw.content_key[..]).unwrap();
        let decrypted_pw = cipher_pw.decrypt(nonce, encrypted.as_ref()).unwrap();
        assert_eq!(decrypted_pw, test_data);

        let cipher_rk = Aes256Gcm::new_from_slice(&keys_rk.content_key[..]).unwrap();
        let decrypted_rk = cipher_rk.decrypt(nonce, encrypted.as_ref()).unwrap();
        assert_eq!(decrypted_rk, test_data);
    }

    // ── revoke_session (best-effort server side of sign-out) ───────────────

    /// A current server revokes the token it was given.
    #[tokio::test]
    async fn revoke_session_reports_revoked_and_sends_the_token() {
        let env = MockUserEnv::new(
            MockUserApi::with_logout(LogoutMode::Ok),
            MockEncryptedDekApi::new(false),
        );
        assert_eq!(
            revoke_session(&env, "refresh-1").await,
            SessionRevocation::Revoked
        );
        assert_eq!(
            *env.user_api.logout_calls.lock().unwrap(),
            vec!["refresh-1".to_string()]
        );
    }

    /// A server without the logout route (v0.3.1 and older) is "unsupported", not
    /// an error: sign-out carries on exactly as it did before the route existed.
    #[tokio::test]
    async fn revoke_session_against_old_server_is_unsupported() {
        let env = MockUserEnv::new(
            MockUserApi::with_logout(LogoutMode::OldServer),
            MockEncryptedDekApi::new(false),
        );
        assert_eq!(
            revoke_session(&env, "r").await,
            SessionRevocation::Unsupported
        );
    }

    /// Offline (or any other error) is reported as Failed, never returned as an
    /// error that could stop the sign-out.
    #[tokio::test]
    async fn revoke_session_offline_is_failed_not_an_error() {
        let env = MockUserEnv::new(
            MockUserApi::with_logout(LogoutMode::Offline),
            MockEncryptedDekApi::new(false),
        );
        assert!(matches!(
            revoke_session(&env, "r").await,
            SessionRevocation::Failed(_)
        ));
    }

    /// A server that never answers cannot hold sign-out up: the call gives up after
    /// the time limit (a short one here, so the test stays fast).
    #[tokio::test]
    async fn revoke_session_gives_up_on_a_hanging_server() {
        let env = MockUserEnv::new(
            MockUserApi::with_logout(LogoutMode::Hang),
            MockEncryptedDekApi::new(false),
        );
        assert_eq!(
            revoke_session_within(&env, "r", std::time::Duration::from_millis(50)).await,
            SessionRevocation::Failed("timed out".to_string())
        );
    }

    // ── create-only key save (setup_encryption, recovery CreateOnly) ──────

    impl MockEncryptedDekApi {
        fn old_server() -> Self {
            Self {
                create_unsupported: true,
                ..Self::new(false)
            }
        }

        fn stores(&self) -> usize {
            self.store_calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    /// On a current server, first-time setup saves through the create-only route,
    /// never through the upsert.
    #[tokio::test]
    async fn setup_encryption_uses_create_not_upsert() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        setup_encryption(&env, "correct horse battery")
            .await
            .expect("setup");
        assert!(env.dek_api.has(DekKeyType::Password));
        assert_eq!(env.dek_api.stores(), 0, "the upsert must not be used");
    }

    /// The race: our existence check said "no key", but another computer saved its
    /// key before our save. The server refuses; setup returns the "already set up"
    /// Conflict and the other computer's key is untouched.
    #[tokio::test]
    async fn setup_encryption_loses_the_race_without_overwriting() {
        let env = MockUserEnv::new(
            MockUserApi::new(),
            MockEncryptedDekApi {
                hide_from_get: true,
                ..MockEncryptedDekApi::new(false)
            },
        );
        let other = Dek::generate().unwrap();
        env.dek_api
            .create(
                password_wrapped_request(&other, "other computer pw", DekKeyType::Password)
                    .unwrap(),
            )
            .await
            .unwrap();

        let result = setup_encryption(&env, "this computer pw").await;

        assert!(
            matches!(&result, Err(AppError::Conflict { message, .. }) if message == ENCRYPTION_ALREADY_SET_UP),
            "{result:?}"
        );
        // The other computer's key still unlocks with its password.
        let env_visible = MockUserEnv::new(
            MockUserApi::new(),
            MockEncryptedDekApi {
                hide_from_get: false,
                ..MockEncryptedDekApi::new(false)
            },
        );
        *env_visible.dek_api.storage.lock().unwrap() = env.dek_api.storage.lock().unwrap().clone();
        let unlocked = unlock_dek(&env_visible, "other computer pw", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(unlocked.key[..], other.key[..]);
        assert_eq!(env.dek_api.stores(), 0);
    }

    /// Against a server up to v0.3.1 (no create route) setup falls back to the
    /// earlier check-then-store and still works.
    #[tokio::test]
    async fn setup_encryption_on_old_server_falls_back_to_store() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::old_server());
        let dek = setup_encryption(&env, "correct horse battery")
            .await
            .expect("setup");
        assert_eq!(env.dek_api.stores(), 1);
        let unlocked = unlock_dek(&env, "correct horse battery", DekKeyType::Password)
            .await
            .unwrap();
        assert_eq!(unlocked.key[..], dek.key[..]);
    }

    /// The old-server fallback is never less safe than before: if the key exists it
    /// still refuses with Conflict and does not call the upsert.
    #[tokio::test]
    async fn create_key_once_on_old_server_refuses_existing_key() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::old_server());
        let first = Dek::generate().unwrap();
        env.dek_api
            .store(
                password_wrapped_request(&first, "first password!", DekKeyType::Password).unwrap(),
            )
            .await
            .unwrap();
        let second = Dek::generate().unwrap();
        let result = create_key_once(
            &env,
            password_wrapped_request(&second, "second password", DekKeyType::Password).unwrap(),
            ENCRYPTION_ALREADY_SET_UP,
        )
        .await;
        assert!(
            matches!(result, Err(AppError::Conflict { .. })),
            "{result:?}"
        );
        assert_eq!(env.dek_api.stores(), 1, "only the first, direct store");
    }

    /// Any other create failure is returned as an error and never falls back to
    /// the upsert.
    #[tokio::test]
    async fn create_key_once_other_errors_do_not_fall_back() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(true));
        let dek = Dek::generate().unwrap();
        let result = create_key_once(
            &env,
            password_wrapped_request(&dek, "some password!", DekKeyType::Password).unwrap(),
            ENCRYPTION_ALREADY_SET_UP,
        )
        .await;
        assert!(
            matches!(result, Err(AppError::Internal { .. })),
            "{result:?}"
        );
        assert_eq!(env.dek_api.stores(), 0);
    }

    /// Creating a first recovery key also goes through the create-only route, and
    /// Replace keeps using the upsert.
    #[tokio::test]
    async fn recovery_create_only_uses_create_and_replace_uses_store() {
        let env = MockUserEnv::new(MockUserApi::new(), MockEncryptedDekApi::new(false));
        let dek = Dek::generate().unwrap();
        let first = new_recovery_secret().unwrap();
        store_recovery_key(&env, &dek, &first, RecoveryKeyStoreMode::CreateOnly)
            .await
            .unwrap();
        assert_eq!(env.dek_api.stores(), 0);

        let second = new_recovery_secret().unwrap();
        store_recovery_key(&env, &dek, &second, RecoveryKeyStoreMode::Replace)
            .await
            .unwrap();
        assert_eq!(env.dek_api.stores(), 1);
    }
}
