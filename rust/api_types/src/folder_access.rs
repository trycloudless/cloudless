//! Folder access on phones: whether the app may read the folders the user
//! picks (Android "All files access"), and what a phone folder pick ended
//! with, for the Add folder and setup screens.
//!
//! Client-side only: the Tauri app answers from the folder picker plugin and
//! the Leptos UI reads it. It never goes to the server. Kept here so the
//! producer and the reader share one definition.

use serde::{Deserialize, Serialize};

/// Answer of the `folder_access_status` command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderAccessStatusResponse {
    /// `true` when the folder picker may be opened. Always `true` on iOS and
    /// on desktop, where there is no app-wide folder permission.
    pub granted: bool,
}

/// Why a folder picked on a phone cannot be backed up. Wire form is
/// snake_case, e.g. `"unsupported_provider"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickFolderProblem {
    /// Android "All files access" is off; the picker was not opened.
    Denied,
    /// The folder belongs to a cloud app and has no path on the phone.
    UnsupportedProvider,
    /// The pick is not a folder the app can read by path.
    NotAFilesystemPath,
    /// iOS could not keep access to the folder after the next launch.
    AccessNotKept,
}

/// Answer of the `pick_phone_folder` command. `path` set: a readable
/// absolute folder path (never a `content://` URI). `problem` set: why the
/// pick cannot be used. Neither set: the user cancelled.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PickPhoneFolderResponse {
    /// The picked folder.
    #[serde(default)]
    pub path: Option<String>,
    /// Why nothing usable was picked.
    #[serde(default)]
    pub problem: Option<PickFolderProblem>,
}

/// Request of the `check_folder_readable` command: a saved folder's path,
/// checked before a phone backup starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckFolderReadableRequest {
    /// The folder's `source_directory`.
    pub path: String,
}

/// Answer of the `check_folder_readable` command: `true` when the path is an
/// existing folder the app can list. It says nothing about the permission;
/// the UI asks `folder_access_status` for that.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckFolderReadableResponse {
    pub readable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The readable check's wire forms are `{"path": ..}` and
    /// `{"readable": bool}`, shared by the Tauri side and the UI.
    #[test]
    fn readable_check_wire_form() {
        let req = CheckFolderReadableRequest {
            path: "/storage/emulated/0/Download".to_string(),
        };
        let json = serde_json::to_value(&req).expect("serialises");
        assert_eq!(
            json,
            serde_json::json!({"path": "/storage/emulated/0/Download"})
        );
        let resp: CheckFolderReadableResponse =
            serde_json::from_value(serde_json::json!({"readable": false})).expect("decodes");
        assert!(!resp.readable);
    }

    /// The wire form is `{"granted": bool}` and round-trips unchanged, so the
    /// Tauri side and the UI agree on it.
    #[test]
    fn status_round_trips() {
        let status = FolderAccessStatusResponse { granted: false };
        let json = serde_json::to_value(status).expect("serialises");
        assert_eq!(json, serde_json::json!({"granted": false}));
        let back: FolderAccessStatusResponse = serde_json::from_value(json).expect("decodes");
        assert_eq!(back, status);
    }

    /// The three pick outcomes have stable wire forms; a missing field
    /// decodes as `None` so `{}` is a cancel.
    #[test]
    fn pick_response_wire_forms() {
        let picked = PickPhoneFolderResponse {
            path: Some("/storage/emulated/0/DCIM".into()),
            problem: None,
        };
        assert_eq!(
            serde_json::to_value(&picked).expect("serialises"),
            serde_json::json!({"path": "/storage/emulated/0/DCIM", "problem": null})
        );
        let problem: PickPhoneFolderResponse =
            serde_json::from_value(serde_json::json!({"problem": "unsupported_provider"}))
                .expect("decodes");
        assert_eq!(
            problem.problem,
            Some(PickFolderProblem::UnsupportedProvider)
        );
        let cancelled: PickPhoneFolderResponse =
            serde_json::from_value(serde_json::json!({})).expect("decodes");
        assert_eq!(cancelled, PickPhoneFolderResponse::default());
    }
}
