//! Opening the backup: the key file, then one recovery index per storage.
//!
//! Slot choice follows `docs/recovery-format.md` §8: read the three roots, try
//! the valid slots from the newest `generated_at` to the oldest, and use the
//! first whose parts all match and assemble. A slot that fails is skipped with
//! a one-line reason, so an older slot is never used silently.

use std::{fs, io::Read, path::Path};

use chrono::{DateTime, Utc};
use cloudless_core::domain::{
    dek::Dek,
    derived_keys::DerivedKeys,
    recovery_index::{
        MAX_OBJECT_LEN, RecoveryIndexBody, RecoveryIndexError, RecoveryIndexKeys,
        RecoveryIndexRoot, RecoveryKeyfile, Slot, SlotState, assemble, decode_root, read_order,
        root_name,
    },
    recovery_key::{RecoveryKey, RecoverySecret},
};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{discovery::Discovery, error::FatalError};

/// Largest `recovery-key-v1` read. A key file is a few hundred bytes.
const MAX_KEYFILE_BYTES: u64 = 64 * 1024;

/// The unlocked account: its id and keys.
pub struct Account {
    /// The account id from the key file (checked against every index body).
    pub user_id: Uuid,
    /// The account's data encryption key.
    pub dek: Dek,
    /// The recovery index key.
    pub index_keys: RecoveryIndexKeys,
    /// The key that decrypts file names and source folders.
    pub metadata_key: Zeroizing<[u8; 32]>,
}

impl std::fmt::Debug for Account {
    /// Never prints key material.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Account")
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}

/// Why one slot (or one copy of its root) was not used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotNote {
    pub slot: Slot,
    pub reason: String,
}

/// The index a storage was opened with.
#[derive(Debug)]
pub struct OpenedIndex {
    pub slot: Slot,
    pub body: RecoveryIndexBody,
    /// Slots tried before this one, with the reason each was skipped.
    pub notes: Vec<SlotNote>,
}

/// The outcome for one storage.
#[derive(Debug)]
pub enum StorageIndex {
    Opened(OpenedIndex),
    /// No slot was usable. `ours` is true when at least one root authenticated
    /// with this account's key: the index is this account's and damaged. When
    /// false the objects most likely belong to another account.
    Unusable {
        notes: Vec<SlotNote>,
        ours: bool,
    },
}

/// One storage found in the folders.
#[derive(Debug)]
pub struct StorageResult {
    pub storage_id: Uuid,
    pub index: StorageIndex,
}

/// Reads at most `limit` bytes of `path`; a larger file is an error.
pub fn read_limited(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "file is larger than any recovery object",
        ));
    }
    Ok(bytes)
}

/// Unlocks the account with the recovery key.
///
/// Tries every `recovery-key-v1` copy (several accounts or several downloads
/// may be mixed) and uses the first one the key opens. If copies parse but none
/// opens, the key is wrong.
pub fn open_account(discovery: &Discovery, secret: &RecoverySecret) -> Result<Account, FatalError> {
    let keyfiles = discovery.keyfiles();
    if keyfiles.is_empty() {
        return Err(if discovery.is_empty() {
            FatalError::NothingFound
        } else {
            FatalError::NoKeyfile
        });
    }
    let recovery_key =
        RecoveryKey::derive(secret).map_err(|e| FatalError::Crypto(e.to_string()))?;
    let mut parsed_any = false;
    let mut last_problem: Option<String> = None;
    for path in keyfiles {
        let keyfile = match read_limited(path, MAX_KEYFILE_BYTES)
            .map_err(|e| e.to_string())
            .and_then(|bytes| RecoveryKeyfile::from_json(&bytes).map_err(|e| describe(&e)))
        {
            Ok(keyfile) => keyfile,
            Err(problem) => {
                last_problem = Some(problem);
                continue;
            }
        };
        parsed_any = true;
        if let Ok(dek) = keyfile.unwrap_dek(&recovery_key) {
            return account_from(keyfile.user_id, dek);
        }
    }
    if parsed_any {
        Err(FatalError::WrongKey)
    } else {
        Err(FatalError::Keyfile(
            last_problem.unwrap_or_else(|| "no readable copy".to_string()),
        ))
    }
}

/// Derives the index and metadata keys from the unwrapped DEK.
fn account_from(user_id: Uuid, dek: Dek) -> Result<Account, FatalError> {
    let index_keys =
        RecoveryIndexKeys::derive(&dek).map_err(|e| FatalError::Crypto(e.to_string()))?;
    let derived = DerivedKeys::derive(&dek).map_err(|e| FatalError::Crypto(e.to_string()))?;
    Ok(Account {
        user_id,
        dek,
        index_keys,
        metadata_key: derived.metadata_key,
    })
}

/// A one-line reason for a format error. Errors that need a newer tool already
/// say so (`UPDATE_TOOL_HINT`).
fn describe(error: &RecoveryIndexError) -> String {
    error.to_string()
}

/// Opens the index of `storage_id`: the newest slot that authenticates and
/// assembles, falling back to older slots with a note for each skipped one.
pub fn open_storage(discovery: &Discovery, account: &Account, storage_id: Uuid) -> StorageResult {
    let mut notes = Vec::new();
    let mut states = [SlotState::Missing; 3];
    let mut roots: Vec<Vec<RecoveryIndexRoot>> = vec![Vec::new(), Vec::new(), Vec::new()];

    for (i, slot) in Slot::ALL.into_iter().enumerate() {
        let name = root_name(storage_id, slot);
        let candidates = discovery.index_candidates(&name);
        if candidates.is_empty() {
            continue;
        }
        for path in candidates {
            let decoded = read_limited(path, MAX_OBJECT_LEN as u64)
                .map_err(|e| format!("root could not be read: {e}"))
                .and_then(|bytes| {
                    decode_root(&account.index_keys, &name, &bytes)
                        .map_err(|e| format!("root: {}", describe(&e)))
                });
            match decoded {
                Ok(root) => roots[i].push(root),
                Err(reason) => notes.push(SlotNote { slot, reason }),
            }
        }
        // Several valid copies of one root (a re-download) are tried newest first.
        roots[i].sort_by_key(|root| std::cmp::Reverse(root.generated_at));
        states[i] = match roots[i].first() {
            Some(root) => SlotState::Valid {
                generated_at: root.generated_at,
            },
            None => SlotState::Invalid,
        };
    }
    let ours = roots.iter().any(|r| !r.is_empty());

    for slot in read_order(&states) {
        for root in &roots[usize::from(slot.index())] {
            match assemble_slot(discovery, account, root) {
                Ok(body) => {
                    return StorageResult {
                        storage_id,
                        index: StorageIndex::Opened(OpenedIndex { slot, body, notes }),
                    };
                }
                Err(reason) => notes.push(SlotNote { slot, reason }),
            }
        }
    }
    StorageResult {
        storage_id,
        index: StorageIndex::Unusable { notes, ours },
    }
}

/// Finds the parts of `root` (the copy whose SHA-256 the root lists), then
/// decrypts and assembles the body and checks it belongs to this account.
fn assemble_slot(
    discovery: &Discovery,
    account: &Account,
    root: &RecoveryIndexRoot,
) -> Result<RecoveryIndexBody, String> {
    let mut parts: Vec<Vec<u8>> = Vec::with_capacity(root.part_count());
    for (index, expected) in root.part_sha256.iter().enumerate() {
        let name = root.part_name(index).map_err(|e| describe(&e))?;
        let candidates = discovery.index_candidates(&name);
        if candidates.is_empty() {
            return Err(format!("part {index} is missing"));
        }
        let found = candidates.into_iter().find_map(|path| {
            read_limited(path, MAX_OBJECT_LEN as u64)
                .ok()
                .filter(|bytes| Sha256::digest(bytes).as_slice() == expected.as_slice())
        });
        match found {
            Some(bytes) => parts.push(bytes),
            None => {
                return Err(format!(
                    "part {index} does not match the root (stale or damaged)"
                ));
            }
        }
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    let body = assemble(&account.index_keys, root, &refs).map_err(|e| describe(&e))?;
    if body.user_id != account.user_id {
        return Err("the index belongs to another account".to_string());
    }
    Ok(body)
}

/// When a storage index was generated, for display.
pub fn generated_at(index: &OpenedIndex) -> DateTime<Utc> {
    index.body.generated_at
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use chrono::TimeZone;
    use cloudless_core::domain::recovery_index::{EncodedIndex, IndexConfig, IndexDevice, encode};

    use super::*;

    /// A test account: a fresh DEK, recovery secret and the key file.
    struct Fixture {
        dir: tempfile::TempDir,
        user_id: Uuid,
        storage_id: Uuid,
        dek: Dek,
        secret: RecoverySecret,
    }

    impl Fixture {
        /// Writes the key file for a new account into a temp folder.
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let user_id = Uuid::now_v7();
            let dek = Dek::generate().expect("dek");
            let secret = RecoverySecret::generate().expect("secret");
            let row = RecoveryKey::derive(&secret)
                .expect("rk")
                .encrypt_dek(&dek)
                .expect("wrap");
            let keyfile = RecoveryKeyfile::from_recovery_row(user_id, &row).expect("keyfile");
            fs::write(
                dir.path().join("recovery-key-v1"),
                keyfile.to_json().expect("json"),
            )
            .expect("write keyfile");
            Self {
                dir,
                user_id,
                storage_id: Uuid::now_v7(),
                dek,
                secret,
            }
        }

        /// A small valid body generated at `hour`:00 on a fixed day.
        fn body(&self, hour: u32, user_id: Uuid) -> RecoveryIndexBody {
            let device_id = Uuid::now_v7();
            RecoveryIndexBody {
                user_id,
                storage_id: self.storage_id,
                generated_at: Utc
                    .with_ymd_and_hms(2026, 12, 1, hour, 0, 0)
                    .single()
                    .expect("time"),
                skipped_versions: 0,
                devices: vec![IndexDevice {
                    id: device_id,
                    display_name: Some(format!("device-{hour}")),
                    platform: "macos".into(),
                }],
                configs: vec![IndexConfig {
                    id: Uuid::now_v7(),
                    device_id,
                    display_name: "Docs".into(),
                    encrypted_source_dir: vec![1; 20],
                    source_dir_nonce: vec![2; 12],
                }],
                chunks: vec![],
                versions: vec![],
            }
        }

        /// Encodes `body` into `slot` and writes its objects; returns the root path.
        fn write_slot(&self, body: &RecoveryIndexBody, slot: Slot) -> PathBuf {
            let keys = RecoveryIndexKeys::derive(&self.dek).expect("keys");
            let EncodedIndex { parts, root, .. } = encode(&keys, body, slot).expect("encode");
            for part in parts {
                fs::write(self.dir.path().join(&part.name), &part.bytes).expect("part");
            }
            let root_path = self.dir.path().join(&root.name);
            fs::write(&root_path, &root.bytes).expect("root");
            root_path
        }

        /// Scans the folder and unlocks the account.
        fn open(&self) -> (Discovery, Account) {
            let discovery = Discovery::scan(&[self.dir.path().to_path_buf()]).expect("scan");
            let account = open_account(&discovery, &self.secret).expect("open");
            (discovery, account)
        }
    }

    /// With two good slots, the newer one (by `generated_at`, not slot number)
    /// is used.
    #[test]
    fn picks_the_newest_valid_slot() {
        let f = Fixture::new();
        f.write_slot(&f.body(9, f.user_id), Slot::ALL[2]);
        f.write_slot(&f.body(5, f.user_id), Slot::ALL[0]);
        let (d, account) = f.open();
        assert_eq!(account.user_id, f.user_id);
        let StorageIndex::Opened(opened) = open_storage(&d, &account, f.storage_id).index else {
            panic!("storage should open");
        };
        assert_eq!(opened.slot, Slot::ALL[2]);
        assert!(opened.notes.is_empty());
    }

    /// A truncated newest root is skipped with a reason and the older slot is
    /// used: never silently.
    #[test]
    fn falls_back_when_the_newest_root_is_corrupt() {
        let f = Fixture::new();
        f.write_slot(&f.body(5, f.user_id), Slot::ALL[0]);
        let newest = f.write_slot(&f.body(9, f.user_id), Slot::ALL[1]);
        let bytes = fs::read(&newest).expect("read");
        fs::write(&newest, &bytes[..bytes.len() / 2]).expect("truncate");

        let (d, account) = f.open();
        let StorageIndex::Opened(opened) = open_storage(&d, &account, f.storage_id).index else {
            panic!("older slot should open");
        };
        assert_eq!(opened.slot, Slot::ALL[0]);
        assert_eq!(opened.notes.len(), 1);
        assert_eq!(opened.notes[0].slot, Slot::ALL[1]);
    }

    /// A newest slot whose part is missing falls back the same way.
    #[test]
    fn falls_back_when_a_part_is_missing() {
        let f = Fixture::new();
        f.write_slot(&f.body(5, f.user_id), Slot::ALL[0]);
        f.write_slot(&f.body(9, f.user_id), Slot::ALL[1]);
        let part = f.dir.path().join(
            cloudless_core::domain::recovery_index::part_name(f.storage_id, Slot::ALL[1], 0)
                .expect("name"),
        );
        fs::remove_file(part).expect("remove part");

        let (d, account) = f.open();
        let StorageIndex::Opened(opened) = open_storage(&d, &account, f.storage_id).index else {
            panic!("older slot should open");
        };
        assert_eq!(opened.slot, Slot::ALL[0]);
        assert!(opened.notes[0].reason.contains("part 0 is missing"));
    }

    /// When every slot is damaged the storage is unusable, and marked as this
    /// account's because a root authenticated.
    #[test]
    fn no_usable_slot_is_reported() {
        let f = Fixture::new();
        f.write_slot(&f.body(5, f.user_id), Slot::ALL[0]);
        let part = f.dir.path().join(
            cloudless_core::domain::recovery_index::part_name(f.storage_id, Slot::ALL[0], 0)
                .expect("name"),
        );
        fs::write(part, b"garbage").expect("damage part");

        let (d, account) = f.open();
        let StorageIndex::Unusable { notes, ours } = open_storage(&d, &account, f.storage_id).index
        else {
            panic!("must not open");
        };
        assert!(ours);
        assert_eq!(notes.len(), 1);
    }

    /// An index whose body names another account is refused even though it
    /// decrypts (the key file's `user_id` is not authenticated by itself).
    #[test]
    fn body_of_another_account_is_refused() {
        let f = Fixture::new();
        f.write_slot(&f.body(5, Uuid::now_v7()), Slot::ALL[0]);
        let (d, account) = f.open();
        let StorageIndex::Unusable { notes, .. } = open_storage(&d, &account, f.storage_id).index
        else {
            panic!("must not open");
        };
        assert!(notes[0].reason.contains("another account"));
    }

    /// A different recovery key is reported as a wrong key.
    #[test]
    fn wrong_key_is_reported() {
        let f = Fixture::new();
        let d = Discovery::scan(&[f.dir.path().to_path_buf()]).expect("scan");
        let other = RecoverySecret::generate().expect("secret");
        assert!(matches!(
            open_account(&d, &other),
            Err(FatalError::WrongKey)
        ));
    }

    /// A key file that is not JSON is reported as unreadable, not as a wrong key.
    #[test]
    fn unreadable_keyfile_is_reported() {
        let f = Fixture::new();
        fs::write(f.dir.path().join("recovery-key-v1"), b"not json").expect("write");
        let d = Discovery::scan(&[f.dir.path().to_path_buf()]).expect("scan");
        assert!(matches!(
            open_account(&d, &f.secret),
            Err(FatalError::Keyfile(_))
        ));
    }

    /// With two key files (two accounts in one download), the one the key
    /// opens is used, whatever the order.
    #[test]
    fn uses_the_keyfile_the_key_opens() {
        let f = Fixture::new();
        let other = Fixture::new();
        fs::create_dir(f.dir.path().join("aaa")).expect("mkdir");
        fs::copy(
            other.dir.path().join("recovery-key-v1"),
            f.dir.path().join("aaa/recovery-key-v1"),
        )
        .expect("copy");
        let (_, account) = f.open();
        assert_eq!(account.user_id, f.user_id);
    }
}
