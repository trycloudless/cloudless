//! The keyfile `recovery-key-v1`: the DEK wrapped by the recovery key.
//!
//! ```json
//! {"format":1,"user_id":"...","algorithm":"Aes256Gcm","nonce":"<base64>","wrapped_dek":"<base64>"}
//! ```
//!
//! `nonce` and `wrapped_dek` are copied unchanged from the account's recovery row
//! in `encrypted_deks` (AES-256-GCM, no AAD, 12-byte nonce, 32-byte DEK + 16-byte
//! tag). The recovery key is `HKDF-SHA256(recovery secret, "cloudless-recovery-v1")`
//! (see `domain::recovery_key`). There is no password wrap and no salt: the
//! password-wrapped DEK is never written to storage, because a storage attacker
//! could brute-force the password offline.
//!
//! `user_id` is informational and not authenticated by the wrap; readers confirm
//! it against the decrypted index body.

use api_types::common::EncryptionAlgorithm;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{
    FORMAT_V1, NONCE_LEN, TAG_LEN,
    error::{RecoveryIndexError, RecoveryIndexResult},
};
use crate::{
    domain::{dek::Dek, recovery_key::RecoveryKey},
    model::base::EncryptedData,
};

/// The only algorithm name a v1 keyfile may carry.
const KEYFILE_ALGORITHM: &str = "Aes256Gcm";
/// Length of a wrapped DEK: 32 key bytes plus the tag.
const WRAPPED_DEK_LEN: usize = 32 + TAG_LEN;

/// A parsed, shape-checked keyfile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryKeyfile {
    pub user_id: Uuid,
    pub nonce: [u8; NONCE_LEN],
    pub wrapped_dek: Vec<u8>,
}

/// The keyfile JSON. `format` and `algorithm` are kept as raw values so an
/// unknown one is reported, not silently mis-parsed. Unknown fields are ignored.
#[derive(Debug, Serialize, Deserialize)]
struct KeyfileJson {
    format: u32,
    user_id: Uuid,
    algorithm: String,
    nonce: String,
    wrapped_dek: String,
}

impl RecoveryKeyfile {
    /// Builds the keyfile from the account's recovery-wrapped DEK row (the
    /// `encrypted_deks` row of key type `recovery`, decoded from base64). Refuses
    /// a row whose shape is not an AES-256-GCM wrap of a 32-byte key.
    pub fn from_recovery_row(user_id: Uuid, row: &EncryptedData) -> RecoveryIndexResult<Self> {
        // Exhaustive on purpose: a new algorithm variant must be handled here
        // before it can reach a keyfile.
        let EncryptionAlgorithm::Aes256Gcm = row.algorithm;
        Self::checked(user_id, &row.nonce, row.ciphertext.clone())
    }

    /// Serialises the keyfile to its JSON bytes.
    pub fn to_json(&self) -> RecoveryIndexResult<Vec<u8>> {
        let json = KeyfileJson {
            format: u32::from(FORMAT_V1),
            user_id: self.user_id,
            algorithm: KEYFILE_ALGORITHM.to_string(),
            nonce: STANDARD.encode(self.nonce),
            wrapped_dek: STANDARD.encode(&self.wrapped_dek),
        };
        serde_json::to_vec_pretty(&json).map_err(|e| RecoveryIndexError::json("keyfile", &e))
    }

    /// Parses keyfile JSON. Unknown `format` or `algorithm` is refused with an
    /// "update the tool" error; a wrong-sized nonce or wrapped key is refused.
    pub fn from_json(bytes: &[u8]) -> RecoveryIndexResult<Self> {
        let json: KeyfileJson =
            serde_json::from_slice(bytes).map_err(|e| RecoveryIndexError::json("keyfile", &e))?;
        if json.format != u32::from(FORMAT_V1) {
            return Err(RecoveryIndexError::UnsupportedFormat(json.format));
        }
        if json.algorithm != KEYFILE_ALGORITHM {
            return Err(RecoveryIndexError::UnsupportedAlgorithm(json.algorithm));
        }
        let nonce = STANDARD
            .decode(json.nonce.as_bytes())
            .map_err(|_| RecoveryIndexError::InvalidBase64 { what: "keyfile" })?;
        let wrapped_dek = STANDARD
            .decode(json.wrapped_dek.as_bytes())
            .map_err(|_| RecoveryIndexError::InvalidBase64 { what: "keyfile" })?;
        Self::checked(json.user_id, &nonce, wrapped_dek)
    }

    /// Unwraps the DEK with the recovery key. A wrong key (or a changed byte)
    /// fails authentication.
    pub fn unwrap_dek(&self, recovery_key: &RecoveryKey) -> RecoveryIndexResult<Dek> {
        let blob = EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: self.nonce.to_vec(),
            ciphertext: self.wrapped_dek.clone(),
        };
        // Lengths were checked on construction, so `decrypt_dek` cannot see a
        // malformed nonce or a plaintext that is not 32 bytes.
        recovery_key
            .decrypt_dek(&blob)
            .map_err(|_| RecoveryIndexError::AuthenticationFailed)
    }

    /// Checks nonce and wrapped key lengths and builds the keyfile.
    fn checked(user_id: Uuid, nonce: &[u8], wrapped_dek: Vec<u8>) -> RecoveryIndexResult<Self> {
        let nonce: [u8; NONCE_LEN] = nonce
            .try_into()
            .map_err(|_| RecoveryIndexError::InvalidKeyfile("nonce must be 12 bytes"))?;
        if wrapped_dek.len() != WRAPPED_DEK_LEN {
            return Err(RecoveryIndexError::InvalidKeyfile(
                "wrapped key must be 48 bytes",
            ));
        }
        Ok(Self {
            user_id,
            nonce,
            wrapped_dek,
        })
    }
}
