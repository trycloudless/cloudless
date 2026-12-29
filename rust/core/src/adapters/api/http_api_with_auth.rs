use api_types::{
    auth::{LoginRequest, LoginResponse, RefreshRequest, Tokens},
    error::ApiError,
};
use base64::Engine as _;
use reqwest::RequestBuilder;
use serde::de::DeserializeOwned;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

use crate::ports::api::{ApiClientError, ApiResult};

/// Whole-request timeout of every API call.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// On phones, how long an idle connection may stay in the pool before it is
/// dropped, and how long (by the wall clock) the pool may go unused before it is
/// replaced as a whole (see [`idle_pool_is_stale`]).
///
/// Why 10 s: iOS suspends the app a few seconds after the screen locks, and a
/// connection left idle across that is often dead when the app wakes (the API
/// server logged 13-34 s silent gaps; a lock of a few seconds resumed fine).
/// Within a backup the gap between two API calls is usually one 4 MiB chunk
/// upload to storage, a few seconds on a phone link, so the connection is still
/// reused while the backup runs; a longer gap costs only one new connection.
/// Desktop keeps reqwest's default (90 s): it is not suspended under a backup.
#[cfg(any(target_os = "android", target_os = "ios"))]
const PHONE_POOL_IDLE: Duration = Duration::from_secs(10);

/// Builds the HTTP client used for API calls (see [`HttpApi::new`]).
fn build_client() -> reqwest::Client {
    let builder = reqwest::Client::builder().timeout(REQUEST_TIMEOUT);
    #[cfg(any(target_os = "android", target_os = "ios"))]
    let builder = builder.pool_idle_timeout(PHONE_POOL_IDLE);
    builder.build().unwrap_or_else(|_| reqwest::Client::new())
}

/// Milliseconds since the Unix epoch by the wall clock (0 if the clock is before
/// 1970).
fn wall_clock_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// True when a pool last used at `last_used_ms` (wall clock, 0 = never) has been
/// idle for longer than `limit` at `now_ms`.
///
/// The wall clock is used on purpose: reqwest's own `pool_idle_timeout` measures
/// with a monotonic clock, which may not advance while the phone sleeps, so after
/// a long lock it can still hand out a connection the OS has already killed.
/// Only phones use it (desktop apps are not suspended under a backup).
#[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
fn idle_pool_is_stale(last_used_ms: u64, now_ms: u64, limit: Duration) -> bool {
    let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
    last_used_ms != 0 && now_ms.saturating_sub(last_used_ms) > limit_ms
}

/// The client that actually sends API requests, shared by every clone of an
/// [`HttpApi`] so that replacing it gives all adapters fresh connections at once.
struct Transport {
    client: std::sync::RwLock<reqwest::Client>,
    /// Wall-clock milliseconds of the last request start or end (0 = never).
    last_used_ms: AtomicU64,
    /// How many times the client was replaced (for logs and tests).
    resets: AtomicU64,
}

impl Transport {
    /// A transport with a newly built client.
    fn new() -> Self {
        Self {
            client: std::sync::RwLock::new(build_client()),
            last_used_ms: AtomicU64::new(0),
            resets: AtomicU64::new(0),
        }
    }

    /// The current client (a cheap handle onto its connection pool).
    fn client(&self) -> reqwest::Client {
        self.client
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Replaces the client with a new one, so the next request opens a new
    /// connection instead of reusing one from the old pool. Requests already in
    /// flight keep the old client until they finish.
    fn reset(&self) {
        *self
            .client
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = build_client();
        self.resets.fetch_add(1, Ordering::Relaxed);
    }

    /// Records that the pool was just used.
    fn touch(&self) {
        self.last_used_ms
            .store(wall_clock_millis(), Ordering::Relaxed);
    }

    /// The client for the next request. On phones, a pool unused for longer than
    /// [`PHONE_POOL_IDLE`] by the wall clock is replaced first (see
    /// [`idle_pool_is_stale`]).
    fn client_for_request(&self) -> reqwest::Client {
        #[cfg(any(target_os = "android", target_os = "ios"))]
        if idle_pool_is_stale(
            self.last_used_ms.load(Ordering::Relaxed),
            wall_clock_millis(),
            PHONE_POOL_IDLE,
        ) {
            tracing::debug!("API connection pool idle too long, opening a new connection");
            self.reset();
        }
        self.touch();
        self.client()
    }
}

#[derive(Clone)]
pub struct HttpApi {
    inner: Arc<RwLock<Option<Tokens>>>,
    /// Lets only one token refresh run at a time. Every clone that shares `inner`
    /// shares this lock as well.
    ///
    /// Why: refresh tokens are single-use, because the server revokes each one when it
    /// issues the next. A background backup and a UI call, sharing one token store,
    /// could both decide to refresh with the same refresh token. The loser got
    /// "session expired" and failed its request, which failed the whole backup.
    refresh_lock: Arc<Mutex<()>>,
    base_url: reqwest::Url,
    /// Builds requests: adapters call `client.post(url)` and pass the builder to
    /// [`HttpApi::send_with_auth`]. Requests sent through `HttpApi` run on the
    /// shared [`Transport`] client instead, so a broken pool can be replaced.
    pub client: reqwest::Client,
    transport: Arc<Transport>,
}

impl HttpApi {
    pub fn new(base_url: reqwest::Url) -> Self {
        Self {
            inner: Arc::new(RwLock::new(None)),
            refresh_lock: Arc::new(Mutex::new(())),
            base_url,
            client: build_client(),
            transport: Arc::new(Transport::new()),
        }
    }

    /// Sends `request` on the shared transport client.
    ///
    /// After a transient network failure (see
    /// [`ApiClientError::transient_network_error`]) the transport's client is
    /// replaced, so a retry by the caller goes out on a new connection instead of
    /// another pooled one that died with it (e.g. all idle connections are dead
    /// after the phone was locked). This never retries by itself: whether a
    /// request may be sent again is the caller's decision.
    async fn execute(&self, request: RequestBuilder) -> ApiResult<reqwest::Response> {
        let request = request.build()?;
        let result = self.transport.client_for_request().execute(request).await;
        self.transport.touch();
        match result {
            Ok(response) => Ok(response),
            Err(error) => {
                let error = ApiClientError::Transport(error);
                if error.transient_network_error().is_some() {
                    tracing::debug!(error = %error, "API request failed on the network, resetting connections");
                    self.transport.reset();
                }
                Err(error)
            }
        }
    }

    pub fn get_url(&self, uri: &str) -> ApiResult<reqwest::Url> {
        self.base_url
            .join(uri)
            .map_err(|e| ApiClientError::InvalidUrl(e.to_string()))
    }

    /// Reads the access and refresh token together, so a caller always holds a
    /// matching pair even while another task replaces them.
    async fn get_tokens(&self) -> Option<Tokens> {
        self.inner.read().await.clone()
    }

    async fn update_token(&self, tokens: Tokens) {
        *self.inner.write().await = Some(tokens);
    }

    /// Set tokens from external source (e.g. cookies in SSR website).
    pub async fn set_tokens(&self, access_token: String, refresh_token: String) {
        self.update_token(Tokens {
            access_token,
            refresh_token,
        })
        .await;
    }

    /// Forgets the access and refresh tokens (sign out). Every clone shares the
    /// same store, so all API adapters built from this client become
    /// unauthenticated at once. Tokens live only in memory, so this is the whole of
    /// sign-out on the client side.
    pub async fn clear_tokens(&self) {
        *self.inner.write().await = None;
    }

    /// Clears the tokens like [`HttpApi::clear_tokens`] and returns what was stored,
    /// in one step. Sign-out uses it so the local session is gone before the
    /// (best-effort) server revocation is even attempted, and no other task can
    /// pick the tokens up in between.
    pub async fn take_tokens(&self) -> Option<Tokens> {
        self.inner.write().await.take()
    }

    /// Creates a new `HttpApi` that shares the same HTTP client and base URL
    /// but has its own isolated token store. Use this in multi-user SSR contexts
    /// to avoid cross-request token leakage.
    pub fn with_tokens(&self, access_token: String, refresh_token: String) -> Self {
        Self {
            inner: Arc::new(RwLock::new(Some(Tokens {
                access_token,
                refresh_token,
            }))),
            refresh_lock: Arc::new(Mutex::new(())),
            base_url: self.base_url.clone(),
            client: self.client.clone(),
            transport: self.transport.clone(),
        }
    }

    /// Creates a new `HttpApi` sharing the same client/URL but with an empty
    /// (unauthenticated) token store.
    pub fn with_empty_tokens(&self) -> Self {
        Self {
            inner: Arc::new(RwLock::new(None)),
            refresh_lock: Arc::new(Mutex::new(())),
            base_url: self.base_url.clone(),
            client: self.client.clone(),
            transport: self.transport.clone(),
        }
    }

    async fn get_refresh_token(&self) -> Option<String> {
        self.inner
            .read()
            .await
            .as_ref()
            .map(|t| t.refresh_token.clone())
    }

    /// Exchanges the refresh token for a new token pair. Only one refresh runs at a
    /// time.
    ///
    /// `seen_refresh_token` is the refresh token the caller held when it decided a
    /// refresh was needed. Once the lock is held, a different stored token means
    /// another task already refreshed while this one waited. The new pair is then
    /// used as it is, and the old token, which the server has revoked, is never sent.
    async fn refresh_access_token(&self, seen_refresh_token: &str) -> ApiResult<()> {
        let _guard = self.refresh_lock.lock().await;
        let refresh_token = self
            .get_refresh_token()
            .await
            .ok_or_else(|| ApiClientError::InvalidUrl("Not authenticated".to_string()))?;
        if !refresh_still_needed(seen_refresh_token, &refresh_token) {
            tracing::debug!("Token already refreshed by a concurrent request");
            return Ok(());
        }

        let url = self.get_url("auth/refresh")?;
        let res = self
            .execute(
                self.client
                    .post(url)
                    .json(&RefreshRequest { refresh_token }),
            )
            .await?;

        if res.status().is_success() {
            let tokens = res.json::<Tokens>().await?;
            self.update_token(tokens).await;
            Ok(())
        } else {
            let api_err = res.json::<ApiError>().await?;
            Err(ApiClientError::Api(api_err))
        }
    }

    pub async fn login(&self, request: LoginRequest) -> ApiResult<LoginResponse> {
        let url = self.get_url("auth/login")?;
        let res = self.execute(self.client.post(url).json(&request)).await?;
        if res.status().is_success() {
            let login_response = res.json::<LoginResponse>().await?;
            self.update_token(Tokens {
                access_token: login_response.access_token.clone(),
                refresh_token: login_response.refresh_token.clone(),
            })
            .await;
            Ok(login_response)
        } else {
            let api_err = res.json::<ApiError>().await?;
            Err(crate::ports::api::ApiClientError::Api(api_err))
        }
    }

    #[tracing::instrument(skip(self, request))]
    pub async fn send<T: DeserializeOwned>(&self, request: RequestBuilder) -> ApiResult<T> {
        tracing::debug!("Sending request...");
        let res = self.execute(request).await.map_err(|e| {
            tracing::error!("Request failed: {}", e);
            e
        })?;
        let status = res.status();
        tracing::debug!("Received response with status: {}", status);
        let body = res.text().await?;

        if status.is_success() {
            serde_json::from_str(&body).map_err(|e| {
                ApiClientError::InvalidUrl(format!(
                    "Failed to parse response: {}. Body: {}",
                    e, body
                ))
            })
        } else {
            let api_err: ApiError = serde_json::from_str(&body).map_err(|e| {
                ApiClientError::InvalidUrl(format!(
                    "Failed to parse error response: {}. Status: {}. Body: {}",
                    e, status, body
                ))
            })?;
            Err(ApiClientError::Api(api_err))
        }
    }

    /// Decodes the `exp` claim from a JWT without verifying the signature.
    /// Returns the expiry as a Unix timestamp in seconds, or `None` if unparseable.
    fn jwt_exp(token: &str) -> Option<u64> {
        let payload = token.split('.').nth(1)?;
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .ok()?;
        let json: serde_json::Value = serde_json::from_slice(&decoded).ok()?;
        json.get("exp")?.as_u64()
    }

    /// Refreshes the access token if it expires within the next 60 seconds.
    /// Called before every authenticated request so long-running operations
    /// (large file uploads, restores, multi-chunk backups) never hit a
    /// mid-operation 401 due to token expiry.
    async fn refresh_if_expiring_soon(&self) -> ApiResult<()> {
        let tokens = match self.get_tokens().await {
            Some(t) => t,
            None => return Ok(()),
        };
        if let Some(exp) = Self::jwt_exp(&tokens.access_token) {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if exp <= now + 60 {
                tracing::debug!(
                    expires_in = exp.saturating_sub(now),
                    "Proactively refreshing token before it expires"
                );
                self.refresh_access_token(&tokens.refresh_token).await?;
            }
        }
        Ok(())
    }

    /// Sends an authenticated request and parses the JSON body. A non-success
    /// response is decoded as an [`ApiError`].
    pub async fn send_with_auth<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
    ) -> ApiResult<T> {
        let res = self.send_with_auth_response(request).await?;
        if res.status().is_success() {
            return Self::parse_response(res).await;
        }
        let api_err = res.json::<ApiError>().await?;
        Err(ApiClientError::Api(api_err))
    }

    /// Sends an authenticated request and returns the raw response, success or not.
    ///
    /// Refreshes the token first if it is about to expire, and on a 401 refreshes and
    /// retries once. Adapters that need to look at the status code themselves (for
    /// example to tell an old server's missing endpoint from a real "not found") use
    /// this; everything else should use [`HttpApi::send_with_auth`].
    pub async fn send_with_auth_response(
        &self,
        request: RequestBuilder,
    ) -> ApiResult<reqwest::Response> {
        self.refresh_if_expiring_soon().await?;

        let tokens = self
            .get_tokens()
            .await
            .ok_or_else(|| ApiClientError::InvalidUrl("Not authenticated".to_string()))?;

        // Clone the request for a potential retry after token refresh
        let retry_request = request.try_clone();

        let res = self
            .execute(request.bearer_auth(&tokens.access_token))
            .await?;

        // On 401, attempt token refresh and retry once
        if res.status() == reqwest::StatusCode::UNAUTHORIZED
            && let Some(retry) = retry_request
        {
            tracing::debug!("Got 401, attempting token refresh");
            self.refresh_access_token(&tokens.refresh_token).await?;
            let new_tokens = self
                .get_tokens()
                .await
                .ok_or_else(|| ApiClientError::InvalidUrl("Not authenticated".to_string()))?;
            return self
                .execute(retry.bearer_auth(&new_tokens.access_token))
                .await;
        }

        Ok(res)
    }

    /// Parses a successful HTTP response body as JSON.
    ///
    /// Handles empty response bodies (e.g. from endpoints returning `()`) by
    /// deserializing from `"null"` instead of the empty string.
    pub(crate) async fn parse_response<T: DeserializeOwned>(
        res: reqwest::Response,
    ) -> ApiResult<T> {
        let body = res.bytes().await?;
        if body.is_empty() {
            return serde_json::from_str("null").map_err(|e| {
                ApiClientError::InvalidUrl(format!("Failed to parse empty response: {e}"))
            });
        }
        serde_json::from_slice(&body)
            .map_err(|e| ApiClientError::InvalidUrl(format!("Failed to parse response: {e}")))
    }
}

/// A refresh is still needed only if the stored refresh token is the one the caller
/// saw. If it changed, a concurrent request has already refreshed.
fn refresh_still_needed(seen_refresh_token: &str, current_refresh_token: &str) -> bool {
    seen_refresh_token == current_refresh_token
}

#[cfg(test)]
mod tests {
    //! The concurrency tests run against a tiny fake HTTP server on a local port.
    //! Like the real API, it rotates refresh tokens: each one works once, and a
    //! reused one gets 401. That makes a lost refresh race show up as a failed call.

    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    /// Builds an unsigned JWT-shaped token whose payload carries `exp`. The client
    /// only decodes `exp`, so no signature is needed.
    fn fake_jwt(exp: u64, tag: &str) -> String {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(format!(r#"{{"exp":{exp},"tag":"{tag}"}}"#));
        format!("e30.{payload}.sig")
    }

    /// Seconds since the Unix epoch.
    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    /// State of the fake server: the one valid token pair, and how many refreshes
    /// it served.
    struct FakeAuthServer {
        current: Mutex<Tokens>,
        refreshes: AtomicUsize,
    }

    /// Reads one HTTP/1.1 request (headers plus `Content-Length` body) and returns
    /// (request line, headers, body).
    async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<(String, String, String)> {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            let n = stream.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&buf).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let head = text[..end].to_string();
                let len = head
                    .lines()
                    .find_map(|l| {
                        let lower = l.to_ascii_lowercase();
                        lower
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if buf.len() >= end + 4 + len {
                    let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + len]).to_string();
                    let line = head.lines().next().unwrap_or_default().to_string();
                    return Some((line, head, body));
                }
            }
        }
    }

    /// Writes a JSON response with the given status line.
    async fn respond(stream: &mut tokio::net::TcpStream, status: &str, body: &str) {
        let msg = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(msg.as_bytes()).await;
    }

    /// Serves `POST /auth/refresh` (rotating, single-use refresh tokens, with a short
    /// delay to widen any race) and `GET /ping` (200 only for the current access
    /// token, else 401). Returns the base URL and the shared state.
    async fn start_fake_server(initial: Tokens) -> (reqwest::Url, Arc<FakeAuthServer>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let state = Arc::new(FakeAuthServer {
            current: Mutex::new(initial),
            refreshes: AtomicUsize::new(0),
        });
        let server = state.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let server = server.clone();
                tokio::spawn(async move {
                    while let Some((line, head, body)) = read_request(&mut stream).await {
                        let unauthorized =
                            serde_json::to_string(&ApiError::Unauthorized).unwrap_or_default();
                        if line.starts_with("POST /auth/refresh") {
                            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                            let req: RefreshRequest =
                                serde_json::from_str(&body).expect("refresh body");
                            let mut current = server.current.lock().await;
                            if req.refresh_token != current.refresh_token {
                                respond(&mut stream, "401 Unauthorized", &unauthorized).await;
                                continue;
                            }
                            let n = server.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
                            *current = Tokens {
                                access_token: fake_jwt(now() + 3600, &format!("a{n}")),
                                refresh_token: format!("r{n}"),
                            };
                            let json = serde_json::to_string(&*current).unwrap_or_default();
                            respond(&mut stream, "200 OK", &json).await;
                        } else {
                            let current = server.current.lock().await.access_token.clone();
                            let authorized = head.lines().any(|l| {
                                l.eq_ignore_ascii_case(&format!("authorization: Bearer {current}"))
                            });
                            if authorized {
                                respond(&mut stream, "200 OK", "{}").await;
                            } else {
                                respond(&mut stream, "401 Unauthorized", &unauthorized).await;
                            }
                        }
                    }
                });
            }
        });
        let url = reqwest::Url::parse(&format!("http://{addr}/")).expect("url");
        (url, state)
    }

    /// Sends one authenticated `GET /ping` and discards the body.
    async fn ping(api: &HttpApi) -> ApiResult<serde_json::Value> {
        let url = api.get_url("ping")?;
        api.send_with_auth(api.client.get(url)).await
    }

    /// Fake server for the connection tests: answers `GET /ping` with 200 and
    /// keeps the connection open, and closes the connection without answering
    /// `GET /drop` (what a request on a connection killed by a phone lock looks
    /// like). Returns the base URL and the number of connections accepted.
    async fn start_connection_server() -> (reqwest::Url, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = connections.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    while let Some((line, _, _)) = read_request(&mut stream).await {
                        if line.starts_with("GET /drop") {
                            return;
                        }
                        respond(&mut stream, "200 OK", "{}").await;
                    }
                });
            }
        });
        let url = reqwest::Url::parse(&format!("http://{addr}/")).expect("url");
        (url, connections)
    }

    /// Sends one unauthenticated `GET /<path>` through `HttpApi::send`.
    async fn get(api: &HttpApi, path: &str) -> ApiResult<serde_json::Value> {
        let url = api.get_url(path)?;
        api.send(api.client.get(url)).await
    }

    /// The wall-clock idle check: a never-used pool is not stale, a pool used
    /// within the limit is kept, one idle for longer is replaced. A clock that went
    /// backwards (now before last use) does not count as idle.
    #[test]
    fn idle_pool_is_stale_only_after_the_limit() {
        let limit = Duration::from_secs(10);
        assert!(!idle_pool_is_stale(0, 99_000_000, limit), "never used");
        assert!(
            !idle_pool_is_stale(1_000_000, 1_010_000, limit),
            "exactly at the limit"
        );
        assert!(
            idle_pool_is_stale(1_000_000, 1_010_001, limit),
            "past the limit"
        );
        assert!(
            !idle_pool_is_stale(1_000_000, 900_000, limit),
            "clock went back"
        );
    }

    /// A request whose connection closes before the answer (the phone-lock case)
    /// replaces the client, so the caller's retry goes out on a new connection;
    /// the retry then succeeds.
    #[tokio::test]
    async fn connection_closed_mid_request_resets_the_pool() {
        let (url, connections) = start_connection_server().await;
        let api = HttpApi::new(url);
        assert!(get(&api, "ping").await.is_ok());

        let err = get(&api, "drop")
            .await
            .expect_err("server closed the connection");
        assert!(err.transient_network_error().is_some(), "got: {err:?}");
        assert_eq!(api.transport.resets.load(Ordering::Relaxed), 1);

        assert!(get(&api, "ping").await.is_ok(), "retry succeeds");
        assert_eq!(connections.load(Ordering::SeqCst), 2);
    }

    /// After a reset, the next request opens a new connection even though the
    /// old pooled one is still alive: a retry never reuses a pooled connection
    /// that may have died together with the one that failed.
    #[tokio::test]
    async fn reset_makes_the_next_request_use_a_new_connection() {
        let (url, connections) = start_connection_server().await;
        let api = HttpApi::new(url);
        assert!(get(&api, "ping").await.is_ok());
        assert!(get(&api, "ping").await.is_ok());
        assert_eq!(
            connections.load(Ordering::SeqCst),
            1,
            "keep-alive reuses it"
        );

        api.transport.reset();
        assert!(get(&api, "ping").await.is_ok());
        assert_eq!(connections.load(Ordering::SeqCst), 2);
    }

    /// An answer from the server, even an error (401 here), is not a network
    /// failure and leaves the pool alone; clones share the same transport.
    #[tokio::test]
    async fn api_error_answers_do_not_reset_the_pool() {
        let (url, _server) = start_fake_server(Tokens {
            access_token: "server-only".into(),
            refresh_token: "r-server".into(),
        })
        .await;
        let api = HttpApi::new(url);
        let clone = api.with_empty_tokens();
        api.set_tokens(fake_jwt(now() + 5, "a0"), "r-revoked".into())
            .await;

        let err = ping(&api).await.expect_err("must fail");
        assert!(matches!(err, ApiClientError::Api(ApiError::Unauthorized)));
        assert_eq!(api.transport.resets.load(Ordering::Relaxed), 0);
        clone.transport.reset();
        assert_eq!(api.transport.resets.load(Ordering::Relaxed), 1, "shared");
    }

    /// The pure check: refresh only while the stored token is the one we saw.
    #[test]
    fn refresh_still_needed_only_for_unchanged_token() {
        assert!(refresh_still_needed("r0", "r0"));
        assert!(!refresh_still_needed("r0", "r1"));
    }

    /// Ten concurrent requests all see an access token about to expire. Exactly one
    /// refresh goes to the server, the other nine reuse its result, and every request
    /// succeeds. Before the refresh lock, each request refreshed with the same
    /// single-use token, and all but one failed with 401 ("session expired").
    #[tokio::test]
    async fn concurrent_requests_share_one_proactive_refresh() {
        let initial = Tokens {
            access_token: fake_jwt(now() + 5, "a0"),
            refresh_token: "r0".into(),
        };
        let (url, server) = start_fake_server(initial.clone()).await;
        let api = HttpApi::new(url);
        api.set_tokens(initial.access_token, initial.refresh_token)
            .await;

        let calls: Vec<_> = (0..10)
            .map(|_| {
                let api = api.clone();
                tokio::spawn(async move { ping(&api).await })
            })
            .collect();
        for call in calls {
            let result = call.await.expect("task panicked");
            assert!(result.is_ok(), "request failed: {:?}", result.err());
        }
        assert_eq!(server.refreshes.load(Ordering::SeqCst), 1);
    }

    /// The access token is rejected (401) although it does not look expired, e.g.
    /// the server restarted with a new secret. Concurrent requests share one refresh
    /// and then all succeed on retry.
    #[tokio::test]
    async fn concurrent_401s_share_one_refresh_and_retry() {
        let (url, server) = start_fake_server(Tokens {
            access_token: "server-only".into(),
            refresh_token: "r0".into(),
        })
        .await;
        let api = HttpApi::new(url);
        // Far from expiry, so the client won't refresh before sending, but the
        // server doesn't recognise it.
        api.set_tokens(fake_jwt(now() + 3600, "stale"), "r0".into())
            .await;

        let calls: Vec<_> = (0..10)
            .map(|_| {
                let api = api.clone();
                tokio::spawn(async move { ping(&api).await })
            })
            .collect();
        for call in calls {
            let result = call.await.expect("task panicked");
            assert!(result.is_ok(), "request failed: {:?}", result.err());
        }
        assert_eq!(server.refreshes.load(Ordering::SeqCst), 1);
    }

    /// A refresh token the server no longer accepts still fails loudly, so the user is
    /// asked to sign in again instead of the request silently succeeding.
    #[tokio::test]
    async fn revoked_refresh_token_fails_loudly() {
        let (url, _server) = start_fake_server(Tokens {
            access_token: "server-only".into(),
            refresh_token: "r-server".into(),
        })
        .await;
        let api = HttpApi::new(url);
        api.set_tokens(fake_jwt(now() + 5, "a0"), "r-revoked".into())
            .await;

        let err = ping(&api).await.expect_err("must fail");
        assert!(
            matches!(err, ApiClientError::Api(ApiError::Unauthorized)),
            "got: {err:?}"
        );
    }

    /// Sign out: clearing tokens on one handle clears them for every clone (each
    /// API adapter holds a clone), and leaves isolated `with_tokens` stores alone.
    #[tokio::test]
    async fn take_tokens_returns_the_pair_and_signs_every_clone_out() {
        // Sign-out takes the tokens to revoke them on the server; after that, no
        // clone of the client may still hold them.
        let api = HttpApi::new(reqwest::Url::parse("http://localhost:1/").expect("url"));
        let clone = api.clone();
        api.set_tokens("access".to_string(), "refresh".to_string())
            .await;

        let taken = clone.take_tokens().await.expect("tokens were set");
        assert_eq!(taken.refresh_token, "refresh");
        assert!(api.get_tokens().await.is_none());
        assert!(clone.take_tokens().await.is_none(), "second take is empty");
    }

    #[tokio::test]
    async fn clear_tokens_clears_every_shared_clone() {
        let api = HttpApi::new(reqwest::Url::parse("http://localhost:1/").unwrap());
        api.set_tokens("access".to_string(), "refresh".to_string())
            .await;
        let adapter_copy = api.clone();
        let isolated = api.with_tokens("other".to_string(), "other-refresh".to_string());
        assert!(adapter_copy.get_tokens().await.is_some());

        api.clear_tokens().await;

        assert!(api.get_tokens().await.is_none());
        assert!(
            adapter_copy.get_tokens().await.is_none(),
            "clones share the token store, so they are signed out too"
        );
        assert!(
            isolated.get_tokens().await.is_some(),
            "a separate token store is not affected"
        );
    }
}
