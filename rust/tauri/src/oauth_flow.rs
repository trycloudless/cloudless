//! One browser OAuth flow at a time (UX-SETUP-05 / N7).
//!
//! Google Drive, OneDrive and Dropbox connect through a loopback listener that waits for
//! the browser redirect. Before this module, "Open browser again" started a
//! whole new flow (and a new listener) each time, the Google wait had no
//! deadline, and nothing could stop a wait the user had given up on.
//!
//! [`OAuthFlows`] (held in `AppState`) remembers the single running flow: its
//! cancel token and its authorization URL. Starting a flow cancels any older
//! one, `reopen_oauth_url` reopens the same URL instead of starting over, and
//! `cancel_oauth` stops the wait. [`accept_callback`] is the shared accept loop
//! with a deadline and cancellation.
//!
//! The PKCE loopback helpers below (redirect URI validation, PKCE challenge,
//! callback parsing) are shared by OneDrive and Dropbox.

use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::error::{TauriError, TauriResult};

/// How long a flow waits for the browser redirect before giving up.
pub const OAUTH_CALLBACK_TIMEOUT: Duration = Duration::from_secs(300);

/// How often the accept loop checks for a connection, the deadline and cancel.
const ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(100);

/// Shown when the browser never came back within [`OAUTH_CALLBACK_TIMEOUT`].
pub const OAUTH_TIMED_OUT_MESSAGE: &str =
    "The browser didn't finish connecting within 5 minutes. Try connecting again.";

/// Shown when the user cancelled the wait (or a newer flow replaced it).
pub const OAUTH_CANCELLED_MESSAGE: &str = "Connecting was cancelled.";

/// Shown by `reopen_oauth_url` when no flow is waiting.
pub const NO_OAUTH_FLOW_MESSAGE: &str =
    "Nothing is waiting for the browser any more. Start connecting again.";

/// The flow currently waiting for its browser redirect.
struct ActiveOAuth {
    id: Uuid,
    cancel: CancellationToken,
    auth_url: Option<String>,
}

/// Registry of the one running OAuth flow. Cheap to clone; clones share state.
#[derive(Clone, Default)]
pub struct OAuthFlows {
    inner: Arc<Mutex<Option<ActiveOAuth>>>,
}

impl OAuthFlows {
    /// Locks the registry. A poisoned lock still holds valid data (every
    /// update is a single assignment), so it is recovered rather than panicking.
    fn lock(&self) -> MutexGuard<'_, Option<ActiveOAuth>> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Registers a new flow and cancels the previous one, if any, so only one
    /// listener waits at a time. The returned guard unregisters on drop.
    pub fn begin(&self) -> OAuthFlowGuard {
        let id = Uuid::now_v7();
        let cancel = CancellationToken::new();
        let previous = self.lock().replace(ActiveOAuth {
            id,
            cancel: cancel.clone(),
            auth_url: None,
        });
        if let Some(previous) = previous {
            tracing::info!("Starting a new OAuth flow; cancelling the previous one");
            previous.cancel.cancel();
        }
        OAuthFlowGuard {
            flows: self.clone(),
            id,
            cancel,
        }
    }

    /// The authorization URL of the running flow, once it has one.
    pub fn current_url(&self) -> Option<String> {
        self.lock().as_ref().and_then(|a| a.auth_url.clone())
    }

    /// Cancels the running flow. Returns false when nothing was running.
    pub fn cancel(&self) -> bool {
        match self.lock().take() {
            Some(active) => {
                active.cancel.cancel();
                true
            }
            None => false,
        }
    }
}

/// Handle a flow holds while it runs. Dropping it unregisters the flow, but
/// only if a newer flow hasn't replaced it.
pub struct OAuthFlowGuard {
    flows: OAuthFlows,
    id: Uuid,
    cancel: CancellationToken,
}

impl OAuthFlowGuard {
    /// Records the authorization URL so `reopen_oauth_url` can open it again.
    pub fn set_auth_url(&self, url: &str) {
        if let Some(active) = self.flows.lock().as_mut() {
            if active.id == self.id {
                active.auth_url = Some(url.to_owned());
            }
        }
    }

    /// Token that fires when this flow is cancelled or replaced.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }
}

impl Drop for OAuthFlowGuard {
    fn drop(&mut self) {
        let mut slot = self.flows.lock();
        if slot.as_ref().is_some_and(|a| a.id == self.id) {
            *slot = None;
        }
    }
}

/// Binds the loopback listener. A just-cancelled flow on a fixed port (the
/// OneDrive redirect) releases it within one poll interval, so binding is
/// retried briefly before failing.
pub async fn bind_loopback(addr: impl ToSocketAddrs + Clone) -> TauriResult<TcpListener> {
    let mut attempts = 0;
    loop {
        match TcpListener::bind(addr.clone()) {
            Ok(listener) => return Ok(listener),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse && attempts < 10 => {
                attempts += 1;
                tokio::time::sleep(ACCEPT_POLL_INTERVAL).await;
            }
            Err(e) => {
                return Err(TauriError::from(format!(
                    "Failed to bind local listener: {}",
                    e
                )))
            }
        }
    }
}

/// Blocking accept loop for the browser redirect. Returns the first connection,
/// or a user-facing error once `timeout` passes or `cancel` fires. Run it on a
/// blocking thread (`spawn_blocking`).
pub fn accept_callback(
    listener: &TcpListener,
    timeout: Duration,
    cancel: &CancellationToken,
) -> TauriResult<TcpStream> {
    listener
        .set_nonblocking(true)
        .map_err(|e| TauriError::from(e.to_string()))?;
    let start = Instant::now();
    loop {
        if cancel.is_cancelled() {
            return Err(TauriError::user_facing(OAUTH_CANCELLED_MESSAGE));
        }
        match listener.accept() {
            Ok((stream, _)) => {
                // The redirect is read with a plain blocking read (bounded by a
                // read timeout set by the caller).
                stream
                    .set_nonblocking(false)
                    .map_err(|e| TauriError::from(e.to_string()))?;
                return Ok(stream);
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if start.elapsed() >= timeout {
                    return Err(TauriError::user_facing(OAUTH_TIMED_OUT_MESSAGE));
                }
                std::thread::sleep(ACCEPT_POLL_INTERVAL);
            }
            Err(e) => return Err(TauriError::from(format!("Accept failed: {}", e))),
        }
    }
}

// ── Shared PKCE loopback helpers (OneDrive, Dropbox) ─────────────────

/// A validated `http://localhost[:port]/path` redirect URI.
#[derive(Debug)]
pub struct LoopbackRedirectUri {
    pub scheme: String,
    pub host: String,
    pub path: String,
    /// The port registered with the provider; `None` means bind any free port
    /// (only for providers that accept any loopback port).
    pub registered_port: Option<u16>,
}

impl LoopbackRedirectUri {
    /// Builds the redirect URI used in the authorize request for the bound port.
    pub fn runtime_uri(&self, runtime_port: u16) -> TauriResult<String> {
        let port = self.registered_port.unwrap_or(runtime_port);
        Ok(format!(
            "{}://{}:{}{}",
            self.scheme, self.host, port, self.path
        ))
    }
}

/// Validates a loopback redirect URI: plain `http`, host `localhost` or
/// `127.0.0.1`, and exactly `expected_path`. `env_name` names the setting in
/// error messages (e.g. `DROPBOX_REDIRECT_URI`).
pub fn parse_loopback_redirect_uri(
    raw: &str,
    env_name: &str,
    expected_path: &str,
) -> TauriResult<LoopbackRedirectUri> {
    let url = url::Url::parse(raw)
        .map_err(|e| TauriError::from(format!("Invalid {}: {}", env_name, e)))?;
    let host = url
        .host_str()
        .ok_or_else(|| TauriError::from(format!("{} must include a host", env_name)))?;
    if url.scheme() != "http" || (host != "localhost" && host != "127.0.0.1") {
        return Err(TauriError::from(format!(
            "{} must be an http localhost loopback URI.",
            env_name
        )));
    }
    if url.path() != expected_path {
        return Err(TauriError::from(format!(
            "{} path must be {}",
            env_name, expected_path
        )));
    }
    Ok(LoopbackRedirectUri {
        scheme: url.scheme().to_string(),
        host: host.to_string(),
        path: url.path().to_string(),
        registered_port: url.port(),
    })
}

/// Generates a cryptographically random URL-safe string from `len` random bytes.
pub fn random_url_safe(len: usize) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use rand::Rng;
    let bytes: Vec<u8> = rand::rng().random_iter::<u8>().take(len).collect();
    URL_SAFE_NO_PAD.encode(&bytes)
}

/// The PKCE S256 challenge of `verifier` (base64url of its SHA-256, no padding).
pub fn pkce_challenge(verifier: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use sha2::{Digest, Sha256};
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// Percent-encodes one URL query parameter value.
pub fn urlencoded(s: &str) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .append_pair("v", s)
        .finish()
        .strip_prefix("v=")
        .unwrap_or("")
        .to_owned()
}

/// Percent-decodes one URL query parameter value.
pub fn urldecoded(s: &str) -> String {
    url::form_urlencoded::parse(s.as_bytes())
        .next()
        .map(|(k, v)| {
            if v.is_empty() {
                k.into_owned()
            } else {
                format!("{}={}", k, v)
            }
        })
        .unwrap_or_else(|| s.to_owned())
}

/// Parses the redirect path and returns `(code, state)`. An `error=` parameter
/// (the user pressed Cancel on the consent page) is reported as
/// "`<provider>` authorization denied"; a missing code or state, or a state
/// that differs from `expected_state` (CSRF), is an error too.
pub fn parse_callback_path(
    path: &str,
    expected_state: &str,
    provider: &str,
) -> TauriResult<(String, String)> {
    let query = path
        .split('?')
        .nth(1)
        .ok_or_else(|| TauriError::from("No query parameters in callback"))?;

    let mut code = None;
    let mut received_state = None;
    let mut error = None;

    for param in query.split('&') {
        let mut kv = param.splitn(2, '=');
        match (kv.next(), kv.next()) {
            (Some("code"), Some(v)) => code = Some(urldecoded(v)),
            (Some("state"), Some(v)) => received_state = Some(urldecoded(v)),
            (Some("error"), Some(v)) => error = Some(urldecoded(v)),
            _ => {}
        }
    }

    if let Some(error) = error {
        return Err(TauriError::from(format!(
            "{} authorization denied: {}",
            provider, error
        )));
    }

    let code = code.ok_or_else(|| TauriError::from("No authorization code in callback"))?;
    let received_state = received_state.ok_or_else(|| TauriError::from("No state in callback"))?;
    if received_state != expected_state {
        return Err(TauriError::from("OAuth state mismatch — possible CSRF"));
    }

    Ok((code, received_state))
}

/// Waits for the loopback redirect, answers the browser and returns
/// `(code, state)` (see [`parse_callback_path`]). Gives up after `timeout` or
/// when `cancel` fires. Blocking: run it with `spawn_blocking`.
pub fn wait_for_oauth_callback(
    listener: TcpListener,
    expected_state: &str,
    provider: &str,
    timeout: Duration,
    cancel: &CancellationToken,
) -> TauriResult<(String, String)> {
    use std::io::{BufRead, BufReader};

    let stream = accept_callback(&listener, timeout, cancel)?;
    drop(listener);

    stream
        .set_read_timeout(Some(timeout))
        .map_err(|e| TauriError::from(e.to_string()))?;

    let mut reader = BufReader::new(&stream);
    let mut request_line = String::new();
    reader
        .read_line(&mut request_line)
        .map_err(|e| TauriError::from(format!("Failed to read request: {}", e)))?;

    let path = request_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| TauriError::from("Invalid HTTP request"))?
        .to_owned();

    let callback = parse_callback_path(&path, expected_state, provider);
    write_callback_response(&stream, callback.is_ok())?;
    stream.shutdown(std::net::Shutdown::Both).ok();
    callback
}

/// Writes a small browser response so the user can return to CloudLess.
fn write_callback_response(mut stream: &TcpStream, success: bool) -> TauriResult<()> {
    use std::io::Write;
    let html = if success {
        "<html><body><h2>Authorization successful!</h2><p>You can close this tab and return to CloudLess.</p></body></html>"
    } else {
        "<html><body><h2>Authorization failed</h2><p>Return to CloudLess and try again.</p></body></html>"
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    stream
        .write_all(response.as_bytes())
        .map_err(|e| TauriError::from(format!("Failed to send response: {}", e)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The PKCE challenge is base64url(SHA-256(verifier)) without padding
    /// (RFC 7636 appendix B example).
    #[test]
    fn pkce_challenge_matches_rfc_example() {
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(random_url_safe(32).len(), 43);
    }

    /// Query values survive an encode/decode roundtrip.
    #[test]
    fn urlencode_roundtrip() {
        let raw = "a b&c=d/é";
        assert_eq!(urldecoded(&urlencoded(raw)), raw);
    }

    /// Cancel on the consent page (`error=access_denied`) names the provider.
    #[test]
    fn callback_with_error_is_denied() {
        let err = parse_callback_path(
            "/cb?error=access_denied&error_description=x&state=s",
            "s",
            "Dropbox",
        )
        .expect_err("denied");
        assert!(err.to_string().contains("Dropbox authorization denied"));
    }

    /// Missing code, missing state, missing query and a CSRF state mismatch
    /// are all rejected before any token exchange.
    #[test]
    fn callback_without_code_or_state_is_rejected() {
        assert!(parse_callback_path("/cb?state=s", "s", "P").is_err());
        assert!(parse_callback_path("/cb?code=c", "s", "P").is_err());
        assert!(parse_callback_path("/cb", "s", "P").is_err());
        assert!(parse_callback_path("/cb?code=c&state=other", "s", "P").is_err());
        let (code, state) = parse_callback_path("/cb?code=c%2B1&state=s", "s", "P").expect("ok");
        assert_eq!((code.as_str(), state.as_str()), ("c+1", "s"));
    }

    /// Loopback redirect URIs must be http + localhost + the exact path; the
    /// error names the setting.
    #[test]
    fn loopback_redirect_uri_validation() {
        let ok =
            parse_loopback_redirect_uri("http://localhost:3000/cb", "X_URI", "/cb").expect("ok");
        assert_eq!(ok.runtime_uri(9).expect("uri"), "http://localhost:3000/cb");
        for bad in [
            "https://localhost:3000/cb",
            "http://example.com/cb",
            "http://localhost:3000/other",
            "nope",
        ] {
            let err = parse_loopback_redirect_uri(bad, "X_URI", "/cb").expect_err(bad);
            assert!(err.to_string().contains("X_URI"), "{bad}: {err}");
        }
    }

    /// With nobody connecting, the accept loop gives up after the (short,
    /// injected) timeout with the user-facing "within 5 minutes" message,
    /// instead of waiting forever as the old Google loop did.
    #[test]
    fn accept_loop_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let started = Instant::now();
        let result = accept_callback(
            &listener,
            Duration::from_millis(250),
            &CancellationToken::new(),
        );
        match result {
            Err(TauriError::UserFacing { message }) => {
                assert_eq!(message, OAUTH_TIMED_OUT_MESSAGE)
            }
            other => panic!("expected a timeout, got {other:?}"),
        }
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// A cancelled flow stops waiting right away.
    #[test]
    fn accept_loop_stops_on_cancel() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let cancel = CancellationToken::new();
        cancel.cancel();
        let result = accept_callback(&listener, Duration::from_secs(60), &cancel);
        assert!(matches!(
            result,
            Err(TauriError::UserFacing { message }) if message == OAUTH_CANCELLED_MESSAGE
        ));
    }

    /// A browser that connects is returned to the caller.
    #[test]
    fn accept_loop_returns_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let client = std::thread::spawn(move || TcpStream::connect(addr).expect("connect"));
        let result = accept_callback(&listener, Duration::from_secs(5), &CancellationToken::new());
        assert!(result.is_ok());
        let _ = client.join();
    }

    /// Starting a second flow cancels the first; the first guard's drop then
    /// leaves the second flow registered.
    #[test]
    fn new_flow_replaces_and_cancels_the_old_one() {
        let flows = OAuthFlows::default();
        let first = flows.begin();
        first.set_auth_url("https://example.test/first");
        let first_token = first.cancel_token();

        let second = flows.begin();
        second.set_auth_url("https://example.test/second");
        assert!(first_token.is_cancelled());

        // The old flow's URL can't overwrite the new one, and dropping the old
        // guard doesn't unregister the new flow.
        first.set_auth_url("https://example.test/stale");
        drop(first);
        assert_eq!(
            flows.current_url().as_deref(),
            Some("https://example.test/second")
        );

        drop(second);
        assert_eq!(flows.current_url(), None);
    }

    /// `cancel` fires the running flow's token and reports whether one ran.
    #[test]
    fn cancel_stops_the_running_flow() {
        let flows = OAuthFlows::default();
        assert!(!flows.cancel());
        let guard = flows.begin();
        let token = guard.cancel_token();
        assert!(flows.cancel());
        assert!(token.is_cancelled());
        assert_eq!(flows.current_url(), None);
    }
}
