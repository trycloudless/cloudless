//! The photo location permission (Android `ACCESS_MEDIA_LOCATION`).
//!
//! Without it, Android may hide the place a photo was taken (its GPS tags)
//! when the app reads the file, so the backed-up copy could lose it. The
//! Photos & videos sheet asks for it once, after "All files access", when
//! the user taps "Back up these folders"; a refusal never blocks the
//! backup. While it is not granted and this phone backs up a preset photo
//! folder, ONE notice at the top of the Backups folder list says "Photo
//! locations may not be backed up" with a button to the app's settings page
//! ([`location_notice_shown`]); the folder rows carry no warning box.
//!
//! The native side answers through the Tauri commands
//! `media_location_status`, `request_media_location` and
//! `open_app_settings` (folder-picker plugin), with the shared
//! `api_types::phone_media` types; every decision is a plain function so it
//! is unit tested without a phone.

use api_types::phone_media::{MEDIA_LOCATION_MIN_SDK, MediaLocationState, MediaLocationStatus};

use super::copy::APP_SETTINGS_UNAVAILABLE;
use super::photos_preset::preset_kind_for_path;
use crate::components::common::tauri_invoke_no_args;

/// What the Photos & videos sheet does about the permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaLocationUi {
    /// Nothing to ask.
    Nothing,
    /// Ask once when the user taps "Back up these folders" (with the
    /// one-sentence reason shown above the button).
    AskOnSubmit,
}

/// Whether the permission exists here: Android 10 (API 29) and newer.
fn has_permission(platform: &str, sdk: Option<u32>) -> bool {
    platform == "android" && sdk.is_some_and(|s| s >= MEDIA_LOCATION_MIN_SDK)
}

/// Decides whether the sheet asks for the permission, from the session's
/// platform, the Android API level and the permission's state.
///
/// Only Android 10+ has the permission, and asking happens once: only a
/// permission never asked is asked for; a refusal is never asked again.
pub fn media_location_ui(
    platform: &str,
    sdk: Option<u32>,
    state: MediaLocationState,
) -> MediaLocationUi {
    if has_permission(platform, sdk) && state == MediaLocationState::NotAsked {
        MediaLocationUi::AskOnSubmit
    } else {
        MediaLocationUi::Nothing
    }
}

/// [`media_location_ui`] for a status that may be unknown: a failed or
/// not yet answered check asks nothing (it never blocks).
pub fn media_location_ui_for(
    platform: &str,
    status: Option<MediaLocationStatus>,
) -> MediaLocationUi {
    match status {
        Some(s) => media_location_ui(platform, s.sdk, s.state),
        None => MediaLocationUi::Nothing,
    }
}

/// Whether the Backups folder list shows the one "Photo locations may not
/// be backed up" notice: on Android 10+, while the permission is not
/// granted (never asked, denied or blocked), when this phone backs up at
/// least one preset photo folder. An unknown status (check pending or
/// failed) shows nothing. It does not depend on the Photos & videos card,
/// which hides once every preset folder is added.
pub fn location_notice_shown(
    platform: &str,
    status: Option<MediaLocationStatus>,
    has_preset_folders: bool,
) -> bool {
    let Some(status) = status else {
        return false;
    };
    let not_granted = matches!(
        status.state,
        MediaLocationState::NotAsked | MediaLocationState::Denied | MediaLocationState::Blocked
    );
    has_permission(platform, status.sdk) && not_granted && has_preset_folders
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

    /// A status on Android 13 with `state`.
    fn status(state: MediaLocationState) -> Option<MediaLocationStatus> {
        Some(MediaLocationStatus { state, sdk: SDK })
    }

    /// The sheet asks only while the permission was never asked, on
    /// Android 10 and newer; a refusal is never asked again.
    #[test]
    fn asks_once_on_android_10_and_newer() {
        assert_eq!(
            media_location_ui("android", SDK, NotAsked),
            MediaLocationUi::AskOnSubmit
        );
        assert_eq!(
            media_location_ui("android", Some(29), NotAsked),
            MediaLocationUi::AskOnSubmit
        );
        for state in [Granted, Denied, Blocked, NotApplicable] {
            assert_eq!(
                media_location_ui("android", SDK, state),
                MediaLocationUi::Nothing,
                "{state:?}"
            );
        }
    }

    /// Android 9 and older, iOS, desktop and an unknown API level never
    /// ask, whatever the state says.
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
                    media_location_ui(platform, sdk, state),
                    MediaLocationUi::Nothing,
                    "{platform} {sdk:?} {state:?}"
                );
            }
        }
    }

    /// A failed or pending check asks nothing; a known one decides as
    /// above.
    #[test]
    fn unknown_status_asks_nothing() {
        assert_eq!(
            media_location_ui_for("android", None),
            MediaLocationUi::Nothing
        );
        assert_eq!(
            media_location_ui_for("android", status(NotAsked)),
            MediaLocationUi::AskOnSubmit
        );
    }

    /// The notice: every permission state x preset folders or not, on
    /// Android 13. It shows exactly while the permission is not granted
    /// (never asked, denied, blocked) AND a preset folder is backed up.
    #[test]
    fn notice_shows_while_not_granted_with_preset_folders() {
        for (state, not_granted) in [
            (NotAsked, true),
            (Denied, true),
            (Blocked, true),
            (Granted, false),
            (NotApplicable, false),
        ] {
            assert_eq!(
                location_notice_shown("android", status(state), true),
                not_granted,
                "{state:?} with preset folders"
            );
            assert!(
                !location_notice_shown("android", status(state), false),
                "{state:?} without preset folders: nothing to warn about"
            );
        }
    }

    /// The notice is Android 10+ only: iOS, desktop, Android 9 and an
    /// unknown API level never show it, and neither does an unknown status.
    #[test]
    fn notice_depends_on_the_platform() {
        for state in [NotAsked, Denied, Blocked] {
            for (platform, sdk) in [
                ("ios", SDK),
                ("macos", None),
                ("", None),
                ("android", Some(28)),
                ("android", None),
            ] {
                let s = Some(MediaLocationStatus { state, sdk });
                assert!(
                    !location_notice_shown(platform, s, true),
                    "{platform} {sdk:?} {state:?}"
                );
            }
            // Android 10, the first version with the permission, shows it.
            let android_10 = Some(MediaLocationStatus {
                state,
                sdk: Some(29),
            });
            assert!(location_notice_shown("android", android_10, true));
        }
        assert!(!location_notice_shown("android", None, true));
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

    /// The native wire form (snake_case state) decodes in the UI build
    /// with the shared type (pinned in `api_types::phone_media`).
    #[test]
    fn decodes_the_native_answer() {
        use serde::Deserialize;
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
