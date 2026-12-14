//! HTTP adapter for the recovery export routes.

use api_types::recovery_export::{
    GetRecoveryExportSettingsResponse, RecoveryExportPageRequest, RecoveryExportPageResponse,
    UpdateRecoveryExportSettingsRequest,
};
use async_trait::async_trait;
use serde::{Serialize, de::DeserializeOwned};

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{
        ApiClientError, ApiResult,
        recovery_export_api_port::{RECOVERY_EXPORT_ROUTE_RESOURCE, RecoveryExportApiPort},
    },
};

/// Turns a failed response into an error.
///
/// A JSON [`ApiError`](api_types::error::ApiError) body (for example the 404 a
/// current server sends for a storage the caller does not own) is passed
/// through. A 404 without one is how a server without the route answers (Axum's
/// empty 404), so it becomes `NotFound { resource: RECOVERY_EXPORT_ROUTE_RESOURCE }`.
fn route_error(status: reqwest::StatusCode, body: &str) -> ApiClientError {
    use api_types::error::ApiError;
    match serde_json::from_str::<ApiError>(body) {
        Ok(api_err) => ApiClientError::Api(api_err),
        Err(_) if status == reqwest::StatusCode::NOT_FOUND => {
            ApiClientError::Api(ApiError::NotFound {
                resource: RECOVERY_EXPORT_ROUTE_RESOURCE.to_string(),
            })
        }
        Err(e) => ApiClientError::InvalidUrl(format!(
            "Failed to parse error response: {e}. Status: {status}"
        )),
    }
}

/// Client for `/api/recovery_export/*`.
#[derive(Clone)]
pub struct HttpRecoveryExportApi {
    api: HttpApi,
}

impl HttpRecoveryExportApi {
    pub fn new(api: HttpApi) -> Self {
        Self { api }
    }

    /// POSTs `body` to `uri` and parses the answer, mapping an empty 404 to the
    /// "route missing" error (see [`route_error`]).
    async fn post<B: Serialize + Sync, T: DeserializeOwned>(
        &self,
        uri: &str,
        body: Option<&B>,
    ) -> ApiResult<T> {
        let url = self.api.get_url(uri)?;
        let mut request = self.api.client.post(url);
        if let Some(body) = body {
            request = request.json(body);
        }
        let res = self.api.send_with_auth_response(request).await?;
        if res.status().is_success() {
            return HttpApi::parse_response(res).await;
        }
        let status = res.status();
        let text = res.text().await?;
        Err(route_error(status, &text))
    }
}

#[async_trait]
impl RecoveryExportApiPort for HttpRecoveryExportApi {
    async fn page(
        &self,
        request: RecoveryExportPageRequest,
    ) -> ApiResult<RecoveryExportPageResponse> {
        self.post("api/recovery_export/page", Some(&request)).await
    }

    async fn get_settings(&self) -> ApiResult<GetRecoveryExportSettingsResponse> {
        self.post::<(), _>("api/recovery_export/settings", None)
            .await
    }

    async fn update_settings(&self, request: UpdateRecoveryExportSettingsRequest) -> ApiResult<()> {
        self.post("api/recovery_export/settings/update", Some(&request))
            .await
    }
}

#[cfg(test)]
mod tests {
    use api_types::error::ApiError;

    use super::*;
    use crate::ports::api::recovery_export_api_port::is_route_missing;

    /// A server without the route answers an empty 404: that must become the
    /// recognisable "route missing" error so the writer records NotSupported.
    #[test]
    fn empty_404_means_route_missing() {
        let err = route_error(reqwest::StatusCode::NOT_FOUND, "");
        assert!(is_route_missing(&err), "{err:?}");
    }

    /// A current server's JSON 404 (unknown or foreign storage) is passed through
    /// and is NOT "route missing": the export failed, the server supports it.
    #[test]
    fn json_404_for_unknown_storage_is_not_route_missing() {
        let body = serde_json::to_string(&ApiError::NotFound {
            resource: "storage".to_string(),
        })
        .expect("serialize");
        let err = route_error(reqwest::StatusCode::NOT_FOUND, &body);
        assert!(!is_route_missing(&err), "{err:?}");
        assert!(matches!(
            err,
            ApiClientError::Api(ApiError::NotFound { .. })
        ));
    }

    /// A non-404 failure without a JSON body is an error, never "route missing".
    #[test]
    fn non_json_non_404_is_not_route_missing() {
        let err = route_error(reqwest::StatusCode::BAD_GATEWAY, "<html>bad gateway</html>");
        assert!(!is_route_missing(&err), "{err:?}");
    }
}
