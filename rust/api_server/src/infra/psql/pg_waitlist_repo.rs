//! PostgreSQL implementation of [`WaitlistRepo`].

use api_types::waitlist::ValidatedWaitlistSignup;
use async_trait::async_trait;
use sqlx::postgres::PgPool;
use uuid::Uuid;

use crate::core::{CoreResult, ports::WaitlistRepo};

use super::map_sqlx_error;

/// Stores waitlist signups in the `waitlist_signups` table.
#[derive(Clone)]
pub struct PgWaitlistRepo {
    pub pool: PgPool,
}

impl PgWaitlistRepo {
    /// Creates the repo on top of the shared connection pool.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

#[async_trait]
impl WaitlistRepo for PgWaitlistRepo {
    /// Single-statement upsert so concurrent duplicate submissions cannot race:
    /// the `waitlist_signups_email_key` unique constraint arbitrates, and the
    /// `ON CONFLICT` branch only touches the columns a repeat signup may change.
    /// `created_at` and every attribution / client-context column are deliberately
    /// absent from the `DO UPDATE SET` list so first-touch data is never overwritten.
    async fn upsert_signup(&self, signup: &ValidatedWaitlistSignup) -> CoreResult<()> {
        let id = Uuid::now_v7();
        sqlx::query!(
            r#"
            INSERT INTO waitlist_signups (
                id, email, computer, consent_version,
                utm_source, utm_medium, utm_campaign, utm_content, utm_term,
                referrer, landing_path, user_agent, language
            )
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)
            ON CONFLICT (email) DO UPDATE
            SET computer        = EXCLUDED.computer,
                consent_version = EXCLUDED.consent_version,
                updated_at      = now()
            "#,
            id,
            signup.email(),
            signup.computer().as_str(),
            signup.consent_version(),
            signup.utm_source(),
            signup.utm_medium(),
            signup.utm_campaign(),
            signup.utm_content(),
            signup.utm_term(),
            signup.referrer(),
            signup.landing_path(),
            signup.user_agent(),
            signup.language(),
        )
        .execute(&self.pool)
        .await
        .map_err(map_sqlx_error)?;

        Ok(())
    }
}

/// Database-backed tests. They need a disposable Postgres and are `#[ignore]`d so
/// `cargo test` stays hermetic. Run with:
///
/// ```text
/// WAITLIST_TEST_DATABASE_URL=postgres://… cargo test -p api_server pg_waitlist_repo -- --ignored
/// ```
///
/// The tests run all migrations against that database and insert rows with unique
/// random emails, so never point it at a database you care about.
#[cfg(test)]
mod tests {
    use super::*;
    use api_types::waitlist::{JoinWaitlistRequest, WaitlistComputer};
    use chrono::{DateTime, Utc};

    /// Connects to the throwaway database and applies all migrations.
    async fn test_pool() -> PgPool {
        let url = std::env::var("WAITLIST_TEST_DATABASE_URL")
            .expect("set WAITLIST_TEST_DATABASE_URL to a disposable database");
        let pool = PgPool::connect(&url)
            .await
            .expect("connect to test database");
        crate::MIGRATOR.run(&pool).await.expect("run migrations");
        pool
    }

    /// Builds a validated signup for a fresh random email so tests never collide.
    fn signup(
        email: &str,
        computer: WaitlistComputer,
        utm_source: Option<&str>,
    ) -> ValidatedWaitlistSignup {
        JoinWaitlistRequest {
            email: email.to_string(),
            computer: Some(computer),
            consent_version: "v1".into(),
            utm_source: utm_source.map(str::to_string),
            referrer: Some("https://news.ycombinator.com/item?id=1".into()),
            landing_path: Some("/waitlist?utm_source=hn".into()),
            user_agent: Some("TestAgent/1.0".into()),
            language: Some("en-GB".into()),
            ..Default::default()
        }
        .validate()
        .expect("test signup must be valid")
    }

    fn unique_email() -> String {
        format!("waitlist-test-{}@example.com", Uuid::now_v7().simple())
    }

    /// Row shape read back for assertions. `count` is the number of rows for the
    /// email (window function), so duplicates would show up as `count > 1`.
    #[derive(sqlx::FromRow)]
    struct Row {
        count: i64,
        computer: String,
        consent_version: String,
        utm_source: Option<String>,
        referrer: Option<String>,
        landing_path: Option<String>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    async fn fetch(pool: &PgPool, email: &str) -> Row {
        sqlx::query_as::<_, Row>(
            "SELECT COUNT(*) OVER () AS count, computer, consent_version, utm_source, \
             referrer, landing_path, created_at, updated_at \
             FROM waitlist_signups WHERE email = $1",
        )
        .bind(email)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// First signup stores the normalised email, the computer and stripped
    /// referrer/landing path.
    #[tokio::test]
    #[ignore = "needs WAITLIST_TEST_DATABASE_URL (disposable Postgres)"]
    async fn first_signup_inserts_normalised_row() {
        let pool = test_pool().await;
        let repo = PgWaitlistRepo::new(pool.clone());
        let email = unique_email();

        // Submit with surrounding whitespace and upper case; storage must be normalised.
        let s = signup(
            &format!("  {}  ", email.to_uppercase()),
            WaitlistComputer::Mac,
            Some("hn"),
        );
        repo.upsert_signup(&s).await.unwrap();

        let row = fetch(&pool, &email).await;
        assert_eq!(row.count, 1);
        assert_eq!(row.computer, "mac");
        assert_eq!(row.utm_source.as_deref(), Some("hn"));
        assert_eq!(
            row.referrer.as_deref(),
            Some("https://news.ycombinator.com/item")
        );
        assert_eq!(row.landing_path.as_deref(), Some("/waitlist"));
    }

    /// Repeat signup with the same email: still one row, `computer` and
    /// `updated_at` change, `created_at` and first-touch attribution do not.
    #[tokio::test]
    #[ignore = "needs WAITLIST_TEST_DATABASE_URL (disposable Postgres)"]
    async fn repeat_signup_is_idempotent_and_keeps_first_touch() {
        let pool = test_pool().await;
        let repo = PgWaitlistRepo::new(pool.clone());
        let email = unique_email();

        repo.upsert_signup(&signup(&email, WaitlistComputer::Mac, Some("hn")))
            .await
            .unwrap();
        let first = fetch(&pool, &email).await;

        // Second submission: different computer, different attribution, new consent.
        let mut second_req = JoinWaitlistRequest {
            email: email.clone(),
            computer: Some(WaitlistComputer::Windows),
            consent_version: "v2".into(),
            utm_source: Some("twitter".into()),
            referrer: Some("https://t.co/abc".into()),
            ..Default::default()
        };
        second_req.landing_path = Some("/pricing".into());
        repo.upsert_signup(&second_req.validate().unwrap())
            .await
            .unwrap();
        let second = fetch(&pool, &email).await;

        assert_eq!(
            second.count, 1,
            "repeat signup must not create a second row"
        );
        assert_eq!(second.computer, "windows", "computer may be updated");
        assert_eq!(
            second.consent_version, "v2",
            "latest consent wording is recorded"
        );
        assert_eq!(
            second.created_at, first.created_at,
            "signup time is preserved"
        );
        assert!(second.updated_at >= first.updated_at);
        assert_eq!(
            second.utm_source.as_deref(),
            Some("hn"),
            "first-touch utm kept"
        );
        assert_eq!(
            second.referrer.as_deref(),
            Some("https://news.ycombinator.com/item"),
            "first-touch referrer kept"
        );
        assert_eq!(
            second.landing_path.as_deref(),
            Some("/waitlist"),
            "first landing path kept"
        );
    }

    /// Concurrent duplicate submissions must not error or create duplicates:
    /// the single-statement upsert relies on the unique constraint.
    #[tokio::test]
    #[ignore = "needs WAITLIST_TEST_DATABASE_URL (disposable Postgres)"]
    async fn concurrent_duplicate_signups_produce_one_row() {
        let pool = test_pool().await;
        let repo = PgWaitlistRepo::new(pool.clone());
        let email = unique_email();
        let s = signup(&email, WaitlistComputer::Linux, None);

        let mut handles = Vec::new();
        for _ in 0..10 {
            let repo = repo.clone();
            let s = s.clone();
            handles.push(tokio::spawn(async move { repo.upsert_signup(&s).await }));
        }
        for h in handles {
            h.await.unwrap().unwrap();
        }
        assert_eq!(fetch(&pool, &email).await.count, 1);
    }

    /// Defence in depth: the DB refuses un-normalised emails and unknown computers
    /// even if a caller bypasses API validation.
    #[tokio::test]
    #[ignore = "needs WAITLIST_TEST_DATABASE_URL (disposable Postgres)"]
    async fn db_constraints_reject_unvalidated_values() {
        let pool = test_pool().await;
        let insert = |email: String, computer: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO waitlist_signups (id, email, computer, consent_version) VALUES ($1, $2, $3, 'v1')",
                )
                .bind(Uuid::now_v7())
                .bind(email)
                .bind(computer)
                .execute(&pool)
                .await
            }
        };
        assert!(
            insert(format!("Upper-{}", unique_email()), "mac")
                .await
                .is_err()
        );
        assert!(insert(format!(" {}", unique_email()), "mac").await.is_err());
        assert!(insert(unique_email(), "bsd").await.is_err());
        assert!(insert(unique_email(), "windows").await.is_ok());

        let long_ua = "u".repeat(513);
        let res = sqlx::query(
            "INSERT INTO waitlist_signups (id, email, computer, consent_version, user_agent) VALUES ($1, $2, 'mac', 'v1', $3)",
        )
        .bind(Uuid::now_v7())
        .bind(unique_email())
        .bind(long_ua)
        .execute(&pool)
        .await;
        assert!(res.is_err(), "user_agent length cap enforced by DB");
    }
}
