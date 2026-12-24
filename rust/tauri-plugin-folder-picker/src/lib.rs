use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

#[cfg(mobile)]
mod mobile;

mod error;
mod media_folders;
mod media_location;
mod models;
mod tree_path;

pub use error::{Error, Result};
pub use media_folders::{
    discover_media_folders, existing_media_folders, measure_folder, media_folder_candidates,
    FolderSize, MediaFolder, MediaFolderCandidate, MediaFolderKind, MediaRoots, MEASURE_ENTRY_CAP,
};
pub use media_location::{
    media_location_state, media_location_status, MediaLocationReply, MediaLocationState,
    MediaLocationStatus, MEDIA_LOCATION_MIN_SDK,
};
pub use models::{
    interpret_pick, AccessStatus, PickReply, PickedFolder, RestoreReply, TreeDocument,
};
pub use tree_path::{
    resolve_tree_document, validate_folder_path, PickProblem, StorageRoots, DOWNLOADS_AUTHORITY,
    EXTERNAL_STORAGE_AUTHORITY,
};

#[cfg(mobile)]
pub use mobile::FolderPicker;

/// Initializes the plugin.
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("folder-picker")
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                use tauri::Manager;
                let folder_picker = mobile::init(app, api)?;
                app.manage(folder_picker);
            }
            #[cfg(not(mobile))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}
