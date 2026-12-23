//! The versions sheet of one file (wireframe 17): the file's versions newest
//! first, each with Restore (opens the restore sheet, 18) and Move to Bin,
//! and "Move all versions to Bin".
//!
//! The versions come from the folder's loaded files in the shared
//! [`FilesStore`]; the Bin moves are the desktop's (`file_browser_model`),
//! so the toasts, Undo and the refreshed Bin are the same.
//!
//! Under the list, the desktop's history limit note
//! ([`history_limit_note`]) when the account's plan limits how far back
//! versions are listed, read through the shared read-only loader
//! ([`use_history_days`]).

use api_types::remote_file_version::{BackedUpFile, FileVersionSummary};
use leptos::prelude::*;
use shared_ui::history_note::history_limit_note;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use crate::components::common::format_local_datetime_compact;
use crate::components::main_layout::file_browser_model::{
    BinRetentionDays, bin_confirm_message, bulk_bin_confirm_message, format_size,
    move_files_to_bin, move_version_to_bin,
};
use crate::components::main_layout::restore_modal::RestoreSelection;
use crate::components::plan_limits::use_history_days;
use crate::mobile::copy::{
    BULK_BIN_CONFIRM_TITLE, VERSION_CANT_RESTORE, VERSION_MOVE_TO_BIN, VERSION_NOT_BACKED_UP,
    VERSION_RESTORE, VERSIONS_MOVE_ALL_TO_BIN,
};
use crate::mobile::files_model::{file_name, parent_folder};
use crate::mobile::files_store::FilesStore;
use crate::mobile::shell::{PhoneConfirmSheet, PhoneSheet};

/// What the sheet's confirmation would move to the Bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BinTarget {
    /// One version (id, number).
    Version(Uuid, u32),
    /// Every version of the file.
    AllVersions,
}

/// First line of a version row: "v3 · 1.2 MB".
fn version_row_label(v: &FileVersionSummary) -> String {
    format!("v{} · {}", v.version, format_size(v.size))
}

/// The line under the file name: "Documents/Scans · 3 versions", with the
/// backup's name for a file at its root.
fn versions_header(file: &BackedUpFile, root_name: &str, source_directory: &str) -> String {
    let parent = parent_folder(&file.path, source_directory);
    let place = if parent.is_empty() { root_name } else { parent };
    let n = file.versions.len();
    let count = if n == 1 {
        "1 version".to_string()
    } else {
        format!("{n} versions")
    };
    if place.is_empty() {
        count
    } else {
        format!("{place} · {count}")
    }
}

/// The file's versions, newest first, whatever order the server sent.
fn newest_first(file: &BackedUpFile) -> Vec<FileVersionSummary> {
    let mut versions = file.versions.clone();
    versions.sort_by_key(|v| std::cmp::Reverse(v.version));
    versions
}

/// The restore selection for one version of `file`.
pub(crate) fn selection_for(file: &BackedUpFile, v: &FileVersionSummary) -> RestoreSelection {
    RestoreSelection {
        version_id: v.version_id,
        file_path: file.path.clone(),
        size: v.size,
        version: v.version,
    }
}

/// The versions sheet of file `file_id` in backup `config_id`. Closes itself
/// once the file has no versions left in the list (all moved to the Bin).
#[component]
pub fn VersionsSheet(
    config_id: Uuid,
    file_id: Uuid,
    /// The backup's name and source folder, for the header line.
    root_name: String,
    source_directory: String,
    on_close: Callback<()>,
    /// Restore one version: opens the restore sheet.
    on_restore: Callback<RestoreSelection>,
) -> impl IntoView {
    let Some(store) = FilesStore::from_context() else {
        leptos::logging::error!("VersionsSheet: FilesStore context missing");
        return ().into_any();
    };
    // Derived, not memoised: `BackedUpFile` has no `PartialEq`.
    let file = Signal::derive(move || {
        store
            .files
            .with(|files| files.iter().find(|f| f.file_id == file_id).cloned())
    });
    // The sheet is titled with the file name as it was opened.
    let title = file
        .get_untracked()
        .map(|f| file_name(&f.path).to_string())
        .unwrap_or_default();
    Effect::new(move |_| {
        if file.with(Option::is_none) {
            on_close.run(());
        }
    });

    let confirm = RwSignal::new(None::<BinTarget>);
    let busy = RwSignal::new(false);
    let retention = use_context::<BinRetentionDays>();
    let days = move || retention.and_then(|d| d.0.get_untracked());
    let header = {
        let root_name = root_name.clone();
        let source_directory = source_directory.clone();
        move || {
            file.with(|f| {
                f.as_ref()
                    .map(|f| versions_header(f, &root_name, &source_directory))
                    .unwrap_or_default()
            })
        }
    };
    // The account's version history limit, read once per account through the
    // read-only `get_plan_limits` (never `get_capabilities`, which can stop the
    // scheduler). `None` (unlimited, loading or failed) shows no note.
    let history_days = use_history_days();
    let note = move || history_limit_note(history_days.get());

    let confirm_bin = Callback::new(move |()| {
        let Some(target) = confirm.get_untracked() else {
            return;
        };
        let Some(current) = file.get_untracked() else {
            confirm.set(None);
            return;
        };
        busy.set(true);
        spawn_local(async move {
            match target {
                BinTarget::Version(version_id, version) => {
                    // Shows the toast with Undo, or the error toast.
                    move_version_to_bin(
                        version_id,
                        version,
                        config_id,
                        store.files,
                        store.bin_files,
                        busy,
                    )
                    .await;
                }
                BinTarget::AllVersions => {
                    move_files_to_bin(
                        config_id,
                        vec![(current.file_id, current.blind_index.clone())],
                        store.files,
                        store.bin_files,
                    )
                    .await;
                }
            }
            let _ = busy.try_set(false);
            let _ = confirm.try_set(None);
        });
    });

    let versions_view = move || {
        let Some(current) = file.get() else {
            return ().into_any();
        };
        newest_first(&current)
            .into_iter()
            .map(|v| {
                let restorable = v.status.is_restorable();
                let label = version_row_label(&v);
                let detail = if restorable {
                    format_local_datetime_compact(&v.created_at)
                } else {
                    VERSION_NOT_BACKED_UP.to_string()
                };
                let selection = selection_for(&current, &v);
                let (version_id, version) = (v.version_id, v.version);
                view! {
                    <div class="mob-version-row" data-testid="mobile-version-row">
                        <span class="mob-row-text">
                            <span class="mob-row-label">{label}</span>
                            <span class="mob-row-detail">{detail}</span>
                        </span>
                        <span class="mob-version-actions">
                            <button
                                type="button"
                                class="mob-btn mob-btn-secondary"
                                disabled=!restorable
                                data-testid="mobile-version-restore"
                                on:click=move |_| on_restore.run(selection.clone())
                            >
                                {if restorable { VERSION_RESTORE } else { VERSION_CANT_RESTORE }}
                            </button>
                            <button
                                type="button"
                                class="mob-btn mob-btn-link"
                                data-testid="mobile-version-bin"
                                on:click=move |_| confirm.set(Some(BinTarget::Version(version_id, version)))
                            >
                                {VERSION_MOVE_TO_BIN}
                            </button>
                        </span>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };

    let title = StoredValue::new(title);
    let header = StoredValue::new(header);
    (move || match confirm.get() {
        // One sheet at a time: the confirmation replaces the versions sheet,
        // and Cancel (or back) brings it back.
        Some(target) => {
            let body = match target {
                BinTarget::Version(_, version) => bin_confirm_message(version, days()),
                BinTarget::AllVersions => bulk_bin_confirm_message(1, days()),
            };
            let label = match target {
                BinTarget::Version(..) => VERSION_MOVE_TO_BIN,
                BinTarget::AllVersions => VERSIONS_MOVE_ALL_TO_BIN,
            };
            view! {
                <PhoneConfirmSheet
                    title=BULK_BIN_CONFIRM_TITLE
                    body=body
                    confirm_label=label
                    destructive=true
                    busy=busy
                    on_confirm=confirm_bin
                    on_cancel=Callback::new(move |()| confirm.set(None))
                />
            }
            .into_any()
        }
        None => view! {
            <PhoneSheet title=title.get_value() on_close=on_close>
                <div class="mob-sheet-stack" data-testid="mobile-versions-sheet">
                    <p class="mob-hint">{move || header.with_value(|h| h())}</p>
                    <div class="mob-list">{versions_view}</div>
                    {move || note().map(|n| view! { <p class="mob-footnote" data-testid="mobile-history-note">{n}</p> })}
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        data-testid="mobile-versions-bin-all"
                        on:click=move |_| confirm.set(Some(BinTarget::AllVersions))
                    >
                        {VERSIONS_MOVE_ALL_TO_BIN}
                    </button>
                </div>
            </PhoneSheet>
        }
        .into_any(),
    })
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api_types::remote_file_version::FileVersionStatus;
    use chrono::Utc;

    fn version(n: u32, status: FileVersionStatus) -> FileVersionSummary {
        FileVersionSummary {
            version_id: Uuid::now_v7(),
            version: n,
            size: 1024,
            status,
            created_at: Utc::now(),
        }
    }

    fn file(path: &str, versions: Vec<FileVersionSummary>) -> BackedUpFile {
        BackedUpFile {
            file_id: Uuid::now_v7(),
            encrypted_name: Vec::new(),
            name_nonce: Vec::new(),
            blind_index: Vec::new(),
            path: path.into(),
            size: 1024,
            file_updated_at: Utc::now(),
            versions,
        }
    }

    /// Versions are listed newest first even when the server sends them
    /// oldest first.
    #[test]
    fn versions_are_newest_first() {
        let f = file(
            "/src/a.pdf",
            vec![
                version(1, FileVersionStatus::UploadCompleted),
                version(3, FileVersionStatus::UploadCompleted),
                version(2, FileVersionStatus::UploadCompleted),
            ],
        );
        let order: Vec<u32> = newest_first(&f).iter().map(|v| v.version).collect();
        assert_eq!(order, vec![3, 2, 1]);
    }

    /// The header names the sub-folder (or the backup at its root) and the
    /// count, singular for one.
    #[test]
    fn header_names_folder_and_count() {
        let nested = file(
            "/src/Scans/a.pdf",
            vec![
                version(1, FileVersionStatus::UploadCompleted),
                version(2, FileVersionStatus::UploadCompleted),
            ],
        );
        assert_eq!(
            versions_header(&nested, "Documents", "/src"),
            "Scans · 2 versions"
        );
        let root = file("/src/a.pdf", vec![version(1, FileVersionStatus::Restored)]);
        assert_eq!(
            versions_header(&root, "Documents", "/src"),
            "Documents · 1 version"
        );
    }

    /// The row label is "v3 · <size>" and the selection carries that
    /// version, not the file's latest.
    #[test]
    fn row_label_and_selection_use_the_version() {
        let v = version(3, FileVersionStatus::UploadCompleted);
        assert!(version_row_label(&v).starts_with("v3 · "));
        let f = file("/src/a.pdf", vec![v.clone()]);
        let s = selection_for(&f, &v);
        assert_eq!((s.version_id, s.version, s.size), (v.version_id, 3, 1024));
        assert_eq!(s.file_path, "/src/a.pdf");
    }

    /// The versions sheet shows the shared history limit note, with its
    /// limit read through the read-only `get_plan_limits` loader. Calling
    /// `get_capabilities` here would stop the scheduler on accounts without
    /// scheduled backups, so the sheet must never name it.
    #[test]
    fn history_note_comes_from_the_read_only_plan_limits() {
        let src = include_str!("versions.rs");
        assert!(src.contains("use_history_days()"));
        assert!(src.contains("history_limit_note(history_days.get())"));
        let call = ["(\"", "get_capabilities", "\")"].concat();
        assert!(
            !src.contains(&call),
            "versions sheet must not invoke get_capabilities"
        );
    }
}
