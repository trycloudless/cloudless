use api_types::capabilities::CapabilitiesResponse;
use async_trait::async_trait;

use crate::ports::api::ApiResult;

/// What the signed-in account may do, as decided by the server.
#[async_trait]
pub trait CapabilitiesApiPort: Send + Sync {
    /// Fetches the account's capabilities and optional plan display data.
    async fn get_capabilities(&self) -> ApiResult<CapabilitiesResponse>;
}
