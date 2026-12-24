//! The diagnostics report the phone app can show and (later) send
//! (`build_diagnostics_report`, design screens 36 and S1, decision 15).
//!
//! Client-side only: the Tauri app builds the report and the Leptos UI shows
//! it. The UI sends exactly the `text` it showed, so the preview and the
//! payload can never differ. Nothing here is sent to the server yet: the
//! upload waits for its own approval (server route, privacy policy, store
//! labels).

use serde::{Deserialize, Serialize};

/// Most bytes of redacted log text a report carries. The tail is cut at a
/// line boundary to stay at or under this size. It is the size before any
/// compression: compressing the report belongs to the upload, which is not
/// built yet.
pub const DIAGNOSTICS_LOG_TAIL_MAX_BYTES: usize = 500_000;

/// Characters of the device id a report keeps ("short device id"). The full
/// id is never part of a report.
pub const SHORT_DEVICE_ID_CHARS: usize = 8;

/// What the UI passes when it asks for a report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildDiagnosticsReportRequest {
    /// This device's id as the session knows it. Only its first
    /// [`SHORT_DEVICE_ID_CHARS`] characters go into the report; the full id
    /// is removed from the log lines.
    pub physical_device_id: Option<String>,
}

/// The report, exactly as it would be sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiagnosticsReportResponse {
    /// The whole report: facts about the app, failed backups and the
    /// redacted log tail.
    pub text: String,
    /// Bytes of redacted log text in `text`.
    pub log_bytes: usize,
    /// Whether older log lines were left out to stay under
    /// [`DIAGNOSTICS_LOG_TAIL_MAX_BYTES`].
    pub log_truncated: bool,
}

/// The short form of a device id kept in a report: its first
/// [`SHORT_DEVICE_ID_CHARS`] characters (all of it when shorter).
pub fn short_device_id(id: &str) -> String {
    id.trim().chars().take(SHORT_DEVICE_ID_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the first 8 characters of a device id are kept, so the full id
    /// never reaches a report; short ids are kept whole.
    #[test]
    fn short_device_id_keeps_the_first_eight_characters() {
        assert_eq!(
            short_device_id("01a264dc-90e4-7003-8a59-ee0c475c2d81"),
            "01a264dc"
        );
        assert_eq!(short_device_id("abc"), "abc");
        assert_eq!(short_device_id("  7f3a91c2ffff "), "7f3a91c2");
        assert_eq!(short_device_id(""), "");
    }

    /// The UI reads these exact snake_case keys.
    #[test]
    fn report_serialises_with_snake_case_keys() {
        let report = DiagnosticsReportResponse {
            text: "CloudLess diagnostics".into(),
            log_bytes: 12,
            log_truncated: true,
        };
        let json = serde_json::to_value(&report).expect("serialises");
        assert_eq!(json["text"], "CloudLess diagnostics");
        assert_eq!(json["log_bytes"], 12);
        assert_eq!(json["log_truncated"], true);
        let back: DiagnosticsReportResponse = serde_json::from_value(json).expect("round-trips");
        assert_eq!(back, report);
    }

    /// The device id is optional: a report can be built before the device
    /// is known.
    #[test]
    fn request_device_id_is_optional() {
        let req: BuildDiagnosticsReportRequest =
            serde_json::from_str(r#"{"physical_device_id":null}"#).expect("parses");
        assert_eq!(req, BuildDiagnosticsReportRequest::default());
    }
}
