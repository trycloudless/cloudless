//! Shared file browser logic: the page-loading arguments, the file tree, sort
//! and filter, the Bin texts and actions, and the restore banner text. Used by
//! the desktop Files page (`files_view.rs`) and the phone Files tab, so both
//! follow the same rules.

use std::collections::BTreeMap;
use std::sync::Arc;

use api_types::{
    file_filter::{FileTypeGroup, file_type_group, is_system_file},
    remote_file_version::{BackedUpFile, ListBackedUpFilesResponse, ListBinVersionsResponse},
};
use leptos::prelude::*;
use serde::Serialize;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::{tauri_invoke, tauri_invoke_no_args, tauri_invoke_with_args};
use crate::state::*;

/// Arguments for the paginated `list_backed_up_files` Tauri command.
#[derive(Serialize)]
pub(crate) struct ListFilesArgs {
    pub(crate) backup_config_id: Uuid,
    pub(crate) cursor: Option<Vec<u8>>,
    pub(crate) limit: Option<i64>,
}

/// Arguments for the `move_all_versions_to_bin` Tauri command.
#[derive(Serialize)]
pub(crate) struct MoveAllVersionsToBinArgs {
    pub(crate) backup_config_id: Uuid,
    /// Corresponds to `BackedUpFile.blind_index` — identifies the file on the server.
    pub(crate) name_blind_index: Vec<u8>,
}

// ═══════════════════════════════════════════════════════════════════
// SHARED HELPERS
// ═══════════════════════════════════════════════════════════════════

/// Tooltip on the disabled Restore button of a version that isn't complete.
pub(crate) const INCOMPLETE_VERSION_TITLE: &str =
    "This version isn't fully backed up yet, so it can't be restored";

/// The user's Bin retention (`users.bin_retention_days`), loaded once by
/// `FileBrowser` and read by the rows' confirmations. `None` until loaded or
/// when the load failed; the texts then fall back to "after the retention period".
#[derive(Clone, Copy)]
pub(crate) struct BinRetentionDays(pub(crate) RwSignal<Option<i32>>);

/// When Bin items are deleted for good, for the confirmation and Bin texts:
/// "after 30 days" (or "after 1 day"), or a neutral phrase while unknown.
pub(crate) fn bin_deadline_phrase(days: Option<i32>) -> String {
    match days {
        Some(1) => "after 1 day".to_string(),
        Some(d) if d > 0 => format!("after {d} days"),
        _ => "when the Bin retention period ends".to_string(),
    }
}

/// Body of the single-version "Move to Bin?" confirmation (UX-SAFE-11):
/// "Move version 3 to Bin? It will be permanently deleted after 30 days."
pub(crate) fn bin_confirm_message(version: u32, days: Option<i32>) -> String {
    format!(
        "Move version {version} to Bin? It will be permanently deleted {}.",
        bin_deadline_phrase(days)
    )
}

/// The note shown in the Bin view (UX-SAFE-11): how long items stay.
pub(crate) fn bin_retention_note(days: Option<i32>) -> String {
    format!(
        "Items in the Bin are permanently deleted {}. Restore them before then to keep them.",
        bin_deadline_phrase(days)
    )
}

/// Body of the bulk "Move to Bin?" confirmation (UX-SAFE-06b): how many files
/// move, that they can be brought back from the Bin, and until when (UX-SAFE-11).
pub(crate) fn bulk_bin_confirm_message(count: usize, days: Option<i32>) -> String {
    let what = if count == 1 {
        "this file".to_string()
    } else {
        format!("these {count} files")
    };
    format!(
        "All versions of {what} will be moved to the Bin. You can restore them from the \
         Bin; they are permanently deleted {}.",
        bin_deadline_phrase(days)
    )
}

/// Result of a bulk Move to Bin (UX-SAFE-06b): "Moved 3 files to the Bin" when
/// everything moved, otherwise "Moved X of Y to the Bin; Z failed" so a partial
/// failure is never reported as success.
pub(crate) fn bulk_result_message(moved: usize, total: usize) -> String {
    let moved = moved.min(total);
    if moved == total {
        let files = if total == 1 {
            "1 file".to_string()
        } else {
            format!("{total} files")
        };
        format!("Moved {files} to the Bin")
    } else {
        format!(
            "Moved {moved} of {total} to the Bin; {} failed",
            total - moved
        )
    }
}

/// Reload the Bin list after a file or version was moved into it, so the count
/// badge and the Bin view stay accurate. A failure is shown as a toast, because
/// the action itself succeeded and only the refresh is missing (UX-FAIL-01).
pub(crate) async fn refresh_bin(config_id: Uuid, bin_files: RwSignal<Vec<BackedUpFile>>) {
    match tauri_invoke::<_, ListBinVersionsResponse>(
        "list_bin_versions",
        "backup_config_id",
        config_id,
    )
    .await
    {
        Ok(resp) => {
            let _ = bin_files.try_set(resp.files);
        }
        Err(e) => {
            leptos::logging::error!("Failed to reload the bin: {}", e);
            show_error_toast(format!(
                "Moved to the Bin, but couldn't refresh the Bin list. {}",
                e.user_message()
            ));
        }
    }
}

/// Bring one version back from the Bin, then reload the file list and the Bin.
/// Shared by the Bin row's Restore button and the Undo on the "Moved to the Bin"
/// toast (UX-SAFE-11). Failures are shown as error toasts (UX-FAIL-01).
pub(crate) async fn restore_from_bin_and_refresh(
    version_id: Uuid,
    config_id: Uuid,
    main_files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
) {
    match tauri_invoke::<_, ()>("restore_version_from_bin", "version_id", version_id).await {
        Ok(()) => {
            let _ = bin_files.try_update(|f| {
                for file in f.iter_mut() {
                    file.versions.retain(|v| v.version_id != version_id);
                }
                f.retain(|file| !file.versions.is_empty());
            });
            match tauri_invoke::<_, ListBackedUpFilesResponse>(
                "list_backed_up_files",
                "backup_config_id",
                config_id,
            )
            .await
            {
                Ok(resp) => {
                    let _ = main_files.try_set(resp.files);
                }
                Err(e) => {
                    leptos::logging::error!(
                        "Failed to reload files after restoring from bin: {}",
                        e
                    );
                    show_error_toast(
                        e.ui_message("Restored from the Bin, but couldn't refresh the file list"),
                    );
                }
            }
        }
        Err(e) => {
            leptos::logging::error!("Failed to restore from bin: {}", e);
            show_error_toast(e.ui_message("Couldn't restore this version from the Bin"));
        }
    }
}

pub(crate) fn format_size(bytes: i64) -> String {
    shared_ui::utils::format_bytes(bytes as u64)
}

#[derive(Clone)]
pub(crate) enum FileTreeNode {
    Directory {
        name: String,
        children: BTreeMap<String, FileTreeNode>,
    },
    File {
        name: String,
        file: BackedUpFile,
    },
}

pub(crate) fn build_file_tree(
    files: &[BackedUpFile],
    source_directory: &str,
) -> BTreeMap<String, FileTreeNode> {
    let mut root: BTreeMap<String, FileTreeNode> = BTreeMap::new();
    for f in files {
        let relative = f.path.strip_prefix(source_directory).unwrap_or(&f.path);
        let relative = relative.trim_start_matches('/');
        let parts: Vec<&str> = relative.split('/').collect();
        insert_into_tree(&mut root, &parts, f);
    }
    root
}

pub(crate) fn insert_into_tree(
    tree: &mut BTreeMap<String, FileTreeNode>,
    parts: &[&str],
    file: &BackedUpFile,
) {
    if parts.is_empty() {
        return;
    }
    if parts.len() == 1 {
        tree.insert(
            parts[0].to_string(),
            FileTreeNode::File {
                name: parts[0].to_string(),
                file: file.clone(),
            },
        );
        return;
    }
    let entry = tree
        .entry(parts[0].to_string())
        .or_insert_with(|| FileTreeNode::Directory {
            name: parts[0].to_string(),
            children: BTreeMap::new(),
        });
    if let FileTreeNode::Directory { children, .. } = entry {
        insert_into_tree(children, &parts[1..], file);
    }
}

pub(crate) fn collect_files(node: &FileTreeNode) -> Vec<BackedUpFile> {
    match node {
        FileTreeNode::File { file, .. } => vec![file.clone()],
        FileTreeNode::Directory { children, .. } => {
            children.values().flat_map(collect_files).collect()
        }
    }
}

pub(crate) fn collect_files_from_tree(
    children: &BTreeMap<String, FileTreeNode>,
) -> Vec<BackedUpFile> {
    children.values().flat_map(collect_files).collect()
}

/// Accessible name for a row's selection checkbox (UX-A11Y-04). Without it a
/// screen reader announces every row as just "checkbox".
pub(crate) fn select_item_label(name: &str) -> String {
    format!("Select {name}")
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortField {
    Name,
    Size,
    Date,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ViewMode {
    List,
    Folder,
    Bin,
}

pub(crate) fn sort_files(files: &mut [BackedUpFile], field: SortField, dir: SortDirection) {
    files.sort_by(|a, b| {
        let cmp = match field {
            SortField::Name => a.path.to_lowercase().cmp(&b.path.to_lowercase()),
            SortField::Size => a.size.cmp(&b.size),
            SortField::Date => {
                // Date of the newest restorable version (N2), not `versions.last()`,
                // which depends on the order the server sends.
                let a_date = a.latest_restorable_version().map(|v| &v.created_at);
                let b_date = b.latest_restorable_version().map(|v| &v.created_at);
                a_date.cmp(&b_date)
            }
        };
        match dir {
            SortDirection::Asc => cmp,
            SortDirection::Desc => cmp.reverse(),
        }
    });
}

pub(crate) fn filter_files(
    files: &[BackedUpFile],
    query: &str,
    type_filter: FileTypeGroup,
    show_system: bool,
) -> Vec<BackedUpFile> {
    let q = query.to_lowercase();
    let searching = !query.is_empty();
    files
        .iter()
        .filter(|f| {
            // Hide system/build artifacts unless the user has opted in.
            // An active search query also overrides the hide, so power users
            // can still locate .DS_Store etc. by typing the name.
            if !show_system && !searching && is_system_file(&f.path) {
                return false;
            }
            // Apply file-type group filter.
            if type_filter != FileTypeGroup::All && file_type_group(&f.path) != type_filter {
                return false;
            }
            // Apply search query.
            if searching {
                f.path.to_lowercase().contains(&q)
            } else {
                true
            }
        })
        .cloned()
        .collect()
}

// Arc-wrapped types with pointer equality for efficient Memo comparison.
// Avoids deep-comparing 20k files on every reactive tick.

#[derive(Clone)]
pub(crate) struct ArcFileList(pub(crate) Arc<Vec<BackedUpFile>>);

impl PartialEq for ArcFileList {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone)]
pub(crate) struct ArcFileTree(pub(crate) Option<Arc<BTreeMap<String, FileTreeNode>>>);

impl PartialEq for ArcFileTree {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

/// "1 file" / "N files", for restore messages.
pub(crate) fn files_word(n: usize) -> String {
    if n == 1 {
        "1 file".to_string()
    } else {
        format!("{n} files")
    }
}

/// Text of the restore progress banner, from the progress state (UX-SAFE-04,
/// D5, D6). Uses `RestoreProgress.outcome` instead of matching the phase string.
/// Returns `None` when nothing should be shown (no restore running or finished).
pub(crate) fn restore_progress_label(rp: &RestoreProgress) -> Option<String> {
    if rp.is_running {
        // Hide "0 / 0 files" until the engine has reported the total.
        return Some(if rp.total_files > 0 {
            format!("Restore: {} — {}", rp.phase, rp.file_count_text())
        } else {
            format!("Restore: {}", rp.phase)
        });
    }
    match rp.outcome.as_ref()? {
        RestoreOutcome::Succeeded if rp.skipped_files > 0 => Some(format!(
            "Restore completed — {} restored, {} skipped because they already existed",
            files_word(rp.completed_files),
            rp.skipped_files
        )),
        RestoreOutcome::Succeeded => Some(format!(
            "Restore completed — {} restored",
            files_word(rp.completed_files)
        )),
        RestoreOutcome::Cancelled => Some(format!(
            "Restore cancelled. {} restored; you can resume it.",
            files_word(rp.completed_files)
        )),
        RestoreOutcome::Interrupted(reason) => Some(format!(
            "Restore stopped: {reason}. {} restored; you can resume it.",
            files_word(rp.completed_files)
        )),
        RestoreOutcome::Failed(reason) => Some(format!("Restore failed: {reason}")),
    }
}

/// Whether a stopped restore was caused by expired storage sign-in, so the banner
/// offers "Reconnect Storage". Matches the engine's reason text for that error.
pub(crate) fn restore_needs_reconnect(rp: &RestoreProgress) -> bool {
    rp.outcome
        .as_ref()
        .and_then(RestoreOutcome::reason)
        .is_some_and(|r| r.contains("Auth token expired"))
}

/// Ask the engine to stop the running restore. `cancelling` is set from the
/// request until it fails or finds nothing to cancel; the outcome itself
/// arrives through the restore events (`RestoreResult::Cancelled`), so only
/// failures are reported here (as toasts). Shared by the desktop Files
/// banner and the phone restore screens.
pub(crate) async fn request_cancel_restore(cancelling: RwSignal<bool>) {
    let _ = cancelling.try_set(true);
    match tauri_invoke_no_args::<bool>("cancel_restore_command").await {
        Ok(true) => {}
        Ok(false) => {
            let _ = cancelling.try_set(false);
            show_toast(
                shared_ui::display::ToastTone::Info,
                "The restore had already finished.",
            );
        }
        Err(e) => {
            let _ = cancelling.try_set(false);
            show_error_toast(format!("Couldn't cancel the restore. {}", e.user_message()));
        }
    }
}

/// Status line under the List and Folder views: how many of the folder's
/// backed-up files are loaded, out of the server's total when known.
pub(crate) fn list_count_label(
    loaded: usize,
    total: Option<i64>,
    has_more: bool,
    fetching: bool,
) -> String {
    match total {
        Some(total) if has_more && fetching => {
            format!("Loading files... {} of {} loaded", loaded, total)
        }
        Some(total) if has_more => format!("Showing {} of {} files", loaded, total),
        Some(total) => format!("{} files", total),
        None if fetching => format!("Loading files... {} loaded", loaded),
        None => format!("{} files loaded", loaded),
    }
}

/// Status line under the Bin view: the Bin's own file count, or nothing when
/// the Bin is empty (the view already says "Bin is empty"). The main list's
/// count must never show here, as it describes different files.
pub(crate) fn bin_count_label(bin_count: usize) -> Option<String> {
    match bin_count {
        0 => None,
        n => Some(format!("{} in the Bin", files_word(n))),
    }
}

/// Footer status text for the current view. List and Folder views show the
/// main list's count; the Bin view shows only the Bin's count.
pub(crate) fn footer_status_label(
    view_mode: ViewMode,
    bin_count: usize,
    loaded: usize,
    total: Option<i64>,
    has_more: bool,
    fetching: bool,
) -> Option<String> {
    match view_mode {
        ViewMode::Bin => bin_count_label(bin_count),
        ViewMode::List | ViewMode::Folder => {
            Some(list_count_label(loaded, total, has_more, fetching))
        }
    }
}

/// Move one version to the Bin, then drop it from the file list and refresh the
/// Bin. Shared by the desktop and mobile rows, after their confirmation. Success
/// shows a toast with Undo; failures are shown as a toast (UX-FAIL-01).
/// `deleting` drives the button's busy state.
pub(crate) async fn move_version_to_bin(
    version_id: Uuid,
    version: u32,
    config_id: Uuid,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    deleting: RwSignal<bool>,
) {
    match tauri_invoke::<_, ()>("move_version_to_bin", "version_id", version_id).await {
        Ok(()) => {
            // UX-SAFE-11: confirm the move and offer Undo (restore from the Bin).
            show_toast_with_action(
                shared_ui::display::ToastTone::Success,
                format!("Moved version {version} to the Bin."),
                Some(shared_ui::display::ToastAction::new("Undo", move || {
                    spawn_local(restore_from_bin_and_refresh(
                        version_id, config_id, files, bin_files,
                    ));
                })),
            );
            // Remove the version; a file with no versions left leaves the list.
            let _ = files.try_update(|f| {
                for file in f.iter_mut() {
                    file.versions.retain(|v| v.version_id != version_id);
                }
                f.retain(|file| !file.versions.is_empty());
            });
            refresh_bin(config_id, bin_files).await;
        }
        Err(e) => {
            leptos::logging::error!("Failed to move to bin: {}", e);
            show_error_toast(format!(
                "Couldn't move this version to the Bin. {}",
                e.user_message()
            ));
        }
    }
    let _ = deleting.try_set(false);
}

/// Move every version of each target file (`(file_id, name_blind_index)`) to
/// the Bin, one `move_all_versions_to_bin` call per file. Files that moved
/// leave `files`; the result is reported in one toast, with the first failure's
/// reason. The Bin list is reloaded when anything moved. Returns the ids that
/// moved, so the caller can keep the failures selected for a retry. Shared by
/// the desktop bulk bar and the phone's selection and file detail.
pub(crate) async fn move_files_to_bin(
    config_id: Uuid,
    targets: Vec<(Uuid, Vec<u8>)>,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
) -> Vec<Uuid> {
    let total = targets.len();
    let mut moved_ids: Vec<Uuid> = Vec::new();
    let mut first_error: Option<String> = None;
    for (file_id, blind_index) in targets {
        match tauri_invoke_with_args::<_, ()>(
            "move_all_versions_to_bin",
            &MoveAllVersionsToBinArgs {
                backup_config_id: config_id,
                name_blind_index: blind_index,
            },
        )
        .await
        {
            Ok(()) => moved_ids.push(file_id),
            Err(e) => {
                leptos::logging::error!("Bulk move to bin failed for {}: {}", file_id, e);
                first_error.get_or_insert_with(|| e.user_message().to_string());
            }
        }
    }

    let moved = moved_ids.len();
    if moved > 0 {
        let _ = files.try_update(|f| f.retain(|file| !moved_ids.contains(&file.file_id)));
    }

    let message = bulk_result_message(moved, total);
    match first_error {
        Some(reason) => show_error_toast(format!("{message}. {reason}")),
        None => show_toast(shared_ui::display::ToastTone::Success, message),
    }

    if moved > 0 {
        // Reload bin so the count badge and bin view stay accurate.
        refresh_bin(config_id, bin_files).await;
    }
    moved_ids
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Row checkboxes are named after the file or folder they select, so a
    /// screen reader says "Select report.pdf, checkbox" instead of "checkbox".
    #[test]
    fn checkbox_label_names_the_item() {
        assert_eq!(select_item_label("report.pdf"), "Select report.pdf");
        assert_eq!(select_item_label("Photos"), "Select Photos");
    }

    /// Every selected file moved: the toast just says how many, with the right
    /// plural, and never mentions failures.
    #[test]
    fn bulk_result_all_moved_reports_count() {
        assert_eq!(bulk_result_message(3, 3), "Moved 3 files to the Bin");
        assert_eq!(bulk_result_message(1, 1), "Moved 1 file to the Bin");
    }

    /// Some files failed: the toast says how many moved, out of how many, and
    /// how many failed, so the user knows the remaining selection is the failures.
    #[test]
    fn bulk_result_partial_reports_moved_of_total_and_failed() {
        assert_eq!(
            bulk_result_message(2, 5),
            "Moved 2 of 5 to the Bin; 3 failed"
        );
    }

    /// Nothing moved: still reported as "0 of N", not as success.
    #[test]
    fn bulk_result_none_moved_reports_all_failed() {
        assert_eq!(
            bulk_result_message(0, 4),
            "Moved 0 of 4 to the Bin; 4 failed"
        );
    }

    /// A miscount (moved > total) is clamped so we never print a negative or
    /// impossible failure count.
    #[test]
    fn bulk_result_clamps_moved_to_total() {
        assert_eq!(bulk_result_message(7, 2), "Moved 2 files to the Bin");
    }

    /// The confirmation names the number of files (singular for one) and says
    /// they can be restored from the Bin.
    #[test]
    fn bulk_bin_confirm_message_names_count_and_recovery() {
        let one = bulk_bin_confirm_message(1, Some(30));
        assert!(one.starts_with("All versions of this file"), "{one}");
        let many = bulk_bin_confirm_message(4, Some(14));
        assert!(many.starts_with("All versions of these 4 files"), "{many}");
        assert!(many.contains("restore them from the Bin"), "{many}");
        assert!(many.contains("after 14 days"), "{many}");
    }

    /// UX-SAFE-11: the single-version confirmation names the version and the
    /// retention days from `users.bin_retention_days`, with a neutral phrase while
    /// the setting is unknown (never a made-up number).
    #[test]
    fn bin_confirm_message_names_version_and_days() {
        assert_eq!(
            bin_confirm_message(3, Some(30)),
            "Move version 3 to Bin? It will be permanently deleted after 30 days."
        );
        assert!(bin_confirm_message(1, Some(1)).ends_with("after 1 day."));
        let unknown = bin_confirm_message(2, None);
        assert!(
            unknown.contains("when the Bin retention period ends"),
            "{unknown}"
        );
        assert!(
            !unknown.chars().any(|c| c.is_ascii_digit() && c != '2'),
            "{unknown}"
        );
    }

    /// The Bin view never shows the main list's count: an empty Bin shows no
    /// status at all (the view already says "Bin is empty"), even when the
    /// main list has files — this was the "Bin is empty ... 6 files" bug.
    #[test]
    fn footer_in_empty_bin_shows_nothing() {
        assert_eq!(
            footer_status_label(ViewMode::Bin, 0, 6, Some(6), false, false),
            None
        );
        assert_eq!(
            footer_status_label(ViewMode::Bin, 0, 50, Some(900), true, true),
            None
        );
    }

    /// A non-empty Bin shows its own count, singular and plural, whatever
    /// the main list's count or loading state is.
    #[test]
    fn footer_in_bin_shows_bin_count() {
        assert_eq!(
            footer_status_label(ViewMode::Bin, 1, 6, Some(6), false, false).as_deref(),
            Some("1 file in the Bin")
        );
        assert_eq!(
            footer_status_label(ViewMode::Bin, 3, 50, Some(900), true, true).as_deref(),
            Some("3 files in the Bin")
        );
    }

    /// List and Folder views keep the main list's status text unchanged,
    /// whatever is in the Bin.
    #[test]
    fn footer_in_list_and_folder_shows_list_count() {
        for mode in [ViewMode::List, ViewMode::Folder] {
            let label = |loaded, total, more, fetching| {
                footer_status_label(mode, 4, loaded, total, more, fetching)
            };
            assert_eq!(label(6, Some(6), false, false).as_deref(), Some("6 files"));
            assert_eq!(
                label(50, Some(900), true, false).as_deref(),
                Some("Showing 50 of 900 files")
            );
            assert_eq!(
                label(50, Some(900), true, true).as_deref(),
                Some("Loading files... 50 of 900 loaded")
            );
            assert_eq!(
                label(7, None, false, true).as_deref(),
                Some("Loading files... 7 loaded")
            );
            assert_eq!(
                label(7, None, false, false).as_deref(),
                Some("7 files loaded")
            );
        }
    }

    /// UX-SAFE-11: the Bin view states how long items stay.
    #[test]
    fn bin_retention_note_states_days() {
        assert!(bin_retention_note(Some(7)).contains("after 7 days"));
        assert!(bin_retention_note(None).contains("retention period"));
    }

    /// Builds a progress value with only the fields a test cares about.
    fn progress(
        running: bool,
        outcome: Option<RestoreOutcome>,
        completed: usize,
        total: usize,
    ) -> RestoreProgress {
        RestoreProgress {
            is_running: running,
            outcome,
            phase: "Restoring".to_string(),
            completed_files: completed,
            total_files: total,
            ..RestoreProgress::default()
        }
    }

    /// While running, the label shows the phase and "c / t files" once the
    /// total is known, and only the phase before that (no "0 / 0 files").
    #[test]
    fn restore_label_running_shows_phase_and_counts() {
        assert_eq!(
            restore_progress_label(&progress(true, None, 2, 10)).as_deref(),
            Some("Restore: Restoring — 2 / 10 files")
        );
        assert_eq!(
            restore_progress_label(&progress(true, None, 0, 0)).as_deref(),
            Some("Restore: Restoring")
        );
    }

    /// Success reports the total number of files restored.
    #[test]
    fn restore_label_succeeded_reports_total() {
        assert_eq!(
            restore_progress_label(&progress(false, Some(RestoreOutcome::Succeeded), 5, 5))
                .as_deref(),
            Some("Restore completed — 5 files restored")
        );
    }

    /// UX-FILES-01: files skipped because they already existed are reported as
    /// skipped, never as restored, both while running and at the end.
    #[test]
    fn restore_label_reports_skipped_separately() {
        let mut rp = progress(true, None, 2, 10);
        rp.skipped_files = 3;
        assert_eq!(
            restore_progress_label(&rp).as_deref(),
            Some("Restore: Restoring — 5 / 10 files (3 skipped, already there)")
        );
        let mut done = progress(false, Some(RestoreOutcome::Succeeded), 7, 10);
        done.skipped_files = 3;
        assert_eq!(
            restore_progress_label(&done).as_deref(),
            Some("Restore completed — 7 files restored, 3 skipped because they already existed")
        );
    }

    /// Cancel (D5) uses the exact plan wording, counting files already restored
    /// and saying it can be resumed.
    #[test]
    fn restore_label_cancelled_says_resumable() {
        assert_eq!(
            restore_progress_label(&progress(false, Some(RestoreOutcome::Cancelled), 3, 9))
                .as_deref(),
            Some("Restore cancelled. 3 files restored; you can resume it.")
        );
        assert_eq!(
            restore_progress_label(&progress(false, Some(RestoreOutcome::Cancelled), 1, 9))
                .as_deref(),
            Some("Restore cancelled. 1 file restored; you can resume it.")
        );
    }

    /// Interrupted (D6) shows the reason and that it can be resumed; Failed shows
    /// the reason and does not promise a resume.
    #[test]
    fn restore_label_interrupted_and_failed_show_reason() {
        let interrupted = restore_progress_label(&progress(
            false,
            Some(RestoreOutcome::Interrupted("network lost".into())),
            4,
            9,
        ))
        .unwrap_or_default();
        assert_eq!(
            interrupted,
            "Restore stopped: network lost. 4 files restored; you can resume it."
        );
        let failed = restore_progress_label(&progress(
            false,
            Some(RestoreOutcome::Failed("checksum mismatch".into())),
            4,
            9,
        ))
        .unwrap_or_default();
        assert_eq!(failed, "Restore failed: checksum mismatch");
        assert!(!failed.contains("resume"));
    }

    /// No restore running and no outcome: no banner at all.
    #[test]
    fn restore_label_idle_is_none() {
        assert_eq!(restore_progress_label(&progress(false, None, 0, 0)), None);
    }
}
