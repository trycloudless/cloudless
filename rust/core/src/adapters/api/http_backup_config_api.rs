use api_types::backup_config::{
    CreateBackupConfigRequest, CreateBackupConfigResponse, GetBackupConfigRequest,
    GetBackupConfigResponse, ListAllBackupConfigsResponse,
    ListBackupConfigWithRemoteStorageRequest, ListBackupConfigWithRemoteStorageResponse,
    RenameBackupConfigRequest, RenameBackupConfigResponse, ToggleBackupConfigRequest,
    ToggleBackupConfigResponse, UpdateCleanupTypeRequest, UpdateCleanupTypeResponse,
    UpdateExclusionConfigRequest, UpdateExclusionConfigResponse,
};
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{ApiResult, backup_config_api_port::BackupConfigApiPort},
};

#[derive(Clone)]
pub struct HttpBackupConfigApi {
    api: HttpApi,
}

impl HttpBackupConfigApi {
    pub fn new(api: HttpApi) -> Self {
        HttpBackupConfigApi { api }
    }
}

#[async_trait]
impl BackupConfigApiPort for HttpBackupConfigApi {
    async fn create(
        &self,
        request: CreateBackupConfigRequest,
    ) -> ApiResult<CreateBackupConfigResponse> {
        let url = self.api.get_url("api/backup_config/create")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn list_with_remote_storage(
        &self,
        request: ListBackupConfigWithRemoteStorageRequest,
    ) -> ApiResult<ListBackupConfigWithRemoteStorageResponse> {
        let url = self
            .api
            .get_url("api/backup_config/list_config_with_storage")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn get_by_id(
        &self,
        request: GetBackupConfigRequest,
    ) -> ApiResult<GetBackupConfigResponse> {
        let url = self.api.get_url("api/backup_config/get")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn list_all(&self) -> ApiResult<ListAllBackupConfigsResponse> {
        let url = self.api.get_url("api/backup_config/list_all")?;
        let request = self.api.client.get(url);
        self.api.send_with_auth(request).await
    }

    async fn toggle_active(
        &self,
        request: ToggleBackupConfigRequest,
    ) -> ApiResult<ToggleBackupConfigResponse> {
        let url = self.api.get_url("api/backup_config/toggle-active")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn rename(
        &self,
        request: RenameBackupConfigRequest,
    ) -> ApiResult<RenameBackupConfigResponse> {
        let url = self.api.get_url("api/backup_config/rename")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn update_cleanup_type(
        &self,
        request: UpdateCleanupTypeRequest,
    ) -> ApiResult<UpdateCleanupTypeResponse> {
        let url = self.api.get_url("api/backup_config/update-cleanup-type")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn update_exclusion_config(
        &self,
        request: UpdateExclusionConfigRequest,
    ) -> ApiResult<UpdateExclusionConfigResponse> {
        let url = self.api.get_url("api/backup_config/update-exclusions")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }
}

#[cfg(test)]
mod tests {
    use api_types::remote_storage::RemoteStorageType;

    use super::*;
    use crate::adapters::api::test_json_server::start_json_server;

    /// One backup folder of the server's list, with only the given storage type
    /// and name set (the rest is plain sample data).
    fn record(name: &str, storage_type: &str) -> String {
        format!(
            r#"{{"storage_id":"0190a7a0-0000-7000-8000-00000000000a","encrypted_source_dir":[1,2,3],"source_dir_nonce":[4,5,6],"config_id":"0190a7a0-0000-7000-8000-00000000000b","display_name":"{name}","storage_type":"{storage_type}","config":{{"nonce":"","ciphertext":"","algorithm":"Aes256Gcm"}},"is_active":true}}"#
        )
    }

    /// The unlock step loads this computer's backup folders joined with their
    /// storage type. A folder on a storage type this build doesn't know must
    /// not fail the whole list (which showed "couldn't load this device's
    /// backups" and blocked unlock).
    #[tokio::test]
    async fn device_folder_list_with_unknown_storage_type_loads() {
        let body = format!(
            r#"{{"list":[{},{}]}}"#,
            record("Documents", "LocalFilesystem"),
            record("Later", "FutureCloud")
        );
        let api = HttpBackupConfigApi::new(start_json_server(body).await);

        let response = api
            .list_with_remote_storage(ListBackupConfigWithRemoteStorageRequest {
                physical_device_id: "machine-1".to_string(),
            })
            .await
            .expect("the folder list must load");
        assert_eq!(response.list.len(), 2);
        assert_eq!(
            response.list[0].storage_type,
            RemoteStorageType::LocalFilesystem
        );
        assert!(!response.list[1].storage_type.is_supported());
    }

    /// Same for the all-devices list used by Settings and the scheduler.
    #[tokio::test]
    async fn all_folders_list_with_unknown_storage_type_loads() {
        let body = format!(r#"{{"list":[{}]}}"#, record("Later", "FutureCloud"));
        let api = HttpBackupConfigApi::new(start_json_server(body).await);

        let response = api.list_all().await.expect("the folder list must load");
        assert!(!response.list[0].storage_type.is_supported());
    }
}
