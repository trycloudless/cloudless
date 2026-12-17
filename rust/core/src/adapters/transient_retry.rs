//! Retry with exponential backoff for transient storage-provider failures.
//!
//! Cloud drives (Google Drive, OneDrive) answer bursts of requests with 429 (rate
//! limited) or 5xx (temporarily unavailable), and home connections drop. Failing the
//! file immediately turns a one-minute hiccup into a failed restore, so adapters wrap
//! each request in [`retry_transient`].
//!
//! Design: the backoff maths is a pure function ([`backoff_delay`]); the loop takes the
//! classifier, the operation and the sleep function as arguments, so it is fully
//! testable without real time or network. This module is adapter-layer only: retry is
//! a transport concern, and application code never sees it.

use std::{future::Future, time::Duration};

use tracing::warn;

/// How many times to try and how long to wait between tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Total attempts including the first one. `1` disables retries.
    pub max_attempts: u32,
    /// Delay cap for the first retry; doubles with each further retry.
    pub base_delay: Duration,
    /// Upper bound for any single delay.
    pub max_delay: Duration,
}

impl RetryPolicy {
    /// Default for cloud drives: 6 attempts, waits capped at 0.5s, 1s, 2s, 4s, 8s
    /// (~15s worst case in total). Long enough to ride out a typical Drive rate-limit
    /// burst, short enough that a real outage still fails the file promptly and loudly.
    pub const CLOUD_DRIVE: RetryPolicy = RetryPolicy {
        max_attempts: 6,
        base_delay: Duration::from_millis(500),
        max_delay: Duration::from_secs(8),
    };
}

/// Computes the wait before retry number `retry` (0-based) using "full jitter":
/// a uniform random point in `[0, min(max_delay, base_delay * 2^retry)]`.
///
/// `jitter` must be in `[0, 1]` (values outside are clamped); it is passed in rather
/// than generated here so this function stays pure and testable. Full jitter spreads
/// retries from many parallel chunk requests so they don't hit the provider in lockstep.
pub fn backoff_delay(policy: &RetryPolicy, retry: u32, jitter: f64) -> Duration {
    let exp = policy
        .base_delay
        .saturating_mul(2_u32.saturating_pow(retry))
        .min(policy.max_delay);
    exp.mul_f64(jitter.clamp(0.0, 1.0))
}

/// Runs `op` until it succeeds, fails with a non-transient error, or the policy's
/// attempts are used up. The last error is returned unchanged, so callers keep their
/// typed errors and existing user-facing messages.
///
/// - `is_transient`: decides which errors are worth retrying (rate limits, 5xx, drops).
/// - `jitter`: source of random numbers in `[0, 1]` (`rand::random` in production).
/// - `sleep`: how to wait (`tokio::time::sleep` in production, a recorder in tests).
pub async fn retry_transient<T, E, Op, OpFut, Sleep, SleepFut>(
    policy: &RetryPolicy,
    is_transient: impl Fn(&E) -> bool,
    jitter: impl Fn() -> f64,
    sleep: Sleep,
    op: Op,
) -> Result<T, E>
where
    E: std::fmt::Display,
    Op: Fn() -> OpFut,
    OpFut: Future<Output = Result<T, E>>,
    Sleep: Fn(Duration) -> SleepFut,
    SleepFut: Future<Output = ()>,
{
    let mut attempt = 1;
    loop {
        match op().await {
            Ok(value) => return Ok(value),
            Err(e) if attempt < policy.max_attempts && is_transient(&e) => {
                let delay = backoff_delay(policy, attempt - 1, jitter());
                warn!(
                    attempt,
                    max_attempts = policy.max_attempts,
                    delay_ms = delay.as_millis() as u64,
                    error = %e,
                    "Transient storage error, retrying"
                );
                sleep(delay).await;
                attempt += 1;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Production wiring of [`retry_transient`]: the cloud-drive policy, `rand` jitter and
/// tokio's sleep. Adapters call this; tests call `retry_transient` directly.
pub async fn retry_cloud_drive<T, E, Op, OpFut>(
    is_transient: impl Fn(&E) -> bool,
    op: Op,
) -> Result<T, E>
where
    E: std::fmt::Display,
    Op: Fn() -> OpFut,
    OpFut: Future<Output = Result<T, E>>,
{
    retry_with_policy(&RetryPolicy::CLOUD_DRIVE, is_transient, op).await
}

/// [`retry_transient`] with `rand` jitter and tokio's sleep but a caller-chosen
/// policy. Adapters keep [`RetryPolicy::CLOUD_DRIVE`] in production; their
/// end-to-end tests (against a local fake server) pass a zero-delay policy so a
/// run of 503s is retried the same number of times without waiting ~15 s.
pub async fn retry_with_policy<T, E, Op, OpFut>(
    policy: &RetryPolicy,
    is_transient: impl Fn(&E) -> bool,
    op: Op,
) -> Result<T, E>
where
    E: std::fmt::Display,
    Op: Fn() -> OpFut,
    OpFut: Future<Output = Result<T, E>>,
{
    retry_transient(
        policy,
        is_transient,
        rand::random::<f64>,
        tokio::time::sleep,
        op,
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    };

    use super::*;

    /// A test error: `transient` decides whether the classifier retries it.
    #[derive(Debug, PartialEq)]
    struct TestErr {
        transient: bool,
    }

    impl std::fmt::Display for TestErr {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "test error (transient={})", self.transient)
        }
    }

    const POLICY: RetryPolicy = RetryPolicy {
        max_attempts: 4,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_millis(250),
    };

    /// Runs `retry_transient` with an op that returns `results` in order, recording
    /// every sleep instead of waiting. Returns (result, attempts made, sleeps).
    async fn run(results: Vec<Result<u32, TestErr>>) -> (Result<u32, TestErr>, u32, Vec<Duration>) {
        let results = Arc::new(Mutex::new(results.into_iter()));
        let attempts = Arc::new(AtomicU32::new(0));
        let sleeps = Arc::new(Mutex::new(Vec::new()));

        let result = retry_transient(
            &POLICY,
            |e: &TestErr| e.transient,
            || 1.0, // max jitter → deterministic delays equal to the cap
            |d| {
                sleeps.lock().expect("lock").push(d);
                async {}
            },
            || {
                attempts.fetch_add(1, Ordering::SeqCst);
                let next = results
                    .lock()
                    .expect("lock")
                    .next()
                    .expect("op called too often");
                async move { next }
            },
        )
        .await;

        let sleeps = sleeps.lock().expect("lock").clone();
        (result, attempts.load(Ordering::SeqCst), sleeps)
    }

    /// Delay doubles per retry and is capped at `max_delay`.
    #[test]
    fn backoff_doubles_then_caps() {
        assert_eq!(backoff_delay(&POLICY, 0, 1.0), Duration::from_millis(100));
        assert_eq!(backoff_delay(&POLICY, 1, 1.0), Duration::from_millis(200));
        assert_eq!(backoff_delay(&POLICY, 2, 1.0), Duration::from_millis(250));
        assert_eq!(backoff_delay(&POLICY, 30, 1.0), Duration::from_millis(250));
    }

    /// Jitter scales the delay within [0, cap]; out-of-range jitter is clamped.
    #[test]
    fn backoff_applies_and_clamps_jitter() {
        assert_eq!(backoff_delay(&POLICY, 0, 0.5), Duration::from_millis(50));
        assert_eq!(backoff_delay(&POLICY, 0, 0.0), Duration::ZERO);
        assert_eq!(backoff_delay(&POLICY, 0, -3.0), Duration::ZERO);
        assert_eq!(backoff_delay(&POLICY, 0, 7.0), Duration::from_millis(100));
    }

    /// Success on the first try: no sleeps, one attempt.
    #[tokio::test]
    async fn first_try_success_does_not_sleep() {
        let (result, attempts, sleeps) = run(vec![Ok(7)]).await;
        assert_eq!(result, Ok(7));
        assert_eq!(attempts, 1);
        assert!(sleeps.is_empty());
    }

    /// Transient failures are retried with growing delays until success
    /// (e.g. Drive returns 429 twice, then the chunk downloads).
    #[tokio::test]
    async fn transient_errors_are_retried_until_success() {
        let t = || Err(TestErr { transient: true });
        let (result, attempts, sleeps) = run(vec![t(), t(), Ok(1)]).await;
        assert_eq!(result, Ok(1));
        assert_eq!(attempts, 3);
        assert_eq!(
            sleeps,
            vec![Duration::from_millis(100), Duration::from_millis(200)]
        );
    }

    /// A non-transient error (e.g. 403, bad request) fails immediately: retrying it
    /// would only delay the loud failure.
    #[tokio::test]
    async fn non_transient_error_fails_immediately() {
        let (result, attempts, sleeps) = run(vec![Err(TestErr { transient: false })]).await;
        assert_eq!(result, Err(TestErr { transient: false }));
        assert_eq!(attempts, 1);
        assert!(sleeps.is_empty());
    }

    /// When every attempt is transient, the last error is returned after exactly
    /// `max_attempts` tries, so an outage still surfaces as a failure.
    #[tokio::test]
    async fn gives_up_after_max_attempts() {
        let t = || Err(TestErr { transient: true });
        let (result, attempts, sleeps) = run(vec![t(), t(), t(), t()]).await;
        assert_eq!(result, Err(TestErr { transient: true }));
        assert_eq!(attempts, POLICY.max_attempts);
        assert_eq!(sleeps.len(), (POLICY.max_attempts - 1) as usize);
    }

    /// `retry_with_policy` honours the policy it is given: with a zero delay it
    /// still makes exactly `max_attempts` tries on a run of transient errors and
    /// returns the last one (the seam adapter tests use to skip real backoff).
    #[tokio::test]
    async fn retry_with_policy_uses_the_given_policy() {
        let policy = RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::ZERO,
            max_delay: Duration::ZERO,
        };
        let attempts = AtomicU32::new(0);
        let result: Result<(), TestErr> = retry_with_policy(
            &policy,
            |e: &TestErr| e.transient,
            || {
                attempts.fetch_add(1, Ordering::SeqCst);
                async { Err(TestErr { transient: true }) }
            },
        )
        .await;
        assert_eq!(result, Err(TestErr { transient: true }));
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    /// The production policy's worst-case total wait stays bounded (~15s), so a real
    /// outage isn't hidden behind minutes of silent retrying.
    #[test]
    fn cloud_drive_policy_total_wait_is_bounded() {
        let p = RetryPolicy::CLOUD_DRIVE;
        let total: Duration = (0..p.max_attempts - 1)
            .map(|r| backoff_delay(&p, r, 1.0))
            .sum();
        assert!(
            total <= Duration::from_secs(16),
            "total worst-case wait was {total:?}"
        );
    }
}
