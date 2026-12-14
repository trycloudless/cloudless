//! Port that opens a storage's chunk folder by storage id.

use async_trait::async_trait;
use uuid::Uuid;

use crate::{domain::dek::Dek, model::base::AppResult, ports::storage::StoragePort};

/// Opens the storage adapter of one of the account's storages. The production
/// implementation reads the encrypted credentials from the server and decrypts
/// them with the DEK (`applications::restore::storage_factory::RemoteStorageOpener`);
/// tests hand out in-memory or local-folder storages.
#[async_trait]
pub trait StorageOpenerPort: Send + Sync {
    async fn open(&self, dek: &Dek, storage_id: Uuid) -> AppResult<Box<dyn StoragePort>>;
}
