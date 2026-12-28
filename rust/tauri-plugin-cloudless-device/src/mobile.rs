//! The phone side of the plugin: registers the Kotlin / Swift code and
//! forwards calls to it. Every call blocks until the native code replies, so
//! callers run it on a blocking thread.

use api_types::phone_media::{MediaScanRequest, MediaScanResponse};
use serde::de::DeserializeOwned;
use tauri::{
    plugin::{PluginApi, PluginHandle},
    AppHandle, Runtime,
};

use crate::device_info::{
    interpret_device_info, DeviceInfo, DeviceInfoReply, NetworkReply, NetworkType,
};
use crate::models::{interpret_action_reply, ActionReply, Outcome, PathArgs, TextArgs};
use crate::sensitive::{ClearArgs, ClearReply, ClipArgs, ToggleArgs, CLIPBOARD_LABEL};

#[cfg(target_os = "android")]
const PLUGIN_IDENTIFIER: &str = "app.tauri.cloudlessdevice";

#[cfg(target_os = "ios")]
tauri::ios_plugin_binding!(init_plugin_cloudless_device);

/// Registers the native plugin and returns the handle the app manages.
pub fn init<R: Runtime, C: DeserializeOwned>(
    _app: &AppHandle<R>,
    api: PluginApi<R, C>,
) -> crate::Result<CloudlessDevice<R>> {
    #[cfg(target_os = "android")]
    let handle = api.register_android_plugin(PLUGIN_IDENTIFIER, "CloudlessDevicePlugin")?;
    #[cfg(target_os = "ios")]
    let handle = api.register_ios_plugin(init_plugin_cloudless_device)?;
    Ok(CloudlessDevice(handle))
}

/// Access to the device plugin's native commands.
#[derive(Debug)]
pub struct CloudlessDevice<R: Runtime>(PluginHandle<R>);

impl<R: Runtime> Clone for CloudlessDevice<R> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<R: Runtime> CloudlessDevice<R> {
    /// Runs an action command and decodes its `{problem}` reply. The reply
    /// is decoded as optional so a `null` (bare resolve) counts as done
    /// instead of a decode error (see [`interpret_action_reply`]).
    fn action<A: serde::Serialize>(&self, command: &str, args: A) -> crate::Result<Outcome> {
        let reply = self
            .0
            .run_mobile_plugin::<Option<ActionReply>>(command, args)?;
        Ok(interpret_action_reply(reply))
    }

    /// Opens a file in the app the OS picks: Android `ACTION_VIEW` with a
    /// FileProvider URI and a read grant, iOS Quick Look. The path must be
    /// checked with [`crate::validate_file`] first.
    pub fn open_file(&self, path: String) -> crate::Result<Outcome> {
        self.action("openFile", PathArgs { path })
    }

    /// Opens the share sheet for a file: Android `ACTION_SEND` chooser with
    /// a read grant, iOS `UIActivityViewController`.
    pub fn share_file(&self, path: String) -> crate::Result<Outcome> {
        self.action("shareFile", PathArgs { path })
    }

    /// Opens the share sheet for plain text (the recovery key's "Save to
    /// Files / share"). No file is written: the text goes to the sheet only.
    pub fn share_text(&self, text: String) -> crate::Result<Outcome> {
        self.action("shareText", TextArgs { text })
    }

    /// Shows a folder in the system files app: Android opens the Downloads
    /// screen, iOS opens the folder in Files. The path must be a folder the
    /// app restores to.
    pub fn show_folder(&self, path: String) -> crate::Result<Outcome> {
        self.action("showFolder", PathArgs { path })
    }

    /// The kind of network in use right now, read once (no listener):
    /// Android `ConnectivityManager`, iOS a one-shot `NWPathMonitor`.
    pub fn network_type(&self) -> crate::Result<NetworkType> {
        let reply = self
            .0
            .run_mobile_plugin::<NetworkReply>("networkType", ())?;
        Ok(NetworkType::from_code(&reply.kind))
    }

    /// The device model and OS version, cleaned for display. Android sends
    /// `Build.MODEL`; iOS sends only "iPhone" or "iPad". No serial number,
    /// IMEI or advertising id is read.
    pub fn device_info(&self) -> crate::Result<DeviceInfo> {
        let reply = self
            .0
            .run_mobile_plugin::<DeviceInfoReply>("deviceInfo", ())?;
        Ok(interpret_device_info(reply))
    }

    /// Turns the privacy screen on or off: Android `FLAG_SECURE` (no
    /// screenshots, blank in recents), iOS an opaque cover over the app while it is
    /// not active (iOS cannot block screenshots).
    pub fn set_privacy_screen(&self, enabled: bool) -> crate::Result<()> {
        self.0
            .run_mobile_plugin::<serde_json::Value>("setPrivacyScreen", ToggleArgs { enabled })?;
        Ok(())
    }

    /// Copies text marked as sensitive: Android `EXTRA_IS_SENSITIVE` (API 33+,
    /// hides the preview), iOS local-only with an expiry of `expiry_secs`.
    pub fn copy_sensitive(&self, text: String, expiry_secs: u64) -> crate::Result<()> {
        self.0.run_mobile_plugin::<serde_json::Value>(
            "copySensitive",
            ClipArgs {
                text,
                expiry_secs,
                label: CLIPBOARD_LABEL.to_string(),
            },
        )?;
        Ok(())
    }

    /// Clears the clipboard if it still holds what [`Self::copy_sensitive`]
    /// put there; something the user copied since is left alone. Returns
    /// whether it was cleared.
    pub fn clear_sensitive_clipboard(&self) -> crate::Result<bool> {
        let reply = self.0.run_mobile_plugin::<ClearReply>(
            "clearSensitiveClipboard",
            ClearArgs {
                label: CLIPBOARD_LABEL.to_string(),
            },
        )?;
        Ok(reply.cleared)
    }

    /// Keeps the screen on (or lets it sleep again): Android
    /// `FLAG_KEEP_SCREEN_ON`, iOS `isIdleTimerDisabled`. Only the window's
    /// own flag is used, so the OS drops it when the app leaves the screen.
    pub fn set_keep_awake(&self, enabled: bool) -> crate::Result<()> {
        self.0
            .run_mobile_plugin::<serde_json::Value>("setKeepAwake", ToggleArgs { enabled })?;
        Ok(())
    }

    /// Hands one batch of restored files to the Android media scanner
    /// (`MediaScannerConnection.scanFile`) and waits for its answer, so
    /// Gallery lists them. Use [`crate::media_scan_batches`] for the paths;
    /// the reply has counts only. Android only: iOS has no such command.
    pub fn scan_media_files(&self, paths: Vec<String>) -> crate::Result<MediaScanResponse> {
        let reply = self.0.run_mobile_plugin::<Option<MediaScanResponse>>(
            "scanMediaFiles",
            MediaScanRequest { paths },
        )?;
        Ok(reply.unwrap_or_default())
    }
}
