//! The 24-byte header of root and part objects.

use super::{
    ALG_AES_256_GCM, COMPRESSION_ZSTD, CURRENT_KEY_VERSION, FORMAT_V1, HEADER_LEN, KIND_PART,
    KIND_ROOT, MAGIC, NONCE_LEN, TAG_LEN,
    error::{RecoveryIndexError, RecoveryIndexResult},
};

/// What an object holds (`kind` byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObjectKind {
    /// Root: lists the parts of one slot. Byte value 1.
    Root,
    /// Part: one encrypted piece of the compressed body. Byte value 2.
    Part,
}

impl ObjectKind {
    /// Byte stored in the header.
    pub const fn to_byte(self) -> u8 {
        match self {
            ObjectKind::Root => KIND_ROOT,
            ObjectKind::Part => KIND_PART,
        }
    }

    /// Parses the header byte; any other value is unknown.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            KIND_ROOT => Some(ObjectKind::Root),
            KIND_PART => Some(ObjectKind::Part),
            _ => None,
        }
    }

    /// Lowercase name used in error messages.
    pub const fn label(self) -> &'static str {
        match self {
            ObjectKind::Root => "root",
            ObjectKind::Part => "part",
        }
    }
}

/// Compression of the plaintext (`compression` byte).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexCompression {
    /// A zstd frame. For parts, the frame spans all parts of the slot in order.
    Zstd,
}

impl IndexCompression {
    /// Byte stored in the header.
    pub const fn to_byte(self) -> u8 {
        match self {
            IndexCompression::Zstd => COMPRESSION_ZSTD,
        }
    }

    /// Parses the header byte; any other value is unknown.
    pub const fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            COMPRESSION_ZSTD => Some(IndexCompression::Zstd),
            _ => None,
        }
    }
}

/// A parsed header. Format and algorithm are not stored: v1 has exactly one of
/// each, and parsing rejects anything else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexHeader {
    pub kind: ObjectKind,
    pub compression: IndexCompression,
    pub key_version: u32,
    pub nonce: [u8; NONCE_LEN],
}

impl IndexHeader {
    /// A v1 header of `kind` with zstd, the current key version and `nonce`.
    pub const fn new(kind: ObjectKind, nonce: [u8; NONCE_LEN]) -> Self {
        Self {
            kind,
            compression: IndexCompression::Zstd,
            key_version: CURRENT_KEY_VERSION,
            nonce,
        }
    }

    /// Serialises the header into its exact 24-byte form.
    pub fn encode(&self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4] = FORMAT_V1;
        out[5] = ALG_AES_256_GCM;
        out[6] = self.kind.to_byte();
        out[7] = self.compression.to_byte();
        out[8..12].copy_from_slice(&self.key_version.to_be_bytes());
        out[12..24].copy_from_slice(&self.nonce);
        out
    }

    /// Parses the header of `object` and checks it is of `expected` kind.
    ///
    /// Checks run in byte order, so the first unknown field is the one reported.
    /// Unknown format, algorithm, kind, compression or key version is refused
    /// with an error that says to update the tool; nothing is guessed.
    pub fn parse(object: &[u8], expected: ObjectKind) -> RecoveryIndexResult<Self> {
        if object.len() >= MAGIC.len() && object[0..4] != MAGIC {
            return Err(RecoveryIndexError::NotRecoveryObject);
        }
        if object.len() < HEADER_LEN + TAG_LEN {
            return Err(RecoveryIndexError::Truncated {
                what: expected.label(),
                len: object.len(),
            });
        }
        if object[4] != FORMAT_V1 {
            return Err(RecoveryIndexError::UnsupportedFormat(u32::from(object[4])));
        }
        if object[5] != ALG_AES_256_GCM {
            return Err(RecoveryIndexError::UnsupportedAlgorithm(
                object[5].to_string(),
            ));
        }
        let kind = ObjectKind::from_byte(object[6])
            .ok_or(RecoveryIndexError::UnsupportedKind(object[6]))?;
        let compression = IndexCompression::from_byte(object[7])
            .ok_or(RecoveryIndexError::UnsupportedCompression(object[7]))?;
        let key_version = u32::from_be_bytes([object[8], object[9], object[10], object[11]]);
        if key_version != CURRENT_KEY_VERSION {
            return Err(RecoveryIndexError::UnsupportedKeyVersion(key_version));
        }
        if kind != expected {
            return Err(RecoveryIndexError::WrongKind {
                expected: expected.label(),
                found: kind.label(),
            });
        }
        let mut nonce = [0u8; NONCE_LEN];
        nonce.copy_from_slice(&object[12..24]);
        Ok(Self {
            kind,
            compression,
            key_version,
            nonce,
        })
    }
}
