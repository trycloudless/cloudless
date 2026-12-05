//! One browser OAuth flow at a time (UX-SETUP-05 / N7).
//!
//! Google Drive and OneDrive connect through a loopback listener that waits for
//! the browser redirect. Before this module, "Open browser again" started a
//! whole new flow (and a new listener) each time, the Google wait had no
//! deadline, and nothing could stop a wait the user had given up on.
//!
//! [`OAuthFlows`] (held in `AppState`) remembers the single running flow: its
//! cancel token and its authorization URL. Starting a flow cancels any older
//! one, `reopen_oauth_url` reopens the same URL instead of starting over, and
//! `cancel_oauth` stops the wait. [`accept_callback`] is the shared accept loop
//! with a deadline and cancellation.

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

#[cfg(test)]
mod tests {
    use super::*;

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
