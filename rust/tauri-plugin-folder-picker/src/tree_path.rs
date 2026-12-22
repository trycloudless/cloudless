//! Turning what the native folder picker returns into a real folder path.
//!
//! Android's picker (`ACTION_OPEN_DOCUMENT_TREE`) returns a document tree
//! URI, not a path. The Kotlin code only reads the URI's authority and tree
//! document id (plus the storage roots of this phone) and sends them here, so
//! the mapping rules live in Rust where they are unit tested on the host.
//!
//! Rules, from the most to the least common:
//! - External storage provider, `primary:<relative>` → `<primary root>/<relative>`;
//!   `home:<relative>` → `<primary root>/Documents/<relative>`;
//!   `<volume id>:<relative>` (SD card, USB drive) → `/storage/<volume id>/<relative>`.
//!   A Downloads subfolder picked here keeps its full path
//!   (`primary:Download/Receipts`).
//! - Downloads provider: `downloads` → the Downloads root; `raw:<absolute path>`
//!   → that path, so a picked Downloads subfolder is kept instead of being
//!   widened to the whole Downloads folder. Other ids (`msf:<n>`, plain
//!   numbers) name a MediaStore entry with no path and are refused.
//! - Any other provider (Google Drive, a cloud app, ...) is refused: it has
//!   no path on this phone's storage.
//!
//! Every result also goes through [`validate_folder_path`], so a `content://`
//! string, a relative path or a folder that cannot be read is never handed to
//! the backup engine.

use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

/// Authority of Android's external storage documents provider.
pub const EXTERNAL_STORAGE_AUTHORITY: &str = "com.android.externalstorage.documents";

/// Authority of Android's Downloads documents provider.
pub const DOWNLOADS_AUTHORITY: &str = "com.android.providers.downloads.documents";

/// Why a picked folder cannot be used. The wire form is snake_case
/// (`"denied"`, `"unsupported_provider"`, `"not_a_filesystem_path"`,
/// `"access_not_kept"`), the
/// same strings the native code sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickProblem {
    /// Android "All files access" is off; the picker was not opened.
    Denied,
    /// The folder belongs to a provider with no local path (a cloud app).
    UnsupportedProvider,
    /// The result is not an absolute path to a folder the app can read
    /// (a document URI, a MediaStore id, a missing or unreadable folder).
    NotAFilesystemPath,
    /// iOS could not save a bookmark for the folder, so access would be
    /// lost at the next launch; the pick is refused.
    AccessNotKept,
}

/// Where this phone's shared storage lives, as Android reports it
/// (`Environment.getExternalStorageDirectory()` and the public Downloads
/// directory). Sent by the native code with every pick so nothing is guessed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageRoots {
    /// Usually `/storage/emulated/0`.
    pub primary_root: String,
    /// Usually `/storage/emulated/0/Download`.
    pub downloads_root: String,
}

/// Maps an Android tree document (provider authority and tree document id)
/// to a filesystem path. Does not touch the filesystem; the caller validates
/// the result with [`validate_folder_path`].
pub fn resolve_tree_document(
    authority: &str,
    document_id: &str,
    roots: &StorageRoots,
) -> Result<String, PickProblem> {
    match authority {
        EXTERNAL_STORAGE_AUTHORITY => resolve_external_storage(document_id, roots),
        DOWNLOADS_AUTHORITY => resolve_downloads(document_id, roots),
        _ => Err(PickProblem::UnsupportedProvider),
    }
}

/// `primary:<relative>` or `<volume>:<relative>` from the external storage
/// provider. The volume id must be a single path part (no `/`), so it cannot
/// point outside `/storage`.
fn resolve_external_storage(
    document_id: &str,
    roots: &StorageRoots,
) -> Result<String, PickProblem> {
    let (volume, relative) = document_id
        .split_once(':')
        .ok_or(PickProblem::NotAFilesystemPath)?;
    let relative = relative.trim_matches('/');
    let base = match volume {
        "primary" => roots.primary_root.trim_end_matches('/').to_string(),
        // The "Documents" root some phones show; it is `<primary>/Documents`.
        "home" => format!("{}/Documents", roots.primary_root.trim_end_matches('/')),
        "" => return Err(PickProblem::NotAFilesystemPath),
        v if v.contains('/') || v == "." || v == ".." => {
            return Err(PickProblem::NotAFilesystemPath)
        }
        v => format!("/storage/{v}"),
    };
    Ok(join(&base, relative))
}

/// `downloads` (the root) or `raw:<absolute path>` from the Downloads
/// provider. A `raw:` path must lie inside the Downloads root: the provider
/// only lists Downloads, so anything else is unexpected and refused.
fn resolve_downloads(document_id: &str, roots: &StorageRoots) -> Result<String, PickProblem> {
    let downloads = roots.downloads_root.trim_end_matches('/');
    if document_id == "downloads" {
        return Ok(downloads.to_string());
    }
    let raw = document_id
        .strip_prefix("raw:")
        .ok_or(PickProblem::NotAFilesystemPath)?;
    let raw = raw.trim_end_matches('/');
    let inside = raw == downloads
        || raw
            .strip_prefix(downloads)
            .is_some_and(|rest| rest.starts_with('/'));
    if inside {
        Ok(raw.to_string())
    } else {
        Err(PickProblem::NotAFilesystemPath)
    }
}

/// `base` + `/` + `relative`, or `base` alone for an empty relative part.
fn join(base: &str, relative: &str) -> String {
    if relative.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{relative}")
    }
}

/// Checks that `path` is a folder the backup engine can read: an absolute
/// filesystem path (never a `scheme://` URI), without `..` parts, that
/// exists, is a directory and can be listed. Returns the path unchanged.
///
/// Blocking: it reads the filesystem. Call it off the async runtime.
pub fn validate_folder_path(path: &str) -> Result<String, PickProblem> {
    if path.is_empty() || path.contains("://") {
        return Err(PickProblem::NotAFilesystemPath);
    }
    let p = Path::new(path);
    if !p.is_absolute() || p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(PickProblem::NotAFilesystemPath);
    }
    let is_dir = std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false);
    if !is_dir || std::fs::read_dir(p).is_err() {
        return Err(PickProblem::NotAFilesystemPath);
    }
    Ok(path.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The roots of a typical phone.
    fn roots() -> StorageRoots {
        StorageRoots {
            primary_root: "/storage/emulated/0".into(),
            downloads_root: "/storage/emulated/0/Download".into(),
        }
    }

    /// A folder on internal storage maps under the primary root; the root
    /// itself maps to the primary root.
    #[test]
    fn primary_storage_maps_under_the_primary_root() {
        assert_eq!(
            resolve_tree_document(EXTERNAL_STORAGE_AUTHORITY, "primary:DCIM/Camera", &roots()),
            Ok("/storage/emulated/0/DCIM/Camera".into())
        );
        assert_eq!(
            resolve_tree_document(EXTERNAL_STORAGE_AUTHORITY, "primary:", &roots()),
            Ok("/storage/emulated/0".into())
        );
    }

    /// The bug this fixes: a Downloads subfolder keeps its full path, from
    /// either provider, instead of becoming the whole Downloads folder.
    #[test]
    fn downloads_subfolders_keep_their_path() {
        assert_eq!(
            resolve_tree_document(
                EXTERNAL_STORAGE_AUTHORITY,
                "primary:Download/Receipts",
                &roots()
            ),
            Ok("/storage/emulated/0/Download/Receipts".into())
        );
        assert_eq!(
            resolve_tree_document(
                DOWNLOADS_AUTHORITY,
                "raw:/storage/emulated/0/Download/Receipts",
                &roots()
            ),
            Ok("/storage/emulated/0/Download/Receipts".into())
        );
        assert_eq!(
            resolve_tree_document(DOWNLOADS_AUTHORITY, "downloads", &roots()),
            Ok("/storage/emulated/0/Download".into())
        );
    }

    /// Downloads ids without a path (MediaStore ids) and `raw:` paths outside
    /// Downloads are refused, never guessed.
    #[test]
    fn downloads_ids_without_a_path_are_refused() {
        for id in [
            "msf:1234",
            "1234",
            "raw:/data/data/x",
            "raw:/storage/emulated/0/Downloads2",
        ] {
            assert_eq!(
                resolve_tree_document(DOWNLOADS_AUTHORITY, id, &roots()),
                Err(PickProblem::NotAFilesystemPath),
                "{id}"
            );
        }
    }

    /// The "Documents" root (`home:`) is the Documents folder on internal
    /// storage.
    #[test]
    fn home_root_maps_to_documents() {
        assert_eq!(
            resolve_tree_document(EXTERNAL_STORAGE_AUTHORITY, "home:Taxes", &roots()),
            Ok("/storage/emulated/0/Documents/Taxes".into())
        );
    }

    /// An SD card or USB drive maps to `/storage/<volume>`; a volume id that
    /// could escape `/storage` is refused.
    #[test]
    fn removable_volumes_map_under_storage() {
        assert_eq!(
            resolve_tree_document(EXTERNAL_STORAGE_AUTHORITY, "1A2B-3C4D:Photos", &roots()),
            Ok("/storage/1A2B-3C4D/Photos".into())
        );
        for id in ["../etc:x", "..:x", ":x", "no-colon"] {
            assert_eq!(
                resolve_tree_document(EXTERNAL_STORAGE_AUTHORITY, id, &roots()),
                Err(PickProblem::NotAFilesystemPath),
                "{id}"
            );
        }
    }

    /// A cloud app's provider (here Google Drive) has no local path.
    #[test]
    fn other_providers_are_unsupported() {
        assert_eq!(
            resolve_tree_document(
                "com.google.android.apps.docs.storage",
                "acc=1;doc=encoded=abc",
                &roots()
            ),
            Err(PickProblem::UnsupportedProvider)
        );
    }

    /// Never a `content://` string, a relative path, `..` parts or a missing
    /// folder; an existing readable folder passes unchanged.
    #[test]
    fn validation_accepts_only_readable_absolute_folders() {
        for bad in [
            "",
            "content://com.android.externalstorage.documents/tree/primary%3ADCIM",
            "file:///storage/emulated/0",
            "relative/folder",
            "/storage/../etc",
            "/definitely/not/a/real/folder/for/this/test",
        ] {
            assert_eq!(
                validate_folder_path(bad),
                Err(PickProblem::NotAFilesystemPath),
                "{bad}"
            );
        }

        let dir = std::env::temp_dir().join(format!("folder-picker-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let dir_str = dir.to_str().expect("utf-8 temp path").to_string();
        assert_eq!(validate_folder_path(&dir_str), Ok(dir_str.clone()));

        // A file is not a folder.
        let file = dir.join("file.txt");
        std::fs::write(&file, b"x").expect("temp file");
        let file_str = file.to_str().expect("utf-8 temp path");
        assert_eq!(
            validate_folder_path(file_str),
            Err(PickProblem::NotAFilesystemPath)
        );
        std::fs::remove_dir_all(&dir).expect("clean up");
    }

    /// The problem codes on the wire match the native code's strings.
    #[test]
    fn problems_use_snake_case_on_the_wire() {
        let json = serde_json::to_value([
            PickProblem::Denied,
            PickProblem::UnsupportedProvider,
            PickProblem::NotAFilesystemPath,
            PickProblem::AccessNotKept,
        ])
        .expect("serialises");
        assert_eq!(
            json,
            serde_json::json!([
                "denied",
                "unsupported_provider",
                "not_a_filesystem_path",
                "access_not_kept"
            ])
        );
    }
}
