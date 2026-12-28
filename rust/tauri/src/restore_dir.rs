//! The default folder a phone restores files to (`default_restore_dir`).
//!
//! Phones never send `RestoreDestination::DownloadFolder` (the engine maps it to
//! the desktop Downloads folder); they always send a `CustomPath`, and this is
//! the path they start from:
//!
//! - **Android:** `Download/CloudLess` in shared storage, so the files show up
//!   in the Files app under Download. Built from the path resolver's home
//!   directory (`Environment.getExternalStorageDirectory()`), not a hard-coded
//!   `/storage/emulated/0`. The resolver's own `download_dir()` is not used: on
//!   Android it is the app's private `Android/data/<app>/files/Download`, which
//!   the Files app hides.
//! - **iOS:** `CloudLess` inside the app's Documents folder, which the Files app
//!   shows under "On My iPhone › CloudLess" (the Info.plist enables file
//!   sharing).
//! - **Desktop:** not offered; the desktop restore dialog has its own choices.
//!
//! The choice is a pure function of the platform name and the two resolved
//! directories, so it is tested on the host.

use std::path::PathBuf;

/// Name of the folder restored files go into, under Download (Android) or
/// Documents (iOS).
pub const RESTORE_FOLDER_NAME: &str = "CloudLess";

/// Name of the shared Download folder under Android's external storage root.
const ANDROID_DOWNLOAD_DIR: &str = "Download";

/// The default restore folder for `platform` (as reported by
/// `platform::current()`), given the resolver's home and documents
/// directories (`None` when the resolver failed).
///
/// Returns an error with a user-facing reason when the platform has no phone
/// default or the directory it needs could not be resolved, so the UI can say
/// so instead of restoring somewhere unexpected.
pub fn default_restore_dir_for(
    platform: &str,
    home: Option<PathBuf>,
    documents: Option<PathBuf>,
) -> Result<PathBuf, String> {
    match platform {
        "android" => home
            .map(|h| h.join(ANDROID_DOWNLOAD_DIR).join(RESTORE_FOLDER_NAME))
            .ok_or_else(|| "Couldn't find this phone's Download folder.".to_string()),
        "ios" => documents
            .map(|d| d.join(RESTORE_FOLDER_NAME))
            .ok_or_else(|| "Couldn't find the app's Documents folder.".to_string()),
        other => Err(format!(
            "There is no default restore folder on {other}; choose a folder instead."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Android restores into the shared Download/CloudLess folder, built from
    /// the storage root the resolver reports (never the app-private folder).
    #[test]
    fn android_uses_shared_download_cloudless() {
        let dir = default_restore_dir_for(
            "android",
            Some(PathBuf::from("/storage/emulated/0")),
            Some(PathBuf::from(
                "/storage/emulated/0/Android/data/app/files/Documents",
            )),
        );
        assert_eq!(
            dir,
            Ok(PathBuf::from("/storage/emulated/0/Download/CloudLess"))
        );
    }

    /// iOS restores into Documents/CloudLess inside the app container, which
    /// the Files app shows; the home directory is not used.
    #[test]
    fn ios_uses_documents_cloudless() {
        let dir = default_restore_dir_for(
            "ios",
            Some(PathBuf::from("/var/mobile/Containers/Data/Application/X")),
            Some(PathBuf::from(
                "/var/mobile/Containers/Data/Application/X/Documents",
            )),
        );
        assert_eq!(
            dir,
            Ok(PathBuf::from(
                "/var/mobile/Containers/Data/Application/X/Documents/CloudLess"
            ))
        );
    }

    /// A resolver failure is reported, never replaced by a guessed path.
    #[test]
    fn missing_directory_is_an_error() {
        assert!(default_restore_dir_for("android", None, Some(PathBuf::from("/d"))).is_err());
        assert!(default_restore_dir_for("ios", Some(PathBuf::from("/h")), None).is_err());
    }

    /// Desktop platforms have no phone default: the desktop dialog keeps its
    /// own destinations.
    #[test]
    fn desktop_platforms_have_no_default() {
        for p in ["macos", "windows", "linux", ""] {
            let dir = default_restore_dir_for(p, Some("/h".into()), Some("/d".into()));
            assert!(dir.is_err(), "{p}");
        }
    }

    /// The command is registered with the app, so the phone UI can call it.
    #[test]
    fn command_is_registered() {
        let lib = include_str!("lib.rs");
        let start = lib
            .find("generate_handler![")
            .unwrap_or_else(|| panic!("generate_handler! not found in lib.rs"));
        let end = lib[start..].find("])").map_or(lib.len(), |i| start + i);
        assert!(
            lib[start..end].contains("default_restore_dir,"),
            "default_restore_dir is not in generate_handler!"
        );
    }
}
