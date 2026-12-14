//! Desktop wiring of the recovery export (see
//! `cloudless_core::applications::recovery_export`): the env, the per-account
//! state file and the background triggers.
//!
//! Every trigger spawns the export and returns at once. An export never changes
//! the result of the backup, GC, key confirmation or unlock that triggered it;
//! its outcome is recorded in the account's state file and logged.
//!
//! Only this device's storages (those it has backup configs on) are exported.

use std::sync::Arc;

use api_types::backup_config::ListBackupConfigWithRemoteStorageRequest;
use cloudless_core::{
    adapters::{
        api::{
            http_encrypted_dek_api::HttpEncryptedDekApi,
            http_recovery_export_api::HttpRecoveryExportApi,
            http_remote_storage_api::HttpRemoteStorageApi,
        },
        json_file_recovery_export_state::JsonFileRecoveryExportState,
    },
    app_env::AppEnv,
    applications::{
        backup::env::BackupEnv,
        recovery_export::{
            application::{export_storages, ExportOutcome},
            env::RecoveryExportEnv,
            state::ExportFlights,
            triggers::{storages_for_device, storages_without_export, BackupCycleHook},
        },
        restore::storage_factory::RemoteStorageOpener,
    },
    domain::dek::Dek,
    model::base::AppResult,
    ports::{
        api::backup_config_api_port::BackupConfigApiPort,
        recovery_export_state::RecoveryExportStateStore,
    },
};
use uuid::Uuid;

use crate::{error::TauriResult, models::AppState, session_keys::KeySlots};

/// [`RecoveryExportEnv`] of the desktop app: the app's HTTP clients, the
/// per-account JSON state file and the app-wide single-flight registry.
#[derive(Clone)]
pub struct DesktopRecoveryExportEnv {
    env: Arc<AppEnv>,
    store: JsonFileRecoveryExportState,
    opener: RemoteStorageOpener<HttpRemoteStorageApi>,
    flights: ExportFlights,
}

impl DesktopRecoveryExportEnv {
    /// The export env for this app. `flights` must be the app's one registry
    /// (cloned from [`AppState`]) so two exports of a storage never overlap.
    pub fn new(env: Arc<AppEnv>, data_dir: &std::path::Path, flights: ExportFlights) -> Self {
        let opener = RemoteStorageOpener::new(env.remote_storage_client().clone());
        Self {
            env,
            store: JsonFileRecoveryExportState::new(data_dir),
            opener,
            flights,
        }
    }

    /// The export env of the running app.
    pub fn of(state: &AppState) -> Self {
        Self::new(
            state.env.clone(),
            &state.data_dir,
            state.recovery_export_flights.clone(),
        )
    }
}

impl RecoveryExportEnv for DesktopRecoveryExportEnv {
    type RecoveryExportApi = HttpRecoveryExportApi;
    type EncryptedDekApi = HttpEncryptedDekApi;
    type StateStore = JsonFileRecoveryExportState;
    type StorageOpener = RemoteStorageOpener<HttpRemoteStorageApi>;

    fn recovery_export_api(&self) -> &HttpRecoveryExportApi {
        self.env.recovery_export_api()
    }
    fn encrypted_dek_api(&self) -> &HttpEncryptedDekApi {
        self.env.encrypted_dek_api()
    }
    fn state_store(&self) -> &JsonFileRecoveryExportState {
        &self.store
    }
    fn storage_opener(&self) -> &RemoteStorageOpener<HttpRemoteStorageApi> {
        &self.opener
    }
    fn export_flights(&self) -> &ExportFlights {
        &self.flights
    }
}

/// What a background export needs from the session: the env, the account and
/// its key. Captured when the trigger fires, so a later lock does not matter
/// to an export already started (its API calls fail once tokens are cleared).
#[derive(Clone)]
pub struct ExportContext {
    pub env: DesktopRecoveryExportEnv,
    pub user_id: Uuid,
    pub dek: Dek,
}

impl ExportContext {
    /// The context of the unlocked session, or `None` when locked or signed
    /// out (no export then: there is no key to encrypt with).
    pub async fn capture(state: &AppState) -> Option<Self> {
        let (user_id, dek) = KeySlots::of(state).owned_dek().await.ok()?;
        Some(Self {
            env: DesktopRecoveryExportEnv::of(state),
            user_id,
            dek,
        })
    }

    /// Spawns exports of `storages` (one after the other) and logs each
    /// outcome. `reason` names the trigger in the logs. Returns at once.
    pub fn spawn(&self, storages: Vec<Uuid>, reason: &'static str) {
        if storages.is_empty() {
            return;
        }
        let ctx = self.clone();
        tokio::spawn(async move {
            let outcomes = export_storages(&ctx.env, &ctx.dek, ctx.user_id, &storages).await;
            log_outcomes(&outcomes, reason);
        });
    }

    /// A scheduler hook that exports the storages each cycle changed.
    pub fn backup_cycle_hook(&self) -> BackupCycleHook {
        let ctx = self.clone();
        Arc::new(move |storages| ctx.spawn(storages, "scheduled backup"))
    }

    /// Spawns a lookup of this device's storages (by `physical_device_id`) and
    /// exports those `pick` keeps. Lookup failures are logged, never raised.
    pub fn spawn_for_device(
        &self,
        physical_device_id: String,
        reason: &'static str,
        pick: fn(
            Vec<Uuid>,
            &cloudless_core::model::recovery_export::RecoveryExportState,
        ) -> Vec<Uuid>,
    ) {
        let ctx = self.clone();
        tokio::spawn(async move {
            let storages = match device_storages(&ctx.env.env, physical_device_id).await {
                Ok(storages) => storages,
                Err(e) => {
                    tracing::warn!(reason, error = %e, "Recovery export: could not list this device's storages");
                    return;
                }
            };
            let state = match ctx.env.store.load(ctx.user_id).await {
                Ok(state) => state,
                Err(e) => {
                    tracing::warn!(reason, error = %e, "Recovery export: state unavailable");
                    return;
                }
            };
            let storages = pick(storages, &state);
            let outcomes = export_storages(&ctx.env, &ctx.dek, ctx.user_id, &storages).await;
            log_outcomes(&outcomes, reason);
        });
    }
}

/// Every storage of the device: used after GC and by the explicit command.
pub fn all_storages(
    storages: Vec<Uuid>,
    _: &cloudless_core::model::recovery_export::RecoveryExportState,
) -> Vec<Uuid> {
    storages
}

/// Storages without a successful export yet: used after unlock.
pub fn missing_storages(
    storages: Vec<Uuid>,
    state: &cloudless_core::model::recovery_export::RecoveryExportState,
) -> Vec<Uuid> {
    storages_without_export(&storages, state)
}

/// The storages this device has backup configs on.
pub async fn device_storages(env: &AppEnv, physical_device_id: String) -> AppResult<Vec<Uuid>> {
    let configs = env
        .backup_config_api()
        .list_with_remote_storage(ListBackupConfigWithRemoteStorageRequest { physical_device_id })
        .await?;
    Ok(storages_for_device(&configs.list))
}

/// Logs export outcomes: storage ids and statuses only, never names or keys.
fn log_outcomes(outcomes: &[(Uuid, ExportOutcome)], reason: &'static str) {
    for (storage_id, outcome) in outcomes {
        match outcome {
            ExportOutcome::Failed { message } => {
                tracing::warn!(%storage_id, reason, error = %message, "Recovery export failed")
            }
            other => tracing::info!(%storage_id, reason, outcome = ?other, "Recovery export"),
        }
    }
}

/// After the device is resolved on unlock: exports this device's storages
/// that have no successful export yet. Skipped on a restore-only (replaced)
/// computer, which no longer backs up. Returns at once.
pub(crate) async fn export_missing_after_unlock(
    state: &AppState,
    physical_device_id: TauriResult<String>,
) {
    if state.restore_only.load(std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let Ok(physical_device_id) = physical_device_id else {
        return;
    };
    if let Some(ctx) = ExportContext::capture(state).await {
        ctx.spawn_for_device(physical_device_id, "unlock", missing_storages);
    }
}

#[cfg(test)]
mod tests {
    //! The pickers decide what each trigger exports; the env must share the
    //! app's single-flight registry.
    use std::collections::BTreeMap;

    use super::*;
    use api_types::recovery_export::RecoveryExportStatus;
    use cloudless_core::model::recovery_export::{RecoveryExportState, StorageExportRecord};

    /// A state where `done` has a written index and `failed` never succeeded.
    fn state_with(done: Uuid, failed: Uuid) -> RecoveryExportState {
        let mut storages = BTreeMap::new();
        storages.insert(
            done,
            StorageExportRecord {
                status: Some(RecoveryExportStatus::Ready),
                last_success_at: Some(Default::default()),
                ..Default::default()
            },
        );
        storages.insert(
            failed,
            StorageExportRecord {
                status: Some(RecoveryExportStatus::Failed),
                ..Default::default()
            },
        );
        RecoveryExportState {
            storages,
            ..Default::default()
        }
    }

    /// After unlock, only storages never exported successfully are exported;
    /// after GC (or on request) every storage of the device is.
    #[test]
    fn pickers_choose_the_right_storages() {
        let (done, failed, new) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        let state = state_with(done, failed);
        let device = vec![done, failed, new];

        let mut missing = missing_storages(device.clone(), &state);
        missing.sort();
        let mut expected = vec![failed, new];
        expected.sort();
        assert_eq!(missing, expected);
        assert_eq!(all_storages(device.clone(), &state), device);
    }
}
