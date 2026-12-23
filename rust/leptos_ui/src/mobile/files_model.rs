//! Pure view model of the phone file browser (wireframes 15, 16 and 21).
//!
//! The folder tree itself is the desktop's ([`build_file_tree`] in
//! `file_browser_model`); this module only adds what the phone needs on top of
//! it: the window of rows a virtual list renders, the entries of one folder
//! level, and the row texts. Everything here is plain data in and out, so the
//! host unit tests cover it without a browser.
//!
//! [`build_file_tree`]: crate::components::main_layout::file_browser_model::build_file_tree

use std::collections::BTreeMap;
use std::ops::Range;

use api_types::backup_config::DecryptedBackupConfigWithRemoteStorage;
use api_types::remote_file_version::BackedUpFile;

use crate::components::main_layout::file_browser_model::{FileTreeNode, format_size};
use crate::mobile::copy::count_text_usize;

/// Height of one row of the virtual file list, in CSS pixels. Must match
/// `--mob-row-tall-h` in `shared_ui/mobile.css` (a test checks it): the list
/// places rows by multiplying their index by this value.
pub const FILE_ROW_HEIGHT_PX: f64 = 56.0;

/// Rows rendered above and below the visible ones, so a fast flick does not
/// show blank space before the next frame renders.
pub const OVERSCAN_ROWS: usize = 8;

/// Page size used to load a folder's files. The phone always loads every page
/// (like the desktop's folder view), because the tree and the search need the
/// whole list.
pub const FILES_PAGE_SIZE: i64 = 200;

/// The rows a virtual list must render: those inside the viewport, plus
/// [`OVERSCAN_ROWS`] on each side, clamped to `0..total`.
///
/// `scroll_top` and `viewport_height` are the scroll container's `scrollTop`
/// and `clientHeight`. A viewport not measured yet (height 0) still renders one
/// screenful of rows, so the first frame is never empty.
pub fn visible_range(scroll_top: f64, viewport_height: f64, total: usize) -> Range<usize> {
    if total == 0 {
        return 0..0;
    }
    let height = if viewport_height > 0.0 {
        viewport_height
    } else {
        FILE_ROW_HEIGHT_PX * 12.0
    };
    let first = (scroll_top.max(0.0) / FILE_ROW_HEIGHT_PX).floor() as usize;
    let shown = (height / FILE_ROW_HEIGHT_PX).ceil() as usize + 1;
    let start = first.saturating_sub(OVERSCAN_ROWS).min(total);
    let end = first
        .saturating_add(shown)
        .saturating_add(OVERSCAN_ROWS)
        .min(total);
    start..end
}

/// One row of a folder level: a sub-folder (with how many files it holds,
/// at any depth) or a file.
#[derive(Debug, Clone)]
pub enum FolderEntry {
    /// A sub-folder; tapping it opens the next level.
    Folder { name: String, file_count: usize },
    /// A backed-up file; tapping it opens its versions.
    File { name: String, file: BackedUpFile },
}

impl FolderEntry {
    /// The name shown on the row.
    pub fn name(&self) -> &str {
        match self {
            FolderEntry::Folder { name, .. } | FolderEntry::File { name, .. } => name,
        }
    }
}

/// The children of the folder at `path` (names from the root of the backup),
/// or `None` when that folder is not in the tree (for example after its last
/// file moved to the Bin).
pub(crate) fn subtree<'a>(
    root: &'a BTreeMap<String, FileTreeNode>,
    path: &[String],
) -> Option<&'a BTreeMap<String, FileTreeNode>> {
    let mut level = root;
    for part in path {
        match level.get(part) {
            Some(FileTreeNode::Directory { children, .. }) => level = children,
            _ => return None,
        }
    }
    Some(level)
}

/// How many files `node` holds, at any depth.
fn count_files(node: &FileTreeNode) -> usize {
    match node {
        FileTreeNode::File { .. } => 1,
        FileTreeNode::Directory { children, .. } => children.values().map(count_files).sum(),
    }
}

/// The rows of one folder level: folders first, then files, each in name
/// order (the tree is a `BTreeMap`, so its order is already by name), the same
/// order as the desktop folder view.
pub(crate) fn folder_entries(level: &BTreeMap<String, FileTreeNode>) -> Vec<FolderEntry> {
    let mut folders = Vec::new();
    let mut files = Vec::new();
    for node in level.values() {
        match node {
            FileTreeNode::Directory { name, .. } => folders.push(FolderEntry::Folder {
                name: name.clone(),
                file_count: count_files(node),
            }),
            FileTreeNode::File { name, file } => files.push(FolderEntry::File {
                name: name.clone(),
                file: file.clone(),
            }),
        }
    }
    folders.extend(files);
    folders
}

/// The breadcrumb above a folder level ("Documents › Scans"): the backup's
/// name followed by the opened sub-folders.
pub fn breadcrumb(root_name: &str, path: &[String]) -> String {
    std::iter::once(root_name)
        .chain(path.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" › ")
}

/// Title of a folder screen: the opened sub-folder, or the backup's name at
/// its root.
pub fn folder_title(root_name: &str, path: &[String]) -> String {
    path.last()
        .map_or_else(|| root_name.to_string(), Clone::clone)
}

/// Second line of a folder row (wireframe 16): "Folder · 31 files".
pub fn folder_row_detail(file_count: usize) -> String {
    format!("Folder · {}", count_text_usize(file_count, "file", "files"))
}

/// "1 version" / "3 versions".
fn versions_word(n: usize) -> String {
    count_text_usize(n, "version", "versions")
}

/// Second line of a file row (wireframe 16): size, number of versions and the
/// day the file last changed, e.g. "1.2 MB · 3 versions · 12 Dec".
pub fn file_row_detail(file: &BackedUpFile) -> String {
    format!(
        "{} · {} · {}",
        format_size(file.size),
        versions_word(file.versions.len()),
        file.file_updated_at.format("%-d %b")
    )
}

/// The folder a file sits in, relative to the backup's root ("" at the root).
pub fn parent_folder<'a>(path: &'a str, source_directory: &str) -> &'a str {
    let relative = path
        .strip_prefix(source_directory)
        .unwrap_or(path)
        .trim_start_matches('/');
    relative.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Second line of a search result: where the file is and its size, since a
/// result can come from any depth ("Documents/Scans · 1.2 MB").
pub fn search_row_detail(file: &BackedUpFile, root_name: &str, source_directory: &str) -> String {
    let parent = parent_folder(&file.path, source_directory);
    let place = if parent.is_empty() { root_name } else { parent };
    format!("{place} · {}", format_size(file.size))
}

/// The file's own name: the last part of its path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Short form of a backed-up folder's path for the folder list: its last two
/// parts ("…/Documents/Scans"), or the whole path when it is that short.
pub fn short_source_path(source_directory: &str) -> String {
    let trimmed = source_directory.trim_end_matches(['/', '\\']);
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.len() <= 2 {
        return trimmed.to_string();
    }
    format!("…/{}", parts[parts.len() - 2..].join("/"))
}

/// Folder list order (wireframe 15): this phone's folders first, then the
/// other devices' folders, each group in the server's order.
pub fn order_folders(
    configs: &[DecryptedBackupConfigWithRemoteStorage],
    physical_device_id: &str,
) -> Vec<DecryptedBackupConfigWithRemoteStorage> {
    let is_current = |c: &DecryptedBackupConfigWithRemoteStorage| {
        c.physical_device_id.as_deref() == Some(physical_device_id)
    };
    let mut ordered: Vec<_> = configs.iter().filter(|c| is_current(c)).cloned().collect();
    ordered.extend(configs.iter().filter(|c| !is_current(c)).cloned());
    ordered
}

/// The selection bar's count ("2 selected").
pub fn selected_label(n: usize) -> String {
    format!("{n} selected")
}

/// Shown when a search finds nothing (wireframe 16).
pub fn no_match_message(query: &str) -> String {
    format!("No files matching \"{}\"", query.trim())
}

#[cfg(test)]
mod tests {
    use api_types::common::{Base64EncryptedData, EncryptionAlgorithm};
    use api_types::remote_file_version::{FileVersionStatus, FileVersionSummary};
    use api_types::remote_storage::RemoteStorageType;
    use chrono::{TimeZone, Utc};
    use uuid::Uuid;

    use super::*;
    use crate::components::main_layout::file_browser_model::build_file_tree;

    /// A backed-up file at `path` with `versions` restorable versions.
    fn file(path: &str, size: i64, versions: u32) -> BackedUpFile {
        BackedUpFile {
            file_id: Uuid::now_v7(),
            encrypted_name: Vec::new(),
            name_nonce: Vec::new(),
            blind_index: Vec::new(),
            path: path.to_string(),
            size,
            file_updated_at: Utc
                .with_ymd_and_hms(2026, 12, 12, 9, 0, 0)
                .single()
                .expect("valid date"),
            versions: (1..=versions)
                .map(|v| FileVersionSummary {
                    version_id: Uuid::now_v7(),
                    version: v,
                    size,
                    status: FileVersionStatus::UploadCompleted,
                    created_at: Utc::now(),
                })
                .collect(),
        }
    }

    /// A backup folder owned by the device with `physical_id`.
    fn config(name: &str, physical_id: Option<&str>) -> DecryptedBackupConfigWithRemoteStorage {
        DecryptedBackupConfigWithRemoteStorage {
            storage_id: Uuid::now_v7(),
            source_directory: format!("/data/{name}"),
            config_id: Uuid::now_v7(),
            display_name: name.to_string(),
            storage_type: RemoteStorageType::Aws,
            config: Base64EncryptedData {
                nonce: String::new(),
                ciphertext: String::new(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            local_device_id: None,
            physical_device_id: physical_id.map(str::to_string),
            is_active: true,
            cleanup_type: Default::default(),
            exclusion_config: Default::default(),
        }
    }

    /// The row height constant is the one the stylesheet gives the rows; if
    /// they drift apart, rows would overlap or leave gaps while scrolling.
    #[test]
    fn row_height_matches_the_stylesheet() {
        let css = include_str!("../../../shared_ui/mobile.css");
        assert!(css.contains(&format!(
            "--mob-row-tall-h: {}px;",
            FILE_ROW_HEIGHT_PX as u32
        )));
    }

    /// At the top of a long list only the first screenful plus the overscan
    /// below it is rendered, not all 10,000 rows.
    #[test]
    fn visible_range_at_top_renders_one_screen_plus_overscan() {
        let range = visible_range(0.0, 560.0, 10_000);
        assert_eq!(range.start, 0);
        assert_eq!(range.end, 10 + 1 + OVERSCAN_ROWS);
    }

    /// Scrolled into the middle, the window starts `OVERSCAN_ROWS` above the
    /// first visible row.
    #[test]
    fn visible_range_in_the_middle_keeps_overscan_on_both_sides() {
        let range = visible_range(56.0 * 100.0, 560.0, 10_000);
        assert_eq!(range.start, 100 - OVERSCAN_ROWS);
        assert_eq!(range.end, 100 + 11 + OVERSCAN_ROWS);
    }

    /// The window never runs past the end, and an empty list renders nothing.
    #[test]
    fn visible_range_is_clamped_to_the_list() {
        assert_eq!(visible_range(56.0 * 95.0, 560.0, 100).end, 100);
        assert_eq!(visible_range(0.0, 560.0, 0), 0..0);
        // A scroll position past the end (list shrank) gives an empty window
        // inside the list, never an out-of-bounds one.
        let r = visible_range(56.0 * 500.0, 560.0, 20);
        assert!(r.start <= r.end && r.end <= 20);
    }

    /// Before the viewport is measured (height 0) a screenful still renders.
    #[test]
    fn visible_range_unmeasured_viewport_still_renders_rows() {
        assert!(visible_range(0.0, 0.0, 50).len() > 10);
    }

    /// A level lists folders before files, each by name, and counts files at
    /// any depth inside a folder.
    #[test]
    fn folder_entries_put_folders_first_with_deep_counts() {
        let files = vec![
            file("/data/Docs/b.txt", 1, 1),
            file("/data/Docs/Scans/x.pdf", 1, 1),
            file("/data/Docs/Scans/deep/y.pdf", 1, 1),
            file("/data/Docs/a.txt", 1, 1),
            file("/data/Docs/Archive/z.zip", 1, 1),
        ];
        let tree = build_file_tree(&files, "/data/Docs");
        let entries = folder_entries(&tree);
        let names: Vec<&str> = entries.iter().map(FolderEntry::name).collect();
        assert_eq!(names, ["Archive", "Scans", "a.txt", "b.txt"]);
        match &entries[1] {
            FolderEntry::Folder { file_count, .. } => assert_eq!(*file_count, 2),
            other => panic!("expected a folder, got {other:?}"),
        }
    }

    /// Walking a path reaches the sub-folder; a path through a file or a
    /// missing folder gives `None` (the screen then shows its empty state).
    #[test]
    fn subtree_follows_folders_only() {
        let files = vec![file("/r/A/B/c.txt", 1, 1), file("/r/A/d.txt", 1, 1)];
        let tree = build_file_tree(&files, "/r");
        let path = vec!["A".to_string(), "B".to_string()];
        let level = subtree(&tree, &path).expect("A/B exists");
        assert!(level.contains_key("c.txt"));
        assert!(subtree(&tree, &["A".into(), "d.txt".into()]).is_none());
        assert!(subtree(&tree, &["Missing".into()]).is_none());
        assert!(subtree(&tree, &[]).is_some());
    }

    /// The breadcrumb starts at the backup's name; the title is the deepest
    /// opened folder.
    #[test]
    fn breadcrumb_and_title_follow_the_path() {
        let path = vec!["Scans".to_string(), "2026".to_string()];
        assert_eq!(breadcrumb("Documents", &path), "Documents › Scans › 2026");
        assert_eq!(breadcrumb("Documents", &[]), "Documents");
        assert_eq!(folder_title("Documents", &path), "2026");
        assert_eq!(folder_title("Documents", &[]), "Documents");
    }

    /// Row texts follow wireframe 16.
    #[test]
    fn row_details_read_like_the_wireframe() {
        assert_eq!(folder_row_detail(31), "Folder · 31 files");
        assert_eq!(folder_row_detail(1), "Folder · 1 file");
        let f = file("/data/Docs/a.txt", 1_200_000, 3);
        let detail = file_row_detail(&f);
        assert!(detail.ends_with(" · 3 versions · 12 Dec"), "{detail}");
        assert_eq!(
            file_row_detail(&file("/x", 10, 1)).split(" · ").nth(1),
            Some("1 version")
        );
    }

    /// Search results say which folder a file is in, or the backup's name for
    /// files at its root.
    #[test]
    fn search_detail_names_the_parent_folder() {
        let deep = file("/data/Docs/Scans/2026/x.pdf", 10, 1);
        assert!(search_row_detail(&deep, "Docs", "/data/Docs").starts_with("Scans/2026 · "));
        let top = file("/data/Docs/x.pdf", 10, 1);
        assert!(search_row_detail(&top, "Docs", "/data/Docs").starts_with("Docs · "));
        assert_eq!(file_name("/data/Docs/x.pdf"), "x.pdf");
    }

    /// Long folder paths are cut to their last two parts; short ones and
    /// Windows paths are handled too.
    #[test]
    fn short_source_path_keeps_the_last_two_parts() {
        assert_eq!(
            short_source_path("/storage/emulated/0/DCIM/Camera"),
            "…/DCIM/Camera"
        );
        assert_eq!(short_source_path("/Docs"), "/Docs");
        assert_eq!(
            short_source_path("C:\\Users\\me\\Pictures\\"),
            "…/me/Pictures"
        );
    }

    /// This phone's folders come first; the others keep their order.
    #[test]
    fn this_devices_folders_come_first() {
        let configs = vec![
            config("laptop-a", Some("laptop")),
            config("phone-a", Some("phone")),
            config("unknown", None),
            config("phone-b", Some("phone")),
        ];
        let names: Vec<String> = order_folders(&configs, "phone")
            .into_iter()
            .map(|c| c.display_name)
            .collect();
        assert_eq!(names, ["phone-a", "phone-b", "laptop-a", "unknown"]);
    }

    /// Selection and no-match texts.
    #[test]
    fn selection_and_no_match_texts() {
        assert_eq!(selected_label(2), "2 selected");
        assert_eq!(no_match_message(" zzz "), "No files matching \"zzz\"");
    }
}
