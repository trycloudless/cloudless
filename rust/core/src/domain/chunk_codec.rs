//! Reading chunk objects in either format, and the read rule that picks one.
//!
//! Two chunk object formats exist in storage:
//!
//! - **Legacy**: the object is raw AES-256-GCM ciphertext (raw DEK, no AAD) of the
//!   zstd-compressed plaintext. The nonce is only in the chunk's DB row
//!   (`storage_meta.encryption`), and `chunks.hash` is the plaintext SHA-256.
//! - **v2** (see [`crate::domain::chunk_format_v2`]): the object carries its own
//!   header and nonce, and the DB row has `encryption: None`.
//!
//! # Read rule
//!
//! The DB row (PostgreSQL is the source of truth) decides first; the object's
//! bytes only decide when the row allows both:
//!
//! 1. **Row has no encryption metadata** → v2 only. Anything that does not open
//!    as v2 is an integrity error (there is no nonce to try the legacy reader with).
//! 2. **Row has a nonce and the object starts with `"CLv2"`** → try v2 first. A
//!    stale-object re-upload writes the complete v2 object before it patches the
//!    row, so for a while the row can still hold an old nonce while the object is
//!    already v2: the header wins. If the v2 path fails, fall back to legacy with
//!    the row's nonce, because a legacy ciphertext can start with the same four
//!    bytes by chance. If both fail, the error reports both.
//! 3. **Row has a nonce and no magic** → legacy only.
//!
//! Every path ends with the plaintext checked against the row's chunk id
//! (`chunks.hash`): plain SHA-256 for legacy, the scheme named in the header
//! for v2. Nothing is returned unverified.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit},
};
use api_types::{chunk::ChunkEncryptionMeta, common::EncryptionAlgorithm};
use sha2::{Digest, Sha256};
use tracing::{debug, warn};

use crate::{
    domain::{
        chunk_format_v2::{
            CHUNK_ID_LEN, ChunkCompression, ChunkFormatError, ChunkHeaderV2, ChunkKeysV2,
            NONCE_LEN, open_chunk_v2,
        },
        dek::Dek,
    },
    model::{app_error::AppError, base::AppResult},
    ports::Compressor,
};

/// Which reader produced a plaintext. Used for logs and tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkObjectFormat {
    /// Raw ciphertext with the nonce in the DB row.
    Legacy,
    /// Self-describing v2 object.
    V2,
}

/// A chunk that was decrypted, decompressed and matched against its chunk id.
#[derive(Debug)]
pub struct ReadChunk {
    /// The original chunk bytes.
    pub plaintext: Vec<u8>,
    /// The format the object turned out to be in.
    pub format: ChunkObjectFormat,
}

/// Why a chunk object could not be read. Every variant is an integrity failure:
/// retrying the same bytes cannot fix it.
#[derive(Debug, thiserror::Error)]
pub enum ChunkReadError {
    /// The v2 reader rejected the object (not v2, damaged, too new, wrong key).
    #[error("{0}")]
    Format(#[from] ChunkFormatError),
    /// The row has no encryption metadata and the object is not a v2 object.
    #[error("has no encryption metadata and is not a v2 object")]
    NoEncryptionMetadata,
    /// The row's chunk id is not 32 bytes, so it cannot name a v2 object.
    #[error("chunk id has {0} bytes, expected 32")]
    BadChunkIdLength(usize),
    /// The row's nonce is not a 12-byte AES-GCM nonce.
    #[error("stored nonce has {0} bytes, expected 12")]
    BadNonceLength(usize),
    /// Legacy AES-GCM authentication failed (wrong key, wrong nonce or modified).
    #[error("could not be decrypted")]
    Decrypt,
    /// The decrypted bytes are not valid zstd.
    #[error("could not be decompressed")]
    Decompress(#[source] AppError),
    /// The plaintext does not match the chunk id in the row.
    #[error("hash mismatch: expected {expected}")]
    HashMismatch { expected: String },
    /// Rule 2: the object starts with the v2 magic, the v2 reader failed and the
    /// legacy reader failed too.
    #[error("not readable as v2 ({v2}) or as legacy ({legacy})")]
    BothFailed {
        v2: Box<ChunkReadError>,
        legacy: Box<ChunkReadError>,
    },
}

impl ChunkReadError {
    /// True when the object uses a format feature this app does not know. For
    /// [`ChunkReadError::BothFailed`] this follows the v2 side: an object with the
    /// magic and an unknown version is far more likely to be a newer v2 object
    /// than a legacy one.
    pub fn needs_newer_app(&self) -> bool {
        match self {
            ChunkReadError::Format(e) => e.needs_newer_app(),
            ChunkReadError::BothFailed { v2, .. } => v2.needs_newer_app(),
            _ => false,
        }
    }
}

/// Both chunk readers for one DEK, plus the keyed chunk id.
///
/// Built once per file or job from the unlocked DEK. Holds the legacy cipher
/// (raw DEK) and the v2 keys (derived from the DEK), never the DEK itself.
#[derive(Clone)]
pub struct ChunkCodec {
    /// AES-256-GCM keyed with the raw DEK: the legacy chunk cipher.
    legacy: Aes256Gcm,
    /// The v2 chunk key and chunk id key.
    v2: ChunkKeysV2,
}

impl std::fmt::Debug for ChunkCodec {
    /// Never prints key material.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChunkCodec { .. }")
    }
}

impl ChunkCodec {
    /// Builds both readers from the account DEK.
    pub fn new(dek: &Dek) -> AppResult<Self> {
        Ok(Self {
            legacy: Aes256Gcm::new_from_slice(&dek.key[..])?,
            v2: ChunkKeysV2::derive(dek)?,
        })
    }

    /// The v2 keys, for writers that seal v2 objects.
    pub fn v2_keys(&self) -> &ChunkKeysV2 {
        &self.v2
    }

    /// Reads one chunk object following the read rule in the module docs.
    ///
    /// `expected_id` is the row's `chunks.hash` and `row_encryption` its
    /// `storage_meta.encryption`. The result has been checked against
    /// `expected_id`.
    pub fn read(
        &self,
        compressor: &dyn Compressor,
        object: &[u8],
        expected_id: &[u8],
        row_encryption: Option<&ChunkEncryptionMeta>,
    ) -> Result<ReadChunk, ChunkReadError> {
        let Some(meta) = row_encryption else {
            // Rule 1: only a v2 object can be read without a nonce in the row.
            if !ChunkHeaderV2::has_magic(object) {
                return Err(ChunkReadError::NoEncryptionMetadata);
            }
            return self.read_v2(compressor, object, expected_id);
        };
        if ChunkHeaderV2::has_magic(object) {
            // Rule 2: header first, legacy as the fallback.
            match self.read_v2(compressor, object, expected_id) {
                Ok(read) => {
                    warn!(
                        "Chunk row still holds a legacy nonce but the object is v2 \
                         (re-uploaded before the row was patched); using the object header"
                    );
                    return Ok(read);
                }
                Err(v2_error) => {
                    debug!(error = %v2_error, "Object starts with the v2 magic but is not v2; trying the legacy reader");
                    return self
                        .read_legacy(compressor, object, expected_id, meta)
                        .map_err(|legacy_error| ChunkReadError::BothFailed {
                            v2: Box::new(v2_error),
                            legacy: Box::new(legacy_error),
                        });
                }
            }
        }
        // Rule 3.
        self.read_legacy(compressor, object, expected_id, meta)
    }

    /// The v2 reader: parse and authenticate, decompress, then check the
    /// plaintext against `expected_id` under the header's id scheme.
    fn read_v2(
        &self,
        compressor: &dyn Compressor,
        object: &[u8],
        expected_id: &[u8],
    ) -> Result<ReadChunk, ChunkReadError> {
        let chunk_id: &[u8; CHUNK_ID_LEN] = expected_id
            .try_into()
            .map_err(|_| ChunkReadError::BadChunkIdLength(expected_id.len()))?;
        let opened = open_chunk_v2(&self.v2, chunk_id, object)?;
        let plaintext = match opened.header.compression {
            ChunkCompression::Zstd => compressor
                .decompress(&opened.compressed)
                .map_err(ChunkReadError::Decompress)?,
        };
        self.v2
            .verify_chunk_id(opened.header.id_scheme, &plaintext, expected_id)
            .map_err(|_| ChunkReadError::HashMismatch {
                expected: hex::encode(expected_id),
            })?;
        Ok(ReadChunk {
            plaintext,
            format: ChunkObjectFormat::V2,
        })
    }

    /// The legacy reader: decrypt with the raw DEK and the row's nonce,
    /// decompress, then check the plain SHA-256 against `expected_id`.
    fn read_legacy(
        &self,
        compressor: &dyn Compressor,
        object: &[u8],
        expected_id: &[u8],
        meta: &ChunkEncryptionMeta,
    ) -> Result<ReadChunk, ChunkReadError> {
        match meta.algorithm {
            EncryptionAlgorithm::Aes256Gcm => {}
        }
        if meta.nonce.len() != NONCE_LEN {
            return Err(ChunkReadError::BadNonceLength(meta.nonce.len()));
        }
        let compressed = self
            .legacy
            .decrypt(Nonce::from_slice(&meta.nonce), object)
            .map_err(|_| ChunkReadError::Decrypt)?;
        let plaintext = compressor
            .decompress(&compressed)
            .map_err(ChunkReadError::Decompress)?;
        if Sha256::digest(&plaintext).as_slice() != expected_id {
            return Err(ChunkReadError::HashMismatch {
                expected: hex::encode(expected_id),
            });
        }
        Ok(ReadChunk {
            plaintext,
            format: ChunkObjectFormat::Legacy,
        })
    }

    /// Whether `plaintext` matches `chunk_id` under either id scheme: the plain
    /// SHA-256 (legacy rows) or the keyed HMAC (v2 rows).
    ///
    /// Used where only the plaintext and the row's id are at hand (finding a file
    /// an interrupted restore already wrote). The row does not record which
    /// scheme produced its id, and both are 256-bit collision-resistant ids, so
    /// accepting either one is exactly as strong as accepting the right one.
    pub fn plaintext_matches_id(&self, plaintext: &[u8], chunk_id: &[u8]) -> bool {
        use crate::domain::chunk_format_v2::ChunkIdScheme;
        Sha256::digest(plaintext).as_slice() == chunk_id
            || self
                .v2
                .verify_chunk_id(ChunkIdScheme::HmacSha256, plaintext, chunk_id)
                .is_ok()
    }
}

impl From<ChunkReadError> for AppError {
    /// A chunk that cannot be read is an integrity failure, never a retryable one.
    fn from(error: ChunkReadError) -> Self {
        AppError::Integrity {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adapters::zstd_compressor::ZstdCompressor,
        domain::chunk_format_v2::{ChunkIdScheme, seal_chunk_v2},
        test_fixtures::{legacy, v2},
    };

    /// Codec for the fixed fixture DEK.
    fn codec() -> ChunkCodec {
        ChunkCodec::new(&legacy::dek()).expect("codec")
    }

    /// The compressor every chunk uses.
    fn zstd() -> ZstdCompressor {
        ZstdCompressor::new(4)
    }

    /// The legacy fixture row's encryption metadata (its nonce).
    fn legacy_row() -> ChunkEncryptionMeta {
        ChunkEncryptionMeta {
            nonce: legacy::CHUNK_NONCE.to_vec(),
            algorithm: EncryptionAlgorithm::Aes256Gcm,
        }
    }

    /// Reads `object` with the fixture codec and returns only the error.
    fn read_err(
        object: &[u8],
        expected_id: &[u8],
        row: Option<&ChunkEncryptionMeta>,
    ) -> ChunkReadError {
        codec()
            .read(&zstd(), object, expected_id, row)
            .expect_err("must not read")
    }

    // ── Rule 1: row without encryption metadata → v2 only ──────────────────

    /// The v2 golden object, named by its keyed chunk id, on a row with no
    /// nonce: the normal state of every chunk a v2 app writes.
    #[test]
    fn rule1_v2_object_on_row_without_nonce_reads() {
        let read = codec()
            .read(
                &zstd(),
                &legacy::unhex(v2::OBJECT_HEX),
                &legacy::unhex(v2::CHUNK_ID_HEX),
                None,
            )
            .expect("v2 object reads");
        assert_eq!(read.format, ChunkObjectFormat::V2);
        assert_eq!(read.plaintext, legacy::CHUNK_PLAINTEXT);
    }

    /// A legacy object on a row without a nonce cannot be decrypted (the nonce is
    /// nowhere else). This must fail loudly, never guess.
    #[test]
    fn rule1_legacy_object_on_row_without_nonce_fails() {
        let err = read_err(
            &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
            &legacy::unhex(legacy::CHUNK_SHA256_HEX),
            None,
        );
        assert!(
            matches!(err, ChunkReadError::NoEncryptionMetadata),
            "{err:?}"
        );
        assert!(!err.needs_newer_app());
    }

    /// A v2 object from a newer app (unknown key version) on a row without a
    /// nonce: the error says to update the app.
    #[test]
    fn rule1_newer_v2_object_asks_for_update() {
        let mut object = legacy::unhex(v2::OBJECT_HEX);
        object[11] = 2; // key_version = 2
        let err = read_err(&object, &legacy::unhex(v2::CHUNK_ID_HEX), None);
        assert!(err.needs_newer_app(), "{err:?}");
        assert!(err.to_string().contains("update the app"), "{err}");
    }

    /// The v2 object under a different row id: the AAD binds the id, so
    /// authentication fails (an object cannot be served under another chunk).
    #[test]
    fn rule1_v2_object_under_wrong_id_fails() {
        let mut id = legacy::unhex(v2::CHUNK_ID_HEX);
        id[0] ^= 0x01;
        let err = read_err(&legacy::unhex(v2::OBJECT_HEX), &id, None);
        assert!(
            matches!(
                err,
                ChunkReadError::Format(ChunkFormatError::AuthenticationFailed)
            ),
            "{err:?}"
        );
    }

    /// A row id that is not 32 bytes cannot name a v2 object.
    #[test]
    fn rule1_short_row_id_fails() {
        let err = read_err(&legacy::unhex(v2::OBJECT_HEX), &[0u8; 31], None);
        assert!(
            matches!(err, ChunkReadError::BadChunkIdLength(31)),
            "{err:?}"
        );
    }

    /// The v2 object read by a codec for another DEK fails authentication.
    #[test]
    fn rule1_v2_object_with_wrong_key_fails() {
        let other = ChunkCodec::new(&Dek::generate().expect("dek")).expect("codec");
        let err = other
            .read(
                &zstd(),
                &legacy::unhex(v2::OBJECT_HEX),
                &legacy::unhex(v2::CHUNK_ID_HEX),
                None,
            )
            .expect_err("wrong key");
        assert!(
            matches!(
                err,
                ChunkReadError::Format(ChunkFormatError::AuthenticationFailed)
            ),
            "{err:?}"
        );
    }

    /// A v2 object whose header names the SHA-256 id scheme is checked against
    /// the plain SHA-256: the reader follows the header's scheme.
    #[test]
    fn rule1_v2_object_with_sha256_id_scheme_reads() {
        let sha_id: [u8; 32] = legacy::unhex(legacy::CHUNK_SHA256_HEX)
            .try_into()
            .expect("32 bytes");
        let compressed = zstd().compress(legacy::CHUNK_PLAINTEXT).expect("compress");
        let object = seal_chunk_v2(
            codec().v2_keys(),
            ChunkIdScheme::Sha256,
            &sha_id,
            &compressed,
        )
        .expect("seal");
        let read = codec()
            .read(&zstd(), &object, &sha_id, None)
            .expect("reads");
        assert_eq!(read.format, ChunkObjectFormat::V2);
        assert_eq!(read.plaintext, legacy::CHUNK_PLAINTEXT);
    }

    /// A v2 object that authenticates but whose plaintext does not match the id
    /// is rejected. Built by sealing other bytes under the fixture id (only a
    /// holder of the keys can do this; the check is the last line of defence).
    #[test]
    fn rule1_v2_plaintext_not_matching_id_fails() {
        let id: [u8; 32] = legacy::unhex(v2::CHUNK_ID_HEX)
            .try_into()
            .expect("32 bytes");
        let compressed = zstd().compress(b"other bytes").expect("compress");
        let object = seal_chunk_v2(
            codec().v2_keys(),
            ChunkIdScheme::HmacSha256,
            &id,
            &compressed,
        )
        .expect("seal");
        let err = read_err(&object, &id, None);
        assert!(
            matches!(err, ChunkReadError::HashMismatch { .. }),
            "{err:?}"
        );
        assert!(err.to_string().contains("hash mismatch"));
    }

    // ── Rule 3: row with a nonce, no magic → legacy only ───────────────────

    /// The legacy golden object with its row nonce and SHA-256 reads through the
    /// codec exactly as before.
    #[test]
    fn rule3_legacy_object_reads() {
        let read = codec()
            .read(
                &zstd(),
                &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
                &legacy::unhex(legacy::CHUNK_SHA256_HEX),
                Some(&legacy_row()),
            )
            .expect("legacy object reads");
        assert_eq!(read.format, ChunkObjectFormat::Legacy);
        assert_eq!(read.plaintext, legacy::CHUNK_PLAINTEXT);
    }

    /// The legacy object with a different nonce in the row fails to decrypt.
    #[test]
    fn rule3_legacy_wrong_nonce_fails() {
        let mut row = legacy_row();
        row.nonce[0] ^= 0x01;
        let err = read_err(
            &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
            &legacy::unhex(legacy::CHUNK_SHA256_HEX),
            Some(&row),
        );
        assert!(matches!(err, ChunkReadError::Decrypt), "{err:?}");
    }

    /// A row nonce of the wrong length is rejected before decryption (it would
    /// otherwise be an invalid AES-GCM nonce).
    #[test]
    fn rule3_legacy_bad_nonce_length_fails() {
        let mut row = legacy_row();
        row.nonce.pop();
        let err = read_err(
            &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
            &legacy::unhex(legacy::CHUNK_SHA256_HEX),
            Some(&row),
        );
        assert!(matches!(err, ChunkReadError::BadNonceLength(11)), "{err:?}");
    }

    /// The legacy object under a row whose hash is something else.
    #[test]
    fn rule3_legacy_hash_mismatch_fails() {
        let err = read_err(
            &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
            &[0u8; 32],
            Some(&legacy_row()),
        );
        assert!(
            matches!(err, ChunkReadError::HashMismatch { .. }),
            "{err:?}"
        );
    }

    /// A legacy row is never checked against the keyed id: the legacy reader
    /// only accepts the plain SHA-256 its writer recorded.
    #[test]
    fn rule3_legacy_object_under_keyed_id_fails() {
        let err = read_err(
            &legacy::unhex(legacy::CHUNK_OBJECT_HEX),
            &legacy::unhex(v2::CHUNK_ID_HEX),
            Some(&legacy_row()),
        );
        assert!(
            matches!(err, ChunkReadError::HashMismatch { .. }),
            "{err:?}"
        );
    }

    // ── Rule 2: row with a nonce, object starts with "CLv2" ────────────────

    /// Stale-object re-upload window: the complete v2 object is already in
    /// storage but the row still holds a legacy nonce. The header wins.
    #[test]
    fn rule2_v2_object_on_row_with_stale_nonce_reads_as_v2() {
        let read = codec()
            .read(
                &zstd(),
                &legacy::unhex(v2::OBJECT_HEX),
                &legacy::unhex(v2::CHUNK_ID_HEX),
                Some(&legacy_row()),
            )
            .expect("header wins");
        assert_eq!(read.format, ChunkObjectFormat::V2);
        assert_eq!(read.plaintext, legacy::CHUNK_PLAINTEXT);
    }

    /// A real legacy ciphertext that happens to start with "CLv2" (fixture
    /// nonce found by search, about 1 in 2^32 objects): the v2 reader fails, and
    /// the fallback reads it as legacy with the row's nonce.
    #[test]
    fn rule2_legacy_ciphertext_starting_with_magic_falls_back_to_legacy() {
        let object = legacy::unhex(legacy::MAGIC_PREFIXED_CHUNK_OBJECT_HEX);
        assert!(
            ChunkHeaderV2::has_magic(&object),
            "fixture must start with CLv2"
        );
        let row = ChunkEncryptionMeta {
            nonce: legacy::MAGIC_PREFIXED_CHUNK_NONCE.to_vec(),
            algorithm: EncryptionAlgorithm::Aes256Gcm,
        };
        let read = codec()
            .read(
                &zstd(),
                &object,
                &legacy::unhex(legacy::CHUNK_SHA256_HEX),
                Some(&row),
            )
            .expect("falls back to legacy");
        assert_eq!(read.format, ChunkObjectFormat::Legacy);
        assert_eq!(read.plaintext, legacy::CHUNK_PLAINTEXT);
    }

    /// The same magic-prefixed legacy object on a row without a nonce: there is
    /// nothing to fall back to, so it fails loudly (rule 1).
    #[test]
    fn rule1_legacy_ciphertext_starting_with_magic_without_nonce_fails() {
        let err = read_err(
            &legacy::unhex(legacy::MAGIC_PREFIXED_CHUNK_OBJECT_HEX),
            &legacy::unhex(legacy::CHUNK_SHA256_HEX),
            None,
        );
        assert!(matches!(err, ChunkReadError::Format(_)), "{err:?}");
    }

    /// Magic-prefixed bytes that are neither valid v2 nor valid legacy: the
    /// error names both failures.
    #[test]
    fn rule2_both_readers_fail_reports_both() {
        let mut object = b"CLv2".to_vec();
        object.extend_from_slice(&[0x5a; 80]);
        let err = read_err(
            &object,
            &legacy::unhex(legacy::CHUNK_SHA256_HEX),
            Some(&legacy_row()),
        );
        let ChunkReadError::BothFailed { v2, legacy } = &err else {
            panic!("expected BothFailed, got {err:?}");
        };
        assert!(matches!(**legacy, ChunkReadError::Decrypt), "{legacy:?}");
        assert!(matches!(**v2, ChunkReadError::Format(_)), "{v2:?}");
        assert!(err.to_string().contains("legacy"), "{err}");
    }

    /// A newer v2 object (unknown key version) on a row with a nonce: the legacy
    /// fallback fails too, and the error still asks for an update.
    #[test]
    fn rule2_newer_v2_object_asks_for_update() {
        let mut object = legacy::unhex(v2::OBJECT_HEX);
        object[11] = 2;
        let err = read_err(
            &object,
            &legacy::unhex(v2::CHUNK_ID_HEX),
            Some(&legacy_row()),
        );
        assert!(matches!(err, ChunkReadError::BothFailed { .. }), "{err:?}");
        assert!(err.needs_newer_app());
        assert!(err.to_string().contains("update the app"), "{err}");
    }

    /// A tampered v2 object on a row with a nonce is not "rescued" by the
    /// legacy fallback: both fail.
    #[test]
    fn rule2_tampered_v2_object_fails_both_ways() {
        let mut object = legacy::unhex(v2::OBJECT_HEX);
        let last = object.len() - 1;
        object[last] ^= 0x01;
        let err = read_err(
            &object,
            &legacy::unhex(v2::CHUNK_ID_HEX),
            Some(&legacy_row()),
        );
        assert!(matches!(err, ChunkReadError::BothFailed { .. }), "{err:?}");
        assert!(!err.needs_newer_app());
    }

    // ── Other ──────────────────────────────────────────────────────────────

    /// The already-restored check accepts either id scheme, and only for the
    /// right bytes.
    #[test]
    fn plaintext_matches_either_id_scheme() {
        let codec = codec();
        let sha = legacy::unhex(legacy::CHUNK_SHA256_HEX);
        let keyed = legacy::unhex(v2::CHUNK_ID_HEX);
        assert!(codec.plaintext_matches_id(legacy::CHUNK_PLAINTEXT, &sha));
        assert!(codec.plaintext_matches_id(legacy::CHUNK_PLAINTEXT, &keyed));
        assert!(!codec.plaintext_matches_id(b"other", &sha));
        assert!(!codec.plaintext_matches_id(b"other", &keyed));
        assert!(!codec.plaintext_matches_id(legacy::CHUNK_PLAINTEXT, &[0u8; 32]));
        assert!(!codec.plaintext_matches_id(legacy::CHUNK_PLAINTEXT, &sha[..31]));
    }

    /// Read errors become integrity errors (never retried, never silent).
    #[test]
    fn errors_convert_to_integrity() {
        let app: AppError = ChunkReadError::Decrypt.into();
        assert!(matches!(app, AppError::Integrity { .. }), "{app:?}");
    }

    /// Debug output never shows key material.
    #[test]
    fn debug_hides_keys() {
        assert_eq!(format!("{:?}", codec()), "ChunkCodec { .. }");
    }
}
