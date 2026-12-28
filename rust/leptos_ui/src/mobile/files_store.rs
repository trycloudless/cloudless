//! Data behind the phone Files tab: the folder list, and the files and Bin of
//! the folder that is open.
//!
//! The shell provides one [`FilesStore`] for the whole signed-in session, so
//! drilling into sub-folders (each a pushed screen) and coming back does not
//! reload the folder; only opening another folder, or Retry, does. It calls the
//! same Tauri commands as the desktop file browser, with the same error texts.

use api_types::{
    backup_config::DecryptedBackupConfigWithRemoteStorage,
    gc::GetRetentionSettingsResponse,
    local_device::{DeviceSummary, ListAllDevicesResponse},
    remote_file_version::{BackedUpFile, ListBackedUpFilesResponse, ListBinVersionsResponse},
};
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::files_model::FILES_PAGE_SIZE;
use crate::components::common::{tauri_invoke, tauri_invoke_no_args, tauri_invoke_with_args};
use crate::components::main_layout::file_browser_model::{BinRetentionDays, ListFilesArgs};
use crate::state::LoadState;

/// Shared state of the Files tab. `Copy`: every field is a signal handle.
#[derive(Clone, Copy)]
pub struct FilesStore {
    /// Every backup folder of the account (`list_all_backup_configs`).
    pub configs: RwSignal<LoadState<Vec<DecryptedBackupConfigWithRemoteStorage>>>,
    /// The account's devices, to label other devices' folders. `None` when
    /// not loaded or failed: the folders still show, without those labels.
    pub devices: RwSignal<Option<Vec<DeviceSummary>>>,
    /// The folder whose files are loaded below.
    pub open_config: RwSignal<Option<Uuid>>,
    /// Loaded files of the open folder (every page, appended as they arrive).
    pub files: RwSignal<Vec<BackedUpFile>>,
    /// First page of the open folder: `Failed` shows the screen's error.
    pub files_load: RwSignal<LoadState<()>>,
    /// The server's file count for the open folder, from the first page.
    pub total_files: RwSignal<Option<i64>>,
    /// True while later pages are still loading.
    pub fetching: RwSignal<bool>,
    /// A later page failed: what loaded stays, and this says the list is
    /// incomplete, with Retry.
    pub page_error: RwSignal<Option<String>>,
    /// Cursor of the next page to fetch, kept for Retry.
    next_cursor: RwSignal<Option<Vec<u8>>>,
    /// The open folder's Bin.
    pub bin_files: RwSignal<Vec<BackedUpFile>>,
    /// Load state of the Bin (wireframe 21 shows its error on its own).
    pub bin_load: RwSignal<LoadState<()>>,
    /// Bin retention in days, for the "Move to Bin?" texts.
    pub bin_retention: RwSignal<Option<i32>>,
    /// Set once the folder list was requested, so remounting the tab while it
    /// loads does not request it again.
    configs_started: StoredValue<bool>,
    /// Bumped whenever another folder opens, so the pages of a folder the
    /// user already left are dropped instead of mixed in.
    generation: StoredValue<u64>,
}

impl FilesStore {
    /// An empty store; nothing loads until a screen asks.
    pub fn new() -> Self {
        Self {
            configs: RwSignal::new(LoadState::Loading),
            devices: RwSignal::new(None),
            open_config: RwSignal::new(None),
            files: RwSignal::new(Vec::new()),
            files_load: RwSignal::new(LoadState::Loading),
            total_files: RwSignal::new(None),
            fetching: RwSignal::new(false),
            page_error: RwSignal::new(None),
            next_cursor: RwSignal::new(None),
            bin_files: RwSignal::new(Vec::new()),
            bin_load: RwSignal::new(LoadState::Loading),
            bin_retention: RwSignal::new(None),
            configs_started: StoredValue::new(false),
            generation: StoredValue::new(0),
        }
    }

    /// Provide the store, and the Bin retention the shared "Move to Bin?"
    /// texts read, to every screen below the caller.
    pub fn provide(self) {
        provide_context(self);
        provide_context(BinRetentionDays(self.bin_retention));
    }

    /// The store from context. Logs and returns `None` outside the shell.
    pub fn from_context() -> Option<Self> {
        let store = use_context::<Self>();
        if store.is_none() {
            leptos::logging::error!("FilesStore context missing");
        }
        store
    }

    /// The folder with `config_id`, when the folder list has loaded it.
    pub fn config(&self, config_id: Uuid) -> Option<DecryptedBackupConfigWithRemoteStorage> {
        self.configs.with(|c| {
            c.ready()
                .and_then(|list| list.iter().find(|c| c.config_id == config_id).cloned())
        })
    }

    /// Load the folder list unless it is loaded or loading. A failed load is
    /// loaded again (the user came back to the tab).
    pub fn ensure_configs(&self) {
        let loading_or_ready = self.configs_started.get_value()
            && self.configs.with_untracked(|c| c.error().is_none());
        if !loading_or_ready {
            self.load_configs();
        }
    }

    /// Load the devices and the folder list (on first show and on Retry). A
    /// failure is kept in `configs` so the screen shows it with Retry, never
    /// "No folders".
    pub fn load_configs(&self) {
        let store = *self;
        store.configs_started.set_value(true);
        let load_configs = move || {
            store.configs.set(LoadState::Loading);
            spawn_local(async move {
                match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
                    Ok(resp) => {
                        let _ = store.devices.try_set(Some(resp.devices));
                    }
                    Err(e) => {
                        leptos::logging::warn!("Files: couldn't load the devices: {e}");
                        let _ = store.devices.try_set(None);
                    }
                }
                let result = tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                    "list_all_backup_configs",
                )
                .await;
                if let Err(e) = &result {
                    leptos::logging::error!("Files: failed to load configs: {e}");
                }
                let _ = store.configs.try_set(LoadState::from_result(
                    result.map_err(|e| format!("Couldn't load your backups. {}", e.user_message())),
                ));
            });
        };
        load_configs();
        store.load_bin_retention();
    }

    /// Bin retention for the "Move to Bin?" texts. A failure only makes those
    /// texts less specific, so it is logged rather than shown (as on desktop).
    fn load_bin_retention(&self) {
        let retention = self.bin_retention;
        spawn_local(async move {
            match tauri_invoke_no_args::<GetRetentionSettingsResponse>("get_retention_settings")
                .await
            {
                Ok(resp) => {
                    let _ = retention.try_set(Some(resp.bin_retention_days));
                }
                Err(e) => leptos::logging::warn!("Files: couldn't load Bin retention: {e}"),
            }
        });
    }

    /// Open folder `config_id`: load its first page, then every remaining page,
    /// and its Bin. Opening the folder that is already open (or loading) keeps
    /// what is there, so going back up from a sub-folder is instant.
    pub fn open(&self, config_id: Uuid) {
        if self.open_config.get_untracked() == Some(config_id)
            && self.files_load.with_untracked(|l| l.error().is_none())
        {
            return;
        }
        self.reload(config_id);
    }

    /// Load folder `config_id` from scratch (first open and Retry).
    pub fn reload(&self, config_id: Uuid) {
        let store = *self;
        let generation = store.generation.get_value() + 1;
        store.generation.set_value(generation);
        store.open_config.set(Some(config_id));
        store.files.set(Vec::new());
        store.total_files.set(None);
        store.next_cursor.set(None);
        store.page_error.set(None);
        store.bin_files.set(Vec::new());
        let open_folder = move || {
            store.files_load.set(LoadState::Loading);
            spawn_local(async move {
                let args = ListFilesArgs {
                    backup_config_id: config_id,
                    cursor: None,
                    limit: Some(FILES_PAGE_SIZE),
                };
                let result = tauri_invoke_with_args::<_, ListBackedUpFilesResponse>(
                    "list_backed_up_files",
                    &args,
                )
                .await;
                if store.generation.try_get_value() != Some(generation) {
                    return;
                }
                match result {
                    Ok(resp) => {
                        let _ = store.total_files.try_set(resp.total_files);
                        let _ = store.files.try_set(resp.files);
                        let more = resp.has_more.then_some(resp.next_cursor).flatten();
                        let _ = store.next_cursor.try_set(more);
                        let _ = store.files_load.try_set(LoadState::Ready(()));
                        store.fetch_rest(config_id, generation);
                    }
                    Err(e) => {
                        leptos::logging::error!("Files: failed to load files: {e}");
                        let _ = store.files_load.try_set(LoadState::Failed(format!(
                            "Couldn't load the files in this backup. {}",
                            e.user_message()
                        )));
                    }
                }
            });
        };
        open_folder();
        store.load_bin(config_id);
    }

    /// Fetch every page after the first. A failure keeps what loaded and sets
    /// `page_error`, so a cut-short tree is never mistaken for the whole backup.
    fn fetch_rest(&self, config_id: Uuid, generation: u64) {
        let store = *self;
        let Some(mut cursor) = store.next_cursor.get_untracked() else {
            return;
        };
        store.fetching.set(true);
        store.page_error.set(None);
        spawn_local(async move {
            loop {
                let args = ListFilesArgs {
                    backup_config_id: config_id,
                    cursor: Some(cursor.clone()),
                    limit: Some(FILES_PAGE_SIZE),
                };
                let result = tauri_invoke_with_args::<_, ListBackedUpFilesResponse>(
                    "list_backed_up_files",
                    &args,
                )
                .await;
                if store.generation.try_get_value() != Some(generation) {
                    return;
                }
                match result {
                    Ok(resp) => {
                        let _ = store.files.try_update(|f| f.extend(resp.files));
                        match resp.has_more.then_some(resp.next_cursor).flatten() {
                            Some(next) => {
                                let _ = store.next_cursor.try_set(Some(next.clone()));
                                cursor = next;
                            }
                            None => {
                                let _ = store.next_cursor.try_set(None);
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        leptos::logging::error!("Files: failed to load a later page: {e}");
                        let _ = store.page_error.try_set(Some(format!(
                            "Couldn't load the rest of the files, so this list is incomplete. {}",
                            e.user_message()
                        )));
                        break;
                    }
                }
            }
            let _ = store.fetching.try_set(false);
        });
    }

    /// Retry after a later page failed: continue from the saved cursor.
    pub fn retry_rest(&self) {
        if let Some(config_id) = self.open_config.get_untracked() {
            self.fetch_rest(config_id, self.generation.get_value());
        }
    }

    /// Load the open folder's Bin (on open and on the Bin screen's Retry). A
    /// failure is kept in `bin_load` for the Bin screen.
    pub fn load_bin(&self, config_id: Uuid) {
        let store = *self;
        let generation = store.generation.get_value();
        let load_bin = move || {
            store.bin_load.set(LoadState::Loading);
            spawn_local(async move {
                let result = tauri_invoke::<_, ListBinVersionsResponse>(
                    "list_bin_versions",
                    "backup_config_id",
                    config_id,
                )
                .await;
                if store.generation.try_get_value() != Some(generation) {
                    return;
                }
                if let Err(e) = &result {
                    leptos::logging::error!("Files: failed to load the bin: {e}");
                }
                match result {
                    Ok(resp) => {
                        let _ = store.bin_files.try_set(resp.files);
                        let _ = store.bin_load.try_set(LoadState::Ready(()));
                    }
                    Err(e) => {
                        let _ = store.bin_load.try_set(LoadState::Failed(format!(
                            "Couldn't load the bin for this backup. {}",
                            e.user_message()
                        )));
                    }
                }
            });
        };
        load_bin();
    }
}

impl Default for FilesStore {
    /// Same as [`FilesStore::new`].
    fn default() -> Self {
        Self::new()
    }
}
