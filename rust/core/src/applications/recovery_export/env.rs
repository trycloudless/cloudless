//! Environment of the recovery export writer.

use std::future::Future;

use uuid::Uuid;

use crate::{
    applications::recovery_export::state::ExportFlights,
    domain::recovery_index::MAX_OBJECT_LEN,
    ports::{
        api::{
            encrypted_dek_api_port::EncryptedDekApiPort,
            recovery_export_api_port::RecoveryExportApiPort,
        },
        recovery_export_state::RecoveryExportStateStore,
        storage_opener::StorageOpenerPort,
    },
};

/// Everything [`super::application::export_storage`] needs.
///
/// Deliberately not part of `BackupEnv` or `SchedulerEnv`: the export runs
/// beside backups and must never change how they behave or what their test
/// doubles implement.
pub trait RecoveryExportEnv: Send + Sync {
    type RecoveryExportApi: RecoveryExportApiPort;
    type EncryptedDekApi: EncryptedDekApiPort;
    type StateStore: RecoveryExportStateStore;
    type StorageOpener: StorageOpenerPort;

    /// The server's export pages and the account setting.
    fn recovery_export_api(&self) -> &Self::RecoveryExportApi;
    /// Source of the recovery-wrapped DEK written as the keyfile.
    fn encrypted_dek_api(&self) -> &Self::EncryptedDekApi;
    /// Per-account state (last success, hashes, status).
    fn state_store(&self) -> &Self::StateStore;
    /// Opens a storage by id with the DEK.
    fn storage_opener(&self) -> &Self::StorageOpener;
    /// Shared single-flight registry. Every env built for the same app must
    /// return the same registry (clones share it), or two exports of one
    /// storage could run at once.
    fn export_flights(&self) -> &ExportFlights;

    /// The account signed in right now, or `None` when signed out. Must be a
    /// local read (no server call): the writer asks before every server call
    /// group, before opening the storage and before every storage write or
    /// delete, and stops when it is no longer the account it started for.
    fn current_user(&self) -> impl Future<Output = Option<Uuid>> + Send;

    /// Largest part object the writer produces. Production keeps the format's
    /// 4 MiB; tests lower it to exercise many parts.
    fn index_object_limit(&self) -> usize {
        MAX_OBJECT_LEN
    }
}
