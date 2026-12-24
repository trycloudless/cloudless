//! The photo location permission (Android `ACCESS_MEDIA_LOCATION`).
//!
//! Without it, Android may hide the place a photo was taken (its GPS tags)
//! when the app reads the file, so the backed-up copy could lose it. The
//! Photos & videos sheet asks for it once, after "All files access", when
//! the user taps "Back up these folders"; a refusal never blocks the
//! backup. When it is refused, the Photos & videos card and the preset's
//! folder rows say "Photo locations may not be backed up" with a button to
//! the app's settings page.
//!
//! The native side answers through the Tauri commands
//! `media_location_status`, `request_media_location` and
//! `open_app_settings` (folder-picker plugin). The state names mirror the
//! plugin's `MediaLocationState` wire form; every decision is a plain
//! function so it is unit tested without a phone.

use serde::Deserialize;

use super::copy::APP_SETTINGS_UNAVAILABLE;
use super::photos_preset::preset_kind_for_path;
use crate::components::common::tauri_invoke_no_args;

/// The first Android version (10, API 29) with the photo location
/// permission. Older versions never hide photo locations.
pub const MEDIA_LOCATION_MIN_SDK: u32 = 29;

/// The permission's state, as the native side reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaLocationState {
    /// Granted: photo locations are read as they are.
    Granted,
    /// Never asked on this install: the sheet asks once.
    NotAsked,
    /// Refused, and Android would show the question again.
    Denied,
    /// Refused for good (or Android does not show a question): only the
    /// app's settings page can change it.
    Blocked,
    /// No such permission here (Android 9 and older, iOS, desktop).
    NotApplicable,
}

/// The answer of `media_location_status` / `request_media_location`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct MediaLocationStatus {
    /// The permission's state.
    pub state: MediaLocationState,
    /// The Android API level, when on Android.
    pub sdk: Option<u32>,
}

/// What the phone UI does about the permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLocationUi {
    /// Nothing to ask or say.
    Nothing,
    /// Ask once when the user taps "Back up these folders" (with the
    /// one-sentence reason shown above the button).
    AskOnSubmit,
    /// Show the "Photo locations may not be backed up" row with the
    /// button to the app's settings page.
    Warn,
}

/// Decides what to do about the permission from the session's platform,
/// the Android API level, the permission's state and whether this phone
/// backs up (or is about to back up) a photo folder.
///
/// Only Android 10+ has the permission. A refusal is only worth a warning
/// when a photo folder is backed up; asking happens once, so a denied
/// permission is warned about, never asked again.
pub fn media_location_ui(
    platform: &str,
    sdk: Option<u32>,
    state: MediaLocationState,
    has_photo_folders: bool,
) -> MediaLocationUi {
    let android_10_up = platform == "android" && sdk.is_some_and(|s| s >= MEDIA_LOCATION_MIN_SDK);
    if !android_10_up {
        return MediaLocationUi::Nothing;
    }
    match state {
        MediaLocationState::Granted | MediaLocationState::NotApplicable => MediaLocationUi::Nothing,
        MediaLocationState::NotAsked => MediaLocationUi::AskOnSubmit,
        MediaLocationState::Denied | MediaLocationState::Blocked if has_photo_folders => {
            MediaLocationUi::Warn
        }
        MediaLocationState::Denied | MediaLocationState::Blocked => MediaLocationUi::Nothing,
    }
}

/// [`media_location_ui`] for a status that may be unknown: a failed or
/// not yet answered check shows nothing (it never blocks or warns).
pub fn media_location_ui_for(
    platform: &str,
    status: Option<MediaLocationStatus>,
    has_photo_folders: bool,
) -> MediaLocationUi {
    match status {
        Some(s) => media_location_ui(platform, s.sdk, s.state, has_photo_folders),
        None => MediaLocationUi::Nothing,
    }
}

/// Whether any of `paths` (this phone's backup folders) is a Photos &
/// videos preset folder (Camera, Pictures, Movies, an SD card's camera),
/// however it was added.
pub fn has_photo_folders<'a>(paths: impl IntoIterator<Item = &'a str>) -> bool {
    paths.into_iter().any(|p| preset_kind_for_path(p).is_some())
}

/// Reads the permission's state; `None` when the check fails (logged).
pub async fn media_location_status() -> Option<MediaLocationStatus> {
    invoke_status("media_location_status").await
}

/// Asks for the permission (Android shows its question at most once per
/// this call) and returns the state afterwards; `None` when the request
/// fails (logged). A refusal or failure never stops the caller.
pub async fn request_media_location() -> Option<MediaLocationStatus> {
    invoke_status("request_media_location").await
}

/// Runs one of the two status commands, logging a failure.
async fn invoke_status(command: &str) -> Option<MediaLocationStatus> {
    match tauri_invoke_no_args::<MediaLocationStatus>(command).await {
        Ok(status) => Some(status),
        Err(e) => {
            leptos::logging::warn!("{command} failed: {}", e.user_message());
            None
        }
    }
}

/// Opens this app's page in the system settings (where the permission can
/// be turned on). The error says where to find it by hand.
pub async fn open_app_settings() -> Result<(), String> {
    tauri_invoke_no_args::<()>("open_app_settings")
        .await
        .map_err(|e| {
            leptos::logging::warn!("open_app_settings failed: {}", e.user_message());
            APP_SETTINGS_UNAVAILABLE.to_string()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use MediaLocationState::*;

    /// Android 13, the usual case in these tests.
    const SDK: Option<u32> = Some(33);

    /// The sheet asks only while the permission was never asked, on
    /// Android 10 and newer.
    #[test]
    fn asks_once_on_android_10_and_newer() {
        assert_eq!(
            media_location_ui("android", SDK, NotAsked, false),
            MediaLocationUi::AskOnSubmit
        );
        assert_eq!(
            media_location_ui("android", Some(29), NotAsked, true),
            MediaLocationUi::AskOnSubmit
        );
        // Granted: nothing to ask or say.
        assert_eq!(
            media_location_ui("android", SDK, Granted, true),
            MediaLocationUi::Nothing
        );
    }

    /// A refusal (either kind) is warned about only when a photo folder is
    /// backed up, and never asked again ("ask once").
    #[test]
    fn refusal_warns_only_with_photo_folders() {
        for refused in [Denied, Blocked] {
            assert_eq!(
                media_location_ui("android", SDK, refused, true),
                MediaLocationUi::Warn,
                "{refused:?}"
            );
            assert_eq!(
                media_location_ui("android", SDK, refused, false),
                MediaLocationUi::Nothing,
                "{refused:?}"
            );
        }
    }

    /// Android 9 and older, iOS, desktop and an unknown API level never ask
    /// or warn, whatever the state says.
    #[test]
    fn nothing_without_the_permission() {
        for state in [Granted, NotAsked, Denied, Blocked, NotApplicable] {
            for (platform, sdk) in [
                ("android", Some(28)),
                ("android", None),
                ("ios", SDK),
                ("macos", None),
                ("", None),
            ] {
                assert_eq!(
                    media_location_ui(platform, sdk, state, true),
                    MediaLocationUi::Nothing,
                    "{platform} {sdk:?} {state:?}"
                );
            }
        }
        assert_eq!(
            media_location_ui("android", SDK, NotApplicable, true),
            MediaLocationUi::Nothing
        );
    }

    /// A failed or pending check shows nothing; a known one decides as
    /// above.
    #[test]
    fn unknown_status_shows_nothing() {
        assert_eq!(
            media_location_ui_for("android", None, true),
            MediaLocationUi::Nothing
        );
        let blocked = MediaLocationStatus {
            state: Blocked,
            sdk: SDK,
        };
        assert_eq!(
            media_location_ui_for("android", Some(blocked), true),
            MediaLocationUi::Warn
        );
    }

    /// Photo folders are recognised from the path alone, like the row's
    /// preset label, so a folder added through Add folder counts too.
    #[test]
    fn photo_folders_are_found_by_path() {
        assert!(has_photo_folders([
            "/storage/emulated/0/Documents",
            "/storage/emulated/0/DCIM",
        ]));
        assert!(has_photo_folders(["/storage/1A2B-3C4D/DCIM"]));
        assert!(!has_photo_folders(["/storage/emulated/0/Documents"]));
        assert!(!has_photo_folders(std::iter::empty::<&str>()));
    }

    /// The native wire form (snake_case state, nullable sdk) decodes.
    #[test]
    fn decodes_the_native_answer() {
        use serde::de::IntoDeserializer;
        use serde::de::value::{Error, StrDeserializer};
        let decode = |s: &'static str| {
            let d: StrDeserializer<'_, Error> = s.into_deserializer();
            MediaLocationState::deserialize(d)
        };
        assert_eq!(decode("not_asked").ok(), Some(NotAsked));
        assert_eq!(decode("blocked").ok(), Some(Blocked));
        let state = decode("not_applicable");
        assert_eq!(state.ok(), Some(NotApplicable));
    }
}
