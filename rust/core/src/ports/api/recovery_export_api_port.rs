//! Port for the server's recovery export routes (server-free recovery).
//!
//! The desktop app pages the export of one storage and writes it, encrypted,
//! into that storage (see `applications::recovery_export`). The account setting
//! decides whether the app writes at all.

use api_types::recovery_export::{
    GetRecoveryExportSettingsResponse, RecoveryExportPageRequest, RecoveryExportPageResponse,
    UpdateRecoveryExportSettingsRequest,
};
use async_trait::async_trait;

use crate::ports::api::ApiResult;

/// `resource` of the `ApiError::NotFound` an adapter returns when the server has
/// no recovery export route yet (an empty 404 from servers before the export
/// existed). A real "unknown storage" 404 carries the server's own JSON error
/// and never this value.
pub const RECOVERY_EXPORT_ROUTE_RESOURCE: &str = "recovery export route";

#[async_trait]
pub trait RecoveryExportApiPort: Send + Sync {
    /// One page of the export of a storage the caller owns
    /// (`POST /api/recovery_export/page`).
    async fn page(
        &self,
        request: RecoveryExportPageRequest,
    ) -> ApiResult<RecoveryExportPageResponse>;

    /// The account's recovery export setting (`POST /api/recovery_export/settings`).
    async fn get_settings(&self) -> ApiResult<GetRecoveryExportSettingsResponse>;

    /// Turns the account's recovery export on or off
    /// (`POST /api/recovery_export/settings/update`).
    async fn update_settings(&self, request: UpdateRecoveryExportSettingsRequest) -> ApiResult<()>;
}

/// True when `error` means "this server has no recovery export route", as
/// opposed to a real failure or a 404 for an unknown storage.
pub fn is_route_missing(error: &crate::ports::api::ApiClientError) -> bool {
    matches!(
        error,
        crate::ports::api::ApiClientError::Api(api_types::error::ApiError::NotFound { resource })
            if resource == RECOVERY_EXPORT_ROUTE_RESOURCE
    )
}
