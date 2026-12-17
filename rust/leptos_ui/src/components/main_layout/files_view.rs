use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use api_types::{
    backup_config::DecryptedBackupConfigWithRemoteStorage,
    file_filter::{FileTypeGroup, file_type_group, is_system_file},
    gc::GetRetentionSettingsResponse,
    local_device::{DeviceSummary, ListAllDevicesResponse},
    remote_file_version::{
        BackedUpFile, DEFAULT_PAGE_SIZE, FileVersionSummary, ListBackedUpFilesResponse,
        ListBinVersionsResponse, display_version_status,
    },
    remote_storage::RemoteStorageType,
};
use leptos::prelude::*;
use serde::Serialize;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::interrupted_restore_banner::InterruptedRestoreBanner;
use super::restore_modal::{RestoreModal, RestoreSelection};
use crate::components::common::{
    abbrev_home_path, format_local_datetime_compact, format_local_datetime_sec, tauri_invoke,
    tauri_invoke_no_args, tauri_invoke_with_args, use_ticking_now,
};
use crate::components::device_card::{folder_device, folder_device_label, show_folder_in_files};
use crate::state::*;
use shared_ui::dialog::ConfirmDialog;
use shared_ui::display::LoadError;

/// Arguments for the paginated `list_backed_up_files` Tauri command.
#[derive(Serialize)]
struct ListFilesArgs {
    backup_config_id: Uuid,
    cursor: Option<Vec<u8>>,
    limit: Option<i64>,
}

/// Arguments for the `move_all_versions_to_bin` Tauri command.
#[derive(Serialize)]
struct MoveAllVersionsToBinArgs {
    backup_config_id: Uuid,
    /// Corresponds to `BackedUpFile.blind_index` — identifies the file on the server.
    name_blind_index: Vec<u8>,
}

// ═══════════════════════════════════════════════════════════════════
// SHARED HELPERS
// ═══════════════════════════════════════════════════════════════════

/// Tooltip on the disabled Restore button of a version that isn't complete.
const INCOMPLETE_VERSION_TITLE: &str =
    "This version isn't fully backed up yet, so it can't be restored";

/// The user's Bin retention (`users.bin_retention_days`), loaded once by
/// `FileBrowser` and read by the rows' confirmations. `None` until loaded or
/// when the load failed; the texts then fall back to "after the retention period".
#[derive(Clone, Copy)]
struct BinRetentionDays(RwSignal<Option<i32>>);

/// When Bin items are deleted for good, for the confirmation and Bin texts:
/// "after 30 days" (or "after 1 day"), or a neutral phrase while unknown.
fn bin_deadline_phrase(days: Option<i32>) -> String {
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
async fn refresh_bin(config_id: Uuid, bin_files: RwSignal<Vec<BackedUpFile>>) {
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
async fn restore_from_bin_and_refresh(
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

fn format_size(bytes: i64) -> String {
    shared_ui::utils::format_bytes(bytes as u64)
}

#[derive(Clone)]
enum FileTreeNode {
    Directory {
        name: String,
        children: BTreeMap<String, FileTreeNode>,
    },
    File {
        name: String,
        file: BackedUpFile,
    },
}

fn build_file_tree(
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

fn insert_into_tree(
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

fn collect_files(node: &FileTreeNode) -> Vec<BackedUpFile> {
    match node {
        FileTreeNode::File { file, .. } => vec![file.clone()],
        FileTreeNode::Directory { children, .. } => {
            children.values().flat_map(collect_files).collect()
        }
    }
}

fn collect_files_from_tree(children: &BTreeMap<String, FileTreeNode>) -> Vec<BackedUpFile> {
    children.values().flat_map(collect_files).collect()
}

fn storage_type_icon(storage_type: &RemoteStorageType) -> &'static str {
    match storage_type {
        RemoteStorageType::Aws => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><ellipse cx="12" cy="5" rx="9" ry="3"/><path d="M3 5v14c0 1.66 4.03 3 9 3s9-1.34 9-3V5"/><path d="M3 12c0 1.66 4.03 3 9 3s9-1.34 9-3"/></svg>"#
        }
        RemoteStorageType::GoogleDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 2L2 19.5h7.5L12 14l2.5 5.5H22L12 2z"/><path d="M2 19.5h20"/><path d="M7.5 12L12 2l4.5 10"/></svg>"#
        }
        RemoteStorageType::OneDrive => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 18.5h9.5a4.5 4.5 0 10-1.08-8.87A6 6 0 004 11.5a3.5 3.5 0 003 7z"/><path d="M8.5 13.5h7"/><path d="M12 10v7"/></svg>"#
        }
        RemoteStorageType::Dropbox => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 8l-9-5-9 5v8l9 5 9-5z"/><path d="M3 8l9 5 9-5"/><path d="M12 13v8"/></svg>"#
        }
        RemoteStorageType::LocalFilesystem => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M22 12H2"/><path d="M5.45 5.11L2 12v6a2 2 0 002 2h16a2 2 0 002-2v-6l-3.45-6.89A2 2 0 0016.76 4H7.24a2 2 0 00-1.79 1.11z"/><line x1="6" y1="16" x2="6.01" y2="16"/><line x1="10" y1="16" x2="10.01" y2="16"/></svg>"#
        }
        RemoteStorageType::Sftp => {
            r#"<svg class="w-5 h-5 text-primary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="14" rx="2"/><path d="M7 20h10"/><path d="M12 18v2"/><path d="M7 8h.01"/><path d="M10 8h.01"/><path d="M13 8h4"/><path d="M7 12h10"/></svg>"#
        }
    }
}

/// Accessible name for a row's selection checkbox (UX-A11Y-04). Without it a
/// screen reader announces every row as just "checkbox".
fn select_item_label(name: &str) -> String {
    format!("Select {name}")
}

fn file_type_icon(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "pdf" => {
            r#"<svg class="w-4 h-4 text-error flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/><polyline points="10 9 9 9 8 9"/></svg>"#
        }
        "jpg" | "jpeg" | "png" | "gif" | "svg" | "webp" | "bmp" | "ico" | "heic" => {
            r#"<svg class="w-4 h-4 text-info flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2" ry="2"/><circle cx="8.5" cy="8.5" r="1.5"/><polyline points="21 15 16 10 5 21"/></svg>"#
        }
        "mp4" | "mov" | "avi" | "mkv" | "webm" => {
            r#"<svg class="w-4 h-4 text-primary-light flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="2" width="20" height="20" rx="2.18" ry="2.18"/><line x1="7" y1="2" x2="7" y2="22"/><line x1="17" y1="2" x2="17" y2="22"/><line x1="2" y1="12" x2="22" y2="12"/><line x1="2" y1="7" x2="7" y2="7"/><line x1="2" y1="17" x2="7" y2="17"/><line x1="17" y1="7" x2="22" y2="7"/><line x1="17" y1="17" x2="22" y2="17"/></svg>"#
        }
        "mp3" | "wav" | "flac" | "aac" | "ogg" => {
            r#"<svg class="w-4 h-4 text-primary flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 18V5l12-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="18" cy="16" r="3"/></svg>"#
        }
        "zip" | "tar" | "gz" | "rar" | "7z" | "bz2" | "xz" => {
            r#"<svg class="w-4 h-4 text-warning flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M21 16V8a2 2 0 00-1-1.73l-7-4a2 2 0 00-2 0l-7 4A2 2 0 003 8v8a2 2 0 001 1.73l7 4a2 2 0 002 0l7-4A2 2 0 0021 16z"/><polyline points="3.27 6.96 12 12.01 20.73 6.96"/><line x1="12" y1="22.08" x2="12" y2="12"/></svg>"#
        }
        "rs" | "js" | "ts" | "tsx" | "jsx" | "py" | "go" | "java" | "c" | "cpp" | "h" | "hpp"
        | "html" | "css" | "scss" | "sh" | "rb" | "swift" | "kt" => {
            r#"<svg class="w-4 h-4 text-success flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="16 18 22 12 16 6"/><polyline points="8 6 2 12 8 18"/></svg>"#
        }
        "json" | "yaml" | "yml" | "toml" | "xml" | "csv" | "ini" | "env" => {
            r#"<svg class="w-4 h-4 text-info flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><circle cx="10" cy="13" r="2"/><path d="M20 17l-2-2"/></svg>"#
        }
        "doc" | "docx" | "txt" | "rtf" | "md" | "odt" => {
            r#"<svg class="w-4 h-4 text-primary-light flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><line x1="16" y1="13" x2="8" y2="13"/><line x1="16" y1="17" x2="8" y2="17"/><line x1="10" y1="9" x2="8" y2="9"/></svg>"#
        }
        "xls" | "xlsx" | "ods" => {
            r#"<svg class="w-4 h-4 text-accent flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><rect x="8" y="12" width="8" height="6"/><line x1="12" y1="12" x2="12" y2="18"/><line x1="8" y1="15" x2="16" y2="15"/></svg>"#
        }
        "ppt" | "pptx" | "odp" => {
            r#"<svg class="w-4 h-4 text-warning flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/><rect x="8" y="12" width="8" height="6" rx="1"/></svg>"#
        }
        _ => {
            r#"<svg class="w-4 h-4 text-text-secondary flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14 2H6a2 2 0 00-2 2v16a2 2 0 002 2h12a2 2 0 002-2V8z"/><polyline points="14 2 14 8 20 8"/></svg>"#
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortField {
    Name,
    Size,
    Date,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortDirection {
    Asc,
    Desc,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    List,
    Folder,
    Bin,
}

fn sort_files(files: &mut [BackedUpFile], field: SortField, dir: SortDirection) {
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

fn filter_files(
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
struct ArcFileList(Arc<Vec<BackedUpFile>>);

impl PartialEq for ArcFileList {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone)]
struct ArcFileTree(Option<Arc<BTreeMap<String, FileTreeNode>>>);

impl PartialEq for ArcFileTree {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// FILES VIEW — top-level page wrapper
// ═══════════════════════════════════════════════════════════════════

#[component]
pub fn FilesView() -> impl IntoView {
    view! {
        <div>
            <h2 class="text-2xl md:text-3xl font-display font-bold gradient-text mb-2">"Files"</h2>
            <p class="text-text-secondary mb-6 md:mb-8 text-sm md:text-base">"Browse and restore protected files"</p>
            <FileBrowser />
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// RESTORE PROGRESS BANNER
// ═══════════════════════════════════════════════════════════════════

/// "1 file" / "N files", for restore messages.
fn files_word(n: usize) -> String {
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
fn restore_needs_reconnect(rp: &RestoreProgress) -> bool {
    rp.outcome
        .as_ref()
        .and_then(RestoreOutcome::reason)
        .is_some_and(|r| r.contains("Auth token expired"))
}

/// Progress and outcome of the current/last restore, with "Cancel restore" while
/// it runs (D5). A cancelled or interrupted restore is shown as resumable, not as
/// a failure; the interrupted-restore banner above it offers Resume.
#[component]
fn RestoreProgressBanner() -> impl IntoView {
    let Some((restore_progress, set_restore_progress)) = use_context::<RestoreProgressSignal>()
    else {
        leptos::logging::error!("RestoreProgressBanner: RestoreProgressSignal context missing");
        return ().into_any();
    };
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("RestoreProgressBanner: PhaseSignal context missing");
        return ().into_any();
    };
    let Some((_, set_settings_tab)) = use_context::<SettingsTabSignal>() else {
        leptos::logging::error!("RestoreProgressBanner: SettingsTabSignal context missing");
        return ().into_any();
    };
    // True from the Cancel click until the restore stops (or the call fails).
    let cancelling = RwSignal::new(false);
    Effect::new(move |_| {
        if !restore_progress.with(|rp| rp.is_running) {
            cancelling.set(false);
        }
    });

    // Ask the engine to stop. The outcome arrives through the restore events
    // (`RestoreResult::Cancelled`), so only failures are handled here.
    let cancel_restore = move |_| {
        cancelling.set(true);
        spawn_local(async move {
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
        });
    };

    // The Files page has now shown this restore's result: the Dashboard card
    // of a successful restore can go away (UX-RUN-1 #8). Guarded so it only
    // writes once per finished restore.
    Effect::new(move |_| {
        let should_mark =
            restore_progress.with(|rp| !rp.is_running && rp.outcome.is_some() && !rp.seen_on_files);
        if should_mark {
            set_restore_progress.update(|rp| rp.seen_on_files = true);
        }
    });
    // Ticks so "Finished N minutes ago" stays true and an old success goes away.
    let now = use_ticking_now(std::time::Duration::from_secs(30));

    (move || {
        let rp = restore_progress.get();
        let now = now.get();
        // A successful restore's banner fades out after 30 minutes; failed or
        // interrupted ones stay until dismissed or resumed.
        if rp.success_expired(now) {
            return ().into_any();
        }
        let Some(label) = restore_progress_label(&rp) else {
            return ().into_any();
        };
        let finished_ago = rp.finished_ago_text(now);

        let outcome = rp.outcome.clone();
        let is_error = matches!(outcome, Some(RestoreOutcome::Failed(_)));
        let is_resumable = outcome.as_ref().is_some_and(RestoreOutcome::is_resumable);
        let is_completed = outcome == Some(RestoreOutcome::Succeeded);
        let is_auth_error = restore_needs_reconnect(&rp);

        let banner_class = if is_error {
            "flex flex-col gap-2 bg-error-tint border border-error-border rounded-xl p-3 mb-4"
        } else if is_resumable {
            "flex flex-col gap-2 bg-warning-tint border border-warning-border rounded-xl p-3 mb-4"
        } else if is_completed {
            "flex flex-col gap-2 bg-success-tint border border-success rounded-xl p-3 mb-4"
        } else {
            "flex flex-col gap-2 glass bg-elevation-1 border border-elevation-1-border rounded-xl p-3 mb-4"
        };

        let icon_class = if is_error {
            "w-4 h-4 text-error flex-shrink-0"
        } else if is_resumable {
            "w-4 h-4 text-warning flex-shrink-0"
        } else if is_completed {
            "w-4 h-4 text-success flex-shrink-0"
        } else {
            "w-4 h-4 text-accent flex-shrink-0"
        };

        let overall_pct = rp.overall_percent();

        let label_title = label.clone();
        view! {
            <div class=banner_class data-testid="restore-progress-banner">
                <div class="flex items-center justify-between gap-2">
                    <div class="flex items-center gap-2 min-w-0">
                        <svg class=icon_class fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
                            <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2"
                                d="M4 16v1a3 3 0 003 3h10a3 3 0 003-3v-1m-4-4l-4 4m0 0l-4-4m4 4V4" />
                        </svg>
                        <span class="text-sm font-medium truncate" role="status" title=label_title>
                            {label}
                        </span>
                    </div>
                    {if rp.is_running {
                        view! {
                            <button
                                type="button"
                                class="ml-2 px-3 py-1 text-xs font-medium rounded-lg border border-border text-text-secondary hover:text-text-primary hover:bg-bg flex-shrink-0 disabled:opacity-50"
                                data-testid="cancel-restore-button"
                                disabled=move || cancelling.get()
                                on:click=cancel_restore
                            >
                                {move || if cancelling.get() { "Cancelling..." } else { "Cancel restore" }}
                            </button>
                        }.into_any()
                    } else {
                        view! {
                            <button
                                type="button"
                                class="ml-2 text-text-secondary hover:text-text-primary flex-shrink-0"
                                title="Dismiss"
                                aria-label="Dismiss"
                                on:click=move |_| set_restore_progress.set(RestoreProgress::default())
                            >
                                <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
                                    <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2" d="M6 18L18 6M6 6l12 12" />
                                </svg>
                            </button>
                        }.into_any()
                    }}
                </div>

                {if is_auth_error {
                    view! {
                        <div class="flex items-center gap-3">
                            <p class="text-xs text-text-secondary">
                                "Storage authorization expired."
                            </p>
                            <button
                                type="button"
                                class="text-xs font-medium text-primary-light hover:text-primary bg-primary-tint px-3 py-1 rounded-lg transition-colors flex-shrink-0"
                                on:click=move |_| {
                                    set_settings_tab.set("infrastructure");
                                    set_phase.set(AppPhase::Main(MainView::Settings));
                                }
                            >
                                "Reconnect Storage"
                            </button>
                        </div>
                    }.into_any()
                } else {
                    ().into_any()
                }}

                {if rp.is_running {
                    view! {
                        <shared_ui::display::ProgressBar
                            value=overall_pct
                            label="Restore progress"
                            height_class="h-1.5"
                            fill_class="bg-gradient-to-r from-accent to-accent-light transition-all duration-500"
                        />
                    }.into_any()
                } else {
                    ().into_any()
                }}

                {finished_ago.map(|text| view! {
                    <div class="text-xs text-text-secondary" data-testid="restore-banner-finished-ago">{text}</div>
                })}

                {if rp.is_running && !rp.current_file.is_empty() {
                    view! {
                        <div class="text-xs text-text-secondary truncate">{rp.current_file.clone()}</div>
                    }.into_any()
                } else {
                    ().into_any()
                }}
            </div>
        }.into_any()
    })
    .into_any()
}

// ═══════════════════════════════════════════════════════════════════
// FILE BROWSER — state router
// ═══════════════════════════════════════════════════════════════════

#[component]
fn FileBrowser() -> impl IntoView {
    let Some((session, _)) = use_context::<SessionSignal>() else {
        leptos::logging::error!("FileBrowser: SessionSignal context missing");
        return ().into_any();
    };
    let Some(is_unlocked) = use_context::<IsUnlockedSignal>() else {
        leptos::logging::error!("FileBrowser: IsUnlockedSignal context missing");
        return ().into_any();
    };
    let configs: RwSignal<LoadState<Vec<DecryptedBackupConfigWithRemoteStorage>>> =
        RwSignal::new(LoadState::Loading);
    let selected_config: RwSignal<Option<DecryptedBackupConfigWithRemoteStorage>> =
        RwSignal::new(None);
    let files: RwSignal<Vec<BackedUpFile>> = RwSignal::new(Vec::new());
    let bin_files: RwSignal<Vec<BackedUpFile>> = RwSignal::new(Vec::new());
    // Bin retention for the "Move to Bin?" texts (UX-SAFE-11). A failed load only
    // makes the texts less specific, so it is logged rather than shown.
    let bin_retention_days: RwSignal<Option<i32>> = RwSignal::new(None);
    provide_context(BinRetentionDays(bin_retention_days));
    spawn_local(async move {
        match tauri_invoke_no_args::<GetRetentionSettingsResponse>("get_retention_settings").await {
            Ok(resp) => {
                let _ = bin_retention_days.try_set(Some(resp.bin_retention_days));
            }
            Err(e) => {
                leptos::logging::warn!("FileBrowser: couldn't load Bin retention: {}", e);
            }
        }
    });
    // State of the first-page load for the selected config (files plus bin). The
    // file list itself stays in `files` because later pages are appended to it.
    let files_load: RwSignal<LoadState<()>> = RwSignal::new(LoadState::Ready(()));
    let loading_more: RwSignal<bool> = RwSignal::new(false);
    // Error from loading a later page ("Load More" or the folder-view auto-fetch).
    // Shown in the pagination footer with Retry, so a cut-short list is never
    // mistaken for the whole backup (GAP 2).
    let page_error: RwSignal<Option<String>> = RwSignal::new(None);
    let next_cursor: RwSignal<Option<Vec<u8>>> = RwSignal::new(None);
    let has_more: RwSignal<bool> = RwSignal::new(false);
    let total_files: RwSignal<Option<i64>> = RwSignal::new(None);
    let view_mode: RwSignal<ViewMode> = RwSignal::new(ViewMode::List);
    let search_query: RwSignal<String> = RwSignal::new(String::new());
    let type_filter: RwSignal<FileTypeGroup> = RwSignal::new(FileTypeGroup::All);
    let show_system: RwSignal<bool> = RwSignal::new(false);
    let sort_field: RwSignal<SortField> = RwSignal::new(SortField::Name);
    let sort_dir: RwSignal<SortDirection> = RwSignal::new(SortDirection::Asc);
    let restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>> = RwSignal::new(None);
    // Tracks which file IDs the user has checked for bulk actions.
    let selected_file_ids: RwSignal<BTreeSet<Uuid>> = RwSignal::new(BTreeSet::new());
    // True while a bulk move-to-bin operation is in flight; disables all bulk buttons.
    let bulk_op_pending: RwSignal<bool> = RwSignal::new(false);

    // The account's computers (`None` = not loaded / failed).
    let devices: RwSignal<Option<Vec<DeviceSummary>>> = RwSignal::new(None);

    // Fetch all backup configs (on mount, on unlock and on Retry). A failure is kept
    // as `LoadState::Failed` so the grid shows the error, not "No folders".
    let load_configs = move || {
        configs.set(LoadState::Loading);
        spawn_local(async move {
            // DEV-1: the account's computers, to label other computers' folders and
            // keep a replaced computer's (paused) folders visible. Best effort: on
            // failure the folders still load, just without those labels.
            match tauri_invoke_no_args::<ListAllDevicesResponse>("list_all_devices").await {
                Ok(resp) => {
                    let _ = devices.try_set(Some(resp.devices));
                }
                Err(e) => {
                    leptos::logging::warn!("FileBrowser: couldn't load the computers: {e}");
                    let _ = devices.try_set(None);
                }
            }
            let result = tauri_invoke_no_args::<Vec<DecryptedBackupConfigWithRemoteStorage>>(
                "list_all_backup_configs",
            )
            .await;
            if let Err(e) = &result {
                leptos::logging::error!("FileBrowser: failed to load configs: {}", e);
            }
            let _ =
                configs.try_set(LoadState::from_result(result.map_err(|e| {
                    format!("Couldn't load your backups. {}", e.user_message())
                })));
        });
    };
    Effect::new(move || {
        if !is_unlocked.get() {
            return;
        }
        load_configs();
    });

    let on_select_config = Callback::new(move |config: DecryptedBackupConfigWithRemoteStorage| {
        let config_id = config.config_id;
        selected_config.set(Some(config));
        files_load.set(LoadState::Loading);
        files.set(Vec::new());
        bin_files.set(Vec::new());
        next_cursor.set(None);
        has_more.set(false);
        total_files.set(None);
        page_error.set(None);
        search_query.set(String::new());
        selected_file_ids.set(BTreeSet::new());

        spawn_local(async move {
            let args = ListFilesArgs {
                backup_config_id: config_id,
                cursor: None,
                limit: Some(DEFAULT_PAGE_SIZE),
            };
            match tauri_invoke_with_args::<_, ListBackedUpFilesResponse>(
                "list_backed_up_files",
                &args,
            )
            .await
            {
                Ok(resp) => {
                    has_more.set(resp.has_more);
                    next_cursor.set(resp.next_cursor);
                    total_files.set(resp.total_files);
                    files.set(resp.files);
                }
                Err(e) => {
                    leptos::logging::error!("Failed to load files: {}", e);
                    files_load.set(LoadState::Failed(format!(
                        "Couldn't load the files in this backup. {}",
                        e.user_message()
                    )));
                    return;
                }
            }
            // Also load bin files
            match tauri_invoke::<_, ListBinVersionsResponse>(
                "list_bin_versions",
                "backup_config_id",
                config_id,
            )
            .await
            {
                Ok(resp) => {
                    bin_files.set(resp.files);
                }
                Err(e) => {
                    leptos::logging::error!("Failed to load bin files: {}", e);
                    files_load.set(LoadState::Failed(format!(
                        "Couldn't load the bin for this backup. {}",
                        e.user_message()
                    )));
                    return;
                }
            }
            files_load.set(LoadState::Ready(()));
        });
    });

    // When the user clicks a config in the system tray, the navigate-to-config
    // event sets TrayNavSignal. This effect fires when configs loads and
    // auto-selects the target config, then clears the signal.
    let Some(tray_nav) = use_context::<TrayNavSignal>() else {
        leptos::logging::error!("FileBrowser: TrayNavSignal context missing");
        return ().into_any();
    };
    Effect::new(move || {
        let Some(current_configs) = configs.get().ready().cloned() else {
            return;
        };
        if current_configs.is_empty() {
            return;
        }
        let Some(target_id) = tray_nav.get_untracked() else {
            return;
        };
        if let Some(config) = current_configs
            .into_iter()
            .find(|c| c.config_id == target_id)
        {
            tray_nav.set(None);
            on_select_config.run(config);
        }
    });

    let on_back = Callback::new(move |()| {
        selected_config.set(None);
        files.set(Vec::new());
        bin_files.set(Vec::new());
        next_cursor.set(None);
        has_more.set(false);
        total_files.set(None);
        page_error.set(None);
        search_query.set(String::new());
        view_mode.set(ViewMode::List);
        selected_file_ids.set(BTreeSet::new());
    });

    // Clear selection whenever the user navigates to Bin — bin has its own state.
    Effect::new(move || {
        if view_mode.get() == ViewMode::Bin {
            selected_file_ids.set(BTreeSet::new());
        }
    });

    // Background auto-fetch: when switching to Folder view, automatically
    // load all remaining pages so the full directory tree can be built.
    // Uses a larger page size (200) for efficiency.
    let auto_fetching: RwSignal<bool> = RwSignal::new(false);

    // Fetch every remaining page (folder view needs the whole tree). A failure
    // stops the loop and is shown in the footer with Retry, which calls this again.
    let start_auto_fetch = Callback::new(move |()| {
        // Only trigger if there are more pages to load
        if !has_more.get_untracked() || auto_fetching.get_untracked() {
            return;
        }
        let config_id = match selected_config.get_untracked() {
            Some(cfg) => cfg.config_id,
            None => return,
        };
        auto_fetching.set(true);
        page_error.set(None);
        spawn_local(async move {
            let mut current_cursor = next_cursor.get_untracked();
            loop {
                let args = ListFilesArgs {
                    backup_config_id: config_id,
                    cursor: current_cursor,
                    limit: Some(200),
                };
                match tauri_invoke_with_args::<_, ListBackedUpFilesResponse>(
                    "list_backed_up_files",
                    &args,
                )
                .await
                {
                    Ok(resp) => {
                        let _ = has_more.try_set(resp.has_more);
                        let _ = next_cursor.try_set(resp.next_cursor.clone());
                        let _ = files.try_update(|f| f.extend(resp.files));
                        if !resp.has_more {
                            break;
                        }
                        current_cursor = resp.next_cursor;
                    }
                    Err(e) => {
                        leptos::logging::error!("Auto-fetch failed: {}", e);
                        let _ = page_error.try_set(Some(format!(
                            "Couldn't load the rest of the files, so the folder view is incomplete. {}",
                            e.user_message()
                        )));
                        break;
                    }
                }
            }
            let _ = auto_fetching.try_set(false);
        });
    });

    Effect::new(move || {
        if view_mode.get() == ViewMode::Folder {
            start_auto_fetch.run(());
        }
    });

    // Load the next page of the list ("Load More"); failures go to `page_error`.
    let on_load_more = Callback::new(move |()| {
        let cursor = next_cursor.get_untracked();
        if cursor.is_none() || loading_more.get_untracked() {
            return;
        }
        let config_id = match selected_config.get_untracked() {
            Some(cfg) => cfg.config_id,
            None => return,
        };

        loading_more.set(true);
        page_error.set(None);
        spawn_local(async move {
            let args = ListFilesArgs {
                backup_config_id: config_id,
                cursor,
                limit: Some(DEFAULT_PAGE_SIZE),
            };
            match tauri_invoke_with_args::<_, ListBackedUpFilesResponse>(
                "list_backed_up_files",
                &args,
            )
            .await
            {
                Ok(resp) => {
                    let _ = has_more.try_set(resp.has_more);
                    let _ = next_cursor.try_set(resp.next_cursor);
                    // Append to existing files
                    let _ = files.try_update(|f| f.extend(resp.files));
                }
                Err(e) => {
                    leptos::logging::error!("Failed to load more files: {}", e);
                    let _ = page_error.try_set(Some(format!(
                        "Couldn't load more files. {}",
                        e.user_message()
                    )));
                }
            }
            let _ = loading_more.try_set(false);
        });
    });

    // Retry for a failed page load: folder view re-runs the auto-fetch, the list
    // view loads the next page again.
    let on_retry_page = Callback::new(move |()| {
        if view_mode.get_untracked() == ViewMode::Folder {
            start_auto_fetch.run(());
        } else {
            on_load_more.run(());
        }
    });

    view! {
        // Restore modal overlay
        {move || {
            restore_modal.get().map(|(cid, sels)| {
                let is_current = selected_config.get()
                    .map(|cfg| cfg.physical_device_id.as_deref() == Some(session.get().physical_device_id.as_str()))
                    .unwrap_or(false);
                view! {
                    <RestoreModal
                        config_id=cid
                        selections=sels
                        is_current_device=is_current
                        on_close=Callback::new(move |started: bool| {
                            restore_modal.set(None);
                            // Clear selection only when the restore job was actually confirmed.
                            if started {
                                selected_file_ids.set(BTreeSet::new());
                            }
                        })
                    />
                }
            })
        }}

        <InterruptedRestoreBanner />
        <RestoreProgressBanner />

        // State router: ConfigGrid | LoadingSkeleton | FileListView
        <div class="glass bg-surface border border-border rounded-2xl overflow-hidden">
            {move || {
                if selected_config.get().is_none() {
                    view! {
                        <ConfigGrid
                            configs=configs
                            devices=devices
                            session=session
                            on_select_config=on_select_config
                            on_retry=Callback::new(move |_| load_configs())
                        />
                    }.into_any()
                } else if files_load.get().is_loading() {
                    view! { <LoadingSkeleton /> }.into_any()
                } else if let Some(message) = files_load.get().error().map(str::to_string) {
                    // Retry re-selects the same config, which reloads files and bin.
                    view! {
                        <div class="p-4">
                            <LoadError
                                message=message
                                on_retry=Callback::new(move |_| {
                                    if let Some(cfg) = selected_config.get_untracked() {
                                        on_select_config.run(cfg);
                                    }
                                })
                            />
                            <button
                                type="button"
                                class="text-sm text-primary hover:text-primary-hover underline"
                                on:click=move |_| on_back.run(())
                            >
                                "Back to backups"
                            </button>
                        </div>
                    }.into_any()
                } else if let Some(config) = selected_config.get() {
                    view! {
                        <FileListView
                            config=config
                            files=files
                            bin_files=bin_files
                            view_mode=view_mode
                            search_query=search_query
                            type_filter=type_filter
                            show_system=show_system
                            sort_field=sort_field
                            sort_dir=sort_dir
                            restore_modal=restore_modal
                            loading_more=loading_more
                            auto_fetching=auto_fetching
                            has_more=has_more
                            total_files=total_files
                            on_back=on_back
                            on_load_more=on_load_more
                            page_error=page_error
                            on_retry_page=on_retry_page
                            selected_file_ids=selected_file_ids
                            bulk_op_pending=bulk_op_pending
                        />
                    }.into_any()
                } else {
                    ().into_any()
                }
            }}
        </div>
    }
    .into_any()
}

// ═══════════════════════════════════════════════════════════════════
// CONFIG GRID — responsive backup config selector
// ═══════════════════════════════════════════════════════════════════

#[component]
fn ConfigGrid(
    configs: RwSignal<LoadState<Vec<DecryptedBackupConfigWithRemoteStorage>>>,
    /// The account's computers, for "(replaced)" labels; `None` if unavailable.
    devices: RwSignal<Option<Vec<DeviceSummary>>>,
    session: ReadSignal<SessionInfo>,
    on_select_config: Callback<DecryptedBackupConfigWithRemoteStorage>,
    /// Reload the configs after a failed load.
    on_retry: Callback<()>,
) -> impl IntoView {
    let Some((_, set_phase)) = use_context::<PhaseSignal>() else {
        leptos::logging::error!("ConfigGrid: PhaseSignal context missing");
        return ().into_any();
    };
    // UX-NAV-01: "Add folder" goes to Settings > Backups with the wizard open.
    let add_folder = AddFolderNav::from_context();

    (move || {
        let physical_device_id = session.get().physical_device_id.clone();
        let all = match configs.get() {
            LoadState::Loading => return view! { <LoadingSkeleton /> }.into_any(),
            LoadState::Failed(message) => {
                return view! {
                    <div class="p-4">
                        <LoadError message=message on_retry=on_retry />
                    </div>
                }
                .into_any();
            }
            LoadState::Ready(list) => list,
        };
        let device_list = devices.get();
        let devices_known = device_list.is_some();
        let device_list = device_list.unwrap_or_default();
        let mut cfgs: Vec<_> = all
            .into_iter()
            .filter(|c| show_folder_in_files(c, folder_device(c, &device_list), devices_known))
            .collect();
        if cfgs.is_empty() {
            return view! {
                <div class="flex flex-col items-center justify-center h-64 gap-3 text-center">
                    <p class="text-text-secondary text-sm">"No folders are being protected yet"</p>
                    <button
                        type="button"
                        data-testid="add-folder-to-protect"
                        class="px-4 py-2 rounded-xl text-sm font-medium border border-border text-text-secondary hover:bg-primary-tint hover:text-primary hover:border-primary-glow transition-all"
                        on:click=move |_| go_to_add_folder(add_folder, set_phase)
                    >
                        "Add Folder to Protect"
                    </button>
                </div>
            }
            .into_any();
        }
        cfgs.sort_by(|a, b| {
            let a_current = a.physical_device_id.as_deref() == Some(physical_device_id.as_str());
            let b_current = b.physical_device_id.as_deref() == Some(physical_device_id.as_str());
            b_current.cmp(&a_current)
        });
        view! {
            <div class="grid grid-cols-1 md:grid-cols-2 gap-3 p-4">
                {cfgs.into_iter().map(|cfg| {
                    let is_current = cfg.physical_device_id.as_deref() == Some(physical_device_id.as_str());
                    // G10: which computer another computer's folder came from.
                    let device_label = folder_device_label(folder_device(&cfg, &device_list), is_current);
                    let cfg_clone = cfg.clone();
                    let icon = storage_type_icon(&cfg.storage_type);
                    let card_class = if is_current {
                        "flex items-center gap-3 p-4 bg-primary-tint border border-primary-glow rounded-xl hover:bg-primary-tint hover-lift transition-all text-left"
                    } else {
                        "flex items-center gap-3 p-4 bg-bg/30 border border-border rounded-xl hover:bg-primary-tint hover:border-primary-glow hover-lift transition-all text-left"
                    };
                    view! {
                        <button
                            class=card_class
                            data-testid="config-card"
                            on:click=move |_| on_select_config.run(cfg_clone.clone())
                        >
                            <div class="w-10 h-10 rounded-xl bg-primary-tint flex items-center justify-center flex-shrink-0"
                                inner_html=icon
                            ></div>
                            <div class="min-w-0 flex-1">
                                <div class="flex items-center gap-2">
                                    <span class="text-sm font-medium truncate">{cfg.display_name.clone()}</span>
                                    {if is_current {
                                        view! {
                                            <span class="inline-flex items-center px-2 py-0.5 rounded-full text-[10px] font-medium bg-accent-tint text-accent flex-shrink-0">
                                                "This device"
                                            </span>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }}
                                </div>
                                <div class="text-xs text-text-secondary truncate" title=cfg.source_directory.clone()>
                                    {abbrev_home_path(&cfg.source_directory)}
                                </div>
                                {device_label.map(|label| view! {
                                    <div class="text-xs text-text-secondary truncate" data-testid="config-card-device">{label}</div>
                                })}
                            </div>
                        </button>
                    }
                }).collect_view()}
            </div>
        }.into_any()
    })
    .into_any()
}

// ═══════════════════════════════════════════════════════════════════
// LOADING SKELETON
// ═══════════════════════════════════════════════════════════════════

#[component]
fn LoadingSkeleton() -> impl IntoView {
    view! {
        <div class="p-4 space-y-2">
            {(0..6).map(|_| view! {
                <div class="flex items-center gap-2 py-2 md:py-2 animate-pulse" style="min-height: 40px">
                    <div class="w-4 h-4 bg-bg rounded flex-shrink-0"></div>
                    <div class="h-4 bg-bg rounded flex-1"></div>
                    <div class="h-4 w-16 bg-bg rounded"></div>
                </div>
            }).collect_view()}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// FILE LIST VIEW — orchestrator for selected-config state
// ═══════════════════════════════════════════════════════════════════

#[component]
fn FileListView(
    config: DecryptedBackupConfigWithRemoteStorage,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    view_mode: RwSignal<ViewMode>,
    search_query: RwSignal<String>,
    type_filter: RwSignal<FileTypeGroup>,
    show_system: RwSignal<bool>,
    sort_field: RwSignal<SortField>,
    sort_dir: RwSignal<SortDirection>,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    loading_more: RwSignal<bool>,
    auto_fetching: RwSignal<bool>,
    has_more: RwSignal<bool>,
    total_files: RwSignal<Option<i64>>,
    on_back: Callback<()>,
    on_load_more: Callback<()>,
    page_error: RwSignal<Option<String>>,
    on_retry_page: Callback<()>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
    bulk_op_pending: RwSignal<bool>,
) -> impl IntoView {
    let config_id = config.config_id;
    // Bin retention for the Bin view's note (UX-SAFE-11), provided by FileBrowser.
    let bin_retention = use_context::<BinRetentionDays>();
    let source_dir = config.source_directory.clone();
    let source_dir_for_content = source_dir.clone();
    let source_dir_for_tree = source_dir.clone();

    // Memo: filtered + sorted file list. Only recomputes when files, search, or sort change.
    // Uses ArcFileList wrapper with pointer-equality to avoid deep comparison of 20k files.
    let filtered_sorted: Memo<ArcFileList> = Memo::new(move |_| {
        let all_files = files.get();
        let query = search_query.get();
        let mut filtered = filter_files(&all_files, &query, type_filter.get(), show_system.get());
        sort_files(&mut filtered, sort_field.get(), sort_dir.get());
        ArcFileList(Arc::new(filtered))
    });

    // Memo: folder tree. Only recomputes when files or search change.
    // Skips sort (BTreeMap handles alphabetical ordering).
    // Returns None while auto-fetching to defer expensive tree build.
    let file_tree: Memo<ArcFileTree> = Memo::new(move |_| {
        if auto_fetching.get() {
            return ArcFileTree(None);
        }
        let all_files = files.get();
        let query = search_query.get();
        let filtered = filter_files(&all_files, &query, type_filter.get(), show_system.get());
        ArcFileTree(Some(Arc::new(build_file_tree(
            &filtered,
            &source_dir_for_tree,
        ))))
    });

    view! {
        <FileListHeader
            config=config
            view_mode=view_mode
            search_query=search_query
            type_filter=type_filter
            show_system=show_system
            sort_field=sort_field
            sort_dir=sort_dir
            bin_files=bin_files
            on_back=on_back
        />

        // Bulk action bar — visible when ≥1 file selected and not in Bin view.
        {move || {
            if selected_file_ids.get().is_empty() || view_mode.get() == ViewMode::Bin {
                return ().into_any();
            }
            view! {
                <BulkActionBar
                    selected_file_ids=selected_file_ids
                    files=files
                    config_id=config_id
                    restore_modal=restore_modal
                    bulk_op_pending=bulk_op_pending
                    bin_files=bin_files
                    has_more=has_more
                    total_files=total_files
                />
            }.into_any()
        }}

        <div class="min-h-[200px]">
            {move || {
                // Bin view
                if view_mode.get() == ViewMode::Bin {
                    let all_bin = bin_files.get();
                    // Same side padding as the header (search box, filters) above it,
                    // so the note lines up with the content instead of the panel edge.
                    let note = view! {
                        <p class="px-4 md:px-5 pt-3 pb-2 text-xs text-text-secondary" data-testid="bin-retention-note">
                            {bin_retention_note(bin_retention.and_then(|d| d.0.get()))}
                        </p>
                    };
                    if all_bin.is_empty() {
                        return view! {
                            {note}
                            <div class="flex items-center justify-center h-64 text-text-secondary text-sm">
                                "Bin is empty"
                            </div>
                        }.into_any();
                    }
                    let query = search_query.get();
                    let filtered_bin = filter_files(&all_bin, &query, type_filter.get(), show_system.get());
                    return view! {
                        {note}
                        <BinFileList files=filtered_bin source_directory=source_dir_for_content.clone() config_id=config_id bin_files=bin_files main_files=files />
                    }.into_any();
                }

                // Folder view
                if view_mode.get() == ViewMode::Folder {
                    return match file_tree.get().0 {
                        None => {
                            // Still auto-fetching — show progress instead of building tree
                            let loaded = files.with(|f| f.len());
                            view! {
                                <div class="flex flex-col items-center justify-center h-64 text-text-secondary text-sm gap-3">
                                    <div class="w-6 h-6 border-2 border-primary border-t-transparent rounded-full animate-spin"></div>
                                    <span>{format!("Loading files for folder view... {} loaded", loaded)}</span>
                                </div>
                            }.into_any()
                        }
                        Some(ref tree) if tree.is_empty() => {
                            view! {
                                <div class="flex items-center justify-center h-64 text-text-secondary text-sm">
                                    "No backed up files found"
                                </div>
                            }.into_any()
                        }
                        Some(tree) => {
                            let tree_owned: BTreeMap<String, FileTreeNode> = (*tree).clone();
                            view! {
                                <FolderTreeView
                                    tree=tree_owned
                                    config_id=config_id
                                    restore_modal=restore_modal
                                    files_signal=files
                                    bin_files=bin_files
                                    selected_file_ids=selected_file_ids
                                />
                            }.into_any()
                        }
                    };
                }

                // List view — uses memoized filtered+sorted files
                let filtered = filtered_sorted.get().0;
                if filtered.is_empty() {
                    let is_searching = search_query.with(|q| !q.is_empty());
                    return if is_searching {
                        let query = search_query.get();
                        view! {
                            <div class="flex flex-col items-center justify-center h-48 text-text-secondary text-sm gap-2">
                                <span>{format!("No files matching \"{}\"", query)}</span>
                                <button
                                    class="text-xs text-accent hover:text-accent-light transition-colors"
                                    on:click=move |_| search_query.set(String::new())
                                >
                                    "Clear search"
                                </button>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <div class="flex items-center justify-center h-64 text-text-secondary text-sm">
                                "No backed up files found"
                            </div>
                        }.into_any()
                    };
                }

                view! {
                    <div>
                        // Desktop table
                        <div class="hidden md:block">
                            <FileListTableDesktop
                                files=filtered.clone()
                                source_directory=source_dir_for_content.clone()
                                sort_field=sort_field
                                sort_dir=sort_dir
                                config_id=config_id
                                restore_modal=restore_modal
                                files_signal=files
                                bin_files=bin_files
                                selected_file_ids=selected_file_ids
                            />
                        </div>
                        // Mobile list
                        <div class="md:hidden">
                            <FileListMobile
                                files=filtered
                                source_directory=source_dir_for_content.clone()
                                config_id=config_id
                                restore_modal=restore_modal
                                files_signal=files
                                bin_files=bin_files
                                selected_file_ids=selected_file_ids
                            />
                        </div>
                    </div>
                }.into_any()
            }}
        </div>

        <PaginationFooter
            files=files
            bin_files=bin_files
            view_mode=view_mode
            loading_more=loading_more
            auto_fetching=auto_fetching
            has_more=has_more
            total_files=total_files
            on_load_more=on_load_more
            page_error=page_error
            on_retry_page=on_retry_page
        />
    }
}

// ═══════════════════════════════════════════════════════════════════
// FILE LIST HEADER — breadcrumb, view mode tabs, search bar
// ═══════════════════════════════════════════════════════════════════

#[component]
fn FileListHeader(
    config: DecryptedBackupConfigWithRemoteStorage,
    view_mode: RwSignal<ViewMode>,
    search_query: RwSignal<String>,
    type_filter: RwSignal<FileTypeGroup>,
    show_system: RwSignal<bool>,
    sort_field: RwSignal<SortField>,
    sort_dir: RwSignal<SortDirection>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    on_back: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="px-4 md:px-5 py-3 border-b border-border space-y-3">
            <div class="flex flex-wrap items-center justify-between gap-2">
                <div class="flex items-center gap-2 min-w-0">
                    <button
                        class="text-sm text-accent hover:text-accent-light transition-colors flex-shrink-0"
                        on:click=move |_| on_back.run(())
                    >
                        "Configs"
                    </button>
                    <span class="text-text-secondary text-sm">"/"</span>
                    <span class="text-sm font-medium truncate">{config.display_name.clone()}</span>
                </div>
                <div class="flex gap-1 bg-bg rounded-lg p-0.5 flex-shrink-0">
                    <button
                        class=move || if view_mode.get() == ViewMode::List {
                            "px-3 py-1 rounded-md text-sm font-medium bg-primary text-white transition-all"
                        } else {
                            "px-3 py-1 rounded-md text-sm font-medium text-text-secondary hover:text-text-primary transition-all"
                        }
                        on:click=move |_| view_mode.set(ViewMode::List)
                    >
                        "List"
                    </button>
                    <button
                        class=move || if view_mode.get() == ViewMode::Folder {
                            "px-3 py-1 rounded-md text-sm font-medium bg-primary text-white transition-all"
                        } else {
                            "px-3 py-1 rounded-md text-sm font-medium text-text-secondary hover:text-text-primary transition-all"
                        }
                        on:click=move |_| view_mode.set(ViewMode::Folder)
                    >
                        "Folder"
                    </button>
                    <button
                        class=move || {
                            let bin_count = bin_files.get().len();

                            if view_mode.get() == ViewMode::Bin {
                                "px-3 py-1 rounded-md text-sm font-medium bg-error text-white transition-all"
                            } else if bin_count > 0 {
                                "px-3 py-1 rounded-md text-sm font-medium text-error hover:opacity-80 transition-all"
                            } else {
                                "px-3 py-1 rounded-md text-sm font-medium text-text-secondary hover:text-text-primary transition-all"
                            }
                        }
                        on:click=move |_| view_mode.set(ViewMode::Bin)
                    >
                        {move || {
                            let count = bin_files.get().len();
                            if count > 0 {
                                format!("Bin ({})", count)
                            } else {
                                "Bin".to_string()
                            }
                        }}
                    </button>
                </div>
            </div>
            // Search bar
            <div class="relative">
                <svg class="absolute left-3 top-1/2 -translate-y-1/2 w-4 h-4 text-text-secondary" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                    <circle cx="11" cy="11" r="8" />
                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                </svg>
                <input
                    type="search"
                    aria-label="Search files"
                    class="w-full bg-input border border-border rounded-lg pl-9 pr-8 py-2 text-sm focus:outline-none focus:border-primary focus-visible:ring-2 focus-visible:ring-primary transition-all"
                    placeholder="Search files..."
                    prop:value=move || search_query.get()
                    on:input=move |ev| search_query.set(event_target_value(&ev))
                />
                {move || (!search_query.get().is_empty()).then(|| view! {
                    <button
                        type="button"
                        aria-label="Clear search"
                        class="absolute right-2 top-1/2 -translate-y-1/2 w-5 h-5 flex items-center justify-center rounded-full text-text-secondary hover:text-text-primary hover:bg-bg transition-colors"
                        on:click=move |_| search_query.set(String::new())
                    >
                        <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2">
                            <line x1="18" y1="6" x2="6" y2="18" />
                            <line x1="6" y1="6" x2="18" y2="18" />
                        </svg>
                    </button>
                })}
            </div>
            // File-type filter pills + system-files toggle
            <div class="flex flex-wrap items-center gap-1.5">
                {[
                    ("All",       FileTypeGroup::All),
                    ("Documents", FileTypeGroup::Documents),
                    ("Images",    FileTypeGroup::Images),
                    ("Videos",    FileTypeGroup::Videos),
                    ("Audio",     FileTypeGroup::Audio),
                    ("Archives",  FileTypeGroup::Archives),
                ].into_iter().map(|(label, group)| {
                    view! {
                        <button
                            class=move || if type_filter.get() == group {
                                "px-2.5 py-1 rounded-full text-xs font-medium bg-primary text-white transition-colors"
                            } else {
                                "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                            }
                            on:click=move |_| type_filter.set(group)
                        >
                            {label}
                        </button>
                    }
                }).collect_view()}
                // Separator
                <span class="text-border text-xs select-none">"·"</span>
                // System-files toggle pill
                <button
                    class=move || if show_system.get() {
                        "px-2.5 py-1 rounded-full text-xs font-medium bg-warning-tint text-warning border border-warning-border transition-colors"
                    } else {
                        "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                    }
                    on:click=move |_| show_system.update(|v| *v = !*v)
                    title="Show or hide system files (.DS_Store, node_modules, build artifacts…)"
                >
                    {move || if show_system.get() { "System files: on" } else { "System files" }}
                </button>
            </div>
            // Mobile sort pills (hidden on desktop — desktop uses table column headers)
            <div class="md:hidden flex items-center gap-1.5">
                <span class="text-xs text-text-secondary flex-shrink-0">"Sort:"</span>
                {[("Name", SortField::Name), ("Size", SortField::Size), ("Date", SortField::Date)].into_iter().map(|(label, field)| {
                    view! {
                        <button
                            class=move || if sort_field.get() == field {
                                "px-2.5 py-1 rounded-full text-xs font-medium bg-primary text-white transition-colors"
                            } else {
                                "px-2.5 py-1 rounded-full text-xs font-medium bg-bg text-text-secondary hover:text-text-primary transition-colors"
                            }
                            on:click=move |_| {
                                if sort_field.get() == field {
                                    sort_dir.set(match sort_dir.get() {
                                        SortDirection::Asc => SortDirection::Desc,
                                        SortDirection::Desc => SortDirection::Asc,
                                    });
                                } else {
                                    sort_field.set(field);
                                    sort_dir.set(SortDirection::Asc);
                                }
                            }
                        >
                            {move || {
                                if sort_field.get() == field {
                                    let arrow = if sort_dir.get() == SortDirection::Asc { "\u{2191}" } else { "\u{2193}" };
                                    format!("{} {}", label, arrow)
                                } else {
                                    label.to_string()
                                }
                            }}
                        </button>
                    }
                }).collect_view()}
            </div>
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// BULK ACTION BAR — appears above list/folder view when files are selected
// ═══════════════════════════════════════════════════════════════════

#[component]
fn BulkActionBar(
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
    files: RwSignal<Vec<BackedUpFile>>,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    bulk_op_pending: RwSignal<bool>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    has_more: RwSignal<bool>,
    total_files: RwSignal<Option<i64>>,
) -> impl IntoView {
    // One restore at a time (UX-FILES-01): Restore is disabled while one runs.
    let restore_running = use_context::<RestoreProgressSignal>()
        .map(|(rp, _)| Signal::derive(move || rp.with(|p| p.is_running)))
        .unwrap_or_else(|| {
            leptos::logging::error!("BulkActionBar: RestoreProgressSignal context missing");
            Signal::derive(|| false)
        });
    // Label: "N selected" or "N selected (M of T loaded)" when pagination is incomplete.
    let count_label = move || {
        let selected = selected_file_ids.get().len();
        if has_more.get() {
            let loaded = files.with(|f| f.len());
            if let Some(total) = total_files.get() {
                return format!("{} selected ({} of {} loaded)", selected, loaded, total);
            }
        }
        format!("{} selected", selected)
    };

    // Opens the restore modal pre-populated with the latest version of every selected file.
    let on_restore = move |_| {
        let ids = selected_file_ids.get();
        let all_files = files.get();
        let selections: Vec<RestoreSelection> = ids
            .iter()
            .filter_map(|id| all_files.iter().find(|f| &f.file_id == id))
            .filter_map(|f| {
                f.latest_restorable_version().map(|v| RestoreSelection {
                    version_id: v.version_id,
                    file_path: f.path.clone(),
                    size: v.size,
                    version: v.version,
                })
            })
            .collect();
        if !selections.is_empty() {
            restore_modal.set(Some((config_id, selections)));
        }
    };

    // Whether the "Move N files to the Bin?" confirmation is open (UX-SAFE-06b).
    let confirm_bin = RwSignal::new(false);

    // After confirmation: calls `move_all_versions_to_bin` once per selected file,
    // sequentially. Moved files leave the list and the selection; failed ones stay
    // selected so the user can retry them. The result is reported in a toast.
    let move_selected_to_bin = Callback::new(move |()| {
        confirm_bin.set(false);
        let ids: Vec<Uuid> = selected_file_ids.get_untracked().into_iter().collect();
        let all_files = files.get_untracked();
        // Collect (file_id, blind_index) for each selected file that exists in the loaded list.
        let targets: Vec<(Uuid, Vec<u8>)> = ids
            .iter()
            .filter_map(|id| {
                all_files
                    .iter()
                    .find(|f| &f.file_id == id)
                    .map(|f| (f.file_id, f.blind_index.clone()))
            })
            .collect();

        if targets.is_empty() {
            return;
        }

        bulk_op_pending.set(true);
        spawn_local(async move {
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
                // Deselect only what moved; failures stay selected for a retry.
                let _ = selected_file_ids.try_update(|s| s.retain(|id| !moved_ids.contains(id)));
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
            let _ = bulk_op_pending.try_set(false);
        });
    });

    view! {
        <div
            class="px-4 py-2 flex items-center gap-3 border-b border-border bg-primary-tint/20 text-sm flex-wrap"
            data-testid="bulk-action-bar"
        >
            <span class="text-text-secondary text-xs flex-shrink-0">{count_label}</span>
            <div class="flex items-center gap-2">
                // Restore selected files (opens modal with latest version of each)
                <button
                    class="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-accent hover:bg-accent-tint transition-colors text-xs font-medium disabled:opacity-50 disabled:cursor-not-allowed"
                    data-testid="bulk-restore-button"
                    disabled=move || bulk_op_pending.get() || restore_running.get()
                    title=move || restore_running.get().then_some("A restore is already running")
                    on:click=on_restore
                >
                    <svg class="w-3.5 h-3.5 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <polyline points="1 4 1 10 7 10"/>
                        <path d="M3.51 15a9 9 0 102.13-9.36L1 10"/>
                    </svg>
                    "Restore"
                </button>
                // Move all versions of each selected file to the bin
                <button
                    class="flex items-center gap-1.5 px-3 py-1.5 rounded-lg text-error hover:bg-error-tint transition-colors text-xs font-medium disabled:opacity-50 disabled:cursor-not-allowed"
                    data-testid="bulk-move-to-bin-button"
                    disabled=move || bulk_op_pending.get()
                    on:click=move |_| confirm_bin.set(true)
                >
                    <svg class="w-3.5 h-3.5 flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                        <polyline points="3 6 5 6 21 6"/>
                        <path d="M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"/>
                    </svg>
                    {move || if bulk_op_pending.get() { "Working..." } else { "Move to Bin" }}
                </button>
                // Deselect all without performing any action
                <button
                    class="px-3 py-1.5 rounded-lg text-text-secondary hover:text-text-primary hover:bg-bg transition-colors text-xs font-medium disabled:opacity-50"
                    data-testid="bulk-clear-button"
                    disabled=move || bulk_op_pending.get()
                    on:click=move |_| selected_file_ids.set(BTreeSet::new())
                >
                    "Clear"
                </button>
            </div>
            {move || confirm_bin.get().then(|| view! {
                <ConfirmDialog
                    title="Move to Bin?"
                    body=bulk_bin_confirm_message(selected_file_ids.get_untracked().len(), use_context::<BinRetentionDays>().and_then(|d| d.0.get_untracked()))
                    confirm_label="Move to Bin"
                    destructive=true
                    busy=bulk_op_pending
                    on_confirm=move_selected_to_bin
                    on_cancel=Callback::new(move |()| confirm_bin.set(false))
                />
            })}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// FILE LIST TABLE — DESKTOP (virtual scroll, sortable columns, hover actions)
// ═══════════════════════════════════════════════════════════════════

/// Estimated row height in pixels for virtual scroll calculations.
const DESKTOP_ROW_HEIGHT: f64 = 36.0;
const MOBILE_ROW_HEIGHT: f64 = 56.0;
/// Number of extra rows rendered above/below the visible area.
const SCROLL_BUFFER: usize = 10;

#[component]
fn FileListTableDesktop(
    files: Arc<Vec<BackedUpFile>>,
    source_directory: String,
    sort_field: RwSignal<SortField>,
    sort_dir: RwSignal<SortDirection>,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files_signal: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
) -> impl IntoView {
    let expanded: RwSignal<Option<Uuid>> = RwSignal::new(None);
    let scroll_top: RwSignal<f64> = RwSignal::new(0.0);
    let container_height: RwSignal<f64> = RwSignal::new(600.0);
    let total_count = files.len();

    let toggle_sort = move |field: SortField| {
        if sort_field.get() == field {
            sort_dir.set(match sort_dir.get() {
                SortDirection::Asc => SortDirection::Desc,
                SortDirection::Desc => SortDirection::Asc,
            });
        } else {
            sort_field.set(field);
            sort_dir.set(SortDirection::Asc);
        }
    };

    let sort_indicator = move |field: SortField| -> &'static str {
        if sort_field.get() == field {
            if sort_dir.get() == SortDirection::Asc {
                "\u{25B2}"
            } else {
                "\u{25BC}"
            }
        } else {
            ""
        }
    };

    // Measure container on mount
    let container_ref = NodeRef::<leptos::html::Div>::new();
    Effect::new(move || {
        if let Some(el) = container_ref.get() {
            let h: f64 = el.client_height() as f64;
            if h > 0.0 {
                container_height.set(h);
            }
        }
    });

    view! {
        <div>
            // Column headers (sticky, outside scroll)
            <div class="flex items-center pl-2 pr-4 py-2 text-xs text-text-secondary uppercase tracking-wider border-b border-border bg-bg/30">
                // Select-all checkbox: checks/unchecks all currently-loaded files
                <div class="w-8 flex items-center justify-center flex-shrink-0">
                    {
                        let files_for_checked = files.clone();
                        let files_for_change = files.clone();
                        view! {
                            <input
                                type="checkbox"
                                data-testid="select-all-checkbox"
                                aria-label="Select all files"
                                class="w-3.5 h-3.5 rounded accent-primary cursor-pointer"
                                prop:checked=move || {
                                    let ids = selected_file_ids.get();
                                    !ids.is_empty() && files_for_checked.iter().all(|f| ids.contains(&f.file_id))
                                }
                                on:change=move |ev| {
                                    use wasm_bindgen::JsCast;
                                    let Some(target) = ev.target() else { return; };
                                    let checked = target
                                        .unchecked_into::<web_sys::HtmlInputElement>()
                                        .checked();
                                    if checked {
                                        selected_file_ids.update(|s| {
                                            s.extend(files_for_change.iter().map(|f| f.file_id));
                                        });
                                    } else {
                                        selected_file_ids.update(|s| {
                                            for f in files_for_change.iter() {
                                                s.remove(&f.file_id);
                                            }
                                        });
                                    }
                                }
                            />
                        }
                    }
                </div>
                <div class="flex-1 grid grid-cols-[1fr_80px_140px_60px] gap-2">
                    <button class="text-left hover:text-text-primary transition-colors flex items-center gap-1" on:click=move |_| toggle_sort(SortField::Name)>
                        "Path"
                        <span class="text-[10px] text-primary">{move || sort_indicator(SortField::Name)}</span>
                    </button>
                    <button class="text-right hover:text-text-primary transition-colors flex items-center justify-end gap-1" on:click=move |_| toggle_sort(SortField::Size)>
                        "Size"
                        <span class="text-[10px] text-primary">{move || sort_indicator(SortField::Size)}</span>
                    </button>
                    <button class="text-right hover:text-text-primary transition-colors flex items-center justify-end gap-1" on:click=move |_| toggle_sort(SortField::Date)>
                        "Date"
                        <span class="text-[10px] text-primary">{move || sort_indicator(SortField::Date)}</span>
                    </button>
                    <div class="text-right">"Ver"</div>
                </div>
            </div>

            // Virtual scroll container
            <div
                node_ref=container_ref
                class="overflow-y-auto"
                style="max-height: min(70vh, 800px)"
                on:scroll=move |ev| {
                    use wasm_bindgen::JsCast;
                    if let Some(target) = ev.target() {
                        let el: web_sys::Element = target.unchecked_into();
                        scroll_top.set(el.scroll_top() as f64);
                    }
                }
            >
                {move || {
                    let st = scroll_top.get();
                    let ch = container_height.get();
                    let start = ((st / DESKTOP_ROW_HEIGHT).floor() as usize).saturating_sub(SCROLL_BUFFER);
                    let visible_count = (ch / DESKTOP_ROW_HEIGHT).ceil() as usize + 2 * SCROLL_BUFFER;
                    let end = (start + visible_count).min(total_count);

                    let top_spacer = start as f64 * DESKTOP_ROW_HEIGHT;
                    let bottom_spacer = total_count.saturating_sub(end) as f64 * DESKTOP_ROW_HEIGHT;

                    let visible_files: Vec<BackedUpFile> = files[start..end].to_vec();
                    let source_dir = source_directory.clone();

                    view! {
                        <div style=format!("height: {}px", top_spacer)></div>
                        {visible_files.into_iter().map(|file| {
                            let file_id = file.file_id;
                            let relative_path = file.path.strip_prefix(&source_dir)
                                .unwrap_or(&file.path)
                                .trim_start_matches('/')
                                .to_string();
                            let size_str = format_size(file.size);
                            let version_count = file.versions.len();
                            let versions = file.versions.clone();
                            let file_name = relative_path.rsplit('/').next().unwrap_or(&relative_path).to_string();
                            let checkbox_label = select_item_label(&file_name);
                            let icon = file_type_icon(&file_name);
                            // One date style (POLISH-1): compact on the row, seconds in the tooltip.
                            let last_date = file.latest_restorable_version()
                                .map(|v| format_local_datetime_compact(&v.created_at))
                                .unwrap_or_default();
                            let last_date_full = file.latest_restorable_version()
                                .map(|v| format_local_datetime_sec(&v.created_at))
                                .unwrap_or_default();

                            view! {
                                <div>
                                    // Row: checkbox cell + expand button side-by-side
                                    <div class=move || {
                                        if selected_file_ids.get().contains(&file_id) {
                                            "group flex items-stretch pl-2 hover:bg-bg transition-colors bg-primary/5"
                                        } else {
                                            "group flex items-stretch pl-2 hover:bg-bg transition-colors"
                                        }
                                    }>
                                        // Checkbox — clicking it does not expand/collapse the row
                                        <div class="w-8 flex items-center justify-center flex-shrink-0">
                                            <input
                                                type="checkbox"
                                                data-testid="file-checkbox"
                                                aria-label=checkbox_label.clone()
                                                class="w-3.5 h-3.5 rounded accent-primary cursor-pointer"
                                                prop:checked=move || selected_file_ids.get().contains(&file_id)
                                                on:change=move |_| {
                                                    selected_file_ids.update(|s| {
                                                        if s.contains(&file_id) {
                                                            s.remove(&file_id);
                                                        } else {
                                                            s.insert(file_id);
                                                        }
                                                    });
                                                }
                                            />
                                        </div>
                                        // Expand/collapse button with the file metadata columns
                                        <button
                                            class="flex-1 grid grid-cols-[1fr_80px_140px_60px] gap-2 pr-4 py-1.5 transition-colors text-left"
                                            data-testid="file-row"
                                            on:click=move |_| {
                                                if expanded.get() == Some(file_id) {
                                                    expanded.set(None);
                                                } else {
                                                    expanded.set(Some(file_id));
                                                }
                                            }
                                        >
                                            <div class="flex items-center gap-2 min-w-0">
                                                <div class="flex-shrink-0" inner_html=icon></div>
                                                <span class="text-sm truncate">{relative_path}</span>
                                            </div>
                                            <div class="text-sm text-text-secondary text-right">{size_str}</div>
                                            <div class="text-xs text-text-secondary text-right" title=last_date_full data-testid="file-latest-date">{last_date}</div>
                                            <div class="text-right">
                                                <span class="inline-flex items-center justify-center min-w-[20px] h-5 px-1.5 rounded-full bg-primary-tint text-primary text-xs font-medium">
                                                    {version_count}
                                                </span>
                                            </div>
                                        </button>
                                    </div>
                                    {move || {
                                        if expanded.get() == Some(file_id) {
                                            let vers = versions.clone();
                                            let fp = file.path.clone();
                                            view! {
                                                <div class="px-4 pb-2 ml-6">
                                                    {vers.into_iter().map(|v| {
                                                        view! { <VersionRowDesktop v=v file_path=fp.clone() config_id=config_id restore_modal=restore_modal files=files_signal bin_files=bin_files /> }
                                                    }).collect_view()}
                                                </div>
                                            }.into_any()
                                        } else {
                                            ().into_any()
                                        }
                                    }}
                                </div>
                            }
                        }).collect_view()}
                        <div style=format!("height: {}px", bottom_spacer)></div>
                    }
                }}
            </div>
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// FILE LIST — MOBILE (virtual scroll, compact cards, tap-to-expand)
// ═══════════════════════════════════════════════════════════════════

#[component]
fn FileListMobile(
    files: Arc<Vec<BackedUpFile>>,
    source_directory: String,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files_signal: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
) -> impl IntoView {
    let expanded: RwSignal<Option<Uuid>> = RwSignal::new(None);
    let tapped_path: RwSignal<Option<Uuid>> = RwSignal::new(None);
    let scroll_top: RwSignal<f64> = RwSignal::new(0.0);
    let container_height: RwSignal<f64> = RwSignal::new(600.0);
    let total_count = files.len();

    let container_ref = NodeRef::<leptos::html::Div>::new();
    Effect::new(move || {
        if let Some(el) = container_ref.get() {
            let h: f64 = el.client_height() as f64;
            if h > 0.0 {
                container_height.set(h);
            }
        }
    });

    view! {
        <div
            node_ref=container_ref
            class="overflow-y-auto"
            style="max-height: min(70vh, 800px)"
            on:scroll=move |ev| {
                use wasm_bindgen::JsCast;
                if let Some(target) = ev.target() {
                    let el: web_sys::Element = target.unchecked_into();
                    scroll_top.set(el.scroll_top() as f64);
                }
            }
        >
            {move || {
                let st = scroll_top.get();
                let ch = container_height.get();
                let start = ((st / MOBILE_ROW_HEIGHT).floor() as usize).saturating_sub(SCROLL_BUFFER);
                let visible_count = (ch / MOBILE_ROW_HEIGHT).ceil() as usize + 2 * SCROLL_BUFFER;
                let end = (start + visible_count).min(total_count);

                let top_spacer = start as f64 * MOBILE_ROW_HEIGHT;
                let bottom_spacer = total_count.saturating_sub(end) as f64 * MOBILE_ROW_HEIGHT;

                let visible_files: Vec<BackedUpFile> = files[start..end].to_vec();
                let source_dir = source_directory.clone();

                view! {
                    <div style=format!("height: {}px", top_spacer)></div>
                    {visible_files.into_iter().map(|file| {
                        let file_id = file.file_id;
                        let relative_path = file.path.strip_prefix(&source_dir)
                            .unwrap_or(&file.path)
                            .trim_start_matches('/')
                            .to_string();
                        let size_str = format_size(file.size);
                        let version_count = file.versions.len();
                        let versions = file.versions.clone();
                        let file_name = relative_path.rsplit('/').next().unwrap_or(&relative_path).to_string();
                        let checkbox_label = select_item_label(&file_name);
                        let icon = file_type_icon(&file_name);

                        view! {
                            <div>
                                // Row: checkbox + expand button
                                <div class=move || {
                                    if selected_file_ids.get().contains(&file_id) {
                                        "flex items-stretch border-b border-border-alpha bg-primary/5 hover:bg-bg active:bg-bg/80 transition-colors"
                                    } else {
                                        "flex items-stretch border-b border-border-alpha hover:bg-bg active:bg-bg/80 transition-colors"
                                    }
                                }
                                style="min-height: 48px">
                                    // Checkbox with generous touch target
                                    <div class="flex items-center justify-center pl-3 pr-1 flex-shrink-0">
                                        <input
                                            type="checkbox"
                                            data-testid="file-checkbox"
                                            aria-label=checkbox_label.clone()
                                            class="w-4 h-4 rounded accent-primary cursor-pointer"
                                            prop:checked=move || selected_file_ids.get().contains(&file_id)
                                            on:change=move |_| {
                                                selected_file_ids.update(|s| {
                                                    if s.contains(&file_id) {
                                                        s.remove(&file_id);
                                                    } else {
                                                        s.insert(file_id);
                                                    }
                                                });
                                            }
                                        />
                                    </div>
                                    // Expand/collapse button
                                    <button
                                        class="flex-1 px-3 py-3 text-left"
                                        on:click=move |_| {
                                            if expanded.get() == Some(file_id) {
                                                expanded.set(None);
                                            } else {
                                                expanded.set(Some(file_id));
                                            }
                                        }
                                    >
                                    <div class="flex items-center gap-2 mb-1">
                                        <div class="flex-shrink-0" inner_html=icon></div>
                                        {
                                            let rp = relative_path.clone();
                                            view! {
                                                <span
                                                    class=move || if tapped_path.get() == Some(file_id) {
                                                        "text-sm break-all whitespace-normal"
                                                    } else {
                                                        "text-sm truncate"
                                                    }
                                                    on:click=move |ev: leptos::ev::MouseEvent| {
                                                        ev.stop_propagation();
                                                        if tapped_path.get() == Some(file_id) {
                                                            tapped_path.set(None);
                                                        } else {
                                                            tapped_path.set(Some(file_id));
                                                        }
                                                    }
                                                >
                                                    {rp}
                                                </span>
                                            }
                                        }
                                    </div>
                                    <div class="flex items-center gap-3 ml-6 text-xs text-text-secondary">
                                        <span>{size_str}</span>
                                        <span class="inline-flex items-center justify-center min-w-[20px] h-5 px-1.5 rounded-full bg-primary-tint text-primary text-xs font-medium">
                                            {format!("{} ver", version_count)}
                                        </span>
                                    </div>
                                    </button>
                                </div> // close flex row (checkbox + button)
                                {move || {
                                    if expanded.get() == Some(file_id) {
                                        let vers = versions.clone();
                                        let fp = file.path.clone();
                                        view! {
                                            <div class="px-3 pb-2 ml-4">
                                                {vers.into_iter().map(|v| {
                                                    view! { <VersionRowMobile v=v file_path=fp.clone() config_id=config_id restore_modal=restore_modal files=files_signal bin_files=bin_files /> }
                                                }).collect_view()}
                                            </div>
                                        }.into_any()
                                    } else {
                                        ().into_any()
                                    }
                                }}
                            </div>
                        }
                    }).collect_view()}
                    <div style=format!("height: {}px", bottom_spacer)></div>
                }
            }}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// PAGINATION FOOTER
// ═══════════════════════════════════════════════════════════════════

/// Status line under the List and Folder views: how many of the folder's
/// backed-up files are loaded, out of the server's total when known.
fn list_count_label(loaded: usize, total: Option<i64>, has_more: bool, fetching: bool) -> String {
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
fn bin_count_label(bin_count: usize) -> Option<String> {
    match bin_count {
        0 => None,
        n => Some(format!("{} in the Bin", files_word(n))),
    }
}

/// Footer status text for the current view. List and Folder views show the
/// main list's count; the Bin view shows only the Bin's count.
fn footer_status_label(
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

/// Footer under the file views: page load error with Retry, the status line
/// from `footer_status_label`, and Load More for the main list (not shown in
/// the Bin view, where it would load list pages the Bin does not display).
#[component]
fn PaginationFooter(
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    view_mode: RwSignal<ViewMode>,
    loading_more: RwSignal<bool>,
    auto_fetching: RwSignal<bool>,
    has_more: RwSignal<bool>,
    total_files: RwSignal<Option<i64>>,
    on_load_more: Callback<()>,
    /// Error from the last page load, shown with Retry.
    page_error: RwSignal<Option<String>>,
    on_retry_page: Callback<()>,
) -> impl IntoView {
    view! {
        <div class="mt-4 flex flex-col items-center gap-3">
            {move || page_error.get().map(|message| view! {
                <div class="w-full px-4">
                    <LoadError message=message on_retry=on_retry_page />
                </div>
            })}
            // File count status (the Bin's own count in the Bin view)
            {move || {
                footer_status_label(
                    view_mode.get(),
                    bin_files.with(|b| b.len()),
                    files.with(|f| f.len()),
                    total_files.get(),
                    has_more.get(),
                    auto_fetching.get(),
                )
                .map(|label| view! {
                    <div class="text-xs text-text-secondary" role="status">{label}</div>
                })
            }}

            // Load more button (hidden during auto-fetch and in the Bin view)
            {move || {
                if has_more.get()
                    && !auto_fetching.get()
                    && page_error.get().is_none()
                    && view_mode.get() != ViewMode::Bin
                {
                    view! {
                        <button
                            class="px-6 py-2.5 border border-border text-text-secondary rounded-xl text-sm font-medium hover:bg-surface hover:text-text-primary transition-all disabled:opacity-50"
                            disabled=move || loading_more.get()
                            on:click=move |_| on_load_more.run(())
                        >
                            {move || if loading_more.get() {
                                "Loading..."
                            } else {
                                "Load More"
                            }}
                        </button>
                    }.into_any()
                } else {
                    ().into_any()
                }
            }}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// VERSION ROWS — desktop and mobile variants
// ═══════════════════════════════════════════════════════════════════

/// Responsive wrapper used by FolderTreeView (which is shared across both layouts).
#[component]
fn VersionRow(
    v: FileVersionSummary,
    file_path: String,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
) -> impl IntoView {
    let v2 = v.clone();
    let fp2 = file_path.clone();

    view! {
        <div class="animate-expand-in">
            <div class="hidden md:block">
                <VersionRowDesktop v=v file_path=file_path config_id=config_id restore_modal=restore_modal files=files bin_files=bin_files />
            </div>
            <div class="md:hidden">
                <VersionRowMobile v=v2 file_path=fp2 config_id=config_id restore_modal=restore_modal files=files bin_files=bin_files />
            </div>
        </div>
    }
}

/// Move one version to the Bin, then drop it from the file list and refresh the
/// Bin. Shared by the desktop and mobile rows, after their confirmation. Success
/// shows a toast with Undo; failures are shown as a toast (UX-FAIL-01).
/// `deleting` drives the button's busy state.
async fn move_version_to_bin(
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

#[component]
fn VersionRowDesktop(
    v: FileVersionSummary,
    file_path: String,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
) -> impl IntoView {
    let v_size = format_size(v.size);
    // One date style (POLISH-1): compact on the row, seconds in the tooltip.
    let v_date = format_local_datetime_compact(&v.created_at);
    let v_date_full = format_local_datetime_sec(&v.created_at);
    let v_status = display_version_status(&v.status);
    // Only finished versions can be restored (N3); others get a disabled button.
    let restorable = v.status.is_restorable();
    let version_id = v.version_id;
    let version = v.version;
    let size = v.size;
    let deleting = RwSignal::new(false);
    // UX-SAFE-11: Delete asks first, naming the version and the retention.
    let confirm_delete = RwSignal::new(false);
    let retention = use_context::<BinRetentionDays>();
    let delete_dialog = move || {
        confirm_delete.get().then(|| {
            let days = retention.and_then(|d| d.0.get_untracked());
            // ConfirmDialog mounts itself at the body (shared_ui Modal), so the
            // row's `transform` from `animate-expand-in` cannot box it in.
            view! {
                <ConfirmDialog
                    title="Move to Bin?"
                    body=bin_confirm_message(version, days)
                    confirm_label="Move to Bin"
                    destructive=true
                    busy=deleting
                    on_confirm=Callback::new(move |()| {
                        confirm_delete.set(false);
                        deleting.set(true);
                        spawn_local(move_version_to_bin(
                            version_id, version, config_id, files, bin_files, deleting,
                        ));
                    })
                    on_cancel=Callback::new(move |()| confirm_delete.set(false))
                />
            }
        })
    };

    view! {
        <div class="animate-expand-in flex items-center gap-4 py-1 px-3 text-xs text-text-secondary border-l-2 border-primary-light bg-primary-tint/30 rounded-r-lg mb-0.5 group">
            <span class="inline-flex items-center justify-center min-w-[28px] h-5 px-1.5 rounded-full bg-primary-tint text-primary text-[10px] font-semibold">
                {format!("v{}", version)}
            </span>
            <span class="w-16 text-right">{v_size}</span>
            <span class="truncate flex-1">{v_status}</span>
            <span class="flex-shrink-0 w-36 text-right" title=v_date_full data-testid="file-version-date">{v_date}</span>
            <button
                class="flex-shrink-0 flex items-center gap-1 px-2 py-1 rounded-lg text-accent opacity-0 group-hover:opacity-100 focus-visible:opacity-100 group-focus-within:opacity-100 hover:bg-accent-tint transition-all text-xs font-medium disabled:cursor-not-allowed disabled:text-text-secondary disabled:hover:bg-transparent"
                style="min-height: 26px"
                data-testid="version-restore-button"
                disabled=!restorable
                title=(!restorable).then_some(INCOMPLETE_VERSION_TITLE)
                on:click=move |ev: leptos::ev::MouseEvent| {
                    ev.stop_propagation();
                    restore_modal.set(Some((config_id, vec![RestoreSelection {
                        version_id,
                        file_path: file_path.clone(),
                        size,
                        version,
                    }])));
                }
            >
                <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                    <polyline points="1 4 1 10 7 10"/>
                    <path d="M3.51 15a9 9 0 102.13-9.36L1 10"/>
                </svg>
                "Restore"
            </button>
            <button
                class="flex-shrink-0 flex items-center gap-1 px-2 py-1 rounded-lg text-error opacity-0 group-hover:opacity-100 focus-visible:opacity-100 group-focus-within:opacity-100 hover:bg-error-tint transition-all text-xs font-medium"
                aria-label=format!("Move version {} to Bin", version)
                style="min-height: 26px"
                disabled=move || deleting.get()
                on:click=move |ev: leptos::ev::MouseEvent| {
                    ev.stop_propagation();
                    confirm_delete.set(true);
                }
            >
                <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                    <polyline points="3 6 5 6 21 6"/>
                    <path d="M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"/>
                </svg>
                {move || if deleting.get() { "..." } else { "Delete" }}
            </button>
            {delete_dialog}
        </div>
    }
}

#[component]
fn VersionRowMobile(
    v: FileVersionSummary,
    file_path: String,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
) -> impl IntoView {
    let v_size = format_size(v.size);
    // One date style (POLISH-1): compact on the row, seconds in the tooltip.
    let v_date = format_local_datetime_compact(&v.created_at);
    let v_date_full = format_local_datetime_sec(&v.created_at);
    // Only finished versions can be restored (N3); others get a disabled button.
    let restorable = v.status.is_restorable();
    let version_id = v.version_id;
    let version = v.version;
    let size = v.size;
    let deleting = RwSignal::new(false);
    // UX-SAFE-11: Delete asks first, naming the version and the retention.
    let confirm_delete = RwSignal::new(false);
    let retention = use_context::<BinRetentionDays>();
    let delete_dialog = move || {
        confirm_delete.get().then(|| {
            let days = retention.and_then(|d| d.0.get_untracked());
            // ConfirmDialog mounts itself at the body (shared_ui Modal), so the
            // row's `transform` from `animate-expand-in` cannot box it in.
            view! {
                <ConfirmDialog
                    title="Move to Bin?"
                    body=bin_confirm_message(version, days)
                    confirm_label="Move to Bin"
                    destructive=true
                    busy=deleting
                    on_confirm=Callback::new(move |()| {
                        confirm_delete.set(false);
                        deleting.set(true);
                        spawn_local(move_version_to_bin(
                            version_id, version, config_id, files, bin_files, deleting,
                        ));
                    })
                    on_cancel=Callback::new(move |()| confirm_delete.set(false))
                />
            }
        })
    };

    view! {
        <div class="animate-expand-in py-2 px-3 text-xs text-text-secondary border-l-2 border-primary-light bg-primary-tint/30 rounded-r-lg mb-0.5">
            <div class="flex items-center justify-between">
                <div class="flex items-center gap-2">
                    <span class="inline-flex items-center justify-center min-w-[28px] h-5 px-1.5 rounded-full bg-primary-tint text-primary text-[10px] font-semibold">
                        {format!("v{}", version)}
                    </span>
                    <span>{v_size}</span>
                </div>
                <div class="flex items-center gap-1">
                    <button
                        class="flex-shrink-0 w-10 h-10 flex items-center justify-center rounded-lg text-accent hover:bg-accent-tint transition-colors disabled:opacity-40 disabled:cursor-not-allowed"
                        aria-label="Restore"
                        disabled=!restorable
                        title=(!restorable).then_some(INCOMPLETE_VERSION_TITLE)
                        on:click=move |ev: leptos::ev::MouseEvent| {
                            ev.stop_propagation();
                            restore_modal.set(Some((config_id, vec![RestoreSelection {
                                version_id,
                                file_path: file_path.clone(),
                                size,
                                version,
                            }])));
                        }
                    >
                        <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                            <polyline points="1 4 1 10 7 10"/>
                            <path d="M3.51 15a9 9 0 102.13-9.36L1 10"/>
                        </svg>
                    </button>
                    <button
                        class="flex-shrink-0 w-10 h-10 flex items-center justify-center rounded-lg text-error hover:bg-error-tint transition-colors"
                        aria-label=format!("Move version {} to Bin", version)
                        disabled=move || deleting.get()
                        on:click=move |ev: leptos::ev::MouseEvent| {
                            ev.stop_propagation();
                            confirm_delete.set(true);
                        }
                    >
                        {move || if deleting.get() {
                            view! { <span class="text-xs">"..."</span> }.into_any()
                        } else {
                            view! {
                                <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                    <polyline points="3 6 5 6 21 6"/>
                                    <path d="M19 6v14a2 2 0 01-2 2H7a2 2 0 01-2-2V6m3 0V4a2 2 0 012-2h4a2 2 0 012 2v2"/>
                                </svg>
                            }.into_any()
                        }}
                    </button>
                </div>
            </div>
            <div class="mt-0.5 text-[10px] text-text-secondary/70" title=v_date_full data-testid="file-version-date">{v_date}</div>
            {delete_dialog}
        </div>
    }
}

// ═══════════════════════════════════════════════════════════════════
// FOLDER TREE VIEW — shared by both desktop and mobile
// ═══════════════════════════════════════════════════════════════════

#[component]
fn FolderTreeView(
    tree: BTreeMap<String, FileTreeNode>,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files_signal: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
) -> impl IntoView {
    view! {
        <div class="p-2">
            <TreeNodeList nodes=tree depth=0 config_id=config_id restore_modal=restore_modal files_signal=files_signal bin_files=bin_files selected_file_ids=selected_file_ids />
        </div>
    }
}

#[component]
fn TreeNodeList(
    nodes: BTreeMap<String, FileTreeNode>,
    depth: usize,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files_signal: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
) -> impl IntoView {
    nodes.into_values().map(|node| {
            view! { <TreeNodeView node=node depth=depth config_id=config_id restore_modal=restore_modal files_signal=files_signal bin_files=bin_files selected_file_ids=selected_file_ids /> }
        })
        .collect_view()
}

#[component]
fn TreeNodeView(
    node: FileTreeNode,
    depth: usize,
    config_id: Uuid,
    restore_modal: RwSignal<Option<(Uuid, Vec<RestoreSelection>)>>,
    files_signal: RwSignal<Vec<BackedUpFile>>,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    selected_file_ids: RwSignal<BTreeSet<Uuid>>,
) -> impl IntoView {
    let expanded: RwSignal<bool> = RwSignal::new(false);
    let padding_left = format!("{}px", depth * 16 + 8);

    match node {
        FileTreeNode::Directory { name, children } => {
            let folder_files = collect_files_from_tree(&children);
            let folder_files_for_restore = folder_files.clone();
            // Pre-collect descendant file IDs for checkbox state tracking.
            let descendant_ids: Vec<Uuid> = folder_files.iter().map(|f| f.file_id).collect();
            let descendant_ids_for_change = descendant_ids.clone();
            let descendant_files_for_change = folder_files.clone();

            // NodeRef used to imperatively set the indeterminate DOM property,
            // which cannot be expressed as a plain HTML attribute.
            let dir_checkbox_ref = NodeRef::<leptos::html::Input>::new();
            let dir_checkbox_label = select_item_label(&name);

            Effect::new(move || {
                let ids = selected_file_ids.get();
                let selected_count = descendant_ids.iter().filter(|id| ids.contains(id)).count();
                let total = descendant_ids.len();
                let is_indeterminate = selected_count > 0 && selected_count < total;
                if let Some(el) = dir_checkbox_ref.get() {
                    el.set_indeterminate(is_indeterminate);
                }
            });

            view! {
                <div>
                    <div
                        class="w-full flex items-center gap-2 py-2.5 hover:bg-bg transition-colors border-b border-border-alpha"
                        style=format!("padding-left: {}; min-height: 44px", padding_left)
                    >
                        // Directory checkbox: selects/deselects all descendant files.
                        // Indeterminate state is set reactively via the Effect above.
                        <div class="flex items-center justify-center flex-shrink-0">
                            {
                                let desc_ids = descendant_ids_for_change.clone();
                                let desc_files = descendant_files_for_change.clone();
                                view! {
                                    <input
                                        type="checkbox"
                                        aria-label=dir_checkbox_label.clone()
                                        class="w-3.5 h-3.5 rounded accent-primary cursor-pointer"
                                        node_ref=dir_checkbox_ref
                                        prop:checked=move || {
                                            let ids = selected_file_ids.get();
                                            !desc_ids.is_empty() && desc_ids.iter().all(|id| ids.contains(id))
                                        }
                                        on:change=move |ev| {
                                            use wasm_bindgen::JsCast;
                                            let Some(target) = ev.target() else { return; };
                                            let checked = target
                                                .unchecked_into::<web_sys::HtmlInputElement>()
                                                .checked();
                                            selected_file_ids.update(|s| {
                                                if checked {
                                                    s.extend(desc_files.iter().map(|f| f.file_id));
                                                } else {
                                                    for f in &desc_files {
                                                        s.remove(&f.file_id);
                                                    }
                                                }
                                            });
                                        }
                                    />
                                }
                            }
                        </div>
                        <button
                            class="flex items-center gap-2 flex-1 min-w-0"
                            on:click=move |_| expanded.update(|v| *v = !*v)
                        >
                            <svg
                                class=move || if expanded.get() {
                                    "w-3 h-3 text-text-secondary transition-transform rotate-90 flex-shrink-0"
                                } else {
                                    "w-3 h-3 text-text-secondary transition-transform flex-shrink-0"
                                }
                                fill="currentColor" viewBox="0 0 20 20"
                            >
                                <path fill-rule="evenodd" d="M7.293 14.707a1 1 0 010-1.414L10.586 10 7.293 6.707a1 1 0 011.414-1.414l4 4a1 1 0 010 1.414l-4 4a1 1 0 01-1.414 0z" clip-rule="evenodd" />
                            </svg>
                            <svg class="w-4 h-4 text-primary flex-shrink-0" fill="none" stroke="currentColor" viewBox="0 0 24 24">
                                <path stroke-linecap="round" stroke-linejoin="round" stroke-width="2"
                                    d="M3 7v10a2 2 0 002 2h14a2 2 0 002-2V9a2 2 0 00-2-2h-6l-2-2H5a2 2 0 00-2 2z" />
                            </svg>
                            <span class="text-sm font-medium truncate">{name}</span>
                        </button>
                        <button
                            class="flex-shrink-0 flex items-center gap-1 px-2 py-1 rounded-lg text-accent hover:bg-accent-tint transition-colors text-xs font-medium mr-2"
                            style="min-height: 32px"
                            title="Restore folder"
                            on:click={
                                let files = folder_files_for_restore.clone();
                                move |ev: leptos::ev::MouseEvent| {
                                    ev.stop_propagation();
                                    let selections: Vec<RestoreSelection> = files.iter().flat_map(|f| {
                                        f.latest_restorable_version().map(|v| RestoreSelection {
                                            version_id: v.version_id,
                                            file_path: f.path.clone(),
                                            size: v.size,
                                            version: v.version,
                                        })
                                    }).collect();
                                    if !selections.is_empty() {
                                        restore_modal.set(Some((config_id, selections)));
                                    }
                                }
                            }
                        >
                            <svg class="w-4 h-4" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                                <polyline points="1 4 1 10 7 10"/>
                                <path d="M3.51 15a9 9 0 102.13-9.36L1 10"/>
                            </svg>
                            <span class="hidden md:inline">"Restore"</span>
                        </button>
                    </div>
                    {move || {
                        if expanded.get() {
                            let children_clone = children.clone();
                            view! { <TreeNodeList nodes=children_clone depth={depth+1} config_id=config_id restore_modal=restore_modal files_signal=files_signal bin_files=bin_files selected_file_ids=selected_file_ids /> }.into_any()
                        } else {
                            ().into_any()
                        }
                    }}
                </div>
            }.into_any()
        }
        FileTreeNode::File { name, file } => {
            let file_id = file.file_id;
            let version_count = file.versions.len();
            let size_str = format_size(file.size);
            let versions = file.versions.clone();
            let show_versions: RwSignal<bool> = RwSignal::new(false);
            let file_icon = file_type_icon(&name);
            let checkbox_label = select_item_label(&name);

            view! {
                <div>
                    // Row: checkbox + expand button
                    <div
                        class=move || {
                            if selected_file_ids.get().contains(&file_id) {
                                "w-full flex items-center gap-2 hover:bg-bg transition-colors border-b border-border-alpha bg-primary/5"
                            } else {
                                "w-full flex items-center gap-2 hover:bg-bg transition-colors border-b border-border-alpha"
                            }
                        }
                        style=format!("padding-left: {}; min-height: 44px", padding_left)
                    >
                        // File checkbox (does not trigger version expand)
                        <div class="flex items-center justify-center flex-shrink-0">
                            <input
                                type="checkbox"
                                data-testid="file-checkbox"
                                aria-label=checkbox_label.clone()
                                class="w-3.5 h-3.5 rounded accent-primary cursor-pointer"
                                prop:checked=move || selected_file_ids.get().contains(&file_id)
                                on:change=move |_| {
                                    selected_file_ids.update(|s| {
                                        if s.contains(&file_id) {
                                            s.remove(&file_id);
                                        } else {
                                            s.insert(file_id);
                                        }
                                    });
                                }
                            />
                        </div>
                        // Expand/collapse button
                        <button
                            class="flex-1 flex items-center gap-2 min-w-0 py-2.5 text-left"
                            on:click=move |_| show_versions.update(|v| *v = !*v)
                        >
                            <div class="flex-shrink-0" inner_html=file_icon></div>
                            <div class="flex-1 min-w-0">
                                <span class="text-sm truncate block">{name}</span>
                                <span class="md:hidden text-xs text-text-secondary">{size_str.clone()}</span>
                            </div>
                            <span class="hidden md:inline text-xs text-text-secondary flex-shrink-0 mr-2">{size_str}</span>
                            <span class="inline-flex items-center justify-center min-w-[20px] h-5 px-1.5 rounded-full bg-primary-tint text-primary text-xs font-medium mr-2 flex-shrink-0">
                                {version_count}
                            </span>
                        </button>
                    </div>
                    {move || {
                        if show_versions.get() {
                            let vers = versions.clone();
                            let fp = file.path.clone();
                            let indent = format!("{}px", (depth + 1) * 16 + 8 + 28);
                            view! {
                                <div style=format!("padding-left: {}", indent)>
                                    {vers.into_iter().map(|v| {
                                        view! {
                                            <VersionRow v=v file_path=fp.clone() config_id=config_id restore_modal=restore_modal files=files_signal bin_files=bin_files />
                                        }
                                    }).collect_view()}
                                </div>
                            }.into_any()
                        } else {
                            ().into_any()
                        }
                    }}
                </div>
            }.into_any()
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// BIN FILE LIST — shows soft-deleted files with restore buttons
// ═══════════════════════════════════════════════════════════════════

#[component]
fn BinFileList(
    files: Vec<BackedUpFile>,
    source_directory: String,
    config_id: Uuid,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    main_files: RwSignal<Vec<BackedUpFile>>,
) -> impl IntoView {
    let expanded: RwSignal<Option<Uuid>> = RwSignal::new(None);

    view! {
        <div>
            <div class="px-4 py-2 text-xs text-text-secondary border-b border-border bg-error-tint">
                "Items in the bin will be permanently deleted after the retention period expires."
            </div>
            {files.into_iter().map(|file| {
                let file_id = file.file_id;
                let relative_path = file.path.strip_prefix(&source_directory)
                    .unwrap_or(&file.path)
                    .trim_start_matches('/')
                    .to_string();
                let size_str = format_size(file.size);
                let version_count = file.versions.len();
                let versions = file.versions.clone();
                let file_name = relative_path.rsplit('/').next().unwrap_or(&relative_path).to_string();
                let icon = file_type_icon(&file_name);

                view! {
                    <div>
                        <button
                            class="w-full px-4 py-2 hover:bg-bg transition-colors text-left border-b border-border-alpha"
                            on:click=move |_| {
                                if expanded.get() == Some(file_id) {
                                    expanded.set(None);
                                } else {
                                    expanded.set(Some(file_id));
                                }
                            }
                        >
                            <div class="flex items-center gap-2">
                                <div class="flex-shrink-0 opacity-50" inner_html=icon></div>
                                <span class="text-sm truncate flex-1 text-text-secondary">{relative_path}</span>
                                <span class="text-xs text-text-secondary">{size_str}</span>
                                <span class="inline-flex items-center justify-center min-w-[20px] h-5 px-1.5 rounded-full bg-error-tint text-error text-xs font-medium">
                                    {version_count}
                                </span>
                            </div>
                        </button>
                        {move || {
                            if expanded.get() == Some(file_id) {
                                let vers = versions.clone();
                                view! {
                                    <div class="px-4 pb-2 ml-6">
                                        {vers.into_iter().map(|v| {
                                            view! { <BinVersionRow v=v config_id=config_id bin_files=bin_files main_files=main_files /> }
                                        }).collect_view()}
                                    </div>
                                }.into_any()
                            } else {
                                ().into_any()
                            }
                        }}
                    </div>
                }
            }).collect_view()}
        </div>
    }
}

#[component]
fn BinVersionRow(
    v: FileVersionSummary,
    config_id: Uuid,
    bin_files: RwSignal<Vec<BackedUpFile>>,
    main_files: RwSignal<Vec<BackedUpFile>>,
) -> impl IntoView {
    let v_size = format_size(v.size);
    // One date style (POLISH-1): compact on the row, seconds in the tooltip.
    let v_date = format_local_datetime_compact(&v.created_at);
    let v_date_full = format_local_datetime_sec(&v.created_at);
    let version_id = v.version_id;
    let version = v.version;
    let restoring = RwSignal::new(false);

    view! {
        <div class="animate-expand-in flex items-center gap-4 py-1 px-3 text-xs text-text-secondary border-l-2 border-error-border bg-error-tint rounded-r-lg mb-0.5 group">
            <span class="inline-flex items-center justify-center min-w-[28px] h-5 px-1.5 rounded-full bg-error-tint text-error text-[10px] font-semibold">
                {format!("v{}", version)}
            </span>
            <span class="w-16 text-right">{v_size}</span>
            <span class="flex-1 truncate" title=v_date_full data-testid="file-version-date">{v_date}</span>
            <button
                class="flex-shrink-0 flex items-center gap-1 px-2 py-1 rounded-lg text-accent hover:bg-accent-tint transition-all text-xs font-medium"
                style="min-height: 26px"
                disabled=move || restoring.get()
                on:click=move |ev: leptos::ev::MouseEvent| {
                    ev.stop_propagation();
                    restoring.set(true);
                    spawn_local(async move {
                        restore_from_bin_and_refresh(version_id, config_id, main_files, bin_files).await;
                        let _ = restoring.try_set(false);
                    });
                }
            >
                <svg class="w-3.5 h-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                    <polyline points="1 4 1 10 7 10"/>
                    <path d="M3.51 15a9 9 0 102.13-9.36L1 10"/>
                </svg>
                {move || if restoring.get() { "Restoring..." } else { "Restore" }}
            </button>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (functional suite, Files spec): the single-version "Move to
    /// Bin?" dialog used to render inside the version row, whose `transform`
    /// from `animate-expand-in` boxed the fixed-position dialog into the row.
    /// shared_ui's Modal now mounts every dialog at the body, so the rows must
    /// use ConfirmDialog (not a hand-made overlay) for that guarantee to hold.
    #[test]
    fn version_row_delete_dialog_uses_shared_confirm_dialog() {
        let src = include_str!("files_view.rs");
        for row in ["fn VersionRowDesktop(", "fn VersionRowMobile("] {
            let start = src.find(row).unwrap_or_else(|| panic!("{row} not found"));
            let body = &src[start..];
            // Search only up to the next `#[component]`, so a later
            // component's dialog cannot satisfy this row's check.
            let end = body[1..].find("#[component]").map_or(body.len(), |i| i + 1);
            let body = &body[..end];
            assert!(
                body.contains("<ConfirmDialog"),
                "{row} has no ConfirmDialog"
            );
        }
    }

    /// Regression (functional suite, Files spec, REP-2 date check): expanded
    /// version rows use `animate-expand-in`. WebKit does not advance CSS
    /// animations while the window is hidden or covered, so a keyframe that
    /// starts at opacity 0 left the rows (and their dates) invisible. The
    /// expand-in keyframes must never touch opacity.
    #[test]
    fn expand_in_animation_never_hides_the_row() {
        let config = include_str!("../../../tailwind.config.js");
        let start = config
            .find("expandIn: {")
            .unwrap_or_else(|| panic!("expandIn keyframes not found"));
        let body = &config[start..];
        // The keyframes block ends at the first line that closes it at the
        // `expandIn` indentation level.
        let end = body
            .find("\n        },")
            .unwrap_or_else(|| panic!("end of expandIn keyframes not found"));
        let keyframes = &body[..end];
        assert!(
            !keyframes.contains("opacity"),
            "expandIn must not animate opacity:\n{keyframes}"
        );
        assert!(
            keyframes.contains("scaleY"),
            "expandIn lost its scale motion"
        );
    }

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
