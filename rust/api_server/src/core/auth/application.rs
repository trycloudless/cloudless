use api_types::{auth::*, user::RefreshToken};
use argon2::{Argon2, PasswordHash, PasswordVerifier};
use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::core::{
    CoreError, CoreResult,
    auth::{
        env::AuthEnv,
        refresh::{generate_refresh_token, hash_refresh_token},
    },
    capabilities::{application as capabilities_app, env::CapabilityEnv},
    ports::{AuthRepo, RefreshTokenRepo},
};

/// Checks the password and issues an access/refresh token pair. The response
/// also carries the account's capabilities so the app can gate features
/// without a second request.
pub async fn login<E: AuthEnv + CapabilityEnv>(
    env: &E,
    req: LoginRequest,
) -> CoreResult<LoginResponse> {
    let user = env
        .auth_repo()
        .find_by_email(&req.email)
        .await?
        .ok_or_else(|| CoreError::authentication("Invalid credentials"))?;

    let hash = PasswordHash::new(&user.password_hash)?;
    Argon2::default()
        .verify_password(req.password.as_bytes(), &hash)
        .map_err(|_| CoreError::authentication("Invalid credentials"))?;

    // Resolved before any token is stored: if the provider can't answer
    // (it must fail closed), the login fails without leaving a token behind.
    let capabilities = capabilities_app::get_capabilities(env, user.id).await?;

    let access_token = env.jwt_service().create_access_token(user.id)?;
    let refresh_token = generate_refresh_token()?;
    let refresh_hash = hash_refresh_token(&refresh_token);

    env.refresh_token_repo()
        .insert(RefreshToken {
            id: Uuid::new_v4(),
            user_id: user.id,
            token_hash: refresh_hash,
            expires_at: Utc::now() + Duration::days(30),
            revoked: false,
        })
        .await?;

    Ok(LoginResponse {
        access_token,
        refresh_token,
        user_id: user.id,
        name: user.name,
        email: user.email,
        role: user.role,
        capabilities,
        encryption_setup_required: false, // overridden by the route handler after DEK check
    })
}

pub async fn refresh<E: AuthEnv>(env: &E, req: RefreshRequest) -> CoreResult<Tokens> {
    let token_hash = hash_refresh_token(&req.refresh_token);

    let stored = env
        .refresh_token_repo()
        .find_valid(&token_hash)
        .await?
        .ok_or_else(|| CoreError::authentication("Invalid refresh token"))?;

    env.refresh_token_repo().revoke(stored.id).await?;

    let access_token = env.jwt_service().create_access_token(stored.user_id)?;
    let new_refresh = generate_refresh_token()?;
    let new_hash = hash_refresh_token(&new_refresh);

    env.refresh_token_repo()
        .insert(RefreshToken {
            id: uuid::Uuid::new_v4(),
            user_id: stored.user_id,
            token_hash: new_hash,
            expires_at: stored.expires_at,
            revoked: false,
        })
        .await?;

    Ok(Tokens {
        access_token,
        refresh_token: new_refresh,
    })
}

/// Signs a session out by revoking the presented refresh token.
///
/// Only the row whose hash matches the presented token is revoked, so the caller
/// can only end the session it holds the token for, and every other session of the
/// same user (other computers, phones) stays signed in. No access token is needed:
/// an app whose access token has expired must still be able to sign out, and the
/// refresh token is the stronger credential anyway.
///
/// Always `Ok(())` for an unknown, expired or already revoked token, so the call is
/// safe to repeat and does not reveal whether a token was ever valid. Database
/// errors are still returned (never silently ignored).
pub async fn logout<E: AuthEnv>(env: &E, req: LogoutRequest) -> CoreResult<()> {
    let token_hash = hash_refresh_token(&req.refresh_token);

    match env.refresh_token_repo().find_valid(&token_hash).await? {
        Some(stored) => {
            env.refresh_token_repo().revoke(stored.id).await?;
            tracing::info!(user_id = %stored.user_id, "Session signed out: refresh token revoked");
        }
        None => {
            tracing::debug!("Sign-out with an unknown, expired or already revoked refresh token");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Unit tests for `logout`, using an in-memory refresh token store.
    //! (The real SQL is covered by the `e2e_logout_revokes_only_this_session`
    //! integration test in `rust/core/tests`.)

    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use super::*;
    use crate::core::auth::jwt_service::JwtService;
    use api_types::user::User;

    /// In-memory `refresh_tokens` table. `find_valid` mirrors the SQL filter:
    /// matching hash, not revoked, not expired.
    #[derive(Clone, Default)]
    struct MemRefreshTokens {
        rows: Arc<Mutex<Vec<RefreshToken>>>,
    }

    /// `RefreshToken` is not `Clone` (it is a server row type), so copy it by hand.
    fn copy(t: &RefreshToken) -> RefreshToken {
        RefreshToken {
            id: t.id,
            user_id: t.user_id,
            token_hash: t.token_hash.clone(),
            expires_at: t.expires_at,
            revoked: t.revoked,
        }
    }

    impl MemRefreshTokens {
        fn rows(&self) -> Vec<RefreshToken> {
            self.rows
                .lock()
                .map(|r| r.iter().map(copy).collect())
                .unwrap_or_default()
        }
    }

    #[async_trait]
    impl RefreshTokenRepo for MemRefreshTokens {
        async fn insert(&self, token: RefreshToken) -> CoreResult<()> {
            self.rows
                .lock()
                .map_err(|_| CoreError::internal("lock"))?
                .push(token);
            Ok(())
        }

        async fn find_valid(&self, token_hash: &str) -> CoreResult<Option<RefreshToken>> {
            let now = Utc::now();
            Ok(self
                .rows
                .lock()
                .map_err(|_| CoreError::internal("lock"))?
                .iter()
                .find(|t| t.token_hash == token_hash && !t.revoked && t.expires_at > now)
                .map(copy))
        }

        async fn revoke(&self, id: Uuid) -> CoreResult<()> {
            for t in self
                .rows
                .lock()
                .map_err(|_| CoreError::internal("lock"))?
                .iter_mut()
            {
                if t.id == id {
                    t.revoked = true;
                }
            }
            Ok(())
        }
    }

    /// `logout` never looks users up, so this repo has no users.
    struct NoUsers;

    #[async_trait]
    impl AuthRepo for NoUsers {
        async fn find_by_email(&self, _email: &str) -> CoreResult<Option<User>> {
            Ok(None)
        }
    }

    struct TestEnv {
        tokens: MemRefreshTokens,
        users: NoUsers,
        jwt: JwtService,
    }

    impl AuthEnv for TestEnv {
        type AuthRepo = NoUsers;
        type RefreshTokenRepo = MemRefreshTokens;

        fn auth_repo(&self) -> &Self::AuthRepo {
            &self.users
        }
        fn refresh_token_repo(&self) -> &Self::RefreshTokenRepo {
            &self.tokens
        }
        fn jwt_service(&self) -> &JwtService {
            &self.jwt
        }
    }

    fn env() -> TestEnv {
        TestEnv {
            tokens: MemRefreshTokens::default(),
            users: NoUsers,
            jwt: JwtService::new("unit-test-secret".to_string(), 900),
        }
    }

    /// Stores a live session for `user_id` and returns its plaintext refresh token.
    async fn add_session(env: &TestEnv, user_id: Uuid) -> String {
        let token = generate_refresh_token().expect("token");
        env.tokens
            .insert(RefreshToken {
                id: Uuid::now_v7(),
                user_id,
                token_hash: hash_refresh_token(&token),
                expires_at: Utc::now() + Duration::days(30),
                revoked: false,
            })
            .await
            .expect("insert");
        token
    }

    fn logout_req(token: &str) -> LogoutRequest {
        LogoutRequest {
            refresh_token: token.to_string(),
        }
    }

    /// Signing out revokes exactly the presented session: the same user's other
    /// session and another user's session stay valid.
    #[tokio::test]
    async fn logout_revokes_only_the_presented_session() {
        let env = env();
        let (alice, bob) = (Uuid::now_v7(), Uuid::now_v7());
        let alice_laptop = add_session(&env, alice).await;
        let alice_phone = add_session(&env, alice).await;
        let bob_laptop = add_session(&env, bob).await;

        logout(&env, logout_req(&alice_laptop))
            .await
            .expect("logout");

        let rows = env.tokens.rows();
        let revoked = |t: &str| {
            rows.iter()
                .find(|r| r.token_hash == hash_refresh_token(t))
                .map(|r| r.revoked)
        };
        assert_eq!(revoked(&alice_laptop), Some(true));
        assert_eq!(revoked(&alice_phone), Some(false));
        assert_eq!(revoked(&bob_laptop), Some(false));
    }

    /// After sign-out the token can no longer be exchanged for new tokens.
    #[tokio::test]
    async fn refresh_fails_after_logout() {
        let env = env();
        let token = add_session(&env, Uuid::now_v7()).await;
        logout(&env, logout_req(&token)).await.expect("logout");

        let result = refresh(
            &env,
            RefreshRequest {
                refresh_token: token,
            },
        )
        .await;
        assert!(
            matches!(result, Err(CoreError::Authentication { .. })),
            "{result:?}"
        );
    }

    /// Repeating sign-out (a retry after a timeout) and signing out with a token
    /// the server never issued both succeed and change nothing.
    #[tokio::test]
    async fn logout_is_safe_to_repeat_and_ignores_unknown_tokens() {
        let env = env();
        let token = add_session(&env, Uuid::now_v7()).await;
        logout(&env, logout_req(&token)).await.expect("first");
        logout(&env, logout_req(&token)).await.expect("repeat");
        logout(&env, logout_req("never-issued"))
            .await
            .expect("unknown");
        logout(&env, logout_req("")).await.expect("empty");
        assert_eq!(env.tokens.rows().len(), 1);
        assert!(env.tokens.rows()[0].revoked);
    }
}
