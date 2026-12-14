//! Reading the recovery key.
//!
//! The key comes from `--key-file` or from a hidden terminal prompt. It is
//! never taken from a command-line argument or an environment variable, where
//! it would end up in shell history or process listings. The text is held in
//! zeroizing buffers and never printed, not even in error messages.

use std::{io::Read, path::Path};

use cloudless_core::domain::recovery_key::RecoverySecret;
use zeroize::Zeroizing;

use crate::error::FatalError;

/// Largest key file accepted. A key is about 70 characters; the limit only
/// stops the tool from reading a large file by mistake.
pub const MAX_KEY_FILE_BYTES: u64 = 64 * 1024;

/// The prefix every recovery key starts with.
const KEY_PREFIX: &str = "CLRK";

/// Finds the recovery key inside `text`.
///
/// The key file may hold only the key, or the key with other words around it
/// (a saved note such as `Recovery key: CLRK-...`). The key is the first token
/// that starts with `CLRK` (any case), made of letters, digits and dashes. A
/// key wrapped across lines after a dash (`CLRK-ABCD-\nEFGH-...`) is joined.
/// Returns `None` when no such token exists.
pub fn extract_key_text(text: &str) -> Option<Zeroizing<String>> {
    let upper = Zeroizing::new(text.to_ascii_uppercase());
    let start = upper.find(KEY_PREFIX)?;
    let mut key = Zeroizing::new(String::new());
    let mut chars = upper[start..].chars().peekable();
    loop {
        match chars.peek() {
            Some(c) if c.is_ascii_alphanumeric() || *c == '-' => {
                key.push(*c);
                chars.next();
            }
            Some(c) if c.is_whitespace() && key.ends_with('-') => {
                chars.next();
            }
            _ => break,
        }
    }
    Some(key)
}

/// Parses the recovery key out of `text`. Any problem is reported as
/// [`FatalError::InvalidKey`], which never quotes the text.
pub fn parse_key(text: &str) -> Result<RecoverySecret, FatalError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let key = extract_key_text(text).ok_or(FatalError::InvalidKey)?;
    RecoverySecret::from_display_string(&key).map_err(|_| FatalError::InvalidKey)
}

/// Reads and parses a key file. The file must be UTF-8 text no larger than
/// [`MAX_KEY_FILE_BYTES`].
pub fn read_key_file(path: &Path) -> Result<RecoverySecret, FatalError> {
    let input_error = |what: &str| FatalError::KeyInput(format!("{what} {}", path.display()));
    let file = std::fs::File::open(path).map_err(|e| {
        FatalError::KeyInput(format!("cannot open the key file {}: {e}", path.display()))
    })?;
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(MAX_KEY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| {
            FatalError::KeyInput(format!("cannot read the key file {}: {e}", path.display()))
        })?;
    if bytes.len() as u64 > MAX_KEY_FILE_BYTES {
        return Err(input_error(
            "the key file is too large to be a recovery key:",
        ));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| FatalError::InvalidKey)?;
    parse_key(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recovery key of the v1 recovery fixtures (a test key, not a secret).
    const FIXTURE_KEY: &str =
        "CLRK-EAQS-EIZE-EUTC-OKBJ-FIVS-YLJO-F4YD-CMRT-GQ2T-MNZY-HE5D-WPB5-HY7X-FWY";

    /// Builds a key file in a temp dir with `contents`.
    fn key_file(contents: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("key.txt");
        std::fs::write(&path, contents).expect("write key file");
        (dir, path)
    }

    /// A file with just the key and a trailing newline parses.
    #[test]
    fn parses_bare_key_with_newline() {
        let (_dir, path) = key_file(format!("{FIXTURE_KEY}\n").as_bytes());
        let secret = read_key_file(&path).expect("parses");
        assert_eq!(secret.to_display_string(), FIXTURE_KEY);
    }

    /// Lowercase, a UTF-8 BOM, CRLF line ends and words around the key are all
    /// tolerated: people save keys in notes apps.
    #[test]
    fn tolerates_case_bom_and_surrounding_words() {
        let text = format!(
            "\u{feff}My CloudLess recovery key:\r\n  {}  \r\nKeep it safe.\r\n",
            FIXTURE_KEY.to_lowercase()
        );
        let secret = parse_key(&text).expect("parses");
        assert_eq!(secret.to_display_string(), FIXTURE_KEY);
    }

    /// A key wrapped after a dash (as some editors do) is joined again.
    #[test]
    fn joins_key_wrapped_after_a_dash() {
        let wrapped = FIXTURE_KEY.replacen("-OKBJ-", "-OKBJ-\n", 1);
        let secret = parse_key(&wrapped).expect("parses");
        assert_eq!(secret.to_display_string(), FIXTURE_KEY);
    }

    /// One changed character fails the checksum. The error never quotes the key.
    #[test]
    fn typo_is_invalid_and_not_echoed() {
        let typo = FIXTURE_KEY.replacen("EAQS", "EAQT", 1);
        let Err(error) = parse_key(&typo) else {
            panic!("a typo must not parse");
        };
        assert!(matches!(error, FatalError::InvalidKey));
        assert!(!error.to_string().contains("EAQT"));
    }

    /// Text without a CLRK token, an empty file, binary data and a huge file
    /// are all refused.
    #[test]
    fn refuses_files_without_a_key() {
        assert!(matches!(parse_key("hello"), Err(FatalError::InvalidKey)));
        let (_d1, empty) = key_file(b"");
        assert!(matches!(read_key_file(&empty), Err(FatalError::InvalidKey)));
        let (_d2, binary) = key_file(&[0xff, 0xfe, 0x00, 0x80]);
        assert!(matches!(
            read_key_file(&binary),
            Err(FatalError::InvalidKey)
        ));
        let (_d3, huge) = key_file(&vec![b'A'; (MAX_KEY_FILE_BYTES + 10) as usize]);
        assert!(matches!(read_key_file(&huge), Err(FatalError::KeyInput(_))));
    }

    /// A missing key file is an input error naming the path, not a panic.
    #[test]
    fn missing_key_file_is_an_input_error() {
        let error = read_key_file(Path::new("/nonexistent/cloudless/key.txt"))
            .err()
            .expect("missing file fails");
        assert!(matches!(error, FatalError::KeyInput(_)));
        assert!(error.to_string().contains("/nonexistent/cloudless/key.txt"));
    }

    /// The extracted token stops at the first character that cannot be part of
    /// a key, so trailing words do not leak into it.
    #[test]
    fn extraction_stops_at_the_end_of_the_token() {
        let key = extract_key_text("key=CLRK-AB12-CD34 next").expect("found");
        assert_eq!(key.as_str(), "CLRK-AB12-CD34");
        assert!(extract_key_text("no key here").is_none());
    }
}
