//! Values the native folder picker code sends back, decoded on every
//! platform so the parsing is unit tested on the host (the Kotlin and Swift
//! code can only run on a phone).

use serde::{Deserialize, Serialize};

use crate::tree_path::{resolve_tree_document, validate_folder_path, PickProblem, StorageRoots};

/// Whether the app may read the folders the user picks.
///
/// Android: `Environment.isExternalStorageManager()` ("All files access"),
/// or `true` below Android 11 where that permission does not exist.
/// iOS: always `true`, because every pick carries its own security-scoped
/// access, so there is no app-wide permission to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessStatus {
    /// `true` when picking a folder can go ahead.
    pub granted: bool,
}

/// The reply of the native `restoreAccess` command: the bookmarked folders
/// whose access could not be restored (iOS). Android has no bookmarks and
/// replies `{}`, which decodes as no failures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct RestoreReply {
    /// Folder paths (bookmark keys) that failed to resolve, to start
    /// access, or to refresh.
    #[serde(default)]
    pub failed: Vec<String>,
}

/// The raw reply of the native `pickFolder` command. Exactly one field is
/// set; none set means the user cancelled.
///
/// - iOS sends `path`: the picked folder's file URL path.
/// - Android sends `tree`: the picked document tree, mapped to a path here.
/// - Either may send `problem` instead (for example `"denied"`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PickReply {
    /// An absolute filesystem path (iOS).
    #[serde(default)]
    pub path: Option<String>,
    /// The picked Android document tree.
    #[serde(default)]
    pub tree: Option<TreeDocument>,
    /// Why nothing usable was picked.
    #[serde(default)]
    pub problem: Option<PickProblem>,
}

/// An Android document tree as `DocumentsContract` reports it, plus this
/// phone's storage roots so the mapping does not guess them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeDocument {
    /// The provider, e.g. `com.android.externalstorage.documents`.
    pub authority: String,
    /// `DocumentsContract.getTreeDocumentId`, e.g. `primary:DCIM`.
    pub document_id: String,
    /// The phone's storage roots.
    #[serde(flatten)]
    pub roots: StorageRoots,
}

/// What a pick ended with, after mapping and checking the native reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickedFolder {
    /// A readable folder, as an absolute filesystem path.
    Picked(String),
    /// The user closed the picker.
    Cancelled,
    /// Something was picked (or the picker was not opened) but it cannot be
    /// backed up.
    Problem(PickProblem),
}

/// Turns the native reply into a [`PickedFolder`]. A reported problem wins;
/// otherwise the tree is mapped to a path, and any path is checked with
/// [`validate_folder_path`], so the result is never a `content://` string.
///
/// Blocking: it reads the filesystem.
pub fn interpret_pick(reply: PickReply) -> PickedFolder {
    if let Some(problem) = reply.problem {
        return PickedFolder::Problem(problem);
    }
    let path = match (reply.tree, reply.path) {
        (Some(tree), _) => resolve_tree_document(&tree.authority, &tree.document_id, &tree.roots),
        (None, Some(path)) => Ok(path),
        (None, None) => return PickedFolder::Cancelled,
    };
    match path.and_then(|p| validate_folder_path(&p)) {
        Ok(p) => PickedFolder::Picked(p),
        Err(problem) => PickedFolder::Problem(problem),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The native answer `{"granted": false}` decodes as denied, and the
    /// field is required: a reply without it is an error, never a silent
    /// "granted".
    #[test]
    fn access_status_decodes_and_requires_granted() {
        let status: AccessStatus = serde_json::from_str(r#"{"granted":false}"#).expect("decodes");
        assert!(!status.granted);
        let status: AccessStatus = serde_json::from_str(r#"{"granted":true}"#).expect("decodes");
        assert!(status.granted);
        assert!(serde_json::from_str::<AccessStatus>("{}").is_err());
    }

    /// The restore reply lists failures; Android's `{}` means none.
    #[test]
    fn restore_reply_lists_failures() {
        let none: RestoreReply = serde_json::from_str("{}").expect("decodes");
        assert!(none.failed.is_empty());
        let some: RestoreReply =
            serde_json::from_str(r#"{"failed":["/a","/b"]}"#).expect("decodes");
        assert_eq!(some.failed, vec!["/a".to_string(), "/b".to_string()]);
    }

    /// iOS refusing to keep access is passed through as its own problem.
    #[test]
    fn access_not_kept_passes_through() {
        assert_eq!(
            pick(serde_json::json!({"problem": "access_not_kept"})),
            PickedFolder::Problem(PickProblem::AccessNotKept)
        );
    }

    /// Decodes a JSON reply and interprets it.
    fn pick(json: serde_json::Value) -> PickedFolder {
        interpret_pick(serde_json::from_value(json).expect("valid reply"))
    }

    /// `{}` is a cancelled pick; a problem code is passed through.
    #[test]
    fn empty_reply_is_cancelled_and_problems_pass_through() {
        assert_eq!(pick(serde_json::json!({})), PickedFolder::Cancelled);
        assert_eq!(
            pick(serde_json::json!({"problem": "denied"})),
            PickedFolder::Problem(PickProblem::Denied)
        );
    }

    /// A tree from a cloud provider is refused before any path is built.
    #[test]
    fn cloud_tree_is_unsupported() {
        let reply = serde_json::json!({"tree": {
            "authority": "com.google.android.apps.docs.storage",
            "documentId": "acc=1;doc=x",
            "primaryRoot": "/storage/emulated/0",
            "downloadsRoot": "/storage/emulated/0/Download"
        }});
        assert_eq!(
            pick(reply),
            PickedFolder::Problem(PickProblem::UnsupportedProvider)
        );
    }

    /// A tree that maps to a real, readable folder is picked. The roots
    /// point at a temp folder so the check can read it on the host.
    #[test]
    fn tree_mapping_to_a_readable_folder_is_picked() {
        let base =
            std::env::temp_dir().join(format!("folder-picker-models-{}", std::process::id()));
        let sub = base.join("Download").join("Receipts");
        std::fs::create_dir_all(&sub).expect("temp dirs");
        let base_str = base.to_str().expect("utf-8").to_string();
        let reply = serde_json::json!({"tree": {
            "authority": "com.android.externalstorage.documents",
            "documentId": "primary:Download/Receipts",
            "primaryRoot": base_str,
            "downloadsRoot": format!("{base_str}/Download")
        }});
        assert_eq!(
            pick(reply),
            PickedFolder::Picked(sub.to_str().expect("utf-8").to_string())
        );
        std::fs::remove_dir_all(&base).expect("clean up");
    }

    /// A path reply that is really a URI (or missing) is never picked.
    #[test]
    fn uri_path_reply_is_not_a_filesystem_path() {
        assert_eq!(
            pick(serde_json::json!({"path": "content://x/tree/primary%3A"})),
            PickedFolder::Problem(PickProblem::NotAFilesystemPath)
        );
    }
}
