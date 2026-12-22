//! Data behind the phone Backups tab that the Files tab doesn't already hold.
//!
//! The folder list itself comes from [`super::files_store::FilesStore`]: both
//! tabs show the same `list_all_backup_configs` result, so it loads once and
//! a change made on the Backups tab (rename, on/off) shows in Files too. This
//! store adds the folders that can't be read with this account's key (the
//! banner on 22 and screen 28) and the "files protected" counts.

use std::collections::HashMap;

use api_types::backup_config::UnreadableBackupConfig;
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::copy::unreadable_load_error;
use crate::components::main_layout::backup_config_actions::list_unreadable_backup_configs;
use crate::components::main_layout::backup_folder_model::fetch_protected_count;
use crate::state::LoadState;

/// Shared state of the Backups tab. `Copy`: every field is a signal handle.
#[derive(Clone, Copy)]
pub struct BackupsStore {
    /// Folders encrypted with another key (`list_unreadable_backup_configs`).
    pub unreadable: RwSignal<LoadState<Vec<UnreadableBackupConfig>>>,
    /// "N files protected" per folder of this phone, from the local index.
    /// A folder is missing while its count loads or when the lookup failed.
    pub protected: RwSignal<HashMap<Uuid, u64>>,
    /// Set once the unreadable list was requested.
    unreadable_started: StoredValue<bool>,
}

impl BackupsStore {
    /// An empty store; nothing loads until a screen asks.
    pub fn new() -> Self {
        Self {
            unreadable: RwSignal::new(LoadState::Loading),
            protected: RwSignal::new(HashMap::new()),
            unreadable_started: StoredValue::new(false),
        }
    }

    /// The store from context. Logs and returns `None` outside the shell.
    pub fn from_context() -> Option<Self> {
        let store = use_context::<Self>();
        if store.is_none() {
            leptos::logging::error!("BackupsStore context missing");
        }
        store
    }

    /// Load the unreadable folders unless they are loaded or loading.
    pub fn ensure_unreadable(&self) {
        let loading_or_ready = self.unreadable_started.get_value()
            && self.unreadable.with_untracked(|u| u.error().is_none());
        if !loading_or_ready {
            self.load_unreadable();
        }
    }

    /// Load the unreadable folders (first show, Retry, after turning one
    /// off). A failure is kept so screen 28 shows it with Retry; the banner
    /// on 22 just stays hidden, as on desktop.
    pub fn load_unreadable(&self) {
        let store = *self;
        store.unreadable_started.set_value(true);
        let load_unreadable = move || {
            store.unreadable.set(LoadState::Loading);
            spawn_local(async move {
                let result = list_unreadable_backup_configs().await;
                if let Err(e) = &result {
                    leptos::logging::warn!("Backups: couldn't load unreadable folders: {e}");
                }
                let _ = store.unreadable.try_set(LoadState::from_result(
                    result.map_err(|reason| unreadable_load_error(&reason)),
                ));
            });
        };
        load_unreadable();
    }

    /// Ask the local index how many files of each folder are protected. Run
    /// when the list shows and again when a backup stops, so the numbers
    /// follow the runs (same rule as the desktop folder card).
    pub fn refresh_protected(&self, config_ids: Vec<Uuid>) {
        let protected = self.protected;
        for id in config_ids {
            spawn_local(async move {
                let count = fetch_protected_count(id).await;
                let _ = protected.try_update(|map| match count {
                    Some(n) => {
                        map.insert(id, n);
                    }
                    None => {
                        map.remove(&id);
                    }
                });
            });
        }
    }
}

impl Default for BackupsStore {
    fn default() -> Self {
        Self::new()
    }
}
