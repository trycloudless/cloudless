use crate::core::{
    CoreResult,
    backup_config::env::BackupConfigEnv,
    capabilities::{application::limit_reached, env::CapabilityEnv},
    ports::{BackupConfigRepo, CreateBackupConfigOutcome, capabilities::CapabilityProvider},
};
use api_types::{
    backup_config::{
        CreateBackupConfigRequest, CreateBackupConfigResponse, GetBackupConfigResponse,
        ListAllBackupConfigsResponse, ListBackupConfigWithRemoteStorageResponse,
        RenameBackupConfigRequest, RenameBackupConfigResponse, ToggleBackupConfigRequest,
        ToggleBackupConfigResponse, UpdateCleanupTypeRequest, UpdateCleanupTypeResponse,
        UpdateExclusionConfigRequest, UpdateExclusionConfigResponse,
    },
    capabilities::LimitKind,
};
use uuid::Uuid;

/// Creates a backup config (a folder to back up), honouring the account's
/// `max_backup_configs` capability. The repo checks the limit and inserts
/// atomically; over the limit the caller gets `LimitReached { MaxBackupConfigs }`
/// (HTTP 409). Folders of a replaced computer don't count.
pub async fn create<E: BackupConfigEnv + CapabilityEnv>(
    env: E,
    user_id: Uuid,
    payload: CreateBackupConfigRequest,
) -> CoreResult<CreateBackupConfigResponse> {
    let ent = env.capabilities().resolve(user_id).await?;
    match env
        .backup_config_repo()
        .create(user_id, payload, ent.capabilities.max_backup_configs)
        .await?
    {
        CreateBackupConfigOutcome::Created(created) => Ok(created),
        CreateBackupConfigOutcome::LimitReached => Err(limit_reached(
            env.capabilities(),
            &ent,
            LimitKind::MaxBackupConfigs,
        )),
    }
}

pub async fn get_by_id<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    id: Uuid,
) -> CoreResult<GetBackupConfigResponse> {
    let config = env.backup_config_repo().get_by_id(user_id, id).await?;
    Ok(GetBackupConfigResponse { config })
}

pub async fn list_config_with_storage<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    physical_device_id: String,
) -> CoreResult<ListBackupConfigWithRemoteStorageResponse> {
    let list = env
        .backup_config_repo()
        .list_config_with_storage(user_id, &physical_device_id)
        .await?;
    Ok(ListBackupConfigWithRemoteStorageResponse { list })
}

pub async fn list_all<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
) -> CoreResult<ListAllBackupConfigsResponse> {
    let list = env.backup_config_repo().list_all_for_user(user_id).await?;
    Ok(ListAllBackupConfigsResponse { list })
}

pub async fn set_active<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    payload: ToggleBackupConfigRequest,
) -> CoreResult<ToggleBackupConfigResponse> {
    env.backup_config_repo()
        .set_active(user_id, payload.id, payload.is_active)
        .await
}

pub async fn rename<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    payload: RenameBackupConfigRequest,
) -> CoreResult<RenameBackupConfigResponse> {
    env.backup_config_repo()
        .rename(user_id, payload.id, payload.display_name)
        .await
}

pub async fn update_cleanup_type<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    payload: UpdateCleanupTypeRequest,
) -> CoreResult<UpdateCleanupTypeResponse> {
    env.backup_config_repo()
        .update_cleanup_type(user_id, payload.id, payload.cleanup_type)
        .await
}

pub async fn update_exclusion_config<E: BackupConfigEnv>(
    env: E,
    user_id: Uuid,
    payload: UpdateExclusionConfigRequest,
) -> CoreResult<UpdateExclusionConfigResponse> {
    env.backup_config_repo()
        .update_exclusion_config(
            user_id,
            payload.id,
            payload.encrypted_exclusion_config,
            payload.exclusion_config_nonce,
        )
        .await
}

#[cfg(test)]
mod tests {
    //! Folder creation against a mock repo; limits come from `FixedCapabilities`.

    use super::*;
    use crate::core::CoreError;
    use crate::infra::capabilities::FixedCapabilities;
    use api_types::{
        backup_config::{BackupConfig, BackupConfigWithRemoteStorage, CleanupType},
        capabilities::Capabilities,
    };
    use async_trait::async_trait;

    // ---------------------------------------------------------------------------
    // Mock repos
    // ---------------------------------------------------------------------------

    struct MockBackupConfigRepo {
        config_count: u32,
        fail_ownership: bool,
    }

    #[async_trait]
    impl BackupConfigRepo for MockBackupConfigRepo {
        async fn create(
            &self,
            _user_id: Uuid,
            _config: CreateBackupConfigRequest,
            max_backup_configs: Option<u32>,
        ) -> CoreResult<CreateBackupConfigOutcome> {
            if self.fail_ownership {
                return Err(CoreError::forbidden(
                    "one or more referenced resources do not belong to this account",
                ));
            }
            // Mirrors the real count-then-insert against `config_count`.
            if max_backup_configs.is_some_and(|max| self.config_count >= max) {
                return Ok(CreateBackupConfigOutcome::LimitReached);
            }
            Ok(CreateBackupConfigOutcome::Created(
                CreateBackupConfigResponse { id: Uuid::now_v7() },
            ))
        }

        async fn get_by_id(&self, _user_id: Uuid, _id: Uuid) -> CoreResult<BackupConfig> {
            unimplemented!()
        }

        async fn list_config_with_storage(
            &self,
            _user_id: Uuid,
            _physical_device_id: &str,
        ) -> CoreResult<Vec<BackupConfigWithRemoteStorage>> {
            unimplemented!()
        }

        async fn list_all_for_user(
            &self,
            _user_id: Uuid,
        ) -> CoreResult<Vec<BackupConfigWithRemoteStorage>> {
            unimplemented!()
        }

        async fn set_active(
            &self,
            _user_id: Uuid,
            _id: Uuid,
            _is_active: bool,
        ) -> CoreResult<ToggleBackupConfigResponse> {
            unimplemented!()
        }

        async fn rename(
            &self,
            _user_id: Uuid,
            _id: Uuid,
            _display_name: String,
        ) -> CoreResult<RenameBackupConfigResponse> {
            unimplemented!()
        }

        async fn update_cleanup_type(
            &self,
            _user_id: Uuid,
            _id: Uuid,
            _cleanup_type: CleanupType,
        ) -> CoreResult<UpdateCleanupTypeResponse> {
            unimplemented!()
        }

        async fn update_exclusion_config(
            &self,
            _user_id: Uuid,
            _id: Uuid,
            _encrypted_exclusion_config: Vec<u8>,
            _exclusion_config_nonce: Vec<u8>,
        ) -> CoreResult<UpdateExclusionConfigResponse> {
            unimplemented!()
        }
    }

    // ---------------------------------------------------------------------------
    // Mock env
    // ---------------------------------------------------------------------------

    struct MockConfigEnv {
        config_repo: MockBackupConfigRepo,
        capabilities: FixedCapabilities,
    }

    impl BackupConfigEnv for MockConfigEnv {
        type Repo = MockBackupConfigRepo;
        fn backup_config_repo(&self) -> &Self::Repo {
            &self.config_repo
        }
    }

    impl CapabilityEnv for MockConfigEnv {
        type Capabilities = FixedCapabilities;
        fn capabilities(&self) -> &Self::Capabilities {
            &self.capabilities
        }
    }

    /// One folder allowed.
    fn one_folder() -> Capabilities {
        Capabilities {
            max_backup_configs: Some(1),
            ..Capabilities::unlimited()
        }
    }

    fn make_env(config_count: u32, caps: Capabilities) -> MockConfigEnv {
        MockConfigEnv {
            config_repo: MockBackupConfigRepo {
                config_count,
                fail_ownership: false,
            },
            capabilities: FixedCapabilities::new(caps),
        }
    }

    fn make_env_with_ownership_violation(config_count: u32, caps: Capabilities) -> MockConfigEnv {
        let mut env = make_env(config_count, caps);
        env.config_repo.fail_ownership = true;
        env
    }

    fn dummy_create_request() -> CreateBackupConfigRequest {
        CreateBackupConfigRequest {
            storage_id: Uuid::now_v7(),
            local_device_id: Uuid::now_v7(),
            encrypted_source_dir: vec![1, 2, 3],
            source_dir_nonce: vec![4, 5, 6],
            source_dir_blind_index: vec![7, 8, 9],
            display_name: "My Backup".into(),
            cleanup_type: CleanupType::NoCleanup,
            encrypted_exclusion_config: None,
            exclusion_config_nonce: None,
        }
    }

    // ---------------------------------------------------------------------------
    // Tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_create_config_under_limit() {
        // One folder allowed, none yet → created.
        let env = make_env(0, one_folder());
        let result = create(env, Uuid::now_v7(), dummy_create_request()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_config_at_limit_is_limit_reached() {
        // One folder allowed, one already → LimitReached(MaxBackupConfigs, 1), a
        // 409 the app shows with the server's message (never a plan name).
        let env = make_env(1, one_folder());
        let err = create(env, Uuid::now_v7(), dummy_create_request())
            .await
            .unwrap_err();
        match err {
            CoreError::LimitReached { limit, allowed, .. } => {
                assert_eq!(limit, LimitKind::MaxBackupConfigs);
                assert_eq!(allowed, Some(1));
            }
            other => panic!("expected LimitReached, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_create_config_unlimited() {
        // No folder limit; many configs already → still created.
        let env = make_env(100, Capabilities::unlimited());
        let result = create(env, Uuid::now_v7(), dummy_create_request()).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_create_backup_config_propagates_forbidden_on_ownership_violation() {
        // The repo maps a `*_owned_by_user` FK violation (storage_id or local_device_id
        // belonging to another user) to CoreError::Forbidden. The application layer must
        // propagate that error unchanged, not mask it as a generic/internal failure.
        let env = make_env_with_ownership_violation(0, one_folder());
        let err = create(env, Uuid::now_v7(), dummy_create_request())
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Forbidden { .. }));
    }
}
