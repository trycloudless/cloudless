use api_types::remote_storage::{
    GetRemoteStorageRequest, RemoteStorageConfig, RemoteStorageType,
    UNSUPPORTED_STORAGE_TYPE_MESSAGE,
};
use async_trait::async_trait;
use uuid::Uuid;

use crate::{
    adapters::{
        aes_gcm_encryptor::AesGcmEncryptor, dropbox_storage_adaptor::DropboxStorageAdaptor,
        google_drive_storage_adaptor::GoogleDriveStorageAdaptor,
        local_fs_storage_adaptor::LocalFsStorageAdaptor,
        onedrive_storage_adaptor::OneDriveStorageAdaptor, s3_storage_adaptor::S3StorageAdaptor,
        sftp_storage_adaptor::SftpStorageAdaptor,
    },
    domain::dek::Dek,
    model::app_error::AppError,
    model::base::{AppResult, EncryptedData},
    ports::{
        Encryptor, api::remote_storage_api_port::RemoteStorageApiPort, storage::StoragePort,
        storage_opener::StorageOpenerPort,
    },
};

/// Refuses a storage whose type this build doesn't know (a type added in a later
/// version). Called before its config is decrypted or parsed, so backup,
/// restore, cleanup and reconnect stop with a message that says what to do
/// instead of a parse error, and nothing is written to or deleted from it.
pub fn ensure_supported_storage_type(storage_type: &RemoteStorageType) -> AppResult<()> {
    if storage_type.is_supported() {
        return Ok(());
    }
    Err(AppError::Validation {
        message: UNSUPPORTED_STORAGE_TYPE_MESSAGE.to_string(),
        source: Some(format!("unsupported storage type '{}'", storage_type.as_db_str()).into()),
    })
}

/// Selects how a storage adapter should interpret object keys for restore.
pub enum StorageLayout {
    BackupChunks,
    RestoredFiles,
}

/// Builds a storage port from decrypted storage config for either backup chunks
/// or restored plaintext output.
pub async fn create_storage_port(
    config: &RemoteStorageConfig,
    storage_id: Uuid,
    layout: StorageLayout,
) -> AppResult<Box<dyn StoragePort>> {
    match config {
        RemoteStorageConfig::Aws(s3_creds) => Ok(Box::new(
            S3StorageAdaptor::new(s3_creds.clone())
                .await?
                .with_storage_id(storage_id),
        )),
        RemoteStorageConfig::GoogleDrive(gdrive_creds) => match layout {
            StorageLayout::BackupChunks => Ok(Box::new(
                GoogleDriveStorageAdaptor::new(gdrive_creds.clone(), storage_id).await?,
            )),
            StorageLayout::RestoredFiles => Ok(Box::new(
                GoogleDriveStorageAdaptor::new_for_restored_files(gdrive_creds.clone(), storage_id)
                    .await?,
            )),
        },
        RemoteStorageConfig::OneDrive(onedrive_creds) => match layout {
            StorageLayout::BackupChunks => Ok(Box::new(
                OneDriveStorageAdaptor::new(onedrive_creds.clone(), storage_id).await?,
            )),
            StorageLayout::RestoredFiles => Ok(Box::new(
                OneDriveStorageAdaptor::new_for_restored_files(onedrive_creds.clone(), storage_id)
                    .await?,
            )),
        },
        RemoteStorageConfig::Dropbox(dropbox_creds) => match layout {
            StorageLayout::BackupChunks => Ok(Box::new(
                DropboxStorageAdaptor::new(dropbox_creds.clone(), storage_id).await?,
            )),
            StorageLayout::RestoredFiles => Ok(Box::new(
                DropboxStorageAdaptor::new_for_restored_files(dropbox_creds.clone(), storage_id)
                    .await?,
            )),
        },
        RemoteStorageConfig::LocalFilesystem(cfg) => {
            Ok(Box::new(LocalFsStorageAdaptor::new(&cfg.root_path)?))
        }
        RemoteStorageConfig::Sftp(sftp_creds) => {
            Ok(Box::new(SftpStorageAdaptor::new(sftp_creds.clone())?))
        }
    }
}

/// Fetches a storage's encrypted config from the server, decrypts it with the
/// DEK and opens an adapter for its chunk folder. Every step can fail (server
/// unreachable, wrong key, missing or unmounted local folder, expired sign-in);
/// the error is returned for the caller to record or report.
pub async fn open_backup_storage<R: RemoteStorageApiPort + ?Sized>(
    remote_storage_api: &R,
    dek: &Dek,
    storage_id: Uuid,
) -> AppResult<Box<dyn StoragePort>> {
    let storage_response = remote_storage_api
        .get_by_id(GetRemoteStorageRequest { id: storage_id })
        .await?;
    ensure_supported_storage_type(&storage_response.storage.storage_type)?;
    let encrypted_data: EncryptedData = storage_response.storage.config.try_into()?;
    let decrypted_config = AesGcmEncryptor::new(dek)?.decrypt(&encrypted_data)?;
    let storage_config: RemoteStorageConfig = serde_json::from_slice(&decrypted_config)?;
    create_storage_port(&storage_config, storage_id, StorageLayout::BackupChunks).await
}

/// [`StorageOpenerPort`] over the server's storage records: credentials come
/// from the remote storage API and are decrypted with the DEK on this device.
#[derive(Clone)]
pub struct RemoteStorageOpener<R> {
    remote_storage_api: R,
}

impl<R> RemoteStorageOpener<R> {
    /// Wraps a remote storage API client.
    pub fn new(remote_storage_api: R) -> Self {
        Self { remote_storage_api }
    }
}

#[async_trait]
impl<R: RemoteStorageApiPort> StorageOpenerPort for RemoteStorageOpener<R> {
    async fn open(&self, dek: &Dek, storage_id: Uuid) -> AppResult<Box<dyn StoragePort>> {
        open_backup_storage(&self.remote_storage_api, dek, storage_id).await
    }
}

#[cfg(test)]
mod tests {
    use api_types::{
        common::{Base64EncryptedData, EncryptionAlgorithm},
        remote_storage::{
            CreateRemoteStorageRequest, CreateRemoteStorageResponse, GetRemoteStorageResponse,
            ListRemoteStoragesResponse, ReauthRemoteStorageRequest, ReauthRemoteStorageResponse,
            RemoteStorageEntity, UpdateRemoteStorageStatusRequest,
            UpdateRemoteStorageStatusResponse,
        },
    };
    use chrono::Utc;
    use zeroize::Zeroizing;

    use super::*;
    use crate::ports::api::{ApiClientError, ApiResult};

    /// Serves one storage of the given type with a config blob that is not even
    /// valid ciphertext: any attempt to decrypt or parse it would fail with a
    /// different error than the one the guard returns.
    struct OneStorageApi {
        storage_type: RemoteStorageType,
    }

    #[async_trait]
    impl RemoteStorageApiPort for OneStorageApi {
        async fn create(
            &self,
            _: CreateRemoteStorageRequest,
        ) -> ApiResult<CreateRemoteStorageResponse> {
            Err(ApiClientError::InvalidUrl("not used".into()))
        }
        async fn get_by_id(
            &self,
            request: GetRemoteStorageRequest,
        ) -> ApiResult<GetRemoteStorageResponse> {
            Ok(GetRemoteStorageResponse {
                storage: RemoteStorageEntity {
                    id: request.id,
                    user_id: Uuid::now_v7(),
                    name: "Later".to_string(),
                    storage_type: self.storage_type.clone(),
                    config: Base64EncryptedData {
                        nonce: "not-base64".to_string(),
                        ciphertext: "not-base64".to_string(),
                        algorithm: EncryptionAlgorithm::Aes256Gcm,
                    },
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                },
            })
        }
        async fn list(&self) -> ApiResult<ListRemoteStoragesResponse> {
            Err(ApiClientError::InvalidUrl("not used".into()))
        }
        async fn update_status(
            &self,
            _: UpdateRemoteStorageStatusRequest,
        ) -> ApiResult<UpdateRemoteStorageStatusResponse> {
            Err(ApiClientError::InvalidUrl("not used".into()))
        }
        async fn reauth(
            &self,
            _: ReauthRemoteStorageRequest,
        ) -> ApiResult<ReauthRemoteStorageResponse> {
            Err(ApiClientError::InvalidUrl("not used".into()))
        }
    }

    fn dek() -> Dek {
        Dek {
            key: Zeroizing::new([42u8; 32]),
        }
    }

    /// Known types pass the guard; an unknown type is refused with the
    /// user-facing "needs a newer version" message.
    #[test]
    fn guard_accepts_known_and_refuses_unknown_types() {
        assert!(ensure_supported_storage_type(&RemoteStorageType::Dropbox).is_ok());
        let err =
            ensure_supported_storage_type(&RemoteStorageType::Unknown("FutureCloud".to_string()))
                .unwrap_err();
        assert!(matches!(
            err,
            AppError::Validation { ref message, .. } if message == UNSUPPORTED_STORAGE_TYPE_MESSAGE
        ));
    }

    /// Opening a storage of an unknown type (what backup cleanup, GC and the
    /// recovery export do) stops at the guard, before its config is decrypted.
    #[tokio::test]
    async fn open_backup_storage_refuses_unknown_type_before_decrypting() {
        let api = OneStorageApi {
            storage_type: RemoteStorageType::Unknown("FutureCloud".to_string()),
        };
        let err = match open_backup_storage(&api, &dek(), Uuid::now_v7()).await {
            Ok(_) => panic!("an unknown storage type must not open"),
            Err(e) => e,
        };
        assert!(matches!(
            err,
            AppError::Validation { ref message, .. } if message == UNSUPPORTED_STORAGE_TYPE_MESSAGE
        ));
    }

    /// Control: with a known type the same bad blob fails later, at decoding.
    /// This proves the test above stopped at the guard and not by accident.
    #[tokio::test]
    async fn open_backup_storage_with_known_type_reaches_decryption() {
        let api = OneStorageApi {
            storage_type: RemoteStorageType::Aws,
        };
        let err = match open_backup_storage(&api, &dek(), Uuid::now_v7()).await {
            Ok(_) => panic!("the blob is not valid ciphertext"),
            Err(e) => e,
        };
        assert!(
            !err.to_string().contains(UNSUPPORTED_STORAGE_TYPE_MESSAGE),
            "known types must not hit the guard: {err}"
        );
    }
}
