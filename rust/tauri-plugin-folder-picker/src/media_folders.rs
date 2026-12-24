//! Finding the phone's photo and video folders for the "Photos & videos"
//! preset (Android).
//!
//! The Kotlin code only reports where shared storage lives
//! ([`MediaRoots`]: the primary root, Downloads and any mounted SD card or
//! USB drive). Which folders are offered, and how big they are, is decided
//! here so the rules are unit tested on the host:
//!
//! - `<primary>/DCIM` (camera), `<primary>/Pictures` and `<primary>/Movies`,
//!   each only when it exists and can be listed;
//! - `DCIM` on each removable volume (`/storage/<volume id>/DCIM`), when it
//!   exists. Volume paths that do not look like a removable volume are
//!   ignored rather than trusted.
//!
//! Sizes come from a capped walk of the folder ([`measure_folder`]), so a
//! folder with a very large number of files does not hold the sheet up. A
//! capped result is a lower bound and says so (`capped`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::tree_path::{validate_folder_path, StorageRoots};

/// How many directory entries [`measure_folder`] looks at before it stops
/// and reports a lower bound. Enough for most phones' camera folders while
/// keeping the scan to well under a second on typical flash storage.
pub const MEASURE_ENTRY_CAP: u64 = 20_000;

/// Where this phone's shared storage lives, as the native `mediaRoots`
/// command reports it: the same primary and Downloads roots the folder
/// picker sends, plus the mount paths of removable volumes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaRoots {
    /// Primary shared storage and Downloads.
    #[serde(flatten)]
    pub roots: StorageRoots,
    /// Mounted SD cards and USB drives (`/storage/<volume id>`). Missing on
    /// the wire means none.
    #[serde(default)]
    pub removable_roots: Vec<String>,
}

/// Which preset folder this is. The wire form is snake_case (`"camera"`,
/// `"pictures"`, `"movies"`, `"sd_card_camera"`), mirrored in the UI.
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

/// A folder the preset could offer, before checking that it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFolderCandidate {
    /// Which preset folder this is.
    pub kind: MediaFolderKind,
    /// Absolute path.
    pub path: String,
}

/// What a capped walk of a folder found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FolderSize {
    /// Regular files counted (hidden entries are skipped).
    pub files: u64,
    /// Total size of the counted files, in bytes.
    pub bytes: u64,
    /// True when the walk stopped at the entry cap, so `files` and `bytes`
    /// are lower bounds.
    pub capped: bool,
}

/// A preset folder that exists on this phone, with its measured size. This
/// is the reply of the app's `list_photo_folders` command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFolder {
    /// Which preset folder this is.
    pub kind: MediaFolderKind,
    /// Absolute path, ready to be a backup folder.
    pub path: String,
    /// Files and bytes found (possibly capped).
    pub size: FolderSize,
}

/// The folders the preset would offer for `roots`, in display order
/// (camera, pictures, movies, then each SD card's camera folder). Pure: it
/// does not touch the filesystem. Removable roots that are not a plain
/// `/storage/<volume id>` path, or that repeat another root, are dropped.
pub fn media_folder_candidates(roots: &MediaRoots) -> Vec<MediaFolderCandidate> {
    let primary = roots.roots.primary_root.trim_end_matches('/');
    let mut out = Vec::new();
    if primary.starts_with('/') && primary.len() > 1 {
        for (kind, name) in [
            (MediaFolderKind::Camera, "DCIM"),
            (MediaFolderKind::Pictures, "Pictures"),
            (MediaFolderKind::Movies, "Movies"),
        ] {
            out.push(MediaFolderCandidate {
                kind,
                path: format!("{primary}/{name}"),
            });
        }
    }
    let mut seen: Vec<&str> = Vec::new();
    for root in &roots.removable_roots {
        let root = root.trim_end_matches('/');
        if !is_removable_volume_root(root) || root == primary || seen.contains(&root) {
            continue;
        }
        seen.push(root);
        out.push(MediaFolderCandidate {
            kind: MediaFolderKind::SdCardCamera,
            path: format!("{root}/DCIM"),
        });
    }
    out
}

/// True for `/storage/<volume id>` where the id is one plain path part and
/// not one of Android's non-removable names (`emulated`, `self`).
fn is_removable_volume_root(root: &str) -> bool {
    let Some(id) = root.strip_prefix("/storage/") else {
        return false;
    };
    !id.is_empty() && !id.contains('/') && !matches!(id, "." | ".." | "emulated" | "self")
}

/// The candidates for `roots` that `is_folder` says exist, in the same
/// order. Pure apart from `is_folder`, so tests can decide what exists.
pub fn existing_media_folders(
    roots: &MediaRoots,
    is_folder: impl Fn(&str) -> bool,
) -> Vec<MediaFolderCandidate> {
    media_folder_candidates(roots)
        .into_iter()
        .filter(|c| is_folder(&c.path))
        .collect()
}

/// Counts the regular files under `path` and their total size, looking at
/// no more than `cap` directory entries. Hidden entries (names starting with
/// `.`, such as `.thumbnails`, `.trashed-*` and `.pending-*`) are skipped,
/// matching the preset's default exclusions; symlinks are not followed.
/// Subfolders that cannot be read are skipped: this is an estimate for the
/// sheet, and the backup itself reports any file it cannot read.
///
/// Blocking: it reads the filesystem. Call it off the async runtime.
pub fn measure_folder(path: &Path, cap: u64) -> FolderSize {
    let mut size = FolderSize::default();
    let mut pending = vec![path.to_path_buf()];
    let mut seen_entries: u64 = 0;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if seen_entries >= cap {
                size.capped = true;
                return size;
            }
            seen_entries += 1;
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            // `DirEntry::file_type` does not follow symlinks.
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                size.files += 1;
                size.bytes += entry.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    size
}

/// Finds the preset folders that exist under `roots` and measures each one
/// (at most `cap` entries per folder).
///
/// Blocking: it reads the filesystem. Call it off the async runtime.
pub fn discover_media_folders(roots: &MediaRoots, cap: u64) -> Vec<MediaFolder> {
    existing_media_folders(roots, |p| validate_folder_path(p).is_ok())
        .into_iter()
        .map(|c| MediaFolder {
            size: measure_folder(Path::new(&c.path), cap),
            kind: c.kind,
            path: c.path,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The roots of a typical phone with one SD card.
    fn roots(removable: &[&str]) -> MediaRoots {
        MediaRoots {
            roots: StorageRoots {
                primary_root: "/storage/emulated/0".into(),
                downloads_root: "/storage/emulated/0/Download".into(),
            },
            removable_roots: removable.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// Paths only, for compact assertions.
    fn paths(list: &[MediaFolderCandidate]) -> Vec<&str> {
        list.iter().map(|c| c.path.as_str()).collect()
    }

    /// The native reply decodes with the picker's root names, and a reply
    /// without `removableRoots` (an older plugin build) means no SD card.
    #[test]
    fn media_roots_decode_from_the_native_reply() {
        let full: MediaRoots = serde_json::from_value(serde_json::json!({
            "primaryRoot": "/storage/emulated/0",
            "downloadsRoot": "/storage/emulated/0/Download",
            "removableRoots": ["/storage/1A2B-3C4D"],
        }))
        .expect("decodes");
        assert_eq!(full, roots(&["/storage/1A2B-3C4D"]));

        let bare: MediaRoots = serde_json::from_value(serde_json::json!({
            "primaryRoot": "/storage/emulated/0",
            "downloadsRoot": "/storage/emulated/0/Download",
        }))
        .expect("decodes");
        assert!(bare.removable_roots.is_empty());
    }

    /// Camera, Pictures and Movies under the primary root come first, in
    /// that order, then each SD card's DCIM.
    #[test]
    fn candidates_are_the_three_primary_folders_then_sd_cards() {
        let list = media_folder_candidates(&roots(&["/storage/1A2B-3C4D"]));
        assert_eq!(
            paths(&list),
            [
                "/storage/emulated/0/DCIM",
                "/storage/emulated/0/Pictures",
                "/storage/emulated/0/Movies",
                "/storage/1A2B-3C4D/DCIM",
            ]
        );
        let kinds: Vec<_> = list.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            [
                MediaFolderKind::Camera,
                MediaFolderKind::Pictures,
                MediaFolderKind::Movies,
                MediaFolderKind::SdCardCamera,
            ]
        );
    }

    /// A trailing slash on any root does not produce a double slash.
    #[test]
    fn trailing_slashes_are_ignored() {
        let mut r = roots(&["/storage/1A2B-3C4D/"]);
        r.roots.primary_root = "/storage/emulated/0/".into();
        let list = media_folder_candidates(&r);
        assert_eq!(list[0].path, "/storage/emulated/0/DCIM");
        assert_eq!(list[3].path, "/storage/1A2B-3C4D/DCIM");
    }

    /// Removable roots that are not a plain `/storage/<volume id>` (the
    /// primary storage again, `self`, nested or relative paths, `..`) and
    /// repeats are dropped, so nothing outside a real volume is offered.
    #[test]
    fn odd_removable_roots_are_dropped() {
        let list = media_folder_candidates(&roots(&[
            "/storage/emulated",
            "/storage/emulated/0",
            "/storage/self",
            "/storage/..",
            "/storage/",
            "/mnt/media_rw/1A2B-3C4D",
            "relative/1A2B",
            "/storage/1A2B-3C4D/nested",
            "/storage/1A2B-3C4D",
            "/storage/1A2B-3C4D",
        ]));
        assert_eq!(
            paths(&list[3..]),
            ["/storage/1A2B-3C4D/DCIM"],
            "only the one real SD card, once"
        );
    }

    /// A primary root that is not an absolute path offers no primary
    /// folders (never a relative `DCIM`).
    #[test]
    fn a_bad_primary_root_offers_nothing_under_it() {
        let mut r = roots(&[]);
        r.roots.primary_root = String::new();
        assert!(media_folder_candidates(&r).is_empty());
        r.roots.primary_root = "/".into();
        assert!(media_folder_candidates(&r).is_empty());
    }

    /// Only folders that exist are offered, order kept: a phone with no
    /// Movies folder and no SD card is offered Camera and Pictures.
    #[test]
    fn only_existing_folders_are_offered() {
        let list = existing_media_folders(&roots(&["/storage/1A2B-3C4D"]), |p| {
            matches!(
                p,
                "/storage/emulated/0/DCIM" | "/storage/emulated/0/Pictures"
            )
        });
        assert_eq!(
            paths(&list),
            ["/storage/emulated/0/DCIM", "/storage/emulated/0/Pictures"]
        );
        assert!(existing_media_folders(&roots(&[]), |_| false).is_empty());
    }

    /// The kind's wire form is the snake_case the UI mirrors.
    #[test]
    fn kinds_use_snake_case_on_the_wire() {
        for (kind, wire) in [
            (MediaFolderKind::Camera, "camera"),
            (MediaFolderKind::Pictures, "pictures"),
            (MediaFolderKind::Movies, "movies"),
            (MediaFolderKind::SdCardCamera, "sd_card_camera"),
        ] {
            assert_eq!(serde_json::to_value(kind).expect("encodes"), wire);
        }
    }

    /// The command reply's shape, which the UI decodes with its own copy of
    /// these types.
    #[test]
    fn media_folder_wire_form() {
        let folder = MediaFolder {
            kind: MediaFolderKind::Camera,
            path: "/storage/emulated/0/DCIM".into(),
            size: FolderSize {
                files: 3,
                bytes: 42,
                capped: false,
            },
        };
        assert_eq!(
            serde_json::to_value(&folder).expect("encodes"),
            serde_json::json!({
                "kind": "camera",
                "path": "/storage/emulated/0/DCIM",
                "size": { "files": 3, "bytes": 42, "capped": false },
            })
        );
    }

    /// A fresh, empty temp folder for one test.
    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("folder-picker-media-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    /// Files in nested folders are counted with their sizes; hidden files
    /// and hidden folders (`.thumbnails`, `.trashed-*`) are not.
    #[test]
    fn measure_counts_nested_files_and_skips_hidden_ones() {
        let dir = temp_dir("nested");
        std::fs::create_dir_all(dir.join("Camera/2024")).expect("dirs");
        std::fs::create_dir_all(dir.join(".thumbnails")).expect("dirs");
        std::fs::write(dir.join("Camera/a.jpg"), [0u8; 10]).expect("file");
        std::fs::write(dir.join("Camera/2024/b.mp4"), [0u8; 25]).expect("file");
        std::fs::write(dir.join(".trashed-1-c.jpg"), [0u8; 99]).expect("file");
        std::fs::write(dir.join(".thumbnails/t.jpg"), [0u8; 99]).expect("file");
        std::fs::write(dir.join(".nomedia"), b"").expect("file");

        let size = measure_folder(&dir, MEASURE_ENTRY_CAP);
        assert_eq!(
            size,
            FolderSize {
                files: 2,
                bytes: 35,
                capped: false
            }
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// Past the entry cap the walk stops and says the numbers are a lower
    /// bound; exactly at the cap it is not capped.
    #[test]
    fn measure_stops_at_the_cap() {
        let dir = temp_dir("cap");
        for i in 0..5 {
            std::fs::write(dir.join(format!("{i}.jpg")), [0u8; 1]).expect("file");
        }
        let capped = measure_folder(&dir, 3);
        assert!(capped.capped);
        assert_eq!(capped.files, 3);

        let exact = measure_folder(&dir, 5);
        assert!(!exact.capped);
        assert_eq!(exact.files, 5);
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// A missing folder measures as empty rather than failing.
    #[test]
    fn measure_of_a_missing_folder_is_empty() {
        let size = measure_folder(Path::new("/definitely/not/here/for/this/test"), 10);
        assert_eq!(size, FolderSize::default());
    }

    /// Symlinked folders are not followed, so a link back to a parent does
    /// not loop or double count.
    #[cfg(unix)]
    #[test]
    fn measure_does_not_follow_symlinks() {
        let dir = temp_dir("link");
        std::fs::write(dir.join("a.jpg"), [0u8; 4]).expect("file");
        std::os::unix::fs::symlink(&dir, dir.join("loop")).expect("symlink");
        let size = measure_folder(&dir, MEASURE_ENTRY_CAP);
        assert_eq!(size.files, 1);
        assert!(!size.capped);
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// End to end on a fake primary root: only the folders that exist are
    /// returned, each measured.
    #[test]
    fn discover_returns_existing_folders_with_sizes() {
        let dir = temp_dir("discover");
        std::fs::create_dir_all(dir.join("DCIM/Camera")).expect("dirs");
        std::fs::create_dir_all(dir.join("Movies")).expect("dirs");
        std::fs::write(dir.join("DCIM/Camera/a.jpg"), [0u8; 7]).expect("file");
        let primary = dir.to_str().expect("utf-8 temp path").to_string();
        let r = MediaRoots {
            roots: StorageRoots {
                primary_root: primary.clone(),
                downloads_root: format!("{primary}/Download"),
            },
            removable_roots: vec![],
        };

        let found = discover_media_folders(&r, MEASURE_ENTRY_CAP);
        assert_eq!(found.len(), 2, "no Pictures folder was made");
        assert_eq!(found[0].kind, MediaFolderKind::Camera);
        assert_eq!(found[0].path, format!("{primary}/DCIM"));
        assert_eq!(found[0].size.files, 1);
        assert_eq!(found[0].size.bytes, 7);
        assert_eq!(found[1].kind, MediaFolderKind::Movies);
        assert_eq!(found[1].size, FolderSize::default());
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
