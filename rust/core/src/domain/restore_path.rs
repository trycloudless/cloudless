//! Validation of restore destination paths.
//!
//! A restore writes files at paths that come from decrypted metadata. That
//! metadata is only as trustworthy as the account it came from, and for the
//! offline recovery tool it comes from object storage, which is untrusted.
//! Every relative path is therefore checked here before it is joined onto a
//! destination root.

use crate::model::{app_error::AppError, base::AppResult};

/// Rejects ambiguous or unsafe relative destination paths.
///
/// The path must use `/` as the separator, must not be empty, must not start
/// with `/` or `\`, and no segment may be empty, `.`, `..` or contain a NUL
/// byte. Callers normalise `\` to `/` first, so a Windows-style traversal
/// (`..\x`) is caught as well.
///
/// The error message names the offending segment. Callers that must not log
/// decrypted names should not log the message.
pub fn validate_relative_restore_path(path: &str) -> AppResult<()> {
    if path.is_empty() || path.starts_with('/') || path.starts_with('\\') {
        return Err(AppError::Validation {
            message: "restore destination path must be relative".to_string(),
            source: None,
        });
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains('\0') {
            return Err(AppError::Validation {
                message: format!("unsafe restore destination path segment: {segment}"),
                source: None,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plain nested relative path is accepted unchanged.
    #[test]
    fn accepts_plain_relative_paths() {
        assert!(validate_relative_restore_path("tax/2025.pdf").is_ok());
        assert!(validate_relative_restore_path("file.txt").is_ok());
        // Dots inside a name are fine; only whole `.`/`..` segments are not.
        assert!(validate_relative_restore_path("a/..b/c..d/.hidden").is_ok());
    }

    /// Empty and absolute paths would write at the destination root or
    /// outside it, so they are refused.
    #[test]
    fn rejects_empty_and_absolute_paths() {
        assert!(validate_relative_restore_path("").is_err());
        assert!(validate_relative_restore_path("/etc/passwd").is_err());
        assert!(validate_relative_restore_path("\\Windows\\x").is_err());
    }

    /// `..` and `.` segments, empty segments (`a//b`, trailing `/`) and NUL
    /// bytes are refused anywhere in the path.
    #[test]
    fn rejects_unsafe_segments() {
        assert!(validate_relative_restore_path("../x").is_err());
        assert!(validate_relative_restore_path("a/../../x").is_err());
        assert!(validate_relative_restore_path("a/./b").is_err());
        assert!(validate_relative_restore_path("a//b").is_err());
        assert!(validate_relative_restore_path("a/b/").is_err());
        assert!(validate_relative_restore_path("a/b\0c").is_err());
    }
}
