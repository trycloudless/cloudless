//! Encoding a body into root and part objects, and decoding them back.
//!
//! Write: body -> JSON -> zstd -> pieces -> one encrypted part per piece -> a
//! root listing `generated_at`, `storage_id`, `part_count` and the SHA-256 of
//! every encrypted part (zstd JSON, encrypted the same way). Writers upload the
//! parts first and the root last, so a root never points at parts that were not
//! written.
//!
//! Read: [`decode_root`] -> fetch the parts the root names -> [`assemble`], which
//! checks count and hashes before decrypting anything else.

use std::io::Read;

use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use chrono::{DateTime, Utc};
use rand::{TryRngCore, rngs::OsRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{
    HEADER_LEN, MAX_BODY_LEN, MAX_OBJECT_LEN, NONCE_LEN, TAG_LEN,
    body::RecoveryIndexBody,
    error::{RecoveryIndexError, RecoveryIndexResult},
    header::{IndexHeader, ObjectKind},
    keys::RecoveryIndexKeys,
    names::{MAX_PARTS, RecoveryObjectName, Slot, part_name, root_name},
};

/// zstd level for the body. Only affects size and speed; readers accept any.
const ZSTD_LEVEL: i32 = 3;

/// One object ready to upload under `{user_id}/{name}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedObject {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Every object of one slot. Upload `parts` in order, then `root`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EncodedIndex {
    pub slot: Slot,
    pub parts: Vec<EncodedObject>,
    pub root: EncodedObject,
}

/// The decrypted root of one slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryIndexRoot {
    /// Slot, taken from the authenticated object name.
    pub slot: Slot,
    pub storage_id: Uuid,
    pub generated_at: DateTime<Utc>,
    /// SHA-256 of each encrypted part object, in part order.
    pub part_sha256: Vec<[u8; 32]>,
}

impl RecoveryIndexRoot {
    /// Number of parts this root lists.
    pub fn part_count(&self) -> usize {
        self.part_sha256.len()
    }

    /// Name of part `index` of this root's slot.
    pub fn part_name(&self, index: usize) -> RecoveryIndexResult<String> {
        part_name(self.storage_id, self.slot, index)
    }
}

/// Root plaintext as stored (JSON, then zstd). Hashes are lowercase hex.
#[derive(Debug, Serialize, Deserialize)]
struct RootJson {
    generated_at: DateTime<Utc>,
    storage_id: Uuid,
    part_count: usize,
    part_sha256: Vec<String>,
}

/// Encodes `body` into the objects of `slot`, with random nonces and 4 MiB parts.
///
/// The body's references are validated first, so an inconsistent index is
/// never written.
pub fn encode(
    keys: &RecoveryIndexKeys,
    body: &RecoveryIndexBody,
    slot: Slot,
) -> RecoveryIndexResult<EncodedIndex> {
    encode_with(keys, body, slot, &mut random_nonce, MAX_OBJECT_LEN)
}

/// [`encode`] with random nonces and parts capped at `max_object_len` bytes.
///
/// For the app's writer, which passes [`MAX_OBJECT_LEN`] in production and a
/// small limit in tests to force many parts. The format is unchanged: only the
/// part size differs, and any reader accepts parts up to [`MAX_OBJECT_LEN`].
pub(crate) fn encode_with_part_limit(
    keys: &RecoveryIndexKeys,
    body: &RecoveryIndexBody,
    slot: Slot,
    max_object_len: usize,
) -> RecoveryIndexResult<EncodedIndex> {
    encode_with(
        keys,
        body,
        slot,
        &mut random_nonce,
        max_object_len.min(MAX_OBJECT_LEN),
    )
}

/// [`encode`] with an injected nonce source and part size limit. Production
/// always goes through [`encode`]; tests use this for deterministic golden
/// fixtures and to force many small parts. `max_object_len` caps each part
/// object; the root is always held to [`MAX_OBJECT_LEN`].
pub(super) fn encode_with(
    keys: &RecoveryIndexKeys,
    body: &RecoveryIndexBody,
    slot: Slot,
    next_nonce: &mut dyn FnMut() -> RecoveryIndexResult<[u8; NONCE_LEN]>,
    max_object_len: usize,
) -> RecoveryIndexResult<EncodedIndex> {
    body.validate()?;
    let piece_len = max_object_len
        .checked_sub(HEADER_LEN + TAG_LEN)
        .filter(|len| *len > 0)
        .ok_or(RecoveryIndexError::TooLarge(
            "object size limit is smaller than header and tag".to_string(),
        ))?;

    let json =
        Zeroizing::new(serde_json::to_vec(body).map_err(|e| RecoveryIndexError::json("body", &e))?);
    let compressed = Zeroizing::new(compress(&json)?);
    let piece_count = compressed.len().div_ceil(piece_len).max(1);
    if piece_count > MAX_PARTS {
        return Err(RecoveryIndexError::TooLarge(format!(
            "index needs {piece_count} parts, the maximum is {MAX_PARTS}"
        )));
    }

    let mut parts = Vec::with_capacity(piece_count);
    let mut part_sha256 = Vec::with_capacity(piece_count);
    for (index, piece) in compressed.chunks(piece_len).enumerate() {
        let name = part_name(body.storage_id, slot, index)?;
        let bytes = seal(keys, ObjectKind::Part, next_nonce()?, &name, piece)?;
        part_sha256.push(hex::encode(Sha256::digest(&bytes)));
        parts.push(EncodedObject { name, bytes });
    }

    let root_json = RootJson {
        generated_at: body.generated_at,
        storage_id: body.storage_id,
        part_count: parts.len(),
        part_sha256,
    };
    let root_plain = compress(
        &serde_json::to_vec(&root_json).map_err(|e| RecoveryIndexError::json("root", &e))?,
    )?;
    let name = root_name(body.storage_id, slot);
    let bytes = seal(keys, ObjectKind::Root, next_nonce()?, &name, &root_plain)?;
    // The test override only shrinks parts; the root always has the real limit
    // (it grows by 64 hex digits per part, about 66 KB at 1000 parts).
    if bytes.len() > MAX_OBJECT_LEN {
        return Err(RecoveryIndexError::TooLarge(format!(
            "root is {} bytes, the maximum is {MAX_OBJECT_LEN}",
            bytes.len()
        )));
    }

    Ok(EncodedIndex {
        slot,
        parts,
        root: EncodedObject { name, bytes },
    })
}

/// Decrypts and parses a root object stored under `name`.
///
/// `name` must be a root name; it is part of the AAD, so a root renamed to
/// another storage or slot fails authentication. The storage id inside must
/// match the one in the name.
pub fn decode_root(
    keys: &RecoveryIndexKeys,
    name: &str,
    bytes: &[u8],
) -> RecoveryIndexResult<RecoveryIndexRoot> {
    let Some(RecoveryObjectName::Root { storage_id, slot }) = RecoveryObjectName::parse(name)
    else {
        return Err(RecoveryIndexError::InvalidName(
            "expected recovery-v1-{storage_id}-{slot}-root".to_string(),
        ));
    };
    let compressed = open(keys, ObjectKind::Root, name, bytes)?;
    let json = decompress(&compressed)?;
    let root: RootJson =
        serde_json::from_slice(&json).map_err(|e| RecoveryIndexError::json("root", &e))?;

    if root.storage_id != storage_id {
        return Err(RecoveryIndexError::Inconsistent(
            "root storage id does not match its name".to_string(),
        ));
    }
    if root.part_count != root.part_sha256.len() {
        return Err(RecoveryIndexError::Inconsistent(format!(
            "root lists {} hashes for {} parts",
            root.part_sha256.len(),
            root.part_count
        )));
    }
    if root.part_count == 0 || root.part_count > MAX_PARTS {
        return Err(RecoveryIndexError::Inconsistent(format!(
            "root lists {} parts",
            root.part_count
        )));
    }
    let part_sha256 = root
        .part_sha256
        .iter()
        .map(|text| {
            let mut digest = [0u8; 32];
            hex::decode_to_slice(text, &mut digest).map_err(|_| {
                RecoveryIndexError::Inconsistent("root has an invalid part hash".to_string())
            })?;
            Ok(digest)
        })
        .collect::<RecoveryIndexResult<Vec<_>>>()?;

    Ok(RecoveryIndexRoot {
        slot,
        storage_id,
        generated_at: root.generated_at,
        part_sha256,
    })
}

/// Decrypts one part object stored under `name` and returns its piece of the
/// compressed body. Most callers use [`assemble`] instead.
pub fn decode_part(
    keys: &RecoveryIndexKeys,
    name: &str,
    bytes: &[u8],
) -> RecoveryIndexResult<Zeroizing<Vec<u8>>> {
    if !matches!(
        RecoveryObjectName::parse(name),
        Some(RecoveryObjectName::Part { .. })
    ) {
        return Err(RecoveryIndexError::InvalidName(
            "expected recovery-v1-{storage_id}-{slot}-{nnn}".to_string(),
        ));
    }
    open(keys, ObjectKind::Part, name, bytes)
}

/// Rebuilds the body from a decoded root and its encrypted parts, in order.
///
/// Checks, before any decryption: the part count, then each part's SHA-256
/// against the root (a stale part left by an older write fails here). Then
/// decrypts each part under its expected name, decompresses, parses, and checks
/// that the body matches the root and its own references.
pub fn assemble(
    keys: &RecoveryIndexKeys,
    root: &RecoveryIndexRoot,
    parts: &[&[u8]],
) -> RecoveryIndexResult<RecoveryIndexBody> {
    if parts.len() != root.part_count() {
        return Err(RecoveryIndexError::PartCountMismatch {
            expected: root.part_count(),
            found: parts.len(),
        });
    }
    for (index, (part, expected)) in parts.iter().zip(&root.part_sha256).enumerate() {
        if Sha256::digest(part).as_slice() != expected.as_slice() {
            return Err(RecoveryIndexError::PartHashMismatch { index });
        }
    }

    let mut compressed = Zeroizing::new(Vec::new());
    for (index, part) in parts.iter().enumerate() {
        let name = root.part_name(index)?;
        compressed.extend_from_slice(&decode_part(keys, &name, part)?);
    }
    let json = decompress(&compressed)?;
    let body: RecoveryIndexBody =
        serde_json::from_slice(&json).map_err(|e| RecoveryIndexError::json("body", &e))?;

    if body.storage_id != root.storage_id || body.generated_at != root.generated_at {
        return Err(RecoveryIndexError::Inconsistent(
            "body does not match its root".to_string(),
        ));
    }
    body.validate()?;
    Ok(body)
}

/// Builds `header || AES-256-GCM(index_key, nonce, plaintext, AAD = header || name)`.
pub(super) fn seal(
    keys: &RecoveryIndexKeys,
    kind: ObjectKind,
    nonce: [u8; NONCE_LEN],
    name: &str,
    plaintext: &[u8],
) -> RecoveryIndexResult<Vec<u8>> {
    let header = IndexHeader::new(kind, nonce).encode();
    let cipher = Aes256Gcm::new_from_slice(&keys.index_key[..])
        .map_err(|_| RecoveryIndexError::Crypto("invalid index key length"))?;
    let ciphertext = cipher
        .encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: plaintext,
                aad: &aad(&header, name),
            },
        )
        .map_err(|_| RecoveryIndexError::Crypto("AES-GCM encryption failed"))?;
    let mut out = Vec::with_capacity(HEADER_LEN + ciphertext.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(&ciphertext);
    Ok(out)
}

/// Parses the header, enforces the size limit and decrypts with `name` in the AAD.
fn open(
    keys: &RecoveryIndexKeys,
    kind: ObjectKind,
    name: &str,
    bytes: &[u8],
) -> RecoveryIndexResult<Zeroizing<Vec<u8>>> {
    let header = IndexHeader::parse(bytes, kind)?;
    if bytes.len() > MAX_OBJECT_LEN {
        return Err(RecoveryIndexError::TooLarge(format!(
            "{} object is {} bytes, the maximum is {MAX_OBJECT_LEN}",
            kind.label(),
            bytes.len()
        )));
    }
    let (header_bytes, ciphertext) = bytes.split_at(HEADER_LEN);
    let cipher = Aes256Gcm::new_from_slice(&keys.index_key[..])
        .map_err(|_| RecoveryIndexError::Crypto("invalid index key length"))?;
    let plaintext = cipher
        .decrypt(
            Nonce::from_slice(&header.nonce),
            Payload {
                msg: ciphertext,
                aad: &aad(header_bytes, name),
            },
        )
        .map_err(|_| RecoveryIndexError::AuthenticationFailed)?;
    Ok(Zeroizing::new(plaintext))
}

/// AAD of an object: its 24 header bytes followed by its UTF-8 name.
fn aad(header: &[u8], name: &str) -> Vec<u8> {
    let mut aad = Vec::with_capacity(header.len() + name.len());
    aad.extend_from_slice(header);
    aad.extend_from_slice(name.as_bytes());
    aad
}

/// zstd-compresses `data`.
pub(super) fn compress(data: &[u8]) -> RecoveryIndexResult<Vec<u8>> {
    zstd::encode_all(data, ZSTD_LEVEL).map_err(|e| RecoveryIndexError::Compression(e.to_string()))
}

/// Decompresses a zstd stream, refusing output past [`MAX_BODY_LEN`].
fn decompress(data: &[u8]) -> RecoveryIndexResult<Zeroizing<Vec<u8>>> {
    let decoder =
        zstd::Decoder::new(data).map_err(|e| RecoveryIndexError::Compression(e.to_string()))?;
    let mut out = Zeroizing::new(Vec::new());
    decoder
        .take(MAX_BODY_LEN + 1)
        .read_to_end(&mut out)
        .map_err(|e| RecoveryIndexError::Compression(e.to_string()))?;
    if out.len() as u64 > MAX_BODY_LEN {
        return Err(RecoveryIndexError::TooLarge(format!(
            "decompressed index exceeds {MAX_BODY_LEN} bytes"
        )));
    }
    Ok(out)
}

/// A fresh random nonce from the OS.
fn random_nonce() -> RecoveryIndexResult<[u8; NONCE_LEN]> {
    let mut nonce = [0u8; NONCE_LEN];
    OsRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| RecoveryIndexError::Crypto("OS random number generator failed"))?;
    Ok(nonce)
}
