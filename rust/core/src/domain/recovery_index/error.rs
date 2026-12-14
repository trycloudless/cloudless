//! Typed errors for the recovery index format.
//!
//! Messages never contain key material, decrypted names or other plaintext: a
//! JSON error only reports its category and position, never the offending value.

use crate::model::app_error::AppError;

/// Hint appended to every "unknown value" error. The offline recovery tool is the
/// main reader, so the fix it names is updating that tool.
pub const UPDATE_TOOL_HINT: &str = "this recovery data was written by a newer version of CloudLess; update the recovery tool to read it";

/// Why recovery data could not be built, parsed or opened.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecoveryIndexError {
    /// The object does not start with the `CLRX` magic.
    #[error("not a CloudLess recovery index object")]
    NotRecoveryObject,
    /// Shorter than a header plus an AES-GCM tag, or otherwise cut short.
    #[error("recovery {what} is truncated ({len} bytes)")]
    Truncated { what: &'static str, len: usize },
    /// The format byte (or keyfile `format`) is not 1.
    #[error("unsupported recovery format {0}: {UPDATE_TOOL_HINT}")]
    UnsupportedFormat(u32),
    /// Unknown `alg` byte (or keyfile `algorithm`).
    #[error("unsupported recovery encryption algorithm {0}: {UPDATE_TOOL_HINT}")]
    UnsupportedAlgorithm(String),
    /// Unknown `kind` byte.
    #[error("unsupported recovery object kind {0}: {UPDATE_TOOL_HINT}")]
    UnsupportedKind(u8),
    /// Unknown `compression` byte.
    #[error("unsupported recovery compression {0}: {UPDATE_TOOL_HINT}")]
    UnsupportedCompression(u8),
    /// Unknown `key_version`.
    #[error("unsupported recovery key version {0}: {UPDATE_TOOL_HINT}")]
    UnsupportedKeyVersion(u32),
    /// A known kind, but not the one the caller asked for (a part given as root).
    #[error("recovery object kind mismatch: expected {expected}, found {found}")]
    WrongKind {
        expected: &'static str,
        found: &'static str,
    },
    /// The object name is not a recovery object name of the expected type.
    #[error("invalid recovery object name: {0}")]
    InvalidName(String),
    /// AES-GCM authentication failed: wrong key, a changed byte, or an object
    /// that was moved to another name, slot or storage.
    #[error("recovery data failed authentication (wrong key, modified, or renamed)")]
    AuthenticationFailed,
    /// The root lists a different number of parts than were supplied.
    #[error("recovery index expects {expected} parts, found {found}")]
    PartCountMismatch { expected: usize, found: usize },
    /// A part's SHA-256 is not the one the root lists (stale or replaced part).
    #[error("recovery index part {index} does not match the root (stale or replaced)")]
    PartHashMismatch { index: usize },
    /// The decrypted data is structurally inconsistent.
    #[error("recovery index is inconsistent: {0}")]
    Inconsistent(String),
    /// Decrypted JSON could not be parsed. Only position and category are kept.
    #[error("recovery {what} JSON is malformed ({category} error at line {line}, column {column})")]
    MalformedJson {
        what: &'static str,
        category: &'static str,
        line: usize,
        column: usize,
    },
    /// A base64 field could not be decoded.
    #[error("recovery {what} has an invalid base64 field")]
    InvalidBase64 { what: &'static str },
    /// zstd compression or decompression failed.
    #[error("recovery index compression failed: {0}")]
    Compression(String),
    /// More data than the format allows (too many parts, body too large).
    #[error("recovery index too large: {0}")]
    TooLarge(String),
    /// The keyfile or wrapped key does not have the expected shape.
    #[error("invalid recovery keyfile: {0}")]
    InvalidKeyfile(&'static str),
    /// A cryptographic primitive failed unexpectedly (key setup, RNG, HKDF).
    #[error("recovery index cryptography failed: {0}")]
    Crypto(&'static str),
}

impl RecoveryIndexError {
    /// True when the data uses something this code does not know: the fix is a
    /// newer reader, not a retry or another slot.
    pub fn needs_newer_tool(&self) -> bool {
        matches!(
            self,
            RecoveryIndexError::UnsupportedFormat(_)
                | RecoveryIndexError::UnsupportedAlgorithm(_)
                | RecoveryIndexError::UnsupportedKind(_)
                | RecoveryIndexError::UnsupportedCompression(_)
                | RecoveryIndexError::UnsupportedKeyVersion(_)
        )
    }

    /// Builds a [`RecoveryIndexError::MalformedJson`] from a serde error without
    /// copying its message, which may quote decrypted values.
    pub(crate) fn json(what: &'static str, error: &serde_json::Error) -> Self {
        let category = match error.classify() {
            serde_json::error::Category::Io => "io",
            serde_json::error::Category::Syntax => "syntax",
            serde_json::error::Category::Data => "data",
            serde_json::error::Category::Eof => "eof",
        };
        RecoveryIndexError::MalformedJson {
            what,
            category,
            line: error.line(),
            column: error.column(),
        }
    }
}

impl From<RecoveryIndexError> for AppError {
    /// Every recovery-format failure is an integrity failure: retrying the same
    /// bytes cannot fix it, and it must never be silent.
    fn from(error: RecoveryIndexError) -> Self {
        AppError::Integrity {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

/// Result type of this module.
pub type RecoveryIndexResult<T> = Result<T, RecoveryIndexError>;
