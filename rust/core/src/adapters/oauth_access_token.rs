//! The OAuth access token an OAuth storage adapter (Google Drive, OneDrive, Dropbox) holds
//! for its whole life, which since PERF-1 is a whole backup job.
//!
//! Before, an adapter lived for one file, so it simply refreshed the token when it
//! was built. Now one adapter serves every file of a job, which can run for hours
//! while an access token lasts about one hour. This type keeps the token with the
//! time it should be refreshed, and makes sure only one refresh runs at a time:
//!
//! - [`OAuthAccessToken::fresh`] returns the token, refreshing it first only when it
//!   is within [`EXPIRY_MARGIN`] of expiring (from the token response's `expires_in`).
//! - [`OAuthAccessToken::refresh_rejected`] is for a 401: it refreshes unless another
//!   request already replaced the rejected token, so concurrent 401s refresh once.
//!
//! The refresh itself (the HTTP call) stays in each adapter; it reports the new
//! token through [`OAuthAccessToken::store`]. Tokens are never logged.

use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{Mutex, RwLock};

/// Refresh this long before the provider says the token expires, so a request
/// started just before expiry (a large upload can take a while) still carries
/// a valid token. Capped at half the lifetime for very short-lived tokens.
pub(crate) const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// Source of "now"; `Instant::now` in production, a movable clock in tests.
pub(crate) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The production clock.
pub(crate) fn system_clock() -> Clock {
    Arc::new(Instant::now)
}

#[derive(Default)]
struct TokenState {
    /// Empty until the first refresh.
    value: String,
    /// When to refresh proactively. `None`: the provider gave no lifetime, so
    /// only a 401 triggers a refresh.
    refresh_at: Option<Instant>,
}

impl TokenState {
    fn needs_refresh(&self, now: Instant) -> bool {
        self.value.is_empty() || self.refresh_at.is_some_and(|at| now >= at)
    }
}

/// An adapter's access token, its refresh time and the one-refresh-at-a-time lock.
pub(crate) struct OAuthAccessToken {
    state: RwLock<TokenState>,
    refresh_lock: Mutex<()>,
    clock: Clock,
}

impl OAuthAccessToken {
    /// An empty token (the first [`Self::fresh`] call refreshes).
    pub(crate) fn new(clock: Clock) -> Self {
        Self {
            state: RwLock::new(TokenState::default()),
            refresh_lock: Mutex::new(()),
            clock,
        }
    }

    /// A token that is already set and never expires proactively, for adapter
    /// unit tests that make no token request.
    #[cfg(test)]
    pub(crate) fn preset(value: &str) -> Self {
        Self {
            state: RwLock::new(TokenState {
                value: value.to_string(),
                refresh_at: None,
            }),
            refresh_lock: Mutex::new(()),
            clock: system_clock(),
        }
    }

    /// Records a token just received, with the provider's `expires_in` seconds.
    pub(crate) async fn store(&self, value: String, expires_in_secs: Option<u64>) {
        let now = (self.clock)();
        let refresh_at = expires_in_secs.map(|secs| {
            let lifetime = Duration::from_secs(secs);
            now + lifetime - EXPIRY_MARGIN.min(lifetime / 2)
        });
        *self.state.write().await = TokenState { value, refresh_at };
    }

    /// The current token, refreshed first (once, whoever asks) if it is about
    /// to expire. `refresh` performs the provider call and calls [`Self::store`].
    pub(crate) async fn fresh<E, F, Fut>(&self, refresh: F) -> Result<String, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        {
            let state = self.state.read().await;
            if !state.needs_refresh((self.clock)()) {
                return Ok(state.value.clone());
            }
        }
        self.refresh_if(refresh, |state, now| state.needs_refresh(now))
            .await
    }

    /// After a 401 for `rejected`: refreshes, unless another request already
    /// replaced that token while this one waited for the lock (then the newer
    /// token is returned without a second refresh).
    pub(crate) async fn refresh_rejected<E, F, Fut>(
        &self,
        rejected: &str,
        refresh: F,
    ) -> Result<String, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        self.refresh_if(refresh, |state, _| state.value == rejected)
            .await
    }

    /// Takes the refresh lock, re-checks `still_needed` (another task may have
    /// refreshed meanwhile) and refreshes only if it still is.
    async fn refresh_if<E, F, Fut>(
        &self,
        refresh: F,
        still_needed: impl Fn(&TokenState, Instant) -> bool,
    ) -> Result<String, E>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<(), E>>,
    {
        let _one_refresh_at_a_time = self.refresh_lock.lock().await;
        {
            let state = self.state.read().await;
            if !still_needed(&state, (self.clock)()) {
                return Ok(state.value.clone());
            }
        }
        refresh().await?;
        Ok(self.state.read().await.value.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    /// A clock the test moves forward by hand.
    fn test_clock() -> (Clock, Arc<AtomicU64>) {
        let base = Instant::now();
        let offset_secs = Arc::new(AtomicU64::new(0));
        let offset = offset_secs.clone();
        let clock: Clock =
            Arc::new(move || base + Duration::from_secs(offset.load(Ordering::SeqCst)));
        (clock, offset_secs)
    }

    /// A refresh stand-in that counts calls and stores `token-N` for one hour.
    async fn counting_refresh(
        token: &OAuthAccessToken,
        calls: &AtomicUsize,
    ) -> Result<(), &'static str> {
        let n = calls.fetch_add(1, Ordering::SeqCst) + 1;
        token.store(format!("token-{n}"), Some(3600)).await;
        Ok(())
    }

    /// An empty token refreshes on first use; afterwards the same token is
    /// returned without a refresh until 60 s before its one-hour expiry.
    #[tokio::test]
    async fn refreshes_only_when_about_to_expire() {
        let (clock, offset) = test_clock();
        let token = OAuthAccessToken::new(clock);
        let calls = AtomicUsize::new(0);

        let t = token.fresh(|| counting_refresh(&token, &calls)).await;
        assert_eq!(t, Ok("token-1".to_string()));
        offset.store(3539, Ordering::SeqCst); // 61 s before expiry: still fresh
        let t = token.fresh(|| counting_refresh(&token, &calls)).await;
        assert_eq!(t, Ok("token-1".to_string()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        offset.store(3540, Ordering::SeqCst); // inside the 60 s margin
        let t = token.fresh(|| counting_refresh(&token, &calls)).await;
        assert_eq!(t, Ok("token-2".to_string()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// A token with no `expires_in` is never refreshed proactively (only a 401
    /// refreshes it), and a very short lifetime uses half of it as the margin.
    #[tokio::test]
    async fn missing_or_short_lifetimes() {
        let (clock, offset) = test_clock();
        let token = OAuthAccessToken::new(clock);
        token.store("no-expiry".to_string(), None).await;
        offset.store(1_000_000, Ordering::SeqCst);
        let t: Result<String, &str> = token.fresh(|| async { Err("must not refresh") }).await;
        assert_eq!(t, Ok("no-expiry".to_string()));

        let (clock, offset) = test_clock();
        let token = OAuthAccessToken::new(clock);
        token.store("short".to_string(), Some(10)).await;
        offset.store(4, Ordering::SeqCst);
        let t: Result<String, &str> = token.fresh(|| async { Err("must not refresh") }).await;
        assert_eq!(t, Ok("short".to_string()));
        offset.store(5, Ordering::SeqCst);
        let t: Result<String, &str> = token.fresh(|| async { Err("refreshed") }).await;
        assert_eq!(t, Err("refreshed"));
    }

    /// Two requests get a 401 for the same token: only the first refreshes; the
    /// second finds the token already replaced and reuses the new one. A 401 for
    /// a token that is still current always refreshes.
    #[tokio::test]
    async fn concurrent_401s_refresh_once() {
        let (clock, _) = test_clock();
        let token = OAuthAccessToken::new(clock);
        let calls = AtomicUsize::new(0);
        token.store("token-0".to_string(), Some(3600)).await;

        let (a, b) = tokio::join!(
            token.refresh_rejected("token-0", || counting_refresh(&token, &calls)),
            token.refresh_rejected("token-0", || counting_refresh(&token, &calls)),
        );
        assert_eq!(a, Ok("token-1".to_string()));
        assert_eq!(b, Ok("token-1".to_string()));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let c = token
            .refresh_rejected("token-1", || counting_refresh(&token, &calls))
            .await;
        assert_eq!(c, Ok("token-2".to_string()));
    }

    /// Many requests find the token expired at the same time: one refresh.
    #[tokio::test]
    async fn concurrent_expiry_refreshes_once() {
        let (clock, offset) = test_clock();
        let token = OAuthAccessToken::new(clock);
        let calls = AtomicUsize::new(0);
        token.store("token-0".to_string(), Some(3600)).await;
        offset.store(3600, Ordering::SeqCst);
        let results = futures::future::join_all(
            (0..5).map(|_| token.fresh(|| counting_refresh(&token, &calls))),
        )
        .await;
        assert!(results.iter().all(|r| r == &Ok("token-1".to_string())));
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    /// A failed refresh returns its error and leaves the old token in place, so
    /// the next request tries again.
    #[tokio::test]
    async fn failed_refresh_is_returned_and_retried_next_time() {
        let (clock, offset) = test_clock();
        let token = OAuthAccessToken::new(clock);
        let calls = AtomicUsize::new(0);
        token.store("token-0".to_string(), Some(3600)).await;
        offset.store(3600, Ordering::SeqCst);
        let t: Result<String, &str> = token.fresh(|| async { Err("provider down") }).await;
        assert_eq!(t, Err("provider down"));
        let t = token.fresh(|| counting_refresh(&token, &calls)).await;
        assert_eq!(t, Ok("token-1".to_string()));
    }
}
