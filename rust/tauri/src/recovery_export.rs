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
use tokio::sync::RwLock;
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
    /// The app's signed-in account (`AppState::signed_in_user`), read before
    /// every server call group and storage write of an export.
    signed_in_user: Arc<RwLock<Option<Uuid>>>,
}

impl DesktopRecoveryExportEnv {
    /// The export env for this app. `flights` must be the app's one registry
    /// (cloned from [`AppState`]) so two exports of a storage never overlap;
    /// `signed_in_user` must be the app's signed-in account cell, so an export
    /// sees a sign-out or account switch at once.
    pub fn new(
        env: Arc<AppEnv>,
        data_dir: &std::path::Path,
        flights: ExportFlights,
        signed_in_user: Arc<RwLock<Option<Uuid>>>,
    ) -> Self {
        let opener = RemoteStorageOpener::new(env.remote_storage_client().clone());
        Self {
            env,
            store: JsonFileRecoveryExportState::new(data_dir),
            opener,
            flights,
            signed_in_user,
        }
    }

    /// The export env of the running app.
    pub fn of(state: &AppState) -> Self {
        Self::new(
            state.env.clone(),
            &state.data_dir,
            state.recovery_export_flights.clone(),
            state.signed_in_user.clone(),
        )
    }

    /// True while `user_id` is still the signed-in account.
    async fn is_signed_in(&self, user_id: Uuid) -> bool {
        self.current_user().await == Some(user_id)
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
    /// A local read of the app's signed-in account; no server call.
    async fn current_user(&self) -> Option<Uuid> {
        *self.signed_in_user.read().await
    }
}

/// What a background export needs from the session: the env, the account and
/// its key. Captured when the trigger fires, so a later lock does not matter
/// to an export already started. A sign-out or switch to another account does:
/// the spawned task checks the account before it starts, and the core writer
/// checks it again before every server call group and storage write.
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
            if !ctx.still_signed_in(reason).await {
                return;
            }
            let outcomes = export_storages(&ctx.env, &ctx.dek, ctx.user_id, &storages).await;
            log_outcomes(&outcomes, reason);
        });
    }

    /// True while the captured account is still signed in. A trigger queued
    /// for one account must not start (or even list storages) after a
    /// sign-out or another account's sign-in; logs the trigger only.
    async fn still_signed_in(&self, reason: &'static str) -> bool {
        let signed_in = self.env.is_signed_in(self.user_id).await;
        if !signed_in {
            tracing::info!(
                reason,
                "Recovery export not started: the signed-in account changed"
            );
        }
        signed_in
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
            if !ctx.still_signed_in(reason).await {
                return;
            }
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

    /// A trigger captured for account A that only runs after account B signed
    /// in (or after sign-out) does not start: the spawned task's check says
    /// no, and the core writer, run anyway, returns `AccountChanged` for every
    /// storage before any server or storage call and writes no state file.
    /// The env points at a closed localhost port, so any HTTP call would fail
    /// rather than reach a server; none is made.
    #[tokio::test]
    async fn queued_trigger_does_not_run_for_a_signed_out_account() {
        let data_dir = std::env::temp_dir().join(format!("rec-export-{}", Uuid::now_v7()));
        let index =
            cloudless_core::adapters::sqlite_local_index::SqliteLocalIndex::open_in_memory()
                .await
                .expect("in-memory index");
        let app_env = Arc::new(AppEnv::new(
            url::Url::parse("http://127.0.0.1:9/").expect("url"),
            index,
        ));
        let (account_a, account_b) = (Uuid::now_v7(), Uuid::now_v7());
        let signed_in = Arc::new(RwLock::new(Some(account_a)));
        let ctx = ExportContext {
            env: DesktopRecoveryExportEnv::new(
                app_env,
                &data_dir,
                ExportFlights::new(),
                signed_in.clone(),
            ),
            user_id: account_a,
            dek: Dek::generate().expect("dek"),
        };
        assert!(ctx.still_signed_in("test").await, "A is signed in");

        // B signs in before the queued trigger for A runs.
        *signed_in.write().await = Some(account_b);
        assert!(!ctx.still_signed_in("test").await);
        let storages = [Uuid::now_v7(), Uuid::now_v7()];
        let outcomes = export_storages(&ctx.env, &ctx.dek, ctx.user_id, &storages).await;
        assert!(outcomes
            .iter()
            .all(|(_, outcome)| *outcome == ExportOutcome::AccountChanged));

        // Signed out entirely: same answer.
        *signed_in.write().await = None;
        assert!(!ctx.still_signed_in("test").await);

        assert!(!data_dir.exists(), "no state file for either account");
    }
}
