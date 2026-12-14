use crate::{
    adapters::{
        account_local_index::AccountLocalIndex,
        api::{
            http_api_with_auth::HttpApi, http_backup_config_api::HttpBackupConfigApi,
            http_backup_job_api::HttpBackupJobApi, http_capabilities_api::HttpCapabilitiesApi,
            http_chunk_api::HttpChunkApi, http_dashboard_api::HttpDashboardApi,
            http_encrypted_dek_api::HttpEncryptedDekApi, http_gc_api::HttpGcApi,
            http_local_device_api::HttpLocalDeviceApi, http_policy_api::HttpPolicyApi,
            http_recovery_export_api::HttpRecoveryExportApi,
            http_remote_file_version_api::HttpRemoteFileVersionApi,
            http_remote_storage_api::HttpRemoteStorageApi, http_restore_job_api::HttpRestoreJobApi,
            http_security_event_api::HttpSecurityEventApi, http_user_api::HttpUserApi,
        },
        local_fs_restore_file_writer::LocalFsRestoreFileWriter,
        sqlite_local_index::SqliteLocalIndex,
    },
    applications::{
        backup::env::{BackupEnv, SchedulerEnv},
        config::env::ConfigEnv,
        dashboard::env::DashboardEnv,
        gc::env::GcEnv,
        restore::env::RestoreEnv,
        user::env::UserEnv,
    },
    model::base::AppResult,
};

#[derive(Clone)]
pub struct AppEnv {
    user_api: HttpUserApi,
    backup_config_api: HttpBackupConfigApi,
    /// The local file index. In the desktop app this is the signed-in account's
    /// index, opened and closed by the session (see [`AccountLocalIndex`]).
    local_index: AccountLocalIndex,
    local_device_api: HttpLocalDeviceApi,
    remote_storage_api: HttpRemoteStorageApi,
    remote_file_version_api: HttpRemoteFileVersionApi,
    chunk_api: HttpChunkApi,
    dashboard_api: HttpDashboardApi,
    backup_job_api: HttpBackupJobApi,
    restore_job_api: HttpRestoreJobApi,
    encrypted_dek_api: HttpEncryptedDekApi,
    security_event_api: HttpSecurityEventApi,
    capabilities_api: HttpCapabilitiesApi,
    policy_api: HttpPolicyApi,
    gc_api: HttpGcApi,
    recovery_export_api: HttpRecoveryExportApi,
    file_writer: LocalFsRestoreFileWriter,
    /// The shared HTTP client every adapter above was built from; kept so sign-out
    /// can clear the tokens they all share.
    http_api: HttpApi,
}

impl AppEnv {
    /// Env that always uses `local_index`, with no account attached. For tools and
    /// tests that manage one index themselves.
    pub fn new(base_url: url::Url, local_index: SqliteLocalIndex) -> Self {
        Self::with_account_index(base_url, AccountLocalIndex::fixed(local_index))
    }

    /// Env whose local index is opened and closed per account by the caller
    /// (the desktop app: sign-in, sign-out, lock).
    pub fn with_account_index(base_url: url::Url, local_index: AccountLocalIndex) -> Self {
        let http_api = HttpApi::new(base_url);
        let user_api = HttpUserApi::new(http_api.clone());
        let backup_config_api = HttpBackupConfigApi::new(http_api.clone());
        let local_device_api = HttpLocalDeviceApi::new(http_api.clone());
        let remote_storage_api = HttpRemoteStorageApi::new(http_api.clone());
        let remote_file_version_api = HttpRemoteFileVersionApi::new(http_api.clone());
        let chunk_api = HttpChunkApi::new(http_api.clone());
        let dashboard_api = HttpDashboardApi::new(http_api.clone());
        let backup_job_api = HttpBackupJobApi::new(http_api.clone());
        let restore_job_api = HttpRestoreJobApi::new(http_api.clone());
        let encrypted_dek_api = HttpEncryptedDekApi::new(http_api.clone());
        let security_event_api = HttpSecurityEventApi::new(http_api.clone());
        let capabilities_api = HttpCapabilitiesApi::new(http_api.clone());
        let policy_api = HttpPolicyApi::new(http_api.clone());
        let gc_api = HttpGcApi::new(http_api.clone());
        let recovery_export_api = HttpRecoveryExportApi::new(http_api.clone());
        AppEnv {
            user_api,
            backup_config_api,
            local_index,
            local_device_api,
            remote_storage_api,
            remote_file_version_api,
            chunk_api,
            dashboard_api,
            backup_job_api,
            restore_job_api,
            encrypted_dek_api,
            security_event_api,
            capabilities_api,
            policy_api,
            gc_api,
            recovery_export_api,
            file_writer: LocalFsRestoreFileWriter,
            http_api,
        }
    }

    /// The per-account local index handle, for opening and closing it.
    pub fn account_index(&self) -> &AccountLocalIndex {
        &self.local_index
    }

    /// A copy of this env whose local index only works with `user_id`'s index
    /// that is open now. Long-running work (backups, index rebuilds) uses it, so
    /// it stops instead of touching another session's index after sign-out, lock
    /// or an account switch.
    pub async fn bound_to_account(&self, user_id: uuid::Uuid) -> AppResult<Self> {
        let mut env = self.clone();
        env.local_index = self.local_index.bind_to(user_id).await?;
        Ok(env)
    }

    /// Signs every API adapter out by clearing the shared in-memory tokens. The
    /// tokens are never written to disk, so nothing else needs deleting.
    pub async fn clear_tokens(&self) {
        self.http_api.clear_tokens().await;
    }

    /// Signs every API adapter out and returns the tokens that were in use, so the
    /// caller can ask the server to revoke the refresh token (see
    /// `applications::user::application::revoke_session`).
    pub async fn take_tokens(&self) -> Option<api_types::auth::Tokens> {
        self.http_api.take_tokens().await
    }

    /// Client for `GET api/account/capabilities`.
    pub fn capabilities_api(&self) -> &HttpCapabilitiesApi {
        &self.capabilities_api
    }

    /// Client for the recovery export routes (`api/recovery_export/*`).
    pub fn recovery_export_api(&self) -> &HttpRecoveryExportApi {
        &self.recovery_export_api
    }

    /// Client for the account's storages (used to open them for the recovery export).
    pub fn remote_storage_client(&self) -> &HttpRemoteStorageApi {
        &self.remote_storage_api
    }

    pub fn encrypted_dek_api(&self) -> &HttpEncryptedDekApi {
        &self.encrypted_dek_api
    }

    pub fn security_event_api(&self) -> &HttpSecurityEventApi {
        &self.security_event_api
    }

    pub fn policy_api(&self) -> &HttpPolicyApi {
        &self.policy_api
    }

    pub fn dashboard_api(&self) -> &HttpDashboardApi {
        &self.dashboard_api
    }
}

impl UserEnv for AppEnv {
    type UserApi = HttpUserApi;
    type EncryptedDekApi = HttpEncryptedDekApi;

    fn user_api(&self) -> &Self::UserApi {
        &self.user_api
    }

    fn encrypted_dek_api(&self) -> &Self::EncryptedDekApi {
        &self.encrypted_dek_api
    }
}

impl ConfigEnv for AppEnv {
    type LocalDeviceApi = HttpLocalDeviceApi;
    type RemoteStorageApi = HttpRemoteStorageApi;
    type BackupConfigApi = HttpBackupConfigApi;

    fn local_device_api(&self) -> &Self::LocalDeviceApi {
        &self.local_device_api
    }

    fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
        &self.remote_storage_api
    }

    fn backup_config_api(&self) -> &Self::BackupConfigApi {
        &self.backup_config_api
    }
}

impl SchedulerEnv for AppEnv {
    type CapabilitiesApi = HttpCapabilitiesApi;

    fn capabilities_api(&self) -> &Self::CapabilitiesApi {
        &self.capabilities_api
    }
}

impl BackupEnv for AppEnv {
    type UserApi = HttpUserApi;
    type BackupConfigApi = HttpBackupConfigApi;
    type LocalIndex = AccountLocalIndex;
    type LocalDeviceApi = HttpLocalDeviceApi;
    type RemoteStorageApi = HttpRemoteStorageApi;
    type RemoteFileVersionApi = HttpRemoteFileVersionApi;
    type ChunkApi = HttpChunkApi;
    type BackupJobApi = HttpBackupJobApi;

    fn user_api(&self) -> &Self::UserApi {
        &self.user_api
    }

    fn backup_config_api(&self) -> &Self::BackupConfigApi {
        &self.backup_config_api
    }

    fn local_index(&self) -> &Self::LocalIndex {
        &self.local_index
    }

    fn local_device_api(&self) -> &Self::LocalDeviceApi {
        &self.local_device_api
    }

    fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
        &self.remote_storage_api
    }

    fn remote_file_version_api(&self) -> &Self::RemoteFileVersionApi {
        &self.remote_file_version_api
    }

    fn chunk_api(&self) -> &Self::ChunkApi {
        &self.chunk_api
    }

    fn backup_job_api(&self) -> &Self::BackupJobApi {
        &self.backup_job_api
    }

    fn clone_env(&self) -> Self {
        self.clone()
    }
}

impl GcEnv for AppEnv {
    type GcApi = HttpGcApi;
    type RemoteStorageApi = HttpRemoteStorageApi;

    fn gc_api(&self) -> &Self::GcApi {
        &self.gc_api
    }

    fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
        &self.remote_storage_api
    }
}

impl DashboardEnv for AppEnv {
    type DashboardApi = HttpDashboardApi;

    fn dashboard_api(&self) -> &Self::DashboardApi {
        &self.dashboard_api
    }
}

impl RestoreEnv for AppEnv {
    type BackupConfigApi = HttpBackupConfigApi;
    type RemoteStorageApi = HttpRemoteStorageApi;
    type RemoteFileVersionApi = HttpRemoteFileVersionApi;
    type ChunkApi = HttpChunkApi;
    type RestoreJobApi = HttpRestoreJobApi;
    type FileWriter = LocalFsRestoreFileWriter;

    fn backup_config_api(&self) -> &Self::BackupConfigApi {
        &self.backup_config_api
    }

    fn remote_storage_api(&self) -> &Self::RemoteStorageApi {
        &self.remote_storage_api
    }

    fn remote_file_version_api(&self) -> &Self::RemoteFileVersionApi {
        &self.remote_file_version_api
    }

    fn chunk_api(&self) -> &Self::ChunkApi {
        &self.chunk_api
    }

    fn restore_job_api(&self) -> &Self::RestoreJobApi {
        &self.restore_job_api
    }

    fn file_writer(&self) -> &Self::FileWriter {
        &self.file_writer
    }

    fn clone_env(&self) -> Self {
        self.clone()
    }
}
