//! Errors that stop the tool before it can list, verify or restore anything.
//!
//! Every variant maps to exit code 2 ([`crate::exit::ExitStatus::NothingOpened`]).
//! Messages never contain the recovery key, the account key or a decrypted
//! name; paths in them are the folders the user typed.

use std::{io, path::PathBuf};

/// A failure that leaves nothing to work with: no folder, no key, no index.
#[derive(Debug, thiserror::Error)]
pub enum FatalError {
    /// A `--from` folder does not exist, is not a folder or cannot be read.
    #[error("cannot read the folder {path}: {source}")]
    Folder {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The folders hold no recovery objects or chunks at all.
    #[error(
        "no CloudLess recovery data was found in the given folder(s); download the whole storage folder and try again"
    )]
    NothingFound,
    /// Chunks or index objects were found, but no `recovery-key-v1`.
    #[error(
        "the file recovery-key-v1 was not found; without it the recovery key cannot unlock this backup (create a recovery key in the CloudLess app, or download the whole folder)"
    )]
    NoKeyfile,
    /// `recovery-key-v1` exists but none of its copies could be parsed.
    #[error("recovery-key-v1 could not be read: {0}")]
    Keyfile(String),
    /// The key is well formed but opens none of the key files.
    #[error(
        "the recovery key does not open this backup; check that it is the newest key for this account"
    )]
    WrongKey,
    /// The text is not a recovery key (format or checksum).
    #[error(
        "that is not a valid recovery key; it starts with CLRK- and has groups of four letters and digits (check for typos)"
    )]
    InvalidKey,
    /// The key could not be read from the key file or the terminal.
    #[error("cannot read the recovery key: {0}")]
    KeyInput(String),
    /// The key file opened, but no storage has a usable index.
    #[error("no usable recovery index was found; see the reasons above")]
    NoIndex,
    /// The account key could not be turned into the derived keys.
    #[error("cannot derive the backup keys: {0}")]
    Crypto(String),
    /// `--out` cannot be created or used.
    #[error("cannot use the output folder {path}: {source}")]
    Output {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// The async runtime used for restores could not start.
    #[error("cannot start the restore runtime: {0}")]
    Runtime(io::Error),
    /// Writing to the terminal failed (for example a closed pipe).
    #[error("cannot write the output: {0}")]
    Stdout(#[from] io::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wrong-key message must be useful but must never quote a key; it is a
    /// fixed string, so this only guards against someone adding a field later.
    #[test]
    fn key_errors_are_fixed_strings() {
        assert!(FatalError::WrongKey.to_string().contains("does not open"));
        assert!(!FatalError::InvalidKey.to_string().contains('{'));
    }

    /// Folder errors name the folder the user typed, so they can fix the path.
    #[test]
    fn folder_error_names_the_folder() {
        let error = FatalError::Folder {
            path: PathBuf::from("/tmp/missing"),
            source: io::Error::from(io::ErrorKind::NotFound),
        };
        assert!(error.to_string().contains("/tmp/missing"));
    }
}
