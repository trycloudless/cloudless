//! Checks that an encryption key belongs to the signed-in account by trying it on
//! the account's own encrypted records.
//!
//! The server stores no key check value, so the only way to tell, without the
//! password, whether a key is the account's is to decrypt something the account
//! has stored: a backup folder's settings (metadata key) or a storage's settings
//! (the key itself). Used where a key comes from somewhere other than the server's
//! password or recovery record (biometric unlock), before it is kept in memory.

use api_types::{backup_config::BackupConfigWithRemoteStorage, common::Base64EncryptedData};
use tracing::{info, warn};

use crate::{
    applications::{
        backup::backup_config::decrypt_backup_config_with_storage, config::env::ConfigEnv,
    },
    domain::{dek::Dek, derived_keys::DerivedKeys},
    model::base::{AppResult, EncryptedData},
    ports::api::{
        backup_config_api_port::BackupConfigApiPort, remote_storage_api_port::RemoteStorageApiPort,
    },
};

/// How many storages are fetched one by one when the account has storages but no
/// backup folders. One readable record is enough; trying a few allows for a
/// storage whose settings do not decrypt.
const MAX_STORAGES_PROBED: usize = 3;

/// The outcome of trying a key on the account's records.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyCheck {
    /// The account has no encrypted records yet, so there is nothing to compare
    /// with. The caller relies on its other checks (e.g. the owner binding).
    NoRecords,
    /// At least one of the account's records decrypted with the key.
    Matches,
    /// The account has records and none of them decrypted with the key. The
    /// caller does not cache the key.
    DoesNotMatch,
}

/// Judges a key against records already fetched from the server.
///
/// Rule: with no records there is nothing to compare (`NoRecords`); otherwise the
/// key matches when at least one record decrypts. "At least one" rather than
/// "all", so the account's key matches even when one record is unreadable
/// (unreadable records are listed and skipped elsewhere).
pub fn judge_key(
    configs: &[BackupConfigWithRemoteStorage],
    storage_configs: &[Base64EncryptedData],
    dek: &Dek,
    derived_keys: &DerivedKeys,
) -> KeyCheck {
    if configs.is_empty() && storage_configs.is_empty() {
        return KeyCheck::NoRecords;
    }
    let config_matches = configs.iter().any(|c| {
        decrypt_backup_config_with_storage(c.clone(), &derived_keys.metadata_key).is_ok()
            || storage_blob_matches(&c.config, dek)
    });
    let storage_matches = storage_configs.iter().any(|b| storage_blob_matches(b, dek));
    if config_matches || storage_matches {
        KeyCheck::Matches
    } else {
        KeyCheck::DoesNotMatch
    }
}

/// True when a storage settings blob decrypts with the key.
fn storage_blob_matches(blob: &Base64EncryptedData, dek: &Dek) -> bool {
    EncryptedData::try_from(blob.clone())
        .map(|b| dek.can_decrypt(&b))
        .unwrap_or(false)
}

/// Fetches the signed-in account's records and judges the key with [`judge_key`].
///
/// Backup folders (all devices of the account) are tried first. Only when there
/// are none are up to [`MAX_STORAGES_PROBED`] storages fetched and tried. A
/// server error is returned as an error, distinct from `NoRecords`; the caller
/// then does not cache the key.
pub async fn check_key_against_account<E: ConfigEnv>(
    env: &E,
    dek: &Dek,
    derived_keys: &DerivedKeys,
) -> AppResult<KeyCheck> {
    let configs = env.backup_config_api().list_all().await?.list;

    let mut storage_configs = Vec::new();
    if configs.is_empty() {
        let storages = env.remote_storage_api().list().await?.list;
        for summary in storages.into_iter().take(MAX_STORAGES_PROBED) {
            let resp = env
                .remote_storage_api()
                .get_by_id(api_types::remote_storage::GetRemoteStorageRequest { id: summary.id })
                .await?;
            storage_configs.push(resp.storage.config);
        }
    }

    let outcome = judge_key(&configs, &storage_configs, dek, derived_keys);
    match outcome {
        KeyCheck::DoesNotMatch => warn!(
            folders = configs.len(),
            storages = storage_configs.len(),
            "Key does not decrypt any of the account's records"
        ),
        _ => info!(?outcome, "Key checked against the account's records"),
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    //! Tests for the key check: a key matches only when it decrypts the account's
    //! own records. These tests build real encrypted records with one key and
    //! check them with the same key and with another.
    use super::*;
    use crate::{
        adapters::aes_gcm_encryptor::AesGcmEncryptor,
        applications::backup::backup_config::test_support::server_record, ports::Encryptor,
    };
    use zeroize::Zeroizing;

    /// A DEK made of one repeated byte, so tests can name "my key" / "other key".
    fn dek(byte: u8) -> Dek {
        Dek {
            key: Zeroizing::new([byte; 32]),
        }
    }

    /// A storage settings blob encrypted with `key`, as the app stores it.
    fn storage_blob(key: &Dek) -> Base64EncryptedData {
        AesGcmEncryptor::new(key)
            .unwrap()
            .encrypt(b"{\"bucket\":\"b\"}")
            .unwrap()
            .into()
    }

    /// A backup folder record whose settings and storage are both encrypted with `key`.
    fn folder(key: &Dek) -> BackupConfigWithRemoteStorage {
        let keys = DerivedKeys::derive(key).unwrap();
        server_record("Docs", &keys, key)
    }

    /// A new account (no folders, no storages) has nothing to compare against.
    #[test]
    fn no_records_is_no_records() {
        let k = dek(1);
        let keys = DerivedKeys::derive(&k).unwrap();
        assert_eq!(judge_key(&[], &[], &k, &keys), KeyCheck::NoRecords);
    }

    /// The account's own key decrypts its folder: accepted.
    #[test]
    fn own_key_matches_folder() {
        let mine = dek(1);
        let keys = DerivedKeys::derive(&mine).unwrap();
        assert_eq!(
            judge_key(&[folder(&mine)], &[], &mine, &keys),
            KeyCheck::Matches
        );
    }

    /// A key that decrypts none of the account's folders does not match.
    #[test]
    fn key_matching_no_folder_does_not_match() {
        let mine = dek(1);
        let theirs = dek(2);
        let their_keys = DerivedKeys::derive(&theirs).unwrap();
        let records = vec![folder(&mine), folder(&mine)];
        assert_eq!(
            judge_key(&records, &[], &theirs, &their_keys),
            KeyCheck::DoesNotMatch
        );
    }

    /// The same rule applies when the account only has a storage (no folder
    /// yet): a key that doesn't decrypt it does not match.
    #[test]
    fn key_matching_no_storage_does_not_match() {
        let mine = dek(1);
        let theirs = dek(2);
        let their_keys = DerivedKeys::derive(&theirs).unwrap();
        assert_eq!(
            judge_key(&[], &[storage_blob(&mine)], &theirs, &their_keys),
            KeyCheck::DoesNotMatch
        );
        let my_keys = DerivedKeys::derive(&mine).unwrap();
        assert_eq!(
            judge_key(&[], &[storage_blob(&mine)], &mine, &my_keys),
            KeyCheck::Matches
        );
    }

    /// The account's own key matches when its folders include an unreadable one.
    #[test]
    fn own_key_matches_alongside_unreadable_record() {
        let mine = dek(1);
        let theirs = dek(2);
        let keys = DerivedKeys::derive(&mine).unwrap();
        let records = vec![folder(&theirs), folder(&mine)];
        assert_eq!(judge_key(&records, &[], &mine, &keys), KeyCheck::Matches);
    }
}
