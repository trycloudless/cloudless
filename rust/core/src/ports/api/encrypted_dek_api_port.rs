use api_types::encrypted_dek::{
    GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
    StoreEncryptedDekResponse,
};
use async_trait::async_trait;

use crate::ports::api::ApiResult;

#[async_trait]
pub trait EncryptedDekApiPort: Send + Sync {
    async fn store(
        &self,
        request: StoreEncryptedDekRequest,
    ) -> ApiResult<StoreEncryptedDekResponse>;
    /// Stores the key only if the account has none of `request.key_type` yet.
    /// `ApiError::Conflict` if one exists (it is left unchanged). A server that
    /// predates the create route answers `ApiError::NotFound` with
    /// [`CREATE_DEK_ROUTE_RESOURCE`].
    async fn create(
        &self,
        request: StoreEncryptedDekRequest,
    ) -> ApiResult<StoreEncryptedDekResponse>;
    async fn get(&self, request: GetEncryptedDekRequest) -> ApiResult<GetEncryptedDekResponse>;
}

/// `resource` of the `ApiError::NotFound` returned by
/// [`EncryptedDekApiPort::create`] when the server has no
/// `/api/encrypted_dek/create` route yet (servers up to v0.3.1).
pub const CREATE_DEK_ROUTE_RESOURCE: &str = "encrypted key create route";
