//! Folder access on phones: whether the app may read the folders the user
//! picks (Android "All files access"), for the Add folder screen.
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
