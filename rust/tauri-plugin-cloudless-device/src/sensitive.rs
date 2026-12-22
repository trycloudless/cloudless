//! The privacy screen and the sensitive clipboard, used only while the
//! recovery key is on screen. These change how the key is shown and copied,
//! never how it is created, stored or sent.
//!
//! The clear delay is decided here (pure, unit tested); the native code only
//! marks the clip as sensitive and clears it when asked.

use serde::{Deserialize, Serialize};

/// How long a copied recovery key stays on the clipboard by default.
pub const DEFAULT_CLEAR_SECS: u64 = 60;
/// The shortest delay accepted: enough time to switch apps and paste.
pub const MIN_CLEAR_SECS: u64 = 10;
/// The longest delay accepted, so a bad value cannot leave the key there.
pub const MAX_CLEAR_SECS: u64 = 300;

/// The clip label the native code sets and checks before clearing, so only
/// the app's own copy is ever cleared.
pub const CLIPBOARD_LABEL: &str = "CloudLess recovery key";

/// The delay before the clipboard is cleared: [`DEFAULT_CLEAR_SECS`] when
/// none is asked for, otherwise the request clamped to
/// [`MIN_CLEAR_SECS`]..=[`MAX_CLEAR_SECS`].
pub fn clear_delay_secs(requested: Option<u64>) -> u64 {
    requested
        .unwrap_or(DEFAULT_CLEAR_SECS)
        .clamp(MIN_CLEAR_SECS, MAX_CLEAR_SECS)
}

/// The argument of `setPrivacyScreen` and `setKeepAwake`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ToggleArgs {
    /// `true` to turn the feature on.
    pub enabled: bool,
}

/// The argument of `copySensitive`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipArgs {
    /// The text to copy (checked in Rust first).
    pub text: String,
    /// iOS expiry for the clip, in seconds (the clear delay).
    pub expiry_secs: u64,
    /// The clip label, [`CLIPBOARD_LABEL`].
    pub label: String,
}

/// The argument of `clearSensitiveClipboard`: the label the app's own copy
/// carries; a clip with any other label is left alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClearArgs {
    /// The clip label, [`CLIPBOARD_LABEL`].
    pub label: String,
}

/// The reply of `clearSensitiveClipboard`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct ClearReply {
    /// `true` when the app's copy was still there and was cleared.
    #[serde(default)]
    pub cleared: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// No request means 60 seconds, the copy the UI shows ("Clears in 60 s").
    #[test]
    fn default_delay_is_sixty_seconds() {
        assert_eq!(clear_delay_secs(None), 60);
    }

    /// Requests are clamped into the allowed range, in both directions.
    #[test]
    fn delay_is_clamped() {
        assert_eq!(clear_delay_secs(Some(0)), MIN_CLEAR_SECS);
        assert_eq!(clear_delay_secs(Some(5)), MIN_CLEAR_SECS);
        assert_eq!(clear_delay_secs(Some(30)), 30);
        assert_eq!(clear_delay_secs(Some(10_000)), MAX_CLEAR_SECS);
        assert_eq!(clear_delay_secs(Some(u64::MAX)), MAX_CLEAR_SECS);
    }

    /// Arguments use the field names the native code reads.
    #[test]
    fn arguments_use_the_native_field_names() {
        let c = serde_json::to_value(ClipArgs {
            text: "K".into(),
            expiry_secs: 60,
            label: CLIPBOARD_LABEL.into(),
        })
        .expect("serializes");
        assert_eq!(
            c,
            serde_json::json!({"text": "K", "expirySecs": 60, "label": CLIPBOARD_LABEL})
        );
        let c = serde_json::to_value(ClearArgs {
            label: CLIPBOARD_LABEL.into(),
        })
        .expect("serializes");
        assert_eq!(c, serde_json::json!({"label": CLIPBOARD_LABEL}));
        let p = serde_json::to_value(ToggleArgs { enabled: true }).expect("serializes");
        assert_eq!(p, serde_json::json!({"enabled": true}));
    }

    /// A missing `cleared` field means nothing was cleared.
    #[test]
    fn clear_reply_decodes() {
        let r: ClearReply = serde_json::from_str(r#"{"cleared":true}"#).expect("decodes");
        assert!(r.cleared);
        let r: ClearReply = serde_json::from_str("{}").expect("decodes");
        assert!(!r.cleared);
    }
}
