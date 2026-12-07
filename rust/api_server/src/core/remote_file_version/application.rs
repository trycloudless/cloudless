use crate::core::{
    CoreResult,
    capabilities::env::CapabilityEnv,
    ports::{RemoteFileVersionRepo, capabilities::CapabilityProvider},
    remote_file_version::env::RemoteFileVersionEnv,
};
use api_types::{
    capabilities::Capabilities,
    remote_file_version::{
        CreateFileVersionRequest, CreateFileVersionResponse, ListAllVersionsRequest,
        ListAllVersionsResponse, ListBackedUpFilesRequest, ListBackedUpFilesResponse,
        ListBinVersionsRequest, ListBinVersionsResponse, MoveAllVersionsToBinRequest,
        MoveVersionToBinRequest, RestoreVersionFromBinRequest, UpdateFileVersionStatusRequest,
    },
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

pub async fn create_remote_file_version<E: RemoteFileVersionEnv>(
    env: E,
    user_id: Uuid,
    payload: CreateFileVersionRequest,
) -> CoreResult<CreateFileVersionResponse> {
    env.remote_file_version_repo()
        .create(user_id, payload)
        .await
}

/// The oldest version creation time the account may see, from its
/// `history_days` capability (`None` = full history). Shared by every
/// version-listing use case so they all apply the same cutoff.
fn history_cutoff(caps: &Capabilities, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    caps.history_days
        .map(|days| now - Duration::days(i64::from(days)))
}

/// A page of backed-up files with their versions, limited to the account's
/// version history (each file's newest version is always included).
pub async fn list_backed_up_files<E: RemoteFileVersionEnv + CapabilityEnv>(
    env: E,
    user_id: Uuid,
    request: ListBackedUpFilesRequest,
) -> CoreResult<ListBackedUpFilesResponse> {
    let ent = env.capabilities().resolve(user_id).await?;
    let cutoff = history_cutoff(&ent.capabilities, Utc::now());
    env.remote_file_version_repo()
        .list_backed_up_files(user_id, request, cutoff)
        .await
}

/// All versions of a config's files, limited to the account's version history
/// (each file's newest version is always included).
pub async fn list_all_versions<E: RemoteFileVersionEnv + CapabilityEnv>(
    env: E,
    user_id: Uuid,
    request: ListAllVersionsRequest,
) -> CoreResult<ListAllVersionsResponse> {
    let ent = env.capabilities().resolve(user_id).await?;
    let cutoff = history_cutoff(&ent.capabilities, Utc::now());
    env.remote_file_version_repo()
        .list_all_versions(user_id, request, cutoff)
        .await
}

pub async fn update_file_version_status<E: RemoteFileVersionEnv>(
    env: E,
    request: UpdateFileVersionStatusRequest,
) -> CoreResult<()> {
    env.remote_file_version_repo()
        .update_status(request)
        .await?;
    Ok(())
}

/// Move a single file version to bin (soft-delete).
pub async fn move_version_to_bin<E: RemoteFileVersionEnv>(
    env: E,
    user_id: Uuid,
    request: MoveVersionToBinRequest,
) -> CoreResult<()> {
    env.remote_file_version_repo()
        .move_to_bin(user_id, request.version_id)
        .await
}

/// Move all versions of a file to bin.
pub async fn move_all_versions_to_bin<E: RemoteFileVersionEnv>(
    env: E,
    user_id: Uuid,
    request: MoveAllVersionsToBinRequest,
) -> CoreResult<()> {
    env.remote_file_version_repo()
        .move_all_to_bin(user_id, request)
        .await
}

/// Restore a single file version from bin.
pub async fn restore_version_from_bin<E: RemoteFileVersionEnv>(
    env: E,
    user_id: Uuid,
    request: RestoreVersionFromBinRequest,
) -> CoreResult<()> {
    env.remote_file_version_repo()
        .restore_from_bin(user_id, request.version_id)
        .await
}

/// List file versions currently in bin for a backup config.
pub async fn list_bin_versions<E: RemoteFileVersionEnv>(
    env: E,
    user_id: Uuid,
    request: ListBinVersionsRequest,
) -> CoreResult<ListBinVersionsResponse> {
    env.remote_file_version_repo()
        .list_bin_versions(user_id, request)
        .await
}

#[cfg(test)]
mod tests {
    //! Version listing and creation against a mock repo. History limits come
    //! from `FixedCapabilities`.

    use super::*;
    use crate::core::ports::RemoteFileVersionRepo;
    use crate::infra::capabilities::FixedCapabilities;
    use api_types::remote_file_version::{
        CreateFileVersionResponse, ListAllVersionsResponse, ListBackedUpFilesResponse,
        ListBinVersionsResponse, MoveAllVersionsToBinRequest, UpdateFileVersionStatusRequest,
    };
    use async_trait::async_trait;
    use std::sync::{Arc, Mutex};

    // ---------------------------------------------------------------------------
    // Mock repos
    // ---------------------------------------------------------------------------

    /// Controls what `create()` returns, so a single mock struct can simulate
    /// both a successful create and either flavor of repo-level conflict —
    /// an idempotency-key reused with a divergent payload, or a stale
    /// `base_version` — which share the same `CoreError::Conflict` wire path
    /// but carry different messages.
    #[derive(Clone)]
    enum CreateBehavior {
        Success,
        Conflict(&'static str),
    }

    #[derive(Clone)]
    struct MockRemoteFileVersionRepo {
        captured_cutoff: Arc<Mutex<Option<Option<DateTime<Utc>>>>>,
        captured_create_base_version: Arc<Mutex<Option<Option<u32>>>>,
        captured_create_idempotency_key: Arc<Mutex<Option<Uuid>>>,
        create_behavior: CreateBehavior,
    }

    impl MockRemoteFileVersionRepo {
        fn new() -> Self {
            Self {
                captured_cutoff: Arc::new(Mutex::new(None)),
                captured_create_base_version: Arc::new(Mutex::new(None)),
                captured_create_idempotency_key: Arc::new(Mutex::new(None)),
                create_behavior: CreateBehavior::Success,
            }
        }

        fn new_with_create_behavior(create_behavior: CreateBehavior) -> Self {
            Self {
                create_behavior,
                ..Self::new()
            }
        }

        fn captured(&self) -> Option<Option<DateTime<Utc>>> {
            *self.captured_cutoff.lock().unwrap()
        }

        fn captured_is_some_some(&self) -> bool {
            matches!(self.captured(), Some(Some(_)))
        }

        fn captured_is_some_none(&self) -> bool {
            matches!(self.captured(), Some(None))
        }
    }

    #[async_trait]
    impl RemoteFileVersionRepo for MockRemoteFileVersionRepo {
        async fn create(
            &self,
            _user_id: Uuid,
            request: CreateFileVersionRequest,
        ) -> CoreResult<CreateFileVersionResponse> {
            *self.captured_create_base_version.lock().unwrap() = Some(request.base_version);
            *self.captured_create_idempotency_key.lock().unwrap() = Some(request.idempotency_key);
            match &self.create_behavior {
                CreateBehavior::Success => Ok(CreateFileVersionResponse {
                    id: Uuid::now_v7(),
                    version: request.base_version.map_or(1, |v| v + 1),
                }),
                CreateBehavior::Conflict(message) => {
                    Err(crate::core::CoreError::conflict(*message))
                }
            }
        }

        async fn list_backed_up_files(
            &self,
            _user_id: Uuid,
            _request: ListBackedUpFilesRequest,
            retention_cutoff: Option<DateTime<Utc>>,
        ) -> CoreResult<ListBackedUpFilesResponse> {
            *self.captured_cutoff.lock().unwrap() = Some(retention_cutoff);
            Ok(ListBackedUpFilesResponse {
                files: vec![],
                has_more: false,
                next_cursor: None,
                total_files: None,
            })
        }

        async fn list_all_versions(
            &self,
            _user_id: Uuid,
            _request: ListAllVersionsRequest,
            retention_cutoff: Option<DateTime<Utc>>,
        ) -> CoreResult<ListAllVersionsResponse> {
            *self.captured_cutoff.lock().unwrap() = Some(retention_cutoff);
            Ok(ListAllVersionsResponse { versions: vec![] })
        }

        async fn update_status(&self, _request: UpdateFileVersionStatusRequest) -> CoreResult<()> {
            unimplemented!()
        }

        async fn move_to_bin(&self, _user_id: Uuid, _version_id: Uuid) -> CoreResult<()> {
            unimplemented!()
        }

        async fn move_all_to_bin(
            &self,
            _user_id: Uuid,
            _request: MoveAllVersionsToBinRequest,
        ) -> CoreResult<()> {
            unimplemented!()
        }

        async fn restore_from_bin(&self, _user_id: Uuid, _version_id: Uuid) -> CoreResult<()> {
            unimplemented!()
        }

        async fn list_bin_versions(
            &self,
            _user_id: Uuid,
            _request: ListBinVersionsRequest,
        ) -> CoreResult<ListBinVersionsResponse> {
            unimplemented!()
        }
    }

    // ---------------------------------------------------------------------------
    // Mock env
    // ---------------------------------------------------------------------------

    struct MockVersionEnv {
        version_repo: MockRemoteFileVersionRepo,
        capabilities: FixedCapabilities,
    }

    impl RemoteFileVersionEnv for MockVersionEnv {
        type Repo = MockRemoteFileVersionRepo;
        fn remote_file_version_repo(&self) -> &Self::Repo {
            &self.version_repo
        }
    }

    impl CapabilityEnv for MockVersionEnv {
        type Capabilities = FixedCapabilities;
        fn capabilities(&self) -> &Self::Capabilities {
            &self.capabilities
        }
    }

    /// Seven days of version history.
    fn seven_days() -> Capabilities {
        Capabilities {
            history_days: Some(7),
            ..Capabilities::unlimited()
        }
    }

    fn make_env(caps: Capabilities) -> (MockRemoteFileVersionRepo, MockVersionEnv) {
        make_env_with_repo(MockRemoteFileVersionRepo::new(), caps)
    }

    fn make_env_with_repo(
        repo: MockRemoteFileVersionRepo,
        caps: Capabilities,
    ) -> (MockRemoteFileVersionRepo, MockVersionEnv) {
        let env = MockVersionEnv {
            version_repo: repo.clone(),
            capabilities: FixedCapabilities::new(caps),
        };
        (repo, env)
    }

    fn dummy_list_request() -> ListAllVersionsRequest {
        ListAllVersionsRequest {
            backup_config_id: Uuid::now_v7(),
        }
    }

    fn dummy_create_request() -> CreateFileVersionRequest {
        CreateFileVersionRequest {
            backup_config_id: Uuid::now_v7(),
            device_id: Uuid::now_v7(),
            storage_id: Uuid::now_v7(),
            size: 1024,
            status: api_types::remote_file_version::FileVersionStatus::Uploading,
            local_file_updated_at: Utc::now(),
            base_version: Some(3),
            idempotency_key: Uuid::now_v7(),
            encrypted_name: vec![1, 2, 3],
            name_nonce: vec![4, 5, 6],
            name_blind_index: vec![7, 8, 9],
        }
    }

    // ---------------------------------------------------------------------------
    // Tests
    // ---------------------------------------------------------------------------

    #[tokio::test]
    async fn test_list_all_versions_with_history_limit_passes_cutoff() {
        // history_days = 7 → the repo gets a cutoff of about now - 7 days.
        let (repo, env) = make_env(seven_days());
        let before = Utc::now();
        let result = list_all_versions(env, Uuid::now_v7(), dummy_list_request()).await;
        assert!(result.is_ok());
        let cutoff = repo.captured().expect("called").expect("cutoff");
        assert!(((cutoff - (before - Duration::days(7))).num_seconds()).abs() < 5);
    }

    #[tokio::test]
    async fn test_list_all_versions_unlimited_passes_none() {
        // Full history → no filter at all.
        let (repo, env) = make_env(Capabilities::unlimited());
        let result = list_all_versions(env, Uuid::now_v7(), dummy_list_request()).await;
        assert!(result.is_ok());
        assert!(repo.captured_is_some_none(), "expected no cutoff");
    }

    /// R5: the file browser (`list_backed_up_files`) must apply the same history
    /// cutoff as `list_all_versions`, otherwise old versions leak through it.
    #[tokio::test]
    async fn test_list_backed_up_files_applies_history_cutoff() {
        let (repo, env) = make_env(seven_days());
        let request = ListBackedUpFilesRequest {
            backup_config_id: Uuid::now_v7(),
            cursor: None,
            limit: 50,
        };
        let result = list_backed_up_files(env, Uuid::now_v7(), request).await;
        assert!(result.is_ok());
        assert!(repo.captured_is_some_some(), "expected a cutoff");

        let (repo, env) = make_env(Capabilities::unlimited());
        let request = ListBackedUpFilesRequest {
            backup_config_id: Uuid::now_v7(),
            cursor: None,
            limit: 50,
        };
        list_backed_up_files(env, Uuid::now_v7(), request)
            .await
            .expect("ok");
        assert!(repo.captured_is_some_none(), "expected no cutoff");
    }

    /// The cutoff is exactly `history_days` before `now`, and absent without a limit.
    #[test]
    fn history_cutoff_follows_capability() {
        let now = Utc::now();
        assert_eq!(
            history_cutoff(&seven_days(), now),
            Some(now - Duration::days(7))
        );
        assert_eq!(history_cutoff(&Capabilities::unlimited(), now), None);
    }

    #[tokio::test]
    async fn test_create_remote_file_version_delegates_to_repo() {
        // The application layer must forward base_version/idempotency_key
        // untouched and hand back exactly what the repo produced.
        let (repo, env) = make_env(Capabilities::unlimited());
        let user_id = Uuid::now_v7();
        let request = dummy_create_request();
        let expected_key = request.idempotency_key;

        let result = create_remote_file_version(env, user_id, request).await;

        assert!(result.is_ok());
        assert_eq!(result.unwrap().version, 4); // base_version Some(3) + 1
        assert_eq!(
            *repo.captured_create_base_version.lock().unwrap(),
            Some(Some(3))
        );
        assert_eq!(
            *repo.captured_create_idempotency_key.lock().unwrap(),
            Some(expected_key)
        );
    }

    #[tokio::test]
    async fn test_create_remote_file_version_propagates_idempotency_conflict() {
        // Same idempotency key reused with a divergent payload — the repo
        // signals this with CoreError::Conflict, and it must reach the
        // caller unchanged, distinguishable by message from a base_version
        // conflict below even though both use the same 409 wire path.
        let repo = MockRemoteFileVersionRepo::new_with_create_behavior(CreateBehavior::Conflict(
            "idempotency key already used with a different request",
        ));
        let (_, env) = make_env_with_repo(repo, Capabilities::unlimited());

        let result = create_remote_file_version(env, Uuid::now_v7(), dummy_create_request()).await;

        match result {
            Err(crate::core::CoreError::Conflict { message, .. }) => {
                assert_eq!(
                    message,
                    "idempotency key already used with a different request"
                );
            }
            other => panic!("expected CoreError::Conflict, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn test_create_remote_file_version_propagates_base_version_conflict() {
        // A stale base_version (someone else's write landed first) also maps
        // to CoreError::Conflict, but with a distinct message from the
        // idempotency-mismatch case above.
        let repo = MockRemoteFileVersionRepo::new_with_create_behavior(CreateBehavior::Conflict(
            "stale base_version",
        ));
        let (_, env) = make_env_with_repo(repo, Capabilities::unlimited());

        let result = create_remote_file_version(env, Uuid::now_v7(), dummy_create_request()).await;

        match result {
            Err(crate::core::CoreError::Conflict { message, .. }) => {
                assert_eq!(message, "stale base_version");
            }
            other => panic!("expected CoreError::Conflict, got {other:?}"),
        }
    }
}
