//! Pure rules of the phone restore screens (wireframes 17-20): which
//! destinations a phone offers, what each one sends to the engine, and the
//! wording that depends on the platform or the restore's state.
//!
//! Kept free of signals so every rule is unit-tested on the host. The phone
//! never sends `RestoreDestination::DownloadFolder` (the engine maps it to the
//! desktop Downloads folder) or `RemoteStorage` (hidden on phones): every
//! destination is an explicit `CustomPath`, except `OriginalPath`, which only
//! an Android phone restoring its own folder may use.

use api_types::restore_job::{
    DecryptedRestoreJobFileSummary, InterruptedRestoreSummary, RestoreDestination,
    RestoreJobSummary,
};
use chrono::{DateTime, Duration, Utc};

use crate::components::main_layout::file_browser_model::format_size;
use crate::components::main_layout::restore_modal::RestoreSelection;
use crate::mobile::copy::{
    IOS_CLOUDLESS_FOLDER_LABEL, RESTORE_OPEN_IN_FILES, RESTORE_ORIGINAL_UNREACHABLE,
    RESTORE_SHOW_IN_DOWNLOADS,
};
use crate::mobile::folder_readable::FolderReadable;
use crate::mobile::photos_preset::preset_kind_for_path;
use crate::state::{RestoreOutcome, RestoreProgress};

/// The phone the app runs on, for the platform-specific restore choices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhonePlatform {
    Android,
    Ios,
    /// Anything else (a desktop running the phone build for development).
    /// Gets the strictest choices: no original location.
    Other,
}

impl PhonePlatform {
    /// From the platform string the Rust side reports (`get_platform`).
    pub fn from_name(name: &str) -> Self {
        match name {
            "android" => Self::Android,
            "ios" => Self::Ios,
            _ => Self::Other,
        }
    }
}

/// One destination row of the restore sheet (wireframe 18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationChoice {
    /// Android `Download/CloudLess`, iOS `Documents/CloudLess`, from the
    /// `default_restore_dir` command. Always the default.
    CloudLessFolder,
    /// Where the file was backed up from. Android only, and only for this
    /// phone's own folders (decision ON-17: another device's paths mean
    /// nothing here).
    OriginalLocation,
    /// A folder the user picks with the system folder picker.
    ChosenFolder,
}

/// The destinations offered, in wireframe order. Original location only on
/// Android and only when the backup is this phone's own folder.
pub fn destination_choices(
    platform: PhonePlatform,
    is_current_device: bool,
) -> Vec<DestinationChoice> {
    let mut choices = vec![DestinationChoice::CloudLessFolder];
    if platform == PhonePlatform::Android && is_current_device {
        choices.push(DestinationChoice::OriginalLocation);
    }
    choices.push(DestinationChoice::ChosenFolder);
    choices
}

/// Why a destination can't be sent yet; shown under the destination list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DestinationError {
    /// The CloudLess folder couldn't be resolved (the command's reason).
    NoDefaultFolder(String),
    /// "Choose a folder" was selected but no folder was picked.
    NoChosenFolder,
    /// Original location was requested where it isn't offered.
    OriginalNotAllowed,
    /// Original location was requested but the backed-up folder is gone or
    /// can't be read on this phone now (deleted, SD card out, All files
    /// access off), so the files have nowhere to go back to.
    OriginalUnreachable,
}

impl DestinationError {
    /// The sentence shown to the user.
    pub fn message(&self) -> String {
        match self {
            DestinationError::NoDefaultFolder(reason) => reason.clone(),
            // proposed copy
            DestinationError::NoChosenFolder => "Choose a folder first.".to_string(),
            // proposed copy
            DestinationError::OriginalNotAllowed => {
                "Original location is only available for this phone's own folders.".to_string()
            }
            DestinationError::OriginalUnreachable => RESTORE_ORIGINAL_UNREACHABLE.to_string(),
        }
    }
}

/// What the restore sheet sends for `choice`. `default_dir` is the resolved
/// CloudLess folder (or the reason it couldn't be resolved); `chosen` is the
/// picked folder; `original` is whether the backed-up folder can be read now
/// (`check_folder_readable`). Re-checks the Original location rule, so a
/// stale choice can never send `OriginalPath` for another device's folder,
/// nor for a folder that is known to be gone. An unknown answer (the check
/// failed or is still running) does not block, as for backups: the engine
/// then reports each file it can't write.
pub fn restore_destination(
    choice: DestinationChoice,
    platform: PhonePlatform,
    is_current_device: bool,
    default_dir: &Result<String, String>,
    chosen: Option<&str>,
    original: FolderReadable,
) -> Result<RestoreDestination, DestinationError> {
    match choice {
        DestinationChoice::CloudLessFolder => match default_dir {
            Ok(dir) if !dir.trim().is_empty() => Ok(RestoreDestination::CustomPath(dir.clone())),
            Ok(_) => Err(DestinationError::NoDefaultFolder(
                // proposed copy
                "Couldn't find the CloudLess folder on this phone.".to_string(),
            )),
            Err(reason) => Err(DestinationError::NoDefaultFolder(reason.clone())),
        },
        DestinationChoice::OriginalLocation => {
            if !destination_choices(platform, is_current_device).contains(&choice) {
                Err(DestinationError::OriginalNotAllowed)
            } else if !original_reachable(original) {
                Err(DestinationError::OriginalUnreachable)
            } else {
                Ok(RestoreDestination::OriginalPath)
            }
        }
        DestinationChoice::ChosenFolder => match chosen.map(str::trim) {
            Some(path) if !path.is_empty() => Ok(RestoreDestination::CustomPath(path.to_string())),
            _ => Err(DestinationError::NoChosenFolder),
        },
    }
}

/// Whether the Original location row can be used: only a folder known to be
/// unreadable turns it off. `Unknown` stays usable so a failed check never
/// takes the choice away.
pub fn original_reachable(original: FolderReadable) -> bool {
    original != FolderReadable::Unreadable
}

/// Label and detail line of a destination row (wireframe 18). A picked
/// folder replaces the "Choose a folder…" detail with its path.
pub fn destination_row_text(
    choice: DestinationChoice,
    platform: PhonePlatform,
    chosen: Option<&str>,
) -> (&'static str, String) {
    match choice {
        DestinationChoice::CloudLessFolder => match platform {
            PhonePlatform::Ios => (
                IOS_CLOUDLESS_FOLDER_LABEL,
                "Visible in the Files app".to_string(),
            ),
            PhonePlatform::Android | PhonePlatform::Other => (
                "Download/CloudLess",
                "Default; visible in the Files app".to_string(),
            ),
        },
        DestinationChoice::OriginalLocation => (
            "Original location",
            "Back where the file was on this phone".to_string(),
        ),
        DestinationChoice::ChosenFolder => {
            let detail = match chosen {
                Some(path) if !path.trim().is_empty() => path.to_string(),
                _ if platform == PhonePlatform::Ios => "Any folder in the Files app".to_string(),
                _ => "A folder on this phone".to_string(),
            };
            ("Choose a folder…", detail)
        }
    }
}

/// The "Destination" row of the confirm step: the folder by name, as the
/// user knows it (the label of the CloudLess folder, not its full path).
pub fn destination_summary(
    choice: DestinationChoice,
    platform: PhonePlatform,
    chosen: Option<&str>,
) -> String {
    match choice {
        DestinationChoice::CloudLessFolder | DestinationChoice::OriginalLocation => {
            destination_row_text(choice, platform, None).0.to_string()
        }
        DestinationChoice::ChosenFolder => chosen.unwrap_or_default().to_string(),
    }
}

/// The "If file exists" choices: segmented label, the key the shared
/// `overwrite_behavior_for` understands, and the full label of the confirm
/// step (desktop wording).
pub const OVERWRITE_CHOICES: [(&str, &str, &str); 3] = [
    ("Overwrite", "overwrite", "Overwrite"),
    ("Keep both", "keep_both", "Keep both (rename new)"),
    ("Skip", "skip", "Skip existing"),
];

/// Index of "Keep both" in [`OVERWRITE_CHOICES`], the default: a restore
/// never silently replaces a file the user has now (as on desktop).
pub const DEFAULT_OVERWRITE_CHOICE: usize = 1;

/// The summary under the sheet's title: "Selected: 2 files, 3.6 MB".
pub fn selection_summary(selections: &[RestoreSelection]) -> String {
    format!(
        "Selected: {}, {}",
        file_count(selections.len()),
        format_size(selection_bytes(selections))
    )
}

/// Total size of the selected versions.
pub fn selection_bytes(selections: &[RestoreSelection]) -> i64 {
    selections.iter().map(|s| s.size.max(0)).sum()
}

/// "1 file" / "2 files".
pub fn file_count(n: usize) -> String {
    crate::mobile::copy::count_text_usize(n, "file", "files")
}

/// The running restore's counts: "3 of 10 files", plus " (1 skipped,
/// already there)", or `None` until the engine has reported the total
/// (never "0 of 0"). The phone's copy of the desktop
/// `RestoreProgress::known_file_count_text` ("1 / 1 files"), through the
/// count helpers (F-19).
pub fn restore_file_counts(rp: &RestoreProgress) -> Option<String> {
    use crate::mobile::copy::{of_count_text, usize_count};
    if rp.total_files == 0 {
        return None;
    }
    let base = of_count_text(
        usize_count(rp.processed_files()),
        usize_count(rp.total_files),
        "file",
        "files",
    );
    Some(if rp.skipped_files == 0 {
        base
    } else {
        format!("{base} ({} skipped, already there)", rp.skipped_files)
    })
}

/// The restore line of the phone's restore screens and Files banner: the
/// desktop `restore_progress_label` wording with the count helpers (F-19),
/// so a one-file restore says "1 of 1 file" and "1 skipped because it
/// already existed". `None` when no restore runs or ended.
pub fn phone_restore_progress_label(rp: &RestoreProgress) -> Option<String> {
    use crate::mobile::copy::{plural, usize_count};
    if rp.is_running {
        return Some(match restore_file_counts(rp) {
            Some(counts) => format!("Restore: {} \u{2014} {counts}", rp.phase),
            None => format!("Restore: {}", rp.phase),
        });
    }
    let restored = file_count(rp.completed_files);
    match rp.outcome.as_ref()? {
        RestoreOutcome::Succeeded if rp.skipped_files > 0 => {
            let skipped = usize_count(rp.skipped_files);
            Some(format!(
                "Restore completed \u{2014} {restored} restored, {} skipped because {} already existed",
                rp.skipped_files,
                plural(skipped, "it", "they")
            ))
        }
        RestoreOutcome::Succeeded => {
            Some(format!("Restore completed \u{2014} {restored} restored"))
        }
        RestoreOutcome::Cancelled => Some(format!(
            "Restore cancelled. {restored} restored; you can resume it."
        )),
        RestoreOutcome::Interrupted(reason) => Some(format!(
            "Restore stopped: {reason}. {restored} restored; you can resume it."
        )),
        RestoreOutcome::Failed(reason) => Some(format!("Restore failed: {reason}")),
    }
}

/// Shown when the system couldn't open a restored file: where it is, so the
/// user can find it in the Files app (wireframe 19). proposed copy
pub fn open_failed_message(path: &str) -> String {
    format!("Couldn't open this file. It's saved in {path}")
}

/// The `destination_type` a restore job records when it wrote into a
/// configured storage instead of the phone (`restore_destination_metadata`
/// in the core restore job). Such a job has no local file to open or share.
pub const CONFIGURED_STORAGE_DESTINATION: &str = "configured_storage";

/// The label of the folder button on the restore result (wireframe 19):
/// "Open in Files" on iOS, "Show in Downloads" on Android, none elsewhere
/// (the phone build on a desktop has no system Files app to open).
pub fn restore_folder_label(platform: PhonePlatform) -> Option<&'static str> {
    match platform {
        PhonePlatform::Ios => Some(RESTORE_OPEN_IN_FILES),
        PhonePlatform::Android => Some(RESTORE_SHOW_IN_DOWNLOADS),
        PhonePlatform::Other => None,
    }
}

/// Whether the folder button shows: on a phone, and only when every listed
/// file was written under the CloudLess restore folder (`default_dir`), the
/// only folder `show_restore_folder` opens. Files restored to the original
/// location or a chosen folder would not be in the folder it shows.
pub fn can_open_restore_folder(platform: PhonePlatform, default_dir: &str, paths: &[&str]) -> bool {
    let dir = default_dir.trim_end_matches('/');
    restore_folder_label(platform).is_some()
        && !dir.is_empty()
        && !paths.is_empty()
        && paths.iter().all(|p| {
            p.strip_prefix(dir)
                .is_some_and(|rest| rest.starts_with('/'))
        })
}

/// Whether a restored file can be shared (wireframe 19): on a phone, and
/// only for files on the phone itself. A restore into a configured storage
/// has no local file to hand to the share sheet.
pub fn can_share_restored_file(platform: PhonePlatform, destination_type: &str) -> bool {
    platform != PhonePlatform::Other && destination_type != CONFIGURED_STORAGE_DESTINATION
}

/// Whether a stopped restore's reason says the destination folder can't be
/// written any more: permission denied (`os error 13`) or operation not
/// permitted (`os error 1`), as after an iOS reinstall or a moved folder.
pub fn reason_is_folder_access(reason: &str) -> bool {
    let reason = reason.to_ascii_lowercase();
    reason.contains("permission denied")
        || reason.contains("operation not permitted")
        || reason.contains("os error 13")
        || reason.contains("(os error 1)")
}

/// Whether the interrupted restore lost access to its folder (wireframe 20,
/// "Choose the folder again"): it writes to a picked folder and the last
/// run stopped on a folder access error.
pub fn folder_access_lost(summary: &InterruptedRestoreSummary, last_reason: Option<&str>) -> bool {
    summary.destination_type == "custom_path" && last_reason.is_some_and(reason_is_folder_access)
}

/// Whether a picked folder is the one the interrupted restore writes to, so
/// resuming it restores access to the same place. Ignores a trailing slash.
pub fn is_same_folder(picked: &str, destination_prefix: Option<&str>) -> bool {
    let norm = |p: &str| p.trim().trim_end_matches('/').to_string();
    destination_prefix.is_some_and(|d| !norm(d).is_empty() && norm(d) == norm(picked))
}

/// Shown when the user picked a different folder than the interrupted
/// restore's: resume can only continue in the same folder. proposed copy
pub fn pick_same_folder_message(destination_prefix: Option<&str>) -> String {
    match destination_prefix {
        Some(path) if !path.trim().is_empty() => format!(
            "This restore can only continue in {path}. Choose that folder, or discard this \
             restore and start a new one."
        ),
        _ => "Choose the folder this restore was writing to, or discard this restore and \
              start a new one."
            .to_string(),
    }
}

/// How far apart the finish of this phone's restore and the account's
/// latest restore job may be for the job to count as this restore.
const SAME_RESTORE_WINDOW_MINUTES: i64 = 2;

/// Whether the account's latest restore job is the one this phone just
/// finished, so its files can be offered with Open. The latest job is
/// account-wide, so another device's restore must not be offered: the job
/// has to have ended within a short window of this restore's finish and
/// written local files.
pub fn is_this_restore(job: &RestoreJobSummary, finished_at: Option<DateTime<Utc>>) -> bool {
    let (Some(finished), Some(completed)) = (finished_at, job.completed_at) else {
        return false;
    };
    job.destination_type != CONFIGURED_STORAGE_DESTINATION
        && (completed - finished).abs() <= Duration::minutes(SAME_RESTORE_WINDOW_MINUTES)
}

/// Most restored files listed with Open on the progress screen; the report
/// has the full list.
pub const MAX_OPENABLE_FILES: usize = 20;

/// The restored files offered with Open: completed ones with a path, at most
/// [`MAX_OPENABLE_FILES`].
pub fn openable_files(files: &[DecryptedRestoreJobFileSummary]) -> Vec<(String, String)> {
    files
        .iter()
        .filter(|f| f.status == "completed")
        .filter_map(|f| {
            let path = f.destination_path.clone()?;
            let name = path.rsplit('/').next().unwrap_or(&path).to_string();
            Some((name, path))
        })
        .take(MAX_OPENABLE_FILES)
        .collect()
}

/// Every restored file's path (completed, with a destination), uncapped,
/// for rules that must see the whole restore rather than the listed files.
pub fn restored_paths(files: &[DecryptedRestoreJobFileSummary]) -> Vec<&str> {
    files
        .iter()
        .filter(|f| f.status == "completed")
        .filter_map(|f| f.destination_path.as_deref())
        .collect()
}

/// Whether the result card shows the gallery sentence
/// ([`crate::mobile::copy::RESTORE_MEDIA_GALLERY_NOTE`]): on Android, for a
/// restore onto the phone itself, when at least one restored file sits in a
/// photo or video folder (`DCIM`, `Pictures`, `Movies`, or a card's `DCIM`,
/// at any depth below it). Those are the files the app hands to the media
/// scanner, so they appear in the gallery apps; a restore into
/// `Download/CloudLess` says nothing, and so does iOS.
pub fn restored_into_media_folder(
    platform: PhonePlatform,
    destination_type: &str,
    paths: &[&str],
) -> bool {
    platform == PhonePlatform::Android
        && destination_type != CONFIGURED_STORAGE_DESTINATION
        && paths.iter().any(|path| in_media_folder(path))
}

/// Whether `path` is below a photo or video folder: one of its parent
/// folders is a preset folder ([`preset_kind_for_path`]).
fn in_media_folder(path: &str) -> bool {
    let mut dir = path;
    while let Some((parent, _)) = dir.rsplit_once('/') {
        if parent.is_empty() {
            return false;
        }
        if preset_kind_for_path(parent).is_some() {
            return true;
        }
        dir = parent;
    }
    false
}

/// The folder a restored file is in, for the open failure message.
pub fn containing_folder(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(dir, _)| dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use uuid::Uuid;

    fn selection(size: i64) -> RestoreSelection {
        RestoreSelection {
            version_id: Uuid::now_v7(),
            file_path: "/a/b.txt".into(),
            size,
            version: 1,
        }
    }

    /// iOS never offers Original location (or Downloads); Android offers it
    /// only for this phone's folders (ON-17).
    #[test]
    fn choices_follow_platform_and_device() {
        use DestinationChoice::*;
        assert_eq!(
            destination_choices(PhonePlatform::Android, true),
            vec![CloudLessFolder, OriginalLocation, ChosenFolder]
        );
        assert_eq!(
            destination_choices(PhonePlatform::Android, false),
            vec![CloudLessFolder, ChosenFolder]
        );
        assert_eq!(
            destination_choices(PhonePlatform::Ios, true),
            vec![CloudLessFolder, ChosenFolder]
        );
        assert_eq!(
            destination_choices(PhonePlatform::Other, true),
            vec![CloudLessFolder, ChosenFolder]
        );
    }

    /// The default folder and a picked folder are sent as explicit custom
    /// paths, never as the desktop Downloads folder.
    #[test]
    fn folders_are_sent_as_custom_paths() {
        let dir = Ok("/storage/emulated/0/Download/CloudLess".to_string());
        assert_eq!(
            restore_destination(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Android,
                false,
                &dir,
                None,
                FolderReadable::Unknown
            ),
            Ok(RestoreDestination::CustomPath(
                "/storage/emulated/0/Download/CloudLess".into()
            ))
        );
        assert_eq!(
            restore_destination(
                DestinationChoice::ChosenFolder,
                PhonePlatform::Ios,
                true,
                &dir,
                Some(" /picked "),
                FolderReadable::Unknown
            ),
            Ok(RestoreDestination::CustomPath("/picked".into()))
        );
    }

    /// Original location is sent only where it is offered: a stale choice
    /// on iOS or for another device's folder is refused, not sent.
    #[test]
    fn original_location_only_for_android_own_folders() {
        let dir = Ok("/x".to_string());
        let send = |platform, current| {
            restore_destination(
                DestinationChoice::OriginalLocation,
                platform,
                current,
                &dir,
                None,
                FolderReadable::Unknown,
            )
        };
        assert_eq!(
            send(PhonePlatform::Android, true),
            Ok(RestoreDestination::OriginalPath)
        );
        assert_eq!(
            send(PhonePlatform::Android, false),
            Err(DestinationError::OriginalNotAllowed)
        );
        assert_eq!(
            send(PhonePlatform::Ios, true),
            Err(DestinationError::OriginalNotAllowed)
        );
    }

    /// Original location goes back to the backed-up folder only while that
    /// folder is still there: a folder known to be gone (deleted, SD card
    /// out, All files access off) is refused with a reason, a readable one
    /// is sent, and an unknown answer (the check failed or hasn't come
    /// back) is not blocked, the same rule as backups.
    #[test]
    fn original_location_needs_the_folder_to_still_exist() {
        let dir = Ok("/x".to_string());
        let send = |original| {
            restore_destination(
                DestinationChoice::OriginalLocation,
                PhonePlatform::Android,
                true,
                &dir,
                None,
                original,
            )
        };
        assert_eq!(
            send(FolderReadable::Readable),
            Ok(RestoreDestination::OriginalPath)
        );
        assert_eq!(
            send(FolderReadable::Unknown),
            Ok(RestoreDestination::OriginalPath)
        );
        assert_eq!(
            send(FolderReadable::Unreadable),
            Err(DestinationError::OriginalUnreachable)
        );
        assert_eq!(
            DestinationError::OriginalUnreachable.message(),
            RESTORE_ORIGINAL_UNREACHABLE
        );
        // Another device's folder is refused for that reason first, even
        // when the path happens to exist on this phone.
        assert_eq!(
            restore_destination(
                DestinationChoice::OriginalLocation,
                PhonePlatform::Android,
                false,
                &dir,
                None,
                FolderReadable::Readable,
            ),
            Err(DestinationError::OriginalNotAllowed)
        );
        // The other destinations never look at the source folder.
        assert_eq!(
            restore_destination(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Android,
                true,
                &dir,
                None,
                FolderReadable::Unreadable,
            ),
            Ok(RestoreDestination::CustomPath("/x".into()))
        );
        assert!(original_reachable(FolderReadable::Readable));
        assert!(original_reachable(FolderReadable::Unknown));
        assert!(!original_reachable(FolderReadable::Unreadable));
    }

    /// No folder picked, or no default folder, is an error with a reason
    /// instead of a restore to somewhere unexpected.
    #[test]
    fn missing_folders_are_errors() {
        let failed = Err("Couldn't find this phone's Download folder.".to_string());
        assert_eq!(
            restore_destination(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Android,
                true,
                &failed,
                None,
                FolderReadable::Unknown
            ),
            Err(DestinationError::NoDefaultFolder(
                "Couldn't find this phone's Download folder.".into()
            ))
        );
        let empty = Ok("  ".to_string());
        assert!(
            restore_destination(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Ios,
                true,
                &empty,
                None,
                FolderReadable::Unknown
            )
            .is_err()
        );
        let err = restore_destination(
            DestinationChoice::ChosenFolder,
            PhonePlatform::Android,
            true,
            &Ok("/x".into()),
            Some(""),
            FolderReadable::Unknown,
        );
        assert_eq!(err, Err(DestinationError::NoChosenFolder));
        assert_eq!(
            DestinationError::NoChosenFolder.message(),
            "Choose a folder first."
        );
    }

    /// Row wording follows the wireframe per platform; a picked folder shows
    /// its path.
    #[test]
    fn row_text_per_platform() {
        assert_eq!(
            destination_row_text(DestinationChoice::CloudLessFolder, PhonePlatform::Ios, None).0,
            "On this iPhone › CloudLess"
        );
        assert_eq!(
            destination_row_text(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Android,
                None
            )
            .0,
            "Download/CloudLess"
        );
        assert_eq!(
            destination_row_text(DestinationChoice::ChosenFolder, PhonePlatform::Ios, None).1,
            "Any folder in the Files app"
        );
        assert_eq!(
            destination_row_text(
                DestinationChoice::ChosenFolder,
                PhonePlatform::Android,
                Some("/sdcard/Docs")
            )
            .1,
            "/sdcard/Docs"
        );
        assert_eq!(
            destination_summary(
                DestinationChoice::ChosenFolder,
                PhonePlatform::Android,
                Some("/sdcard/Docs")
            ),
            "/sdcard/Docs"
        );
        assert_eq!(
            destination_summary(
                DestinationChoice::CloudLessFolder,
                PhonePlatform::Android,
                None
            ),
            "Download/CloudLess"
        );
    }

    /// The conflict default is Keep both and every key maps to the shared
    /// policy the desktop sends.
    #[test]
    fn overwrite_choices_default_keep_both() {
        use crate::components::main_layout::restore_modal::overwrite_behavior_for;
        use api_types::restore_job::OverwriteBehavior;
        assert_eq!(OVERWRITE_CHOICES[DEFAULT_OVERWRITE_CHOICE].1, "keep_both");
        assert_eq!(
            overwrite_behavior_for(OVERWRITE_CHOICES[0].1),
            OverwriteBehavior::Overwrite
        );
        assert_eq!(
            overwrite_behavior_for(OVERWRITE_CHOICES[1].1),
            OverwriteBehavior::KeepBoth
        );
        assert_eq!(
            overwrite_behavior_for(OVERWRITE_CHOICES[2].1),
            OverwriteBehavior::SkipIfExists
        );
    }

    /// "Selected: 2 files, …" with a singular for one file; a negative size
    /// from a bad row never lowers the total.
    #[test]
    fn selection_summary_counts_files_and_bytes() {
        let two = [selection(1024), selection(1024)];
        assert!(
            selection_summary(&two).starts_with("Selected: 2 files, "),
            "{}",
            selection_summary(&two)
        );
        assert!(selection_summary(&[selection(1)]).starts_with("Selected: 1 file, "));
        assert_eq!(selection_bytes(&[selection(-5), selection(10)]), 10);
    }

    /// The open failure says where the file is.
    #[test]
    fn open_failure_names_the_path() {
        assert_eq!(
            open_failed_message("Download/CloudLess/Scans"),
            "Couldn't open this file. It's saved in Download/CloudLess/Scans"
        );
        assert_eq!(containing_folder("/a/b/c.pdf"), "/a/b");
    }

    /// The folder button is named per phone (design: "Open in Files" on iOS)
    /// and never offered by the phone build on a desktop.
    #[test]
    fn folder_button_label_depends_on_platform() {
        assert_eq!(
            restore_folder_label(PhonePlatform::Ios),
            Some("Open in Files")
        );
        assert_eq!(
            restore_folder_label(PhonePlatform::Android),
            Some("Show in Downloads")
        );
        assert_eq!(restore_folder_label(PhonePlatform::Other), None);
    }

    /// The folder button shows only when every file is inside the CloudLess
    /// restore folder, because that is the only folder it can open. A
    /// sibling folder that merely starts with the same name does not count.
    #[test]
    fn folder_button_needs_every_file_in_the_restore_folder() {
        let dir = "/storage/emulated/0/Download/CloudLess";
        let inside = "/storage/emulated/0/Download/CloudLess/Scans/a.pdf";
        let elsewhere = "/storage/emulated/0/DCIM/b.jpg";
        let lookalike = "/storage/emulated/0/Download/CloudLessOld/c.pdf";
        let android = PhonePlatform::Android;
        assert!(can_open_restore_folder(android, dir, &[inside]));
        // A trailing slash on the folder changes nothing.
        assert!(can_open_restore_folder(
            android,
            &format!("{dir}/"),
            &[inside]
        ));
        assert!(!can_open_restore_folder(android, dir, &[inside, elsewhere]));
        assert!(!can_open_restore_folder(android, dir, &[lookalike]));
        // No files, no known folder, or no phone: hidden.
        assert!(!can_open_restore_folder(android, dir, &[]));
        assert!(!can_open_restore_folder(android, "", &[inside]));
        assert!(!can_open_restore_folder(
            PhonePlatform::Other,
            dir,
            &[inside]
        ));
    }

    /// Share is offered for files on the phone, never for a restore into a
    /// configured storage and never on the phone build on a desktop.
    #[test]
    fn share_needs_a_phone_and_a_local_file() {
        assert!(can_share_restored_file(PhonePlatform::Ios, "custom_path"));
        assert!(can_share_restored_file(PhonePlatform::Android, "original"));
        assert!(!can_share_restored_file(
            PhonePlatform::Android,
            "configured_storage"
        ));
        assert!(!can_share_restored_file(
            PhonePlatform::Other,
            "custom_path"
        ));
    }

    fn summary(destination_type: &str) -> InterruptedRestoreSummary {
        InterruptedRestoreSummary {
            job_id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            destination_type: destination_type.into(),
            destination_prefix: Some("/picked/Docs".into()),
            pending_files: 3,
            pending_bytes: 10,
            started_at: Utc::now(),
        }
    }

    /// A permission error on a picked folder is "folder access lost"; the
    /// same error on the default folder, or a network error, is not.
    #[test]
    fn folder_access_lost_needs_custom_path_and_access_error() {
        let reason = "Internal error: Permission denied (os error 13)";
        assert!(folder_access_lost(&summary("custom_path"), Some(reason)));
        assert!(folder_access_lost(
            &summary("custom_path"),
            Some("Operation not permitted (os error 1)")
        ));
        assert!(!folder_access_lost(&summary("original_path"), Some(reason)));
        assert!(!folder_access_lost(
            &summary("custom_path"),
            Some("Network error: timed out")
        ));
        assert!(!folder_access_lost(&summary("custom_path"), None));
        // "os error 1" must not match "os error 13"-like longer codes wrongly.
        assert!(!reason_is_folder_access("os error 17"));
    }

    /// Re-picking the same folder (with or without a trailing slash) lets
    /// the restore resume; any other folder is refused with the path.
    #[test]
    fn same_folder_check() {
        assert!(is_same_folder("/picked/Docs/", Some("/picked/Docs")));
        assert!(!is_same_folder("/other", Some("/picked/Docs")));
        assert!(!is_same_folder("/picked/Docs", None));
        assert!(!is_same_folder("", Some("")));
        assert!(pick_same_folder_message(Some("/picked/Docs")).contains("/picked/Docs"));
    }

    fn job(destination_type: &str, completed_at: Option<DateTime<Utc>>) -> RestoreJobSummary {
        RestoreJobSummary {
            id: Uuid::now_v7(),
            backup_config_id: Uuid::now_v7(),
            overwrite_behavior: "keep_both".into(),
            destination_type: destination_type.into(),
            destination_storage_id: None,
            destination_prefix: None,
            status: "completed".into(),
            total_files: 1,
            original_bytes: 1,
            restored_bytes: 1,
            started_at: Utc::now(),
            completed_at,
        }
    }

    /// The account's latest job counts as this restore only when it ended
    /// close to this restore's finish and wrote local files.
    #[test]
    fn latest_job_must_be_this_restore() {
        let t = Utc.with_ymd_and_hms(2026, 12, 23, 9, 0, 0).unwrap();
        assert!(is_this_restore(
            &job("custom_path", Some(t + Duration::seconds(3))),
            Some(t)
        ));
        assert!(!is_this_restore(
            &job("custom_path", Some(t + Duration::minutes(10))),
            Some(t)
        ));
        // A restore into a configured storage wrote no file on the phone.
        // The core restore job records it as "configured_storage".
        assert!(!is_this_restore(
            &job("configured_storage", Some(t)),
            Some(t)
        ));
        assert!(!is_this_restore(&job("custom_path", None), Some(t)));
        assert!(!is_this_restore(&job("custom_path", Some(t)), None));
    }

    /// Only completed files with a path get Open, and the list is capped.
    #[test]
    fn openable_files_are_completed_with_paths() {
        let file = |status: &str, path: Option<&str>| DecryptedRestoreJobFileSummary {
            id: Uuid::now_v7(),
            file_path: "/src/x".into(),
            destination_path: path.map(str::to_string),
            original_size: 1,
            restored_size: 1,
            total_chunks: 1,
            chunks_completed: 1,
            status: status.into(),
            error_message: None,
        };
        let files = vec![
            file("completed", Some("/d/a.pdf")),
            file("failed", Some("/d/b.pdf")),
            file("completed", None),
        ];
        assert_eq!(
            openable_files(&files),
            vec![("a.pdf".to_string(), "/d/a.pdf".to_string())]
        );
        let many: Vec<_> = (0..30).map(|_| file("completed", Some("/d/x"))).collect();
        assert_eq!(openable_files(&many).len(), MAX_OPENABLE_FILES);
    }

    /// A restore progress with the given counts; `running` false leaves the
    /// outcome to the caller.
    fn restore(total: usize, done: usize, skipped: usize, running: bool) -> RestoreProgress {
        RestoreProgress {
            phase: "Restoring".into(),
            total_files: total,
            completed_files: done,
            skipped_files: skipped,
            is_running: running,
            ..RestoreProgress::default()
        }
    }

    /// F-19: the running counts agree with the number for 0, 1 and 2 and
    /// stay hidden until the total is known (never "0 of 0").
    #[test]
    fn restore_counts_agree_with_the_number() {
        assert_eq!(restore_file_counts(&restore(0, 0, 0, true)), None);
        assert_eq!(
            restore_file_counts(&restore(1, 0, 0, true)).as_deref(),
            Some("0 of 1 file")
        );
        assert_eq!(
            restore_file_counts(&restore(1, 1, 0, true)).as_deref(),
            Some("1 of 1 file")
        );
        assert_eq!(
            restore_file_counts(&restore(2, 1, 1, true)).as_deref(),
            Some("2 of 2 files (1 skipped, already there)")
        );
    }

    /// F-19: the phone restore line says "1 file restored" and "1 skipped
    /// because it already existed" for one file, plural for more, and
    /// mirrors the desktop wording otherwise.
    #[test]
    fn restore_label_agrees_with_the_number() {
        assert_eq!(
            phone_restore_progress_label(&restore(1, 1, 0, true)).as_deref(),
            Some("Restore: Restoring \u{2014} 1 of 1 file")
        );
        assert_eq!(
            phone_restore_progress_label(&restore(0, 0, 0, true)).as_deref(),
            Some("Restore: Restoring")
        );
        let mut done = restore(1, 1, 0, false);
        done.outcome = Some(RestoreOutcome::Succeeded);
        assert_eq!(
            phone_restore_progress_label(&done).as_deref(),
            Some("Restore completed \u{2014} 1 file restored")
        );
        let mut skipped = restore(2, 1, 1, false);
        skipped.outcome = Some(RestoreOutcome::Succeeded);
        assert_eq!(
            phone_restore_progress_label(&skipped).as_deref(),
            Some(
                "Restore completed \u{2014} 1 file restored, 1 skipped because it already existed"
            )
        );
        let mut two_skipped = restore(4, 2, 2, false);
        two_skipped.outcome = Some(RestoreOutcome::Succeeded);
        assert_eq!(
            phone_restore_progress_label(&two_skipped).as_deref(),
            Some(
                "Restore completed \u{2014} 2 files restored, 2 skipped because they already existed"
            )
        );
        let mut cancelled = restore(3, 0, 0, false);
        cancelled.outcome = Some(RestoreOutcome::Cancelled);
        assert_eq!(
            phone_restore_progress_label(&cancelled).as_deref(),
            Some("Restore cancelled. 0 files restored; you can resume it.")
        );
        let mut stopped = restore(3, 1, 0, false);
        stopped.outcome = Some(RestoreOutcome::Interrupted("the app closed".into()));
        assert_eq!(
            phone_restore_progress_label(&stopped).as_deref(),
            Some("Restore stopped: the app closed. 1 file restored; you can resume it.")
        );
        let mut failed = restore(3, 1, 0, false);
        failed.outcome = Some(RestoreOutcome::Failed("disk full".into()));
        assert_eq!(
            phone_restore_progress_label(&failed).as_deref(),
            Some("Restore failed: disk full")
        );
        // No restore ran: nothing to say.
        assert_eq!(phone_restore_progress_label(&restore(0, 0, 0, false)), None);
    }

    /// A restored-file row of a job detail, with only the fields the rules
    /// read (status and where the file was written).
    fn restored_file(status: &str, path: Option<&str>) -> DecryptedRestoreJobFileSummary {
        DecryptedRestoreJobFileSummary {
            id: Uuid::now_v7(),
            file_path: "/src/x".into(),
            destination_path: path.map(str::to_string),
            original_size: 1,
            restored_size: 1,
            total_chunks: 1,
            chunks_completed: 1,
            status: status.into(),
            error_message: None,
        }
    }

    /// The gallery rule sees every restored file, not the 20 listed with
    /// Open: only completed files with a path count.
    #[test]
    fn restored_paths_are_every_completed_file() {
        let mut files: Vec<_> = (0..30)
            .map(|i| restored_file("completed", Some(&format!("/d/{i}.txt"))))
            .collect();
        files.push(restored_file(
            "failed",
            Some("/storage/emulated/0/DCIM/x.jpg"),
        ));
        files.push(restored_file("completed", None));
        let paths = restored_paths(&files);
        assert_eq!(paths.len(), 30);
        assert!(!paths.contains(&"/storage/emulated/0/DCIM/x.jpg"));
    }

    /// The gallery sentence shows on Android only after a file went into a
    /// photo or video folder, at any depth (Camera sub-folder, an album in
    /// Pictures, a card's DCIM), and never for the CloudLess folder, a
    /// look-alike name, iOS, or a restore into a configured storage.
    #[test]
    fn gallery_sentence_only_after_a_restore_into_a_media_folder() {
        let android = |paths: &[&str]| {
            restored_into_media_folder(PhonePlatform::Android, "custom_path", paths)
        };
        assert!(android(&["/storage/emulated/0/DCIM/Camera/IMG_1.jpg"]));
        assert!(android(&["/storage/emulated/0/Pictures/Trips/a.png"]));
        assert!(android(&["/storage/emulated/0/Movies/clip.mp4"]));
        assert!(android(&["/storage/1A2B-3C4D/DCIM/Camera/b.jpg"]));
        // One media file among others is enough.
        assert!(android(&[
            "/storage/emulated/0/Download/CloudLess/notes.txt",
            "/storage/emulated/0/DCIM/c.jpg",
        ]));
        // The default restore folder, a folder named like a media folder
        // deeper down, and the media folder path itself are not files in it.
        assert!(!android(&[
            "/storage/emulated/0/Download/CloudLess/IMG_1.jpg"
        ]));
        assert!(!android(&["/storage/emulated/0/Documents/DCIM/a.jpg"]));
        assert!(!android(&["/storage/emulated/0/DCIM"]));
        assert!(!android(&[]));
        assert!(!restored_into_media_folder(
            PhonePlatform::Ios,
            "custom_path",
            &["/storage/emulated/0/DCIM/a.jpg"]
        ));
        assert!(!restored_into_media_folder(
            PhonePlatform::Android,
            CONFIGURED_STORAGE_DESTINATION,
            &["/storage/emulated/0/DCIM/a.jpg"]
        ));
    }
}
