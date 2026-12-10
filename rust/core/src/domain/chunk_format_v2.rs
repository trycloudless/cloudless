//! Chunk object format v2: a self-describing, authenticated chunk object.
//!
//! A v2 object is the 24-byte header below followed by the AES-256-GCM
//! ciphertext and its 16-byte tag:
//!
//! ```text
//! offset size field
//!      0    4 magic        "CLv2"
//!      4    1 format       2
//!      5    1 alg          1 = AES-256-GCM
//!      6    1 id_scheme    1 = SHA-256 of the plaintext, 2 = HMAC-SHA256 (keyed chunk id)
//!      7    1 flags        compression; 0x01 = zstd (the only value accepted today)
//!      8    4 key_version  u32 big-endian; 1 = the account's current DEK
//!     12   12 nonce        AES-GCM nonce, random per object
//!     24    n ciphertext   compressed plaintext, encrypted, followed by the 16-byte tag
//! ```
//!
//! - The encryption key is `chunk_key = HKDF-SHA256(DEK, info "cloudless-chunk-v2")`.
//! - The chunk id is `HMAC-SHA256(HKDF-SHA256(DEK, info "cloudless-chunk-id-v1"), plaintext)`.
//! - The AAD is the full 24 header bytes followed by the 32-byte chunk id, so the
//!   ciphertext cannot be moved to another chunk id, another key, or have any header
//!   field changed without decryption failing.
//!
//! Readers reject every format, algorithm, id scheme, flags or key version they do
//! not know, with an error that says the app needs updating. They never guess.
//!
//! `key_version` and DEK rotation: today every account has one DEK and every v2
//! object carries `key_version = 1`. If DEK rotation is added later, a reader would
//! use `key_version` to pick which unwrapped DEK to derive `chunk_key` and the chunk
//! id key from, and writers would stamp the version of the DEK they used. Rotation
//! itself is not implemented; until it is, any value other than 1 is rejected.
//!
//! This module is pure: it holds no I/O and does not choose when the v2 format is
//! used. The backup and restore pipelines decide that.

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::{TryRngCore, rngs::OsRng};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::{
    domain::dek::Dek,
    model::{app_error::AppError, base::AppResult},
};

type HmacSha256 = Hmac<Sha256>;

/// First four bytes of every v2 object.
pub const MAGIC: [u8; 4] = *b"CLv2";
/// Value of the `format` byte for this layout.
pub const FORMAT_V2: u8 = 2;
/// Total header length in bytes (magic through nonce).
pub const HEADER_LEN: usize = 24;
/// AES-GCM nonce length in bytes.
pub const NONCE_LEN: usize = 12;
/// AES-GCM tag length in bytes.
pub const TAG_LEN: usize = 16;
/// Chunk id length in bytes (SHA-256 / HMAC-SHA256 output).
pub const CHUNK_ID_LEN: usize = 32;
/// The only key version that exists today: the account's current DEK.
pub const CURRENT_KEY_VERSION: u32 = 1;

/// HKDF info label for the chunk encryption key. Deliberately different from
/// `cloudless-content-v1` (see `derived_keys`), so the two can never be confused.
const CHUNK_KEY_INFO: &[u8] = b"cloudless-chunk-v2";
/// HKDF info label for the key of the keyed chunk id.
const CHUNK_ID_KEY_INFO: &[u8] = b"cloudless-chunk-id-v1";

/// Message shown when an object uses something this app does not know.
const UPDATE_APP_HINT: &str =
    "this backup was written by a newer version of CloudLess; update the app to restore it";

/// Encryption algorithm byte (`alg`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkAlgorithm {
    /// AES-256-GCM, 12-byte nonce, 16-byte tag. Byte value 1.
    Aes256Gcm,
}

impl ChunkAlgorithm {
    /// Byte stored in the header.
    pub const fn to_byte(self) -> u8 {
        match self {
            ChunkAlgorithm::Aes256Gcm => 1,
        }
    }

    /// Parses the header byte; any value not listed above is unknown.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(ChunkAlgorithm::Aes256Gcm),
            _ => None,
        }
    }
}

/// How the chunk id was computed (`id_scheme`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkIdScheme {
    /// SHA-256 of the plaintext. Byte value 1.
    Sha256,
    /// HMAC-SHA256 of the plaintext under the chunk id key. Byte value 2.
    /// This is what new objects use.
    HmacSha256,
}

impl ChunkIdScheme {
    /// Byte stored in the header.
    pub const fn to_byte(self) -> u8 {
        match self {
            ChunkIdScheme::Sha256 => 1,
            ChunkIdScheme::HmacSha256 => 2,
        }
    }

    /// Parses the header byte; any value not listed above is unknown.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            1 => Some(ChunkIdScheme::Sha256),
            2 => Some(ChunkIdScheme::HmacSha256),
            _ => None,
        }
    }
}

/// Compression of the plaintext before encryption (`flags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkCompression {
    /// zstd frame. Flags value 0x01.
    Zstd,
}

impl ChunkCompression {
    /// Byte stored in the header.
    pub const fn to_byte(self) -> u8 {
        match self {
            ChunkCompression::Zstd => 0x01,
        }
    }

    /// Parses the flags byte. Only the exact values listed above are accepted:
    /// an unknown bit means the object needs a newer reader.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            0x01 => Some(ChunkCompression::Zstd),
            _ => None,
        }
    }
}

/// Why a v2 object could not be parsed or opened.
///
/// Kept separate from [`AppError`] so the restore path can tell "this is not a v2
/// object" ([`ChunkFormatError::NotV2`]) apart from "this is a v2 object that is
/// damaged or too new" when it decides whether to fall back to the legacy reader.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChunkFormatError {
    /// The bytes do not start with the v2 magic.
    #[error("not a v2 chunk object")]
    NotV2,
    /// Shorter than a header plus a tag.
    #[error("chunk object is truncated ({len} bytes)")]
    Truncated { len: usize },
    /// Magic matches but the format byte is not 2.
    #[error("unsupported chunk format {0}: {UPDATE_APP_HINT}")]
    UnsupportedFormat(u8),
    /// Unknown `alg` byte.
    #[error("unsupported chunk encryption algorithm {0}: {UPDATE_APP_HINT}")]
    UnsupportedAlgorithm(u8),
    /// Unknown `id_scheme` byte.
    #[error("unsupported chunk id scheme {0}: {UPDATE_APP_HINT}")]
    UnsupportedIdScheme(u8),
    /// Unknown `flags` byte.
    #[error("unsupported chunk flags {0:#04x}: {UPDATE_APP_HINT}")]
    UnsupportedFlags(u8),
    /// Unknown `key_version`.
    #[error("unsupported chunk key version {0}: {UPDATE_APP_HINT}")]
    UnsupportedKeyVersion(u32),
    /// AES-GCM authentication failed: wrong key, wrong chunk id, or the object
    /// (header or ciphertext) was changed.
    #[error("chunk object failed authentication (wrong key, wrong chunk id, or modified)")]
    AuthenticationFailed,
    /// The decrypted plaintext does not hash to the expected chunk id.
    #[error("chunk plaintext does not match its chunk id")]
    ChunkIdMismatch,
}

impl ChunkFormatError {
    /// True when the object uses a format feature this app does not know: the
    /// fix is to update the app, not to retry.
    pub fn needs_newer_app(&self) -> bool {
        matches!(
            self,
            ChunkFormatError::UnsupportedFormat(_)
                | ChunkFormatError::UnsupportedAlgorithm(_)
                | ChunkFormatError::UnsupportedIdScheme(_)
                | ChunkFormatError::UnsupportedFlags(_)
                | ChunkFormatError::UnsupportedKeyVersion(_)
        )
    }
}

impl From<ChunkFormatError> for AppError {
    /// Every v2 failure is an integrity failure: retrying the same bytes cannot
    /// fix it, and it must never be silent.
    fn from(error: ChunkFormatError) -> Self {
        AppError::Integrity {
            message: error.to_string(),
            source: Some(Box::new(error)),
        }
    }
}

/// The parsed 24-byte header of a v2 object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkHeaderV2 {
    pub alg: ChunkAlgorithm,
    pub id_scheme: ChunkIdScheme,
    pub compression: ChunkCompression,
    pub key_version: u32,
    pub nonce: [u8; NONCE_LEN],
}

impl ChunkHeaderV2 {
    /// Serialises the header into its exact 24-byte wire form.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = FORMAT_V2;
        out[5] = self.alg.to_byte();
        out[6] = self.id_scheme.to_byte();
        out[7] = self.compression.to_byte();
        out[8..12].copy_from_slice(&self.key_version.to_be_bytes());
        out[12..24].copy_from_slice(&self.nonce);
        out
    }

    /// True when `object` starts with the v2 magic. This alone does not make it a
    /// v2 object: a legacy object (raw ciphertext) can start with the same four
    /// bytes by chance, which is why the restore path also looks at the DB row.
    pub fn has_magic(object: &[u8]) -> bool {
        object.len() >= MAGIC.len() && object[..MAGIC.len()] == MAGIC
    }

    /// Parses and strictly validates the header at the start of `object`.
    ///
    /// Returns the header and the remaining bytes (ciphertext plus tag). Fails on a
    /// missing magic, an object too short to hold a header and a tag, and any
    /// format, algorithm, id scheme, flags or key version this app does not know.
    pub fn parse(object: &[u8]) -> Result<(Self, &[u8]), ChunkFormatError> {
        if !Self::has_magic(object) {
            return Err(ChunkFormatError::NotV2);
        }
        if object.len() < HEADER_LEN + TAG_LEN {
            return Err(ChunkFormatError::Truncated { len: object.len() });
        }
        if object[4] != FORMAT_V2 {
            return Err(ChunkFormatError::UnsupportedFormat(object[4]));
        }
        let alg = ChunkAlgorithm::from_byte(object[5])
            .ok_or(ChunkFormatError::UnsupportedAlgorithm(object[5]))?;
        let id_scheme = ChunkIdScheme::from_byte(object[6])
            .ok_or(ChunkFormatError::UnsupportedIdScheme(object[6]))?;
        let compression = ChunkCompression::from_byte(object[7])
            .ok_or(ChunkFormatError::UnsupportedFlags(object[7]))?;
        let key_version = u32::from_be_bytes([object[8], object[9], object[10], object[11]]);
        if key_version != CURRENT_KEY_VERSION {
            return Err(ChunkFormatError::UnsupportedKeyVersion(key_version));
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&object[12..HEADER_LEN]);
        Ok((
            Self {
                alg,
                id_scheme,
                compression,
                key_version,
                nonce,
            },
            &object[HEADER_LEN..],
        ))
    }
}

/// The two keys v2 derives from the DEK, ready to use.
///
/// Both come from HKDF-SHA256 over the DEK (no salt) with their own info labels,
/// so neither reveals the DEK or the other key. The raw derived bytes are wiped
/// as soon as the cipher and the HMAC state are built from them.
#[derive(Clone)]
pub struct ChunkKeysV2 {
    /// AES-256-GCM keyed with `chunk_key`.
    cipher: Aes256Gcm,
    /// HMAC-SHA256 keyed with the chunk id key, cloned for every id.
    id_mac: HmacSha256,
}

impl std::fmt::Debug for ChunkKeysV2 {
    /// Never prints key material.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ChunkKeysV2 { .. }")
    }
}

impl ChunkKeysV2 {
    /// Derives the chunk encryption key and the chunk id key from `dek`.
    pub fn derive(dek: &Dek) -> AppResult<Self> {
        let hkdf = Hkdf::<Sha256>::new(None, &dek.key[..]);
        let mut chunk_key = Zeroizing::new([0u8; 32]);
        hkdf.expand(CHUNK_KEY_INFO, &mut chunk_key[..])
            .map_err(|e| AppError::Internal {
                message: format!("HKDF expand failed for chunk key: {e}"),
                source: None,
            })?;
        let mut chunk_id_key = Zeroizing::new([0u8; 32]);
        hkdf.expand(CHUNK_ID_KEY_INFO, &mut chunk_id_key[..])
            .map_err(|e| AppError::Internal {
                message: format!("HKDF expand failed for chunk id key: {e}"),
                source: None,
            })?;
        let id_mac = <HmacSha256 as Mac>::new_from_slice(&chunk_id_key[..]).map_err(|e| {
            AppError::Internal {
                message: format!("HMAC init failed for chunk id key: {e}"),
                source: None,
            }
        })?;
        Ok(Self {
            cipher: Aes256Gcm::new_from_slice(&chunk_key[..])?,
            id_mac,
        })
    }

    /// The keyed chunk id of `plaintext`: HMAC-SHA256 under the chunk id key.
    ///
    /// This replaces the plaintext SHA-256 wherever a v2 chunk is named or looked
    /// up, so a party that can list the storage or read the server cannot test
    /// whether a known file is stored.
    pub fn chunk_id(&self, plaintext: &[u8]) -> [u8; CHUNK_ID_LEN] {
        let mut mac = self.id_mac.clone();
        mac.update(plaintext);
        mac.finalize().into_bytes().into()
    }

    /// Checks that `plaintext` matches `expected` under `scheme`.
    ///
    /// The HMAC comparison is constant-time; the SHA-256 one compares a value that
    /// is not secret and needs no such care.
    pub fn verify_chunk_id(
        &self,
        scheme: ChunkIdScheme,
        plaintext: &[u8],
        expected: &[u8],
    ) -> Result<(), ChunkFormatError> {
        let matches = match scheme {
            ChunkIdScheme::Sha256 => Sha256::digest(plaintext).as_slice() == expected,
            ChunkIdScheme::HmacSha256 => {
                let mut mac = self.id_mac.clone();
                mac.update(plaintext);
                mac.verify_slice(expected).is_ok()
            }
        };
        if matches {
            Ok(())
        } else {
            Err(ChunkFormatError::ChunkIdMismatch)
        }
    }
}

/// Builds the AAD: the full header followed by the chunk id.
fn aad(
    header: &[u8; HEADER_LEN],
    chunk_id: &[u8; CHUNK_ID_LEN],
) -> [u8; HEADER_LEN + CHUNK_ID_LEN] {
    let mut out = [0u8; HEADER_LEN + CHUNK_ID_LEN];
    out[..HEADER_LEN].copy_from_slice(header);
    out[HEADER_LEN..].copy_from_slice(chunk_id);
    out
}

/// Seals an already compressed chunk into a complete v2 object with a fresh
/// random nonce.
///
/// `chunk_id` must be the id of the *uncompressed* plaintext under `id_scheme`;
/// it is bound into the AAD, not stored in the object (it is the object's name).
/// The result is written to storage in one put.
pub fn seal_chunk_v2(
    keys: &ChunkKeysV2,
    id_scheme: ChunkIdScheme,
    chunk_id: &[u8; CHUNK_ID_LEN],
    compressed: &[u8],
) -> AppResult<Vec<u8>> {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng.try_fill_bytes(&mut nonce)?;
    seal_chunk_v2_with_nonce(keys, id_scheme, chunk_id, compressed, nonce)
}

/// [`seal_chunk_v2`] with the nonce supplied by the caller.
///
/// Private: production code always goes through [`seal_chunk_v2`], which draws a
/// random nonce. Tests call this directly to get exact, repeatable bytes.
fn seal_chunk_v2_with_nonce(
    keys: &ChunkKeysV2,
    id_scheme: ChunkIdScheme,
    chunk_id: &[u8; CHUNK_ID_LEN],
    compressed: &[u8],
    nonce: [u8; NONCE_LEN],
) -> AppResult<Vec<u8>> {
    let header = ChunkHeaderV2 {
        alg: ChunkAlgorithm::Aes256Gcm,
        id_scheme,
        compression: ChunkCompression::Zstd,
        key_version: CURRENT_KEY_VERSION,
        nonce,
    }
    .encode();
    let aad = aad(&header, chunk_id);
    let ciphertext = keys.cipher.encrypt(
        Nonce::from_slice(&nonce),
        Payload {
            msg: compressed,
            aad: &aad,
        },
    )?;
    let mut object = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    object.extend_from_slice(&header);
    object.extend_from_slice(&ciphertext);
    Ok(object)
}

/// A successfully authenticated v2 object.
#[derive(Debug)]
pub struct OpenedChunkV2 {
    /// The parsed header (tells the caller how to decompress and verify).
    pub header: ChunkHeaderV2,
    /// The decrypted, still compressed payload.
    pub compressed: Zeroizing<Vec<u8>>,
}

/// Parses, validates and decrypts a v2 object whose name is `chunk_id`.
///
/// Fails with [`ChunkFormatError::NotV2`] when there is no magic, with an
/// `Unsupported*` error for anything this app does not know, and with
/// [`ChunkFormatError::AuthenticationFailed`] for a wrong key, a wrong chunk id or
/// a modified object. The caller still decompresses the payload and checks the
/// plaintext with [`ChunkKeysV2::verify_chunk_id`].
pub fn open_chunk_v2(
    keys: &ChunkKeysV2,
    chunk_id: &[u8; CHUNK_ID_LEN],
    object: &[u8],
) -> Result<OpenedChunkV2, ChunkFormatError> {
    let (header, ciphertext) = ChunkHeaderV2::parse(object)?;
    let mut header_bytes = [0u8; HEADER_LEN];
    header_bytes.copy_from_slice(&object[..HEADER_LEN]);
    let aad = aad(&header_bytes, chunk_id);
    let compressed = keys
        .cipher
        .decrypt(
            Nonce::from_slice(&header.nonce),
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| ChunkFormatError::AuthenticationFailed)?;
    Ok(OpenedChunkV2 {
        header,
        compressed: Zeroizing::new(compressed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adapters::zstd_compressor::ZstdCompressor,
        ports::Compressor,
        test_fixtures::{legacy, v2},
    };

    /// Keys for the fixed fixture DEK.
    fn fixture_keys() -> ChunkKeysV2 {
        ChunkKeysV2::derive(&legacy::dek()).expect("derive v2 keys")
    }

    /// The fixture chunk id as a fixed-size array.
    fn fixture_id() -> [u8; CHUNK_ID_LEN] {
        legacy::unhex(v2::CHUNK_ID_HEX)
            .try_into()
            .expect("fixture id is 32 bytes")
    }

    /// The fixture v2 object bytes.
    fn fixture_object() -> Vec<u8> {
        legacy::unhex(v2::OBJECT_HEX)
    }

    /// Opens `object` with the fixture keys and id and returns only the error.
    fn open_err(object: &[u8]) -> ChunkFormatError {
        open_chunk_v2(&fixture_keys(), &fixture_id(), object).expect_err("must not open")
    }

    // ── Golden files ───────────────────────────────────────────────────────

    /// Golden: the keyed chunk id of the fixture plaintext under the fixture DEK
    /// is exactly the independently computed value. Object names, `chunks.hash`
    /// and dedup for v2 chunks all depend on it.
    #[test]
    fn chunk_id_golden() {
        let keys = fixture_keys();
        assert_eq!(
            hex::encode(keys.chunk_id(legacy::CHUNK_PLAINTEXT)),
            v2::CHUNK_ID_HEX
        );
        // The keyed id is not the plain SHA-256 (the point of keying it).
        assert_ne!(v2::CHUNK_ID_HEX, legacy::CHUNK_SHA256_HEX);
    }

    /// Golden: the header for the current settings encodes to the exact 24 bytes.
    #[test]
    fn header_encode_golden() {
        let header = ChunkHeaderV2 {
            alg: ChunkAlgorithm::Aes256Gcm,
            id_scheme: ChunkIdScheme::HmacSha256,
            compression: ChunkCompression::Zstd,
            key_version: CURRENT_KEY_VERSION,
            nonce: v2::NONCE,
        };
        assert_eq!(hex::encode(header.encode()), v2::HEADER_HEX);
    }

    /// Golden (write): sealing the fixture's compressed plaintext with the fixed
    /// nonce gives exactly the fixture object bytes (header, ciphertext, tag).
    #[test]
    fn seal_golden() {
        let compressed = legacy::unhex(legacy::CHUNK_COMPRESSED_HEX);
        let object = seal_chunk_v2_with_nonce(
            &fixture_keys(),
            ChunkIdScheme::HmacSha256,
            &fixture_id(),
            &compressed,
            v2::NONCE,
        )
        .expect("seal");
        assert_eq!(hex::encode(&object), v2::OBJECT_HEX);
        assert_eq!(object.len(), HEADER_LEN + compressed.len() + TAG_LEN);
    }

    /// Golden (read): the fixture object opens, decompresses to the fixture
    /// plaintext, and the plaintext matches its chunk id. This is the full read
    /// path a restore will run for a v2 chunk.
    #[test]
    fn open_golden() {
        let keys = fixture_keys();
        let opened = open_chunk_v2(&keys, &fixture_id(), &fixture_object()).expect("open");
        assert_eq!(hex::encode(opened.header.encode()), v2::HEADER_HEX);
        assert_eq!(opened.header.id_scheme, ChunkIdScheme::HmacSha256);
        assert_eq!(opened.header.compression, ChunkCompression::Zstd);
        let plaintext = ZstdCompressor::new(4)
            .decompress(&opened.compressed)
            .expect("decompress");
        assert_eq!(plaintext, legacy::CHUNK_PLAINTEXT);
        keys.verify_chunk_id(opened.header.id_scheme, &plaintext, &fixture_id())
            .expect("id matches");
    }

    /// The header parses back to the same fields and returns the rest of the
    /// object as the ciphertext.
    #[test]
    fn header_parse_round_trip() {
        let object = fixture_object();
        let (header, rest) = ChunkHeaderV2::parse(&object).expect("parse");
        assert_eq!(header.alg, ChunkAlgorithm::Aes256Gcm);
        assert_eq!(header.id_scheme, ChunkIdScheme::HmacSha256);
        assert_eq!(header.compression, ChunkCompression::Zstd);
        assert_eq!(header.key_version, 1);
        assert_eq!(header.nonce, v2::NONCE);
        assert_eq!(rest, &object[HEADER_LEN..]);
        assert_eq!(hex::encode(header.encode()), v2::HEADER_HEX);
    }

    /// `seal_chunk_v2` (the production entry point) uses a fresh random nonce
    /// each time: two seals of the same chunk differ, and both open.
    #[test]
    fn seal_uses_fresh_random_nonce() {
        let keys = fixture_keys();
        let id = fixture_id();
        let compressed = legacy::unhex(legacy::CHUNK_COMPRESSED_HEX);
        let a = seal_chunk_v2(&keys, ChunkIdScheme::HmacSha256, &id, &compressed).expect("a");
        let b = seal_chunk_v2(&keys, ChunkIdScheme::HmacSha256, &id, &compressed).expect("b");
        assert_ne!(a[12..HEADER_LEN], b[12..HEADER_LEN], "nonces differ");
        assert_ne!(a, b);
        for object in [a, b] {
            let opened = open_chunk_v2(&keys, &id, &object).expect("open");
            assert_eq!(opened.compressed.as_slice(), compressed.as_slice());
        }
    }

    /// A chunk sealed with id scheme 1 (plain SHA-256) opens and verifies with
    /// that scheme. Readers must handle both defined schemes.
    #[test]
    fn sha256_id_scheme_round_trip() {
        let keys = fixture_keys();
        let id: [u8; 32] = legacy::unhex(legacy::CHUNK_SHA256_HEX)
            .try_into()
            .expect("32 bytes");
        let compressed = legacy::unhex(legacy::CHUNK_COMPRESSED_HEX);
        let object = seal_chunk_v2(&keys, ChunkIdScheme::Sha256, &id, &compressed).expect("seal");
        assert_eq!(object[6], 1);
        let opened = open_chunk_v2(&keys, &id, &object).expect("open");
        assert_eq!(opened.header.id_scheme, ChunkIdScheme::Sha256);
        keys.verify_chunk_id(ChunkIdScheme::Sha256, legacy::CHUNK_PLAINTEXT, &id)
            .expect("sha256 id verifies");
    }

    // ── Tampering ──────────────────────────────────────────────────────────

    /// Flipping any single bit of any of the 24 header bytes makes the object
    /// unreadable, with the error that names what is wrong:
    /// magic → not v2; format/alg/id scheme/flags/key version → unsupported
    /// (update the app); nonce → authentication failure.
    #[test]
    fn every_header_byte_is_protected() {
        for index in 0..HEADER_LEN {
            for bit in 0..8 {
                let mut object = fixture_object();
                object[index] ^= 1 << bit;
                let err = open_err(&object);
                let expected_kind = match index {
                    0..=3 => matches!(err, ChunkFormatError::NotV2),
                    4 => matches!(err, ChunkFormatError::UnsupportedFormat(_)),
                    5 => matches!(err, ChunkFormatError::UnsupportedAlgorithm(_)),
                    // id_scheme 2 with one bit flipped: 3, 0 or >3 are unknown;
                    // never 1 (that needs two bits), see the swap test below.
                    6 => matches!(err, ChunkFormatError::UnsupportedIdScheme(_)),
                    7 => matches!(err, ChunkFormatError::UnsupportedFlags(_)),
                    8..=11 => matches!(err, ChunkFormatError::UnsupportedKeyVersion(_)),
                    _ => err == ChunkFormatError::AuthenticationFailed,
                };
                assert!(expected_kind, "byte {index} bit {bit}: unexpected {err:?}");
            }
        }
    }

    /// Changing the id scheme to another *valid* value (2 → 1) still fails: the
    /// header is in the AAD, so the tag no longer matches.
    #[test]
    fn swapping_id_scheme_fails_authentication() {
        let mut object = fixture_object();
        object[6] = ChunkIdScheme::Sha256.to_byte();
        assert_eq!(open_err(&object), ChunkFormatError::AuthenticationFailed);
    }

    /// Any change to the ciphertext or the tag fails authentication.
    #[test]
    fn every_ciphertext_and_tag_byte_is_protected() {
        let len = fixture_object().len();
        for index in HEADER_LEN..len {
            let mut object = fixture_object();
            object[index] ^= 0x80;
            assert_eq!(
                open_err(&object),
                ChunkFormatError::AuthenticationFailed,
                "byte {index}"
            );
        }
    }

    /// The object only opens under the chunk id it was sealed for: moving it to
    /// another name (or one bit of the id changed) fails authentication.
    #[test]
    fn wrong_chunk_id_fails_authentication() {
        let keys = fixture_keys();
        let object = fixture_object();
        let mut wrong = fixture_id();
        wrong[31] ^= 0x01;
        assert_eq!(
            open_chunk_v2(&keys, &wrong, &object).expect_err("wrong id"),
            ChunkFormatError::AuthenticationFailed
        );
        // The legacy SHA-256 of the same plaintext is also the wrong id.
        let sha: [u8; 32] = legacy::unhex(legacy::CHUNK_SHA256_HEX)
            .try_into()
            .expect("32 bytes");
        assert_eq!(
            open_chunk_v2(&keys, &sha, &object).expect_err("sha id"),
            ChunkFormatError::AuthenticationFailed
        );
    }

    /// Another account's DEK cannot open the object.
    #[test]
    fn wrong_key_fails_authentication() {
        let other = ChunkKeysV2::derive(&Dek {
            key: Zeroizing::new([0x77; 32]),
        })
        .expect("derive");
        assert_eq!(
            open_chunk_v2(&other, &fixture_id(), &fixture_object()).expect_err("wrong key"),
            ChunkFormatError::AuthenticationFailed
        );
    }

    /// Every truncation of the object fails, never panics: too short for a magic
    /// → not v2; too short for a header and a tag → truncated; anything longer
    /// but incomplete → authentication failure.
    #[test]
    fn truncated_objects_fail() {
        let object = fixture_object();
        for len in 0..object.len() {
            let err = open_err(&object[..len]);
            let ok = if len < MAGIC.len() {
                err == ChunkFormatError::NotV2
            } else if len < HEADER_LEN + TAG_LEN {
                err == ChunkFormatError::Truncated { len }
            } else {
                err == ChunkFormatError::AuthenticationFailed
            };
            assert!(ok, "length {len}: unexpected {err:?}");
        }
    }

    /// Extra bytes appended to the object fail authentication.
    #[test]
    fn appended_bytes_fail_authentication() {
        let mut object = fixture_object();
        object.push(0);
        assert_eq!(open_err(&object), ChunkFormatError::AuthenticationFailed);
    }

    // ── Unknown versions ───────────────────────────────────────────────────

    /// Every field value this app does not know is rejected with an error that
    /// says to update the app, both from `parse` and from `open`.
    #[test]
    fn unknown_versions_are_rejected_with_update_hint() {
        let cases: Vec<(usize, &[u8], ChunkFormatError)> = vec![
            (4, &[3], ChunkFormatError::UnsupportedFormat(3)),
            (4, &[1], ChunkFormatError::UnsupportedFormat(1)),
            (4, &[0xff], ChunkFormatError::UnsupportedFormat(0xff)),
            (5, &[0], ChunkFormatError::UnsupportedAlgorithm(0)),
            (5, &[2], ChunkFormatError::UnsupportedAlgorithm(2)),
            (6, &[0], ChunkFormatError::UnsupportedIdScheme(0)),
            (6, &[3], ChunkFormatError::UnsupportedIdScheme(3)),
            (7, &[0], ChunkFormatError::UnsupportedFlags(0)),
            (7, &[0x03], ChunkFormatError::UnsupportedFlags(0x03)),
            (7, &[0x81], ChunkFormatError::UnsupportedFlags(0x81)),
            (8, &[0, 0, 0, 0], ChunkFormatError::UnsupportedKeyVersion(0)),
            (8, &[0, 0, 0, 2], ChunkFormatError::UnsupportedKeyVersion(2)),
            (
                8,
                &[0x01, 0, 0, 0],
                ChunkFormatError::UnsupportedKeyVersion(0x0100_0000),
            ),
        ];
        for (offset, bytes, expected) in cases {
            let mut object = fixture_object();
            object[offset..offset + bytes.len()].copy_from_slice(bytes);
            assert_eq!(
                ChunkHeaderV2::parse(&object).expect_err("parse"),
                expected,
                "offset {offset}"
            );
            let err = open_err(&object);
            assert_eq!(err, expected);
            assert!(err.needs_newer_app());
            assert!(
                err.to_string().contains("update the app"),
                "message must tell the user to update: {err}"
            );
        }
    }

    /// Failures that are not about versions do not claim an update would help.
    #[test]
    fn other_errors_do_not_ask_for_an_update() {
        for err in [
            ChunkFormatError::NotV2,
            ChunkFormatError::Truncated { len: 3 },
            ChunkFormatError::AuthenticationFailed,
            ChunkFormatError::ChunkIdMismatch,
        ] {
            assert!(!err.needs_newer_app(), "{err:?}");
            assert!(!err.to_string().contains("update"), "{err}");
        }
    }

    // ── Telling v2 from legacy ─────────────────────────────────────────────

    /// The legacy fixture object (raw ciphertext) is not v2.
    #[test]
    fn legacy_object_is_not_v2() {
        let legacy_object = legacy::unhex(legacy::CHUNK_OBJECT_HEX);
        assert!(!ChunkHeaderV2::has_magic(&legacy_object));
        assert_eq!(
            ChunkHeaderV2::parse(&legacy_object).expect_err("legacy"),
            ChunkFormatError::NotV2
        );
    }

    /// A legacy object whose random ciphertext happens to start with "CLv2" has
    /// the magic but does not open as v2. Here the next bytes make the header
    /// look valid, so it gets as far as authentication and fails there; the
    /// restore path uses the DB row to decide which reader to use, and falls back
    /// to legacy in this case.
    #[test]
    fn legacy_bytes_starting_with_magic_do_not_open_as_v2() {
        let mut lookalike = legacy::unhex(legacy::CHUNK_OBJECT_HEX);
        // "CLv2", format 2, alg 1, id scheme 2, zstd, key version 1.
        lookalike[..12].copy_from_slice(&legacy::unhex("434c76320201020100000001"));
        assert!(ChunkHeaderV2::has_magic(&lookalike));
        assert_eq!(open_err(&lookalike), ChunkFormatError::AuthenticationFailed);

        // With random bytes after the magic it is rejected even earlier.
        let mut random_tail = legacy::unhex(legacy::CHUNK_OBJECT_HEX);
        random_tail[..4].copy_from_slice(&MAGIC);
        let err = open_err(&random_tail);
        assert!(
            err.needs_newer_app() || err == ChunkFormatError::AuthenticationFailed,
            "{err:?}"
        );
    }

    // ── Chunk ids and keys ─────────────────────────────────────────────────

    /// A plaintext that does not match the expected id is reported, for both
    /// schemes; so is an expected id of the wrong length.
    #[test]
    fn verify_chunk_id_rejects_mismatch() {
        let keys = fixture_keys();
        let id = fixture_id();
        assert_eq!(
            keys.verify_chunk_id(ChunkIdScheme::HmacSha256, b"other plaintext", &id),
            Err(ChunkFormatError::ChunkIdMismatch)
        );
        assert_eq!(
            keys.verify_chunk_id(
                ChunkIdScheme::HmacSha256,
                legacy::CHUNK_PLAINTEXT,
                &id[..31]
            ),
            Err(ChunkFormatError::ChunkIdMismatch)
        );
        let sha = legacy::unhex(legacy::CHUNK_SHA256_HEX);
        assert_eq!(
            keys.verify_chunk_id(ChunkIdScheme::Sha256, b"other plaintext", &sha),
            Err(ChunkFormatError::ChunkIdMismatch)
        );
        // Each scheme only accepts its own id.
        assert_eq!(
            keys.verify_chunk_id(ChunkIdScheme::Sha256, legacy::CHUNK_PLAINTEXT, &id),
            Err(ChunkFormatError::ChunkIdMismatch)
        );
    }

    /// The chunk id key is separate from the blind index key: the same input
    /// gives a different HMAC under each, so a chunk id never equals a blind
    /// index.
    #[test]
    fn chunk_id_key_is_separate_from_index_key() {
        let keys = fixture_keys();
        let index_key: [u8; 32] = legacy::unhex(legacy::INDEX_KEY_HEX)
            .try_into()
            .expect("32 bytes");
        let blind = crate::domain::metadata_crypto::compute_blind_index(
            legacy::BLIND_INDEX_PATH,
            &index_key,
        );
        assert_ne!(
            keys.chunk_id(legacy::BLIND_INDEX_PATH.as_bytes()).to_vec(),
            blind
        );
    }

    /// Different DEKs give different chunk ids for the same plaintext (dedup is
    /// per key, and ids reveal nothing across accounts).
    #[test]
    fn chunk_id_depends_on_the_dek() {
        let other = ChunkKeysV2::derive(&Dek {
            key: Zeroizing::new([0x77; 32]),
        })
        .expect("derive");
        assert_ne!(
            other.chunk_id(legacy::CHUNK_PLAINTEXT),
            fixture_keys().chunk_id(legacy::CHUNK_PLAINTEXT)
        );
    }

    /// A v2 failure becomes an integrity error that keeps the message.
    #[test]
    fn errors_convert_to_integrity() {
        let app: AppError = ChunkFormatError::UnsupportedKeyVersion(2).into();
        match app {
            AppError::Integrity { message, source } => {
                assert!(message.contains("update the app"));
                assert!(source.is_some());
            }
            other => panic!("expected Integrity, got {other:?}"),
        }
    }

    /// Debug output never contains key material.
    #[test]
    fn debug_hides_keys() {
        assert_eq!(format!("{:?}", fixture_keys()), "ChunkKeysV2 { .. }");
    }
}
