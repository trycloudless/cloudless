//! What the app reports about itself for the About screen (`get_app_info`).
//!
//! Client-side only: the Tauri app fills it in and the Leptos UI shows it. It
//! never goes to the server. Kept here so the producer and the reader share one
//! definition instead of two hand-kept mirrors.

use serde::{Deserialize, Serialize};

/// Build channel of a debug build (`cargo build` without `--release`).
pub const CHANNEL_DEVELOPMENT: &str = "development";

/// Build channel of an optimised build (`cargo build --release`).
pub const CHANNEL_RELEASE: &str = "release";

/// Version, build and platform facts for the About screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppInfoResponse {
    /// The app version (`CARGO_PKG_VERSION` of the Tauri crate).
    pub version: String,
    /// [`CHANNEL_DEVELOPMENT`] or [`CHANNEL_RELEASE`].
    pub channel: String,
    /// The platform name `get_platform` reports (`macos`, `android`, ...).
    pub platform: String,
    /// The OS version with its name ("iOS 18.2", "Android 15"), as the phone
    /// app's device plugin reports it. `None` on desktop and when the plugin
    /// call fails.
    pub os_version: Option<String>,
    /// The device model ("iPhone", "iPad" or the Android model name), as the
    /// phone app's device plugin reports it. `None` on desktop and when the
    /// plugin call fails.
    pub model: Option<String>,
}

/// The build channel for a build with or without debug assertions. A function
/// of its input so tests can check both branches from one build.
pub fn channel_for(debug_assertions: bool) -> &'static str {
    if debug_assertions {
        CHANNEL_DEVELOPMENT
    } else {
        CHANNEL_RELEASE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Debug builds are "development" and optimised builds "release"; the UI
    /// keys its label off these exact strings.
    #[test]
    fn channel_follows_debug_assertions() {
        assert_eq!(channel_for(true), "development");
        assert_eq!(channel_for(false), "release");
    }

    /// The JSON keys are the snake_case field names the UI reads, and unknown
    /// optional facts travel as null rather than being dropped.
    #[test]
    fn serialises_with_snake_case_keys_and_null_optionals() {
        let info = AppInfoResponse {
            version: "1.2.3".into(),
            channel: CHANNEL_RELEASE.into(),
            platform: "android".into(),
            os_version: None,
            model: None,
        };
        let json = serde_json::to_value(&info).expect("serialises");
        assert_eq!(json["version"], "1.2.3");
        assert_eq!(json["channel"], "release");
        assert_eq!(json["platform"], "android");
        assert!(json["os_version"].is_null());
        assert!(json["model"].is_null());
        let back: AppInfoResponse = serde_json::from_value(json).expect("round-trips");
        assert_eq!(back, info);
    }
}
