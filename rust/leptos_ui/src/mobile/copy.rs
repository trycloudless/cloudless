//! All user-facing text of the phone shell.
//!
//! Decision 9 of the phone design: the phone app talks about "this phone" and
//! "devices", never "this computer". The desktop strings that say "computer"
//! are mapped to phone wording here ([`phone_wording`]), and the lint test
//! (`ux_lint_tests`, rule 13) keeps the word out of every other phone file, so
//! any device wording on the phone has to come through this module.
//!
//! Text marked `proposed copy` is not in the design and waits for Rohit's
//! review; everything else is copied from the phone wireframes.

use api_types::file_filter::FileTypeGroup;
use api_types::local_device::{DeviceSummary, RETIRED_DEVICE_MESSAGE};

use crate::components::main_layout::main_layout::RESTORE_ONLY_HINT;
use crate::mobile::restore_model::PhonePlatform;

// ── Tabs ─────────────────────────────────────────────────────────────

/// Tab bar labels, left to right (wireframes 13, 15, 22, 29).
pub const TAB_LABELS: [&str; 4] = ["Home", "Files", "Backups", "Settings"];
/// Tab bar glyphs, matching [`TAB_LABELS`].
pub const TAB_GLYPHS: [&str; 4] = ["\u{2302}", "\u{1F4C1}", "\u{21BB}", "\u{2699}"];
/// Tab bar `data-testid`s, matching [`TAB_LABELS`].
pub const TAB_TEST_IDS: [&str; 4] = ["tab-home", "tab-files", "tab-backups", "tab-settings"];

// ── Shared ───────────────────────────────────────────────────────────

/// Accessible name of the app-bar back button. proposed copy
pub const BACK_LABEL: &str = "Back";

/// Shown on screens that are still placeholders in this build, so an empty
/// state is never mistaken for the user's real data. proposed copy
pub const PREVIEW_NOTICE: &str = "Preview: this screen doesn't show your data yet.";

// ── Home (13) ────────────────────────────────────────────────────────

// The status headlines themselves are the desktop wording, shared from
// `main_layout::dashboard_status` (NOT_SET_UP_TITLE, PROTECTED_TITLE, ...).

/// Badge of the stale state (wireframe 13): the last success of this phone's
/// folders is older than [`STALE_AFTER_DAYS`](crate::components::main_layout::dashboard_status::STALE_AFTER_DAYS).
pub const HOME_STALE_TITLE: &str = "Backups are older than 7 days";
/// Detail of the stale state (wireframe 13). proposed copy
pub const HOME_STALE_DETAIL: &str = "This phone's folders haven't been backed up for more than 7 days. Phones don't back up in the background yet; open CloudLess and back up.";
/// Note under a running backup (wireframes 13 and 14). proposed copy
pub const HOME_KEEP_OPEN: &str = "Keep CloudLess open until the backup finishes.";
/// Detail of Home's Recent activity row for a running backup whose live
/// progress this phone does not follow (F-15).
pub const HOME_ACTIVITY_RUNNING: &str = "Running...";

/// The keep-open note under a running backup, the one copy for Home's
/// running card and the run screens (F-15): iOS also says that switching
/// apps pauses the backup (wireframe 25); other phones get the short note.
pub fn keep_open_note(platform: PhonePlatform) -> &'static str {
    match platform {
        PhonePlatform::Ios => RUN_KEEP_OPEN_IOS,
        PhonePlatform::Android | PhonePlatform::Other => HOME_KEEP_OPEN,
    }
}
/// Headline of a backup that stopped before it finished (wireframe 13).
pub const HOME_INTERRUPTED_TITLE: &str = "Backup interrupted";
/// Button that continues an interrupted or cancelled backup (wireframe 13).
pub const RESUME_LABEL: &str = "Resume";
/// Button that opens Back up now (wireframe 13).
pub const BACK_UP_NOW_LABEL: &str = "Back up now";
/// Button of a restore-only phone (wireframe 13).
pub const BROWSE_FILES_LABEL: &str = "Browse files";
/// Shown instead of the last successful backup when the status couldn't load
/// while offline (wireframe 13). proposed copy
pub const HOME_OFFLINE_LAST_OK: &str = "Last successful backup is unknown while offline.";
/// Recent activity heading (wireframe 13, desktop wording).
pub const HOME_ACTIVITY_HEAD: &str = "Recent Activity";
/// Recent activity with no backup and no restore yet (desktop wording).
pub const HOME_NO_ACTIVITY: &str = "No activity yet. Run your first backup to see it here.";
/// Button of the interrupted restore banner, opening screen 20 (S4).
/// proposed copy
pub const HOME_RESTORE_OPEN: &str = "Open";
/// Accessible label of the stats pair (wireframe 13). proposed copy
pub const HOME_STATS_LABEL: &str = "Backup totals";
/// Title of the report detail screen (wireframe 27).
pub const BACKUP_REPORT_TITLE: &str = "Backup report";
/// Title of the restore report detail screen (wireframe 27). proposed copy
pub const RESTORE_REPORT_TITLE: &str = "Restore report";
/// Title of the running backup's detail (wireframe 14). proposed copy
pub const ACTIVE_JOB_TITLE: &str = "Backup in progress";
/// Title of the interrupted restore screen (wireframe 20). proposed copy
pub const INTERRUPTED_RESTORE_TITLE: &str = "Interrupted restore";

// ── Files (15) ───────────────────────────────────────────────────────

/// Search field placeholder on the folder list (wireframe 15).
pub const FILES_SEARCH_PLACEHOLDER: &str = "Search files...";
/// Folder list empty state (wireframe 15).
pub const FILES_EMPTY: &str = "No folders are being protected yet";
/// Footer under the folder list (wireframe 15). proposed copy
pub const FILES_ALL_DEVICES_NOTE: &str =
    "Folders from all your devices are listed. Each device keeps its own backups.";

/// Chip on this phone's own folders in the folder list (wireframe 15).
pub const FILES_THIS_DEVICE: &str = "This device";
/// Error when the folder list can't load is built by the shared store
/// ("Couldn't load your backups. {reason}"); this is the folder screen's
/// way back to the list after its own error (wireframe 16).
pub const FILES_BACK_TO_BACKUPS: &str = "Back to backups";

// ── Folder browser (16) ──────────────────────────────────────────────

/// Starts selection mode on a folder screen (wireframe 16).
pub const FOLDER_SELECT: &str = "Select";
/// Accessible name of the folder screen's overflow menu button. proposed copy
pub const FOLDER_MENU_LABEL: &str = "More actions";
/// Overflow menu: show system files (wireframe 16, desktop wording).
pub const FOLDER_SHOW_SYSTEM: &str = "Show system files";
/// Overflow menu: hide system files again. proposed copy
pub const FOLDER_HIDE_SYSTEM: &str = "Hide system files";
/// Overflow menu: select every file in the list (wireframe 16).
pub const FOLDER_SELECT_ALL: &str = "Select all";
/// Overflow menu entry and title of the Bin screen (wireframes 16, 21).
pub const BIN_TITLE: &str = "Bin";
/// The type filter chips (wireframe 16), in order.
pub const FILE_TYPE_CHIPS: [(&str, FileTypeGroup); 6] = [
    ("All", FileTypeGroup::All),
    ("Documents", FileTypeGroup::Documents),
    ("Images", FileTypeGroup::Images),
    ("Videos", FileTypeGroup::Videos),
    ("Audio", FileTypeGroup::Audio),
    ("Archives", FileTypeGroup::Archives),
];
/// Accessible name of the chip row. proposed copy
pub const FILE_TYPE_CHIPS_LABEL: &str = "File type";
/// Clears the search after "No files matching" (wireframe 16).
pub const FOLDER_CLEAR_SEARCH: &str = "Clear search";
/// Empty folder (wireframe 16).
pub const FOLDER_EMPTY: &str = "No backed up files found";
/// Detail under [`FOLDER_EMPTY`] (wireframe 16).
pub const FOLDER_EMPTY_DETAIL: &str = "Back up this folder to see its files here.";
/// Shown when a sub-folder is gone from the tree (its last file moved to the
/// Bin while it was open). proposed copy
pub const FOLDER_GONE: &str = "This folder has no backed up files any more.";
/// Bulk bar: restore the selected files (wireframe 16).
pub const BULK_RESTORE: &str = "Restore";
/// Bulk bar and file detail: move to the Bin (wireframe 16, desktop wording).
pub const BULK_MOVE_TO_BIN: &str = "Move to Bin";
/// Title of the bulk "Move to Bin?" confirmation (desktop wording).
pub const BULK_BIN_CONFIRM_TITLE: &str = "Move to Bin?";

// ── Bin (21) ─────────────────────────────────────────────────────────

/// Empty Bin (wireframe 21).
pub const BIN_EMPTY: &str = "Bin is empty";
/// A Bin row's restore button (wireframe 21).
pub const BIN_RESTORE: &str = "Restore";
/// The same button while the version comes back (wireframe 21).
pub const BIN_RESTORING: &str = "Restoring...";

// ── Versions and restore (17-20) ─────────────────────────────────────

/// A version's restore button (wireframe 17).
pub const VERSION_RESTORE: &str = "Restore";
/// A version that isn't restorable yet, stated in text (wireframe 17).
pub const VERSION_NOT_BACKED_UP: &str = "Not fully backed up yet";
/// The disabled restore button of such a version (wireframe 17).
pub const VERSION_CANT_RESTORE: &str = "Can't restore";
/// Moves one version to the Bin (wireframe 17).
pub const VERSION_MOVE_TO_BIN: &str = "Move to Bin";
/// Moves every version of the file to the Bin (wireframe 17).
pub const VERSIONS_MOVE_ALL_TO_BIN: &str = "Move all versions to Bin";
/// Title of the restore sheet (wireframe 18, desktop wording).
pub const RESTORE_SHEET_TITLE: &str = "Restore Files";
/// Heading of the destination list (wireframe 18).
pub const RESTORE_DESTINATION_HEAD: &str = "Destination";
/// Heading of the conflict policy (wireframe 18).
pub const RESTORE_IF_EXISTS_HEAD: &str = "If file exists";
/// Shown under the policy when Overwrite is chosen (desktop wording).
pub const RESTORE_OVERWRITE_WARNING: &str =
    "Existing files at the destination will be overwritten. This cannot be undone.";
/// Goes to the confirm step (wireframe 18).
pub const RESTORE_REVIEW: &str = "Review & Restore";
/// Heading of the confirm step (desktop wording).
pub const RESTORE_CONFIRM_HEAD: &str = "Confirm Restore";
/// Confirm-step row labels (desktop wording).
pub const RESTORE_ROW_FILES: &str = "Files";
pub const RESTORE_ROW_SIZE: &str = "Total size";
/// What happens on the phone during a restore (wireframe 18). proposed copy
pub const RESTORE_DECRYPT_NOTE: &str = "CloudLess decrypts the files on this phone.";
/// Starts the restore (desktop wording).
pub const RESTORE_CONFIRM: &str = "Confirm & Restore";
/// The confirm button while the start request runs (desktop wording).
pub const RESTORE_CONFIRM_BUSY: &str = "Restoring...";
/// Back from the confirm step (desktop wording).
pub const RESTORE_BACK: &str = "Back";
/// Title of the restore progress screen (wireframe 19).
pub const RESTORE_PROGRESS_TITLE: &str = "Restore";
/// Progress bar label (wireframe 19, desktop wording).
pub const RESTORE_OVERALL: &str = "Overall";
/// Note under a running restore (wireframe 19). proposed copy
pub const RESTORE_KEEP_OPEN: &str = "Keep CloudLess open until the restore finishes. Locking stops it; it resumes after you unlock.";
/// Stops the running restore (wireframe 19).
pub const RESTORE_CANCEL: &str = "Cancel restore";
/// Opens a restored file (wireframe 19).
pub const RESTORE_OPEN_FILE: &str = "Open";
/// Shares a restored file through the system share sheet (wireframe 19).
pub const RESTORE_SHARE_FILE: &str = "Share";
/// Detail of the Original location row when the backed-up folder is gone or
/// can't be read now; the row is then off (Android only).
pub const RESTORE_ORIGINAL_UNREACHABLE: &str =
    "This folder can't be reached on this phone right now.";
/// The one sentence under the result of an Android restore that wrote into a
/// photo or video folder: the files were handed to the media scanner, so the
/// gallery apps pick them up. Shown nothing otherwise.
pub const RESTORE_MEDIA_GALLERY_NOTE: &str =
    "Photos and videos you restored show up in Gallery and Google Photos within a minute.";
/// Opens the restore folder in the Files app on iOS (wireframe 19).
pub const RESTORE_OPEN_IN_FILES: &str = "Open in Files";
/// Opens the Downloads app on Android, where the restore folder lives.
// proposed copy
pub const RESTORE_SHOW_IN_DOWNLOADS: &str = "Show in Downloads";
/// Closes a finished restore's result (wireframe 19).
pub const RESTORE_DONE: &str = "Done";
/// Closes a cancelled or failed restore's result (wireframe 19).
pub const RESTORE_DISMISS: &str = "Dismiss";
/// No restore to show (opened after the result was dismissed). proposed copy
pub const RESTORE_NONE: &str = "No restore is running.";
/// Discards an interrupted restore (desktop wording).
/// Progress screen link to screen 20 after a restore stopped. proposed copy
pub const RESTORE_RESUME_OR_DISCARD: &str = "Resume or discard";
/// Heading over the restored files offered with Open. proposed copy
pub const RESTORE_FILES_HEAD: &str = "Restored files";
/// Interrupted restore: resume button.
pub const RESTORE_RESUME: &str = "Resume";
/// Interrupted restore: resume button while the request runs.
pub const RESTORE_RESUMING: &str = "Resuming...";
pub const RESTORE_DISCARD: &str = "Discard";
/// Title of the discard confirmation (desktop wording).
pub const RESTORE_DISCARD_TITLE: &str = "Discard interrupted restore?";
/// Nothing left to resume (screen 20 opened after it was dealt with).
/// proposed copy
pub const RESTORE_NOTHING_INTERRUPTED: &str = "There's no unfinished restore.";
/// Heading of the folder-access-lost frame (wireframe 20). proposed copy
pub const RESTORE_FOLDER_LOST_TITLE: &str = "Choose the folder again";
/// Why the folder must be chosen again (wireframe 20). proposed copy
pub const RESTORE_FOLDER_LOST_DETAIL: &str = "CloudLess no longer has access to the folder this restore was writing to. This happens after reinstalling the app or when the folder was moved. Choose it again to resume.";
/// Re-picks the folder (wireframe 20).
pub const RESTORE_CHOOSE_FOLDER: &str = "Choose folder…";

/// Label of a folder's device in the folder list: the device's name, or
/// "Unnamed {platform} device" when it has none, plus "(replaced)" for a
/// retired device. `None` for this phone's own folders (they carry
/// [`FILES_THIS_DEVICE`]) and when the device is unknown. The phone version of
/// the desktop's `folder_device_label`, whose fallback names a computer.
pub fn phone_folder_device_label(
    device: Option<&DeviceSummary>,
    is_current: bool,
) -> Option<String> {
    if is_current {
        return None;
    }
    let device = device?;
    let name = phone_device_name(device.display_name.as_deref(), &device.platform);
    Some(if device.retired_at.is_some() {
        format!("{name} (replaced)")
    } else {
        name
    })
}

// ── Backups (22) ─────────────────────────────────────────────────────

/// Segments of the Backups tab root (wireframe 22).
pub const BACKUPS_SEGMENTS: [&str; 3] = ["Folders", "Backup reports", "Restore reports"];
/// Accessible name of the Backups segmented control. proposed copy
pub const BACKUPS_SEGMENTS_LABEL: &str = "Backups view";
/// Backup folder list empty state (wireframe 22).
pub const BACKUPS_EMPTY: &str = "No folders are being protected yet.";
/// Footer under this phone's folders (wireframe 22). proposed copy
pub const BACKUPS_OTHER_DEVICES_NOTE: &str = "Folders on other devices are listed in Files. They can be restored here but only back up from their own device.";
/// Heading over this phone's folders (wireframe 22).
pub const BACKUPS_THIS_PHONE: &str = "This phone";
/// Add a folder, under the list (wireframe 22).
pub const BACKUPS_ADD_FOLDER: &str = "+ Add folder";
/// Add a folder, in the empty state (wireframe 22, desktop wording).
pub const BACKUPS_ADD_FIRST: &str = "Add Folder to Protect";
/// A folder that backs up (wireframe 22, desktop badge).
pub const BACKUPS_ACTIVE: &str = "Active";
/// A paused folder (wireframe 22, desktop badge).
pub const BACKUPS_DISABLED: &str = "Disabled";
/// Run one folder's backup (wireframe 22, desktop button).
pub const BACKUPS_RUN_NOW: &str = "Run Now";
/// The folder whose backup is running (wireframe 22).
pub const BACKUPS_RUNNING: &str = "Running";
/// Why a paused folder has no Run Now (desktop caption).
pub const BACKUPS_CONFIG_DISABLED: &str = "Config disabled";
/// Why a replaced phone's folder has no Run Now (wireframe 22, decision 9).
pub const PHONE_REPLACED_REASON: &str = "Phone replaced \u{2014} restore only";
/// Restore-only note over the folders (wireframe 22).
pub const PHONE_REPLACED_FOLDERS_NOTE: &str = "This phone was replaced by another device, so it can't back up any more. Its backups are kept and can still be restored.";
/// The unreadable folders banner (wireframe 22).
pub const BACKUPS_UNREADABLE_BANNER: &str = "Folders that can't be read";
/// The banner's action (wireframe 22).
pub const BACKUPS_UNREADABLE_REVIEW: &str = "Review";

/// Banner text with the count: "Folders that can't be read · 2".
pub fn unreadable_banner_text(count: usize) -> String {
    format!("{BACKUPS_UNREADABLE_BANNER} \u{b7} {count}")
}

/// Second line of a folder row: "Active · 1,204 files protected". The count
/// is left out until it is known.
pub fn folder_row_status(is_active: bool, protected: Option<&str>) -> String {
    let state = if is_active {
        BACKUPS_ACTIVE
    } else {
        BACKUPS_DISABLED
    };
    match protected {
        Some(p) => format!("{state} \u{b7} {p}"),
        None => state.to_string(),
    }
}

// ── Photos & videos (Backups, Android) ─────────────────────────────

/// The preset card's title on the Backups tab, and its sheet's title.
/// proposed copy
pub const PHOTOS_TITLE: &str = "Photos & videos";
/// The card's line under the title. proposed copy
pub const PHOTOS_CARD_BODY: &str = "Back up this phone's camera, pictures and movies folders.";
/// The card's action. proposed copy
pub const PHOTOS_CARD_ACTION: &str = "Set up";
/// Where the card would be, on iOS (A1 decision).
pub const PHOTOS_IOS_NOTE: &str =
    "Photos library backup is coming later. Folders in the Files app can be backed up now.";
/// The sheet's lead. proposed copy
pub const PHOTOS_SHEET_LEAD: &str = "Each folder is backed up on its own, like any other folder. Files are encrypted on the device before upload.";
/// Accessible name of the sheet's folder list. proposed copy
pub const PHOTOS_FOLDERS_LABEL: &str = "Folders found";
/// What the preset leaves out, under the list. proposed copy
pub const PHOTOS_EXCLUSIONS_NOTE: &str =
    "Thumbnails, deleted and unfinished items, caches and temporary files are skipped.";
/// No preset folder exists on this phone. proposed copy
pub const PHOTOS_NONE_FOUND: &str = "No photo or video folders were found on this phone.";
/// Looking for the folders failed (the reason follows). proposed copy
pub const PHOTOS_LIST_ERROR: &str = "Couldn't look for photo folders.";
/// A folder this phone already backs up. proposed copy
pub const PHOTOS_ALREADY_ADDED: &str = "Already backed up";
/// Nothing ticked. proposed copy
pub const PHOTOS_NONE_SELECTED: &str = "Choose at least one folder.";
/// Creates the chosen folders (A1 brief).
pub const PHOTOS_SUBMIT: &str = "Back up these folders";
/// While the folders are being created. proposed copy
pub const PHOTOS_SUBMIT_BUSY: &str = "Adding folders\u{2026}";
/// Closes the sheet after a partial result. proposed copy
pub const PHOTOS_DONE: &str = "Done";
/// Name of `<primary>/DCIM` in the sheet and of a new preset folder.
pub const PHOTOS_KIND_CAMERA: &str = "Camera";
/// Name of `<primary>/Pictures` in the sheet and of a new preset folder.
pub const PHOTOS_KIND_PICTURES: &str = "Pictures";
/// Name of `<primary>/Movies` in the sheet and of a new preset folder.
pub const PHOTOS_KIND_MOVIES: &str = "Movies";
/// Name of an SD card's DCIM in the sheet and of a new preset folder.
/// proposed copy
pub const PHOTOS_KIND_SD_CARD_CAMERA: &str = "SD card camera";
/// Shown above "Back up these folders" while the photo location
/// permission has not been asked yet; Android's question follows the tap
/// (A2 brief).
pub const PHOTOS_LOCATION_REASON: &str = "CloudLess will then ask to read photo locations, so the place a photo was taken is kept in the backed-up copy.";
/// The warning row on the Photos & videos card and the preset's folder
/// rows when the photo location permission is refused (A2 brief).
pub const PHOTOS_LOCATION_WARNING: &str = "Photo locations may not be backed up";
/// The warning row's button: opens this app's page in the system settings.
pub const PHOTOS_LOCATION_OPEN_SETTINGS: &str = "Open settings";
/// When the app's settings page can't be opened: where to find it by hand.
/// proposed copy
pub const APP_SETTINGS_UNAVAILABLE: &str =
    "Couldn't open settings. Open Settings, then Apps, then CloudLess, then Permissions.";

/// A found folder's size line: "1,204 items \u{b7} 3.2 GB", "1 item
/// \u{b7} 512 B", "Empty". A capped count is a lower bound, so it says
/// "More than 20,000 items" rather than an exact or "about" figure.
pub fn photo_folder_size_text(files: u64, bytes: u64, capped: bool) -> String {
    let n = i64::try_from(files).unwrap_or(i64::MAX);
    if capped {
        format!("More than {}", count_text(n, "item", "items"))
    } else if files == 0 {
        "Empty".to_string()
    } else {
        format!(
            "{} \u{b7} {}",
            count_text(n, "item", "items"),
            shared_ui::utils::format_bytes(bytes)
        )
    }
}

/// Names joined for a sentence: "A", "A and B", "A, B and C".
pub fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Said before saving when the plan has no room for every ticked folder:
/// which ones will not be added. No upgrade wording on the phone.
/// proposed copy
pub fn photos_room_note(room: usize, left_out: &[String]) -> String {
    let left = and_list(left_out);
    if room == 0 {
        format!(
            "Your plan has no room for more folders, so {left} can't be added. Remove a folder you no longer need to make room."
        )
    } else {
        format!(
            "Your plan has room for {}, so {left} won't be added.",
            count_text_usize(room, "more folder", "more folders")
        )
    }
}

/// What happened after saving, one sentence per kind of result, for the
/// sheet to show when not every folder was added. proposed copy
pub fn photos_outcome_lines(
    added: &[String],
    over_limit: &[String],
    failed: &[(String, String)],
) -> Vec<String> {
    let mut lines = Vec::new();
    if !added.is_empty() {
        lines.push(format!("Added {}.", and_list(added)));
    }
    if !over_limit.is_empty() {
        lines.push(format!(
            "Not added, because your plan's folder limit was reached: {}.",
            and_list(over_limit)
        ));
    }
    for (name, reason) in failed {
        lines.push(format!("Couldn't add {name}. {reason}"));
    }
    lines
}

// ── Add folder (23) ──────────────────────────────────────────────────

/// Add folder title (wireframe 23).
pub const ADD_FOLDER_TITLE: &str = "Add folder";
/// Add folder lead: the honest security line (wireframe 23).
pub const ADD_FOLDER_LEAD: &str =
    "Choose a folder on this phone to back up. Files are encrypted on the device before upload.";
/// The picked folder (wireframe 23).
pub const ADD_FOLDER_FOLDER_LABEL: &str = "Folder";
/// Opens the folder picker (wireframe 23).
pub const ADD_FOLDER_CHOOSE: &str = "Choose a folder\u{2026}";
/// iOS hint under the folder (wireframe 23).
pub const ADD_FOLDER_IOS_HINT: &str = "Choose a folder in the Files app.";
/// Shown when the folder is inside Downloads (wireframe 23). proposed copy
pub const ADD_FOLDER_DOWNLOADS_NOTE: &str =
    "Picked from Downloads: the subfolder you chose is backed up, not all of Downloads.";
/// Accessible name of the Android quick folders. proposed copy
pub const ADD_FOLDER_QUICK_LABEL: &str = "Common folders";
/// Android quick folders: label shown and `resolve_standard_dir` key (no
/// Desktop or Home on a phone, wireframe 23).
pub const ADD_FOLDER_QUICK_DIRS: [&str; 3] = ["Documents", "Pictures", "Downloads"];
/// The folder's name (wireframe 23).
pub const ADD_FOLDER_NAME_LABEL: &str = "Name";
/// The storage the folder backs up to (wireframe 23).
pub const ADD_FOLDER_STORAGE_LABEL: &str = "Storage";
/// Shown when no storage can take a new folder (desktop wording).
pub const ADD_FOLDER_NO_STORAGE: &str = "No storage is connected yet.";
/// Asked when the name is blank. proposed copy
pub const ADD_FOLDER_NAME_REQUIRED: &str = "Enter a name for this folder.";
/// Asked when no folder is chosen. proposed copy
pub const ADD_FOLDER_FOLDER_REQUIRED: &str = "Choose a folder first.";
/// The primary action (wireframe 23).
pub const ADD_FOLDER_SUBMIT: &str = "Add folder";
/// While the folder is saved. proposed copy
pub const ADD_FOLDER_SUBMIT_BUSY: &str = "Adding\u{2026}";
/// The storage list could not load (desktop wording); the reason follows.
pub const ADD_FOLDER_STORAGES_ERROR: &str = "Couldn't load your storage locations.";
/// The quick folder could not be found; the reason follows. proposed copy
pub const ADD_FOLDER_QUICK_ERROR: &str = "Couldn't find that folder.";

/// Android explainer before the system "All files access" screen (wireframe 23).
pub const FOLDER_ACCESS_TITLE: &str = "Allow access to your files";
/// Explainer body (wireframe 23).
pub const FOLDER_ACCESS_BODY: &str = "To back up a folder, CloudLess needs Android\u{2019}s \u{201c}All files access\u{201d}. It reads only the folders you choose. Files are encrypted on this phone before upload.";
/// Explainer: open the system screen (wireframe 23).
pub const FOLDER_ACCESS_OPEN: &str = "Open settings";
/// Explainer: close it (wireframe 23).
pub const FOLDER_ACCESS_NOT_NOW: &str = "Not now";
/// Access was denied (wireframe 23).
pub const FOLDER_ACCESS_DENIED: &str = "CloudLess can\u{2019}t back up folders without \u{201c}All files access\u{201d}. You can still restore files.";
/// Under the denied note (wireframe 23).
pub const FOLDER_ACCESS_RECHECK: &str = "Checked again when you come back from Settings.";
/// The system screen can't be opened from the app. proposed copy
pub const FOLDER_ACCESS_SETTINGS_UNAVAILABLE: &str = "Open Android Settings \u{203a} Apps \u{203a} CloudLess and allow \u{201c}All files access\u{201d}.";
/// A picked folder that isn't on the phone's storage (wireframe 23).
pub const FOLDER_UNUSABLE: &str = "This folder can\u{2019}t be backed up. It belongs to a cloud app, not to this phone\u{2019}s storage. Choose a folder on the phone.";
/// A saved folder the phone can't read now (permission off, folder gone):
/// shown instead of starting a backup, after a run that found nothing, and
/// on Home (walkfix 3, fix H). Android wording; see [`folder_cant_read_copy`].
pub const FOLDER_CANT_READ: &str =
    "CloudLess can\u{2019}t read this folder. Allow All files access, or choose the folder again.";
/// The iOS wording of [`FOLDER_CANT_READ`]: iOS has no "All files access",
/// and Settings can't bring back a moved folder (walkfix 8, F-12). proposed copy
pub const FOLDER_CANT_OPEN_IOS: &str = "CloudLess can\u{2019}t open this folder. It may have been moved, renamed or deleted, or CloudLess no longer has access to it. Choose it again.";
/// iOS action of the can't-read note: the folder picker. proposed copy
pub const FOLDER_CHOOSE_AGAIN: &str = "Choose folder again";
/// The folder picked with [`FOLDER_CHOOSE_AGAIN`] is not the saved one; a
/// saved folder can't be pointed at another path. proposed copy
pub const FOLDER_REPICK_DIFFERENT: &str = "That\u{2019}s a different folder. Choose the same folder to keep backing it up, or add the other one as a new folder.";

/// What the can't-read note's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CantReadAction {
    /// Android: the system "All files access" page.
    OpenSettings,
    /// iOS: the folder picker, to give access to the same folder again.
    ChooseAgain,
}

/// Text, button label and action of the can't-read note.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderCantReadCopy {
    pub text: &'static str,
    pub action_label: &'static str,
    pub action: CantReadAction,
}

/// The can't-read note per platform. Android (and the desktop preview, which
/// has the Android behaviour) keeps the round 3 text and Open settings; iOS
/// names what can go wrong there and offers the folder picker.
pub fn folder_cant_read_copy(platform: PhonePlatform) -> FolderCantReadCopy {
    match platform {
        PhonePlatform::Ios => FolderCantReadCopy {
            text: FOLDER_CANT_OPEN_IOS,
            action_label: FOLDER_CHOOSE_AGAIN,
            action: CantReadAction::ChooseAgain,
        },
        PhonePlatform::Android | PhonePlatform::Other => FolderCantReadCopy {
            text: FOLDER_CANT_READ,
            action_label: FOLDER_ACCESS_OPEN,
            action: CantReadAction::OpenSettings,
        },
    }
}

/// Home card title for a folder the phone can't read. proposed copy
pub fn home_folder_needs_attention(name: &str) -> String {
    format!("{name} needs attention")
}
/// A picked folder the app can't read by its path. proposed copy
pub const FOLDER_UNREADABLE: &str =
    "CloudLess can\u{2019}t read this folder. Choose another folder on this phone.";
/// iOS would not let the app keep access to the folder. proposed copy
pub const FOLDER_ACCESS_NOT_KEPT: &str = "This phone didn\u{2019}t let CloudLess keep access to this folder, so backups would stop after a restart. Choose the folder again.";
/// Lead of a folder picker failure; the error's own message follows.
pub const FOLDER_PICKER_ERROR: &str = "Couldn\u{2019}t open the folder picker.";

// ── Folder settings (24) ─────────────────────────────────────────────

/// Fact rows (wireframe 24).
pub const FOLDER_ROW_NAME: &str = "Name";
/// See [`FOLDER_ROW_NAME`].
pub const FOLDER_ROW_SOURCE: &str = "Source";
/// See [`FOLDER_ROW_NAME`].
pub const FOLDER_ROW_STORAGE: &str = "Storage";
/// See [`FOLDER_ROW_NAME`].
pub const FOLDER_ROW_ENCRYPTION: &str = "Encryption";
/// The cipher, as on the desktop folder card.
pub const FOLDER_ENCRYPTION_VALUE: &str = "AES-256-GCM";
/// Editable rows (wireframe 24).
pub const FOLDER_ROW_EXCLUSIONS: &str = "Exclusions";
/// See [`FOLDER_ROW_EXCLUSIONS`].
pub const FOLDER_ROW_CLEANUP: &str = "Cleanup";
/// The on/off switch (wireframe 24).
pub const FOLDER_SWITCH_LABEL: &str = "Back up this folder";
/// Under the switch (wireframe 24).
pub const FOLDER_SWITCH_HINT: &str = "Turn off to pause it. Files already backed up are kept.";
/// Disable confirmation title (wireframe 24, desktop wording).
pub const FOLDER_DISABLE_TITLE: &str = "Disable this backup?";
/// Disable confirmation button (wireframe 24, desktop wording).
pub const FOLDER_DISABLE_CONFIRM: &str = "Disable backup";
/// The folder is not in the list any more (deleted elsewhere). proposed copy
pub const FOLDER_SETTINGS_GONE: &str = "This folder isn't in your backups any more.";

/// Disable confirmation body: no "Scheduled", phones have no scheduler
/// (wireframe 24, decision 17). proposed copy
pub fn folder_disable_body(name: &str) -> String {
    format!(
        "Backups of \u{201c}{name}\u{201d} from this phone will stop until you turn it on again. Files already backed up are kept."
    )
}

/// Rename screen title (wireframe 24).
pub const RENAME_TITLE: &str = "Rename";
/// The name field (wireframe 24, desktop wording).
pub const RENAME_LABEL: &str = "Config Name";
/// Save in the app bar (wireframe 24).
pub const SAVE_LABEL: &str = "Save";
/// While saving. proposed copy
pub const SAVE_BUSY: &str = "Saving\u{2026}";

/// Cleanup choices (wireframe 24).
pub const CLEANUP_NEVER: &str = "Never";
/// See [`CLEANUP_NEVER`].
pub const CLEANUP_AFTER: &str = "Delete from this phone after backup";
/// The days field (wireframe 24).
pub const CLEANUP_DAYS_LABEL: &str = "Days after backup (1 to 3650)";
/// What cleanup does, said plainly (wireframe 24, decision 11). proposed copy
pub const CLEANUP_WARNING: &str = "This deletes the original files from this phone. They stay in your backup and can be restored.";
/// Cleanup confirmation title (wireframe 24, desktop wording).
pub const CLEANUP_CONFIRM_TITLE: &str = "Delete local copies after backup?";
/// Cleanup confirmation button (wireframe 24, desktop wording).
pub const CLEANUP_CONFIRM_LABEL: &str = "Confirm cleanup";

/// Cleanup confirmation body: the desktop sentence with "this phone".
pub fn phone_cleanup_confirm_body(folder: &str, days: u16) -> String {
    let days = count_text(i64::from(days), "day", "days");
    format!(
        "Files in {folder} will be deleted from this phone {days} after they're backed up. They stay in your backup."
    )
}

/// Exclusions screen: no rules. proposed copy
pub const EXCLUSIONS_NONE: &str = "No exclusions. Every file in the folder is backed up.";
/// Exclusions screen: rules are edited elsewhere for now. proposed copy
pub const EXCLUSIONS_READ_ONLY: &str = "Exclusion rules can't be changed on the phone yet.";
/// Preview button (desktop wording).
pub const EXCLUSIONS_PREVIEW: &str = "Preview exclusions";
/// While previewing (desktop wording).
pub const EXCLUSIONS_PREVIEW_BUSY: &str = "Previewing\u{2026}";
/// Heading over sample excluded files (desktop wording).
pub const EXCLUSIONS_SAMPLE_HEAD: &str = "Sample excluded:";

/// Preview counts: "1,204 files included · 37 excluded" (desktop wording).
pub fn exclusions_preview_counts(included: u64, excluded: u64) -> String {
    let included = count_text(i64::try_from(included).unwrap_or(i64::MAX), "file", "files");
    let excluded = group_thousands(i64::try_from(excluded).unwrap_or(i64::MAX));
    format!("{included} included \u{b7} {excluded} excluded")
}

// ── Unreadable folders (28) ──────────────────────────────────────────

/// Title (wireframe 28).
pub const UNREADABLE_TITLE: &str = "Folders that can't be read";
/// Nothing is unreadable (any more). proposed copy
pub const UNREADABLE_NONE: &str = "Every folder can be read with your key.";

/// Load error (wireframe 28). proposed copy
pub fn unreadable_load_error(reason: &str) -> String {
    format!("Couldn't load the folders that can't be read. {reason}")
}

// ── Back up now (25) and the running backup (14) ─────────────────────

/// Keep-open note on iOS (wireframe 25). proposed copy
pub const RUN_KEEP_OPEN_IOS: &str = "Keep CloudLess open until the backup finishes. If you switch apps, iOS pauses the backup and it continues next time.";
/// Label of the folder choice when Back up now comes from Home. proposed copy
pub const RUN_CHOOSE_FOLDER: &str = "Folder to back up";
/// No active folder of this phone can be backed up. proposed copy
pub const RUN_NO_FOLDER: &str = "There is no active folder on this phone to back up.";
/// Button of a stopped backup (wireframe 25).
pub const RUN_CONTINUE: &str = "Continue backup";
/// Shown while another folder's backup runs (wireframe 25, desktop wording).
pub const RUN_ANOTHER_RUNNING: &str = "Another backup is running";
/// Mobile-data question (wireframe 25). proposed copy
pub const RUN_MOBILE_DATA_TITLE: &str = "You're on mobile data. Continue?";
/// Body of the mobile-data question. The wireframe's "may upload up to X"
/// is left out: the size isn't known before the scan. proposed copy
pub const RUN_MOBILE_DATA_BODY: &str = "The backup uploads over your mobile data plan.";
/// Buttons of the mobile-data question (wireframe 25).
pub const RUN_CONTINUE_LABEL: &str = "Continue";
/// Detail of the outcome card on Back up now after the user cancelled the run.
pub const RUN_CANCELLED_DETAIL: &str = "Backup cancelled. Run it again to finish the rest.";
/// Title of the sheet that confirms "Cancel backup".
pub const RUN_STOP_TITLE: &str = "Stop this backup?";
/// Body of the "Cancel backup" confirmation.
pub const RUN_STOP_BODY: &str = "Files already uploaded are kept.";
/// Confirm button of the "Cancel backup" sheet.
pub const RUN_STOP_CONFIRM: &str = "Stop backup";
/// Dismiss button of the "Cancel backup" sheet: the backup keeps running.
pub const RUN_STOP_KEEP: &str = "Keep going";
/// Keep-screen-on switch (wireframe 25), hidden until keep-awake lands. proposed copy
pub const RUN_KEEP_SCREEN_ON: &str = "Keep screen on while backing up";
/// Hint under the switch (wireframe 25). proposed copy
pub const RUN_KEEP_SCREEN_ON_HINT: &str =
    "Released when the backup ends, is cancelled, fails or you lock";
/// The running backup's detail has nothing to show (it ended and was seen). proposed copy
pub const RUN_NOTHING_RUNNING: &str = "No backup is running on this phone.";
/// Outcome of a run that found nothing new (desktop outcome panel wording).
/// Opens Storage settings from a backup that failed on an expired storage
/// login (matches the desktop button).
pub const RUN_RECONNECT_STORAGE: &str = "Reconnect storage";
/// Back up now, after a run that found nothing: the folder is being checked
/// before "All files are up to date" is shown (walkfix 3, fix H). proposed copy
pub const RUN_CHECKING_FOLDER: &str = "Checking the folder\u{2026}";
pub const RUN_UP_TO_DATE_TITLE: &str = "All files are up to date";
/// Detail of the up-to-date outcome (desktop wording).
pub const RUN_UP_TO_DATE_DETAIL: &str = "No new or modified files found since the last backup.";

/// "The last backup stopped after 58 files. The next run continues with the
/// rest." (wireframe 25, the desktop report wording).
pub fn run_resumable_note(done: usize) -> String {
    let files = count_text_usize(done, "file", "files");
    format!("The last backup stopped after {files}. The next run continues with the rest.")
}

/// Error of the stopped-backup check (wireframe 25). proposed copy
pub fn run_resumable_error(reason: &str) -> String {
    format!("Couldn't check for an unfinished backup. {reason}")
}

// ── Reports (26, 27) ─────────────────────────────────────────────────

/// Accessible name of the status chips (wireframe 26).
pub const REPORTS_FILTER_LABEL: &str = "Filter by status";
/// Status chips (wireframe 26, desktop filter labels).
pub const REPORTS_FILTERS: [&str; 5] = ["All", "Completed", "With errors", "Failed", "Running"];
/// Paging buttons (wireframe 26, desktop wording).
pub const REPORTS_PREV: &str = "Prev";
/// Paging buttons (wireframe 26, desktop wording).
pub const REPORTS_NEXT: &str = "Next";
/// Empty backup list (wireframe 26, desktop wording).
pub const BACKUP_REPORTS_EMPTY: &str = "No backup jobs found.";
/// Empty restore list (wireframe 26, desktop wording).
pub const RESTORE_REPORTS_EMPTY: &str = "No restore jobs found.";
/// No backup report matches the chip (wireframe 26).
pub const BACKUP_REPORTS_NO_MATCH: &str = "No backup reports match the current filters.";
/// No restore report matches the chip (wireframe 26).
pub const RESTORE_REPORTS_NO_MATCH: &str = "No restore reports match the current filters.";
/// Heading of a backup report's failed files (wireframe 27).
pub const REPORT_FAILED_FILES: &str = "Failed files";
/// Plain reason of failed files whose storage server couldn't be reached
/// (connection refused, not reachable, timeout, DNS). The raw text stays in a
/// secondary line (F-17). proposed copy
pub const FAILURE_UNREACHABLE_PLAIN: &str = "CloudLess couldn't reach your storage server. Check that it is online and that this phone is connected.";
/// Plain reason of failed files the storage refused (sign-in or folder
/// permissions). proposed copy
pub const FAILURE_REFUSED_PLAIN: &str =
    "The storage server refused the sign-in or the folder permissions.";
/// Plain reason of failed files when the storage has no room left. proposed copy
pub const FAILURE_FULL_PLAIN: &str = "Your storage is full.";
/// Headline of a run that saved no file (F-16): a failure on the phone, even
/// though core stores it as "completed with errors". proposed copy
pub const NOTHING_SAVED_TITLE: &str = "Backup failed";
/// First sentence of a run that saved no file. proposed copy
pub const NOTHING_SAVED_LEAD: &str = "Nothing was backed up.";
/// Middle sentence when the failed files share no plain reason. proposed copy
pub const NOTHING_SAVED_SEE_REPORT: &str = "Open the report to see why.";
/// The same, on the report itself, which lists the failed files below.
/// proposed copy
pub const NOTHING_SAVED_SEE_BELOW: &str = "The failed files below say why.";
/// Last sentence of a run that saved no file. proposed copy
pub const NOTHING_SAVED_TAIL: &str = "Your files are unchanged.";
/// Expander of a failure group that lists every file name. proposed copy
pub const REPORT_SHOW_FILES: &str = "Show all files";
/// Collapses an expanded failure group. proposed copy
pub const REPORT_HIDE_FILES: &str = "Hide files";
/// Heading of a restore report's files (wireframe 27). proposed copy
pub const REPORT_RESTORED_FILES: &str = "Files";
/// Open on a restored file (wireframe 27).
pub const REPORT_OPEN: &str = "Open";
/// View report found no job of the run that just ended. proposed copy
pub const REPORT_NOT_FOUND: &str =
    "Couldn't find the report of this backup yet. Try again in a moment.";
/// A report's folder is not in this account's list any more. proposed copy
pub const REPORT_UNKNOWN_FOLDER: &str = "Unknown folder";

/// "Showing 1–10 of 42" (wireframe 26, desktop wording).
pub fn reports_page_text(page: i64, page_size: i64, total: i64) -> String {
    let start = ((page - 1) * page_size + 1).min(total).max(0);
    let end = (page * page_size).min(total).max(0);
    format!("Showing {start}\u{2013}{end} of {total}")
}

/// Load error of a report list (wireframe 26).
pub fn reports_load_error(restore: bool, reason: &str) -> String {
    if restore {
        format!("Couldn't load your restore reports. {reason}")
    } else {
        format!("Couldn't load your backup reports. {reason}")
    }
}

/// Load error of one report (wireframe 27).
pub fn report_load_error(reason: &str) -> String {
    format!("Couldn't load this report. {reason}")
}

// ── Settings (29) ────────────────────────────────────────────────────

/// Group headings of the Settings tab root (wireframe 29).
pub const SETTINGS_GROUP_BACKUP: &str = "Backup";
/// See [`SETTINGS_GROUP_BACKUP`].
pub const SETTINGS_GROUP_ACCOUNT: &str = "Account";
/// See [`SETTINGS_GROUP_BACKUP`].
pub const SETTINGS_GROUP_APP: &str = "App";

// ── Settings screens (30–36) ─────────────────────────────────────────
//
// Wording follows the desktop Settings where it has the same thing; lines the
// design doesn't give are marked proposed copy.

/// Settings › Storage: the list is empty. proposed copy
pub const SETTINGS_STORAGE_EMPTY: &str = "No storage connected yet.";
/// Settings › Storage: add buttons. proposed copy
pub const SETTINGS_STORAGE_ADD_S3: &str = "Add Amazon S3 storage";
/// See [`SETTINGS_STORAGE_ADD_S3`]. proposed copy
pub const SETTINGS_STORAGE_ADD_SFTP: &str = "Add SFTP storage";
/// Settings › Storage: saves the new S3 storage. proposed copy
pub const SETTINGS_STORAGE_SAVE: &str = "Save storage";
/// Toast after a new storage was saved. proposed copy
pub const SETTINGS_STORAGE_ADDED: &str = "Storage connected.";
/// An S3 storage whose keys stopped working: new keys can be entered here.
/// proposed copy
pub const SETTINGS_STORAGE_S3_EXPIRED: &str =
    "These access keys stopped working. Enter new keys below.";
/// Load error of the storage list (the desktop step's wording).
pub const SETTINGS_STORAGE_LOAD_FAILED: &str = "Couldn't load your storage";

/// Settings › Devices: tag of this phone's row. proposed copy
pub const SETTINGS_DEVICE_THIS_PHONE: &str = "This phone";
/// Settings › Devices: tag of a replaced device (the desktop wording).
pub const SETTINGS_DEVICE_REPLACED: &str = "Replaced";
/// Settings › Devices: the take-over action (wireframe 31).
pub const SETTINGS_DEVICE_REPLACE_ACTION: &str = "Replace with this phone";
/// Toast after this phone took over again. proposed copy
pub const SETTINGS_DEVICE_TAKEN_OVER: &str = "This phone is your active device again.";
/// Settings › Devices: empty list (the desktop wording).
pub const SETTINGS_DEVICES_EMPTY: &str = "No devices registered yet.";

/// Settings › Security: rows of the encryption facts card (the desktop's).
pub const SECURITY_FACT_ALGORITHM: (&str, &str) = ("Algorithm", "AES-256-GCM");
/// See [`SECURITY_FACT_ALGORITHM`].
pub const SECURITY_FACT_KDF: (&str, &str) = ("Key Derivation", "Argon2id");
/// See [`SECURITY_FACT_ALGORITHM`]; the value is the shared key storage fact.
pub const SECURITY_FACT_KEY_LABEL: &str = "Encryption key";
/// See [`SECURITY_FACT_ALGORITHM`].
pub const SECURITY_FACT_STATUS: (&str, &str) = ("Key Status", "Active");
/// Under the biometric switch. proposed copy
pub const SECURITY_BIOMETRIC_DETAIL: &str =
    "Unlock CloudLess without typing your encryption password. Your password keeps working.";
/// Shown instead of the switch when the phone has no biometrics set up.
/// proposed copy
pub const SECURITY_BIOMETRIC_UNAVAILABLE: &str =
    "Biometric unlock isn't available. Set up a fingerprint or face in the phone's settings first.";
/// The recovery key row. proposed copy
pub const SECURITY_RECOVERY_KEY_LABEL: &str = "Recovery key";
/// Recovery key status when the account has none. proposed copy
pub const SECURITY_RECOVERY_KEY_MISSING: &str = "Not created";
/// Recovery key status while the check runs. proposed copy
pub const SECURITY_RECOVERY_KEY_CHECKING: &str = "Checking\u{2026}";
/// Recovery key actions (the desktop modal titles).
pub const SECURITY_RECOVERY_KEY_CREATE: &str = "Create Recovery Key";
/// See [`SECURITY_RECOVERY_KEY_CREATE`].
pub const SECURITY_RECOVERY_KEY_REPLACE: &str = "Replace Recovery Key";
/// Confirm button of the replace question. proposed copy
pub const SECURITY_RECOVERY_KEY_REPLACE_CONFIRM: &str = "Replace";
/// Opens the change password dialog (the desktop wording).
pub const SECURITY_CHANGE_PASSWORD: &str = "Change Password";
/// Under the recovery export switch: the per-storage status and its actions
/// stay on the desktop. proposed copy
pub const SECURITY_RECOVERY_EXPORT_DESKTOP_NOTE: &str = "The status of each storage, Update now and removing the recovery files are in the desktop app.";
/// Switch state words. proposed copy
pub const SWITCH_ON: &str = "On";
/// See [`SWITCH_ON`].
pub const SWITCH_OFF: &str = "Off";

/// Settings › Account rows (the desktop labels).
pub const ACCOUNT_NAME_LABEL: &str = "Name";
/// See [`ACCOUNT_NAME_LABEL`].
pub const ACCOUNT_EMAIL_LABEL: &str = "Email";
/// See [`ACCOUNT_NAME_LABEL`].
pub const ACCOUNT_PLAN_LABEL: &str = "Plan";
/// Shown with the plan: it is read-only here. proposed copy
pub const ACCOUNT_PLAN_NOTE: &str = "Your plan is shown here for reference.";
/// The lock action (the desktop wording).
pub const ACCOUNT_LOCK_LABEL: &str = "Lock";
/// Lock confirmation while a backup or restore runs (wireframe 33).
pub const ACCOUNT_LOCK_CONFIRM_TITLE: &str = "Lock now?";
/// See [`ACCOUNT_LOCK_CONFIRM_TITLE`]; the design's line for a backup.
pub const ACCOUNT_LOCK_BACKUP_BODY: &str = "The backup stops and resumes when you unlock.";
/// See [`ACCOUNT_LOCK_CONFIRM_TITLE`]: a restore is running. proposed copy
pub const ACCOUNT_LOCK_RESTORE_BODY: &str =
    "The restore stops. You can resume it after you unlock.";
/// Confirm button of the lock question. proposed copy
pub const ACCOUNT_LOCK_CONFIRM: &str = "Lock";

/// Settings › Appearance (the desktop labels).
pub const APPEARANCE_THEME_LABEL: &str = "Theme";
/// See [`APPEARANCE_THEME_LABEL`].
pub const APPEARANCE_CLOCK_LABEL: &str = "Time format";
/// The 12/24-hour choice, in that order.
pub const APPEARANCE_CLOCK_OPTIONS: [&str; 2] = ["12-hour", "24-hour"];

/// Settings › Data retention: the Bin row. proposed copy
pub const RETENTION_BIN_LABEL: &str = "Keep deleted versions in the Bin for";
/// What the Bin period means (the desktop's explanation).
pub const RETENTION_BIN_EXPLAIN: &str = "Versions moved to the Bin are permanently deleted after this period, the next time cleanup runs.";
/// Cleanup is a desktop job (wireframe 35).
pub const RETENTION_DESKTOP_NOTE: &str = "Cleanup runs from the desktop app.";

/// Settings › About rows. proposed copy
pub const ABOUT_VERSION_LABEL: &str = "Version";
/// See [`ABOUT_VERSION_LABEL`].
pub const ABOUT_CHANNEL_LABEL: &str = "Build";
/// See [`ABOUT_VERSION_LABEL`].
pub const ABOUT_PLATFORM_LABEL: &str = "Platform";
/// See [`ABOUT_VERSION_LABEL`]. A short form of the id, for support.
pub const ABOUT_DEVICE_LABEL: &str = "Device";
/// Link titles (the policy names).
pub const ABOUT_TERMS: &str = "Terms of Service";
/// See [`ABOUT_TERMS`].
pub const ABOUT_PRIVACY: &str = "Privacy Policy";
/// Load error of the app details. proposed copy
pub const ABOUT_LOAD_FAILED: &str = "Couldn't read the app details";

/// Diagnostics consent sheet after a failed backup (design S1).
pub const DIAGNOSTICS_CONSENT_TITLE: &str = "Send diagnostics to CloudLess?";
/// What the consent sheet sends. proposed copy
pub const DIAGNOSTICS_CONSENT_BODY: &str = "This sends a recent log and the error codes so we can find the problem. Paths, file names, emails, tokens and keys are removed first. File contents are never sent.";
/// Consent sheet headline after a crash (design S1, crash variant).
pub const DIAGNOSTICS_CRASH_TITLE: &str = "CloudLess closed unexpectedly";
/// Consent body after a crash. proposed copy
pub const DIAGNOSTICS_CRASH_BODY: &str = "Send diagnostics so we can find the problem? Paths, file names, emails, tokens and keys are removed first.";
/// The "Always send" tick on the consent sheet (design S1).
pub const DIAGNOSTICS_ALWAYS_SEND: &str = "Always send";
/// Consent answers (design S1: equal buttons).
pub const DIAGNOSTICS_YES: &str = "Yes";
/// See [`DIAGNOSTICS_YES`].
pub const DIAGNOSTICS_NO: &str = "No";
/// Opens the preview from the consent sheet. proposed copy
pub const DIAGNOSTICS_SEE_REPORT: &str = "See what's sent";
/// Preview sheet title (design 36 button text).
pub const DIAGNOSTICS_PREVIEW_TITLE: &str = "Send diagnostics";
/// Under the preview: nothing leaves the phone before Send.
pub const DIAGNOSTICS_PREVIEW_NOTE: &str = "Nothing is sent until you tap Send";
/// Preview send button.
pub const DIAGNOSTICS_SEND: &str = "Send";
/// While the report is put together. proposed copy
pub const DIAGNOSTICS_PREPARING: &str = "Preparing the report\u{2026}";
/// Report build error context. proposed copy
pub const DIAGNOSTICS_BUILD_FAILED: &str = "Couldn't prepare the report";
/// Shown for Yes / Send while this build has no upload.
pub const DIAGNOSTICS_NOT_AVAILABLE: &str = "Sending isn't available in this build yet.";
/// Settings > About: opens the preview (design 36).
pub const ABOUT_SEND_DIAGNOSTICS: &str = "Send diagnostics";
/// Settings > About: nothing has been sent from this build.
pub const ABOUT_LAST_DIAGNOSTICS_NEVER: &str = "Last diagnostics sent: never";
/// Settings > About switch (design 36).
pub const ABOUT_ALWAYS_SEND_LABEL: &str = "Always send after a failed backup";
/// Switch detail while this build has no upload. proposed copy
pub const ABOUT_ALWAYS_SEND_INACTIVE: &str = "Has no effect until sending is available.";
/// What diagnostics hold (design 36). proposed copy
pub const ABOUT_DIAGNOSTICS_NOTE: &str = "Diagnostics are a recent log with paths, file names, emails, tokens and keys removed. Never file contents or passwords.";

/// "30 days" for a retention period. proposed copy
pub fn days_text(days: i64) -> String {
    count_text(days, "day", "days")
}

/// The plan limits line from the account's capabilities: devices and how far
/// back version history goes. Read-only, never an offer. proposed copy
pub fn plan_limits_text(max_devices: Option<u32>, history_days: Option<u32>) -> String {
    let devices = match max_devices {
        Some(1) => "1 device".to_string(),
        Some(n) => format!("Up to {}", count_text(i64::from(n), "device", "devices")),
        None => "Unlimited devices".to_string(),
    };
    let history = match history_days {
        Some(d) => format!("{} of history", days_text(i64::from(d))),
        None => "Full history".to_string(),
    };
    format!("{devices} \u{00b7} {history}")
}

/// Name of a storage type as the phone lists it.
pub fn storage_type_label(
    storage_type: &api_types::remote_storage::RemoteStorageType,
) -> &'static str {
    use api_types::remote_storage::RemoteStorageType as T;
    match storage_type {
        T::Aws => STORAGE_S3_LABEL,
        T::Sftp => STORAGE_SFTP_LABEL,
        T::GoogleDrive => "Google Drive",
        T::OneDrive => "OneDrive",
        T::Dropbox => "Dropbox",
        T::LocalFilesystem => "External folder",
        T::Unknown(_) => "Storage",
    }
}

/// Name of the biometric switch, after the hardware when the platform says
/// what it is. `biometry_type` is the plugin's type name (`TouchID`,
/// `FaceID`, `Iris`, ...); Android reports a fingerprint sensor as `TouchID`.
pub fn biometric_switch_label(biometry_type: &str, platform: &str) -> &'static str {
    match (biometry_type, platform) {
        ("FaceID", "ios") => "Face ID unlock",
        ("FaceID", _) => "Face unlock",
        ("TouchID", "ios") => "Touch ID unlock",
        ("TouchID", _) => "Fingerprint unlock",
        ("Iris", _) => "Iris unlock",
        _ => "Biometric unlock",
    }
}

/// Platform name for About.
pub fn platform_label(platform: &str) -> String {
    match platform {
        "ios" => "iOS".to_string(),
        "android" => "Android".to_string(),
        "macos" => "macOS".to_string(),
        "windows" => "Windows".to_string(),
        "linux" => "Linux".to_string(),
        other => other.to_string(),
    }
}

/// Build channel name for About (see `api_types::app_info::channel_for`).
pub fn channel_label(channel: &str) -> &'static str {
    match channel {
        api_types::app_info::CHANNEL_RELEASE => "Release",
        api_types::app_info::CHANNEL_DEVELOPMENT => "Development",
        _ => "Unknown",
    }
}

/// Short form of a device id for About: the first and last four characters
/// ("a1b2\u{2026}c3d4"), or the id itself when it is short. Enough to tell
/// devices apart in a support conversation without showing the whole id.
pub fn short_device_id(id: &str) -> String {
    let chars: Vec<char> = id.chars().collect();
    if chars.len() <= 12 {
        return id.to_string();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}\u{2026}{tail}")
}

// ── Restore-only (decision 9) ────────────────────────────────────────

/// Headline of the restore-only state on a replaced phone (wireframe 22).
/// proposed copy
pub const PHONE_RETIRED_TITLE: &str = "Phone replaced \u{2014} restore only";
/// Phone version of [`RETIRED_DEVICE_MESSAGE`] (wireframe 22). proposed copy
pub const PHONE_RETIRED_MESSAGE: &str = "This phone was replaced by another device, so it can't back up any more. Its backups are kept and can still be restored.";
/// Phone version of the desktop restore-only hint. Devices sits under
/// Settings › Backup on the phone (wireframe 29). proposed copy
pub const PHONE_RESTORE_ONLY_HINT: &str = "To back up this phone again, open Settings \u{203a} Devices and replace the device that replaced it.";

// ── Sign-in, sign-up and unlock (01–07) ─────────────────────────────
//
// Wording follows the desktop forms so both apps say the same thing; only the
// phone-only lines are marked proposed copy.

/// Retry button on every phone screen that failed to load.
pub const RETRY_LABEL: &str = "Retry";
/// Sign-out button on the sign-in gates and the setup screens.
pub const SIGN_OUT_LABEL: &str = "Sign out";
/// Banner shown while the phone has no network. proposed copy
pub const OFFLINE_NOTICE: &str = "You're offline. Connect to Wi-Fi or mobile data to continue.";

/// Sign-in screen (01).
pub const SIGN_IN_TITLE: &str = "Welcome Back";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_LEAD: &str = "Log in to manage your private backups";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_ACTION: &str = "Log In";
/// See [`SIGN_IN_TITLE`].
pub const SIGN_IN_BUSY: &str = "Logging in...";
/// Link from sign-in to the reset screen (03).
pub const FORGOT_LINK: &str = "Forgot your password?";
/// Link from sign-in to sign-up.
pub const TO_SIGN_UP: &str = "Don't have an account? Sign Up";

/// Sign-up variant of 01.
pub const SIGN_UP_TITLE: &str = "Create Account";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_LEAD: &str = "Create your account to start private backup";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_ACTION: &str = "Sign Up";
/// See [`SIGN_UP_TITLE`].
pub const SIGN_UP_BUSY: &str = "Creating...";
/// Link from sign-up back to sign-in.
pub const TO_SIGN_IN: &str = "Already have an account? Log In";
/// Hint under the sign-up password field.
pub const SIGN_UP_PASSWORD_HINT: &str = "Use at least 8 characters";

/// Email verification (02).
pub const VERIFY_TITLE: &str = "Verify Your Email";
/// See [`VERIFY_TITLE`]. Followed by the address.
pub const VERIFY_LEAD: &str = "We sent a 6-digit code to";
/// See [`VERIFY_TITLE`].
pub const VERIFY_CODE_LABEL: &str = "Verification Code";
/// See [`VERIFY_TITLE`].
pub const VERIFY_ACTION: &str = "Verify Email";
/// See [`VERIFY_TITLE`].
pub const VERIFY_BUSY: &str = "Verifying...";
/// See [`VERIFY_TITLE`].
pub const RESEND_ACTION: &str = "Resend Code";
/// See [`VERIFY_TITLE`].
pub const RESEND_BUSY: &str = "Sending...";
/// Back link of the verification and reset screens.
pub const BACK_TO_SIGN_IN: &str = "Back to Sign In";

/// Forgot password (03).
pub const FORGOT_TITLE: &str = "Forgot Password";
/// See [`FORGOT_TITLE`].
pub const FORGOT_LEAD: &str = "Enter your email and we'll send you a reset link.";
/// See [`FORGOT_TITLE`].
pub const FORGOT_ACTION: &str = "Send Reset Link";
/// See [`FORGOT_TITLE`].
pub const FORGOT_BUSY: &str = "Sending...";

/// Policy acceptance (04).
pub const POLICY_TITLE: &str = "Before you continue";
/// Lead for a new account.
pub const POLICY_LEAD_NEW: &str =
    "To complete your account setup, please review and accept the following policies.";
/// Lead after a policy update.
pub const POLICY_LEAD_UPDATED: &str =
    "Our policies have been updated. Please review and accept them to continue using CloudLess.";
/// See [`POLICY_TITLE`].
pub const POLICY_ACCEPT: &str = "I Accept";
/// See [`POLICY_TITLE`].
pub const POLICY_LOADING: &str = "Loading policies...";
/// See [`POLICY_TITLE`].
pub const POLICY_FULL_TEXT: &str = "View full policy \u{2197}";

/// Unlock (05).
pub const UNLOCK_TITLE: &str = "Unlock Encryption";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_LEAD: &str = "Enter your encryption password to access your data";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BIOMETRIC: &str = "Unlock with Biometrics";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BIOMETRIC_BUSY: &str = "Authenticating...";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_PASSWORD_LABEL: &str = "Encryption Password";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_ACTION: &str = "Unlock";
/// See [`UNLOCK_TITLE`].
pub const UNLOCK_BUSY: &str = "Unlocking...";
/// Link from unlock to the recovery key screen (06).
pub const USE_RECOVERY_KEY: &str = "Forgot password? Use Recovery Key";
/// Way out of the unlock screen.
pub const OTHER_ACCOUNT: &str = "Sign in with a different account";

/// Recovery key unlock (06).
pub const RECOVERY_TITLE: &str = "Recovery Key";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_LEAD: &str = "Enter your recovery key to unlock your encryption";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_ACTION: &str = "Recover";
/// See [`RECOVERY_TITLE`].
pub const RECOVERY_BUSY: &str = "Recovering...";
/// See [`RECOVERY_TITLE`].
pub const BACK_TO_PASSWORD: &str = "Back to password unlock";
/// New-password step after a recovery-key unlock (06).
pub const NEW_PASSWORD_TITLE: &str = "Set New Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_LEAD: &str = "Recovery successful. Please set a new encryption password.";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_LABEL: &str = "New Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const CONFIRM_PASSWORD_LABEL: &str = "Confirm Password";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_ACTION: &str = "Set Password & Continue";
/// See [`NEW_PASSWORD_TITLE`].
pub const NEW_PASSWORD_BUSY: &str = "Setting password...";

/// Enable-biometrics sheet over Home (07). proposed copy
pub const BIOMETRIC_OFFER_TITLE: &str = "Unlock with biometrics?";
/// See [`BIOMETRIC_OFFER_TITLE`]. Says where the key goes and that the
/// password keeps working, so the trade-off is stated honestly. proposed copy
pub const BIOMETRIC_OFFER_BODY: &str = "Unlock CloudLess with your face or fingerprint instead of typing your encryption password. On this phone your encryption key is locked with a key from the phone's secure storage, which is released only after a biometric check. Your password keeps working.";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_ACCEPT: &str = "Turn On";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_BUSY: &str = "Turning on...";
/// See [`BIOMETRIC_OFFER_TITLE`]. proposed copy
pub const BIOMETRIC_OFFER_DECLINE: &str = "Not Now";
/// Toast after biometrics were turned on from the offer. proposed copy
pub const BIOMETRIC_OFFER_DONE: &str = "Biometric unlock is on.";

// ── Setup (08–12b) ──────────────────────────────────────────────────
//
// Wording follows the desktop setup wizard; lines that the desktop words for
// a computer are rewritten for a phone and marked proposed copy.

/// Encryption password step (09): title, as on the desktop.
pub const ENCRYPTION_TITLE: &str = "Set Encryption Password";
/// Encryption password step: lead line, as on the desktop.
pub const ENCRYPTION_LEAD: &str =
    "Your files are encrypted client-side before leaving this device.";
/// Encryption password step: what happens to the password, as on the desktop.
pub const ENCRYPTION_NOT_SENT: &str =
    "This password is never sent to CloudLess and cannot be recovered by support.";
/// Encryption password step: the new password field.
pub const ENCRYPTION_PASSWORD_LABEL: &str = "Encryption Password";
/// Encryption password step: shown while the two fields differ.
pub const ENCRYPTION_MISMATCH: &str = "Passwords do not match.";
/// Encryption password step: shown once the two fields match.
pub const ENCRYPTION_MATCH: &str = "Passwords match";
/// Primary action of the encryption and storage steps.
pub const CONTINUE_LABEL: &str = "Continue";
/// Encryption password step while the key is created.
pub const ENCRYPTION_BUSY: &str = "Securing...";

/// Device step (08): while the phone is looked up. proposed copy
pub const DEVICE_LOOKUP_TITLE: &str = "Checking this phone";
/// Device step: lead while the lookup runs. proposed copy
pub const DEVICE_LOOKUP_LEAD: &str = "Looking up this phone on your account...";
/// Device step: the lookup failed. proposed copy
pub const DEVICE_LOOKUP_FAILED_TITLE: &str = "Couldn't check this phone";
/// Device step: the account already knows this phone. proposed copy
pub const DEVICE_KNOWN_TITLE: &str = "This phone is on your account";
/// Device step: lead for a known phone. proposed copy
pub const DEVICE_KNOWN_LEAD: &str =
    "CloudLess already knows this phone. Continue to back it up as this device.";
/// Device step: a phone the account doesn't know yet. proposed copy
pub const DEVICE_NEW_TITLE: &str = "Name this phone";
/// Device step: lead for a new phone. proposed copy
pub const DEVICE_NEW_LEAD: &str = "Give this phone a name so you can tell your devices apart.";
/// Device step: the name field. proposed copy
pub const DEVICE_NAME_LABEL: &str = "Name for this phone";
/// Device step: shown under the name field once the user has left it blank. proposed copy
pub const DEVICE_NAME_HINT: &str = "The name can't be empty.";
/// Device step: register a new phone, as on the desktop.
pub const DEVICE_REGISTER_ACTION: &str = "Register Device";
/// Device step: while the phone is registered, as on the desktop.
pub const DEVICE_REGISTER_BUSY: &str = "Registering...";
/// Device step: the account has other devices and room for this one. proposed copy
pub const DEVICE_CHOOSE_TITLE: &str = "New phone?";
/// Device step: lead when a new device is allowed. proposed copy
pub const DEVICE_CHOOSE_LEAD: &str = "This account already backs up other devices. Set this phone up as a new device, or choose the device it replaces (for example, one you no longer use).";
/// Device step (12b): the plan's device limit is reached. proposed copy
pub const DEVICE_LIMIT_TITLE: &str = "Replace a device";
/// Device step (12b): lead at the device limit; no purchase wording. proposed copy
pub const DEVICE_LIMIT_LEAD: &str = "Your plan covers the devices you already have. To back up this phone, choose the device it replaces. That device's backups are kept and can still be restored here.";
/// Device step: set this phone up as a new device. proposed copy
pub const DEVICE_NEW_ACTION: &str = "Set up as a new phone";
/// Device step: while a new device is set up.
pub const DEVICE_NEW_BUSY: &str = "Setting up\u{2026}";
/// Device step: heading over the list of devices that can be replaced. proposed copy
pub const DEVICE_LIST_HEADING: &str = "Or choose the device this phone replaces:";
/// Device step: heading over the list at the device limit. proposed copy
pub const DEVICE_LIST_HEADING_LIMIT: &str = "Choose the device this phone replaces:";
/// Device card: replace that device with this phone. proposed copy
pub const DEVICE_REPLACE_PICK: &str = "This phone replaces it";
/// Device card: this phone is that device (MOB-DEV-1), as on the desktop.
pub const DEVICE_EXISTING_PICK: &str = "This is my existing phone";
/// Sheet title before "This is my existing phone" is used. proposed copy
pub const DEVICE_EXISTING_CONFIRM_TITLE: &str = "Is this the same phone?";
/// Sheet text before "This is my existing phone" is used. proposed copy
pub const DEVICE_EXISTING_CONFIRM_BODY: &str = "Only choose this if it is the same phone, for example after reinstalling CloudLess. This phone then carries on as that device, with its folders and backups. If this is a different phone, go back and set it up as a new phone or replace a device instead.";
/// Second confirmation of "This is my existing phone". proposed copy
pub const DEVICE_EXISTING_CONFIRM_ACTION: &str = "Yes, it's the same phone";
/// While "This is my existing phone" is applied. proposed copy
pub const DEVICE_EXISTING_BUSY: &str = "Checking\u{2026}";
/// Replace confirm sheet: confirm. proposed copy
pub const DEVICE_REPLACE_CONFIRM: &str = "Replace device";
/// Replace confirm sheet while the server replaces the device.
pub const DEVICE_REPLACE_BUSY: &str = "Replacing\u{2026}";
/// Cancel in the device sheets.
pub const CANCEL_LABEL: &str = "Cancel";
/// Retired phone: browse and restore only, as on the desktop.
pub const DEVICE_RESTORE_ONLY_ACTION: &str = "Browse and restore files";
/// Retired phone: replace the device that replaced it. proposed copy
pub const DEVICE_TAKE_BACK_ACTION: &str = "Make this my phone again";
/// Retired phone: what taking it back does to its folders (D5). proposed copy
pub const DEVICE_TAKE_BACK_NOTE: &str =
    "This phone's folders stay paused until you turn them back on in Settings \u{203a} Backups.";
/// Error heading when registering the phone fails. proposed copy
pub const DEVICE_REGISTER_FAILED: &str = "Couldn't register this phone";
/// Error heading when setting up as a new phone fails. proposed copy
pub const DEVICE_NEW_FAILED: &str = "Couldn't set up this phone";
/// Error heading when replacing a device fails. proposed copy
pub const DEVICE_REPLACE_FAILED: &str = "Couldn't replace the device";

/// Storage step (11): title, as on the desktop.
pub const STORAGE_TITLE: &str = "Choose backup storage";
/// Storage step: lead, as on the desktop.
pub const STORAGE_LEAD: &str = "Pick where encrypted backups will be stored";
/// Storage step: heading over storage the account already has. proposed copy
pub const STORAGE_EXISTING_HEADING: &str = "Your storage";
/// Storage step: heading over the new-connection choices. proposed copy
pub const STORAGE_NEW_HEADING: &str = "Connect new storage";
/// Storage step: while the storage list loads. proposed copy
pub const STORAGE_LOADING: &str = "Loading your storage...";
/// Storage step: use the selected existing storage. proposed copy
pub const STORAGE_USE_EXISTING: &str = "Continue with this storage";
/// Storage step: under Drive/OneDrive/Dropbox storage connected on the
/// desktop (wireframe 11, decision 8).
pub const STORAGE_MANAGED_ON_DESKTOP: &str = "Managed on desktop";
/// Storage step: under storage whose sign-in expired; it can't be picked
/// (decision 8).
pub const STORAGE_RECONNECT_ON_DESKTOP: &str = "Reconnect this storage in the desktop app";
/// Storage step: under the new-connection choices, where the browser
/// sign-in providers come from (wireframe 11, proposed copy there too).
pub const STORAGE_OAUTH_ON_DESKTOP: &str = "Google Drive, OneDrive and Dropbox are connected from the desktop app. Once connected there, this phone can use them.";
/// Storage step: the S3 choice, as on the desktop.
pub const STORAGE_S3_LABEL: &str = "Amazon S3";
/// Storage step: the SFTP choice, as on the desktop.
pub const STORAGE_SFTP_LABEL: &str = "SFTP Server";
/// Storage step: S3 storage name field, as on the desktop.
pub const S3_NAME_LABEL: &str = "Storage Name";
/// Storage step: S3 access key field, as on the desktop.
pub const S3_ACCESS_KEY_LABEL: &str = "Access Key";
/// Storage step: S3 secret key field, as on the desktop.
pub const S3_SECRET_LABEL: &str = "Secret Key";
/// Storage step: where the S3 secret goes, as on the desktop.
pub const S3_SECRET_HINT: &str = "Stored encrypted on this device.";
/// Storage step: S3 region field, as on the desktop.
pub const S3_REGION_LABEL: &str = "Region";
/// Storage step: under the region field, as on the desktop.
pub const S3_REGION_HINT: &str = "Must match the bucket's region.";
/// Storage step: S3 bucket field, as on the desktop.
pub const S3_BUCKET_LABEL: &str = "Bucket";
/// Storage step: under the bucket field, as on the desktop.
pub const S3_BUCKET_HINT: &str = "CloudLess will only write inside this bucket.";
/// Storage step: test the S3 connection, as on the desktop.
pub const S3_TEST_ACTION: &str = "Test Connection";
/// Storage step: while the S3 connection is tested, as on the desktop.
pub const S3_TEST_BUSY: &str = "Testing...";
/// Storage step: while the S3 storage is saved, as on the desktop.
pub const S3_SAVE_BUSY: &str = "Saving...";
/// Storage step: finish setup without storage, as on the desktop.
pub const STORAGE_SKIP: &str = "Skip for now";

/// Folder step (12): title, as on the desktop.
pub const FOLDER_TITLE: &str = "Choose what to protect";
/// Folder step: lead, as on the desktop.
pub const FOLDER_LEAD: &str =
    "Choose the folder CloudLess should protect first. You can add more folders later.";
/// Folder step: the folder field, as on the desktop.
pub const FOLDER_LABEL: &str = "Folder to protect";
/// Folder step: no folder chosen yet, as on the desktop.
pub const FOLDER_NONE: &str = "No folder selected";
/// Folder step: open the folder picker, as on the desktop.
pub const FOLDER_PICK: &str = "Choose Folder";
/// Folder step: save the folder, as on the desktop.
pub const FOLDER_SAVE: &str = "Complete Setup";
/// Folder step: while the folder is saved, as on the desktop.
pub const FOLDER_SAVE_BUSY: &str = "Setting up...";
/// Folder step: finish without a folder, as on the desktop.
pub const FOLDER_LATER: &str = "Set up later";
/// Folder step: what finishing without a folder means, as on the desktop.
pub const FOLDER_LATER_NOTE: &str = "You can finish setup without choosing a folder, but backup will not start until one is selected.";
/// After the folder is saved, as on the desktop.
pub const FIRST_BACKUP_TITLE: &str = "Your folder is ready to back up";
/// After the folder is saved: lead. Desktop says "dashboard"; the phone says
/// Home. proposed copy
pub const FIRST_BACKUP_LEAD: &str = "Start the first backup now, or later from Home. Nothing is protected until the first backup finishes.";
/// Start the first backup, as on the desktop.
pub const FIRST_BACKUP_START: &str = "Start first backup now";
/// While the first backup starts, as on the desktop.
pub const FIRST_BACKUP_BUSY: &str = "Starting...";
/// Start the first backup later, as on the desktop.
pub const FIRST_BACKUP_LATER: &str = "Later";

/// The name a device card shows: its display name, or "Unnamed <platform>
/// device" (the desktop says "computer"). proposed copy
pub fn phone_device_name(display_name: Option<&str>, platform: &str) -> String {
    match display_name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(name) => name.to_string(),
        None => format!("Unnamed {platform} device"),
    }
}

/// The name a new phone's field starts with (never "mobile-device", which is
/// what the OS reports as a host name). proposed copy
pub fn default_phone_name(platform: &str) -> &'static str {
    match platform {
        "ios" => "My iPhone",
        "android" => "My Android phone",
        _ => "My phone",
    }
}

/// Title of the replace confirm sheet (12b). proposed copy
pub fn replace_phone_title(old_name: &str) -> String {
    format!("Replace {old_name} with this phone?")
}

/// What replacing a device does, shown before the user confirms (12b). The
/// cooldown is the server's: if it refuses, its own message is shown, so no
/// number is written here. No purchase wording. proposed copy
pub fn replace_phone_consequences(old_name: &str) -> String {
    format!(
        "{old_name} will stop backing up and its folders will be paused. Its backups are \
         kept, and you can restore its files from this phone. Your plan may limit how often \
         a device can be replaced."
    )
}

/// Extra line on the replace sheet when a phone that has never been a device
/// takes another device's place (choose-device flow). The server gives it a
/// new device record, so it has no folders yet. Not shown when a retired phone
/// is made the active one again: the server reactivates that phone's own
/// record with its own folders. proposed copy
pub const DEVICE_REPLACE_NEW_PHONE_NOTE: &str =
    "This phone starts with no folders. Add them again after setup.";

/// The "this phone was replaced" headline. `replaced_on` is the formatted
/// date. proposed copy
pub fn phone_retired_headline(replaced_by: Option<&str>, replaced_on: Option<&str>) -> String {
    match (replaced_by, replaced_on) {
        (Some(name), Some(date)) => format!("This phone was replaced by {name} on {date}."),
        (Some(name), None) => format!("This phone was replaced by {name}."),
        (None, Some(date)) => format!("This phone was replaced on {date}."),
        (None, None) => "This phone was replaced by another device.".to_string(),
    }
}

/// Phone wording for a desktop string that talks about "this computer".
///
/// Returns `None` for any other text, which the caller shows unchanged. The
/// match is on the desktop constants themselves, so if one of them changes the
/// unit test below fails and the phone text gets reviewed with it.
pub fn phone_wording(desktop: &str) -> Option<&'static str> {
    if desktop == RETIRED_DEVICE_MESSAGE {
        Some(PHONE_RETIRED_MESSAGE)
    } else if desktop == RESTORE_ONLY_HINT {
        Some(PHONE_RESTORE_ONLY_HINT)
    } else {
        None
    }
}

/// `text` with any desktop device wording replaced by its phone version.
///
/// The whole-sentence replacements of [`phone_wording`] come first. Any other
/// text that still says "this computer" (error messages written in core and the
/// Tauri crate for desktop, e.g. "CloudLess couldn't prepare this account's list
/// of backed-up files on this computer ...") gets "this phone" instead, so the
/// shared Rust strings stay as they are on desktop.
pub fn for_phone(text: &str) -> String {
    if let Some(phone) = phone_wording(text) {
        return phone.to_string();
    }
    text.replace("this computer", "this phone")
        .replace("This computer", "This phone")
}

/// Detail of the "Backup interrupted" card: which folder stopped and how far
/// it got. Home can't tell a Lock from the app being closed, so the sentence
/// names no cause (proposed copy, adapted from wireframe 13). The count is left
/// out while the job has no file total yet.
pub fn home_interrupted_detail(name: &str, done: usize, total: i64) -> String {
    let what = if name.trim().is_empty() {
        "The backup".to_string()
    } else {
        format!("The backup of \u{201c}{}\u{201d}", name.trim())
    };
    if total > 0 {
        let done = i64::try_from(done).unwrap_or(i64::MAX);
        let progress = of_count_text(done, total, "file", "files");
        format!("{what} stopped before it finished. {progress} done.")
    } else {
        format!("{what} stopped before it finished.")
    }
}

/// Files line of the outcome card on Back up now: "4 of 10 files backed up",
/// plus ", 1 failed" when files really failed. A cancel never adds the failed
/// part: the file that was uploading when the user stopped is not a failure
/// (see the phone backup report). proposed copy
pub fn run_finished_files(
    completed: usize,
    total: usize,
    failed: usize,
    cancelled: bool,
) -> String {
    let done = format!(
        "{} backed up",
        of_count_text(usize_count(completed), usize_count(total), "file", "files")
    );
    if failed > 0 && !cancelled {
        format!("{done}, {failed} failed")
    } else {
        done
    }
}

/// "1 file backed up" / "142 files backed up": the files fully uploaded by
/// one backup, on Home's activity row. The Back up now outcome card counts the
/// same files ([`run_finished_files`]). proposed copy
pub fn files_backed_up(count: i64) -> String {
    format!("{} backed up", count_text(count, "file", "files"))
}

/// "1,204 files protected" stat (wireframe 13).
pub fn home_files_protected(count: i64) -> String {
    format!("{} protected", count_text(count, "file", "files"))
}

/// "3.1 GB stored" stat (wireframe 13).
pub fn home_stored(bytes: i64) -> String {
    format!(
        "{} stored",
        shared_ui::utils::format_bytes(bytes.max(0) as u64)
    )
}

/// `1204` -> "1,204", for counts in sentences. Counts are never negative;
/// a negative value reads as 0 rather than a misplaced separator.
/// The noun for `n` things: `one` for exactly 1, `many` for anything else
/// ("0 files", "1 file", "2 files"). The one place phone copy decides
/// singular or plural, so no screen says "1 files" again (walk finding F-6).
pub fn plural<'a>(n: i64, one: &'a str, many: &'a str) -> &'a str {
    if n == 1 { one } else { many }
}

/// A count with its noun, thousands grouped: "1 file", "1,204 files".
/// Negative counts (never expected from the server) show as 0.
pub fn count_text(n: i64, one: &str, many: &str) -> String {
    let n = n.max(0);
    format!("{} {}", group_thousands(n), plural(n, one, many))
}

/// "4 of 6 files", "1 of 1 file", "1,204 of 1,204 files": a part of a
/// counted whole. The noun follows the whole, as in [`count_text`]; both
/// numbers are grouped and a negative one shows as 0.
pub fn of_count_text(part: i64, whole: i64, one: &str, many: &str) -> String {
    format!(
        "{} of {}",
        group_thousands(part.max(0)),
        count_text(whole, one, many)
    )
}

/// "was" for exactly one thing, "were" otherwise, to agree with a
/// [`count_text`] subject ("1 file was", "2 files were").
pub fn was_were(n: i64) -> &'static str {
    plural(n, "was", "were")
}

/// A `usize` count as the `i64` the count helpers take (saturating).
pub fn usize_count(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

/// The live files line of a running backup: "4 of 6 files done", plus
/// ", 1 failed" when files failed, and "Counting files..." until the run
/// knows how many files it backs up. The phone's copy of the desktop's
/// `BackupProgress::files_done_text`, through the count helpers (F-19).
pub fn live_files_done(completed: usize, total: usize, failed: usize) -> String {
    if total == 0 {
        return "Counting files...".to_string();
    }
    let done = format!(
        "{} done",
        of_count_text(usize_count(completed), usize_count(total), "file", "files")
    );
    if failed > 0 {
        format!("{done}, {failed} failed")
    } else {
        done
    }
}

/// Detail of a run that backed up every file: "All 4 files were backed
/// up.", or "1 file was backed up." for a one-file run (F-19: the desktop
/// sentence said "All 1 files"). `cleaned` adds the cleanup note.
pub fn run_all_backed_up(total: usize, cleaned: usize) -> String {
    let total = usize_count(total);
    let lead = if total == 1 {
        format!("{} was backed up.", count_text(total, "file", "files"))
    } else {
        format!("All {} were backed up.", count_text(total, "file", "files"))
    };
    format!("{lead}{}", run_cleanup_note(cleaned))
}

/// Detail of a run that finished with failed files but saved some: "1 of 4
/// files couldn't be backed up. The others are safe. ..." (the desktop
/// wording, with the count helpers). `cleaned` adds the cleanup note.
pub fn run_some_failed(failed: usize, total: usize, cleaned: usize) -> String {
    let failed_n = usize_count(failed);
    let total_n = usize_count(total);
    let others = plural(
        total_n.saturating_sub(failed_n),
        "The other file is safe.",
        "The others are safe.",
    );
    format!(
        "{} couldn't be backed up. {others} Open the report to see which files failed and why.{}",
        of_count_text(failed_n, total_n, "file", "files"),
        run_cleanup_note(cleaned)
    )
}

/// " 2 local files were removed after backup, as set in cleanup." (with
/// its leading space), or nothing when cleanup removed no file.
pub fn run_cleanup_note(cleaned: usize) -> String {
    if cleaned == 0 {
        return String::new();
    }
    let n = usize_count(cleaned);
    format!(
        " {} {} removed after backup, as set in cleanup.",
        count_text(n, "local file", "local files"),
        was_were(n)
    )
}

/// [`count_text`] for a `usize` count (list lengths).
pub fn count_text_usize(n: usize, one: &str, many: &str) -> String {
    count_text(i64::try_from(n).unwrap_or(i64::MAX), one, many)
}

fn group_thousands(n: i64) -> String {
    let digits = n.max(0).to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// Where the iOS restore folder (the app's own `Documents/CloudLess`) is in
/// the Files app. Shared by the restore destination row and
/// [`friendly_location`], so both say the same thing.
pub const IOS_CLOUDLESS_FOLDER_LABEL: &str = "On this iPhone \u{203a} CloudLess";

// ── Path label and its sheet (Fix Q) ─────────────────────────────
/// Accessible name of the tappable short location.
pub const PATH_SHOW_FULL: &str = "Show full path";
/// Title of the sheet that shows the whole path.
pub const PATH_SHEET_TITLE: &str = "Full path";
/// Sheet label over a folder's name.
pub const PATH_FOLDER_LABEL: &str = "Folder";
/// Sheet label over a file's name.
pub const PATH_FILE_LABEL: &str = "File";
/// Sheet label over the friendly location.
pub const PATH_LOCATION_LABEL: &str = "Location";
/// Sheet label over the path exactly as saved.
pub const PATH_STORED_LABEL: &str = "Saved path";
/// The sheet's copy button.
pub const PATH_COPY: &str = "Copy path";
/// After the path was copied.
pub const PATH_COPIED: &str = "Path copied.";
/// The clipboard refused the copy.
pub const PATH_COPY_FAILED: &str = "Couldn't copy the path. Select it above and copy it by hand.";

/// Separator between the parts of a friendly location ("On My iPhone › Scans").
pub const LOCATION_SEPARATOR: &str = " \u{203a} ";

/// A folder or file path as the user knows it from the Files app, for
/// display only (the stored path never changes):
///
/// - iOS `…/File Provider Storage/<rel>` (folders "On My iPhone", in an app
///   group container) becomes `On My iPhone › <rel>`;
/// - iOS `…/Mobile Documents/com~apple~CloudDocs/<rel>` becomes
///   `iCloud Drive › <rel>`;
/// - iOS `…/Data/Application/<uuid>/Documents/CloudLess/<rel>` (the restore
///   folder) becomes `On this iPhone › CloudLess › <rel>`;
/// - Android `/storage/emulated/0/<rel>` becomes `Internal storage › <rel>`;
/// - anything else is returned unchanged.
///
/// The iOS sandbox paths hold a container UUID that changes per install, so
/// showing them raw was both unreadable and long enough to overflow rows.
pub fn friendly_location(path: &str, platform: PhonePlatform) -> String {
    match mapped_location(path.trim_end_matches('/'), platform) {
        Some((root, rel)) => join_location(root, rel),
        None => path.to_string(),
    }
}

/// The friendly root and the path inside it, for a path one of the
/// [`friendly_location`] rules maps; `None` for any other path.
fn mapped_location(trimmed: &str, platform: PhonePlatform) -> Option<(&'static str, &str)> {
    match platform {
        PhonePlatform::Ios => ios_location(trimmed),
        PhonePlatform::Android => android_location(trimmed),
        PhonePlatform::Other => None,
    }
}

/// Folder parts kept at the end of a shortened location.
const SHORT_LOCATION_PARTS: usize = 2;

/// Whether [`short_location_text`] keeps the path's last part (its leaf).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LeafMode {
    /// Keep the leaf (the default): nothing above the line names it (a restored file, a
    /// report's source line, the Folder settings "Source" row).
    #[default]
    Keep,
    /// Leave the leaf out: the title right above already shows it (Fix S),
    /// so the line shows only where the folder sits.
    Omit,
}

/// The short form of a location for a row's second line (Fix Q): the
/// friendly root and the last two folder parts, with an ellipsis part for
/// what was left out ("On My iPhone › … › Scans › 2024"). A location with
/// two parts or fewer after its root stays whole.
///
/// With [`LeafMode::Omit`] the last part is dropped first, so the parts
/// kept are the last two PARENT parts ("…/Family Photos/2024/Goa" shows
/// "On My iPhone › … › Family Photos › 2024"). A path with nothing above
/// its leaf (a friendly root itself, "/Docs", "C:") has no parent to show
/// and is shown as with [`LeafMode::Keep`]: the line is a tap target and
/// is never empty.
///
/// Paths no rule maps (another device's folders, an SD card, Windows) have
/// no friendly root; a Windows drive ("C:") stands in for one. Such a path
/// stays exactly as stored when it is short, else it becomes "… › b › c"
/// with the same separator. Display only: the full form is in the
/// [`crate::mobile::path_label::PathLabel`] sheet, and the stored path is
/// never changed.
pub fn short_location_text(path: &str, platform: PhonePlatform, leaf: LeafMode) -> String {
    if let Some((root, rel)) = mapped_location(path.trim_end_matches('/'), platform) {
        let mut parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
        if leaf == LeafMode::Omit {
            parts.pop();
        }
        return shortened(Some(root), &parts);
    }
    let mut trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return path.to_string();
    }
    if leaf == LeafMode::Omit {
        trimmed = unmapped_parent(trimmed);
    }
    let mut parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    let drive = parts
        .first()
        .copied()
        .filter(|first| is_windows_drive(first) && !trimmed.starts_with(['/', '\\']));
    if drive.is_some() {
        parts.remove(0);
    }
    if parts.len() <= SHORT_LOCATION_PARTS {
        trimmed.to_string()
    } else {
        shortened(drive, &parts)
    }
}

/// The folder holding the last part of an unmapped, trimmed path:
/// "/Docs/Work" -> "/Docs", "/Docs" -> "/", `C:\Users` -> "C:". A path
/// with nothing above its last part ("Docs", "C:", "/") is returned
/// unchanged.
fn unmapped_parent(trimmed: &str) -> &str {
    if is_windows_drive(trimmed) {
        return trimmed;
    }
    match trimmed.rfind(['/', '\\']) {
        // "/Docs": the parent is the leading separator itself.
        Some(0) => &trimmed[..1],
        Some(at) => trimmed[..at].trim_end_matches(['/', '\\']),
        None => trimmed,
    }
}

/// `root › … › last two parts`, or `root › every part` when there are no
/// more than [`SHORT_LOCATION_PARTS`].
fn shortened(root: Option<&str>, parts: &[&str]) -> String {
    let kept = if parts.len() > SHORT_LOCATION_PARTS {
        let tail = &parts[parts.len() - SHORT_LOCATION_PARTS..];
        std::iter::once("\u{2026}")
            .chain(tail.iter().copied())
            .collect::<Vec<_>>()
    } else {
        parts.to_vec()
    };
    root.into_iter()
        .chain(kept)
        .collect::<Vec<_>>()
        .join(LOCATION_SEPARATOR)
}

/// Whether `part` is a Windows drive ("C:").
fn is_windows_drive(part: &str) -> bool {
    let b = part.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// `root` followed by the parts of `rel` ("a/b" -> "root › a › b").
fn join_location(root: &str, rel: &str) -> String {
    std::iter::once(root)
        .chain(rel.split('/').filter(|p| !p.is_empty()))
        .collect::<Vec<_>>()
        .join(LOCATION_SEPARATOR)
}

/// What follows `prefix` in `rest` when `prefix` is a whole run of path
/// parts: `Some("")` when `rest` is exactly `prefix`, `Some("a/b")` for
/// `prefix/a/b`, `None` otherwise (so "Storage2" does not match "Storage").
fn strip_dir_prefix<'a>(rest: &'a str, prefix: &str) -> Option<&'a str> {
    let after = rest.strip_prefix(prefix)?;
    if after.is_empty() {
        Some("")
    } else {
        after.strip_prefix('/')
    }
}

/// The part of `path` after the folder `marker` (for example
/// "/File Provider Storage"), wherever it sits in the path.
fn after_marker<'a>(path: &'a str, marker: &str) -> Option<&'a str> {
    let at = path.find(marker)?;
    strip_dir_prefix(&path[at..], marker)
}

/// iOS rules of [`friendly_location`]: the friendly root and the path
/// inside it.
fn ios_location(path: &str) -> Option<(&'static str, &str)> {
    if let Some(rel) = after_marker(path, "/File Provider Storage") {
        return Some(("On My iPhone", rel));
    }
    if let Some(rel) = after_marker(path, "/Mobile Documents/com~apple~CloudDocs") {
        return Some(("iCloud Drive", rel));
    }
    // The app's own Documents/CloudLess, inside its data container.
    let (_, in_app) = path.split_once("/Data/Application/")?;
    let (_uuid, in_container) = in_app.split_once('/')?;
    let rel = strip_dir_prefix(in_container, "Documents/CloudLess")?;
    Some((IOS_CLOUDLESS_FOLDER_LABEL, rel))
}

/// Android rules of [`friendly_location`]: the friendly root and the path
/// inside it.
fn android_location(path: &str) -> Option<(&'static str, &str)> {
    let rel = strip_dir_prefix(path, "/storage/emulated/0")?;
    Some(("Internal storage", rel))
}

/// The run screen's "current file" line: the file's path inside the folder
/// being backed up ("sub/f2.bin"), never the full sandbox path. Falls back
/// to the file name when the folder is unknown or does not contain it.
pub fn current_file_text(current_file: &str, source_directory: Option<&str>) -> String {
    let inside = source_directory
        .map(|d| d.trim_end_matches('/'))
        .filter(|d| !d.is_empty())
        .and_then(|d| strip_dir_prefix(current_file, d))
        .filter(|rest| !rest.is_empty());
    match inside {
        Some(rel) => rel.to_string(),
        None => crate::mobile::files_model::file_name(current_file).to_string(),
    }
}

/// The platform of this phone from the session in context, for screens
/// that format locations. `Other` without a session.
pub fn session_platform() -> PhonePlatform {
    use leptos::prelude::*;
    use_context::<crate::state::SessionSignal>()
        .map(|(s, _)| PhonePlatform::from_name(&s.with_untracked(|s| s.device_platform.clone())))
        .unwrap_or(PhonePlatform::Other)
}

#[cfg(test)]
mod cant_read_tests {
    use super::*;

    /// Android keeps the round 3 note byte for byte, with Open settings.
    #[test]
    fn android_cant_read_note_is_unchanged() {
        let copy = folder_cant_read_copy(PhonePlatform::Android);
        assert_eq!(
            copy.text.as_bytes(),
            "CloudLess can\u{2019}t read this folder. Allow All files access, or choose the folder again."
                .as_bytes()
        );
        assert_eq!(copy.action_label, "Open settings");
        assert_eq!(copy.action, CantReadAction::OpenSettings);
        assert_eq!(
            folder_cant_read_copy(PhonePlatform::Other),
            copy,
            "desktop preview"
        );
    }

    /// iOS (F-12): no "All files access" and no Settings anywhere in the
    /// note; the button reopens the folder picker.
    #[test]
    fn ios_cant_read_note_offers_the_picker() {
        let copy = folder_cant_read_copy(PhonePlatform::Ios);
        assert_eq!(
            copy.text,
            "CloudLess can\u{2019}t open this folder. It may have been moved, renamed or deleted, or CloudLess no longer has access to it. Choose it again."
        );
        assert_eq!(copy.action_label, "Choose folder again");
        assert_eq!(copy.action, CantReadAction::ChooseAgain);
        for text in [copy.text, copy.action_label, FOLDER_REPICK_DIFFERENT] {
            let lower = text.to_lowercase();
            assert!(!lower.contains("all files access"), "{text}");
            assert!(!lower.contains("settings"), "{text}");
        }
        // The Home title is the same on both platforms.
        assert_eq!(
            home_folder_needs_attention("Photos"),
            "Photos needs attention"
        );
    }
}

#[cfg(test)]
mod plural_tests {
    use super::*;

    /// One helper decides singular or plural: only exactly 1 is singular.
    #[test]
    fn only_one_is_singular() {
        assert_eq!(plural(1, "file", "files"), "file");
        assert_eq!(plural(0, "file", "files"), "files");
        assert_eq!(plural(2, "file", "files"), "files");
        assert_eq!(count_text(1, "version", "versions"), "1 version");
        assert_eq!(count_text(1204, "file", "files"), "1,204 files");
        assert_eq!(count_text(-2, "file", "files"), "0 files");
        assert_eq!(count_text_usize(1, "error", "errors"), "1 error");
        assert_eq!(count_text_usize(3, "error", "errors"), "3 errors");
    }

    /// Every phone count string goes through the helper, so 1 reads right.
    #[test]
    fn phone_counts_of_one_are_singular() {
        assert_eq!(files_backed_up(1), "1 file backed up");
        assert_eq!(home_files_protected(1), "1 file protected");
        assert_eq!(days_text(1), "1 day");
        assert_eq!(
            exclusions_preview_counts(1, 0),
            "1 file included \u{b7} 0 excluded"
        );
        assert_eq!(
            exclusions_preview_counts(1204, 37),
            "1,204 files included \u{b7} 37 excluded"
        );
        assert!(run_resumable_note(1).contains("after 1 file."));
        assert!(run_resumable_note(58).contains("after 58 files."));
        assert!(phone_cleanup_confirm_body("Docs", 1).contains("1 day after"));
        assert_eq!(run_finished_files(0, 1, 0, false), "0 of 1 file backed up");
        assert!(home_interrupted_detail("A", 0, 1).ends_with("0 of 1 file done."));
        assert!(home_interrupted_detail("A", 1, 6).ends_with("1 of 6 files done."));
        assert_eq!(crate::mobile::restore_model::file_count(1), "1 file");
    }

    /// No phone source file builds its own "file"/"files" choice any more:
    /// the old helpers were the cause of "1 files" (F-6).
    #[test]
    fn no_hand_made_file_plurals_in_phone_screens() {
        for (name, src) in [
            ("home.rs", include_str!("screens/home.rs")),
            ("reports.rs", include_str!("screens/reports.rs")),
            ("versions.rs", include_str!("screens/versions.rs")),
            ("restore_model.rs", include_str!("restore_model.rs")),
            ("files_model.rs", include_str!("files_model.rs")),
        ] {
            for bad in [
                "} files,",
                "\"1 file\".to_string()",
                "\"1 version\".to_string()",
            ] {
                assert!(!src.contains(bad), "{name} still has {bad}");
            }
        }
    }
}

#[cfg(test)]
mod location_tests {
    use super::*;

    /// The simulator path from the iOS walk (F-2): a folder in "On My iPhone".
    #[test]
    fn simulator_file_provider_folder_is_on_my_iphone() {
        let p = "/Users/rohit/Library/Developer/CoreSimulator/Devices/5A1F/data/Containers/Shared/AppGroup/9C2E-11/File Provider Storage/CloudlessIOS";
        assert_eq!(
            friendly_location(p, PhonePlatform::Ios),
            "On My iPhone \u{203a} CloudlessIOS"
        );
    }

    /// The same on a device, with a nested folder and a trailing slash.
    #[test]
    fn device_file_provider_subfolder_joins_parts() {
        let p = "/private/var/mobile/Containers/Shared/AppGroup/0F6B2C1E-7A4D-4E0B-9C8A-1D2E3F4A5B6C/File Provider Storage/Scans/2026/";
        assert_eq!(
            friendly_location(p, PhonePlatform::Ios),
            "On My iPhone \u{203a} Scans \u{203a} 2026"
        );
    }

    /// iCloud Drive folders.
    #[test]
    fn icloud_drive_folder() {
        let p = "/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs/Photos";
        assert_eq!(
            friendly_location(p, PhonePlatform::Ios),
            "iCloud Drive \u{203a} Photos"
        );
    }

    /// The restore result of the walk (F-3): a file in the app's own
    /// Documents/CloudLess, worded like the Restore destination row.
    #[test]
    fn restored_file_in_the_app_folder_matches_the_destination_wording() {
        let p = "/Users/rohit/Library/Developer/CoreSimulator/Devices/5A1F/data/Containers/Data/Application/77AA-BB/Documents/CloudLess/one.txt";
        assert_eq!(
            friendly_location(p, PhonePlatform::Ios),
            format!("{IOS_CLOUDLESS_FOLDER_LABEL} \u{203a} one.txt")
        );
        let dev = "/private/var/mobile/Containers/Data/Application/77AA-BB/Documents/CloudLess";
        assert_eq!(
            friendly_location(dev, PhonePlatform::Ios),
            IOS_CLOUDLESS_FOLDER_LABEL
        );
    }

    /// Another folder in the app's Documents is not the CloudLess folder and
    /// stays as is.
    #[test]
    fn other_app_documents_are_unchanged() {
        let p =
            "/private/var/mobile/Containers/Data/Application/77AA-BB/Documents/CloudLessOld/a.txt";
        assert_eq!(friendly_location(p, PhonePlatform::Ios), p);
    }

    /// Android internal storage; another user or an SD card is not it.
    #[test]
    fn android_internal_storage() {
        assert_eq!(
            friendly_location("/storage/emulated/0/DCIM/Camera", PhonePlatform::Android),
            "Internal storage \u{203a} DCIM \u{203a} Camera"
        );
        assert_eq!(
            friendly_location("/storage/emulated/0", PhonePlatform::Android),
            "Internal storage"
        );
        assert_eq!(
            friendly_location("/storage/emulated/10/DCIM", PhonePlatform::Android),
            "/storage/emulated/10/DCIM"
        );
        assert_eq!(
            friendly_location("/storage/1A2B-3C4D/DCIM", PhonePlatform::Android),
            "/storage/1A2B-3C4D/DCIM"
        );
    }

    /// Rules only apply on their own platform; anything else is unchanged.
    #[test]
    fn other_paths_and_platforms_are_unchanged() {
        let ios = "/private/var/mobile/Containers/Shared/AppGroup/X/File Provider Storage/A";
        assert_eq!(friendly_location(ios, PhonePlatform::Android), ios);
        assert_eq!(
            friendly_location("/storage/emulated/0/A", PhonePlatform::Ios),
            "/storage/emulated/0/A"
        );
        assert_eq!(
            friendly_location("/home/u/Docs", PhonePlatform::Other),
            "/home/u/Docs"
        );
        // "File Provider Storage2" is a different folder, not the marker.
        let near = "/x/File Provider Storage2/A";
        assert_eq!(friendly_location(near, PhonePlatform::Ios), near);
    }

    /// Separator of the short forms below, as in `friendly_location`.
    const S: &str = " \u{203a} ";

    /// `parts` joined with the location separator.
    fn joined(parts: &[&str]) -> String {
        parts.join(S)
    }

    /// Checks every `(path, keep, omit)` case on `platform`: `keep` is the
    /// line with the leaf kept, `omit` the line with it left out (Fix S).
    fn check_both_modes(platform: PhonePlatform, cases: &[(&str, &str, &str)]) {
        for (path, keep, omit) in cases {
            assert_eq!(
                short_location_text(path, platform, LeafMode::Keep),
                *keep,
                "Keep: {path}"
            );
            assert_eq!(
                short_location_text(path, platform, LeafMode::Omit),
                *omit,
                "Omit: {path}"
            );
        }
    }

    /// Fix Q/S: an "On My iPhone" folder keeps its root and its last two
    /// parts; 0, 1 and 2 parts stay whole, 3 and 6 are shortened, and a
    /// trailing slash changes nothing. Omit drops the leaf first, so the
    /// two parts kept are the parents ("… › Family Photos › 2024" under a
    /// "Goa" title); the root alone has no parent and stays as it is.
    #[test]
    fn short_location_of_an_on_my_iphone_folder() {
        let base = "/private/var/mobile/Containers/Shared/AppGroup/0F6B/File Provider Storage";
        let e = "\u{2026}";
        let cases: [(&str, &[&str], &[&str]); 7] = [
            ("", &["On My iPhone"], &["On My iPhone"]),
            ("/Scans", &["On My iPhone", "Scans"], &["On My iPhone"]),
            (
                "/Scans/2024",
                &["On My iPhone", "Scans", "2024"],
                &["On My iPhone", "Scans"],
            ),
            (
                "/Work/Scans/2024",
                &["On My iPhone", e, "Scans", "2024"],
                &["On My iPhone", "Work", "Scans"],
            ),
            (
                "/a/b/c/d/Scans/2024",
                &["On My iPhone", e, "Scans", "2024"],
                &["On My iPhone", e, "d", "Scans"],
            ),
            (
                "/Work/Scans/2024/",
                &["On My iPhone", e, "Scans", "2024"],
                &["On My iPhone", "Work", "Scans"],
            ),
            (
                "/Pictures/Family Photos/2024/Goa Trip Holiday Pictures Extra Long Folder Name",
                &[
                    "On My iPhone",
                    e,
                    "2024",
                    "Goa Trip Holiday Pictures Extra Long Folder Name",
                ],
                &["On My iPhone", e, "Family Photos", "2024"],
            ),
        ];
        for (rel, keep, omit) in cases {
            let path = format!("{base}{rel}");
            check_both_modes(PhonePlatform::Ios, &[(&path, &joined(keep), &joined(omit))]);
        }
    }

    /// Fix Q/S: iCloud Drive and the app's own Documents/CloudLess keep their
    /// friendly roots ("On this iPhone › CloudLess" counts as one root).
    #[test]
    fn short_location_of_icloud_and_the_app_folder() {
        let icloud = "/private/var/mobile/Library/Mobile Documents/com~apple~CloudDocs/Photos/2024/Trip/Day 1";
        let app = "/private/var/mobile/Containers/Data/Application/77AA-BB/Documents/CloudLess/a/b/one.txt";
        let app_root =
            "/private/var/mobile/Containers/Data/Application/77AA-BB/Documents/CloudLess";
        let c = IOS_CLOUDLESS_FOLDER_LABEL;
        check_both_modes(
            PhonePlatform::Ios,
            &[
                (
                    icloud,
                    &joined(&["iCloud Drive", "\u{2026}", "Trip", "Day 1"]),
                    &joined(&["iCloud Drive", "\u{2026}", "2024", "Trip"]),
                ),
                (
                    app,
                    &format!("{c}{S}\u{2026}{S}b{S}one.txt"),
                    &format!("{c}{S}a{S}b"),
                ),
                (app_root, c, c),
            ],
        );
    }

    /// Fix Q/S: Android internal storage keeps "Internal storage"; an SD
    /// card is not mapped (the friendly rules are unchanged), so it is
    /// shortened without a root.
    #[test]
    fn short_location_on_android() {
        check_both_modes(
            PhonePlatform::Android,
            &[
                (
                    "/storage/emulated/0/DCIM/Camera",
                    &joined(&["Internal storage", "DCIM", "Camera"]),
                    &joined(&["Internal storage", "DCIM"]),
                ),
                (
                    "/storage/emulated/0/Documents/Work/Scans/2024",
                    &joined(&["Internal storage", "\u{2026}", "Scans", "2024"]),
                    &joined(&["Internal storage", "\u{2026}", "Work", "Scans"]),
                ),
                (
                    "/storage/1A2B-3C4D/DCIM/Camera/2024",
                    &joined(&["\u{2026}", "Camera", "2024"]),
                    &joined(&["\u{2026}", "DCIM", "Camera"]),
                ),
                // Three parts: Keep shortens; the two-part parent stays whole.
                (
                    "/storage/1A2B-3C4D/DCIM",
                    &joined(&["\u{2026}", "1A2B-3C4D", "DCIM"]),
                    "/storage/1A2B-3C4D",
                ),
            ],
        );
    }

    /// Fix Q/S: a path no rule maps stays exactly as stored when it has two
    /// parts or fewer, else keeps its last two parts; a Windows drive is
    /// kept as the root. Omit shows the parent folder, and a path with no
    /// parent ("/", "C:", "Docs") stays as it is.
    #[test]
    fn short_location_of_unmapped_and_windows_paths() {
        check_both_modes(
            PhonePlatform::Other,
            &[
                ("", "", ""),
                ("/", "/", "/"),
                ("Docs", "Docs", "Docs"),
                ("/Docs", "/Docs", "/"),
                ("/Docs/Work/", "/Docs/Work", "/Docs"),
                (
                    "/Users/a/Docs/Work",
                    &joined(&["\u{2026}", "Docs", "Work"]),
                    &joined(&["\u{2026}", "a", "Docs"]),
                ),
                ("C:", "C:", "C:"),
                ("C:\\Users\\me", "C:\\Users\\me", "C:\\Users"),
                (
                    "C:\\Users\\me\\Pictures\\",
                    &joined(&["C:", "\u{2026}", "me", "Pictures"]),
                    "C:\\Users\\me",
                ),
            ],
        );
        // An Android path read on an iPhone is not mapped.
        check_both_modes(
            PhonePlatform::Ios,
            &[(
                "/storage/emulated/0/A",
                &joined(&["\u{2026}", "0", "A"]),
                &joined(&["\u{2026}", "emulated", "0"]),
            )],
        );
    }

    /// F-5: the run screen shows the file inside the folder.
    #[test]
    fn current_file_is_relative_to_the_folder() {
        let dir =
            "/private/var/mobile/Containers/Shared/AppGroup/X/File Provider Storage/CloudlessIOS";
        assert_eq!(
            current_file_text(&format!("{dir}/f1.bin"), Some(dir)),
            "f1.bin"
        );
        assert_eq!(
            current_file_text(&format!("{dir}/sub/f2.bin"), Some(&format!("{dir}/"))),
            "sub/f2.bin"
        );
        // Unknown folder, or a file elsewhere: just the name.
        assert_eq!(current_file_text(&format!("{dir}/f1.bin"), None), "f1.bin");
        assert_eq!(current_file_text("/other/f3.bin", Some(dir)), "f3.bin");
        // A sibling folder that shares the prefix is not "inside".
        assert_eq!(
            current_file_text(&format!("{dir}2/f4.bin"), Some(dir)),
            "f4.bin"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the desktop strings this module maps. If this fails, a desktop
    /// device message changed: update the phone version next to it (and this
    /// test) so the phone doesn't fall back to "computer" wording.
    #[test]
    fn desktop_strings_are_the_ones_mapped() {
        assert_eq!(
            RETIRED_DEVICE_MESSAGE,
            "This computer was replaced by another computer, so it can't back up any more. Its backups are kept and can still be restored."
        );
        assert_eq!(
            RESTORE_ONLY_HINT,
            "To back up this computer again, open Settings \u{203a} Storage \u{203a} Devices and replace the computer that replaced it."
        );
    }

    /// Both desktop device messages map to phone wording without "computer".
    #[test]
    fn device_messages_map_to_phone_wording() {
        assert_eq!(
            phone_wording(RETIRED_DEVICE_MESSAGE),
            Some(PHONE_RETIRED_MESSAGE)
        );
        assert_eq!(
            phone_wording(RESTORE_ONLY_HINT),
            Some(PHONE_RESTORE_ONLY_HINT)
        );
        for text in [
            PHONE_RETIRED_MESSAGE,
            PHONE_RESTORE_ONLY_HINT,
            PHONE_RETIRED_TITLE,
        ] {
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
    }

    /// Other text passes through unchanged.
    #[test]
    fn other_text_is_unchanged() {
        assert_eq!(phone_wording("Couldn't load your backups."), None);
        assert_eq!(
            for_phone("Couldn't load your backups."),
            "Couldn't load your backups."
        );
        assert_eq!(for_phone(RETIRED_DEVICE_MESSAGE), PHONE_RETIRED_MESSAGE);
    }

    /// Walkthrough bug: errors written for desktop in core and the Tauri crate
    /// reached the phone saying "this computer". They are copied here verbatim
    /// (the phone crate can't import them) and must come out saying "this phone"
    /// with the rest of the sentence unchanged.
    #[test]
    fn core_and_tauri_errors_say_this_phone() {
        let cases = [
            (
                // tauri `account_state::INDEX_UNAVAILABLE_MESSAGE`
                "CloudLess couldn't prepare this account's list of backed-up files on this computer, so backups can't run yet. Check your connection and try again. Restoring files still works.",
                "CloudLess couldn't prepare this account's list of backed-up files on this phone, so backups can't run yet. Check your connection and try again. Restoring files still works.",
            ),
            (
                // core `version_conflict::UNRESOLVED_VERSION_CONFLICT_MESSAGE`
                "This file was not backed up: the server's versions of it don't match this computer's records, even after checking the server. Its existing backups are unchanged.",
                "This file was not backed up: the server's versions of it don't match this phone's records, even after checking the server. Its existing backups are unchanged.",
            ),
            (
                // tauri `biometric.rs`
                "Biometric unlock couldn't be saved or read on this computer.",
                "Biometric unlock couldn't be saved or read on this phone.",
            ),
            (
                // a sentence that starts with the words
                "This computer can't do that.",
                "This phone can't do that.",
            ),
        ];
        for (desktop, phone) in cases {
            assert_eq!(for_phone(desktop), phone);
            assert!(!for_phone(desktop).to_lowercase().contains("computer"));
        }
    }

    /// The tab tables line up: one glyph and one test id per label, in the
    /// wireframe order.
    #[test]
    fn tab_tables_line_up() {
        assert_eq!(TAB_LABELS, ["Home", "Files", "Backups", "Settings"]);
        assert_eq!(TAB_GLYPHS.len(), TAB_LABELS.len());
        for (id, label) in TAB_TEST_IDS.iter().zip(TAB_LABELS) {
            assert_eq!(*id, format!("tab-{}", label.to_lowercase()));
        }
    }

    /// The plan limits line is read-only text: device count and history,
    /// "Unlimited"/"Full history" when the plan sets no limit, and singular
    /// wording for one.
    #[test]
    fn plan_limits_text_reads_the_capabilities() {
        assert_eq!(
            plan_limits_text(Some(3), Some(30)),
            "Up to 3 devices \u{00b7} 30 days of history"
        );
        assert_eq!(
            plan_limits_text(Some(1), Some(1)),
            "1 device \u{00b7} 1 day of history"
        );
        assert_eq!(
            plan_limits_text(None, None),
            "Unlimited devices \u{00b7} Full history"
        );
    }

    /// The biometric switch is named after the hardware the platform reports,
    /// with the platform's own word for it; anything unknown is "Biometric
    /// unlock" rather than a guess.
    #[test]
    fn biometric_label_follows_the_hardware() {
        assert_eq!(biometric_switch_label("FaceID", "ios"), "Face ID unlock");
        assert_eq!(biometric_switch_label("TouchID", "ios"), "Touch ID unlock");
        assert_eq!(
            biometric_switch_label("TouchID", "android"),
            "Fingerprint unlock"
        );
        assert_eq!(biometric_switch_label("FaceID", "android"), "Face unlock");
        assert_eq!(biometric_switch_label("Iris", "android"), "Iris unlock");
        assert_eq!(biometric_switch_label("None", "ios"), "Biometric unlock");
        assert_eq!(biometric_switch_label("", "android"), "Biometric unlock");
    }

    /// About shows the first and last four characters of a long device id,
    /// and a short id unchanged.
    #[test]
    fn short_device_id_keeps_both_ends() {
        assert_eq!(short_device_id("0123456789abcdef0123"), "0123\u{2026}0123");
        assert_eq!(short_device_id("abc"), "abc");
        assert_eq!(short_device_id(""), "");
    }

    /// Channel and platform names for About; unknown values are not hidden.
    #[test]
    fn about_labels() {
        assert_eq!(channel_label("release"), "Release");
        assert_eq!(channel_label("development"), "Development");
        assert_eq!(channel_label("nightly"), "Unknown");
        assert_eq!(platform_label("ios"), "iOS");
        assert_eq!(platform_label("android"), "Android");
        assert_eq!(platform_label("plan9"), "plan9");
    }

    /// Every storage type the phone lists has a name; S3 and SFTP use the
    /// setup step's labels.
    #[test]
    fn storage_type_labels() {
        use api_types::remote_storage::RemoteStorageType as T;
        assert_eq!(storage_type_label(&T::Aws), STORAGE_S3_LABEL);
        assert_eq!(storage_type_label(&T::Sftp), STORAGE_SFTP_LABEL);
        assert_eq!(storage_type_label(&T::GoogleDrive), "Google Drive");
        assert_eq!(storage_type_label(&T::OneDrive), "OneDrive");
        assert_eq!(storage_type_label(&T::Dropbox), "Dropbox");
    }

    /// F-15: Home's running card and the run screens share one keep-open
    /// note: iOS gets the pause warning, other phones the short note.
    #[test]
    fn keep_open_note_depends_on_platform() {
        assert_eq!(keep_open_note(PhonePlatform::Ios), RUN_KEEP_OPEN_IOS);
        assert!(keep_open_note(PhonePlatform::Ios).contains("iOS pauses the backup"));
        assert_eq!(keep_open_note(PhonePlatform::Android), HOME_KEEP_OPEN);
        assert_eq!(keep_open_note(PhonePlatform::Other), HOME_KEEP_OPEN);
    }

    /// No phone copy talks about a computer (decision 9).
    #[test]
    fn no_phone_copy_mentions_a_computer() {
        let all = [
            BACK_LABEL,
            PREVIEW_NOTICE,
            HOME_STALE_TITLE,
            HOME_STALE_DETAIL,
            HOME_KEEP_OPEN,
            HOME_INTERRUPTED_TITLE,
            RESUME_LABEL,
            BACK_UP_NOW_LABEL,
            BROWSE_FILES_LABEL,
            HOME_OFFLINE_LAST_OK,
            HOME_ACTIVITY_HEAD,
            HOME_NO_ACTIVITY,
            HOME_RESTORE_OPEN,
            HOME_STATS_LABEL,
            BACKUP_REPORT_TITLE,
            RESTORE_REPORT_TITLE,
            ACTIVE_JOB_TITLE,
            INTERRUPTED_RESTORE_TITLE,
            FILES_SEARCH_PLACEHOLDER,
            FILES_EMPTY,
            FILES_ALL_DEVICES_NOTE,
            BACKUPS_SEGMENTS_LABEL,
            BACKUPS_EMPTY,
            BACKUPS_OTHER_DEVICES_NOTE,
            SETTINGS_GROUP_BACKUP,
            SETTINGS_GROUP_ACCOUNT,
            SETTINGS_GROUP_APP,
            SETTINGS_STORAGE_EMPTY,
            SETTINGS_STORAGE_ADD_S3,
            SETTINGS_STORAGE_ADD_SFTP,
            SETTINGS_STORAGE_SAVE,
            SETTINGS_STORAGE_ADDED,
            SETTINGS_STORAGE_S3_EXPIRED,
            SETTINGS_STORAGE_LOAD_FAILED,
            SETTINGS_DEVICE_THIS_PHONE,
            SETTINGS_DEVICE_REPLACED,
            SETTINGS_DEVICE_REPLACE_ACTION,
            SETTINGS_DEVICE_TAKEN_OVER,
            SETTINGS_DEVICES_EMPTY,
            SECURITY_BIOMETRIC_DETAIL,
            SECURITY_BIOMETRIC_UNAVAILABLE,
            SECURITY_RECOVERY_KEY_LABEL,
            SECURITY_RECOVERY_KEY_MISSING,
            SECURITY_RECOVERY_EXPORT_DESKTOP_NOTE,
            ACCOUNT_PLAN_NOTE,
            ACCOUNT_LOCK_CONFIRM_TITLE,
            ACCOUNT_LOCK_BACKUP_BODY,
            ACCOUNT_LOCK_RESTORE_BODY,
            RETENTION_BIN_LABEL,
            RETENTION_BIN_EXPLAIN,
            RETENTION_DESKTOP_NOTE,
            ABOUT_DEVICE_LABEL,
            ABOUT_LOAD_FAILED,
            DIAGNOSTICS_CONSENT_TITLE,
            DIAGNOSTICS_CONSENT_BODY,
            DIAGNOSTICS_CRASH_TITLE,
            DIAGNOSTICS_CRASH_BODY,
            DIAGNOSTICS_ALWAYS_SEND,
            DIAGNOSTICS_SEE_REPORT,
            DIAGNOSTICS_PREVIEW_TITLE,
            DIAGNOSTICS_PREVIEW_NOTE,
            DIAGNOSTICS_PREPARING,
            DIAGNOSTICS_BUILD_FAILED,
            DIAGNOSTICS_NOT_AVAILABLE,
            ABOUT_SEND_DIAGNOSTICS,
            ABOUT_LAST_DIAGNOSTICS_NEVER,
            ABOUT_ALWAYS_SEND_LABEL,
            ABOUT_ALWAYS_SEND_INACTIVE,
            ABOUT_DIAGNOSTICS_NOTE,
            RETRY_LABEL,
            SIGN_OUT_LABEL,
            OFFLINE_NOTICE,
            SIGN_IN_TITLE,
            SIGN_IN_LEAD,
            SIGN_IN_ACTION,
            SIGN_IN_BUSY,
            FORGOT_LINK,
            TO_SIGN_UP,
            SIGN_UP_TITLE,
            SIGN_UP_LEAD,
            SIGN_UP_ACTION,
            SIGN_UP_BUSY,
            TO_SIGN_IN,
            SIGN_UP_PASSWORD_HINT,
            VERIFY_TITLE,
            VERIFY_LEAD,
            VERIFY_CODE_LABEL,
            VERIFY_ACTION,
            VERIFY_BUSY,
            RESEND_ACTION,
            RESEND_BUSY,
            BACK_TO_SIGN_IN,
            FORGOT_TITLE,
            FORGOT_LEAD,
            FORGOT_ACTION,
            FORGOT_BUSY,
            POLICY_TITLE,
            POLICY_LEAD_NEW,
            POLICY_LEAD_UPDATED,
            POLICY_ACCEPT,
            POLICY_LOADING,
            POLICY_FULL_TEXT,
            UNLOCK_TITLE,
            UNLOCK_LEAD,
            UNLOCK_BIOMETRIC,
            UNLOCK_BIOMETRIC_BUSY,
            UNLOCK_PASSWORD_LABEL,
            UNLOCK_ACTION,
            UNLOCK_BUSY,
            USE_RECOVERY_KEY,
            OTHER_ACCOUNT,
            RECOVERY_TITLE,
            RECOVERY_LEAD,
            RECOVERY_ACTION,
            RECOVERY_BUSY,
            BACK_TO_PASSWORD,
            NEW_PASSWORD_TITLE,
            NEW_PASSWORD_LEAD,
            NEW_PASSWORD_LABEL,
            CONFIRM_PASSWORD_LABEL,
            NEW_PASSWORD_ACTION,
            NEW_PASSWORD_BUSY,
            BIOMETRIC_OFFER_TITLE,
            BIOMETRIC_OFFER_BODY,
            BIOMETRIC_OFFER_ACCEPT,
            BIOMETRIC_OFFER_BUSY,
            BIOMETRIC_OFFER_DECLINE,
            BIOMETRIC_OFFER_DONE,
            ENCRYPTION_TITLE,
            ENCRYPTION_LEAD,
            ENCRYPTION_NOT_SENT,
            ENCRYPTION_PASSWORD_LABEL,
            ENCRYPTION_MISMATCH,
            ENCRYPTION_MATCH,
            CONTINUE_LABEL,
            ENCRYPTION_BUSY,
            DEVICE_LOOKUP_TITLE,
            DEVICE_LOOKUP_LEAD,
            DEVICE_LOOKUP_FAILED_TITLE,
            DEVICE_KNOWN_TITLE,
            DEVICE_KNOWN_LEAD,
            DEVICE_NEW_TITLE,
            DEVICE_NEW_LEAD,
            DEVICE_NAME_LABEL,
            DEVICE_NAME_HINT,
            DEVICE_REGISTER_ACTION,
            DEVICE_REGISTER_BUSY,
            DEVICE_CHOOSE_TITLE,
            DEVICE_CHOOSE_LEAD,
            DEVICE_LIMIT_TITLE,
            DEVICE_LIMIT_LEAD,
            DEVICE_NEW_ACTION,
            DEVICE_NEW_BUSY,
            DEVICE_LIST_HEADING,
            DEVICE_LIST_HEADING_LIMIT,
            DEVICE_REPLACE_PICK,
            DEVICE_EXISTING_PICK,
            DEVICE_EXISTING_CONFIRM_TITLE,
            DEVICE_EXISTING_CONFIRM_BODY,
            DEVICE_EXISTING_CONFIRM_ACTION,
            DEVICE_EXISTING_BUSY,
            DEVICE_REPLACE_CONFIRM,
            DEVICE_REPLACE_BUSY,
            CANCEL_LABEL,
            DEVICE_RESTORE_ONLY_ACTION,
            DEVICE_TAKE_BACK_ACTION,
            DEVICE_TAKE_BACK_NOTE,
            DEVICE_REPLACE_NEW_PHONE_NOTE,
            DEVICE_REGISTER_FAILED,
            DEVICE_NEW_FAILED,
            DEVICE_REPLACE_FAILED,
            STORAGE_TITLE,
            STORAGE_LEAD,
            STORAGE_EXISTING_HEADING,
            STORAGE_NEW_HEADING,
            STORAGE_LOADING,
            STORAGE_USE_EXISTING,
            STORAGE_MANAGED_ON_DESKTOP,
            STORAGE_RECONNECT_ON_DESKTOP,
            STORAGE_OAUTH_ON_DESKTOP,
            STORAGE_S3_LABEL,
            STORAGE_SFTP_LABEL,
            S3_NAME_LABEL,
            S3_ACCESS_KEY_LABEL,
            S3_SECRET_LABEL,
            S3_SECRET_HINT,
            S3_REGION_LABEL,
            S3_REGION_HINT,
            S3_BUCKET_LABEL,
            S3_BUCKET_HINT,
            S3_TEST_ACTION,
            S3_TEST_BUSY,
            S3_SAVE_BUSY,
            STORAGE_SKIP,
            FOLDER_TITLE,
            FOLDER_LEAD,
            FOLDER_LABEL,
            FOLDER_NONE,
            FOLDER_PICK,
            FOLDER_SAVE,
            FOLDER_SAVE_BUSY,
            FOLDER_LATER,
            FOLDER_LATER_NOTE,
            FIRST_BACKUP_TITLE,
            FIRST_BACKUP_LEAD,
            FIRST_BACKUP_START,
            FIRST_BACKUP_BUSY,
            FIRST_BACKUP_LATER,
            FILES_SEARCH_PLACEHOLDER,
            FILES_EMPTY,
            FILES_ALL_DEVICES_NOTE,
            FILES_THIS_DEVICE,
            FILES_BACK_TO_BACKUPS,
            FOLDER_SELECT,
            FOLDER_MENU_LABEL,
            FOLDER_SHOW_SYSTEM,
            FOLDER_HIDE_SYSTEM,
            FOLDER_SELECT_ALL,
            BIN_TITLE,
            FILE_TYPE_CHIPS_LABEL,
            FOLDER_CLEAR_SEARCH,
            FOLDER_EMPTY,
            FOLDER_EMPTY_DETAIL,
            FOLDER_GONE,
            BULK_RESTORE,
            BULK_MOVE_TO_BIN,
            BULK_BIN_CONFIRM_TITLE,
            BIN_EMPTY,
            BIN_RESTORE,
            BIN_RESTORING,
            VERSION_RESTORE,
            VERSION_NOT_BACKED_UP,
            VERSION_CANT_RESTORE,
            VERSION_MOVE_TO_BIN,
            VERSIONS_MOVE_ALL_TO_BIN,
            RESTORE_SHEET_TITLE,
            RESTORE_DESTINATION_HEAD,
            RESTORE_IF_EXISTS_HEAD,
            RESTORE_OVERWRITE_WARNING,
            RESTORE_REVIEW,
            RESTORE_CONFIRM_HEAD,
            RESTORE_ROW_FILES,
            RESTORE_ROW_SIZE,
            RESTORE_DECRYPT_NOTE,
            RESTORE_CONFIRM,
            RESTORE_CONFIRM_BUSY,
            RESTORE_BACK,
            RESTORE_PROGRESS_TITLE,
            RESTORE_OVERALL,
            RESTORE_KEEP_OPEN,
            RESTORE_CANCEL,
            RESTORE_OPEN_FILE,
            RESTORE_SHARE_FILE,
            RESTORE_OPEN_IN_FILES,
            RESTORE_SHOW_IN_DOWNLOADS,
            RESTORE_DONE,
            RESTORE_DISMISS,
            RESTORE_NONE,
            RESTORE_RESUME_OR_DISCARD,
            RESTORE_FILES_HEAD,
            RESTORE_RESUME,
            RESTORE_RESUMING,
            RESTORE_DISCARD,
            RESTORE_DISCARD_TITLE,
            RESTORE_NOTHING_INTERRUPTED,
            RESTORE_FOLDER_LOST_TITLE,
            RESTORE_FOLDER_LOST_DETAIL,
            RESTORE_CHOOSE_FOLDER,
            BACKUPS_THIS_PHONE,
            BACKUPS_ADD_FOLDER,
            BACKUPS_ADD_FIRST,
            BACKUPS_CONFIG_DISABLED,
            PHONE_REPLACED_REASON,
            PHONE_REPLACED_FOLDERS_NOTE,
            BACKUPS_UNREADABLE_BANNER,
            PHOTOS_TITLE,
            PHOTOS_CARD_BODY,
            PHOTOS_IOS_NOTE,
            PHOTOS_SHEET_LEAD,
            PHOTOS_EXCLUSIONS_NOTE,
            PHOTOS_NONE_FOUND,
            PHOTOS_LIST_ERROR,
            PHOTOS_ALREADY_ADDED,
            PHOTOS_NONE_SELECTED,
            PHOTOS_SUBMIT,
            PHOTOS_LOCATION_REASON,
            PHOTOS_LOCATION_WARNING,
            PHOTOS_LOCATION_OPEN_SETTINGS,
            APP_SETTINGS_UNAVAILABLE,
            RESTORE_ORIGINAL_UNREACHABLE,
            RESTORE_MEDIA_GALLERY_NOTE,
            ADD_FOLDER_LEAD,
            ADD_FOLDER_IOS_HINT,
            ADD_FOLDER_DOWNLOADS_NOTE,
            ADD_FOLDER_NO_STORAGE,
            FOLDER_ACCESS_BODY,
            FOLDER_ACCESS_DENIED,
            FOLDER_ACCESS_SETTINGS_UNAVAILABLE,
            FOLDER_UNUSABLE,
            FOLDER_UNREADABLE,
            FOLDER_ACCESS_NOT_KEPT,
            FOLDER_PICKER_ERROR,
            FOLDER_SWITCH_HINT,
            FOLDER_SETTINGS_GONE,
            CLEANUP_AFTER,
            CLEANUP_WARNING,
            EXCLUSIONS_NONE,
            EXCLUSIONS_READ_ONLY,
            UNREADABLE_NONE,
            RUN_KEEP_OPEN_IOS,
            RUN_CHOOSE_FOLDER,
            RUN_NO_FOLDER,
            RUN_CONTINUE,
            RUN_ANOTHER_RUNNING,
            RUN_MOBILE_DATA_TITLE,
            RUN_MOBILE_DATA_BODY,
            RUN_KEEP_SCREEN_ON,
            RUN_KEEP_SCREEN_ON_HINT,
            RUN_NOTHING_RUNNING,
            RUN_UP_TO_DATE_TITLE,
            RUN_UP_TO_DATE_DETAIL,
            RUN_CANCELLED_DETAIL,
            RUN_STOP_TITLE,
            RUN_STOP_BODY,
            RUN_STOP_CONFIRM,
            RUN_STOP_KEEP,
            BACKUP_REPORTS_EMPTY,
            RESTORE_REPORTS_EMPTY,
            BACKUP_REPORTS_NO_MATCH,
            RESTORE_REPORTS_NO_MATCH,
            REPORT_UNKNOWN_FOLDER,
            REPORT_NOT_FOUND,
        ];
        for text in all.iter().chain(&BACKUPS_SEGMENTS).chain(&TAB_LABELS) {
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
    }

    /// The photo location wording is the brief's: the warning says "may
    /// not" (the redaction is not certain on every phone), and the reason
    /// is one sentence naming what is kept.
    #[test]
    fn photo_location_copy_is_the_agreed_wording() {
        assert_eq!(
            PHOTOS_LOCATION_WARNING,
            "Photo locations may not be backed up"
        );
        assert!(
            PHOTOS_LOCATION_REASON
                .contains("so the place a photo was taken is kept in the backed-up copy")
        );
        // One sentence: a single full stop, at the end.
        assert_eq!(PHOTOS_LOCATION_REASON.matches(". ").count(), 0);
        assert!(PHOTOS_LOCATION_REASON.ends_with('.'));
        assert_eq!(PHOTOS_LOCATION_OPEN_SETTINGS, "Open settings");
    }

    /// The restore wording for photos: the gallery sentence is the brief's,
    /// word for word, and a single sentence; the Original location detail
    /// says the folder can't be reached without blaming the user.
    #[test]
    fn restore_photo_copy_is_the_agreed_wording() {
        assert_eq!(
            RESTORE_MEDIA_GALLERY_NOTE,
            "Photos and videos you restored show up in Gallery and Google Photos within a minute."
        );
        assert_eq!(RESTORE_MEDIA_GALLERY_NOTE.matches(". ").count(), 0);
        assert!(RESTORE_ORIGINAL_UNREACHABLE.ends_with('.'));
        assert!(RESTORE_ORIGINAL_UNREACHABLE.contains("this phone"));
    }

    /// The iOS note is the exact sentence agreed for this iteration.
    #[test]
    fn photos_ios_note_is_the_agreed_sentence() {
        assert_eq!(
            PHOTOS_IOS_NOTE,
            "Photos library backup is coming later. Folders in the Files app can be backed up now."
        );
    }

    /// Sizes go through the count helper: singular for one item, grouped
    /// thousands, "Empty" for nothing, and a capped walk reads as a lower
    /// bound ("More than"), never an exact number.
    #[test]
    fn photo_folder_sizes_read_naturally() {
        assert_eq!(photo_folder_size_text(1, 512, false), "1 item \u{b7} 512 B");
        assert_eq!(
            photo_folder_size_text(1204, 3 * 1024 * 1024, false),
            format!(
                "1,204 items \u{b7} {}",
                shared_ui::utils::format_bytes(3 * 1024 * 1024)
            )
        );
        assert_eq!(photo_folder_size_text(0, 0, false), "Empty");
        assert_eq!(
            photo_folder_size_text(20_000, 99, true),
            "More than 20,000 items"
        );
    }

    /// Names join with commas and a final "and".
    #[test]
    fn names_join_for_sentences() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(and_list(&[]), "");
        assert_eq!(and_list(&names(&["DCIM"])), "DCIM");
        assert_eq!(and_list(&names(&["DCIM", "Movies"])), "DCIM and Movies");
        assert_eq!(
            and_list(&names(&["DCIM", "Pictures", "Movies"])),
            "DCIM, Pictures and Movies"
        );
    }

    /// The room note names what will be left out, uses the plural helper
    /// for the room ("1 more folder", "2 more folders"), and never offers an
    /// upgrade or a purchase on the phone.
    #[test]
    fn photos_room_note_lists_left_out_folders() {
        let movies = vec!["Movies".to_string()];
        assert_eq!(
            photos_room_note(1, &movies),
            "Your plan has room for 1 more folder, so Movies won't be added."
        );
        assert_eq!(
            photos_room_note(2, &["A".to_string(), "B".to_string()]),
            "Your plan has room for 2 more folders, so A and B won't be added."
        );
        let none = photos_room_note(0, &movies);
        assert!(
            none.starts_with("Your plan has no room for more folders, so Movies can't be added.")
        );
        for text in [none, photos_room_note(1, &movies)] {
            let lower = text.to_lowercase();
            for word in ["upgrade", "purchase", "buy", "pricing", "subscribe"] {
                assert!(!lower.contains(word), "{text}");
            }
        }
    }

    /// The outcome lists added, over-limit and failed folders separately;
    /// nothing is said about an empty group.
    #[test]
    fn photos_outcome_says_which_folders_were_not_added() {
        let lines = photos_outcome_lines(
            &["Camera".to_string()],
            &["Pictures".to_string(), "Movies".to_string()],
            &[("SD card camera".to_string(), "Offline.".to_string())],
        );
        assert_eq!(
            lines,
            [
                "Added Camera.",
                "Not added, because your plan's folder limit was reached: Pictures and Movies.",
                "Couldn't add SD card camera. Offline.",
            ]
        );
        assert!(photos_outcome_lines(&[], &[], &[]).is_empty());
        assert!(!lines.join(" ").to_lowercase().contains("upgrade"));
    }

    /// A blank or missing device name falls back to "Unnamed <platform>
    /// device", never "computer"; a real name is trimmed and kept.
    #[test]
    fn phone_device_name_falls_back_without_computer() {
        assert_eq!(phone_device_name(Some("  Pixel 8 "), "android"), "Pixel 8");
        assert_eq!(phone_device_name(Some("   "), "ios"), "Unnamed ios device");
        assert_eq!(phone_device_name(None, "macos"), "Unnamed macos device");
    }

    /// The prefilled name is per platform and never the OS host name
    /// "mobile-device".
    #[test]
    fn default_phone_name_is_never_mobile_device() {
        assert_eq!(default_phone_name("ios"), "My iPhone");
        assert_eq!(default_phone_name("android"), "My Android phone");
        assert_eq!(default_phone_name("linux"), "My phone");
        for platform in ["ios", "android", "", "mobile-device"] {
            assert_ne!(default_phone_name(platform), "mobile-device");
        }
    }

    /// The replace texts name the old device, say its backups are kept, and
    /// carry no purchase wording and no fixed cooldown number (the server's
    /// own message is shown if it refuses).
    #[test]
    fn replace_texts_name_the_device_without_purchase_wording() {
        assert_eq!(
            replace_phone_title("Old Pixel"),
            "Replace Old Pixel with this phone?"
        );
        let text = replace_phone_consequences("Old Pixel");
        assert!(text.starts_with("Old Pixel will stop backing up"));
        assert!(text.contains("backups are kept"));
        let lower = text.to_lowercase();
        for word in ["upgrade", "buy", "purchase", "computer"] {
            assert!(!lower.contains(word), "{word}");
        }
        assert!(!text.chars().any(|c| c.is_ascii_digit()));
    }

    /// The new-phone line tells the user the replacing phone starts empty.
    /// It must not claim anything about the old device's folders (the shared
    /// consequences text covers those), and the take-back note stays a
    /// different text, because a phone taken back keeps its own folders.
    #[test]
    fn new_phone_replace_note_says_the_phone_starts_empty() {
        assert_eq!(
            DEVICE_REPLACE_NEW_PHONE_NOTE,
            "This phone starts with no folders. Add them again after setup."
        );
        assert_ne!(DEVICE_REPLACE_NEW_PHONE_NOTE, DEVICE_TAKE_BACK_NOTE);
        assert!(!DEVICE_TAKE_BACK_NOTE.contains("no folders"));
        assert!(!replace_phone_consequences("Old Pixel").contains("no folders"));
    }

    /// Every combination of successor name and date gives a full sentence.
    #[test]
    fn retired_headline_covers_every_combination() {
        assert_eq!(
            phone_retired_headline(Some("New Phone"), Some("3 Dec 2026")),
            "This phone was replaced by New Phone on 3 Dec 2026."
        );
        assert_eq!(
            phone_retired_headline(Some("New Phone"), None),
            "This phone was replaced by New Phone."
        );
        assert_eq!(
            phone_retired_headline(None, Some("3 Dec 2026")),
            "This phone was replaced on 3 Dec 2026."
        );
        assert_eq!(
            phone_retired_headline(None, None),
            "This phone was replaced by another device."
        );
    }

    /// The stale wording names the same number of days as the shared
    /// threshold, so changing one without the other fails here.
    #[test]
    fn stale_copy_matches_the_threshold() {
        use crate::components::main_layout::dashboard_status::STALE_AFTER_DAYS;
        let days = format!("{STALE_AFTER_DAYS} days");
        assert!(HOME_STALE_TITLE.contains(&days), "{HOME_STALE_TITLE}");
        assert!(HOME_STALE_DETAIL.contains(&days), "{HOME_STALE_DETAIL}");
    }

    /// The interrupted card names the folder and the count when known, and
    /// never claims a cause (a Lock or a closed app look the same here).
    #[test]
    fn interrupted_detail_names_folder_and_progress() {
        assert_eq!(
            home_interrupted_detail("Documents", 58, 142),
            "The backup of \u{201c}Documents\u{201d} stopped before it finished. 58 of 142 files done."
        );
        // No total yet: no "0 of 0 files".
        assert_eq!(
            home_interrupted_detail("Documents", 0, 0),
            "The backup of \u{201c}Documents\u{201d} stopped before it finished."
        );
        // No name: generic subject instead of empty quotes.
        assert_eq!(
            home_interrupted_detail("  ", 1, 2),
            "The backup stopped before it finished. 1 of 2 files done."
        );
        assert!(!home_interrupted_detail("x", 1, 2).contains("lock"));
    }

    /// The files line of the finished-run card on Back up now: done of found,
    /// plus the failures. A cancel never lists the file it interrupted as
    /// failed (the walkthrough showed "1 failed" after a plain cancel).
    #[test]
    fn finished_run_files_line() {
        assert_eq!(
            run_finished_files(10, 10, 0, false),
            "10 of 10 files backed up"
        );
        assert_eq!(run_finished_files(1, 1, 0, false), "1 of 1 file backed up");
        assert_eq!(
            run_finished_files(8, 10, 2, false),
            "8 of 10 files backed up, 2 failed"
        );
        assert_eq!(
            run_finished_files(4, 10, 1, true),
            "4 of 10 files backed up"
        );
    }

    /// Walkfix 3, fix K: Home's activity row counts the files fully uploaded,
    /// with the singular for one file ("1 files" was on screen before).
    #[test]
    fn files_backed_up_singular_and_plural() {
        assert_eq!(files_backed_up(0), "0 files backed up");
        assert_eq!(files_backed_up(1), "1 file backed up");
        assert_eq!(files_backed_up(1204), "1,204 files backed up");
        assert_eq!(files_backed_up(-3), "0 files backed up");
    }

    /// The two stats read like wireframe 13, with thousands grouped and the
    /// singular for one file; negative server values never show.
    #[test]
    fn stats_read_like_the_wireframe() {
        assert_eq!(home_files_protected(1204), "1,204 files protected");
        assert_eq!(home_files_protected(1), "1 file protected");
        assert_eq!(home_files_protected(0), "0 files protected");
        assert_eq!(home_files_protected(-5), "0 files protected");
        assert_eq!(home_files_protected(1_000_000), "1,000,000 files protected");
        assert!(home_stored(0).ends_with(" stored"));
    }

    /// A device without a name is called a device, never a computer, and a
    /// replaced one says so; this phone's own folders get no label.
    #[test]
    fn folder_device_label_uses_device_wording() {
        let mut device = DeviceSummary {
            id: uuid::Uuid::now_v7(),
            physical_device_id: "phone-2".into(),
            display_name: None,
            platform: "android".into(),
            created_at: chrono::Utc::now(),
            retired_at: None,
            replaced_by_device_id: None,
            last_backup_at: None,
        };
        assert_eq!(
            phone_folder_device_label(Some(&device), false).as_deref(),
            Some("Unnamed android device")
        );
        device.display_name = Some("Pixel".into());
        device.retired_at = Some(chrono::Utc::now());
        assert_eq!(
            phone_folder_device_label(Some(&device), false).as_deref(),
            Some("Pixel (replaced)")
        );
        assert_eq!(phone_folder_device_label(Some(&device), true), None);
        assert_eq!(phone_folder_device_label(None, false), None);
    }

    /// The phone's folder texts say "phone" where the desktop says
    /// "computer", and the cleanup body keeps the desktop's day/days rule
    /// (decisions 9 and 11).
    #[test]
    fn folder_texts_use_phone_wording() {
        for text in [
            folder_disable_body("Documents"),
            phone_cleanup_confirm_body("Documents", 1),
            phone_cleanup_confirm_body("Documents", 30),
        ] {
            assert!(text.contains("this phone"), "{text}");
            assert!(!text.to_lowercase().contains("computer"), "{text}");
        }
        assert!(phone_cleanup_confirm_body("Documents", 1).contains("1 day after"));
        assert!(phone_cleanup_confirm_body("Documents", 30).contains("30 days after"));
        // No scheduler on phones: the disable text never says "Scheduled".
        assert!(!folder_disable_body("Documents").contains("Scheduled"));
    }

    /// A folder row reads "Active · 12 files protected", or just its state
    /// while the count is unknown.
    #[test]
    fn folder_row_status_joins_state_and_count() {
        assert_eq!(
            folder_row_status(true, Some("12 files protected")),
            "Active \u{b7} 12 files protected"
        );
        assert_eq!(folder_row_status(false, None), "Disabled");
    }

    /// The banner shows how many folders can't be read.
    #[test]
    fn unreadable_banner_counts_folders() {
        assert_eq!(
            unreadable_banner_text(2),
            "Folders that can't be read \u{b7} 2"
        );
        assert!(unreadable_load_error("Network error.").ends_with("Network error."));
        assert_eq!(
            exclusions_preview_counts(5, 2),
            "5 files included \u{b7} 2 excluded"
        );
    }

    /// Paging text follows the desktop wording and never shows a start past
    /// the end (an empty list reads "Showing 0–0 of 0").
    #[test]
    fn reports_page_text_matches_desktop() {
        assert_eq!(reports_page_text(1, 10, 42), "Showing 1\u{2013}10 of 42");
        assert_eq!(reports_page_text(5, 10, 42), "Showing 41\u{2013}42 of 42");
        assert_eq!(reports_page_text(1, 10, 0), "Showing 0\u{2013}0 of 0");
    }

    /// The resumable note counts files with the right plural (wireframe 25).
    #[test]
    fn resumable_note_counts_files() {
        assert_eq!(
            run_resumable_note(58),
            "The last backup stopped after 58 files. The next run continues with the rest."
        );
        assert!(run_resumable_note(1).contains("after 1 file."));
    }

    /// Load errors name the list or the report, then the reason.
    #[test]
    fn report_load_errors_name_what_failed() {
        assert_eq!(
            reports_load_error(false, "Network error."),
            "Couldn't load your backup reports. Network error."
        );
        assert_eq!(
            reports_load_error(true, "x"),
            "Couldn't load your restore reports. x"
        );
        assert_eq!(report_load_error("x"), "Couldn't load this report. x");
    }
}

/// F-19: every phone count goes through the count helpers
/// ([`count_text`], [`of_count_text`], [`plural`]). A source scan over
/// every phone file (tests left out) for the shapes that bypassed them, and
/// the rendered strings of each count sentence for 0, 1 and 2.
#[cfg(test)]
mod count_lint_tests {
    use super::*;

    /// Every source file of the phone UI, scanned below.
    const PHONE_SOURCES: &[(&str, &str)] = &[
        ("backups_store.rs", include_str!("backups_store.rs")),
        ("biometric_offer.rs", include_str!("biometric_offer.rs")),
        ("copy.rs", include_str!("copy.rs")),
        ("diagnostics.rs", include_str!("diagnostics.rs")),
        ("edge_swipe.rs", include_str!("edge_swipe.rs")),
        ("files_model.rs", include_str!("files_model.rs")),
        ("files_store.rs", include_str!("files_store.rs")),
        ("flow.rs", include_str!("flow.rs")),
        ("flow_back.rs", include_str!("flow_back.rs")),
        ("folder_access.rs", include_str!("folder_access.rs")),
        (
            "folder_access_sheet.rs",
            include_str!("folder_access_sheet.rs"),
        ),
        ("folder_readable.rs", include_str!("folder_readable.rs")),
        ("history.rs", include_str!("history.rs")),
        ("keep_awake.rs", include_str!("keep_awake.rs")),
        ("media_location.rs", include_str!("media_location.rs")),
        (
            "media_location_watch.rs",
            include_str!("media_location_watch.rs"),
        ),
        ("mod.rs", include_str!("mod.rs")),
        ("nav.rs", include_str!("nav.rs")),
        ("path_label.rs", include_str!("path_label.rs")),
        ("photos_preset.rs", include_str!("photos_preset.rs")),
        ("restore_model.rs", include_str!("restore_model.rs")),
        ("reveal.rs", include_str!("reveal.rs")),
        ("run_outcome.rs", include_str!("run_outcome.rs")),
        ("run_seams.rs", include_str!("run_seams.rs")),
        (
            "screens/add_folder.rs",
            include_str!("screens/add_folder.rs"),
        ),
        ("screens/auth/mod.rs", include_str!("screens/auth/mod.rs")),
        (
            "screens/auth/policy.rs",
            include_str!("screens/auth/policy.rs"),
        ),
        (
            "screens/auth/recovery_reminder.rs",
            include_str!("screens/auth/recovery_reminder.rs"),
        ),
        (
            "screens/auth/sign_in.rs",
            include_str!("screens/auth/sign_in.rs"),
        ),
        (
            "screens/auth/unlock.rs",
            include_str!("screens/auth/unlock.rs"),
        ),
        (
            "screens/auth/verify.rs",
            include_str!("screens/auth/verify.rs"),
        ),
        ("screens/backups.rs", include_str!("screens/backups.rs")),
        ("screens/bin.rs", include_str!("screens/bin.rs")),
        ("screens/files.rs", include_str!("screens/files.rs")),
        ("screens/folder.rs", include_str!("screens/folder.rs")),
        (
            "screens/folder_settings.rs",
            include_str!("screens/folder_settings.rs"),
        ),
        ("screens/home.rs", include_str!("screens/home.rs")),
        (
            "screens/interrupted_restore.rs",
            include_str!("screens/interrupted_restore.rs"),
        ),
        ("screens/mod.rs", include_str!("screens/mod.rs")),
        (
            "screens/photos_card.rs",
            include_str!("screens/photos_card.rs"),
        ),
        ("screens/reports.rs", include_str!("screens/reports.rs")),
        ("screens/restore.rs", include_str!("screens/restore.rs")),
        (
            "screens/restore_progress.rs",
            include_str!("screens/restore_progress.rs"),
        ),
        ("screens/run.rs", include_str!("screens/run.rs")),
        (
            "screens/settings/about.rs",
            include_str!("screens/settings/about.rs"),
        ),
        (
            "screens/settings/account.rs",
            include_str!("screens/settings/account.rs"),
        ),
        (
            "screens/settings/appearance.rs",
            include_str!("screens/settings/appearance.rs"),
        ),
        (
            "screens/settings/devices.rs",
            include_str!("screens/settings/devices.rs"),
        ),
        (
            "screens/settings/mod.rs",
            include_str!("screens/settings/mod.rs"),
        ),
        (
            "screens/settings/retention.rs",
            include_str!("screens/settings/retention.rs"),
        ),
        (
            "screens/settings/security.rs",
            include_str!("screens/settings/security.rs"),
        ),
        (
            "screens/settings/storage.rs",
            include_str!("screens/settings/storage.rs"),
        ),
        (
            "screens/setup/device.rs",
            include_str!("screens/setup/device.rs"),
        ),
        (
            "screens/setup/encryption.rs",
            include_str!("screens/setup/encryption.rs"),
        ),
        (
            "screens/setup/folder.rs",
            include_str!("screens/setup/folder.rs"),
        ),
        ("screens/setup/mod.rs", include_str!("screens/setup/mod.rs")),
        (
            "screens/setup/recovery.rs",
            include_str!("screens/setup/recovery.rs"),
        ),
        (
            "screens/setup/storage.rs",
            include_str!("screens/setup/storage.rs"),
        ),
        (
            "screens/unreadable.rs",
            include_str!("screens/unreadable.rs"),
        ),
        ("screens/versions.rs", include_str!("screens/versions.rs")),
        ("shell.rs", include_str!("shell.rs")),
        ("viewport.rs", include_str!("viewport.rs")),
    ];

    /// The nouns a phone sentence counts.
    const NOUNS: &[&str] = &[
        "file", "version", "folder", "error", "day", "device", "item", "minute", "hour",
    ];

    /// Helpers that choose the noun for a count; a line naming a noun
    /// literal must name one of them (or sit inside such a call).
    const HELPERS: &[&str] = &[
        "count_text",
        "of_count_text",
        "plural(",
        "days_text",
        "file_count(",
    ];

    /// Placeholders before a noun that are not numbers ("Unnamed iOS
    /// device"): the only exceptions to the number-before-noun rule.
    const NOT_COUNTS: &[&str] = &["{platform} device"];

    /// `src` without its `#[cfg(test)]` modules (tests may spell results out).
    fn without_tests(src: &str) -> String {
        let mut out = String::new();
        let mut rest = src;
        while let Some(at) = rest.find("#[cfg(test)]") {
            out.push_str(&rest[..at]);
            let after = &rest[at..];
            // Skip to the end of the item that follows: its matching brace.
            let Some(open) = after.find('{') else {
                return out;
            };
            let mut depth = 0usize;
            let mut end = after.len();
            for (i, c) in after[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            rest = &after[end..];
        }
        out.push_str(rest);
        out
    }

    /// No format string puts a number straight before a noun ("{n} files",
    /// "{} files", "{total} file"), no "N files were" sentence is
    /// hand-made, and no noun pair ("file"/"files") is chosen outside the
    /// helpers. These shapes were the cause of "All 1 files" (F-19) and
    /// "1 files" (F-6).
    #[test]
    fn no_phone_count_bypasses_the_helpers() {
        let mut found = Vec::new();
        for (name, src) in PHONE_SOURCES {
            let code = without_tests(src);
            let lines: Vec<&str> = code.lines().collect();
            for (i, line) in lines.iter().enumerate() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") {
                    continue;
                }
                for noun in NOUNS {
                    if line.contains(&format!("}} {noun}"))
                        && !NOT_COUNTS.iter().any(|ok| line.contains(ok))
                    {
                        found.push(format!("{name}: number before \"{noun}\": {trimmed}"));
                    }
                    let pair = format!("\"{noun}s\"");
                    // rustfmt puts each argument of a long helper call on
                    // its own line, so look back up to five lines.
                    let near = lines[i.saturating_sub(5)..=i].join(" ");
                    if line.contains(&pair) && !HELPERS.iter().any(|h| near.contains(h)) {
                        found.push(format!("{name}: \"{noun}s\" outside a helper: {trimmed}"));
                    }
                }
                let uses_helper = HELPERS.iter().any(|h| line.contains(h));
                if !uses_helper && (line.contains("files were") || line.contains("All {")) {
                    found.push(format!("{name}: hand-made count sentence: {trimmed}"));
                }
            }
        }
        assert!(
            found.is_empty(),
            "counts that bypass the helpers:\n{}",
            found.join("\n")
        );
    }

    /// The scan sees every phone file: a new file must be added above.
    #[test]
    fn scan_covers_every_phone_file() {
        assert!(PHONE_SOURCES.len() >= 57);
        assert!(PHONE_SOURCES.iter().any(|(n, _)| *n == "screens/run.rs"));
    }

    /// The rendered count sentences for 0, 1 and 2: the noun and the verb
    /// agree with the number every time.
    #[test]
    fn count_sentences_for_zero_one_two() {
        // The one-file run of the iOS walk (F-19).
        assert_eq!(run_all_backed_up(1, 0), "1 file was backed up.");
        assert_eq!(run_all_backed_up(2, 0), "All 2 files were backed up.");
        assert_eq!(
            run_all_backed_up(1, 1),
            "1 file was backed up. 1 local file was removed after backup, as set in cleanup."
        );
        assert_eq!(
            run_all_backed_up(2, 2),
            "All 2 files were backed up. 2 local files were removed after backup, as set in cleanup."
        );
        assert_eq!(run_cleanup_note(0), "");

        assert!(
            run_some_failed(1, 2, 0)
                .starts_with("1 of 2 files couldn't be backed up. The other file is safe.")
        );
        assert!(
            run_some_failed(1, 3, 0)
                .starts_with("1 of 3 files couldn't be backed up. The others are safe.")
        );
        assert!(run_some_failed(2, 3, 0).starts_with("2 of 3 files couldn't"));

        assert_eq!(live_files_done(0, 0, 0), "Counting files...");
        assert_eq!(live_files_done(0, 1, 0), "0 of 1 file done");
        assert_eq!(live_files_done(1, 1, 0), "1 of 1 file done");
        assert_eq!(live_files_done(1, 2, 1), "1 of 2 files done, 1 failed");

        assert_eq!(run_finished_files(0, 1, 0, false), "0 of 1 file backed up");
        assert_eq!(
            run_finished_files(1, 2, 1, false),
            "1 of 2 files backed up, 1 failed"
        );
        assert_eq!(run_finished_files(0, 0, 0, false), "0 of 0 files backed up");

        assert!(home_interrupted_detail("A", 0, 1).ends_with("0 of 1 file done."));
        assert!(home_interrupted_detail("A", 1, 2).ends_with("1 of 2 files done."));

        for (n, files, protected) in [
            (0, "0 files backed up", "0 files protected"),
            (1, "1 file backed up", "1 file protected"),
            (2, "2 files backed up", "2 files protected"),
        ] {
            assert_eq!(files_backed_up(n), files);
            assert_eq!(home_files_protected(n), protected);
        }
        assert_eq!(
            run_resumable_note(1),
            "The last backup stopped after 1 file. The next run continues with the rest."
        );
        assert!(run_resumable_note(0).contains("after 0 files."));
        assert!(run_resumable_note(2).contains("after 2 files."));

        assert_eq!(days_text(0), "0 days");
        assert_eq!(days_text(1), "1 day");
        assert_eq!(days_text(2), "2 days");
        assert_eq!(
            plan_limits_text(Some(1), Some(1)),
            "1 device \u{00b7} 1 day of history"
        );
        assert_eq!(
            plan_limits_text(Some(2), Some(2)),
            "Up to 2 devices \u{00b7} 2 days of history"
        );
        assert_eq!(
            plan_limits_text(Some(0), None),
            "Up to 0 devices \u{00b7} Full history"
        );

        assert_eq!(
            of_count_text(1_204, 1_204, "file", "files"),
            "1,204 of 1,204 files"
        );
        assert_eq!(was_were(0), "were");
        assert_eq!(was_were(1), "was");
        assert_eq!(was_were(2), "were");
    }
}
