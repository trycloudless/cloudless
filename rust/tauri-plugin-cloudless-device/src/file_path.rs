//! Checks run on a path or text before it is handed to the OS share sheet or
//! viewer, so a bad argument fails here with a clear message instead of in
//! native code that cannot be tested without a phone.

use std::path::{Component, Path, PathBuf};

/// The most text [`validate_share_text`] accepts. A recovery key is far
/// shorter; the limit only stops the share sheet from being handed an
/// unbounded string.
pub const MAX_SHARE_TEXT_BYTES: usize = 16 * 1024;

/// Why a path or text cannot be opened or shared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileProblem {
    /// The path is empty.
    Empty,
    /// The path is relative; only absolute paths are accepted.
    NotAbsolute,
    /// The path contains `..`, which could point outside where it seems to.
    ParentSegment,
    /// The path or text contains a NUL byte.
    NulByte,
    /// Nothing exists at the path.
    Missing,
    /// The path exists but is not a regular file (a folder, for example).
    NotAFile,
    /// The text to share is longer than [`MAX_SHARE_TEXT_BYTES`].
    TooLong,
}

impl FileProblem {
    /// The message shown to the user for this problem.
    pub fn user_message(self) -> &'static str {
        match self {
            FileProblem::Empty | FileProblem::NotAbsolute | FileProblem::ParentSegment => {
                "This file path can't be used."
            }
            FileProblem::NulByte => "This file path can't be used.",
            FileProblem::Missing => "This file is no longer there.",
            FileProblem::NotAFile => "This is not a file.",
            FileProblem::TooLong => "This text is too long to share.",
        }
    }
}

/// Checks the shape of `path` without touching the filesystem: not empty,
/// absolute, no NUL byte and no `..` segment. Separate from
/// [`validate_file`] so the rules are tested without real files.
pub fn check_path_shape(path: &str) -> Result<PathBuf, FileProblem> {
    if path.is_empty() {
        return Err(FileProblem::Empty);
    }
    if path.contains('\0') {
        return Err(FileProblem::NulByte);
    }
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(FileProblem::NotAbsolute);
    }
    if p.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(FileProblem::ParentSegment);
    }
    Ok(p.to_path_buf())
}

/// Checks that `path` is a well-formed absolute path to an existing regular
/// file, and returns it. Symlinks are followed: the OS opens what they point
/// to, so that is what must be a file.
pub fn validate_file(path: &str) -> Result<PathBuf, FileProblem> {
    let p = check_path_shape(path)?;
    match std::fs::metadata(&p) {
        Ok(meta) if meta.is_file() => Ok(p),
        Ok(_) => Err(FileProblem::NotAFile),
        Err(_) => Err(FileProblem::Missing),
    }
}

/// Checks text handed to the share sheet: not empty (after trimming), no
/// NUL byte, at most [`MAX_SHARE_TEXT_BYTES`]. Returns the text unchanged.
pub fn validate_share_text(text: &str) -> Result<&str, FileProblem> {
    if text.trim().is_empty() {
        return Err(FileProblem::Empty);
    }
    if text.contains('\0') {
        return Err(FileProblem::NulByte);
    }
    if text.len() > MAX_SHARE_TEXT_BYTES {
        return Err(FileProblem::TooLong);
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty folder for one test, removed by the caller.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("cloudless-device-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir is created");
        dir
    }

    /// An absolute path made of normal segments passes the shape check.
    #[test]
    fn absolute_path_has_a_valid_shape() {
        let p = std::env::temp_dir().join("a").join("b.txt");
        let s = p.to_str().expect("utf-8 temp path");
        assert_eq!(check_path_shape(s), Ok(p.clone()));
    }

    /// Empty, relative, `..` and NUL paths are refused before any file
    /// system access, each with its own reason.
    #[test]
    fn malformed_paths_are_refused() {
        assert_eq!(check_path_shape(""), Err(FileProblem::Empty));
        assert_eq!(
            check_path_shape("rel/file.txt"),
            Err(FileProblem::NotAbsolute)
        );
        let up = std::env::temp_dir().join("a").join("..").join("b");
        assert_eq!(
            check_path_shape(up.to_str().expect("utf-8")),
            Err(FileProblem::ParentSegment)
        );
        let nul = format!("{}/a\0b", std::env::temp_dir().display());
        assert_eq!(check_path_shape(&nul), Err(FileProblem::NulByte));
    }

    /// A real file is accepted; a missing file and a folder are refused with
    /// the reason the user sees.
    #[test]
    fn validate_file_checks_the_filesystem() {
        let dir = scratch_dir("validate");
        let file = dir.join("restored.txt");
        std::fs::write(&file, b"x").expect("file is written");

        assert_eq!(
            validate_file(file.to_str().expect("utf-8")),
            Ok(file.clone())
        );
        let missing = dir.join("gone.txt");
        assert_eq!(
            validate_file(missing.to_str().expect("utf-8")),
            Err(FileProblem::Missing)
        );
        assert_eq!(
            validate_file(dir.to_str().expect("utf-8")),
            Err(FileProblem::NotAFile)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Share text must be non-blank, NUL-free and bounded; valid text comes
    /// back unchanged (no trimming of what the user shares).
    #[test]
    fn share_text_is_checked() {
        assert_eq!(validate_share_text("ABCD-EFGH\n"), Ok("ABCD-EFGH\n"));
        assert_eq!(validate_share_text("  \n"), Err(FileProblem::Empty));
        assert_eq!(validate_share_text("a\0b"), Err(FileProblem::NulByte));
        let long = "a".repeat(MAX_SHARE_TEXT_BYTES + 1);
        assert_eq!(validate_share_text(&long), Err(FileProblem::TooLong));
        let max = "a".repeat(MAX_SHARE_TEXT_BYTES);
        assert!(validate_share_text(&max).is_ok());
    }

    /// Every problem has a non-empty message for the user.
    #[test]
    fn every_problem_has_a_message() {
        for p in [
            FileProblem::Empty,
            FileProblem::NotAbsolute,
            FileProblem::ParentSegment,
            FileProblem::NulByte,
            FileProblem::Missing,
            FileProblem::NotAFile,
            FileProblem::TooLong,
        ] {
            assert!(!p.user_message().is_empty());
        }
    }
}
