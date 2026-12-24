//! Phone features the app needs from the OS, with no third-party plugin:
//! opening and sharing restored files, sharing the recovery key, the network
//! type (Wi-Fi or mobile data), the device model and OS version, and the
//! privacy screen and sensitive clipboard used while the recovery key shows,
//! keeping the screen on during a backup, and the media scan after a
//! restore (Android).
//!
//! The Kotlin and Swift code stays thin: it only calls the OS and replies
//! with a typed result. Everything that can be decided without a phone
//! (path checks, reply decoding, user messages) lives in Rust here, so it is
//! unit tested on the host.

use tauri::{
    plugin::{Builder, TauriPlugin},
    Runtime,
};

#[cfg(mobile)]
mod mobile;

mod device_info;
mod error;
mod file_path;
mod media_scan;
mod models;
mod sensitive;

pub use device_info::{
    interpret_device_info, sanitize_label, DeviceInfo, DeviceInfoReply, NetworkReply, NetworkType,
    MAX_LABEL_CHARS,
};
pub use error::{Error, Result};
pub use file_path::{validate_file, validate_share_text, FileProblem, MAX_SHARE_TEXT_BYTES};
pub use media_scan::{
    is_shared_storage_path, media_scan_batches, ScanArgs, ScanReply, MEDIA_SCAN_BATCH,
};
pub use models::{
    interpret_action, interpret_action_reply, ActionProblem, ActionReply, Outcome, PathArgs,
    TextArgs,
};
pub use sensitive::{
    clear_delay_secs, ClearArgs, ClearReply, ClipArgs, ToggleArgs, CLIPBOARD_LABEL,
    DEFAULT_CLEAR_SECS, MAX_CLEAR_SECS, MIN_CLEAR_SECS,
};

#[cfg(mobile)]
pub use mobile::CloudlessDevice;

/// Initializes the plugin. On phones it registers the native code and
/// manages a [`CloudlessDevice`] handle; elsewhere it does nothing (the app
/// only registers it on phones).
pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("cloudless-device")
        .setup(|app, api| {
            #[cfg(mobile)]
            {
                use tauri::Manager;
                let device = mobile::init(app, api)?;
                app.manage(device);
            }
            #[cfg(not(mobile))]
            let _ = (app, api);
            Ok(())
        })
        .build()
}
