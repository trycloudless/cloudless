//! Phone features the app needs from the OS, with no third-party plugin:
//! opening and sharing restored files and sharing the recovery key.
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

mod error;
mod file_path;
mod models;

pub use error::{Error, Result};
pub use file_path::{validate_file, validate_share_text, FileProblem, MAX_SHARE_TEXT_BYTES};
pub use models::{interpret_action, ActionProblem, ActionReply, Outcome, PathArgs, TextArgs};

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
