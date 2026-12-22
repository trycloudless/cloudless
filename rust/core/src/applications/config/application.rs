use api_types::{
    backup_config::{
        CleanupType, CreateBackupConfigRequest, CreateBackupConfigResponse,
        ListAllBackupConfigsResponse, ListBackupConfigWithRemoteStorageRequest,
        ListBackupConfigWithRemoteStorageResponse, RenameBackupConfigRequest,
        RenameBackupConfigResponse, ToggleBackupConfigRequest, ToggleBackupConfigResponse,
        UpdateCleanupTypeRequest, UpdateCleanupTypeResponse, UpdateExclusionConfigRequest,
        UpdateExclusionConfigResponse,
    },
    capabilities::Capabilities,
    local_device::{
        CreateLocalDeviceRequest, CreateLocalDeviceResponse, DeviceSummary,
        GetLocalDeviceByPhysicalIdRequest, GetLocalDeviceByPhysicalIdResponse,
        GetOrCreateLocalDeviceRequest, GetOrCreateLocalDeviceResponse, ListAllDevicesResponse,
        ListDevicesByPlatformRequest, ListDevicesByPlatformResponse, ReplaceLocalDeviceRequest,
        ReplaceLocalDeviceResponse,
    },
    remote_storage::{
        CreateRemoteStorageRequest, CreateRemoteStorageResponse, ListRemoteStoragesResponse,
        ReauthRemoteStorageRequest, ReauthRemoteStorageResponse, RemoteStorageConfig,
        S3Credentials,
    },
};

use tracing::{debug, info};

use crate::{
    applications::config::env::ConfigEnv,
    model::{app_error::AppError, base::AppResult},
    ports::api::{
        backup_config_api_port::BackupConfigApiPort, capabilities_api_port::CapabilitiesApiPort,
        local_device_api_port::LocalDeviceApiPort, remote_storage_api_port::RemoteStorageApiPort,
    },
};

pub async fn register_local_device<E: ConfigEnv>(
    env: &E,
    request: CreateLocalDeviceRequest,
) -> AppResult<CreateLocalDeviceResponse> {
    let local_device_api = env.local_device_api();
    let response = local_device_api.create(request).await?;
    info!(device_id = %response.id, display_name = ?response.display_name, platform = %response.platform, "Local device registered");
    Ok(response)
}

pub async fn register_remote_storage<E: ConfigEnv>(
    env: &E,
    request: CreateRemoteStorageRequest,
) -> AppResult<CreateRemoteStorageResponse> {
    let name = request.name.clone();
    let storage_type = request.storage_type.clone();
    let remote_storage_api = env.remote_storage_api();
    let response = remote_storage_api.create(request).await?;
    info!(storage_id = %response.id, name = %name, storage_type = ?storage_type, "Remote storage registered");
    Ok(response)
}

/// Build the S3 credentials for reconnecting an existing S3 storage with new keys.
///
/// Only the access key and secret are replaced. Bucket and region are copied from
/// the stored (decrypted) config, so a reconnect can never point the storage
/// record at a different bucket, i.e. at different data. Fails with
/// `AppError::Validation` when the stored config is not S3 or a key is blank.
/// Keys are trimmed because pasted keys often carry a stray space or newline.
pub fn rekey_s3_credentials(
    existing: RemoteStorageConfig,
    access_key: &str,
    secret: &str,
) -> AppResult<S3Credentials> {
    let RemoteStorageConfig::Aws(stored) = existing else {
        return Err(AppError::Validation {
            message: "This storage is not Amazon S3, so its access keys can't be updated here."
                .to_string(),
            source: None,
        });
    };
    let access_key = access_key.trim();
    let secret = secret.trim();
    if access_key.is_empty() || secret.is_empty() {
        return Err(AppError::Validation {
            message: "Enter both the access key ID and the secret access key.".to_string(),
            source: None,
        });
    }
    Ok(S3Credentials {
        access_key: access_key.to_string(),
        secret: secret.to_string(),
        region: stored.region,
        bucket: stored.bucket,
    })
}

/// Replace the encrypted config of an existing storage through the server's
/// reauth endpoint (which also resets its status to Active). The caller has
/// already verified the new credentials; the config stays encrypted end to end.
pub async fn reconnect_remote_storage<E: ConfigEnv>(
    env: &E,
    request: ReauthRemoteStorageRequest,
) -> AppResult<ReauthRemoteStorageResponse> {
    let storage_id = request.id;
    let response = env.remote_storage_api().reauth(request).await?;
    info!(storage_id = %storage_id, "Remote storage credentials replaced");
    Ok(response)
}

/// Validate a "delete after N days" value against the shared rule in `api_types`
/// (`MIN_CLEANUP_DAYS..=MAX_CLEANUP_DAYS`) and map a violation to
/// `AppError::Validation` carrying the user-facing message.
pub fn validate_cleanup_days(days: u16) -> AppResult<()> {
    api_types::backup_config::validate_cleanup_days(days).map_err(|e| AppError::Validation {
        message: e.to_string(),
        source: None,
    })
}

/// Validate a cleanup setting before it is sent to the server.
///
/// The day count only exists inside `CleanupType::DaysAfterLastBackup`, so it is only
/// checked when cleanup is enabled; `NoCleanup` is always accepted.
pub fn validate_cleanup_type(cleanup_type: &CleanupType) -> AppResult<()> {
    cleanup_type.validate().map_err(|e| AppError::Validation {
        message: e.to_string(),
        source: None,
    })
}

/// Create a backup config on the server.
///
/// The cleanup setting is validated first so an out-of-range "delete after" value
/// never reaches the server.
pub async fn create_backup_config<E: ConfigEnv>(
    env: &E,
    request: CreateBackupConfigRequest,
) -> AppResult<CreateBackupConfigResponse> {
    validate_cleanup_type(&request.cleanup_type)?;
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.create(request).await?;
    info!(config_id = %response.id, "Backup config created");
    Ok(response)
}

pub async fn get_local_device<E: ConfigEnv>(
    env: &E,
    physical_device_id: String,
) -> AppResult<GetLocalDeviceByPhysicalIdResponse> {
    debug!(physical_device_id = %physical_device_id, "Looking up local device");
    let local_device_api = env.local_device_api();
    let response = local_device_api
        .get_by_physical_id(GetLocalDeviceByPhysicalIdRequest { physical_device_id })
        .await?;
    Ok(response)
}

pub async fn get_or_create_local_device<E: ConfigEnv>(
    env: &E,
    request: GetOrCreateLocalDeviceRequest,
) -> AppResult<GetOrCreateLocalDeviceResponse> {
    debug!(physical_device_id = %request.physical_device_id, "Getting or creating local device");
    let local_device_api = env.local_device_api();
    let response = local_device_api.get_or_create(request).await?;
    debug!(device_id = %response.id, was_created = response.was_created, "Device resolved");
    Ok(response)
}

pub async fn list_remote_storages<E: ConfigEnv>(env: &E) -> AppResult<ListRemoteStoragesResponse> {
    let remote_storage_api = env.remote_storage_api();
    let response = remote_storage_api.list().await?;
    debug!(count = response.list.len(), "Listed remote storages");
    Ok(response)
}

pub async fn list_backup_configs<E: ConfigEnv>(
    env: &E,
    physical_device_id: String,
) -> AppResult<ListBackupConfigWithRemoteStorageResponse> {
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api
        .list_with_remote_storage(ListBackupConfigWithRemoteStorageRequest { physical_device_id })
        .await?;
    debug!(
        count = response.list.len(),
        "Listed backup configs for device"
    );
    Ok(response)
}

pub async fn list_all_backup_configs<E: ConfigEnv>(
    env: &E,
) -> AppResult<ListAllBackupConfigsResponse> {
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.list_all().await?;
    debug!(count = response.list.len(), "Listed all backup configs");
    Ok(response)
}

pub async fn list_devices_by_platform<E: ConfigEnv>(
    env: &E,
    request: ListDevicesByPlatformRequest,
) -> AppResult<ListDevicesByPlatformResponse> {
    let local_device_api = env.local_device_api();
    let response = local_device_api.list_by_platform(request).await?;
    debug!(count = response.devices.len(), "Listed devices by platform");
    Ok(response)
}

pub async fn list_all_devices<E: ConfigEnv>(env: &E) -> AppResult<ListAllDevicesResponse> {
    let local_device_api = env.local_device_api();
    let response = local_device_api.list_all().await?;
    debug!(count = response.devices.len(), "Listed all devices");
    Ok(response)
}

/// Replaces the computer `request.replaced_device_id` with this one (DEV-1).
///
/// The server retires the old device (its backups stay restorable, it can't back up
/// any more), pauses its folders and registers this machine, all in one transaction.
/// Safe to retry: the same request returns the same response.
///
/// Errors: `Conflict` for the 30-day cooldown on limited plans, an already-replaced
/// device or this machine already being an active device; `NotFound` when the old
/// device isn't the user's; `Validation` when the server is too old to replace.
pub async fn replace_local_device<E: ConfigEnv>(
    env: &E,
    request: ReplaceLocalDeviceRequest,
) -> AppResult<ReplaceLocalDeviceResponse> {
    let replaced_device_id = request.replaced_device_id;
    let response = env.local_device_api().replace(request).await?;
    info!(
        device_id = %response.device.id,
        replaced_device_id = %replaced_device_id,
        was_created = response.device.was_created,
        "Computer replaced"
    );
    Ok(response)
}

/// The step type lives in `api_types` so the Tauri command and the UI share it.
pub use api_types::local_device::DeviceStep;

/// Decides the [`DeviceStep`] for this machine. Pure, so the UI stays dumb and every
/// branch is unit-tested.
///
/// * `this_machine`: the device row for this machine's `machine_uid`, if any.
/// * `devices`: every device on the account (`list_all`, which includes retired
///   ones; they are filtered out here and never offered for replacement).
/// * `capabilities`: what the account may do, from the server
///   (`max_devices: None` = unlimited, e.g. self-hosted).
pub fn decide_device_step(
    this_machine: Option<GetLocalDeviceByPhysicalIdResponse>,
    devices: &[DeviceSummary],
    capabilities: &Capabilities,
) -> DeviceStep {
    if let Some(device) = this_machine {
        if device.retired_at.is_none() {
            return DeviceStep::Proceed { device };
        }
        // Look the replacement up so the UI can name it ("replaced by *New*").
        let replaced_by = device
            .replaced_by_device_id
            .and_then(|id| devices.iter().find(|d| d.id == id).cloned());
        return DeviceStep::Retired {
            device,
            replaced_by,
        };
    }

    let replaceable: Vec<DeviceSummary> = devices
        .iter()
        .filter(|d| d.retired_at.is_none())
        .cloned()
        .collect();
    if replaceable.is_empty() {
        return DeviceStep::RegisterNew;
    }
    // Saturate: more than u32::MAX devices can't fit any cap anyway.
    let active = u32::try_from(replaceable.len()).unwrap_or(u32::MAX);
    if !capabilities.allows_another_device(active) {
        DeviceStep::MustReplace { replaceable }
    } else {
        DeviceStep::ChooseNewOrReplace { replaceable }
    }
}

/// Works out the [`DeviceStep`] for this device after unlock (DEV-1 on desktop,
/// MOB-DEV-1 on phones).
///
/// * `physical_device_id`: this device's own id. On desktop that is the machine id,
///   always `Some`. On a phone it is the id stored for the signed-in account, or
///   `None` when this install has none (fresh install, reinstall, another account).
///   `None` skips the lookup: the device is unknown and the user must choose.
/// * `capabilities_api`: asked only when the device isn't a known, active one.
///
/// A known, active device needs just the lookup. A lookup that fails for any reason
/// other than "not found" (network, server, auth) is returned as the error, never
/// treated as "unknown device": that would offer to register, or let a phone adopt,
/// a device that may already be registered. The caller shows it with a retry.
pub async fn resolve_device_step<E: ConfigEnv, C: CapabilitiesApiPort>(
    env: &E,
    capabilities_api: &C,
    physical_device_id: Option<String>,
) -> AppResult<DeviceStep> {
    let this_device = match physical_device_id {
        Some(physical_device_id) => match get_local_device(env, physical_device_id).await {
            Ok(device) => Some(device),
            Err(AppError::NotFound { .. }) => None,
            Err(e) => return Err(e),
        },
        None => None,
    };

    // Fast path: a known, active device goes straight through.
    if let Some(device) = this_device.as_ref().filter(|d| d.retired_at.is_none()) {
        return Ok(DeviceStep::Proceed {
            device: device.clone(),
        });
    }
    let devices = list_all_devices(env).await?.devices;
    let capabilities = capabilities_api.get_capabilities().await?.capabilities;
    Ok(decide_device_step(this_device, &devices, &capabilities))
}

pub async fn toggle_backup_config<E: ConfigEnv>(
    env: &E,
    request: ToggleBackupConfigRequest,
) -> AppResult<ToggleBackupConfigResponse> {
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.toggle_active(request).await?;
    info!(config_id = %response.id, is_active = response.is_active, "Backup config toggled");
    Ok(response)
}

pub async fn rename_backup_config<E: ConfigEnv>(
    env: &E,
    request: RenameBackupConfigRequest,
) -> AppResult<RenameBackupConfigResponse> {
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.rename(request).await?;
    info!(config_id = %response.id, display_name = %response.display_name, "Backup config renamed");
    Ok(response)
}

/// Change a backup config's local cleanup setting.
///
/// Validated before the API call so an out-of-range "delete after" value is rejected
/// locally with a user-facing message.
pub async fn update_cleanup_type<E: ConfigEnv>(
    env: &E,
    request: UpdateCleanupTypeRequest,
) -> AppResult<UpdateCleanupTypeResponse> {
    validate_cleanup_type(&request.cleanup_type)?;
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.update_cleanup_type(request).await?;
    info!(config_id = %response.id, "Backup config cleanup type updated");
    Ok(response)
}

pub async fn update_exclusion_config<E: ConfigEnv>(
    env: &E,
    request: UpdateExclusionConfigRequest,
) -> AppResult<UpdateExclusionConfigResponse> {
    let backup_config_api = env.backup_config_api();
    let response = backup_config_api.update_exclusion_config(request).await?;
    info!(config_id = %response.id, "Backup config exclusions updated");
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use chrono::Utc;
    use uuid::Uuid;

    use crate::ports::api::{ApiClientError, ApiResult};
    use api_types::{
        backup_config::{
            BackupConfigWithRemoteStorage, GetBackupConfigRequest, GetBackupConfigResponse,
            RenameBackupConfigRequest, RenameBackupConfigResponse, UpdateCleanupTypeRequest,
            UpdateCleanupTypeResponse, UpdateExclusionConfigRequest, UpdateExclusionConfigResponse,
        },
        common::{Base64EncryptedData, EncryptionAlgorithm},
        local_device::DeviceSummary,
        remote_storage::{
            GetRemoteStorageRequest, GetRemoteStorageResponse, LocalFilesystemConfig,
            RemoteStorageStatus, RemoteStorageSummary, RemoteStorageType,
            UpdateRemoteStorageStatusRequest, UpdateRemoteStorageStatusResponse,
        },
    };

    // --- Mock implementations ---

    struct MockLocalDeviceApi {
        should_fail: bool,
    }

    #[async_trait]
    impl LocalDeviceApiPort for MockLocalDeviceApi {
        async fn create(
            &self,
            req: CreateLocalDeviceRequest,
        ) -> ApiResult<CreateLocalDeviceResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("create device failed".into()));
            }
            Ok(CreateLocalDeviceResponse {
                id: Uuid::now_v7(),
                physical_device_id: req.physical_device_id,
                display_name: req.display_name,
                platform: req.platform,
                created_at: Utc::now(),
            })
        }

        async fn get_by_physical_id(
            &self,
            req: GetLocalDeviceByPhysicalIdRequest,
        ) -> ApiResult<GetLocalDeviceByPhysicalIdResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("get device failed".into()));
            }
            Ok(GetLocalDeviceByPhysicalIdResponse {
                id: Uuid::now_v7(),
                physical_device_id: req.physical_device_id,
                display_name: Some("Test Device".into()),
                platform: "macos".into(),
                created_at: Utc::now(),
                retired_at: None,
                replaced_by_device_id: None,
            })
        }

        async fn get_or_create(
            &self,
            req: GetOrCreateLocalDeviceRequest,
        ) -> ApiResult<GetOrCreateLocalDeviceResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("get_or_create failed".into()));
            }
            Ok(GetOrCreateLocalDeviceResponse {
                id: Uuid::now_v7(),
                physical_device_id: req.physical_device_id,
                display_name: req.display_name,
                platform: req.platform,
                created_at: Utc::now(),
                was_created: true,
                retired_at: None,
                replaced_by_device_id: None,
            })
        }

        async fn list_by_platform(
            &self,
            req: ListDevicesByPlatformRequest,
        ) -> ApiResult<ListDevicesByPlatformResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("list by platform failed".into()));
            }
            Ok(ListDevicesByPlatformResponse {
                devices: vec![DeviceSummary {
                    id: Uuid::now_v7(),
                    physical_device_id: "phys-1".into(),
                    display_name: Some("Device 1".into()),
                    platform: req.platform,
                    created_at: Utc::now(),
                    retired_at: None,
                    replaced_by_device_id: None,
                    last_backup_at: None,
                }],
            })
        }

        async fn list_all(&self) -> ApiResult<ListAllDevicesResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("list all devices failed".into()));
            }
            Ok(ListAllDevicesResponse { devices: vec![] })
        }

        async fn replace(
            &self,
            req: ReplaceLocalDeviceRequest,
        ) -> ApiResult<ReplaceLocalDeviceResponse> {
            if self.should_fail {
                return Err(ApiClientError::Api(api_types::error::ApiError::conflict(
                    "cooldown",
                )));
            }
            let now = Utc::now();
            Ok(ReplaceLocalDeviceResponse {
                device: GetOrCreateLocalDeviceResponse {
                    id: Uuid::now_v7(),
                    physical_device_id: req.physical_device_id,
                    display_name: req.display_name,
                    platform: req.platform,
                    created_at: now,
                    was_created: true,
                    retired_at: None,
                    replaced_by_device_id: None,
                },
                replaced_device_id: req.replaced_device_id,
                replaced_at: now,
            })
        }
    }

    struct MockRemoteStorageApi {
        should_fail: bool,
    }

    #[async_trait]
    impl RemoteStorageApiPort for MockRemoteStorageApi {
        async fn create(
            &self,
            _req: CreateRemoteStorageRequest,
        ) -> ApiResult<CreateRemoteStorageResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("create storage failed".into()));
            }
            Ok(CreateRemoteStorageResponse { id: Uuid::now_v7() })
        }

        async fn get_by_id(
            &self,
            _req: GetRemoteStorageRequest,
        ) -> ApiResult<GetRemoteStorageResponse> {
            unimplemented!()
        }

        async fn list(&self) -> ApiResult<ListRemoteStoragesResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("list storages failed".into()));
            }
            Ok(ListRemoteStoragesResponse {
                list: vec![RemoteStorageSummary {
                    id: Uuid::now_v7(),
                    name: "My S3".into(),
                    storage_type: RemoteStorageType::Aws,
                    status: RemoteStorageStatus::Active,
                    created_at: Utc::now(),
                }],
            })
        }

        async fn update_status(
            &self,
            _req: UpdateRemoteStorageStatusRequest,
        ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
            unimplemented!()
        }

        async fn reauth(
            &self,
            _req: ReauthRemoteStorageRequest,
        ) -> ApiResult<ReauthRemoteStorageResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("reauth failed".into()));
            }
            Ok(ReauthRemoteStorageResponse { success: true })
        }
    }

    struct MockBackupConfigApi {
        should_fail: bool,
    }

    fn dummy_encrypted_data() -> Base64EncryptedData {
        Base64EncryptedData {
            nonce: "test-nonce".into(),
            ciphertext: "test-ciphertext".into(),
            algorithm: EncryptionAlgorithm::Aes256Gcm,
        }
    }

    #[async_trait]
    impl BackupConfigApiPort for MockBackupConfigApi {
        async fn create(
            &self,
            _req: CreateBackupConfigRequest,
        ) -> ApiResult<CreateBackupConfigResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("create config failed".into()));
            }
            Ok(CreateBackupConfigResponse { id: Uuid::now_v7() })
        }

        async fn list_with_remote_storage(
            &self,
            _req: ListBackupConfigWithRemoteStorageRequest,
        ) -> ApiResult<ListBackupConfigWithRemoteStorageResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("list configs failed".into()));
            }
            Ok(ListBackupConfigWithRemoteStorageResponse {
                list: vec![BackupConfigWithRemoteStorage {
                    storage_id: Uuid::now_v7(),
                    encrypted_source_dir: vec![1, 2, 3],
                    source_dir_nonce: vec![4, 5, 6],
                    config_id: Uuid::now_v7(),
                    display_name: "Test Config".into(),
                    storage_type: RemoteStorageType::Aws,
                    config: dummy_encrypted_data(),
                    local_device_id: Some(Uuid::now_v7()),
                    physical_device_id: Some("phys-1".into()),
                    is_active: true,
                    cleanup_type: Default::default(),
                    encrypted_exclusion_config: None,
                    exclusion_config_nonce: None,
                }],
            })
        }

        async fn get_by_id(
            &self,
            _req: GetBackupConfigRequest,
        ) -> ApiResult<GetBackupConfigResponse> {
            unimplemented!()
        }

        async fn list_all(&self) -> ApiResult<ListAllBackupConfigsResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("list all configs failed".into()));
            }
            Ok(ListAllBackupConfigsResponse { list: vec![] })
        }

        async fn toggle_active(
            &self,
            req: ToggleBackupConfigRequest,
        ) -> ApiResult<ToggleBackupConfigResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl("toggle failed".into()));
            }
            Ok(ToggleBackupConfigResponse {
                id: req.id,
                is_active: req.is_active,
            })
        }

        async fn rename(
            &self,
            _req: RenameBackupConfigRequest,
        ) -> ApiResult<RenameBackupConfigResponse> {
            unimplemented!()
        }

        async fn update_cleanup_type(
            &self,
            req: UpdateCleanupTypeRequest,
        ) -> ApiResult<UpdateCleanupTypeResponse> {
            if self.should_fail {
                return Err(ApiClientError::InvalidUrl(
                    "update cleanup type failed".into(),
                ));
            }
            Ok(UpdateCleanupTypeResponse {
                id: req.id,
                cleanup_type: req.cleanup_type,
            })
        }

        async fn update_exclusion_config(
            &self,
            _req: UpdateExclusionConfigRequest,
        ) -> ApiResult<UpdateExclusionConfigResponse> {
            unimplemented!()
        }
    }

    // --- Mock environment ---

    struct MockConfigEnv {
        device_api: MockLocalDeviceApi,
        storage_api: MockRemoteStorageApi,
        config_api: MockBackupConfigApi,
    }

    impl MockConfigEnv {
        fn new() -> Self {
            Self {
                device_api: MockLocalDeviceApi { should_fail: false },
                storage_api: MockRemoteStorageApi { should_fail: false },
                config_api: MockBackupConfigApi { should_fail: false },
            }
        }

        fn with_device_failure() -> Self {
            Self {
                device_api: MockLocalDeviceApi { should_fail: true },
                storage_api: MockRemoteStorageApi { should_fail: false },
                config_api: MockBackupConfigApi { should_fail: false },
            }
        }

        fn with_storage_failure() -> Self {
            Self {
                device_api: MockLocalDeviceApi { should_fail: false },
                storage_api: MockRemoteStorageApi { should_fail: true },
                config_api: MockBackupConfigApi { should_fail: false },
            }
        }

        fn with_config_failure() -> Self {
            Self {
                device_api: MockLocalDeviceApi { should_fail: false },
                storage_api: MockRemoteStorageApi { should_fail: false },
                config_api: MockBackupConfigApi { should_fail: true },
            }
        }
    }

    impl ConfigEnv for MockConfigEnv {
        type LocalDeviceApi = MockLocalDeviceApi;
        type RemoteStorageApi = MockRemoteStorageApi;
        type BackupConfigApi = MockBackupConfigApi;

        fn local_device_api(&self) -> &Self::LocalDeviceApi {
            &self.device_api
        }
        fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
            &self.storage_api
        }
        fn backup_config_api(&self) -> &Self::BackupConfigApi {
            &self.config_api
        }
    }

    // --- Tests: register_local_device ---

    #[tokio::test]
    async fn test_register_local_device_success() {
        let env = MockConfigEnv::new();
        let req = CreateLocalDeviceRequest {
            physical_device_id: "phys-123".into(),
            display_name: Some("My Mac".into()),
            platform: "macos".into(),
        };
        let result = register_local_device(&env, req).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert_eq!(resp.physical_device_id, "phys-123");
        assert_eq!(resp.display_name, Some("My Mac".into()));
        assert_eq!(resp.platform, "macos");
    }

    #[tokio::test]
    async fn test_register_local_device_failure() {
        let env = MockConfigEnv::with_device_failure();
        let req = CreateLocalDeviceRequest {
            physical_device_id: "phys-123".into(),
            display_name: None,
            platform: "macos".into(),
        };
        let result = register_local_device(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: register_remote_storage ---

    #[tokio::test]
    async fn test_register_remote_storage_success() {
        let env = MockConfigEnv::new();
        let req = CreateRemoteStorageRequest {
            name: "Test S3".into(),
            storage_type: RemoteStorageType::Aws,
            config: dummy_encrypted_data(),
        };
        let result = register_remote_storage(&env, req).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_register_remote_storage_failure() {
        let env = MockConfigEnv::with_storage_failure();
        let req = CreateRemoteStorageRequest {
            name: "Test S3".into(),
            storage_type: RemoteStorageType::Aws,
            config: dummy_encrypted_data(),
        };
        let result = register_remote_storage(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: create_backup_config ---

    #[tokio::test]
    async fn test_create_backup_config_success() {
        let env = MockConfigEnv::new();
        let req = CreateBackupConfigRequest {
            storage_id: Uuid::now_v7(),
            display_name: "Daily Backup".into(),
            local_device_id: Uuid::now_v7(),
            encrypted_source_dir: vec![1, 2, 3],
            source_dir_nonce: vec![4, 5, 6],
            source_dir_blind_index: vec![7, 8, 9],
            cleanup_type: Default::default(),
            encrypted_exclusion_config: None,
            exclusion_config_nonce: None,
        };
        let result = create_backup_config(&env, req).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_backup_config_failure() {
        let env = MockConfigEnv::with_config_failure();
        let req = CreateBackupConfigRequest {
            storage_id: Uuid::now_v7(),
            display_name: "Daily Backup".into(),
            local_device_id: Uuid::now_v7(),
            encrypted_source_dir: vec![1, 2, 3],
            source_dir_nonce: vec![4, 5, 6],
            source_dir_blind_index: vec![7, 8, 9],
            cleanup_type: Default::default(),
            encrypted_exclusion_config: None,
            exclusion_config_nonce: None,
        };
        let result = create_backup_config(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: cleanup days validation ---

    /// The core wrapper accepts the inclusive bounds 1 and 3650 and rejects 0 and
    /// 3651 with a Validation error whose message is shown to the user as-is.
    #[test]
    fn test_validate_cleanup_days_bounds() {
        assert!(validate_cleanup_days(1).is_ok());
        assert!(validate_cleanup_days(3650).is_ok());
        for bad in [0u16, 3651] {
            match validate_cleanup_days(bad) {
                Err(AppError::Validation { message, .. }) => {
                    assert_eq!(message, "Delete-after days must be between 1 and 3650");
                }
                other => panic!("expected Validation error for {bad}, got {other:?}"),
            }
        }
    }

    /// With cleanup disabled there is no day count, so nothing to reject.
    #[test]
    fn test_validate_cleanup_type_no_cleanup_is_always_ok() {
        assert!(validate_cleanup_type(&CleanupType::NoCleanup).is_ok());
        assert!(validate_cleanup_type(&CleanupType::DaysAfterLastBackup(7)).is_ok());
        assert!(validate_cleanup_type(&CleanupType::DaysAfterLastBackup(0)).is_err());
    }

    /// An invalid cleanup value on create is rejected before the API is called.
    /// The env's API is set to fail, so getting a Validation error (not the API's
    /// Internal error) proves the request never left the device.
    #[tokio::test]
    async fn test_create_backup_config_rejects_invalid_cleanup_days_before_api() {
        let env = MockConfigEnv::with_config_failure();
        let req = CreateBackupConfigRequest {
            storage_id: Uuid::now_v7(),
            display_name: "Daily Backup".into(),
            local_device_id: Uuid::now_v7(),
            encrypted_source_dir: vec![1, 2, 3],
            source_dir_nonce: vec![4, 5, 6],
            source_dir_blind_index: vec![7, 8, 9],
            cleanup_type: CleanupType::DaysAfterLastBackup(0),
            encrypted_exclusion_config: None,
            exclusion_config_nonce: None,
        };
        let result = create_backup_config(&env, req).await;
        assert!(matches!(result, Err(AppError::Validation { .. })));
    }

    /// Same as above for updating the cleanup setting: 3651 days is rejected
    /// locally, and a valid value still goes through to the API.
    #[tokio::test]
    async fn test_update_cleanup_type_validates_days() {
        let failing = MockConfigEnv::with_config_failure();
        let bad = UpdateCleanupTypeRequest {
            id: Uuid::now_v7(),
            cleanup_type: CleanupType::DaysAfterLastBackup(3651),
        };
        assert!(matches!(
            update_cleanup_type(&failing, bad).await,
            Err(AppError::Validation { .. })
        ));

        let env = MockConfigEnv::new();
        let good = UpdateCleanupTypeRequest {
            id: Uuid::now_v7(),
            cleanup_type: CleanupType::DaysAfterLastBackup(3650),
        };
        let response = update_cleanup_type(&env, good).await;
        assert!(response.is_ok(), "valid value must reach the API");
    }

    // --- Tests: get_local_device ---

    #[tokio::test]
    async fn test_get_local_device_success() {
        let env = MockConfigEnv::new();
        let result = get_local_device(&env, "phys-abc".into()).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert_eq!(resp.physical_device_id, "phys-abc");
    }

    #[tokio::test]
    async fn test_get_local_device_failure() {
        let env = MockConfigEnv::with_device_failure();
        let result = get_local_device(&env, "phys-abc".into()).await;
        assert!(result.is_err());
    }

    // --- Tests: get_or_create_local_device ---

    #[tokio::test]
    async fn test_get_or_create_local_device_success() {
        let env = MockConfigEnv::new();
        let req = GetOrCreateLocalDeviceRequest {
            physical_device_id: "phys-new".into(),
            display_name: Some("New Device".into()),
            platform: "ios".into(),
        };
        let result = get_or_create_local_device(&env, req).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert!(resp.was_created);
        assert_eq!(resp.platform, "ios");
    }

    #[tokio::test]
    async fn test_get_or_create_local_device_failure() {
        let env = MockConfigEnv::with_device_failure();
        let req = GetOrCreateLocalDeviceRequest {
            physical_device_id: "phys-new".into(),
            display_name: None,
            platform: "ios".into(),
        };
        let result = get_or_create_local_device(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: list_remote_storages ---

    #[tokio::test]
    async fn test_list_remote_storages_success() {
        let env = MockConfigEnv::new();
        let result = list_remote_storages(&env).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().list.len(), 1);
    }

    #[tokio::test]
    async fn test_list_remote_storages_failure() {
        let env = MockConfigEnv::with_storage_failure();
        let result = list_remote_storages(&env).await;
        assert!(result.is_err());
    }

    // --- Tests: list_backup_configs ---

    #[tokio::test]
    async fn test_list_backup_configs_success() {
        let env = MockConfigEnv::new();
        let result = list_backup_configs(&env, "phys-1".into()).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().list.len(), 1);
    }

    #[tokio::test]
    async fn test_list_backup_configs_failure() {
        let env = MockConfigEnv::with_config_failure();
        let result = list_backup_configs(&env, "phys-1".into()).await;
        assert!(result.is_err());
    }

    // --- Tests: list_all_backup_configs ---

    #[tokio::test]
    async fn test_list_all_backup_configs_success() {
        let env = MockConfigEnv::new();
        let result = list_all_backup_configs(&env).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_list_all_backup_configs_failure() {
        let env = MockConfigEnv::with_config_failure();
        let result = list_all_backup_configs(&env).await;
        assert!(result.is_err());
    }

    // --- Tests: list_devices_by_platform ---

    #[tokio::test]
    async fn test_list_devices_by_platform_success() {
        let env = MockConfigEnv::new();
        let req = ListDevicesByPlatformRequest {
            platform: "android".into(),
        };
        let result = list_devices_by_platform(&env, req).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert_eq!(resp.devices.len(), 1);
        assert_eq!(resp.devices[0].platform, "android");
    }

    #[tokio::test]
    async fn test_list_devices_by_platform_failure() {
        let env = MockConfigEnv::with_device_failure();
        let req = ListDevicesByPlatformRequest {
            platform: "android".into(),
        };
        let result = list_devices_by_platform(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: list_all_devices ---

    #[tokio::test]
    async fn test_list_all_devices_success() {
        let env = MockConfigEnv::new();
        let result = list_all_devices(&env).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_list_all_devices_failure() {
        let env = MockConfigEnv::with_device_failure();
        let result = list_all_devices(&env).await;
        assert!(result.is_err());
    }

    // --- Tests: toggle_backup_config ---

    #[tokio::test]
    async fn test_toggle_backup_config_success() {
        let env = MockConfigEnv::new();
        let config_id = Uuid::now_v7();
        let req = ToggleBackupConfigRequest {
            id: config_id,
            is_active: false,
        };
        let result = toggle_backup_config(&env, req).await;
        assert!(result.is_ok());
        let resp = result.unwrap();
        assert_eq!(resp.id, config_id);
        assert!(!resp.is_active);
    }

    #[tokio::test]
    async fn test_toggle_backup_config_failure() {
        let env = MockConfigEnv::with_config_failure();
        let req = ToggleBackupConfigRequest {
            id: Uuid::now_v7(),
            is_active: true,
        };
        let result = toggle_backup_config(&env, req).await;
        assert!(result.is_err());
    }

    // --- Tests: replace_local_device ---

    /// The replace call returns the new device and the id of the computer it replaced.
    #[tokio::test]
    async fn test_replace_local_device_success() {
        let env = MockConfigEnv::new();
        let old = Uuid::now_v7();
        let resp = replace_local_device(
            &env,
            ReplaceLocalDeviceRequest {
                replaced_device_id: old,
                physical_device_id: "new-machine".into(),
                display_name: Some("New Mac".into()),
                platform: "macos".into(),
            },
        )
        .await
        .expect("replace should succeed");
        assert_eq!(resp.replaced_device_id, old);
        assert_eq!(resp.device.physical_device_id, "new-machine");
    }

    /// A server 409 (e.g. the 30-day cooldown) reaches the UI as `AppError::Conflict`
    /// with the server's message, so it can be shown as is.
    #[tokio::test]
    async fn test_replace_local_device_conflict_is_typed() {
        let env = MockConfigEnv::with_device_failure();
        let err = replace_local_device(
            &env,
            ReplaceLocalDeviceRequest {
                replaced_device_id: Uuid::now_v7(),
                physical_device_id: "new-machine".into(),
                display_name: None,
                platform: "macos".into(),
            },
        )
        .await
        .expect_err("mock returns a conflict");
        assert!(matches!(err, AppError::Conflict { ref message, .. } if message == "cooldown"));
    }

    // --- Tests: decide_device_step ---
    //
    // The desktop app calls this after unlock with: this machine's device row (looked
    // up by machine_uid), every device on the account, and the plan limits. The table
    // below is every branch the UI can end up in.

    /// Builds a device row for this machine, active or retired.
    fn this_machine(retired: bool) -> GetLocalDeviceByPhysicalIdResponse {
        GetLocalDeviceByPhysicalIdResponse {
            id: Uuid::now_v7(),
            physical_device_id: "this-machine".into(),
            display_name: Some("This Mac".into()),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: retired.then(Utc::now),
            replaced_by_device_id: retired.then(Uuid::now_v7),
        }
    }

    /// Builds an account device summary (another computer), active or retired.
    fn other_device(name: &str, retired: bool) -> DeviceSummary {
        DeviceSummary {
            id: Uuid::now_v7(),
            physical_device_id: format!("{name}-uid"),
            display_name: Some(name.into()),
            platform: "macos".into(),
            created_at: Utc::now(),
            retired_at: retired.then(Utc::now),
            replaced_by_device_id: retired.then(Uuid::now_v7),
            last_backup_at: None,
        }
    }

    /// Capabilities with the given device cap (`None` = unlimited).
    fn limits(max_devices: Option<u32>) -> Capabilities {
        Capabilities {
            max_devices,
            ..Capabilities::unlimited()
        }
    }

    /// Known, active machine: carry on, whatever the limit says.
    #[test]
    fn decide_known_active_machine_proceeds() {
        let me = this_machine(false);
        let step = decide_device_step(
            Some(me.clone()),
            &[other_device("Old", false)],
            &limits(Some(1)),
        );
        assert_eq!(step, DeviceStep::Proceed { device: me });
    }

    /// Known but retired machine: restore-only, and the UI is told who replaced it.
    /// The replacement is found in the account's device list by id.
    #[test]
    fn decide_known_retired_machine_is_retired() {
        let me = this_machine(true);
        let mut new_machine = other_device("New", false);
        new_machine.id = me
            .replaced_by_device_id
            .expect("retired row has a successor");
        let step = decide_device_step(
            Some(me.clone()),
            &[other_device("Other", false), new_machine.clone()],
            &limits(Some(1)),
        );
        assert_eq!(
            step,
            DeviceStep::Retired {
                device: me,
                replaced_by: Some(new_machine)
            }
        );
    }

    /// Retired machine whose replacement is no longer in the list (or the server sent
    /// no successor id): still Retired, just without a name to show.
    #[test]
    fn decide_retired_machine_without_known_successor() {
        let me = this_machine(true);
        let step = decide_device_step(Some(me.clone()), &[], &limits(None));
        assert_eq!(
            step,
            DeviceStep::Retired {
                device: me,
                replaced_by: None
            }
        );
    }

    /// Unknown machine on an empty account: just register it.
    #[test]
    fn decide_unknown_machine_on_empty_account_registers() {
        assert_eq!(
            decide_device_step(None, &[], &limits(Some(1))),
            DeviceStep::RegisterNew
        );
    }

    /// Unknown machine, room for one more (Plus: 3 devices, 1 used): the user picks
    /// "extra computer" or "replaces X".
    #[test]
    fn decide_unknown_machine_with_room_offers_choice() {
        let old = other_device("Old", false);
        let step = decide_device_step(None, std::slice::from_ref(&old), &limits(Some(3)));
        assert_eq!(
            step,
            DeviceStep::ChooseNewOrReplace {
                replaceable: vec![old]
            }
        );
    }

    /// Unknown machine, plan full (Free: 1 device, 1 used): must replace to back up.
    #[test]
    fn decide_unknown_machine_when_full_must_replace() {
        let old = other_device("Old", false);
        let step = decide_device_step(None, std::slice::from_ref(&old), &limits(Some(1)));
        assert_eq!(
            step,
            DeviceStep::MustReplace {
                replaceable: vec![old]
            }
        );
    }

    /// Retired devices neither count towards the limit nor are offered for
    /// replacement: one retired + one active on Free is still "full", and only the
    /// active one is replaceable.
    #[test]
    fn decide_ignores_retired_devices() {
        let retired = other_device("Older", true);
        let active = other_device("Old", false);
        let step = decide_device_step(None, &[retired.clone(), active.clone()], &limits(Some(1)));
        assert_eq!(
            step,
            DeviceStep::MustReplace {
                replaceable: vec![active]
            }
        );
        // Only retired devices left: nothing to replace, register normally.
        assert_eq!(
            decide_device_step(None, &[retired], &limits(Some(1))),
            DeviceStep::RegisterNew
        );
    }

    /// Self-hosted / unlimited plan: never forced to replace, always a choice.
    #[test]
    fn decide_unlimited_plan_never_forces_replace() {
        let devices: Vec<DeviceSummary> = (0..10)
            .map(|i| other_device(&format!("D{i}"), false))
            .collect();
        let step = decide_device_step(None, &devices, &limits(None));
        assert!(
            matches!(step, DeviceStep::ChooseNewOrReplace { replaceable } if replaceable.len() == 10)
        );
    }

    // --- Tests: resolve_device_step ---
    //
    // The desktop app (machine id) and the phone app (stored id or none) both call
    // this after unlock. These tests pin the order of the server calls and, above
    // all, that a failed lookup never turns into "unknown device".

    /// What the scripted lookup answers for this device's physical id.
    #[derive(Clone)]
    enum Lookup {
        Found(GetLocalDeviceByPhysicalIdResponse),
        NotFound,
        /// Any failure other than "not found" (server down, 500, signed out).
        Fails,
    }

    /// Device API that answers the lookup and the account's device list from a
    /// script and counts the calls, so a test can prove which calls were made.
    struct ScriptedDeviceApi {
        lookup: Lookup,
        devices: Vec<DeviceSummary>,
        lookups: std::sync::atomic::AtomicUsize,
        list_calls: std::sync::atomic::AtomicUsize,
    }

    impl ScriptedDeviceApi {
        fn new(lookup: Lookup, devices: Vec<DeviceSummary>) -> Self {
            Self {
                lookup,
                devices,
                lookups: Default::default(),
                list_calls: Default::default(),
            }
        }
        fn lookups(&self) -> usize {
            self.lookups.load(std::sync::atomic::Ordering::SeqCst)
        }
        fn list_calls(&self) -> usize {
            self.list_calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl LocalDeviceApiPort for ScriptedDeviceApi {
        async fn create(
            &self,
            _: CreateLocalDeviceRequest,
        ) -> ApiResult<CreateLocalDeviceResponse> {
            unimplemented!("resolve_device_step never registers")
        }
        async fn get_by_physical_id(
            &self,
            _: GetLocalDeviceByPhysicalIdRequest,
        ) -> ApiResult<GetLocalDeviceByPhysicalIdResponse> {
            self.lookups
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match &self.lookup {
                Lookup::Found(device) => Ok(device.clone()),
                Lookup::NotFound => {
                    Err(ApiClientError::Api(api_types::error::ApiError::NotFound {
                        resource: "device".into(),
                    }))
                }
                Lookup::Fails => Err(ApiClientError::Api(api_types::error::ApiError::Internal)),
            }
        }
        async fn get_or_create(
            &self,
            _: GetOrCreateLocalDeviceRequest,
        ) -> ApiResult<GetOrCreateLocalDeviceResponse> {
            unimplemented!("resolve_device_step never registers")
        }
        async fn list_by_platform(
            &self,
            _: ListDevicesByPlatformRequest,
        ) -> ApiResult<ListDevicesByPlatformResponse> {
            unimplemented!("resolve_device_step never queries by platform")
        }
        async fn list_all(&self) -> ApiResult<ListAllDevicesResponse> {
            self.list_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(ListAllDevicesResponse {
                devices: self.devices.clone(),
            })
        }
        async fn replace(
            &self,
            _: ReplaceLocalDeviceRequest,
        ) -> ApiResult<ReplaceLocalDeviceResponse> {
            unimplemented!("resolve_device_step never replaces")
        }
    }

    /// Capabilities API with a fixed device cap that counts its calls.
    struct ScriptedCapabilities {
        max_devices: Option<u32>,
        calls: std::sync::atomic::AtomicUsize,
    }

    impl ScriptedCapabilities {
        fn new(max_devices: Option<u32>) -> Self {
            Self {
                max_devices,
                calls: Default::default(),
            }
        }
        fn calls(&self) -> usize {
            self.calls.load(std::sync::atomic::Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl CapabilitiesApiPort for ScriptedCapabilities {
        async fn get_capabilities(
            &self,
        ) -> ApiResult<api_types::capabilities::CapabilitiesResponse> {
            self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(api_types::capabilities::CapabilitiesResponse {
                capabilities: limits(self.max_devices),
                plan: None,
            })
        }
    }

    /// ConfigEnv around the scripted device API (storage and config APIs unused).
    struct ScriptedEnv {
        device_api: ScriptedDeviceApi,
        storage_api: MockRemoteStorageApi,
        config_api: MockBackupConfigApi,
    }

    impl ScriptedEnv {
        fn new(lookup: Lookup, devices: Vec<DeviceSummary>) -> Self {
            Self {
                device_api: ScriptedDeviceApi::new(lookup, devices),
                storage_api: MockRemoteStorageApi { should_fail: false },
                config_api: MockBackupConfigApi { should_fail: false },
            }
        }
    }

    impl ConfigEnv for ScriptedEnv {
        type LocalDeviceApi = ScriptedDeviceApi;
        type RemoteStorageApi = MockRemoteStorageApi;
        type BackupConfigApi = MockBackupConfigApi;

        fn local_device_api(&self) -> &Self::LocalDeviceApi {
            &self.device_api
        }
        fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
            &self.storage_api
        }
        fn backup_config_api(&self) -> &Self::BackupConfigApi {
            &self.config_api
        }
    }

    /// A lookup that fails for a reason other than "not found" (here a server
    /// error; a network error takes the same branch) is returned as the error. It
    /// must not fall through to listing devices, which is where a register or an
    /// adoption could start.
    #[tokio::test]
    async fn resolve_lookup_error_is_returned_and_lists_nothing() {
        let env = ScriptedEnv::new(Lookup::Fails, vec![other_device("Pixel", false)]);
        let caps = ScriptedCapabilities::new(Some(3));

        let result = resolve_device_step(&env, &caps, Some("stored-id".into())).await;

        assert!(matches!(result, Err(AppError::Internal { .. })));
        assert_eq!(env.device_api.lookups(), 1);
        assert_eq!(env.device_api.list_calls(), 0, "no fall-through to list");
        assert_eq!(caps.calls(), 0);
    }

    /// A known, active device needs only the lookup (desktop: no change for
    /// existing users; phone: the stored id is this phone).
    #[tokio::test]
    async fn resolve_known_active_device_proceeds_with_one_call() {
        let me = this_machine(false);
        let env = ScriptedEnv::new(Lookup::Found(me.clone()), vec![]);
        let caps = ScriptedCapabilities::new(Some(1));

        let step = resolve_device_step(&env, &caps, Some("this-machine".into()))
            .await
            .expect("resolves");

        assert_eq!(step, DeviceStep::Proceed { device: me });
        assert_eq!(env.device_api.list_calls(), 0);
        assert_eq!(caps.calls(), 0);
    }

    /// A stored id whose device was replaced resolves to `Retired`, so the caller
    /// can switch to restore-only before anything else starts.
    #[tokio::test]
    async fn resolve_retired_device_is_reported_as_retired() {
        let me = this_machine(true);
        let env = ScriptedEnv::new(Lookup::Found(me.clone()), vec![other_device("New", false)]);
        let caps = ScriptedCapabilities::new(Some(1));

        let step = resolve_device_step(&env, &caps, Some("this-machine".into()))
            .await
            .expect("resolves");

        assert!(matches!(step, DeviceStep::Retired { device, .. } if device == me));
    }

    /// The id is not on this account (deleted, or another account's id): the user
    /// must choose, exactly as for a device that never had an id.
    #[tokio::test]
    async fn resolve_unknown_id_asks_the_user() {
        let old = other_device("Old phone", false);
        let env = ScriptedEnv::new(Lookup::NotFound, vec![old.clone()]);
        let caps = ScriptedCapabilities::new(Some(3));

        let step = resolve_device_step(&env, &caps, Some("stale-id".into()))
            .await
            .expect("resolves");

        assert_eq!(
            step,
            DeviceStep::ChooseNewOrReplace {
                replaceable: vec![old]
            }
        );
        assert_eq!(env.device_api.list_calls(), 1);
        assert_eq!(caps.calls(), 1);
    }

    /// A phone without a stored id skips the lookup entirely and never resolves to
    /// an existing device by itself: at the limit it must replace (or pick, in the
    /// UI), with room it must choose, with nothing on the account it registers new.
    #[tokio::test]
    async fn resolve_without_id_never_picks_a_device() {
        let other = other_device("Pixel", false);

        let env = ScriptedEnv::new(Lookup::Fails, vec![other.clone()]);
        let caps = ScriptedCapabilities::new(Some(1));
        let step = resolve_device_step(&env, &caps, None)
            .await
            .expect("resolves");
        assert_eq!(env.device_api.lookups(), 0, "no id, no lookup");
        assert_eq!(
            step,
            DeviceStep::MustReplace {
                replaceable: vec![other.clone()]
            }
        );

        let env = ScriptedEnv::new(Lookup::Fails, vec![other.clone()]);
        let step = resolve_device_step(&env, &ScriptedCapabilities::new(None), None)
            .await
            .expect("resolves");
        assert!(matches!(step, DeviceStep::ChooseNewOrReplace { .. }));

        let env = ScriptedEnv::new(Lookup::Fails, vec![]);
        let step = resolve_device_step(&env, &ScriptedCapabilities::new(Some(1)), None)
            .await
            .expect("resolves");
        assert_eq!(step, DeviceStep::RegisterNew);
    }

    // --- Tests: S3 reconnect (new keys, same bucket) ---

    /// Stored S3 config used by the reconnect tests.
    fn stored_s3() -> RemoteStorageConfig {
        RemoteStorageConfig::Aws(S3Credentials {
            access_key: "OLDKEY".into(),
            secret: "old-secret".into(),
            region: "eu-west-1".into(),
            bucket: "my-backups".into(),
        })
    }

    /// Reconnecting swaps only the keys: bucket and region come from the stored
    /// config, so the record keeps pointing at the same data.
    #[test]
    fn rekey_s3_keeps_bucket_and_region() {
        let creds = rekey_s3_credentials(stored_s3(), "NEWKEY", "new-secret").expect("rekey");
        assert_eq!(creds.access_key, "NEWKEY");
        assert_eq!(creds.secret, "new-secret");
        assert_eq!(creds.region, "eu-west-1");
        assert_eq!(creds.bucket, "my-backups");
    }

    /// Pasted keys often carry whitespace or a newline; trim before saving.
    #[test]
    fn rekey_s3_trims_pasted_keys() {
        let creds =
            rekey_s3_credentials(stored_s3(), "  NEWKEY\n", "\tnew-secret ").expect("rekey");
        assert_eq!(creds.access_key, "NEWKEY");
        assert_eq!(creds.secret, "new-secret");
    }

    /// Blank keys are rejected before any connection test runs.
    #[test]
    fn rekey_s3_rejects_blank_keys() {
        let err = rekey_s3_credentials(stored_s3(), "  ", "secret").unwrap_err();
        assert!(matches!(err, AppError::Validation { .. }));
        let err = rekey_s3_credentials(stored_s3(), "KEY", "").unwrap_err();
        assert!(matches!(err, AppError::Validation { .. }));
    }

    /// A non-S3 storage can't be "reconnected" with S3 keys: that would replace
    /// its config with one for a different backend.
    #[test]
    fn rekey_s3_rejects_non_s3_storage() {
        let local = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: "/mnt/backup".into(),
        });
        let err = rekey_s3_credentials(local, "KEY", "secret").unwrap_err();
        assert!(matches!(err, AppError::Validation { .. }));
    }

    /// The reconnect call forwards to the server's reauth endpoint.
    #[tokio::test]
    async fn reconnect_remote_storage_calls_reauth() {
        let env = MockConfigEnv::new();
        let response = reconnect_remote_storage(
            &env,
            ReauthRemoteStorageRequest {
                id: Uuid::now_v7(),
                config: dummy_encrypted_data(),
            },
        )
        .await
        .expect("reconnect");
        assert!(response.success);
    }

    /// A server failure is surfaced, not swallowed: the user must not be told the
    /// keys were saved when they were not.
    #[tokio::test]
    async fn reconnect_remote_storage_surfaces_server_error() {
        let env = MockConfigEnv::with_storage_failure();
        let result = reconnect_remote_storage(
            &env,
            ReauthRemoteStorageRequest {
                id: Uuid::now_v7(),
                config: dummy_encrypted_data(),
            },
        )
        .await;
        assert!(result.is_err());
    }
}
