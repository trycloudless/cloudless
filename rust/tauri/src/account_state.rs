//! Local state that belongs to the signed-in account.
//!
//! Several accounts can be used on one computer. What each one keeps locally:
//!
//! | State | Scope |
//! |---|---|
//! | Local file index (`accounts/<user id>/local_index.db`) | per account |
//! | Auto-backup schedule (`auto-backup.json`, key `settings.<user id>`) | per account |
//! | Recovery export state (`accounts/<user id>/recovery-export.json`, see [`crate::recovery_export`]) | per account |
//! | "Recovery without CloudLess" notice seen (`accounts/<user id>/recovery-notice.json`, see [`crate::recovery_notice`]) | per account |
//! | Biometric enrolment (`biometric.json` + keychain, see [`crate::biometric`]) | per account (and server, app) |
//! | Tray config names and last-backup line (memory) | per session, cleared on lock / sign-out / sign-in |
//! | Keys, device id, restore-only, running jobs, tokens (memory) | per session, cleared on lock / sign-out / sign-in |
//! | Shared index of older builds (`local_index.db`) | read once to copy the signed-in account's rows, then renamed to `local_index.db.migrated-<date>` (never written or deleted) |
//! | Start at login, window, theme and date format, app logs, `device.json` (mobile device id) | per machine |
//!
//! The index is opened lazily, when a backup, the auto-backup scheduler or an
//! index rebuild starts (creating it on first use, see
//! [`cloudless_core::adapters::account_local_index`]). Sign-in, sign-out and
//! lock close it.

use std::{future::Future, path::Path, pin::Pin};

use cloudless_core::{
    adapters::{account_local_index::open_account_index, sqlite_local_index::SqliteLocalIndex},
    app_env::AppEnv,
    applications::config::application::list_all_backup_configs,
    model::base::AppResult,
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    error::{TauriError, TauriResult},
    models::{AppState, AutoBackupSettings},
    session_keys::NOT_SIGNED_IN_MESSAGE,
};

/// Shown when the signed-in account's local index can't be opened or created.
pub const INDEX_UNAVAILABLE_MESSAGE: &str = "CloudLess couldn't prepare this account's list of backed-up files on this computer, so backups can't run yet. Check your connection and try again. Restoring files still works.";

/// An env for long-running work (backups, index rebuilds) bound to the
/// signed-in account's local index, opening it first if needed (creating it,
/// with the account's rows from the shared index of older builds, on first use).
///
/// The signed-in account is read-locked throughout, so sign-in and sign-out
/// (which take the write lock first) wait, and the index bound is always the
/// signed-in account's. The bound env
/// stops working when the index is closed by lock, sign-out or sign-in, so the
/// work can never read or write another account's index.
pub(crate) async fn backup_env(state: &AppState) -> TauriResult<AppEnv> {
    let signed_in = state.signed_in_user.read().await;
    let user = (*signed_in).ok_or_else(|| TauriError::user_facing(NOT_SIGNED_IN_MESSAGE))?;
    open_index_for(state, user).await?;
    state.env.bound_to_account(user).await.map_err(|e| {
        tracing::error!("Local file index not usable for this account: {e}");
        TauriError::user_facing(INDEX_UNAVAILABLE_MESSAGE)
    })
}

/// Makes `user`'s index the open one. The caller holds the signed-in read lock.
///
/// The open and listing futures are boxed as `Send` with owned data: Tauri
/// command futures must be `Send` for every lifetime, which nested generic
/// futures borrowing `state` can't show to the compiler.
async fn open_index_for(state: &AppState, user: Uuid) -> TauriResult<()> {
    type OpenFuture = Pin<Box<dyn Future<Output = AppResult<SqliteLocalIndex>> + Send>>;
    type ListFuture = Pin<Box<dyn Future<Output = AppResult<Vec<Uuid>>> + Send>>;

    let data_dir = state.data_dir.clone();
    let env = state.env.clone();
    let open = move || -> OpenFuture {
        Box::pin(async move {
            let list_env = env.clone();
            let list = move || -> ListFuture {
                Box::pin(async move {
                    let configs = list_all_backup_configs(&*list_env).await?;
                    Ok(configs.list.into_iter().map(|c| c.config_id).collect())
                })
            };
            let (index, source) = open_account_index(&data_dir, user, list).await?;
            tracing::info!(?source, "Opened this account's local file index");
            Ok(index)
        })
    };
    let opened: Pin<Box<dyn Future<Output = AppResult<()>> + Send + '_>> =
        Box::pin(state.env.account_index().ensure_open_for(user, open));
    opened.await.map_err(|e| {
        tracing::error!("Couldn't open this account's local file index: {e}");
        TauriError::user_facing(INDEX_UNAVAILABLE_MESSAGE)
    })
}

/// Closes the local index (lock, sign-out, before sign-in), after operations in
/// flight finish.
pub(crate) async fn close_account_index(state: &AppState) {
    state.env.account_index().close().await;
}

// ── Auto-backup schedule, per account ──────────────────────────────

/// File name of the store that holds auto-backup schedules.
pub const AUTO_BACKUP_STORE: &str = "auto-backup.json";

/// Key of the single schedule saved by older builds, before schedules were per
/// account.
const LEGACY_AUTO_BACKUP_KEY: &str = "settings";

/// Key of `user`'s schedule.
fn auto_backup_key(user: Uuid) -> String {
    format!("{LEGACY_AUTO_BACKUP_KEY}.{user}")
}

/// A small key/value store (the Tauri store plugin in the app, a map in tests).
pub trait KeyValueStore {
    /// Reads a value.
    fn get(&self, key: &str) -> Option<Value>;
    /// Sets a value in memory; [`KeyValueStore::save`] writes it to disk.
    fn set(&self, key: &str, value: Value);
    /// Deletes a value in memory.
    fn delete(&self, key: &str);
    /// Writes the store to disk.
    fn save(&self) -> Result<(), String>;
}

/// `user`'s auto-backup schedule, if saved.
///
/// The single schedule an older build saved belongs to whoever used the app
/// then, which in practice is the first account to sign in after the update. That
/// account takes it over (it moves to the account's key, saved at once), so it is
/// never applied to a second account.
pub fn load_auto_backup(store: &impl KeyValueStore, user: Uuid) -> Option<AutoBackupSettings> {
    let key = auto_backup_key(user);
    if let Some(value) = store.get(&key) {
        return parse_settings(value);
    }
    let legacy = store.get(LEGACY_AUTO_BACKUP_KEY)?;
    store.set(&key, legacy.clone());
    store.delete(LEGACY_AUTO_BACKUP_KEY);
    if let Err(e) = store.save() {
        // Put it back as it was; the next load tries again.
        tracing::warn!("Couldn't save the auto-backup schedule for this account: {e}");
        store.delete(&key);
        store.set(LEGACY_AUTO_BACKUP_KEY, legacy);
        return None;
    }
    tracing::info!("This account took over the auto-backup schedule saved by an earlier version");
    parse_settings(legacy)
}

/// Saves `user`'s auto-backup schedule. Other accounts' schedules are untouched.
pub fn save_auto_backup(
    store: &impl KeyValueStore,
    user: Uuid,
    settings: &AutoBackupSettings,
) -> TauriResult<()> {
    let value = serde_json::to_value(settings)
        .map_err(|e| TauriError::from(format!("Failed to serialize settings: {e}")))?;
    store.set(&auto_backup_key(user), value);
    store
        .save()
        .map_err(|e| TauriError::from(format!("Failed to save auto-backup store: {e}")))
}

/// Turns `user`'s saved auto-backup off because the account's capabilities no
/// longer include scheduled backups. The chosen interval is kept, so turning it
/// back on later (when allowed again) starts from the user's choice.
///
/// Returns the settings now saved, or `None` when nothing changed (no schedule
/// saved, or already off). Other accounts' schedules are untouched.
pub fn turn_off_auto_backup(
    store: &impl KeyValueStore,
    user: Uuid,
) -> TauriResult<Option<AutoBackupSettings>> {
    let Some(saved) = load_auto_backup(store, user) else {
        return Ok(None);
    };
    if !saved.enabled {
        return Ok(None);
    }
    let off = AutoBackupSettings {
        enabled: false,
        interval_minutes: saved.interval_minutes,
    };
    save_auto_backup(store, user, &off)?;
    Ok(Some(off))
}

/// Parses a saved schedule; an unreadable one counts as not saved.
fn parse_settings(value: Value) -> Option<AutoBackupSettings> {
    match serde_json::from_value(value) {
        Ok(s) => Some(s),
        Err(e) => {
            tracing::warn!("Ignoring unreadable auto-backup schedule: {e}");
            None
        }
    }
}

/// [`KeyValueStore`] on `tauri-plugin-store`.
pub struct PluginKeyValueStore<R: tauri::Runtime>(pub std::sync::Arc<tauri_plugin_store::Store<R>>);

impl<R: tauri::Runtime> PluginKeyValueStore<R> {
    /// Opens the store file `path` in the app's data directory.
    pub fn open(app: &tauri::AppHandle<R>, path: &str) -> TauriResult<Self> {
        use tauri_plugin_store::StoreExt;
        app.store(path)
            .map(Self)
            .map_err(|e| TauriError::from(format!("Failed to open {path}: {e}")))
    }
}

impl<R: tauri::Runtime> KeyValueStore for PluginKeyValueStore<R> {
    fn get(&self, key: &str) -> Option<Value> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: Value) {
        self.0.set(key.to_string(), value);
    }
    fn delete(&self, key: &str) {
        self.0.delete(key);
    }
    fn save(&self) -> Result<(), String> {
        self.0.save().map_err(|e| e.to_string())
    }
}

/// The app's data directory for local state: `CLOUDLESS_DATA_DIR` when set
/// (e2e tests and the sanity runner use it to stay away from real data),
/// otherwise `default`.
pub fn data_dir_from_env(default: impl FnOnce() -> std::path::PathBuf) -> std::path::PathBuf {
    resolve_data_dir(data_dir_env_value().as_deref(), default)
}

/// [`data_dir_from_env`] with the variable passed in, for tests.
fn resolve_data_dir(
    override_dir: Option<&std::ffi::OsStr>,
    default: impl FnOnce() -> std::path::PathBuf,
) -> std::path::PathBuf {
    data_dir_override(override_dir).unwrap_or_else(default)
}

/// The data directory override from the raw `CLOUDLESS_DATA_DIR` value: the
/// path when it is set and non-empty, otherwise `None`.
///
/// The one place that decides whether the override applies, shared by the data
/// directory ([`resolve_data_dir`]) and the log destination
/// ([`crate::logging::log_destination_for`]) so they can never disagree.
pub fn data_dir_override(raw: Option<&std::ffi::OsStr>) -> Option<std::path::PathBuf> {
    match raw {
        Some(dir) if !dir.is_empty() => Some(Path::new(dir).to_path_buf()),
        _ => None,
    }
}

/// The raw `CLOUDLESS_DATA_DIR` value from the process environment.
pub fn data_dir_env_value() -> Option<std::ffi::OsString> {
    std::env::var_os("CLOUDLESS_DATA_DIR")
}

#[cfg(test)]
mod tests {
    //! Per-account auto-backup schedules and the data directory override. The
    //! index itself is tested in `cloudless_core::adapters::account_local_index`.
    use super::*;
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        path::PathBuf,
    };

    /// In-memory store; `fail_save` makes `save` fail.
    #[derive(Default)]
    struct FakeStore {
        map: RefCell<HashMap<String, Value>>,
        fail_save: Cell<bool>,
    }

    impl KeyValueStore for FakeStore {
        fn get(&self, key: &str) -> Option<Value> {
            self.map.borrow().get(key).cloned()
        }
        fn set(&self, key: &str, value: Value) {
            self.map.borrow_mut().insert(key.into(), value);
        }
        fn delete(&self, key: &str) {
            self.map.borrow_mut().remove(key);
        }
        fn save(&self) -> Result<(), String> {
            if self.fail_save.get() {
                Err("disk full".into())
            } else {
                Ok(())
            }
        }
    }

    fn settings(enabled: bool, interval_minutes: u64) -> AutoBackupSettings {
        AutoBackupSettings {
            enabled,
            interval_minutes,
        }
    }

    /// The account lost scheduled backups: its saved schedule is turned off, the
    /// chosen interval is kept, and another account's schedule is not touched.
    #[test]
    fn turn_off_auto_backup_disables_only_that_account() {
        let store = FakeStore::default();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        save_auto_backup(&store, a, &settings(true, 240)).unwrap();
        save_auto_backup(&store, b, &settings(true, 30)).unwrap();

        let saved = turn_off_auto_backup(&store, a).unwrap().unwrap();
        assert!(!saved.enabled);
        assert_eq!(saved.interval_minutes, 240, "the user's interval is kept");

        let a_now = load_auto_backup(&store, a).unwrap();
        assert!(!a_now.enabled);
        assert_eq!(a_now.interval_minutes, 240);
        assert!(
            load_auto_backup(&store, b).unwrap().enabled,
            "B is untouched"
        );
    }

    /// Nothing to turn off (no schedule saved, or already off): reports `None` so
    /// the caller does not tell the UI about a change that did not happen.
    #[test]
    fn turn_off_auto_backup_without_an_enabled_schedule_changes_nothing() {
        let store = FakeStore::default();
        let user = Uuid::now_v7();
        assert!(turn_off_auto_backup(&store, user).unwrap().is_none());
        assert!(load_auto_backup(&store, user).is_none(), "nothing is saved");

        save_auto_backup(&store, user, &settings(false, 60)).unwrap();
        assert!(turn_off_auto_backup(&store, user).unwrap().is_none());
    }

    /// Saving fails (disk full): the error is returned, not swallowed.
    #[test]
    fn turn_off_auto_backup_reports_a_failed_save() {
        let store = FakeStore::default();
        let user = Uuid::now_v7();
        save_auto_backup(&store, user, &settings(true, 60)).unwrap();
        store.fail_save.set(true);
        assert!(turn_off_auto_backup(&store, user).is_err());
    }

    /// A and B keep separate schedules: B turning auto-backup on doesn't turn it
    /// on for A, and A has none until it saves one.
    #[test]
    fn schedules_are_per_account() {
        let store = FakeStore::default();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        save_auto_backup(&store, b, &settings(true, 30)).unwrap();
        assert!(load_auto_backup(&store, a).is_none());
        save_auto_backup(&store, a, &settings(false, 60)).unwrap();
        assert!(!load_auto_backup(&store, a).unwrap().enabled);
        let b_settings = load_auto_backup(&store, b).unwrap();
        assert!(b_settings.enabled);
        assert_eq!(b_settings.interval_minutes, 30);
    }

    /// The schedule of an older build goes to the first account that loads it,
    /// and only to that one.
    #[test]
    fn legacy_schedule_goes_to_first_account_only() {
        let store = FakeStore::default();
        store.set(
            LEGACY_AUTO_BACKUP_KEY,
            serde_json::json!({"enabled": true, "interval_minutes": 15}),
        );
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());

        let got = load_auto_backup(&store, a).unwrap();
        assert!(got.enabled);
        assert_eq!(got.interval_minutes, 15);
        assert!(store.get(LEGACY_AUTO_BACKUP_KEY).is_none());
        assert!(load_auto_backup(&store, b).is_none(), "B never gets it");
        assert!(load_auto_backup(&store, a).unwrap().enabled, "A keeps it");
    }

    /// If taking over the old schedule can't be saved, nothing changes and no
    /// schedule is returned (so nothing starts on an unsaved decision).
    #[test]
    fn legacy_takeover_is_undone_when_save_fails() {
        let store = FakeStore::default();
        let legacy = serde_json::json!({"enabled": true, "interval_minutes": 15});
        store.set(LEGACY_AUTO_BACKUP_KEY, legacy.clone());
        store.fail_save.set(true);
        let a = Uuid::now_v7();
        assert!(load_auto_backup(&store, a).is_none());
        assert_eq!(store.get(LEGACY_AUTO_BACKUP_KEY), Some(legacy));
        assert!(store.get(&auto_backup_key(a)).is_none());
    }

    /// An unreadable saved schedule counts as none.
    #[test]
    fn unreadable_schedule_is_ignored() {
        let store = FakeStore::default();
        let a = Uuid::now_v7();
        store.set(&auto_backup_key(a), serde_json::json!("garbage"));
        assert!(load_auto_backup(&store, a).is_none());
    }

    /// Store keys hold the account id, never anything else about the account.
    #[test]
    fn schedule_key_uses_account_id() {
        let a = Uuid::from_u128(5);
        assert_eq!(
            auto_backup_key(a),
            "settings.00000000-0000-0000-0000-000000000005"
        );
    }

    /// CLOUDLESS_DATA_DIR overrides the base directory; empty or unset uses the
    /// default.
    #[test]
    fn data_dir_override_sets_base_dir() {
        let default = || PathBuf::from("/default/cloudless");
        assert_eq!(
            resolve_data_dir(Some(std::ffi::OsStr::new("/tmp/e2e")), default),
            PathBuf::from("/tmp/e2e")
        );
        assert_eq!(
            resolve_data_dir(Some(std::ffi::OsStr::new("")), default),
            PathBuf::from("/default/cloudless")
        );
        assert_eq!(
            resolve_data_dir(None, default),
            PathBuf::from("/default/cloudless")
        );
    }

    /// The override helper itself: only a non-empty value counts, and the path is
    /// kept exactly as given (relative paths and spaces included).
    #[test]
    fn data_dir_override_only_for_non_empty_values() {
        use std::ffi::OsStr;
        assert_eq!(data_dir_override(None), None);
        assert_eq!(data_dir_override(Some(OsStr::new(""))), None);
        assert_eq!(
            data_dir_override(Some(OsStr::new("rel/dir"))),
            Some(PathBuf::from("rel/dir"))
        );
        assert_eq!(
            data_dir_override(Some(OsStr::new("/tmp/with space"))),
            Some(PathBuf::from("/tmp/with space"))
        );
    }
}
