use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "app.tauri.folderpicker";

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_folder_picker);

pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> crate::Result<FolderPicker<R>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "FolderPickerPlugin")?;
    #[cfg(target_os = "ios")]
    let handle = api.register_ios_plugin(init_plugin_folder_picker)?;
    Ok(FolderPicker(handle))
}

/// Access to the folder picker APIs.
#[derive(Debug)]
pub struct FolderPicker<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Clone for FolderPicker<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R: Runtime> FolderPicker<R> {
    /// Opens the native folder picker and returns what it ended with: a
    /// readable absolute folder path, a cancel, or why the pick cannot be
    /// used (never a `content://` string). Blocks until the user is done.
    pub fn pick_folder(&self) -> crate::Result<crate::PickedFolder> {
        let reply = self
            .0
            .run_mobile_plugin::<crate::PickReply>("pickFolder", ())?;
        Ok(crate::interpret_pick(reply))
    }

    /// Reports whether picked folders can be read: Android "All files
    /// access" (granted below Android 11), always granted on iOS.
    pub fn folder_access_status(&self) -> crate::Result<crate::AccessStatus> {
        Ok(self
            .0
            .run_mobile_plugin::<crate::AccessStatus>("folderAccessStatus", ())?)
    }

    /// Opens the system "All files access" page for this app (Android).
    /// Returns the plugin's error on iOS, where there is no such page.
    pub fn open_folder_access_settings(&self) -> crate::Result<()> {
        self.0
            .run_mobile_plugin::<serde_json::Value>("openFolderAccessSettings", ())?;
        Ok(())
    }

    /// Reports where shared storage lives (primary root, Downloads, mounted
    /// SD cards) for the "Photos & videos" preset. Android only; the iOS
    /// plugin has no such command and returns its error.
    pub fn media_roots(&self) -> crate::Result<crate::MediaRoots> {
        Ok(self
            .0
            .run_mobile_plugin::<crate::MediaRoots>("mediaRoots", ())?)
    }

    /// Reports the photo-location permission (Android `ACCESS_MEDIA_LOCATION`).
    /// Android only; the iOS plugin has no such command and returns its error.
    pub fn media_location_status(
        &self,
    ) -> crate::Result<api_types::phone_media::MediaLocationStatus> {
        let reply = self
            .0
            .run_mobile_plugin::<crate::MediaLocationReply>("mediaLocationStatus", ())?;
        Ok(crate::media_location_status(reply))
    }

    /// Asks for the photo-location permission once (the system dialog) and
    /// returns the new status. Blocks until the dialog closes. Android only.
    pub fn request_media_location(
        &self,
    ) -> crate::Result<api_types::phone_media::MediaLocationStatus> {
        let reply = self
            .0
            .run_mobile_plugin::<crate::MediaLocationReply>("requestMediaLocation", ())?;
        Ok(crate::media_location_status(reply))
    }

    /// Opens this app's page in the system Settings (Android App info).
    pub fn open_app_settings(&self) -> crate::Result<()> {
        self.0
            .run_mobile_plugin::<serde_json::Value>("openAppSettings", ())?;
        Ok(())
    }

    /// Restores security-scoped access to previously bookmarked folders
    /// (iOS; Android has none). Returns the folders whose access could not
    /// be restored; bookmarks that no longer resolve are removed natively.
    pub fn restore_access(&self) -> crate::Result<Vec<String>> {
        let reply = self
            .0
            .run_mobile_plugin::<crate::RestoreReply>("restoreAccess", ())?;
        Ok(reply.failed)
    }
}
