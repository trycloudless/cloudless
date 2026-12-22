//! Values the native folder picker code sends back, decoded on every
//! platform so the parsing is unit tested on the host (the Kotlin and Swift
//! code can only run on a phone).

use serde::{Deserialize, Serialize};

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
}
