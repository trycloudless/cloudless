//! One level of a backed-up folder (wireframe 16): breadcrumb, search, type
//! chips, a virtual list of sub-folders and files, selection with a bulk bar,
//! and an overflow menu (system files, Select all, Bin).
//!
//! The tree, filters and Bin moves are the desktop file browser's
//! (`file_browser_model`); the files come from the shared [`FilesStore`], so
//! each level is a cheap pushed screen and back goes up one folder.

use std::collections::BTreeSet;
use std::sync::Arc;

use api_types::file_filter::FileTypeGroup;
use api_types::remote_file_version::BackedUpFile;
use leptos::prelude::*;
use uuid::Uuid;
use wasm_bindgen_futures::spawn_local;

use super::ScreenHeader;
use crate::components::main_layout::file_browser_model::{
    BinRetentionDays, build_file_tree, bulk_bin_confirm_message, filter_files, list_count_label,
    move_files_to_bin,
};
use crate::components::main_layout::restore_modal::RestoreSelection;
use crate::mobile::copy::{
    BIN_TITLE, BULK_BIN_CONFIRM_TITLE, BULK_MOVE_TO_BIN, BULK_RESTORE, CANCEL_LABEL,
    FILE_TYPE_CHIPS, FILE_TYPE_CHIPS_LABEL, FILES_BACK_TO_BACKUPS, FILES_SEARCH_PLACEHOLDER,
    FOLDER_CLEAR_SEARCH, FOLDER_EMPTY, FOLDER_EMPTY_DETAIL, FOLDER_GONE, FOLDER_HIDE_SYSTEM,
    FOLDER_MENU_LABEL, FOLDER_SELECT, FOLDER_SELECT_ALL, FOLDER_SHOW_SYSTEM, RETRY_LABEL,
};
use crate::mobile::files_model::{
    FILE_ROW_HEIGHT_PX, FolderEntry, breadcrumb, file_name, file_row_detail, folder_entries,
    folder_row_detail, folder_title, no_match_message, search_row_detail, selected_label, subtree,
    visible_range,
};
use crate::mobile::files_store::FilesStore;
use crate::mobile::flow::FlowError;
use crate::mobile::history;
use crate::mobile::nav::Route;
use crate::mobile::screens::restore::RestoreSheet;
use crate::mobile::screens::versions::{VersionsSheet, selection_for};
use crate::mobile::shell::{MobileNav, PhoneConfirmSheet, PhoneSheet};
use crate::state::{LoadState, SessionSignal};

/// The rows of the level being shown, behind an `Arc` compared by pointer,
/// so a memo of thousands of rows never deep-compares them.
#[derive(Clone)]
struct Rows {
    entries: Arc<Vec<FolderEntry>>,
    /// The rows are search results (flat, from any depth), not one level.
    searching: bool,
    /// The opened sub-folder is no longer in the tree.
    gone: bool,
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.entries, &other.entries)
            && self.searching == other.searching
            && self.gone == other.gone
    }
}

/// The file ids among `entries` (folders are not selectable).
fn file_ids(entries: &[FolderEntry]) -> BTreeSet<Uuid> {
    entries
        .iter()
        .filter_map(|e| match e {
            FolderEntry::File { file, .. } => Some(file.file_id),
            FolderEntry::Folder { .. } => None,
        })
        .collect()
}

/// What the bulk Restore button restores: the newest restorable version of
/// each selected file. Files with no restorable version are left out (the
/// button is disabled when none is left).
fn bulk_selections(files: &[BackedUpFile], selected: &BTreeSet<Uuid>) -> Vec<RestoreSelection> {
    files
        .iter()
        .filter(|f| selected.contains(&f.file_id))
        .filter_map(|f| f.latest_restorable_version().map(|v| selection_for(f, v)))
        .collect()
}

/// A folder level of backup `config_id`; `path` names the opened sub-folders.
#[component]
pub fn FolderScreen(config_id: Uuid, path: Vec<String>) -> impl IntoView {
    let (Some(store), Some(nav), Some((session, _))) = (
        FilesStore::from_context(),
        use_context::<MobileNav>(),
        use_context::<SessionSignal>(),
    ) else {
        leptos::logging::error!("FolderScreen: context missing");
        return ().into_any();
    };
    // A restored session can land here directly: make sure the data is there.
    store.ensure_configs();
    store.open(config_id);

    let path = StoredValue::new(path);
    let root_name = Memo::new(move |_| {
        store
            .config(config_id)
            .map(|c| c.display_name)
            .unwrap_or_default()
    });
    let source_directory = Memo::new(move |_| {
        store
            .config(config_id)
            .map(|c| c.source_directory)
            .unwrap_or_default()
    });

    let query = RwSignal::new(String::new());
    let type_filter = RwSignal::new(FileTypeGroup::All);
    let show_system = RwSignal::new(false);
    let selecting = RwSignal::new(false);
    let selected: RwSignal<BTreeSet<Uuid>> = RwSignal::new(BTreeSet::new());
    let menu_open = RwSignal::new(false);
    let confirm_bin = RwSignal::new(false);
    let bulk_pending = RwSignal::new(false);
    // The file whose versions sheet is open (17), and the selection the
    // restore sheet (18) is open for. One sheet at a time.
    let detail_file = RwSignal::new(None::<Uuid>);
    let restore_with = RwSignal::new(None::<Vec<RestoreSelection>>);
    // Original location is only offered for this phone's own folders (ON-17).
    let is_current_device = Memo::new(move |_| {
        let me = session.with(|s| s.physical_device_id.clone());
        store
            .config(config_id)
            .and_then(|c| c.physical_device_id)
            .is_some_and(|id| id == me)
    });
    let bulk_restorable = move || {
        selected.with_untracked(|sel| {
            store
                .files
                .with_untracked(|files| bulk_selections(files, sel))
        })
    };
    let restorable_count = Memo::new(move |_| {
        selected.with(|sel| store.files.with(|files| bulk_selections(files, sel).len()))
    });

    // The rows: one level of the (filtered) tree, or flat search results.
    let rows = Memo::new(move |_| {
        let q = query.get();
        let group = type_filter.get();
        let system = show_system.get();
        let source = source_directory.get();
        store.files.with(|files| {
            let searching = !q.trim().is_empty();
            if searching {
                let entries = filter_files(files, q.trim(), group, system)
                    .into_iter()
                    .map(|file| FolderEntry::File {
                        name: file_name(&file.path).to_string(),
                        file,
                    })
                    .collect();
                return Rows {
                    entries: Arc::new(entries),
                    searching: true,
                    gone: false,
                };
            }
            let visible = filter_files(files, "", group, system);
            let tree = build_file_tree(&visible, &source);
            path.with_value(|p| match subtree(&tree, p) {
                Some(level) => Rows {
                    entries: Arc::new(folder_entries(level)),
                    searching: false,
                    gone: false,
                },
                None => Rows {
                    entries: Arc::new(Vec::new()),
                    searching: false,
                    gone: !p.is_empty() && !files.is_empty(),
                },
            })
        })
    });

    // Virtual list window: only the rows near the viewport are in the DOM.
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let scroll_top = RwSignal::new(0.0_f64);
    let viewport_height = RwSignal::new(0.0_f64);
    let measure = move || {
        if let Some(el) = list_ref.get_untracked() {
            scroll_top.set(f64::from(el.scroll_top()));
            viewport_height.set(f64::from(el.client_height()));
        }
    };
    Effect::new(move |_| {
        // Measure once the list is mounted (and again when it is re-created).
        if list_ref.get().is_some() {
            measure();
        }
    });
    let window = Memo::new(move |_| {
        visible_range(
            scroll_top.get(),
            viewport_height.get(),
            rows.with(|r| r.entries.len()),
        )
    });

    let leave_selection = move || {
        selecting.set(false);
        selected.set(BTreeSet::new());
    };
    let toggle = move |id: Uuid| {
        selected.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
    };
    let open_folder = move |name: String| {
        let mut next = path.get_value();
        next.push(name);
        nav.push(Route::Folder {
            config_id,
            path: next,
        });
    };

    let move_selected_to_bin = Callback::new(move |()| {
        let ids = selected.get_untracked();
        let targets: Vec<(Uuid, Vec<u8>)> = store.files.with_untracked(|files| {
            files
                .iter()
                .filter(|f| ids.contains(&f.file_id))
                .map(|f| (f.file_id, f.blind_index.clone()))
                .collect()
        });
        if targets.is_empty() {
            confirm_bin.set(false);
            return;
        }
        bulk_pending.set(true);
        spawn_local(async move {
            let moved = move_files_to_bin(config_id, targets, store.files, store.bin_files).await;
            // Failures stay selected, so the user can try them again.
            let _ = selected.try_update(|s| s.retain(|id| !moved.contains(id)));
            let _ = bulk_pending.try_set(false);
            let _ = confirm_bin.try_set(false);
            if selected.try_with_untracked(BTreeSet::is_empty) == Some(true) {
                let _ = selecting.try_set(false);
            }
        });
    });

    let title = move || {
        if selecting.get() {
            selected_label(selected.with(BTreeSet::len))
        } else {
            path.with_value(|p| folder_title(&root_name.get(), p))
        }
    };

    let row_view = move |index: usize, entry: FolderEntry, searching: bool| {
        let top = format!("{}px", index as f64 * FILE_ROW_HEIGHT_PX);
        match entry {
            FolderEntry::Folder { name, file_count } => {
                let detail = folder_row_detail(file_count);
                let open_name = name.clone();
                view! {
                    <button
                        type="button"
                        class="mob-row mob-row-tall mob-vrow"
                        style:top=top
                        data-testid="mobile-folder-entry"
                        on:click=move |_| open_folder(open_name.clone())
                    >
                        <span class="mob-row-text">
                            <span class="mob-row-label">{name}</span>
                            <span class="mob-row-detail">{detail}</span>
                        </span>
                        <span class="mob-row-chevron" aria-hidden="true">"›"</span>
                    </button>
                }
                .into_any()
            }
            FolderEntry::File { name, file } => {
                let detail = if searching {
                    search_row_detail(
                        &file,
                        &root_name.get_untracked(),
                        &source_directory.get_untracked(),
                    )
                } else {
                    file_row_detail(&file)
                };
                let id = file.file_id;
                let checked = move || selected.with(|s| s.contains(&id));
                view! {
                    <button
                        type="button"
                        class="mob-row mob-row-tall mob-vrow"
                        style:top=top
                        role=move || selecting.get().then_some("checkbox")
                        aria-checked=move || selecting.get().then(|| checked().to_string())
                        data-testid="mobile-file-entry"
                        on:click=move |_| {
                            if selecting.get_untracked() {
                                toggle(id);
                            } else {
                                detail_file.set(Some(id));
                            }
                        }
                    >
                        {move || selecting.get().then(|| view! {
                            <span class="mob-check-box" aria-hidden="true">
                                {move || if checked() { "✓" } else { "" }}
                            </span>
                        })}
                        <span class="mob-row-text">
                            <span class="mob-row-label">{name}</span>
                            <span class="mob-row-detail">{detail}</span>
                        </span>
                    </button>
                }
                .into_any()
            }
        }
    };

    let body = move || {
        if let Some(message) = store.files_load.with(|l| l.error().map(str::to_string)) {
            return view! {
                <div class="mob-content">
                    <FlowError message=message on_retry=Callback::new(move |()| store.reload(config_id)) />
                    <button type="button" class="mob-btn mob-btn-link" on:click=move |_| history::back()>
                        {FILES_BACK_TO_BACKUPS}
                    </button>
                </div>
            }
            .into_any();
        }
        if store.files_load.with(LoadState::is_loading) {
            return view! {
                <div class="mob-content">
                    <div class="mob-skeleton-card" aria-busy="true" data-testid="mobile-folder-loading">
                        <span class="mob-skeleton-line"></span>
                        <span class="mob-skeleton-line mob-skeleton-short"></span>
                    </div>
                </div>
            }
            .into_any();
        }
        let current = rows.get();
        if current.entries.is_empty() {
            let q = query.get();
            return if current.searching {
                view! {
                    <div class="mob-content">
                        <p class="mob-empty-detail" data-testid="mobile-folder-no-match">{no_match_message(&q)}</p>
                        <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| query.set(String::new())>
                            {FOLDER_CLEAR_SEARCH}
                        </button>
                    </div>
                }
                .into_any()
            } else if current.gone {
                view! {
                    <div class="mob-content">
                        <p class="mob-empty-detail">{FOLDER_GONE}</p>
                    </div>
                }
                .into_any()
            } else {
                view! {
                    <div class="mob-content" data-testid="mobile-folder-empty">
                        <p class="mob-card-title">{FOLDER_EMPTY}</p>
                        <p class="mob-empty-detail">{FOLDER_EMPTY_DETAIL}</p>
                    </div>
                }
                .into_any()
            };
        }
        view! {
            <div
                class="mob-vlist"
                node_ref=list_ref
                data-testid="mobile-folder-list"
                on:scroll=move |_| measure()
            >
                <div
                    class="mob-vlist-inner"
                    style:height=move || format!("{}px", rows.with(|r| r.entries.len()) as f64 * FILE_ROW_HEIGHT_PX)
                >
                    {move || {
                        let range = window.get();
                        rows.with(|r| {
                            let searching = r.searching;
                            r.entries
                                .get(range.clone())
                                .unwrap_or_default()
                                .iter()
                                .cloned()
                                .zip(range)
                                .map(|(entry, i)| row_view(i, entry, searching))
                                .collect_view()
                        })
                    }}
                </div>
            </div>
        }
        .into_any()
    };

    let footer = move || {
        let loaded = store.files.with(Vec::len);
        let label = list_count_label(
            loaded,
            store.total_files.get(),
            store.fetching.get() || store.page_error.with(Option::is_some),
            store.fetching.get(),
        );
        view! {
            <div class="mob-folder-footer">
                <p class="mob-footnote" data-testid="mobile-folder-count">{label}</p>
                {move || store.page_error.get().map(|e| view! {
                    <div class="mob-status mob-status-error" role="alert">
                        <p>{e}</p>
                        <button type="button" class="mob-btn mob-btn-secondary" on:click=move |_| store.retry_rest()>
                            {RETRY_LABEL}
                        </button>
                    </div>
                })}
            </div>
        }
    };

    let bulk_bar = move || {
        selecting.get().then(|| {
            let none = move || selected.with(BTreeSet::is_empty) || bulk_pending.get();
            view! {
                <div class="mob-bulk-bar" data-testid="mobile-bulk-bar">
                    <button
                        type="button"
                        class="mob-btn mob-btn-primary"
                        disabled=move || restorable_count.get() == 0 || bulk_pending.get()
                        data-testid="mobile-bulk-restore"
                        on:click=move |_| restore_with.set(Some(bulk_restorable()))
                    >
                        {BULK_RESTORE}
                    </button>
                    <button
                        type="button"
                        class="mob-btn mob-btn-secondary"
                        disabled=none
                        data-testid="mobile-bulk-bin"
                        on:click=move |_| confirm_bin.set(true)
                    >
                        {BULK_MOVE_TO_BIN}
                    </button>
                </div>
            }
        })
    };

    let retention = use_context::<BinRetentionDays>();

    view! {
        <section class="mob-screen mob-screen-fixed" data-testid="mobile-folder">
            <ScreenHeader title=title can_go_back=true>
                {move || if selecting.get() {
                    view! {
                        <button type="button" class="mob-btn mob-btn-link" on:click=move |_| leave_selection()>
                            {CANCEL_LABEL}
                        </button>
                    }
                    .into_any()
                } else {
                    view! {
                        <button
                            type="button"
                            class="mob-btn mob-btn-link"
                            data-testid="mobile-folder-select"
                            on:click=move |_| selecting.set(true)
                        >
                            {FOLDER_SELECT}
                        </button>
                        <button
                            type="button"
                            class="mob-icon-btn"
                            aria-label=FOLDER_MENU_LABEL
                            data-testid="mobile-folder-menu"
                            on:click=move |_| menu_open.set(true)
                        >
                            <span aria-hidden="true">"⋯"</span>
                        </button>
                    }
                    .into_any()
                }}
            </ScreenHeader>
            <div class="mob-folder-tools">
                <p class="mob-breadcrumb">{move || path.with_value(|p| breadcrumb(&root_name.get(), p))}</p>
                <input
                    type="search"
                    class="mob-search"
                    placeholder=FILES_SEARCH_PLACEHOLDER
                    aria-label=FILES_SEARCH_PLACEHOLDER
                    data-testid="mobile-folder-search"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                />
                <div class="mob-chips" role="group" aria-label=FILE_TYPE_CHIPS_LABEL>
                    {FILE_TYPE_CHIPS
                        .iter()
                        .map(|(label, group)| {
                            let group = *group;
                            view! {
                                <button
                                    type="button"
                                    class="mob-chip"
                                    aria-pressed=move || (type_filter.get() == group).to_string()
                                    on:click=move |_| type_filter.set(group)
                                >
                                    {*label}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            </div>
            {body}
            {footer}
            {bulk_bar}
            {move || menu_open.get().then(|| {
                let close = Callback::new(move |()| menu_open.set(false));
                view! {
                    <PhoneSheet title=FOLDER_MENU_LABEL on_close=close>
                        <div class="mob-list">
                            <button
                                type="button"
                                class="mob-row"
                                on:click=move |_| {
                                    show_system.update(|s| *s = !*s);
                                    menu_open.set(false);
                                }
                            >
                                {move || if show_system.get() { FOLDER_HIDE_SYSTEM } else { FOLDER_SHOW_SYSTEM }}
                            </button>
                            <button
                                type="button"
                                class="mob-row"
                                on:click=move |_| {
                                    selected.set(rows.with_untracked(|r| file_ids(&r.entries)));
                                    selecting.set(true);
                                    menu_open.set(false);
                                }
                            >
                                {FOLDER_SELECT_ALL}
                            </button>
                            <button
                                type="button"
                                class="mob-row"
                                data-testid="mobile-folder-open-bin"
                                on:click=move |_| {
                                    menu_open.set(false);
                                    nav.push(Route::Bin(config_id));
                                }
                            >
                                {BIN_TITLE}
                            </button>
                        </div>
                    </PhoneSheet>
                }
            })}
            {move || confirm_bin.get().then(|| {
                let days = retention.and_then(|d| d.0.get_untracked());
                view! {
                    <PhoneConfirmSheet
                        title=BULK_BIN_CONFIRM_TITLE
                        body=bulk_bin_confirm_message(selected.with_untracked(BTreeSet::len), days)
                        confirm_label=BULK_MOVE_TO_BIN
                        destructive=true
                        busy=bulk_pending
                        on_confirm=move_selected_to_bin
                        on_cancel=Callback::new(move |()| confirm_bin.set(false))
                    />
                }
            })}
            {move || detail_file.get().map(|file_id| view! {
                <VersionsSheet
                    config_id=config_id
                    file_id=file_id
                    root_name=root_name.get_untracked()
                    source_directory=source_directory.get_untracked()
                    on_close=Callback::new(move |()| detail_file.set(None))
                    on_restore=Callback::new(move |selection: RestoreSelection| {
                        detail_file.set(None);
                        restore_with.set(Some(vec![selection]));
                    })
                />
            })}
            {move || restore_with.get().map(|selections| view! {
                <RestoreSheet
                    config_id=config_id
                    selections=selections
                    is_current_device=is_current_device.get_untracked()
                    source_directory=source_directory.get_untracked()
                    on_close=Callback::new(move |()| restore_with.set(None))
                />
            })}
        </section>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Select all picks the files of the level only; folders have no checkbox.
    #[test]
    fn select_all_takes_files_not_folders() {
        let file = api_types::remote_file_version::BackedUpFile {
            file_id: Uuid::now_v7(),
            encrypted_name: Vec::new(),
            name_nonce: Vec::new(),
            blind_index: Vec::new(),
            path: "/a/x.txt".into(),
            size: 1,
            file_updated_at: chrono::Utc::now(),
            versions: Vec::new(),
        };
        let id = file.file_id;
        let entries = vec![
            FolderEntry::Folder {
                name: "Sub".into(),
                file_count: 4,
            },
            FolderEntry::File {
                name: "x.txt".into(),
                file,
            },
        ];
        assert_eq!(file_ids(&entries), BTreeSet::from([id]));
    }

    /// Bulk Restore takes the newest restorable version of each selected
    /// file, skips unselected files and leaves out a file whose only
    /// version is still uploading (nothing to restore yet).
    #[test]
    fn bulk_restore_takes_newest_restorable_versions_of_selected_files() {
        use api_types::remote_file_version::{FileVersionStatus, FileVersionSummary};
        let version = |n: u32, status: FileVersionStatus| FileVersionSummary {
            version_id: Uuid::now_v7(),
            version: n,
            size: i64::from(n) * 10,
            status,
            created_at: chrono::Utc::now(),
        };
        let file = |path: &str, versions: Vec<FileVersionSummary>| BackedUpFile {
            file_id: Uuid::now_v7(),
            encrypted_name: Vec::new(),
            name_nonce: Vec::new(),
            blind_index: Vec::new(),
            path: path.into(),
            size: 1,
            file_updated_at: chrono::Utc::now(),
            versions,
        };
        let a = file(
            "/a.txt",
            vec![
                version(1, FileVersionStatus::UploadCompleted),
                version(2, FileVersionStatus::VerifiedOnRemoteStorage),
                version(3, FileVersionStatus::Uploading),
            ],
        );
        let uploading = file("/b.txt", vec![version(1, FileVersionStatus::Uploading)]);
        let unselected = file(
            "/c.txt",
            vec![version(1, FileVersionStatus::UploadCompleted)],
        );
        let selected = BTreeSet::from([a.file_id, uploading.file_id]);
        let picked = bulk_selections(&[a, uploading, unselected], &selected);
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].file_path, "/a.txt");
        assert_eq!(picked[0].version, 2);
        assert_eq!(picked[0].size, 20);
    }
}
