use api_types::{
    auth::{LoginRequest, LoginResponse, Tokens},
    email_verification::{
        ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
        VerifyEmailResponse,
    },
    password_reset::{PasswordResetRequest, PasswordResetResponse},
    user::{AdminUserListResponse, UserCreateRequest, UserCreateResponse, UserInfo},
};
use async_trait::async_trait;

use crate::ports::api::ApiResult;

#[async_trait]
pub trait UserApiPort: Send + Sync {
    async fn create_user(
        &self,
        user_create_request: UserCreateRequest,
    ) -> ApiResult<UserCreateResponse>;
    async fn login(&self, request: LoginRequest) -> ApiResult<LoginResponse>;
    async fn get_me(&self, token: &str) -> ApiResult<UserInfo>;
    /// Exchanges a valid refresh token for a new access + refresh token pair.
    /// The old refresh token is revoked server-side (token rotation).
    async fn refresh(&self, refresh_token: &str) -> ApiResult<Tokens>;
    /// Asks the server to revoke this refresh token (sign-out). Needs no access
    /// token. A server that predates the logout route answers with an
    /// `ApiError::NotFound` (see `LOGOUT_ROUTE_RESOURCE`).
    async fn logout(&self, refresh_token: &str) -> ApiResult<()>;
    async fn list_all_users(
        &self,
        token: &str,
        page: u32,
        per_page: u32,
    ) -> ApiResult<AdminUserListResponse>;
    async fn verify_email(&self, request: VerifyEmailRequest) -> ApiResult<VerifyEmailResponse>;
    async fn resend_verification(
        &self,
        request: ResendVerificationRequest,
    ) -> ApiResult<ResendVerificationResponse>;
    /// Asks the server to email a password-reset link (`POST /password-reset/request`).
    /// Needs no token. The server answers the same way whether or not the email has
    /// an account, so the answer reveals nothing about which emails are registered.
    async fn request_password_reset(
        &self,
        request: PasswordResetRequest,
    ) -> ApiResult<PasswordResetResponse>;
}

/// `resource` of the `ApiError::NotFound` returned by [`UserApiPort::logout`] when
/// the server has no `/auth/logout` route yet (servers up to v0.3.1).
pub const LOGOUT_ROUTE_RESOURCE: &str = "logout route";
