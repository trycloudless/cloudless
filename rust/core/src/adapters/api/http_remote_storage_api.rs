use api_types::remote_storage::{
    CreateRemoteStorageRequest, CreateRemoteStorageResponse, GetRemoteStorageRequest,
    GetRemoteStorageResponse, ListRemoteStoragesResponse, ReauthRemoteStorageRequest,
    ReauthRemoteStorageResponse, UpdateRemoteStorageStatusRequest,
    UpdateRemoteStorageStatusResponse,
};
use async_trait::async_trait;

use crate::{
    adapters::api::http_api_with_auth::HttpApi,
    ports::api::{ApiResult, remote_storage_api_port::RemoteStorageApiPort},
};

#[derive(Clone)]
pub struct HttpRemoteStorageApi {
    api: HttpApi,
}

impl HttpRemoteStorageApi {
    pub fn new(api: HttpApi) -> Self {
        HttpRemoteStorageApi { api }
    }
}

#[async_trait]
impl RemoteStorageApiPort for HttpRemoteStorageApi {
    async fn create(
        &self,
        request: CreateRemoteStorageRequest,
    ) -> ApiResult<CreateRemoteStorageResponse> {
        let url = self.api.get_url("api/remote_storage/create")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn get_by_id(
        &self,
        request: GetRemoteStorageRequest,
    ) -> ApiResult<GetRemoteStorageResponse> {
        let url = self.api.get_url("api/remote_storage/get")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn list(&self) -> ApiResult<ListRemoteStoragesResponse> {
        let url = self.api.get_url("api/remote_storage/list")?;
        let request = self.api.client.post(url);
        self.api.send_with_auth(request).await
    }

    async fn update_status(
        &self,
        request: UpdateRemoteStorageStatusRequest,
    ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
        let url = self.api.get_url("api/remote_storage/update_status")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }

    async fn reauth(
        &self,
        request: ReauthRemoteStorageRequest,
    ) -> ApiResult<ReauthRemoteStorageResponse> {
        let url = self.api.get_url("api/remote_storage/reauth")?;
        let request = self.api.client.post(url).json(&request);
        self.api.send_with_auth(request).await
    }
}

#[cfg(test)]
mod tests {
    use api_types::remote_storage::RemoteStorageType;

    use super::*;
    use crate::adapters::api::test_json_server::start_json_server;

    /// The failure that stopped older apps from unlocking: the storage list
    /// from a newer server contains a type this build doesn't know. Through the
    /// real HTTP adapter the list now loads; the known storages come back as
    /// before and only the unknown one is flagged.
    #[tokio::test]
    async fn list_with_unknown_storage_type_loads() {
        let body = r#"{"list":[
            {"id":"0190a7a0-0000-7000-8000-000000000001","name":"Work S3","storage_type":"Aws","status":"Active","created_at":"2026-01-01T00:00:00Z"},
            {"id":"0190a7a0-0000-7000-8000-000000000002","name":"Later","storage_type":"FutureCloud","status":"Active","created_at":"2026-01-01T00:00:00Z"},
            {"id":"0190a7a0-0000-7000-8000-000000000003","name":"Drive","storage_type":"GoogleDrive","status":"Active","created_at":"2026-01-01T00:00:00Z"}
        ]}"#;
        let api = HttpRemoteStorageApi::new(start_json_server(body.to_string()).await);

        let response = api.list().await.expect("the list must load");
        assert_eq!(response.list.len(), 3);
        let supported: Vec<_> = response
            .list
            .iter()
            .filter(|s| s.storage_type.is_supported())
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(supported, vec!["Work S3", "Drive"]);
        assert_eq!(
            response.list[1].storage_type,
            RemoteStorageType::Unknown("FutureCloud".to_string())
        );
    }
}
