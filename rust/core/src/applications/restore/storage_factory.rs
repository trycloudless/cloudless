use api_types::remote_storage::{GetRemoteStorageRequest, RemoteStorageConfig};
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
    model::base::{AppResult, EncryptedData},
    ports::{
        Encryptor, api::remote_storage_api_port::RemoteStorageApiPort, storage::StoragePort,
        storage_opener::StorageOpenerPort,
    },
};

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
