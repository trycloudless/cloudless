//! Object names of the recovery data and their parsers.
//!
//! Every name is a single path segment made of ASCII letters, digits, `-` and
//! `.`, so it is a valid file name for every storage adapter (S3, Google Drive,
//! OneDrive, Dropbox, SFTP, local folder) and survives a web download unchanged. The full
//! object key is `{user_id}/{name}`, the same shape as chunk objects, so no
//! adapter needs to change.
//!
//! ```text
//! recovery-key-v1                         keyfile (JSON)
//! recovery-v1-{storage_id}-{slot}-root    root of one slot, slot = 0..2
//! recovery-v1-{storage_id}-{slot}-{nnn}   part nnn (000..999) of one slot
//! HOW-TO-RECOVER.txt                      static instructions
//! ```
//!
//! `storage_id` is the lowercase, hyphenated UUID. Parsers accept only that exact
//! spelling; any other text is not a recovery object.

use std::fmt;

use uuid::Uuid;

use super::{
    SLOT_COUNT,
    error::{RecoveryIndexError, RecoveryIndexResult},
};
use crate::model::file::ObjectKey;

/// Name of the keyfile (the DEK wrapped by the recovery key).
pub const KEYFILE_NAME: &str = "recovery-key-v1";
/// Name of the plaintext instructions file.
pub const HOW_TO_NAME: &str = "HOW-TO-RECOVER.txt";
/// Prefix of every root and part name.
const INDEX_PREFIX: &str = "recovery-v1-";
/// Suffix of a root name.
const ROOT_SUFFIX: &str = "root";
/// Part numbers are written as exactly this many decimal digits.
const PART_DIGITS: usize = 3;
/// Highest number of parts one slot may have (`000`..`999`).
pub const MAX_PARTS: usize = 1000;
/// Length of a hyphenated UUID.
const UUID_LEN: usize = 36;

/// One of the three fixed slots a storage's index is written to, round-robin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Slot(u8);

impl Slot {
    /// All slots in index order.
    pub const ALL: [Slot; SLOT_COUNT] = [Slot(0), Slot(1), Slot(2)];

    /// Returns the slot with this index, or `None` when it is out of range.
    pub const fn new(index: u8) -> Option<Self> {
        if (index as usize) < SLOT_COUNT {
            Some(Slot(index))
        } else {
            None
        }
    }

    /// The slot index, `0..SLOT_COUNT`.
    pub const fn index(self) -> u8 {
        self.0
    }
}

impl fmt::Display for Slot {
    /// Formats the slot as its single decimal digit, as used in object names.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// A parsed recovery object name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryObjectName {
    /// `recovery-key-v1`.
    Keyfile,
    /// `HOW-TO-RECOVER.txt`.
    HowTo,
    /// `recovery-v1-{storage_id}-{slot}-root`.
    Root { storage_id: Uuid, slot: Slot },
    /// `recovery-v1-{storage_id}-{slot}-{nnn}`.
    Part {
        storage_id: Uuid,
        slot: Slot,
        index: usize,
    },
}

impl RecoveryObjectName {
    /// Parses a name. Returns `None` for anything that is not exactly one of the
    /// recovery names (chunk objects, `name (1)` download duplicates, other files).
    pub fn parse(name: &str) -> Option<Self> {
        if name == KEYFILE_NAME {
            return Some(RecoveryObjectName::Keyfile);
        }
        if name == HOW_TO_NAME {
            return Some(RecoveryObjectName::HowTo);
        }
        let rest = name.strip_prefix(INDEX_PREFIX)?;
        // `rest` = `{uuid}-{slot}-{tail}`; byte slicing is safe because every
        // accepted character is ASCII (checked by `is_ascii` first).
        if !rest.is_ascii() || rest.len() < UUID_LEN + 3 {
            return None;
        }
        let (uuid_text, after) = rest.split_at(UUID_LEN);
        let storage_id = parse_canonical_uuid(uuid_text)?;
        let after = after.strip_prefix('-')?;
        let (slot_text, after) = after.split_at(1);
        let slot = Slot::new(slot_text.parse::<u8>().ok()?)?;
        let tail = after.strip_prefix('-')?;
        if tail == ROOT_SUFFIX {
            return Some(RecoveryObjectName::Root { storage_id, slot });
        }
        if tail.len() == PART_DIGITS && tail.bytes().all(|b| b.is_ascii_digit()) {
            let index = tail.parse::<usize>().ok()?;
            return Some(RecoveryObjectName::Part {
                storage_id,
                slot,
                index,
            });
        }
        None
    }
}

impl fmt::Display for RecoveryObjectName {
    /// Formats the exact object name (the inverse of [`RecoveryObjectName::parse`]).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecoveryObjectName::Keyfile => f.write_str(KEYFILE_NAME),
            RecoveryObjectName::HowTo => f.write_str(HOW_TO_NAME),
            RecoveryObjectName::Root { storage_id, slot } => write!(
                f,
                "{INDEX_PREFIX}{}-{slot}-{ROOT_SUFFIX}",
                storage_id.as_hyphenated()
            ),
            RecoveryObjectName::Part {
                storage_id,
                slot,
                index,
            } => write!(
                f,
                "{INDEX_PREFIX}{}-{slot}-{index:0width$}",
                storage_id.as_hyphenated(),
                width = PART_DIGITS
            ),
        }
    }
}

/// Name of the root of `slot` for `storage_id`.
pub fn root_name(storage_id: Uuid, slot: Slot) -> String {
    RecoveryObjectName::Root { storage_id, slot }.to_string()
}

/// Name of part `index` of `slot` for `storage_id`. Fails when `index` does not
/// fit the three-digit part number.
pub fn part_name(storage_id: Uuid, slot: Slot, index: usize) -> RecoveryIndexResult<String> {
    if index >= MAX_PARTS {
        return Err(RecoveryIndexError::TooLarge(format!(
            "part {index} exceeds the maximum of {MAX_PARTS} parts"
        )));
    }
    Ok(RecoveryObjectName::Part {
        storage_id,
        slot,
        index,
    }
    .to_string())
}

/// The full storage key of a recovery object: `{user_id}/{name}`, the same shape
/// as chunk objects.
pub fn object_key(user_id: Uuid, name: &str) -> ObjectKey {
    ObjectKey::new(format!("{}/{name}", user_id.as_hyphenated()))
}

/// Parses a UUID only in its lowercase hyphenated form, so every storage id has
/// exactly one name.
fn parse_canonical_uuid(text: &str) -> Option<Uuid> {
    let id = Uuid::parse_str(text).ok()?;
    (id.as_hyphenated().to_string() == text).then_some(id)
}

/// Every kind of recovery name (keyfile, HOW-TO, roots, first and last part
/// of each slot). Storage adapter tests use this list too.
#[cfg(test)]
pub(crate) fn all_names_for_tests() -> Vec<String> {
    let s = Uuid::parse_str("0193a5b0-7c00-7000-8000-0000000000a1").unwrap();
    let mut names = vec![KEYFILE_NAME.to_string(), HOW_TO_NAME.to_string()];
    for slot in Slot::ALL {
        names.push(root_name(s, slot));
        names.push(part_name(s, slot, 0).unwrap());
        names.push(part_name(s, slot, MAX_PARTS - 1).unwrap());
    }
    names
}

/// Every kind of recovery object key, for storage adapter tests that check their
/// key rules accept all of them.
#[cfg(test)]
pub(crate) fn all_object_keys_for_tests() -> Vec<ObjectKey> {
    let user = Uuid::parse_str("0193a5b0-7c00-7000-8000-000000000070").unwrap();
    all_names_for_tests()
        .iter()
        .map(|name| object_key(user, name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage() -> Uuid {
        Uuid::parse_str("0193a5b0-7c00-7000-8000-0000000000a1").unwrap()
    }

    /// Each name type formats exactly as the spec says and parses back.
    #[test]
    fn names_format_and_parse_back() {
        let s = storage();
        assert_eq!(
            root_name(s, Slot::ALL[2]),
            "recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-2-root"
        );
        assert_eq!(
            part_name(s, Slot::ALL[1], 7).unwrap(),
            "recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-007"
        );
        for name in [
            RecoveryObjectName::Keyfile,
            RecoveryObjectName::HowTo,
            RecoveryObjectName::Root {
                storage_id: s,
                slot: Slot::ALL[0],
            },
            RecoveryObjectName::Part {
                storage_id: s,
                slot: Slot::ALL[2],
                index: 999,
            },
        ] {
            assert_eq!(RecoveryObjectName::parse(&name.to_string()), Some(name));
        }
    }

    /// Part numbers stop at 999: a 1000th part cannot be named.
    #[test]
    fn part_name_rejects_index_past_999() {
        assert!(part_name(storage(), Slot::ALL[0], MAX_PARTS).is_err());
    }

    /// Anything that is not exactly a recovery name is rejected, including the
    /// `name (1)` duplicates a browser download produces, uppercase UUIDs, slot 3,
    /// two- or four-digit parts and chunk object names.
    #[test]
    fn parser_rejects_near_misses() {
        let s = storage().as_hyphenated().to_string();
        for bad in [
            format!("recovery-v1-{s}-0-root (1)"),
            format!("recovery-v1-{}-0-root", s.to_uppercase()),
            format!("recovery-v1-{s}-3-root"),
            format!("recovery-v1-{s}-0-01"),
            format!("recovery-v1-{s}-0-0001"),
            format!("recovery-v1-{s}-0-+01"),
            format!("recovery-v1-{s}-0"),
            format!("recovery-v1-{}-0-root", s.replace('-', "")),
            format!("recovery-v2-{s}-0-root"),
            "recovery-key-v1 (1)".to_string(),
            "how-to-recover.txt".to_string(),
            "0d16e7219e635dc9b40c0a2cdf4884fdef9b286a4d36109887c5fa45fa388c1d".to_string(),
            "recovery-v1-é".to_string(),
            String::new(),
        ] {
            assert_eq!(RecoveryObjectName::parse(&bad), None, "{bad}");
        }
    }

    /// Every name is one portable path segment: ASCII letters, digits, `-` and
    /// `.`, no leading dot, well under the 255-byte file-name limit.
    #[test]
    fn names_are_portable_single_segments() {
        for name in all_names_for_tests() {
            assert!(!name.is_empty() && name.len() < 255, "{name}");
            assert!(!name.starts_with('.'), "{name}");
            assert!(
                name.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.'),
                "{name}"
            );
        }
    }

    /// The object key puts the name under the user's folder.
    #[test]
    fn object_key_is_user_scoped() {
        let user = Uuid::parse_str("0193a5b0-7c00-7000-8000-000000000070").unwrap();
        assert_eq!(
            object_key(user, KEYFILE_NAME).as_str(),
            "0193a5b0-7c00-7000-8000-000000000070/recovery-key-v1"
        );
    }
}
