use crate::core::{CoreError, CoreResult, ports::UserRepo, user::env::UserEnv};
use api_types::user::{AdminUserListResponse, UserCreateRequest, UserCreateResponse, UserInfo};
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
    //! Tests for `get_me`: how a missing user row is reported to the caller.
    use super::*;
    use api_types::user::{AdminUserInfo, UserRole};
    use async_trait::async_trait;

    /// What the mock repo's `find_by_id` answers.
    #[derive(Clone, Copy)]
    enum FindResult {
        Found,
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
}
