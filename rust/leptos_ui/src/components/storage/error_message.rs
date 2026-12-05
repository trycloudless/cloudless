//! Friendly text for S3/storage connection failures, shared by the setup wizard
//! and Settings so both say the same thing (UX-COPY-01).

use crate::components::common::TauriClientError;

/// Maps known storage/network failures to friendly, actionable text. Only
/// fixed sentences come out of this; anything unrecognised falls back to the
/// error's `user_message()`, so raw technical text never reaches the UI.
pub fn storage_error_message(e: &TauriClientError) -> String {
    known_storage_error(&e.to_string()).unwrap_or_else(|| e.user_message().to_string())
}

/// Recognises common storage failure messages; `None` when unknown.
pub fn known_storage_error(err: &str) -> Option<String> {
    let lower = err.to_lowercase();
    let msg = if lower.contains("nosuchbucket")
        || lower.contains("no such bucket")
        || lower.contains("bucket not found")
    {
        "Bucket not found \u{2014} check the bucket name and region."
    } else if lower.contains("invalidregion")
        || lower.contains("incorrect region")
        || lower.contains("redirect")
    {
        "Region does not match bucket \u{2014} check the bucket's actual region."
    } else if lower.contains("accessdenied")
        || lower.contains("access denied")
        || lower.contains("forbidden")
    {
        "Access denied \u{2014} verify the access key has s3:GetObject and s3:PutObject permissions."
    } else if lower.contains("invalidsignature")
        || lower.contains("invalid access key")
        || lower.contains("invalid secret")
    {
        "Invalid credentials \u{2014} check the access key and secret key."
    } else if lower.contains("timeout")
        || lower.contains("timed out")
        || lower.contains("connection refused")
    {
        "Connection timed out \u{2014} check your network connectivity."
    } else {
        return None;
    };
    Some(msg.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Known S3 failures become a fixed, actionable sentence.
    #[test]
    fn known_failures_map_to_fixed_text() {
        let e = TauriClientError::Internal {
            message: "service error: NoSuchBucket".into(),
        };
        assert!(storage_error_message(&e).starts_with("Bucket not found"));
        assert!(known_storage_error("AccessDenied: nope").is_some());
    }

    /// An unrecognised Internal error never shows its raw text; it falls back to
    /// the generic user message instead.
    #[test]
    fn unknown_internal_error_hides_raw_text() {
        let e = TauriClientError::Internal {
            message: "dispatch failure: hyper::Error(Io)".into(),
        };
        let shown = storage_error_message(&e);
        assert!(!shown.contains("hyper"));
        assert_eq!(shown, e.user_message());
    }
}
