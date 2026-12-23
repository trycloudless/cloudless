use std::time::Duration;

use api_types::{
    auth::{LoginRequest, LoginResponse, LogoutRequest, RefreshRequest, Tokens},
    email_verification::{
        ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
        VerifyEmailResponse,
    },
    password_reset::{PasswordResetRequest, PasswordResetResponse},
    user::{AdminUserListResponse, UserCreateRequest, UserCreateResponse, UserInfo},
};
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{
        ApiClientError, ApiResult,
        user_api_port::{LOGOUT_ROUTE_RESOURCE, UserApiPort},
    },
};

/// Sign-out is best effort and the user is waiting for it in the background, so
/// the revoke request gets a shorter limit than the client's general 30 s.
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(10);

/// Turns a failed logout response into an error.
///
/// A JSON [`ApiError`](api_types::error::ApiError) body is passed through. A 404
/// without one is how a server that predates `/auth/logout` answers (Axum's empty
/// 404), so it becomes `NotFound { resource: LOGOUT_ROUTE_RESOURCE }`, which the
/// sign-out flow reports as "server does not support revocation" rather than a
/// parse error.
fn logout_error(status: reqwest::StatusCode, body: &str) -> ApiClientError {
    use api_types::error::ApiError;
    match serde_json::from_str::<ApiError>(body) {
        Ok(api_err) => ApiClientError::Api(api_err),
        Err(_) if status == reqwest::StatusCode::NOT_FOUND => {
            ApiClientError::Api(ApiError::NotFound {
                resource: LOGOUT_ROUTE_RESOURCE.to_string(),
            })
        }
        Err(e) => ApiClientError::InvalidUrl(format!(
            "Failed to parse logout error response: {e}. Status: {status}"
        )),
    }
}

#[derive(Clone)]
pub struct HttpUserApi {
    api: HttpApi,
}

impl HttpUserApi {
    pub fn new(api: HttpApi) -> Self {
        HttpUserApi { api }
    }
}

#[async_trait]
impl UserApiPort for HttpUserApi {
    async fn create_user(&self, request: UserCreateRequest) -> ApiResult<UserCreateResponse> {
        let url = self.api.get_url("auth/signup")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send(request).await
    }

    async fn login(&self, request: LoginRequest) -> ApiResult<LoginResponse> {
        self.api.login(request).await
    }

    async fn refresh(&self, refresh_token: &str) -> ApiResult<Tokens> {
        let url = self.api.get_url("auth/refresh")?;
        let request = self.api.client.post(url).json(&RefreshRequest {
            refresh_token: refresh_token.to_string(),
        });
        self.api.send(request).await
    }

    /// `POST /auth/logout` with the refresh token in the body and no bearer token,
    /// so it also works once the access token has expired. Any 2xx is success (the
    /// server answers 204 with no body).
    async fn logout(&self, refresh_token: &str) -> ApiResult<()> {
        let url = self.api.get_url("auth/logout")?;
        let res = self
            .api
            .client
            .post(url)
            .timeout(LOGOUT_TIMEOUT)
            .json(&LogoutRequest {
                refresh_token: refresh_token.to_string(),
            })
            .send()
            .await?;
        let status = res.status();
        if status.is_success() {
            return Ok(());
        }
        let body = res.text().await?;
        Err(logout_error(status, &body))
    }

    async fn get_me(&self, token: &str) -> ApiResult<UserInfo> {
        let url = self.api.get_url("api/user/me")?;
        let request = self.api.client.get(url).bearer_auth(token);
        self.api.send(request).await
    }

    async fn list_all_users(
        &self,
        token: &str,
        page: u32,
        per_page: u32,
    ) -> ApiResult<AdminUserListResponse> {
        let url = self.api.get_url("api/user/list")?;
        let request = self
            .api
            .client
            .get(url)
            .bearer_auth(token)
            .query(&[("page", page), ("per_page", per_page)]);
        self.api.send(request).await
    }

    async fn verify_email(&self, request: VerifyEmailRequest) -> ApiResult<VerifyEmailResponse> {
        let url = self.api.get_url("auth/verify-email")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send(request).await
    }

    async fn resend_verification(
        &self,
        request: ResendVerificationRequest,
    ) -> ApiResult<ResendVerificationResponse> {
        let url = self.api.get_url("auth/resend-verification")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send(request).await
    }

    /// `POST /password-reset/request`, unauthenticated like sign-up: the user can't
    /// sign in, which is why they are resetting.
    async fn request_password_reset(
        &self,
        request: PasswordResetRequest,
    ) -> ApiResult<PasswordResetResponse> {
        let url = self.api.get_url("password-reset/request")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send(request).await
    }
}

#[cfg(test)]
mod tests {
    use api_types::error::ApiError;

    use super::*;

    /// Servers up to v0.3.1 have no logout route and answer with Axum's empty 404.
    /// That must become the recognisable "route missing" NotFound, not a JSON error.
    #[test]
    fn empty_404_from_old_server_means_logout_unsupported() {
        let err = logout_error(reqwest::StatusCode::NOT_FOUND, "");
        assert!(
            matches!(
                &err,
                ApiClientError::Api(ApiError::NotFound { resource }) if resource == LOGOUT_ROUTE_RESOURCE
            ),
            "{err:?}"
        );
    }

    /// A JSON error body from the server is passed through unchanged.
    #[test]
    fn json_error_body_is_passed_through() {
        let body = serde_json::to_string(&ApiError::Internal).expect("serialize");
        let err = logout_error(reqwest::StatusCode::INTERNAL_SERVER_ERROR, &body);
        assert!(
            matches!(err, ApiClientError::Api(ApiError::Internal)),
            "{err:?}"
        );
    }

    /// A non-404 failure without a JSON body (a proxy error page) is still an error,
    /// never mistaken for success or for "route missing".
    #[test]
    fn non_json_non_404_is_an_error() {
        let err = logout_error(reqwest::StatusCode::BAD_GATEWAY, "<html>bad gateway</html>");
        assert!(matches!(err, ApiClientError::InvalidUrl(_)), "{err:?}");
    }
}
