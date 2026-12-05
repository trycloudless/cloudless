use api_types::error::ApiError;
use api_types::local_device::{
    CreateLocalDeviceRequest, CreateLocalDeviceResponse, GetLocalDeviceByPhysicalIdRequest,
    GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
    GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ListDevicesByPlatformRequest,
    ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
};
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{ApiClientError, ApiResult, local_device_api_port::LocalDeviceApiPort},
};

/// Shown when the server has no `/api/local_device/replace` endpoint yet.
pub const REPLACE_UNSUPPORTED_MESSAGE: &str = "This server doesn't support replacing a computer yet. Ask whoever runs it to update CloudLess, then try again.";

/// Turns a failed replace response into an error.
///
/// A JSON [`ApiError`] body is passed through as it is (a 404 with
/// `NotFound { resource: "device" }` means the old device doesn't exist). A 404
/// without one is how a server that predates the endpoint answers (Axum's default
/// empty 404), so it becomes a validation error that says the server needs updating
/// instead of a confusing network/JSON error.
fn replace_error(status: reqwest::StatusCode, body: &str) -> ApiClientError {
    match serde_json::from_str::<ApiError>(body) {
        Ok(api_err) => ApiClientError::Api(api_err),
        Err(_) if status == reqwest::StatusCode::NOT_FOUND => {
            ApiClientError::Api(ApiError::Validation {
                message: REPLACE_UNSUPPORTED_MESSAGE.to_string(),
            })
        }
        Err(e) => ApiClientError::InvalidUrl(format!(
            "Failed to parse error response: {e}. Status: {status}"
        )),
    }
}

#[derive(Clone)]
pub struct HttpLocalDeviceApi {
    api: HttpApi,
}

impl HttpLocalDeviceApi {
    pub fn new(api: HttpApi) -> Self {
        HttpLocalDeviceApi { api }
    }
}

#[async_trait]
impl LocalDeviceApiPort for HttpLocalDeviceApi {
    async fn create(
        &self,
        local_device: CreateLocalDeviceRequest,
    ) -> ApiResult<CreateLocalDeviceResponse> {
        let url = self.api.get_url("api/local_device/create")?;
        let request = self.api.client.post(url).json(&local_device);
        self.api.send_with_auth(request).await
    }

    async fn get_by_physical_id(
        &self,
        request: GetLocalDeviceByPhysicalIdRequest,
    ) -> ApiResult<GetLocalDeviceByPhysicalIdResponse> {
        let url = self.api.get_url("api/local_device/get")?;
        let req = self.api.client.post(url).json(&request);
        self.api.send_with_auth(req).await
    }

    async fn get_or_create(
        &self,
        request: GetOrCreateLocalDeviceRequest,
    ) -> ApiResult<GetOrCreateLocalDeviceResponse> {
        let url = self.api.get_url("api/local_device/get-or-create")?;
        let req = self.api.client.post(url).json(&request);
        self.api.send_with_auth(req).await
    }

    async fn list_by_platform(
        &self,
        request: ListDevicesByPlatformRequest,
    ) -> ApiResult<ListDevicesByPlatformResponse> {
        let url = self.api.get_url("api/local_device/list-by-platform")?;
        let req = self.api.client.post(url).json(&request);
        self.api.send_with_auth(req).await
    }

    async fn list_all(&self) -> ApiResult<ListAllDevicesResponse> {
        let url = self.api.get_url("api/local_device/list-all")?;
        let req = self.api.client.post(url);
        self.api.send_with_auth(req).await
    }

    async fn replace(
        &self,
        request: ReplaceLocalDeviceRequest,
    ) -> ApiResult<ReplaceLocalDeviceResponse> {
        let url = self.api.get_url("api/local_device/replace")?;
        let req = self.api.client.post(url).json(&request);
        let res = self.api.send_with_auth_response(req).await?;
        if res.status().is_success() {
            return HttpApi::parse_response(res).await;
        }
        let status = res.status();
        let body = res.text().await?;
        Err(replace_error(status, &body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An old server answers an unknown route with an empty 404. That must become
    /// the "server needs updating" validation error, not a JSON/network error.
    #[test]
    fn empty_404_from_old_server_means_replace_unsupported() {
        let err = replace_error(reqwest::StatusCode::NOT_FOUND, "");
        match err {
            ApiClientError::Api(ApiError::Validation { message }) => {
                assert_eq!(message, REPLACE_UNSUPPORTED_MESSAGE)
            }
            other => panic!("expected validation error, got {other:?}"),
        }
    }

    /// A new server's 404 carries a JSON `NotFound` body: the old device really
    /// doesn't exist (or isn't this user's). Keep it as a NotFound.
    #[test]
    fn json_not_found_is_passed_through() {
        let body = serde_json::to_string(&ApiError::NotFound {
            resource: "device".to_string(),
        })
        .expect("serialize");
        let err = replace_error(reqwest::StatusCode::NOT_FOUND, &body);
        assert!(matches!(
            err,
            ApiClientError::Api(ApiError::NotFound { resource }) if resource == "device"
        ));
    }

    /// A 409 (cooldown, already replaced, ...) keeps its message for the UI.
    #[test]
    fn json_conflict_keeps_its_message() {
        let body = serde_json::to_string(&ApiError::Conflict {
            message: "wait".to_string(),
        })
        .expect("serialize");
        let err = replace_error(reqwest::StatusCode::CONFLICT, &body);
        assert!(matches!(
            err,
            ApiClientError::Api(ApiError::Conflict { message }) if message == "wait"
        ));
    }

    /// A non-404 failure without a JSON body (e.g. a proxy's 502 page) is not
    /// mistaken for an old server.
    #[test]
    fn non_json_502_is_not_reported_as_unsupported() {
        let err = replace_error(reqwest::StatusCode::BAD_GATEWAY, "<html>bad gateway</html>");
        assert!(matches!(err, ApiClientError::InvalidUrl(_)));
    }
}
