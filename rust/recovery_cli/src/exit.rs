//! Exit codes of `cloudless-recover`.
//!
//! - 0: everything that was asked for succeeded.
//! - 1: the backup opened, but some files (or chunks, or a storage of this
//!   account) failed. The failures are listed on stdout.
//! - 2: nothing could be opened: no folder, no key file, a wrong key, or no
//!   usable index. Command-line usage errors also exit with 2.

use crate::error::FatalError;

/// The result of one run, as the process exit code.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitStatus {
    /// Everything requested succeeded.
    Success,
    /// The backup opened but some items failed.
    SomeFailed,
    /// Nothing could be opened (key, index or folder).
    NothingOpened,
}

impl ExitStatus {
    /// The numeric process exit code.
    pub fn code(self) -> u8 {
        match self {
            ExitStatus::Success => 0,
            ExitStatus::SomeFailed => 1,
            ExitStatus::NothingOpened => 2,
        }
    }

    /// Status of a run that opened the backup and counted `failures` failed
    /// items (files, chunks, or storages of this account that did not open).
    pub fn from_failures(failures: usize) -> Self {
        if failures == 0 {
            ExitStatus::Success
        } else {
            ExitStatus::SomeFailed
        }
    }

    /// Status of a run stopped by `error`. Every fatal error means nothing
    /// could be opened; the parameter keeps the mapping explicit in one place.
    pub fn from_fatal(error: &FatalError) -> Self {
        match error {
            FatalError::Folder { .. }
            | FatalError::NothingFound
            | FatalError::NoKeyfile
            | FatalError::Keyfile(_)
            | FatalError::WrongKey
            | FatalError::InvalidKey
            | FatalError::KeyInput(_)
            | FatalError::NoIndex
            | FatalError::Crypto(_)
            | FatalError::Output { .. }
            | FatalError::Runtime(_)
            | FatalError::Stdout(_) => ExitStatus::NothingOpened,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The three documented codes: 0, 1, 2.
    #[test]
    fn codes_match_the_documentation() {
        assert_eq!(ExitStatus::Success.code(), 0);
        assert_eq!(ExitStatus::SomeFailed.code(), 1);
        assert_eq!(ExitStatus::NothingOpened.code(), 2);
    }

    /// Zero failures is success; any failure is exit 1, never 0.
    #[test]
    fn failures_map_to_one() {
        assert_eq!(ExitStatus::from_failures(0), ExitStatus::Success);
        assert_eq!(ExitStatus::from_failures(1), ExitStatus::SomeFailed);
        assert_eq!(ExitStatus::from_failures(10_000), ExitStatus::SomeFailed);
    }

    /// A wrong key, a missing key file or no index all exit with 2.
    #[test]
    fn fatal_errors_map_to_two() {
        for error in [
            FatalError::WrongKey,
            FatalError::NoKeyfile,
            FatalError::NoIndex,
            FatalError::NothingFound,
            FatalError::InvalidKey,
        ] {
            assert_eq!(ExitStatus::from_fatal(&error), ExitStatus::NothingOpened);
        }
    }
}
