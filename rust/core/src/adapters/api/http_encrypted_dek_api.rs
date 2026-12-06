use api_types::encrypted_dek::{
    GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
    StoreEncryptedDekResponse,
};
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{
        ApiClientError, ApiResult,
        encrypted_dek_api_port::{CREATE_DEK_ROUTE_RESOURCE, EncryptedDekApiPort},
    },
};

/// Turns a failed create response into an error.
///
/// A JSON [`ApiError`](api_types::error::ApiError) body (for example the 409
/// `Conflict` when a key already exists) is passed through. A 404 without one is
/// how a server that predates the create route answers (Axum's empty 404), so it
/// becomes `NotFound { resource: CREATE_DEK_ROUTE_RESOURCE }`; callers then fall
/// back to the older check-then-store path.
fn create_error(status: reqwest::StatusCode, body: &str) -> ApiClientError {
    use api_types::error::ApiError;
    match serde_json::from_str::<ApiError>(body) {
        Ok(api_err) => ApiClientError::Api(api_err),
        Err(_) if status == reqwest::StatusCode::NOT_FOUND => {
            ApiClientError::Api(ApiError::NotFound {
                resource: CREATE_DEK_ROUTE_RESOURCE.to_string(),
            })
        }
        Err(e) => ApiClientError::InvalidUrl(format!(
            "Failed to parse error response: {e}. Status: {status}"
        )),
    }
}

#[derive(Clone)]
pub struct HttpEncryptedDekApi {
    api: HttpApi,
}

impl HttpEncryptedDekApi {
    pub fn new(api: HttpApi) -> Self {
        HttpEncryptedDekApi { api }
    }
}

#[async_trait]
impl EncryptedDekApiPort for HttpEncryptedDekApi {
    async fn store(
        &self,
        request: StoreEncryptedDekRequest,
    ) -> ApiResult<StoreEncryptedDekResponse> {
        let url = self.api.get_url("api/encrypted_dek/store")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn create(
        &self,
        request: StoreEncryptedDekRequest,
    ) -> ApiResult<StoreEncryptedDekResponse> {
        let url = self.api.get_url("api/encrypted_dek/create")?;
        let request = self.api.client.post(url).json(&request);
        let res = self.api.send_with_auth_response(request).await?;
        if res.status().is_success() {
            return HttpApi::parse_response(res).await;
        }
        let status = res.status();
        let body = res.text().await?;
        Err(create_error(status, &body))
    }

    async fn get(&self, request: GetEncryptedDekRequest) -> ApiResult<GetEncryptedDekResponse> {
        let url = self.api.get_url("api/encrypted_dek/get")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }
}

#[cfg(test)]
mod tests {
    use api_types::error::ApiError;

    use super::*;

    /// Servers up to v0.3.1 have no create route and answer an empty 404. That must
    /// become the recognisable "route missing" NotFound so the caller can fall back.
    #[test]
    fn empty_404_from_old_server_means_create_unsupported() {
        let err = create_error(reqwest::StatusCode::NOT_FOUND, "");
        assert!(
            matches!(
                &err,
                ApiClientError::Api(ApiError::NotFound { resource }) if resource == CREATE_DEK_ROUTE_RESOURCE
            ),
            "{err:?}"
        );
    }

    /// The server's 409 when a key already exists is passed through as Conflict.
    #[test]
    fn conflict_body_is_passed_through() {
        let body = serde_json::to_string(&ApiError::Conflict {
            message: "exists".to_string(),
        })
        .expect("serialize");
        let err = create_error(reqwest::StatusCode::CONFLICT, &body);
        assert!(
            matches!(&err, ApiClientError::Api(ApiError::Conflict { message }) if message == "exists"),
            "{err:?}"
        );
    }

    /// A non-404 failure without a JSON body is an error, never "route missing"
    /// (which would trigger the fallback store).
    #[test]
    fn non_json_non_404_is_not_treated_as_missing_route() {
        let err = create_error(reqwest::StatusCode::BAD_GATEWAY, "<html>bad gateway</html>");
        assert!(matches!(err, ApiClientError::InvalidUrl(_)), "{err:?}");
    }
}
