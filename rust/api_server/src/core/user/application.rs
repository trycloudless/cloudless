use crate::core::{CoreError, CoreResult, ports::UserRepo, user::env::UserEnv};
use api_types::user::{
    AdminUserListResponse, UserCreateRequest, UserCreateResponse, UserInfo, UserRole,
};
use uuid::Uuid;

/// Creates a user account. Nothing else is provisioned here: what the account
/// may do comes from the configured `CapabilityProvider` at request time.
pub async fn create_user<E: UserEnv>(
    env: E,
    payload: UserCreateRequest,
) -> CoreResult<UserCreateResponse> {
    env.user_repo().create_user(payload).await
}

/// Returns the signed-in user's profile.
///
/// The user id comes from a valid token, so a missing row means the account was
/// deleted while the token was still valid. That is answered as an authentication
/// failure (401), not NotFound: the token no longer identifies an account, and 401
/// is what clients already treat as "signed out". Other errors pass through.
pub async fn get_me<E: UserEnv>(env: E, user_id: Uuid) -> CoreResult<UserInfo> {
    find_signed_in_user(&env, user_id).await
}

/// Allows the call only when `user_id` is a super admin (`UserRole::SuperAdmin`).
///
/// The role is read from PostgreSQL on every call, never from the token or a
/// cookie, so a role change applies to the next request. A regular user gets
/// `Forbidden` (403); a token whose account no longer exists gets
/// `Authentication` (401), the same answer as [`get_me`]. Any other error (for
/// example the database being unreachable) is passed through, so a failed
/// lookup never lets the call through.
pub async fn require_super_admin<E: UserEnv>(env: &E, user_id: Uuid) -> CoreResult<()> {
    let user = find_signed_in_user(env, user_id).await?;
    if user.role == UserRole::SuperAdmin {
        Ok(())
    } else {
        Err(CoreError::forbidden("Super admin access required"))
    }
}

/// Loads the user a valid token points at. A missing row is reported as an
/// authentication failure (see [`get_me`] for why); other errors pass through.
async fn find_signed_in_user<E: UserEnv>(env: &E, user_id: Uuid) -> CoreResult<UserInfo> {
    match env.user_repo().find_by_id(user_id).await {
        Err(CoreError::NotFound { .. }) => Err(CoreError::authentication(
            "the account for this token no longer exists",
        )),
        other => other,
    }
}

pub async fn list_all_users<E: UserEnv>(
    env: E,
    page: u32,
    per_page: u32,
) -> CoreResult<AdminUserListResponse> {
    let (users, total_count) = env.user_repo().list_all_paginated(page, per_page).await?;
    Ok(AdminUserListResponse {
        users,
        total_count,
        page,
        per_page,
    })
}

#[cfg(test)]
mod tests {
    //! Tests for `get_me` (how a missing user row is reported to the caller) and
    //! `require_super_admin` (who may call admin routes).
    use super::*;
    use api_types::user::{AdminUserInfo, UserRole};
    use async_trait::async_trait;

    /// What the mock repo's `find_by_id` answers.
    #[derive(Clone, Copy)]
    enum FindResult {
        Found,
        /// The user exists and is a super admin.
        FoundAdmin,
        Missing,
        DbDown,
    }

    /// User repo whose `find_by_id` answers with a fixed result; other methods are
    /// not used by `get_me`.
    struct MockUserRepo(FindResult);

    #[async_trait]
    impl UserRepo for MockUserRepo {
        async fn create_user(&self, _: UserCreateRequest) -> CoreResult<UserCreateResponse> {
            unimplemented!("not used by get_me")
        }
        async fn find_by_id(&self, id: Uuid) -> CoreResult<UserInfo> {
            match self.0 {
                FindResult::Found => Ok(UserInfo {
                    id,
                    name: "Ada".into(),
                    email: "ada@example.com".into(),
                    role: UserRole::User,
                }),
                FindResult::FoundAdmin => Ok(UserInfo {
                    id,
                    name: "Grace".into(),
                    email: "grace@example.com".into(),
                    role: UserRole::SuperAdmin,
                }),
                // What `require_row` produces in the PostgreSQL repo.
                FindResult::Missing => Err(CoreError::not_found("user not found")),
                FindResult::DbDown => Err(CoreError::internal("database unavailable")),
            }
        }
        async fn list_all_paginated(
            &self,
            _: u32,
            _: u32,
        ) -> CoreResult<(Vec<AdminUserInfo>, u64)> {
            unimplemented!("not used by get_me")
        }
        async fn update_password_hash(&self, _: Uuid, _: String) -> CoreResult<()> {
            unimplemented!("not used by get_me")
        }
        async fn set_email_verified(&self, _: Uuid, _: bool) -> CoreResult<()> {
            unimplemented!("not used by get_me")
        }
    }

    struct MockEnv(MockUserRepo);

    impl UserEnv for MockEnv {
        type Repo = MockUserRepo;
        fn user_repo(&self) -> &Self::Repo {
            &self.0
        }
    }

    /// An existing user gets their profile back.
    #[tokio::test]
    async fn get_me_returns_the_existing_user() {
        let id = Uuid::now_v7();
        let user = get_me(MockEnv(MockUserRepo(FindResult::Found)), id)
            .await
            .expect("user exists");
        assert_eq!(user.id, id);
    }

    /// A token for an account that was deleted is an authentication failure (401),
    /// so clients sign out, rather than NotFound or a 500.
    #[tokio::test]
    async fn get_me_for_a_deleted_user_is_an_authentication_error() {
        let err = get_me(MockEnv(MockUserRepo(FindResult::Missing)), Uuid::now_v7())
            .await
            .expect_err("user is gone");
        assert!(
            matches!(err, CoreError::Authentication { .. }),
            "got {err:?}"
        );
    }

    /// Any other failure is passed through unchanged, never turned into a 401.
    #[tokio::test]
    async fn get_me_passes_other_errors_through() {
        let err = get_me(MockEnv(MockUserRepo(FindResult::DbDown)), Uuid::now_v7())
            .await
            .expect_err("database down");
        assert!(matches!(err, CoreError::Internal { .. }), "got {err:?}");
    }

    /// A super admin passes the admin check.
    #[tokio::test]
    async fn require_super_admin_allows_a_super_admin() {
        let env = MockEnv(MockUserRepo(FindResult::FoundAdmin));
        require_super_admin(&env, Uuid::now_v7())
            .await
            .expect("super admin is allowed");
    }

    /// A regular signed-in user is refused with Forbidden (403), not a 401:
    /// the token is valid, the role is not enough.
    #[tokio::test]
    async fn require_super_admin_forbids_a_regular_user() {
        let env = MockEnv(MockUserRepo(FindResult::Found));
        let err = require_super_admin(&env, Uuid::now_v7())
            .await
            .expect_err("regular user is refused");
        assert!(matches!(err, CoreError::Forbidden { .. }), "got {err:?}");
    }

    /// A token for a deleted account is an authentication failure (401), the
    /// same answer `get_me` gives, so clients sign out.
    #[tokio::test]
    async fn require_super_admin_for_a_deleted_user_is_an_authentication_error() {
        let env = MockEnv(MockUserRepo(FindResult::Missing));
        let err = require_super_admin(&env, Uuid::now_v7())
            .await
            .expect_err("user is gone");
        assert!(
            matches!(err, CoreError::Authentication { .. }),
            "got {err:?}"
        );
    }

    /// If the role cannot be read, the error is passed through and the call is
    /// not allowed: a failed lookup must never count as "admin".
    #[tokio::test]
    async fn require_super_admin_passes_lookup_errors_through() {
        let env = MockEnv(MockUserRepo(FindResult::DbDown));
        let err = require_super_admin(&env, Uuid::now_v7())
            .await
            .expect_err("database down");
        assert!(matches!(err, CoreError::Internal { .. }), "got {err:?}");
    }
}
