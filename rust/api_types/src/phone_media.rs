//! Photos and videos on Android phones: the preset's folders, the
//! photo-location permission (`ACCESS_MEDIA_LOCATION`) and the media scan
//! after a restore.
//!
//! Client-side only: the folder-picker and device plugins produce these
//! from their Kotlin replies, the Tauri app returns them from its commands
//! and the Leptos UI reads them. They never go to the server. Kept here so
//! the producers and the reader share one definition; the wire forms are
//! pinned by the tests below, and the Kotlin side depends on them.

use serde::{Deserialize, Serialize};

/// First Android API level with `ACCESS_MEDIA_LOCATION` (Android 10).
/// Older versions never hide photo locations.
pub const MEDIA_LOCATION_MIN_SDK: u32 = 29;

/// The photo-location permission as the app sees it. Wire form is
/// snake_case: `"granted"`, `"not_asked"`, `"denied"`, `"blocked"`,
/// `"not_applicable"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaLocationState {
    /// Granted: photo locations are read as they are.
    Granted,
    /// Never asked on this install: the Photos & videos sheet asks once.
    NotAsked,
    /// Refused, and Android would show the question again.
    Denied,
    /// Refused for good (or Android did not show a question): only the
    /// app's settings page can change it.
    Blocked,
    /// No such permission here (Android 9 and older, iOS, desktop).
    NotApplicable,
}

/// Answer of the `media_location_status` and `request_media_location`
/// commands: the state and, on Android, the API level (for the UI rule and
/// the logs). Wire form: `{"state":"not_asked","sdk":34}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaLocationStatus {
    /// The permission's state.
    pub state: MediaLocationState,
    /// `None` off Android.
    pub sdk: Option<u32>,
}

impl MediaLocationStatus {
    /// The status off Android: nothing to ask.
    pub fn not_applicable() -> Self {
        Self {
            state: MediaLocationState::NotApplicable,
            sdk: None,
        }
    }
}

/// Which preset folder this is. Wire form is snake_case: `"camera"`,
/// `"pictures"`, `"movies"`, `"sd_card_camera"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaFolderKind {
    /// `<primary>/DCIM`: what the camera app writes.
    Camera,
    /// `<primary>/Pictures`: screenshots, edited and saved images.
    Pictures,
    /// `<primary>/Movies`: saved and edited videos.
    Movies,
    /// `DCIM` on an SD card or USB drive.
    SdCardCamera,
}

/// What a capped walk of a preset folder found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaFolderSize {
    /// Regular files counted (hidden entries are skipped).
    pub files: u64,
    /// Total size of the counted files, in bytes.
    pub bytes: u64,
    /// True when the walk stopped at the entry cap, so `files` and `bytes`
    /// are lower bounds.
    pub capped: bool,
}

/// A preset folder that exists on this phone, with its measured size: one
/// element of the `list_photo_folders` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFolder {
    /// Which preset folder this is.
    pub kind: MediaFolderKind,
    /// Absolute path, ready to be a backup folder.
    pub path: String,
    /// Files and bytes found (possibly capped).
    pub size: MediaFolderSize,
}

/// Argument of the device plugin's `scanMediaFiles`: absolute paths of
/// restored files, all in shared storage (`/storage/...`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaScanRequest {
    /// Paths to scan.
    pub paths: Vec<String>,
}

/// Reply of `scanMediaFiles`: how many paths the scanner indexed and how
/// many it could not (unknown types, removed files, a timeout). Missing
/// counts read as 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaScanResponse {
    /// Paths the scanner indexed.
    #[serde(default)]
    pub scanned: u32,
    /// Paths it did not index.
    #[serde(default)]
    pub failed: u32,
}

impl MediaScanResponse {
    /// Adds another batch's counts (saturating, so a huge restore never
    /// overflows a log line).
    pub fn plus(self, other: MediaScanResponse) -> MediaScanResponse {
        MediaScanResponse {
            scanned: self.scanned.saturating_add(other.scanned),
            failed: self.failed.saturating_add(other.failed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Encodes `value`, checks the exact JSON, and decodes it back to the
    /// same value: the wire form is pinned in both directions.
    fn pinned<T>(value: &T, json: &str)
    where
        T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_string(value).expect("encodes"), json);
        let back: T = serde_json::from_str(json).expect("decodes");
        assert_eq!(&back, value);
    }

    /// Every permission state has the snake_case name the Kotlin side and
    /// the UI use; an unknown name is refused, not guessed.
    #[test]
    fn media_location_state_wire_names() {
        pinned(&MediaLocationState::Granted, r#""granted""#);
        pinned(&MediaLocationState::NotAsked, r#""not_asked""#);
        pinned(&MediaLocationState::Denied, r#""denied""#);
        pinned(&MediaLocationState::Blocked, r#""blocked""#);
        pinned(&MediaLocationState::NotApplicable, r#""not_applicable""#);
        assert!(serde_json::from_str::<MediaLocationState>(r#""notAsked""#).is_err());
    }

    /// The status carries the state and the API level; off Android the
    /// level is an explicit `null`.
    #[test]
    fn media_location_status_wire_form() {
        pinned(
            &MediaLocationStatus {
                state: MediaLocationState::NotAsked,
                sdk: Some(34),
            },
            r#"{"state":"not_asked","sdk":34}"#,
        );
        pinned(
            &MediaLocationStatus::not_applicable(),
            r#"{"state":"not_applicable","sdk":null}"#,
        );
        assert_eq!(MEDIA_LOCATION_MIN_SDK, 29);
    }

    /// The preset folder kinds keep their snake_case names.
    #[test]
    fn media_folder_kind_wire_names() {
        pinned(&MediaFolderKind::Camera, r#""camera""#);
        pinned(&MediaFolderKind::Pictures, r#""pictures""#);
        pinned(&MediaFolderKind::Movies, r#""movies""#);
        pinned(&MediaFolderKind::SdCardCamera, r#""sd_card_camera""#);
    }

    /// One `list_photo_folders` element, with its nested size, in the
    /// exact form the UI decodes.
    #[test]
    fn media_folder_wire_form() {
        pinned(
            &MediaFolder {
                kind: MediaFolderKind::SdCardCamera,
                path: "/storage/1A2B-3C4D/DCIM".into(),
                size: MediaFolderSize {
                    files: 20_000,
                    bytes: 123_456_789,
                    capped: true,
                },
            },
            r#"{"kind":"sd_card_camera","path":"/storage/1A2B-3C4D/DCIM","size":{"files":20000,"bytes":123456789,"capped":true}}"#,
        );
    }

    /// The scan argument is `{"paths":[...]}`; the reply's counts default
    /// to 0 when the Kotlin side leaves them out, and batches add up
    /// without overflowing.
    #[test]
    fn media_scan_wire_forms() {
        pinned(
            &MediaScanRequest {
                paths: vec!["/storage/emulated/0/DCIM/a.jpg".into()],
            },
            r#"{"paths":["/storage/emulated/0/DCIM/a.jpg"]}"#,
        );
        pinned(
            &MediaScanResponse {
                scanned: 3,
                failed: 1,
            },
            r#"{"scanned":3,"failed":1}"#,
        );
        let empty: MediaScanResponse = serde_json::from_str("{}").expect("decodes");
        assert_eq!(empty, MediaScanResponse::default());
        let total = MediaScanResponse {
            scanned: u32::MAX,
            failed: 1,
        }
        .plus(MediaScanResponse {
            scanned: 5,
            failed: 2,
        });
        assert_eq!(
            total,
            MediaScanResponse {
                scanned: u32::MAX,
                failed: 3
            }
        );
    }
}
