use std::error::Error;

use api_types::remote_storage::OneDriveCredentials;
use async_trait::async_trait;
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use serde::Deserialize;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::adapters::oauth_access_token::{OAuthAccessToken, system_clock};
use crate::adapters::transfer_deadline::{max_object_deadline, transfer_deadline_for_len};
use crate::adapters::transient_retry::{RetryPolicy, retry_with_policy};
use crate::model::app_error::AppError;
use crate::model::base::AppResult;
use crate::model::file::ObjectKey;
use crate::ports::storage::StoragePort;

const GRAPH_API: &str = "https://graph.microsoft.com/v1.0";
const TOKEN_BASE: &str = "https://login.microsoftonline.com";
const ONEDRIVE_SCOPE: &str = "openid profile email offline_access Files.ReadWrite.AppFolder";
const PATH_SEGMENT_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'`')
    .add(b'{')
    .add(b'}')
    .add(b'/')
    .add(b'\\')
    .add(b':');

#[derive(thiserror::Error, Debug)]
enum OneDriveBackendError {
    #[error("Network error")]
    Network {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Not found")]
    NotFound {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("Auth error")]
    Auth {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },

    #[error("User-facing Microsoft OneDrive error")]
    UserFacing { message: String },

    #[error("Other Microsoft OneDrive error")]
    Other {
        #[source]
        source: Option<Box<dyn Error + Send + Sync>>,
    },
}

impl From<OneDriveBackendError> for AppError {
    fn from(err: OneDriveBackendError) -> Self {
        match err {
            OneDriveBackendError::Network { source } => AppError::Network {
                message: "temporary Microsoft OneDrive network failure".into(),
                source,
            },
            OneDriveBackendError::NotFound { source } => AppError::NotFound {
                message: "Microsoft OneDrive object not found".into(),
                source,
            },
            OneDriveBackendError::Auth { source } => AppError::PermissionDenied {
                message: "Microsoft OneDrive authentication failed".into(),
                source,
            },
            OneDriveBackendError::UserFacing { message } => AppError::Network {
                message,
                source: None,
            },
            OneDriveBackendError::Other { source } => {
                let message = source
                    .as_ref()
                    .map(|s| format!("Microsoft OneDrive error: {s}"))
                    .unwrap_or_else(|| "unexpected Microsoft OneDrive error".into());
                AppError::Internal { message, source }
            }
        }
    }
}

impl OneDriveBackendError {
    /// Errors worth retrying: rate limits and 5xx (`UserFacing`) and dropped or
    /// timed-out connections (`Network`). Auth, not-found and other errors fail at once.
    fn is_transient(&self) -> bool {
        matches!(self, Self::Network { .. } | Self::UserFacing { .. })
    }
}

impl From<reqwest::Error> for OneDriveBackendError {
    fn from(err: reqwest::Error) -> Self {
        // Every reqwest error is treated as a network error (both former
        // branches were identical).
        OneDriveBackendError::Network {
            source: Some(Box::new(err)),
        }
    }
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    /// Lifetime of the access token in seconds (Microsoft: about 3600).
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct DriveChildrenResponse {
    #[serde(default)]
    value: Vec<DriveItem>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
}

#[derive(Deserialize)]
struct DriveItem {
    #[serde(default)]
    name: String,
    #[serde(default, rename = "webUrl")]
    web_url: Option<String>,
}

/// Microsoft OneDrive implementation of [`StoragePort`].
///
/// Stores encrypted chunks under `cloudless/{user_id}/{hash}` inside the
/// Microsoft Graph app folder (`/me/drive/special/approot`) so CloudLess only
/// receives app-folder access, never full-drive access.
pub struct OneDriveStorageAdaptor {
    client: reqwest::Client,
    /// Refreshed when about to expire and on 401, one refresh at a time: one
    /// adaptor serves a whole backup job.
    access_token: OAuthAccessToken,
    refresh_token: RwLock<String>,
    client_id: String,
    tenant: String,
    graph_api: String,
    token_base: String,
    layout: OneDriveStorageLayout,
    /// Backoff for transient failures. Always [`RetryPolicy::CLOUD_DRIVE`] in
    /// production; tests against the local fake set a zero-delay policy.
    retry_policy: RetryPolicy,
}

#[derive(Clone, Copy)]
enum OneDriveStorageLayout {
    BackupChunks,
    RestoredFiles,
}

impl OneDriveStorageAdaptor {
    /// Creates a OneDrive adapter and immediately refreshes an access token.
    ///
    /// Early token refresh fails fast when the user revoked CloudLess access,
    /// letting callers mark the remote storage as needing reauthorization.
    pub async fn new(creds: OneDriveCredentials, storage_id: Uuid) -> AppResult<Self> {
        Self::new_with_base_urls(
            creds,
            storage_id,
            GRAPH_API.to_string(),
            TOKEN_BASE.to_string(),
        )
        .await
    }

    /// Creates a OneDrive adapter using explicit API bases for production or tests.
    async fn new_with_base_urls(
        creds: OneDriveCredentials,
        storage_id: Uuid,
        graph_api: String,
        token_base: String,
    ) -> AppResult<Self> {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .build()
            .map_err(|e| AppError::Internal {
                message: "failed to build HTTP client".into(),
                source: Some(Box::new(e)),
            })?;

        let adaptor = Self {
            client,
            access_token: OAuthAccessToken::new(system_clock()),
            refresh_token: RwLock::new(creds.refresh_token),
            client_id: creds.client_id,
            tenant: normalize_tenant(&creds.tenant),
            graph_api: graph_api.trim_end_matches('/').to_string(),
            token_base: token_base.trim_end_matches('/').to_string(),
            layout: OneDriveStorageLayout::BackupChunks,
            retry_policy: RetryPolicy::CLOUD_DRIVE,
        };

        if let Err(e) = adaptor.do_refresh_access_token().await {
            return match e {
                OneDriveBackendError::Auth { .. } => {
                    tracing::warn!(
                        %storage_id,
                        "Microsoft OneDrive refresh token expired or revoked"
                    );
                    Err(AppError::AuthTokenExpired { storage_id })
                }
                other => Err(AppError::from(other)),
            };
        }

        Ok(adaptor)
    }

    /// Creates a OneDrive adapter that interprets object keys as restored file
    /// paths under `cloudless-restored/{user_id}/`.
    pub async fn new_for_restored_files(
        creds: OneDriveCredentials,
        storage_id: Uuid,
    ) -> AppResult<Self> {
        let mut adaptor = Self::new(creds, storage_id).await?;
        adaptor.layout = OneDriveStorageLayout::RestoredFiles;
        Ok(adaptor)
    }

    /// Resolves a restored file key to the provider URL opened in OneDrive.
    ///
    /// Restore reports persist object keys, not provider-specific file IDs, so
    /// this performs a fresh metadata lookup and lets Microsoft Graph return the
    /// current web URL for that restored file.
    pub async fn web_url_for_restored_file(&self, key: &ObjectKey) -> AppResult<String> {
        let url = self.metadata_url(key).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let url = url.clone();

            async move {
                let resp = client
                    .get(&url)
                    .bearer_auth(token)
                    .query(&[("$select", "webUrl")])
                    .send()
                    .await?;
                let status = resp.status();
                if status.is_success() {
                    let item: DriveItem =
                        resp.json().await.map_err(|e| OneDriveBackendError::Other {
                            source: Some(Box::new(e)),
                        })?;
                    return item.web_url.ok_or_else(|| OneDriveBackendError::Other {
                        source: Some("OneDrive did not return a webUrl".into()),
                    });
                }
                Err(Self::graph_error(status, resp, "file metadata lookup").await)
            }
        })
        .await
        .map_err(AppError::from)
    }

    /// Exchanges the refresh token for a short-lived access token.
    async fn do_refresh_access_token(&self) -> Result<(), OneDriveBackendError> {
        tracing::debug!("Refreshing Microsoft OneDrive OAuth access token");
        let refresh_token = self.refresh_token.read().await.clone();
        let token_url = format!(
            "{}/{}/oauth2/v2.0/token",
            self.token_base,
            encode_path_segment(&self.tenant)
        );
        let resp = self
            .client
            .post(token_url)
            .form(&[
                ("client_id", self.client_id.as_str()),
                ("refresh_token", refresh_token.as_str()),
                ("grant_type", "refresh_token"),
                ("scope", ONEDRIVE_SCOPE),
            ])
            .send()
            .await?;

        if !resp.status().is_success() {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            tracing::error!(
                status = %status,
                body = %body,
                "Microsoft OneDrive OAuth token refresh failed"
            );
            return Err(
                if status == reqwest::StatusCode::UNAUTHORIZED
                    || status == reqwest::StatusCode::BAD_REQUEST
                {
                    OneDriveBackendError::Auth {
                        source: Some(body.into()),
                    }
                } else {
                    let message = readable_graph_error(status, &body, "token refresh");
                    if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error()
                    {
                        OneDriveBackendError::UserFacing { message }
                    } else {
                        OneDriveBackendError::Other {
                            source: Some(message.into()),
                        }
                    }
                },
            );
        }

        let token_resp: TokenResponse =
            resp.json().await.map_err(|e| OneDriveBackendError::Other {
                source: Some(Box::new(e)),
            })?;

        self.access_token
            .store(token_resp.access_token, token_resp.expires_in)
            .await;
        if let Some(next_refresh_token) = token_resp.refresh_token {
            *self.refresh_token.write().await = next_refresh_token;
        }
        tracing::debug!("Microsoft OneDrive OAuth access token refreshed successfully");
        Ok(())
    }

    /// Returns the bearer token, refreshing it first if it is about to expire.
    async fn fresh_token(&self) -> Result<String, OneDriveBackendError> {
        self.access_token
            .fresh(|| self.do_refresh_access_token())
            .await
    }

    /// Executes an operation with refresh-on-401 plus exponential backoff for
    /// transient failures (429 rate limits, 5xx, dropped connections).
    async fn with_retry<F, Fut, T>(&self, f: F) -> Result<T, OneDriveBackendError>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Result<T, OneDriveBackendError>>,
    {
        retry_with_policy(
            &self.retry_policy,
            OneDriveBackendError::is_transient,
            || self.with_auth_refresh(&f),
        )
        .await
    }

    /// One attempt of an operation, refreshing the access token once on 401.
    /// Kept separate from the backoff loop so token refresh and transient retry
    /// compose: each backoff attempt gets its own refresh-on-401 chance.
    async fn with_auth_refresh<F, Fut, T>(&self, f: &F) -> Result<T, OneDriveBackendError>
    where
        F: Fn(String) -> Fut,
        Fut: std::future::Future<Output = Result<T, OneDriveBackendError>>,
    {
        // At most one refresh and one retry per attempt: a second 401 is
        // returned as `Auth`, which the backoff loop does not retry.
        let token = self.fresh_token().await?;
        match f(token.clone()).await {
            Ok(value) => Ok(value),
            Err(OneDriveBackendError::Auth { .. }) => {
                tracing::warn!("Microsoft OneDrive 401 — refreshing access token");
                let new_token = self
                    .access_token
                    .refresh_rejected(&token, || self.do_refresh_access_token())
                    .await?;
                f(new_token).await
            }
            Err(e) => Err(e),
        }
    }

    /// Builds the Graph metadata URL for a CloudLess object key.
    fn metadata_url(&self, key: &ObjectKey) -> Result<String, OneDriveBackendError> {
        let path = match self.layout {
            OneDriveStorageLayout::BackupChunks => graph_cloudless_path(key)?,
            OneDriveStorageLayout::RestoredFiles => graph_restored_path(key)?,
        };
        Ok(format!(
            "{}/me/drive/special/approot:/{}",
            self.graph_api, path
        ))
    }

    /// Builds the Graph content URL for a CloudLess object key.
    fn content_url(&self, key: &ObjectKey) -> Result<String, OneDriveBackendError> {
        Ok(format!("{}:/content", self.metadata_url(key)?))
    }

    /// Builds the Graph children URL for a `{user_id}/` prefix.
    fn children_url(&self, prefix: &ObjectKey) -> Result<(String, String), OneDriveBackendError> {
        let (user_id, _) = parse_object_key(prefix)?;
        let user_path = format!("cloudless/{}", encode_path_segment(user_id));
        Ok((
            format!(
                "{}/me/drive/special/approot:/{}:/children",
                self.graph_api, user_path
            ),
            user_id.to_string(),
        ))
    }

    /// Maps a non-success Graph response to a typed adapter error.
    async fn graph_error(
        status: reqwest::StatusCode,
        resp: reqwest::Response,
        context: &str,
    ) -> OneDriveBackendError {
        if status == reqwest::StatusCode::UNAUTHORIZED {
            return OneDriveBackendError::Auth { source: None };
        }
        if status == reqwest::StatusCode::NOT_FOUND {
            return OneDriveBackendError::NotFound { source: None };
        }
        let body = resp.text().await.unwrap_or_default();
        tracing::warn!(
            status = %status,
            context = %context,
            body = %body,
            "Microsoft OneDrive request failed"
        );
        let message = readable_graph_error(status, &body, context);
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            return OneDriveBackendError::UserFacing { message };
        }
        OneDriveBackendError::Other {
            source: Some(message.into()),
        }
    }

    /// Returns `true` when the stored token can still access OneDrive app root.
    pub async fn test_connection(creds: OneDriveCredentials, storage_id: Uuid) -> AppResult<bool> {
        let adaptor = Self::new(creds, storage_id).await?;
        adaptor
            .with_retry(|token| {
                let client = adaptor.client.clone();
                let url = format!("{}/me/drive/special/approot", adaptor.graph_api);

                async move {
                    let resp = client.get(url).bearer_auth(token).send().await?;
                    let status = resp.status();
                    if status.is_success() {
                        return Ok(true);
                    }
                    Err(Self::graph_error(status, resp, "app folder lookup").await)
                }
            })
            .await
            .map_err(AppError::from)
    }
}

impl OneDriveStorageAdaptor {
    /// Builds the PUT that uploads object content to `url`.
    ///
    /// Carries a size-aware deadline ([`transfer_deadline_for_len`]) instead of
    /// the client's short metadata timeout, so a slow link can finish a full chunk.
    fn upload_request(
        client: &reqwest::Client,
        url: &str,
        token: &str,
        data: Vec<u8>,
    ) -> reqwest::RequestBuilder {
        let deadline = transfer_deadline_for_len(data.len());
        client
            .put(url)
            .bearer_auth(token)
            .header("Content-Type", "application/octet-stream")
            .timeout(deadline)
            .body(data)
    }

    /// Builds the GET that downloads object content from `url`.
    ///
    /// Graph does not report the size before the body arrives, so the deadline
    /// (which covers the redirect and the whole body) is the one for the
    /// largest chunk object ([`max_object_deadline`]).
    fn download_request(
        client: &reqwest::Client,
        url: &str,
        token: &str,
    ) -> reqwest::RequestBuilder {
        client
            .get(url)
            .bearer_auth(token)
            .timeout(max_object_deadline())
    }
}

#[async_trait]
impl StoragePort for OneDriveStorageAdaptor {
    /// Uploads encrypted chunk bytes into the OneDrive app folder.
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        let url = self.content_url(key).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let url = url.clone();
            let data = data.clone();

            async move {
                let resp = Self::upload_request(&client, &url, &token, data)
                    .send()
                    .await?;
                let status = resp.status();
                if status.is_success() {
                    return Ok(());
                }
                Err(Self::graph_error(status, resp, "file upload").await)
            }
        })
        .await
        .map_err(AppError::from)
    }

    /// Downloads encrypted chunk bytes from the OneDrive app folder.
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        let url = self.content_url(key).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let url = url.clone();

            async move {
                let resp = Self::download_request(&client, &url, &token).send().await?;
                let status = resp.status();
                if status.is_success() {
                    let bytes = resp
                        .bytes()
                        .await
                        .map_err(|e| OneDriveBackendError::Network {
                            source: Some(Box::new(e)),
                        })?;
                    return Ok(bytes.to_vec());
                }
                Err(Self::graph_error(status, resp, "file download").await)
            }
        })
        .await
        .map_err(AppError::from)
    }

    /// Deletes a chunk from OneDrive, treating missing objects as already deleted.
    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        let url = self.metadata_url(key).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let url = url.clone();

            async move {
                let resp = client.delete(url).bearer_auth(token).send().await?;
                let status = resp.status();
                if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
                    return Ok(());
                }
                Err(Self::graph_error(status, resp, "file delete").await)
            }
        })
        .await
        .map_err(AppError::from)
    }

    /// Lists chunks under the user-prefixed folder for adapter parity.
    async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        let (url, user_id) = self.children_url(prefix).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let initial_url = url.clone();
            let user_id = user_id.clone();

            async move {
                let mut out = Vec::new();
                let mut next_url = Some(initial_url);

                while let Some(url) = next_url {
                    let resp = client.get(url).bearer_auth(&token).send().await?;
                    let status = resp.status();
                    if status == reqwest::StatusCode::NOT_FOUND {
                        return Ok(out);
                    }
                    if !status.is_success() {
                        return Err(Self::graph_error(status, resp, "file list").await);
                    }

                    let page: DriveChildrenResponse =
                        resp.json().await.map_err(|e| OneDriveBackendError::Other {
                            source: Some(Box::new(e)),
                        })?;
                    for item in page.value {
                        out.push(ObjectKey::new(format!("{}/{}", user_id, item.name)));
                    }
                    next_url = page.next_link;
                }

                Ok(out)
            }
        })
        .await
        .map_err(AppError::from)
    }

    /// Checks whether a chunk exists in the OneDrive app folder.
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        let url = self.metadata_url(key).map_err(AppError::from)?;
        self.with_retry(|token| {
            let client = self.client.clone();
            let url = url.clone();

            async move {
                let resp = client.get(url).bearer_auth(token).send().await?;
                let status = resp.status();
                if status.is_success() {
                    return Ok(true);
                }
                if status == reqwest::StatusCode::NOT_FOUND {
                    return Ok(false);
                }
                Err(Self::graph_error(status, resp, "file metadata lookup").await)
            }
        })
        .await
        .map_err(AppError::from)
    }
}

/// Normalizes an empty tenant to `common` so public Microsoft accounts work.
fn normalize_tenant(tenant: &str) -> String {
    let trimmed = tenant.trim();
    if trimmed.is_empty() {
        "common".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Percent-encodes a path segment for Microsoft Graph path syntax.
fn encode_path_segment(segment: &str) -> String {
    utf8_percent_encode(segment, PATH_SEGMENT_ENCODE_SET).to_string()
}

/// Parses and validates the CloudLess chunk object key.
fn parse_object_key(key: &ObjectKey) -> Result<(&str, &str), OneDriveBackendError> {
    let raw = key.as_str();
    let (user_id, hash) = raw
        .split_once('/')
        .ok_or_else(|| invalid_key_error(raw, "expected {user_id}/{hash}"))?;
    if user_id.is_empty() || hash.is_empty() {
        return Err(invalid_key_error(raw, "empty path segment"));
    }
    if hash.contains('/') {
        return Err(invalid_key_error(raw, "too many path segments"));
    }
    validate_segment(raw, user_id)?;
    validate_segment(raw, hash)?;
    Ok((user_id, hash))
}

/// Builds the app-folder relative path for a validated CloudLess object key.
fn graph_cloudless_path(key: &ObjectKey) -> Result<String, OneDriveBackendError> {
    let (user_id, hash) = parse_object_key(key)?;
    Ok(format!(
        "cloudless/{}/{}",
        encode_path_segment(user_id),
        encode_path_segment(hash)
    ))
}

/// Builds the app-folder relative path for a restored plaintext output key.
fn graph_restored_path(key: &ObjectKey) -> Result<String, OneDriveBackendError> {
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
    Ok(parts
        .iter()
        .map(|segment| encode_path_segment(segment))
        .collect::<Vec<_>>()
        .join("/"))
}

/// Rejects path traversal and platform separators before URL construction.
fn validate_segment(raw_key: &str, segment: &str) -> Result<(), OneDriveBackendError> {
    if segment == "." || segment == ".." || segment.contains('\\') || segment.contains('\0') {
        return Err(invalid_key_error(raw_key, "unsafe path segment"));
    }
    Ok(())
}

/// Creates a typed invalid-key error without leaking into storage calls.
fn invalid_key_error(raw_key: &str, reason: &str) -> OneDriveBackendError {
    OneDriveBackendError::Other {
        source: Some(format!("invalid OneDrive object key `{raw_key}`: {reason}").into()),
    }
}

/// Converts Microsoft Graph HTTP failures into short messages safe for reports.
fn readable_graph_error(status: reqwest::StatusCode, body: &str, context: &str) -> String {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return "Microsoft OneDrive is rate limiting requests. Try again in a few minutes."
            .to_string();
    }
    if status.is_server_error() {
        return "Microsoft OneDrive is temporarily unavailable. Try again in a few minutes."
            .to_string();
    }

    let detail = sanitized_error_detail(body);
    if detail.is_empty() {
        format!("Microsoft OneDrive {context} failed ({status}).")
    } else {
        format!("Microsoft OneDrive {context} failed ({status}): {detail}")
    }
}

/// Removes raw HTML and caps provider error details before they reach users.
fn sanitized_error_detail(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('<')
        || trimmed.to_ascii_lowercase().contains("<html")
    {
        return String::new();
    }
    const MAX_DETAIL_CHARS: usize = 240;
    let mut detail: String = trimmed.chars().take(MAX_DETAIL_CHARS).collect();
    if trimmed.chars().count() > MAX_DETAIL_CHARS {
        detail.push_str("...");
    }
    detail
}

#[cfg(test)]
mod tests {

    /// Only rate limits / 5xx (`UserFacing`) and dropped connections (`Network`) are
    /// retried with backoff; auth, not-found and other errors must fail immediately so
    /// reauth prompts and real errors surface without a 15s delay.
    #[test]
    fn onedrive_is_transient_classifies_errors() {
        assert!(
            super::OneDriveBackendError::UserFacing {
                message: "rate limited".into()
            }
            .is_transient()
        );
        assert!(super::OneDriveBackendError::Network { source: None }.is_transient());
        assert!(!super::OneDriveBackendError::Auth { source: None }.is_transient());
        assert!(!super::OneDriveBackendError::NotFound { source: None }.is_transient());
        assert!(!super::OneDriveBackendError::Other { source: None }.is_transient());
    }
    use super::*;

    /// Builds an adapter without token refresh so URL helpers can be unit tested.
    fn test_adaptor() -> OneDriveStorageAdaptor {
        OneDriveStorageAdaptor {
            client: reqwest::Client::new(),
            access_token: OAuthAccessToken::preset("token"),
            refresh_token: RwLock::new("refresh".to_string()),
            client_id: "client-id".to_string(),
            tenant: "common".to_string(),
            graph_api: "https://graph.example.test/v1.0".to_string(),
            token_base: "https://login.example.test".to_string(),
            layout: OneDriveStorageLayout::BackupChunks,
            retry_policy: RetryPolicy::CLOUD_DRIVE,
        }
    }

    /// Ensures app-folder object paths preserve the CloudLess key layout.
    #[test]
    fn graph_cloudless_path_encodes_each_segment() {
        let key = ObjectKey::new("user id/hash:value".to_string());

        let path = graph_cloudless_path(&key).unwrap();

        assert_eq!(path, "cloudless/user%20id/hash%3Avalue");
    }

    /// Ensures traversal-like keys are rejected before any Graph request is made.
    #[test]
    fn parse_object_key_rejects_unsafe_segments() {
        for raw in [
            "user/../hash",
            "../hash",
            "user/hash/extra",
            "/hash",
            "user/",
        ] {
            let key = ObjectKey::new(raw.to_string());
            assert!(parse_object_key(&key).is_err(), "{raw} should be rejected");
        }
    }

    /// Ensures empty tenant config still targets Microsoft's public `common` authority.
    #[test]
    fn normalize_tenant_defaults_to_common() {
        assert_eq!(normalize_tenant(""), "common");
        assert_eq!(normalize_tenant("  "), "common");
        assert_eq!(normalize_tenant("organizations"), "organizations");
    }

    /// Ensures metadata and content URLs use Microsoft Graph app-folder syntax.
    #[test]
    fn adaptor_builds_app_folder_urls() {
        let adaptor = test_adaptor();
        let key = ObjectKey::new("user/hash".to_string());

        assert_eq!(
            adaptor.metadata_url(&key).unwrap(),
            "https://graph.example.test/v1.0/me/drive/special/approot:/cloudless/user/hash"
        );
        assert_eq!(
            adaptor.content_url(&key).unwrap(),
            "https://graph.example.test/v1.0/me/drive/special/approot:/cloudless/user/hash:/content"
        );
    }

    /// Ensures listing stays scoped to a single user folder under app root.
    #[test]
    fn adaptor_builds_children_url_for_user_prefix() {
        let adaptor = test_adaptor();
        let prefix = ObjectKey::new("user/anything".to_string());

        let (url, user_id) = adaptor.children_url(&prefix).unwrap();

        assert_eq!(user_id, "user");
        assert_eq!(
            url,
            "https://graph.example.test/v1.0/me/drive/special/approot:/cloudless/user:/children"
        );
    }

    /// Ensures transient Microsoft HTML error pages are converted into a short
    /// retryable message suitable for restore reports.
    #[test]
    fn readable_graph_error_hides_html_for_service_unavailable() {
        let message = readable_graph_error(
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
            "<!DOCTYPE html><html><body>Something went wrong</body></html>",
            "file download",
        );

        assert_eq!(
            message,
            "Microsoft OneDrive is temporarily unavailable. Try again in a few minutes."
        );
    }

    /// Ensures non-HTML provider errors are capped so reports do not become
    /// unreadable when the provider returns a long JSON/string body.
    #[test]
    fn sanitized_error_detail_caps_long_non_html_body() {
        let detail = sanitized_error_detail(&"x".repeat(300));

        assert_eq!(detail.len(), 243);
        assert!(detail.ends_with("..."));
    }

    /// Chunk uploads get a deadline that grows with the payload instead of the
    /// client's 60-second metadata timeout, so a full 4 MiB chunk on a slow
    /// link is not cut off. Built without sending: no network needed.
    #[test]
    fn upload_request_has_size_aware_deadline() {
        use crate::adapters::fixed_size_chunker::BACKUP_CHUNK_SIZE;
        let adaptor = test_adaptor();
        let url = adaptor
            .content_url(&ObjectKey::new("user/hash".to_string()))
            .expect("content url");
        let request = OneDriveStorageAdaptor::upload_request(
            &adaptor.client,
            &url,
            "token",
            vec![0u8; BACKUP_CHUNK_SIZE],
        )
        .build()
        .expect("build request");
        assert_eq!(request.method(), reqwest::Method::PUT);
        assert_eq!(
            request.timeout().copied(),
            Some(transfer_deadline_for_len(BACKUP_CHUNK_SIZE))
        );
        assert!(request.timeout().copied() > Some(std::time::Duration::from_secs(60)));
    }

    /// Downloads cannot know the size in advance, so they get the deadline for
    /// the largest chunk object (enough for 32 KiB/s), not the 60-second one.
    #[test]
    fn download_request_uses_max_object_deadline() {
        let adaptor = test_adaptor();
        let url = adaptor
            .content_url(&ObjectKey::new("user/hash".to_string()))
            .expect("content url");
        let request = OneDriveStorageAdaptor::download_request(&adaptor.client, &url, "token")
            .build()
            .expect("build request");
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(request.timeout().copied(), Some(max_object_deadline()));
    }

    /// Every recovery object key passes the OneDrive key rules and maps to
    /// `cloudless/{user_id}/{name}` with the name unchanged by percent-encoding.
    #[test]
    fn recovery_object_keys_are_valid_onedrive_keys() {
        for key in crate::domain::recovery_index::names::all_object_keys_for_tests() {
            let (user, name) = parse_object_key(&key).expect("valid key");
            assert_eq!(
                graph_cloudless_path(&key).expect("path"),
                format!("cloudless/{user}/{name}")
            );
        }
    }

    /// The OneDrive adaptor keeps its access token for its whole life (a backup
    /// job): building it makes one token request, later requests reuse the token
    /// while it is fresh, and a 401 refreshes it exactly once even when two
    /// requests hit the 401 together.
    #[tokio::test]
    async fn access_token_is_reused_and_refreshed_once_per_401() {
        use crate::adapters::fake_google_drive::FakeGoogleDrive;
        // The fake's token endpoint answers any `POST .../token`, which is the
        // shape of the Microsoft identity endpoint as well.
        let fake = FakeGoogleDrive::start().await;
        let creds = OneDriveCredentials {
            client_id: "fake-client".to_string(),
            refresh_token: "fake-refresh".to_string(),
            tenant: "common".to_string(),
            microsoft_user_id: None,
            microsoft_user_email: None,
        };
        let adaptor = OneDriveStorageAdaptor::new_with_base_urls(
            creds,
            Uuid::now_v7(),
            fake.base_url(),
            fake.base_url(),
        )
        .await
        .expect("adaptor builds");
        fake.with_state(|s| assert_eq!(s.token_requests, 1));

        let first = adaptor.fresh_token().await.expect("token");
        let again = adaptor.fresh_token().await.expect("token");
        assert_eq!(first, again);
        fake.with_state(|s| assert_eq!(s.token_requests, 1, "fresh token reused"));

        let (a, b) = tokio::join!(
            adaptor
                .access_token
                .refresh_rejected(&first, || adaptor.do_refresh_access_token()),
            adaptor
                .access_token
                .refresh_rejected(&first, || adaptor.do_refresh_access_token()),
        );
        let (a, b) = (a.expect("refresh"), b.expect("refresh"));
        assert_eq!(a, b);
        assert_ne!(a, first);
        fake.with_state(|s| assert_eq!(s.token_requests, 2, "one refresh for two 401s"));
    }

    // ── End-to-end retry / 401 regressions against the local fake ────────────
    //
    // These drive the real adaptor (real reqwest, real Graph URL building, real
    // status-code mapping) against `FakeGoogleDrive`, which also answers the
    // Microsoft identity token endpoint and the Graph app-folder calls. Nothing
    // here touches a real Microsoft account. Backoff delays are zero so the
    // tests are fast, but the attempt count is the production one.

    use crate::adapters::fake_google_drive::{FakeGoogleDrive, ScriptedReply};

    /// Production attempt count, no waiting between attempts.
    const NO_BACKOFF: RetryPolicy = RetryPolicy {
        max_attempts: RetryPolicy::CLOUD_DRIVE.max_attempts,
        base_delay: std::time::Duration::ZERO,
        max_delay: std::time::Duration::ZERO,
    };

    /// Credentials the fake accepts (it never checks the values).
    fn fake_creds() -> OneDriveCredentials {
        OneDriveCredentials {
            client_id: "fake-client".to_string(),
            refresh_token: "fake-refresh".to_string(),
            tenant: "common".to_string(),
            microsoft_user_id: None,
            microsoft_user_email: None,
        }
    }

    /// Builds the adaptor against `fake` (one token request) with zero backoff.
    async fn adaptor_against(fake: &FakeGoogleDrive) -> OneDriveStorageAdaptor {
        let mut adaptor = OneDriveStorageAdaptor::new_with_base_urls(
            fake_creds(),
            Uuid::now_v7(),
            fake.base_url(),
            fake.base_url(),
        )
        .await
        .expect("adaptor builds against the fake");
        adaptor.retry_policy = NO_BACKOFF;
        adaptor
    }

    /// A valid `{user_id}/{hash}` chunk key.
    fn chunk_key() -> ObjectKey {
        ObjectKey::new("user-1/chunk-abc".to_string())
    }

    /// A 429 and a 503 on upload, then a dropped connection on download, are all
    /// ridden out by the backoff loop: the chunk is stored and read back intact,
    /// and no token refresh happens (transient errors are not auth errors).
    #[tokio::test]
    async fn put_and_get_recover_from_rate_limit_outage_and_dropped_connection() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        fake.with_state(|s| {
            s.scripted_replies.extend([
                ScriptedReply::Status(429, r#"{"error":{"code":"activityLimitReached"}}"#),
                ScriptedReply::Status(503, "<html>Service Unavailable</html>"),
            ])
        });

        adaptor
            .put(&chunk_key(), b"encrypted-chunk".to_vec())
            .await
            .expect("upload succeeds on the third attempt");
        fake.with_state(|s| assert_eq!(s.graph_requests, 3, "429 + 503 + success"));

        fake.with_state(|s| s.scripted_replies.push_back(ScriptedReply::DropConnection));
        let bytes = adaptor
            .get(&chunk_key())
            .await
            .expect("download succeeds after the dropped connection");
        assert_eq!(bytes, b"encrypted-chunk");
        fake.with_state(|s| {
            assert_eq!(s.graph_requests, 5, "drop + success");
            assert_eq!(
                s.token_requests, 1,
                "transient errors never refresh the token"
            );
            assert_eq!(s.unauthorized, 0);
        });
    }

    /// When OneDrive stays unavailable, the adaptor stops after exactly the
    /// policy's attempts and fails loudly with the short, report-safe message
    /// (no HTML), instead of retrying forever or reporting success.
    #[tokio::test]
    async fn persistent_service_unavailable_fails_after_max_attempts() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        let attempts = NO_BACKOFF.max_attempts as usize;
        fake.with_state(|s| {
            for _ in 0..attempts {
                s.scripted_replies
                    .push_back(ScriptedReply::Status(503, "<!DOCTYPE html><html></html>"));
            }
        });

        let err = adaptor
            .get(&chunk_key())
            .await
            .expect_err("a persistent outage must fail the download");

        match err {
            AppError::Network { message, .. } => assert_eq!(
                message,
                "Microsoft OneDrive is temporarily unavailable. Try again in a few minutes."
            ),
            other => panic!("expected a Network error, got {other:?}"),
        }
        fake.with_state(|s| {
            assert_eq!(s.graph_requests, attempts, "exactly max_attempts tries");
            assert!(s.scripted_replies.is_empty());
        });
    }

    /// The access token is revoked mid-job (Graph answers 401): the adaptor
    /// refreshes once and the same request succeeds with the new token.
    #[tokio::test]
    async fn graph_401_mid_job_refreshes_once_and_succeeds() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        // The first Graph request is accepted; the second one finds every token
        // issued so far revoked.
        fake.with_state(|s| s.revoke_tokens_after_drive_requests = Some(1));

        adaptor
            .put(&chunk_key(), b"data".to_vec())
            .await
            .expect("upload with the first token");
        let exists = adaptor
            .exists(&chunk_key())
            .await
            .expect("exists succeeds after one refresh");

        assert!(exists);
        fake.with_state(|s| {
            assert_eq!(s.unauthorized, 1);
            assert_eq!(s.token_requests, 2, "build + one refresh on 401");
            assert_eq!(
                s.graph_requests, 3,
                "put + rejected exists + retried exists"
            );
        });
    }

    /// A 401 whose refresh is then refused (`invalid_grant`: the user revoked
    /// CloudLess in their Microsoft account) surfaces as PermissionDenied at once.
    /// The backoff loop must not retry it: six more refresh attempts would only
    /// delay the reauth prompt.
    #[tokio::test]
    async fn revoked_refresh_token_after_401_fails_without_backoff() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        fake.with_state(|s| {
            s.max_tokens_issued = Some(1);
            s.scripted_replies.push_back(ScriptedReply::Status(
                401,
                r#"{"error":"InvalidAuthenticationToken"}"#,
            ));
        });

        let err = adaptor
            .exists(&chunk_key())
            .await
            .expect_err("a revoked refresh token must fail the request");

        assert!(
            matches!(err, AppError::PermissionDenied { .. }),
            "expected PermissionDenied, got {err:?}"
        );
        fake.with_state(|s| {
            assert_eq!(s.token_requests, 2, "build + exactly one refused refresh");
            assert_eq!(s.graph_requests, 1, "the request is not repeated");
        });
    }

    /// Graph rejects the freshly refreshed token too (e.g. the app lost its
    /// app-folder permission): one refresh, one retry, then PermissionDenied.
    /// No refresh loop and no backoff retries.
    #[tokio::test]
    async fn second_401_after_refresh_is_returned_not_looped() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        fake.with_state(|s| {
            s.scripted_replies.extend([
                ScriptedReply::Status(401, r#"{"error":"unauthorized"}"#),
                ScriptedReply::Status(401, r#"{"error":"unauthorized"}"#),
            ])
        });

        let err = adaptor
            .put(&chunk_key(), b"data".to_vec())
            .await
            .expect_err("two 401s in a row must fail");

        assert!(
            matches!(err, AppError::PermissionDenied { .. }),
            "expected PermissionDenied, got {err:?}"
        );
        fake.with_state(|s| {
            assert_eq!(s.token_requests, 2, "build + one refresh");
            assert_eq!(s.graph_requests, 2, "original + one retry");
            assert_eq!(s.unauthorized, 2);
        });
    }

    /// The token is due for refresh before a request and the identity endpoint
    /// has a 500 hiccup: the refresh failure is transient, so the backoff loop
    /// retries the attempt (refresh included) and the upload goes through.
    #[tokio::test]
    async fn transient_token_refresh_failure_is_retried() {
        let fake = FakeGoogleDrive::start().await;
        // `expires_in: 0` makes every token due for refresh at once, so each
        // attempt starts with a token request.
        fake.with_state(|s| s.expires_in = 0);
        let adaptor = adaptor_against(&fake).await;
        fake.with_state(|s| s.fail_token_requests = 1);

        adaptor
            .put(&chunk_key(), b"data".to_vec())
            .await
            .expect("upload succeeds after the token endpoint recovers");

        fake.with_state(|s| {
            assert_eq!(s.token_requests, 3, "build + failed refresh + good refresh");
            assert_eq!(s.graph_requests, 1, "the upload itself is sent once");
        });
    }

    /// Building the adaptor with a revoked refresh token returns
    /// `AuthTokenExpired` for that storage, which callers turn into "reconnect
    /// OneDrive"; it is never a generic error.
    #[tokio::test]
    async fn build_with_revoked_refresh_token_is_auth_token_expired() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.reject_refresh_token = true);
        let storage_id = Uuid::now_v7();

        let result = OneDriveStorageAdaptor::new_with_base_urls(
            fake_creds(),
            storage_id,
            fake.base_url(),
            fake.base_url(),
        )
        .await;

        match result {
            Err(AppError::AuthTokenExpired { storage_id: got }) => assert_eq!(got, storage_id),
            Err(other) => panic!("expected AuthTokenExpired, got {other:?}"),
            Ok(_) => panic!("a revoked refresh token must not build an adaptor"),
        }
    }

    /// A Microsoft identity outage (500) while building is a temporary network
    /// error, not `AuthTokenExpired`: an outage must not ask the user to reconnect.
    #[tokio::test]
    async fn build_during_token_endpoint_outage_is_network_not_reauth() {
        let fake = FakeGoogleDrive::start().await;
        fake.with_state(|s| s.fail_token_requests = 1);

        let result = OneDriveStorageAdaptor::new_with_base_urls(
            fake_creds(),
            Uuid::now_v7(),
            fake.base_url(),
            fake.base_url(),
        )
        .await;

        match result {
            Err(AppError::Network { message, .. }) => assert_eq!(
                message,
                "Microsoft OneDrive is temporarily unavailable. Try again in a few minutes."
            ),
            Err(other) => panic!("expected Network, got {other:?}"),
            Ok(_) => panic!("a failed token request must not build an adaptor"),
        }
    }

    /// A missing chunk is reported at once (NotFound on download, `false` from
    /// exists, success for delete) and never retried: restore must surface a
    /// missing chunk, not hide it behind 15 s of backoff.
    #[tokio::test]
    async fn missing_object_is_reported_without_retry() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;

        let err = adaptor
            .get(&chunk_key())
            .await
            .expect_err("missing chunk must fail the download");
        assert!(
            matches!(err, AppError::NotFound { .. }),
            "expected NotFound, got {err:?}"
        );
        fake.with_state(|s| assert_eq!(s.graph_requests, 1, "404 is not retried"));

        assert!(!adaptor.exists(&chunk_key()).await.expect("exists"));
        adaptor
            .delete(&chunk_key())
            .await
            .expect("deleting a missing chunk is already done");
        fake.with_state(|s| assert_eq!(s.graph_requests, 3));
    }

    /// Upload, delete, then the chunk is gone: the delete really removes it and a
    /// later download is NotFound (guards the fake as much as the adaptor).
    #[tokio::test]
    async fn delete_removes_uploaded_object() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;

        adaptor
            .put(&chunk_key(), b"data".to_vec())
            .await
            .expect("upload");
        assert!(adaptor.exists(&chunk_key()).await.expect("exists"));
        adaptor.delete(&chunk_key()).await.expect("delete");

        assert!(!adaptor.exists(&chunk_key()).await.expect("exists"));
        assert!(matches!(
            adaptor.get(&chunk_key()).await,
            Err(AppError::NotFound { .. })
        ));
    }

    /// A 403 (not a rate limit) is a real error: one attempt, then an Internal
    /// error carrying Graph's detail so the failure is explainable.
    #[tokio::test]
    async fn forbidden_is_not_retried_and_keeps_detail() {
        let fake = FakeGoogleDrive::start().await;
        let adaptor = adaptor_against(&fake).await;
        fake.with_state(|s| {
            s.scripted_replies.push_back(ScriptedReply::Status(
                403,
                r#"{"error":{"code":"accessDenied"}}"#,
            ))
        });

        let err = adaptor
            .put(&chunk_key(), b"data".to_vec())
            .await
            .expect_err("403 must fail the upload");

        match err {
            AppError::Internal { message, .. } => {
                assert!(message.contains("403"), "status in message: {message}");
                assert!(
                    message.contains("accessDenied"),
                    "detail in message: {message}"
                );
            }
            other => panic!("expected Internal, got {other:?}"),
        }
        fake.with_state(|s| assert_eq!(s.graph_requests, 1, "403 is not retried"));
    }
}
