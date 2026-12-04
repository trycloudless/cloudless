//! Waitlist use cases.
//!
//! The only operation is a public, unauthenticated, idempotent signup. There is
//! intentionally no read, list or delete use case exposed over HTTP.

use api_types::waitlist::{JoinWaitlistRequest, JoinWaitlistResponse};

use crate::core::{CoreError, CoreResult, ports::WaitlistRepo, waitlist::env::WaitlistEnv};

/// Validates a hostile public signup request and records it idempotently.
///
/// - Validation/normalisation is delegated to `JoinWaitlistRequest::validate` (shared
///   with the web form). Its errors never contain the submitted values.
/// - New and repeat signups both return the same `JoinWaitlistResponse`, so the
///   response cannot be used to discover whether an email is already on the list.
/// - The email address is never logged; only the chosen computer is, which is what
///   the Windows notify-me count needs.
pub async fn join_waitlist<E: WaitlistEnv>(
    env: &E,
    req: JoinWaitlistRequest,
) -> CoreResult<JoinWaitlistResponse> {
    let signup = req
        .validate()
        .map_err(|e| CoreError::validation(e.to_string()))?;

    env.waitlist_repo().upsert_signup(&signup).await?;

    tracing::info!(computer = %signup.computer(), "Waitlist signup recorded");
    Ok(JoinWaitlistResponse { accepted: true })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use api_types::waitlist::{ValidatedWaitlistSignup, WaitlistComputer};
    use async_trait::async_trait;

    use super::*;

    /// Mock repo that records every signup it receives and can be told to fail,
    /// so tests can assert both what reached persistence and error propagation.
    #[derive(Clone, Default)]
    struct MockWaitlistRepo {
        calls: Arc<Mutex<Vec<ValidatedWaitlistSignup>>>,
        fail: bool,
    }

    #[async_trait]
    impl WaitlistRepo for MockWaitlistRepo {
        async fn upsert_signup(&self, signup: &ValidatedWaitlistSignup) -> CoreResult<()> {
            if self.fail {
                return Err(CoreError::internal("mock db failure"));
            }
            self.calls.lock().unwrap().push(signup.clone());
            Ok(())
        }
    }

    struct MockEnv {
        repo: MockWaitlistRepo,
    }

    impl WaitlistEnv for MockEnv {
        type Repo = MockWaitlistRepo;
        fn waitlist_repo(&self) -> &Self::Repo {
            &self.repo
        }
    }

    fn env() -> MockEnv {
        MockEnv {
            repo: MockWaitlistRepo::default(),
        }
    }

    fn request(email: &str) -> JoinWaitlistRequest {
        JoinWaitlistRequest {
            email: email.into(),
            computer: Some(WaitlistComputer::Windows),
            consent_version: "v1".into(),
            ..Default::default()
        }
    }

    /// Happy path: a valid request reaches the repo already normalised and the
    /// caller gets `accepted: true`.
    #[tokio::test]
    async fn join_waitlist_persists_normalised_signup() {
        let env = env();
        let res = join_waitlist(&env, request("  Person@Example.com "))
            .await
            .unwrap();
        assert_eq!(res, JoinWaitlistResponse { accepted: true });

        let calls = env.repo.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].email(), "person@example.com");
        assert_eq!(calls[0].computer(), WaitlistComputer::Windows);
    }

    /// Submitting the same email twice gives byte-identical responses: the API must
    /// not reveal whether the email was already on the list. (Row-level
    /// idempotency is enforced by the Postgres upsert; see pg_waitlist_repo tests.)
    #[tokio::test]
    async fn join_waitlist_repeat_response_is_indistinguishable() {
        let env = env();
        let first = join_waitlist(&env, request("a@example.com")).await.unwrap();
        let second = join_waitlist(&env, request("A@EXAMPLE.COM")).await.unwrap();
        assert_eq!(
            serde_json::to_string(&first).unwrap(),
            serde_json::to_string(&second).unwrap()
        );
    }

    /// Invalid input is rejected as a 400-mapped Validation error and never
    /// reaches the database. The message must not echo the email.
    #[tokio::test]
    async fn join_waitlist_rejects_invalid_email_before_repo() {
        let env = env();
        let err = join_waitlist(&env, request("not-an-email-secret"))
            .await
            .unwrap_err();
        match err {
            CoreError::Validation { message, .. } => {
                assert!(message.contains("email"));
                assert!(!message.contains("not-an-email-secret"));
            }
            other => panic!("expected Validation, got {other:?}"),
        }
        assert!(env.repo.calls.lock().unwrap().is_empty());
    }

    /// Missing computer is a validation error, not a silent default.
    #[tokio::test]
    async fn join_waitlist_requires_computer() {
        let env = env();
        let mut req = request("a@example.com");
        req.computer = None;
        let err = join_waitlist(&env, req).await.unwrap_err();
        assert!(matches!(err, CoreError::Validation { .. }));
        assert!(env.repo.calls.lock().unwrap().is_empty());
    }

    /// Over-long optional attribution is rejected (not truncated) with a
    /// field-specific message.
    #[tokio::test]
    async fn join_waitlist_rejects_oversized_optional_field() {
        let env = env();
        let mut req = request("a@example.com");
        req.utm_source = Some("x".repeat(10_000));
        let err = join_waitlist(&env, req).await.unwrap_err();
        match err {
            CoreError::Validation { message, .. } => assert!(message.contains("utm_source")),
            other => panic!("expected Validation, got {other:?}"),
        }
    }

    /// A repository failure is surfaced, never swallowed into a fake success.
    #[tokio::test]
    async fn join_waitlist_propagates_repo_errors() {
        let env = MockEnv {
            repo: MockWaitlistRepo {
                fail: true,
                ..Default::default()
            },
        };
        let err = join_waitlist(&env, request("a@example.com"))
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Internal { .. }));
    }
}
