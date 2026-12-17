//! Dropbox implementation of [`StoragePort`] (preview).
//!
//! Plain HTTP over `reqwest`, following the OneDrive adaptor: no Dropbox SDK.
//! Design notes, scopes and doc links: `docs/engineering/dropbox-design.md`.
//!
//! - **Access**: a Dropbox "App folder" app. Every path below is relative to
//!   `Apps/<app name>/` in the user's Dropbox; CloudLess cannot see anything else.
//! - **Layout** (unchanged from the other adaptors): chunk objects live at
//!   `/cloudless/{user_id}/{name}`, restored files at `/cloudless-restored/...`.
//! - **Auth**: PKCE refresh token (`token_access_type=offline`, no app secret).
//!   The access token is refreshed when about to expire and once on a 401. A
//!   refresh the token endpoint rejects (user unlinked the app, token revoked)
//!   is [`AppError::AuthTokenExpired`], which drives the reconnect UX.
//! - **Retries**: [`RetryPolicy::CLOUD_DRIVE`] backoff for 429, 5xx, nested
//!   `too_many_write_operations` and dropped connections. A `Retry-After` the
//!   server sends is honoured (capped at [`MAX_RETRY_AFTER`]) by waiting at least
//!   that long before the next attempt.
//! - **Integrity**: uploads carry the Dropbox `content_hash` of the bytes, so
//!   Dropbox rejects a body corrupted in transit instead of storing it.
//! - **Logs**: status codes and Dropbox error summaries only; never tokens or
//!   response bodies of the token endpoint.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use api_types::remote_storage::DropboxCredentials;
use async_trait::async_trait;
use futures::future::BoxFuture;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::adapters::oauth_access_token::{OAuthAccessToken, system_clock};
use crate::adapters::transfer_deadline::{max_object_deadline, transfer_deadline_for_len};
use crate::adapters::transient_retry::{RetryPolicy, retry_transient};
use crate::model::app_error::AppError;
use crate::model::base::AppResult;
use crate::model::file::ObjectKey;
use crate::ports::storage::StoragePort;

/// Dropbox RPC host (metadata, delete, list).
const API_BASE: &str = "https://api.dropboxapi.com";
/// Dropbox content host (upload, download).
const CONTENT_BASE: &str = "https://content.dropboxapi.com";
/// Dropbox OAuth token endpoint.
const TOKEN_URL: &str = "https://api.dropboxapi.com/oauth2/token";

/// Longest wait taken for a server `Retry-After`. Dropbox usually asks for a
/// few seconds; a longer request is capped so an outage still fails the file
/// within minutes rather than hanging a backup silently.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

/// Dropbox content-hash block size (4 MiB), see
/// <https://docs.dropboxapi.com/dropbox-api/docs/technical-reference/content-hash>.
const CONTENT_HASH_BLOCK: usize = 4 * 1024 * 1024;

/// Entries asked for per `list_folder` page (Dropbox maximum is 2000).
const LIST_PAGE_LIMIT: u32 = 2000;

/// Where the adaptor sends requests. Production uses Dropbox; tests point all
/// three at the local fake (`fake_dropbox.rs`).
#[derive(Debug, Clone)]
pub(crate) struct DropboxEndpoints {
    pub api: String,
    pub content: String,
    pub token: String,
}

impl DropboxEndpoints {
    /// The real Dropbox endpoints.
    fn production() -> Self {
        Self {
            api: API_BASE.to_string(),
            content: CONTENT_BASE.to_string(),
            token: TOKEN_URL.to_string(),
        }
    }
}

/// How the adaptor waits between retries: `tokio::time::sleep` in production, a
/// recorder in tests so retry tests run instantly and can check the waits.
pub(crate) type Sleeper = Arc<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>;

/// Retry settings of one adaptor (policy plus how to sleep).
#[derive(Clone)]
pub(crate) struct DropboxRetry {
    pub policy: RetryPolicy,
    pub sleep: Sleeper,
}

impl DropboxRetry {
    /// The cloud-drive policy with real sleeps.
    fn production() -> Self {
        Self {
            policy: RetryPolicy::CLOUD_DRIVE,
            sleep: Arc::new(|d| Box::pin(tokio::time::sleep(d))),
        }
    }
}

#[derive(thiserror::Error, Debug)]
enum DropboxBackendError {
    #[error("Network error")]
    Network {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Not found")]
    NotFound,

    /// A 401 from the API: the access token was rejected.
    #[error("Auth error")]
    Auth { message: String },

    /// The token endpoint rejected the refresh token (revoked, app unlinked).
    #[error("Refresh token rejected")]
    RefreshRejected,

    /// Rate limit, 5xx or write contention: retried, then shown to the user.
    #[error("{message}")]
    Transient {
        message: String,
        retry_after: Option<Duration>,
    },

    #[error("Other Dropbox error")]
    Other {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl DropboxBackendError {
    /// Errors worth retrying with backoff. Auth, refresh rejection, not-found
    /// and other errors fail at once so reauth prompts surface without delay.
    fn is_transient(&self) -> bool {
        matches!(self, Self::Network { .. } | Self::Transient { .. })
    }

    /// Wraps a short report-safe message as a non-retried error.
    fn other(message: String) -> Self {
        Self::Other {
            source: Some(message.into()),
        }
    }

    /// Maps the error to the app error, using `storage_id` for the reconnect prompt.
    fn into_app_error(self, storage_id: Uuid) -> AppError {
        match self {
            Self::Network { source } => AppError::Network {
                message: "temporary Dropbox network failure".into(),
                source,
            },
            Self::NotFound => AppError::NotFound {
                message: "Dropbox object not found".into(),
                source: None,
            },
            Self::Auth { message } => AppError::PermissionDenied {
                message: format!("Dropbox authentication failed: {message}"),
                source: None,
            },
            Self::RefreshRejected => {
                tracing::warn!(%storage_id, "Dropbox refresh token expired or revoked");
                AppError::AuthTokenExpired { storage_id }
            }
            Self::Transient { message, .. } => AppError::Network {
                message,
                source: None,
            },
            Self::Other { source } => {
                let message = source
                    .as_ref()
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| "unexpected Dropbox error".into());
                AppError::Internal { message, source }
            }
        }
    }
}

impl From<reqwest::Error> for DropboxBackendError {
    /// Every transport failure (connect, reset, timeout, truncated body) is a
    /// retryable network error.
    fn from(err: reqwest::Error) -> Self {
        Self::Network {
            source: Some(Box::new(err)),
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    /// Seconds the access token lives (Dropbox: about 14400).
    #[serde(default)]
    expires_in: Option<u64>,
}

/// The `error` field of an OAuth error body (`invalid_grant`, ...).
#[derive(Deserialize)]
struct OAuthErrorBody {
    #[serde(default)]
    error: Option<String>,
}

/// The common shape of a Dropbox API error body.
#[derive(Deserialize, Default)]
struct ApiErrorBody {
    #[serde(default)]
    error_summary: String,
    #[serde(default)]
    error: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct ListFolderResponse {
    #[serde(default)]
    entries: Vec<ListEntry>,
    #[serde(default)]
    cursor: String,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct ListEntry {
    #[serde(rename = ".tag")]
    tag: String,
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct MetadataResponse {
    #[serde(rename = ".tag")]
    tag: String,
}

/// How object keys map to Dropbox paths.
#[derive(Clone, Copy)]
enum DropboxStorageLayout {
    /// `{user_id}/{name}` -> `/cloudless/{user_id}/{name}`.
    BackupChunks,
    /// `cloudless-restored/{user_id}/...` -> the same path under the app folder.
    RestoredFiles,
}

/// Dropbox implementation of [`StoragePort`]; see the module docs.
pub struct DropboxStorageAdaptor {
    client: reqwest::Client,
    /// Refreshed when about to expire and on 401, one refresh at a time: one
    /// adaptor serves a whole backup job.
    access_token: OAuthAccessToken,
    /// Dropbox refresh tokens do not rotate, so this never changes.
    refresh_token: String,
    app_key: String,
    storage_id: Uuid,
    endpoints: DropboxEndpoints,
    retry: DropboxRetry,
    layout: DropboxStorageLayout,
}

impl DropboxStorageAdaptor {
    /// Creates a Dropbox adaptor and immediately refreshes an access token, so
    /// a revoked refresh token fails fast as [`AppError::AuthTokenExpired`].
    pub async fn new(creds: DropboxCredentials, storage_id: Uuid) -> AppResult<Self> {
        Self::with_endpoints(
            creds,
            storage_id,
            DropboxEndpoints::production(),
            DropboxRetry::production(),
        )
        .await
    }

    /// Creates a Dropbox adaptor that interprets object keys as restored file
    /// paths under `cloudless-restored/{user_id}/`.
    pub async fn new_for_restored_files(
        creds: DropboxCredentials,
        storage_id: Uuid,
    ) -> AppResult<Self> {
        let mut adaptor = Self::new(creds, storage_id).await?;
        adaptor.layout = DropboxStorageLayout::RestoredFiles;
        Ok(adaptor)
    }

    /// Creates an adaptor with explicit endpoints and retry settings (tests).
    pub(crate) async fn with_endpoints(
        creds: DropboxCredentials,
        storage_id: Uuid,
        endpoints: DropboxEndpoints,
        retry: DropboxRetry,
    ) -> AppResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| AppError::Internal {
                message: "failed to build HTTP client".into(),
                source: Some(Box::new(e)),
            })?;
        let adaptor = Self {
            client,
            access_token: OAuthAccessToken::new(system_clock()),
            refresh_token: creds.refresh_token,
            app_key: creds.app_key,
            storage_id,
            endpoints,
            retry,
            layout: DropboxStorageLayout::BackupChunks,
        };
        // Retry a token-endpoint outage like any other transient failure; a
        // rejected refresh token is returned at once.
        adaptor
            .retrying(|| adaptor.do_refresh_access_token())
            .await
            .map_err(|e| e.into_app_error(storage_id))?;
        Ok(adaptor)
    }

    /// Exchanges the refresh token for a short-lived access token.
    async fn do_refresh_access_token(&self) -> Result<(), DropboxBackendError> {
        tracing::debug!("Refreshing Dropbox OAuth access token");
        let resp = self
            .client
            .post(&self.endpoints.token)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", self.refresh_token.as_str()),
                ("client_id", self.app_key.as_str()),
            ])
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let retry_after = retry_after_header(resp.headers());
            // Only the OAuth error code is logged: the body is not needed and
            // must never risk carrying token material into logs.
            let body = resp.text().await.unwrap_or_default();
            let code = serde_json::from_str::<OAuthErrorBody>(&body)
                .ok()
                .and_then(|b| b.error)
                .unwrap_or_default();
            tracing::warn!(%status, error = %code, "Dropbox OAuth token refresh failed");
            return Err(classify_token_failure(status, retry_after));
        }
        let token: TokenResponse = resp.json().await.map_err(|e| DropboxBackendError::Other {
            source: Some(Box::new(e)),
        })?;
        self.access_token
            .store(token.access_token, token.expires_in)
            .await;
        tracing::debug!("Dropbox OAuth access token refreshed");
        Ok(())
    }

    /// Returns the bearer token, refreshing it first if it is about to expire.
    async fn fresh_token(&self) -> Result<String, DropboxBackendError> {
        self.access_token
            .fresh(|| self.do_refresh_access_token())
            .await
    }

    /// Runs `op` under the backoff policy, waiting at least the server's
    /// `Retry-After` (capped at [`MAX_RETRY_AFTER`]) when it sent one.
    ///
    /// The hint lives in a per-call cell, so concurrent operations of the same
    /// adaptor never see each other's hints.
    async fn retrying<T, Op, Fut>(&self, op: Op) -> Result<T, DropboxBackendError>
    where
        Op: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, DropboxBackendError>>,
    {
        let hint: std::sync::Mutex<Option<Duration>> = std::sync::Mutex::new(None);
        retry_transient(
            &self.retry.policy,
            DropboxBackendError::is_transient,
            rand::random::<f64>,
            |backoff| {
                let requested = hint.lock().map(|mut h| h.take()).unwrap_or(None);
                (self.retry.sleep)(wait_before_retry(backoff, requested))
            },
            || async {
                let result = op().await;
                if let Err(DropboxBackendError::Transient {
                    retry_after: Some(after),
                    ..
                }) = &result
                    && let Ok(mut h) = hint.lock()
                {
                    *h = Some(*after);
                }
                result
            },
        )
        .await
    }

    /// Executes an operation with refresh-on-401 plus backoff for transient
    /// failures, mapping the final error to an [`AppError`].
    async fn with_retry<F, Fut, T>(&self, f: F) -> AppResult<T>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Result<T, DropboxBackendError>>,
    {
        self.retrying(|| self.with_auth_refresh(&f))
            .await
            .map_err(|e| e.into_app_error(self.storage_id))
    }

    /// One attempt of an operation, refreshing the access token once on 401.
    /// A second 401 is returned as `Auth`, which is not retried: no loop.
    async fn with_auth_refresh<F, Fut, T>(&self, f: &F) -> Result<T, DropboxBackendError>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Result<T, DropboxBackendError>>,
    {
        let token = self.fresh_token().await?;
        match f(token.clone()).await {
            Err(DropboxBackendError::Auth { .. }) => {
                tracing::warn!("Dropbox 401: refreshing access token");
                let new_token = self
                    .access_token
                    .refresh_rejected(&token, || self.do_refresh_access_token())
                    .await?;
                f(new_token).await
            }
            other => other,
        }
    }

    /// The Dropbox path of an object key for this adaptor's layout.
    fn path_for(&self, key: &ObjectKey) -> Result<String, DropboxBackendError> {
        match self.layout {
            DropboxStorageLayout::BackupChunks => cloudless_path(key),
            DropboxStorageLayout::RestoredFiles => restored_path(key),
        }
    }

    /// Builds the upload request (`files/upload`, overwrite, with content hash).
    ///
    /// Overwrite is deliberate: chunk objects are content-addressed, so a retry
    /// after a lost response rewrites identical bytes, and recovery-index slots
    /// are meant to be replaced. The deadline grows with the payload.
    fn upload_request(
        &self,
        path: &str,
        token: &str,
        data: Vec<u8>,
    ) -> Result<reqwest::RequestBuilder, DropboxBackendError> {
        let arg = serde_json::json!({
            "path": path,
            "mode": "overwrite",
            "autorename": false,
            "mute": true,
            "strict_conflict": false,
            "content_hash": dropbox_content_hash(&data),
        });
        Ok(self
            .client
            .post(format!("{}/2/files/upload", self.endpoints.content))
            .bearer_auth(token)
            .header("Dropbox-API-Arg", header_safe_json(&arg))
            .header("Content-Type", "application/octet-stream")
            .timeout(transfer_deadline_for_len(data.len()))
            .body(data))
    }

    /// Builds the download request. The size is unknown before the body
    /// arrives, so it gets the deadline of the largest chunk object.
    fn download_request(&self, path: &str, token: &str) -> reqwest::RequestBuilder {
        let arg = serde_json::json!({ "path": path });
        self.client
            .post(format!("{}/2/files/download", self.endpoints.content))
            .bearer_auth(token)
            .header("Dropbox-API-Arg", header_safe_json(&arg))
            .timeout(max_object_deadline())
    }

    /// Sends one JSON RPC call to the API host and returns the response.
    async fn rpc(
        &self,
        endpoint: &str,
        token: &str,
        body: &serde_json::Value,
    ) -> Result<reqwest::Response, DropboxBackendError> {
        Ok(self
            .client
            .post(format!("{}/2/{endpoint}", self.endpoints.api))
            .bearer_auth(token)
            .json(body)
            .send()
            .await?)
    }

    /// Reads a failed response and classifies it (see [`classify_api_failure`]).
    async fn api_error(resp: reqwest::Response, context: &str) -> DropboxBackendError {
        let status = resp.status();
        let retry_after = retry_after_header(resp.headers());
        let body = resp.text().await.unwrap_or_default();
        let err = classify_api_failure(status, retry_after, &body, context);
        if !matches!(err, DropboxBackendError::NotFound) {
            tracing::warn!(%status, context, error = %err_summary(&body), "Dropbox request failed");
        }
        err
    }
}

#[async_trait]
impl StoragePort for DropboxStorageAdaptor {
    /// Uploads encrypted object bytes (overwrite, verified by content hash).
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        let path = self
            .path_for(key)
            .map_err(|e| e.into_app_error(self.storage_id))?;
        self.with_retry(|token| {
            let request = self.upload_request(&path, &token, data.clone());
            async move {
                let resp = request?.send().await?;
                if resp.status().is_success() {
                    return Ok(());
                }
                Err(Self::api_error(resp, "file upload").await)
            }
        })
        .await
    }

    /// Downloads object bytes; a missing object is `NotFound`.
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        let path = self
            .path_for(key)
            .map_err(|e| e.into_app_error(self.storage_id))?;
        self.with_retry(|token| {
            let request = self.download_request(&path, &token);
            async move {
                let resp = request.send().await?;
                if resp.status().is_success() {
                    let bytes = resp.bytes().await?;
                    return Ok(bytes.to_vec());
                }
                Err(Self::api_error(resp, "file download").await)
            }
        })
        .await
    }

    /// Deletes an object; a missing object counts as already deleted.
    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        let path = self
            .path_for(key)
            .map_err(|e| e.into_app_error(self.storage_id))?;
        let body = serde_json::json!({ "path": path });
        self.with_retry(|token| {
            let body = body.clone();
            async move {
                let resp = self.rpc("files/delete_v2", &token, &body).await?;
                if resp.status().is_success() {
                    return Ok(());
                }
                match Self::api_error(resp, "file delete").await {
                    DropboxBackendError::NotFound => Ok(()),
                    e => Err(e),
                }
            }
        })
        .await
    }

    /// Lists the files in `cloudless/{user_id}/` as `{user_id}/{name}` keys,
    /// following `list_folder/continue` pages. A missing folder is empty.
    async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        let (user_id, folder) =
            user_folder(prefix).map_err(|e| e.into_app_error(self.storage_id))?;
        self.with_retry(|token| {
            let folder = folder.clone();
            let user_id = user_id.clone();
            async move {
                let mut out = Vec::new();
                let first = serde_json::json!({ "path": folder, "limit": LIST_PAGE_LIMIT });
                let mut resp = self.rpc("files/list_folder", &token, &first).await?;
                loop {
                    if !resp.status().is_success() {
                        return match Self::api_error(resp, "file list").await {
                            DropboxBackendError::NotFound => Ok(Vec::new()),
                            e => Err(e),
                        };
                    }
                    let page: ListFolderResponse =
                        resp.json().await.map_err(|e| DropboxBackendError::Other {
                            source: Some(Box::new(e)),
                        })?;
                    out.extend(
                        page.entries
                            .into_iter()
                            .filter(|e| e.tag == "file")
                            .map(|e| ObjectKey::new(format!("{user_id}/{}", e.name))),
                    );
                    if !page.has_more {
                        return Ok(out);
                    }
                    let next = serde_json::json!({ "cursor": page.cursor });
                    resp = self
                        .rpc("files/list_folder/continue", &token, &next)
                        .await?;
                }
            }
        })
        .await
    }

    /// Whether a file exists at the key's path (a folder there does not count).
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        let path = self
            .path_for(key)
            .map_err(|e| e.into_app_error(self.storage_id))?;
        let body = serde_json::json!({ "path": path });
        self.with_retry(|token| {
            let body = body.clone();
            async move {
                let resp = self.rpc("files/get_metadata", &token, &body).await?;
                if resp.status().is_success() {
                    let meta: MetadataResponse =
                        resp.json().await.map_err(|e| DropboxBackendError::Other {
                            source: Some(Box::new(e)),
                        })?;
                    return Ok(meta.tag == "file");
                }
                match Self::api_error(resp, "file metadata lookup").await {
                    DropboxBackendError::NotFound => Ok(false),
                    e => Err(e),
                }
            }
        })
        .await
    }
}

/// The wait before the next attempt: the backoff, or the server's
/// `Retry-After` when that is longer (capped at [`MAX_RETRY_AFTER`]).
fn wait_before_retry(backoff: Duration, retry_after: Option<Duration>) -> Duration {
    match retry_after {
        Some(after) => backoff.max(after.min(MAX_RETRY_AFTER)),
        None => backoff,
    }
}

/// Classifies a failed token-endpoint response. 400 and 401 mean the refresh
/// token is no longer accepted (Dropbox does not document the exact body for a
/// revoked token, so both are treated as revoked, as for OneDrive); 429 and 5xx
/// are transient; anything else is a plain error.
fn classify_token_failure(
    status: reqwest::StatusCode,
    retry_after: Option<Duration>,
) -> DropboxBackendError {
    if status == reqwest::StatusCode::BAD_REQUEST || status == reqwest::StatusCode::UNAUTHORIZED {
        return DropboxBackendError::RefreshRejected;
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return DropboxBackendError::Transient {
            message: readable_transient(status),
            retry_after,
        };
    }
    DropboxBackendError::other(format!("Dropbox sign-in refresh failed ({status})."))
}

/// Classifies a failed API response:
///
/// - 401: `Auth` (refresh once, then give up).
/// - 429 and 5xx: transient, with the `Retry-After` header or body hint.
/// - 409 `.../not_found/...`: `NotFound`.
/// - 409 `.../too_many_write_operations/...` (write contention nested in an
///   endpoint error) and `content_hash_mismatch` (body damaged in transit):
///   transient.
/// - anything else: a short report-safe error built from `error_summary`.
fn classify_api_failure(
    status: reqwest::StatusCode,
    retry_after_header: Option<Duration>,
    body: &str,
    context: &str,
) -> DropboxBackendError {
    let parsed: ApiErrorBody = serde_json::from_str(body).unwrap_or_default();
    let summary = parsed.error_summary.as_str();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return DropboxBackendError::Auth {
            message: sanitized_summary(summary),
        };
    }
    let body_retry_after = parsed
        .error
        .as_ref()
        .and_then(|e| e.get("retry_after"))
        .and_then(|v| v.as_u64())
        .map(Duration::from_secs);
    let retry_after = retry_after_header.or(body_retry_after);
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return DropboxBackendError::Transient {
            message: readable_transient(status),
            retry_after,
        };
    }
    if status == reqwest::StatusCode::CONFLICT {
        if summary.contains("not_found") {
            return DropboxBackendError::NotFound;
        }
        if summary.contains("too_many_write_operations") {
            return DropboxBackendError::Transient {
                message: readable_transient(reqwest::StatusCode::TOO_MANY_REQUESTS),
                retry_after,
            };
        }
        if summary.contains("content_hash_mismatch") {
            return DropboxBackendError::Transient {
                message: "Dropbox received a damaged upload. Try again.".into(),
                retry_after: None,
            };
        }
    }
    let detail = sanitized_summary(summary);
    DropboxBackendError::other(if detail.is_empty() {
        format!("Dropbox {context} failed ({status}).")
    } else {
        format!("Dropbox {context} failed ({status}): {detail}")
    })
}

/// User-facing message for retryable failures.
fn readable_transient(status: reqwest::StatusCode) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        "Dropbox is rate limiting requests. Try again in a few minutes.".into()
    } else {
        "Dropbox is temporarily unavailable. Try again in a few minutes.".into()
    }
}

/// The `error_summary` of a body, for logs (never the whole body).
fn err_summary(body: &str) -> String {
    serde_json::from_str::<ApiErrorBody>(body)
        .map(|b| sanitized_summary(&b.error_summary))
        .unwrap_or_default()
}

/// Caps an error summary and drops anything that looks like HTML.
fn sanitized_summary(summary: &str) -> String {
    let trimmed = summary.trim();
    if trimmed.is_empty() || trimmed.contains('<') {
        return String::new();
    }
    const MAX_CHARS: usize = 160;
    let mut out: String = trimmed.chars().take(MAX_CHARS).collect();
    if trimmed.chars().count() > MAX_CHARS {
        out.push_str("...");
    }
    out
}

/// Seconds from a `Retry-After` header (Dropbox sends delta-seconds).
fn retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
        .map(Duration::from_secs)
}

/// Serialises `value` as JSON that is safe in an HTTP header: every non-ASCII
/// character and 0x7F becomes a `\uXXXX` escape (UTF-16, surrogate pairs for
/// characters outside the BMP), as the `Dropbox-API-Arg` header requires.
fn header_safe_json(value: &serde_json::Value) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        if c.is_ascii() && c != '\u{7f}' {
            out.push(c);
        } else {
            let mut units = [0u16; 2];
            for unit in c.encode_utf16(&mut units) {
                out.push_str(&format!("\\u{unit:04x}"));
            }
        }
    }
    out
}

/// The Dropbox content hash: SHA-256 over the concatenated SHA-256 digests of
/// each 4 MiB block, hex-encoded. Empty data hashes the empty concatenation.
pub(crate) fn dropbox_content_hash(data: &[u8]) -> String {
    let mut outer = Sha256::new();
    for block in data.chunks(CONTENT_HASH_BLOCK) {
        outer.update(Sha256::digest(block));
    }
    hex::encode(outer.finalize())
}

/// Parses and validates the CloudLess `{user_id}/{name}` chunk object key.
fn parse_object_key(key: &ObjectKey) -> Result<(&str, &str), DropboxBackendError> {
    let raw = key.as_str();
    let (user_id, name) = raw
        .split_once('/')
        .ok_or_else(|| invalid_key_error(raw, "expected {user_id}/{name}"))?;
    if user_id.is_empty() || name.is_empty() {
        return Err(invalid_key_error(raw, "empty path segment"));
    }
    if name.contains('/') {
        return Err(invalid_key_error(raw, "too many path segments"));
    }
    validate_segment(raw, user_id)?;
    validate_segment(raw, name)?;
    Ok((user_id, name))
}

/// `/cloudless/{user_id}/{name}` for a chunk (or recovery) object key.
fn cloudless_path(key: &ObjectKey) -> Result<String, DropboxBackendError> {
    let (user_id, name) = parse_object_key(key)?;
    Ok(format!("/cloudless/{user_id}/{name}"))
}

/// `(user_id, "/cloudless/{user_id}")` for a listing prefix `{user_id}/...`.
fn user_folder(prefix: &ObjectKey) -> Result<(String, String), DropboxBackendError> {
    let raw = prefix.as_str();
    let user_id = raw.split('/').next().unwrap_or_default();
    if user_id.is_empty() {
        return Err(invalid_key_error(raw, "empty user id"));
    }
    validate_segment(raw, user_id)?;
    Ok((user_id.to_string(), format!("/cloudless/{user_id}")))
}

/// `/cloudless-restored/{user_id}/...` for a restored plaintext file key.
fn restored_path(key: &ObjectKey) -> Result<String, DropboxBackendError> {
    let raw = key.as_str();
    let parts: Vec<&str> = raw.split('/').collect();
    if parts.len() < 3 || parts[0] != "cloudless-restored" {
        return Err(invalid_key_error(
            raw,
            "expected cloudless-restored/{user_id}/path",
        ));
    }
    for segment in &parts {
        if segment.is_empty() {
            return Err(invalid_key_error(raw, "empty path segment"));
        }
        validate_segment(raw, segment)?;
    }
    Ok(format!("/{raw}"))
}

/// Rejects traversal, the separators Dropbox always disallows (`\`) and
/// control characters before any request is built. Dropbox paths are JSON
/// strings, so no percent-encoding is needed.
fn validate_segment(raw_key: &str, segment: &str) -> Result<(), DropboxBackendError> {
    if segment == "."
        || segment == ".."
        || segment.contains('\\')
        || segment.chars().any(char::is_control)
    {
        return Err(invalid_key_error(raw_key, "unsafe path segment"));
    }
    Ok(())
}

/// Typed invalid-key error, raised before any storage call.
fn invalid_key_error(raw_key: &str, reason: &str) -> DropboxBackendError {
    DropboxBackendError::other(format!("invalid Dropbox object key `{raw_key}`: {reason}"))
}

#[cfg(test)]
#[path = "dropbox_storage_adaptor_tests.rs"]
mod tests;
