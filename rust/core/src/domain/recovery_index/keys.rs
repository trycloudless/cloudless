//! The index encryption key, derived from the DEK.

use std::fmt;

use hkdf::Hkdf;
use sha2::Sha256;
use zeroize::Zeroizing;

use super::{
    HKDF_INFO,
    error::{RecoveryIndexError, RecoveryIndexResult},
};
use crate::domain::dek::Dek;

/// Key material for the recovery index: `HKDF-SHA256(DEK, "cloudless-recovery-index-v1")`.
///
/// A separate label from every other DEK-derived key (content, metadata, blind
/// index, chunk v2, chunk id), so the index key can never decrypt a chunk or a
/// name and vice versa.
#[derive(Clone)]
pub struct RecoveryIndexKeys {
    pub(super) index_key: Zeroizing<[u8; 32]>,
}

impl fmt::Debug for RecoveryIndexKeys {
    /// Never prints key bytes.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryIndexKeys { .. }")
    }
}

impl RecoveryIndexKeys {
    /// Derives the index key from the account's DEK (no salt, info label above).
    pub fn derive(dek: &Dek) -> RecoveryIndexResult<Self> {
        let hkdf = Hkdf::<Sha256>::new(None, &dek.key[..]);
        let mut index_key = Zeroizing::new([0u8; 32]);
        hkdf.expand(HKDF_INFO, &mut index_key[..])
            .map_err(|_| RecoveryIndexError::Crypto("HKDF expand failed for the index key"))?;
        Ok(Self { index_key })
    }
}
