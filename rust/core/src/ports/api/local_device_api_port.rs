use api_types::local_device::{
    CreateLocalDeviceRequest, CreateLocalDeviceResponse, GetLocalDeviceByPhysicalIdRequest,
    GetLocalDeviceByPhysicalIdResponse, GetOrCreateLocalDeviceRequest,
    GetOrCreateLocalDeviceResponse, ListAllDevicesResponse, ListDevicesByPlatformRequest,
    ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest, ReplaceLocalDeviceResponse,
};
use async_trait::async_trait;

use crate::ports::api::ApiResult;

#[async_trait]
pub trait LocalDeviceApiPort: Send + Sync {
    async fn create(
        &self,
        local_device: CreateLocalDeviceRequest,
    ) -> ApiResult<CreateLocalDeviceResponse>;

    async fn get_by_physical_id(
        &self,
        request: GetLocalDeviceByPhysicalIdRequest,
    ) -> ApiResult<GetLocalDeviceByPhysicalIdResponse>;

    async fn get_or_create(
        &self,
        request: GetOrCreateLocalDeviceRequest,
    ) -> ApiResult<GetOrCreateLocalDeviceResponse>;

    async fn list_by_platform(
        &self,
        request: ListDevicesByPlatformRequest,
    ) -> ApiResult<ListDevicesByPlatformResponse>;

    async fn list_all(&self) -> ApiResult<ListAllDevicesResponse>;

    /// Registers this computer as the replacement for `request.replaced_device_id`.
    /// The old device is retired: it keeps its backups, which stay restorable, but
    /// can't back up any more. Replaying the same request returns the same response.
    async fn replace(
        &self,
        request: ReplaceLocalDeviceRequest,
    ) -> ApiResult<ReplaceLocalDeviceResponse>;
}
