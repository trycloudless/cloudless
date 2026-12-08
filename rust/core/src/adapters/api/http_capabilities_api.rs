use api_types::capabilities::CapabilitiesResponse;
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{ApiResult, capabilities_api_port::CapabilitiesApiPort},
};

/// HTTP adapter for [`CapabilitiesApiPort`] (`GET api/account/capabilities`).
#[derive(Clone)]
pub struct HttpCapabilitiesApi {
    api: HttpApi,
}

impl HttpCapabilitiesApi {
    /// Wraps the shared authenticated HTTP client.
    pub fn new(api: HttpApi) -> Self {
        HttpCapabilitiesApi { api }
    }
}

#[async_trait]
impl CapabilitiesApiPort for HttpCapabilitiesApi {
    async fn get_capabilities(&self) -> ApiResult<CapabilitiesResponse> {
        let url = self.api.get_url("api/account/capabilities")?;
        let request = self.api.client.get(url);
        self.api.send_with_auth(request).await
    }
}
