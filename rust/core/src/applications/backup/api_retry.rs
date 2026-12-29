//! Retries of the CloudLess API calls a backup run makes for each file.
//!
//! A phone that is locked or briefly offline during a backup breaks the
//! connection under whatever API call is in flight. Without retries one such
//! call failed the whole job. Here each call is retried after a short wait
//! ([`API_RETRY_BACKOFF`]) when it failed on the network, on a new connection
//! (the HTTP client replaces its pool after a network failure, see
//! `HttpApi::execute`), and only when sending it again is safe:
//!
//! - [`RepeatSafety::Repeatable`]: the server treats a repeat as the same request
//!   (idempotency key, absolute update, or a read), so any transient network
//!   error is retried.
//! - [`RepeatSafety::OnlyIfNotSent`]: a repeat could do the work twice (e.g.
//!   create a second job file), so the call is retried only when the error
//!   proves the request never left the device (the connection could not be
//!   opened).
//!
//! Waits end at once when the user presses Stop. A call that still fails on
//! the network after the last retry becomes an error carrying
//! [`API_CONNECTION_INTERRUPTED_MESSAGE`] (see [`api_failure`]), which the job
//! loop treats as "stop the run" and the phone UI shows in plain words.

use std::{future::Future, time::Duration};

use api_types::backup::API_CONNECTION_INTERRUPTED_MESSAGE;
use tokio_util::sync::CancellationToken;
use tracing::{error, warn};

use crate::{
    model::app_error::AppError,
    ports::api::{ApiClientError, ApiResult, TransientNetworkError},
};

/// Waits before the retries of an API call that failed on the network: 3
/// retries, about 17 s in total. Long enough for a phone to come back from a
/// short lock or a network switch (Wi-Fi to cellular), short enough that a real
/// outage still ends the run within half a minute per call.
pub(crate) const API_RETRY_BACKOFF: [Duration; 3] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];

/// Whether an API call may be sent again after a network failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RepeatSafety {
    /// A repeat has the same effect as one request: retry any transient error.
    Repeatable,
    /// A repeat could apply the request twice: retry only a request that was
    /// provably never sent.
    OnlyIfNotSent,
}

/// True when a call that failed with `error` should be sent again under
/// `safety`. Only transient network failures are ever retried; an answer from
/// the server (4xx/5xx, including 401 which `HttpApi` already handles) never is.
pub(crate) fn should_retry(error: &ApiClientError, safety: RepeatSafety) -> bool {
    match (error.transient_network_error(), safety) {
        (None, _) => false,
        (Some(TransientNetworkError::NotSent), _) => true,
        (Some(TransientNetworkError::MaybeSent), RepeatSafety::Repeatable) => true,
        (Some(TransientNetworkError::MaybeSent), RepeatSafety::OnlyIfNotSent) => false,
    }
}

/// Converts the final error of an API call of a backup run into an
/// [`AppError`]. A transient network failure becomes an
/// [`AppError::Network`] whose message starts with
/// [`API_CONNECTION_INTERRUPTED_MESSAGE`], so the job stops and the user is
/// told to run it again; any other error converts as before.
pub(crate) fn api_failure(error: ApiClientError) -> AppError {
    if error.transient_network_error().is_some() {
        AppError::Network {
            message: format!("{API_CONNECTION_INTERRUPTED_MESSAGE}: {error}"),
            source: Some(Box::new(error)),
        }
    } else {
        error.into()
    }
}

/// True when `error` is (or wraps, e.g. in a version-listing failure) an API
/// call that failed on the network after its retries (see [`api_failure`]).
pub(crate) fn is_connection_interrupted(error: &AppError) -> bool {
    matches!(error, AppError::Network { message, .. } if message.contains(API_CONNECTION_INTERRUPTED_MESSAGE))
}

/// The retry policy of one backup job: the waits between attempts and the
/// job's cancel token. Cloned into every file task of the job.
#[derive(Clone, Debug)]
pub(crate) struct ApiRetry {
    backoff: &'static [Duration],
    cancel: CancellationToken,
}

impl Default for ApiRetry {
    /// The production waits with a token that is never cancelled (for callers
    /// outside a job, e.g. tests of a single file).
    fn default() -> Self {
        Self::new(&API_RETRY_BACKOFF, CancellationToken::new())
    }
}

impl ApiRetry {
    /// A policy with the given waits (tests pass zeros) that stops waiting when
    /// `cancel` fires.
    pub(crate) fn new(backoff: &'static [Duration], cancel: CancellationToken) -> Self {
        Self { backoff, cancel }
    }

    /// Runs `send` (one API call named `name` for logs) and sends it again after
    /// each wait of the backoff while it fails in a way [`should_retry`] allows
    /// for `safety`. Each attempt must send the same request (build it once and
    /// clone it into `send`), so a server that already applied it replays it.
    ///
    /// A cancel during a wait ends the retries at once and returns the last
    /// error; the caller sees the cancel through its token.
    pub(crate) async fn call<T, F, Fut>(
        &self,
        name: &'static str,
        safety: RepeatSafety,
        mut send: F,
    ) -> ApiResult<T>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = ApiResult<T>>,
    {
        let mut waits = self.backoff.iter();
        let mut attempt: u32 = 1;
        loop {
            let error = match send().await {
                Ok(value) => return Ok(value),
                Err(error) => error,
            };
            if !should_retry(&error, safety) {
                if error.transient_network_error().is_some() {
                    warn!(call = name, attempt, error = %error, "API call failed on the network and may have reached the server; not sending it again");
                }
                return Err(error);
            }
            let Some(wait) = waits.next() else {
                error!(call = name, attempt, error = %error, "API call still failing on the network after its retries");
                return Err(error);
            };
            warn!(
                call = name,
                attempt,
                retry_in_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                error = %error,
                "API call failed on the network, retrying on a new connection"
            );
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(error),
                _ = tokio::time::sleep(*wait) => {}
            }
            attempt += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use api_types::error::ApiError;

    use super::*;
    use crate::adapters::api::test_network_errors::{
        closed_connection_error, connect_error, timeout_error,
    };

    /// No waits, so the tests don't sleep.
    const NO_WAIT: [Duration; 3] = [Duration::ZERO; 3];

    /// The retry matrix: an answer from the server is never retried; a request
    /// that was never sent is always retried; one that may have reached the
    /// server only when the call is safe to repeat.
    #[tokio::test]
    async fn should_retry_follows_the_repeat_safety() {
        use RepeatSafety::*;
        let api = ApiClientError::Api(ApiError::Internal);
        assert!(!should_retry(&api, Repeatable));
        assert!(!should_retry(&api, OnlyIfNotSent));

        let not_sent = connect_error().await;
        assert!(should_retry(&not_sent, Repeatable));
        assert!(should_retry(&not_sent, OnlyIfNotSent));

        for maybe_sent in [closed_connection_error().await, timeout_error().await] {
            assert!(should_retry(&maybe_sent, Repeatable));
            assert!(!should_retry(&maybe_sent, OnlyIfNotSent), "{maybe_sent:?}");
        }
    }

    /// A network failure becomes the "connection interrupted" error the job
    /// stops on; a server answer keeps its usual conversion.
    #[tokio::test]
    async fn api_failure_marks_only_network_failures_as_interrupted() {
        let interrupted = api_failure(closed_connection_error().await);
        assert!(is_connection_interrupted(&interrupted), "{interrupted}");
        assert!(
            interrupted
                .to_string()
                .contains(API_CONNECTION_INTERRUPTED_MESSAGE)
        );

        let answered = api_failure(ApiClientError::Api(ApiError::Internal));
        assert!(!is_connection_interrupted(&answered), "{answered}");
    }

    /// Sends `failures` network errors (from `error`), then succeeds; counts
    /// the attempts.
    async fn flaky_call(
        retry: &ApiRetry,
        safety: RepeatSafety,
        failures: usize,
        error: ApiClientError,
    ) -> (ApiResult<u32>, usize) {
        let attempts = Arc::new(AtomicUsize::new(0));
        let error = Arc::new(std::sync::Mutex::new(Some(error)));
        let counter = attempts.clone();
        let result = retry
            .call("test", safety, || {
                let n = counter.fetch_add(1, Ordering::SeqCst);
                let error = error.clone();
                async move {
                    if n < failures {
                        // Hand out the real error the first time, then a copy of
                        // its kind (reqwest errors can't be cloned).
                        let taken = error.lock().map(|mut e| e.take()).ok().flatten();
                        Err(match taken {
                            Some(e) => e,
                            None => connect_error().await,
                        })
                    } else {
                        Ok(7)
                    }
                }
            })
            .await;
        (result, attempts.load(Ordering::SeqCst))
    }

    /// One and three network failures are ridden out; the fourth is not
    /// (three retries).
    #[tokio::test]
    async fn retries_up_to_the_backoff_length() {
        let retry = ApiRetry::new(&NO_WAIT, CancellationToken::new());
        let (result, attempts) =
            flaky_call(&retry, RepeatSafety::Repeatable, 1, connect_error().await).await;
        assert_eq!((result.ok(), attempts), (Some(7), 2));

        let (result, attempts) =
            flaky_call(&retry, RepeatSafety::Repeatable, 3, connect_error().await).await;
        assert_eq!((result.ok(), attempts), (Some(7), 4));

        let (result, attempts) =
            flaky_call(&retry, RepeatSafety::Repeatable, 4, connect_error().await).await;
        assert!(result.is_err());
        assert_eq!(attempts, 4, "first attempt plus three retries");
    }

    /// A call that is not safe to repeat is not sent again after an error
    /// that may have reached the server, and a server error is never retried.
    #[tokio::test]
    async fn unsafe_and_non_network_failures_are_not_retried() {
        let retry = ApiRetry::new(&NO_WAIT, CancellationToken::new());
        let (result, attempts) = flaky_call(
            &retry,
            RepeatSafety::OnlyIfNotSent,
            1,
            closed_connection_error().await,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(attempts, 1);

        let (result, attempts) = flaky_call(
            &retry,
            RepeatSafety::Repeatable,
            1,
            ApiClientError::Api(ApiError::Internal),
        )
        .await;
        assert!(result.is_err());
        assert_eq!(attempts, 1);
    }

    /// Pressing Stop during a long wait ends the call at once with its error,
    /// instead of after the wait.
    #[tokio::test]
    async fn cancel_during_a_wait_returns_promptly() {
        static LONG: [Duration; 1] = [Duration::from_secs(60)];
        let cancel = CancellationToken::new();
        let retry = ApiRetry::new(&LONG, cancel.clone());
        let canceller = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        });
        let started = std::time::Instant::now();
        let (result, attempts) =
            flaky_call(&retry, RepeatSafety::Repeatable, 5, connect_error().await).await;
        assert!(result.is_err());
        assert_eq!(attempts, 1);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        let _ = canceller.await;
    }
}
