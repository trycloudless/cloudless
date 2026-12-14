//! Recovery index format v1: an encrypted copy of the metadata needed to restore
//! a storage's files without the CloudLess server.
//!
//! The full, implementer-facing specification is `docs/recovery-format.md`. In
//! short, these objects sit next to the chunks under `{user_id}/`:
//!
//! - `recovery-key-v1`: JSON keyfile, the DEK wrapped by the recovery key
//!   ([`keyfile`]). No password wrap is ever written to storage.
//! - `recovery-v1-{storage_id}-{slot}-root` and `...-{nnn}`: three slots, each a
//!   root plus parts ([`codec`]). Each object is a 24-byte header followed by
//!   AES-256-GCM ciphertext and tag:
//!
//! ```text
//! offset size field
//!      0    4 magic        "CLRX"
//!      4    1 format       1
//!      5    1 alg          1 = AES-256-GCM
//!      6    1 kind         1 = root, 2 = part
//!      7    1 compression  1 = zstd
//!      8    4 key_version  u32 big-endian; 1 = the account's current DEK
//!     12   12 nonce        AES-GCM nonce, random per object
//!     24    n ciphertext   followed by the 16-byte tag
//! ```
//!
//! - Key: `HKDF-SHA256(DEK, info "cloudless-recovery-index-v1")` ([`RecoveryIndexKeys`]).
//! - AAD: the 24 header bytes followed by the UTF-8 object name, so an object
//!   cannot be moved to another storage, slot or part position.
//! - Every object is at most [`MAX_OBJECT_LEN`] (4 MiB) including header and tag.
//!
//! The index is a derived, write-only copy for the offline recovery tool:
//! PostgreSQL stays the source of truth. The app reads slot roots only to choose
//! which slot to overwrite ([`slots`]).
//!
//! This module is pure: no I/O, no clock, no network. Callers do the storage
//! reads and writes.

pub mod body;
pub mod codec;
pub mod error;
pub mod header;
pub mod keyfile;
pub mod keys;
pub mod names;
pub mod slots;

#[cfg(test)]
mod tests;

pub use body::{
    IndexChunk, IndexConfig, IndexDevice, IndexVersion, RecoveryIndexBody, VersionState,
};
pub use codec::{
    EncodedIndex, EncodedObject, RecoveryIndexRoot, assemble, decode_part, decode_root, encode,
};
pub use error::{RecoveryIndexError, RecoveryIndexResult, UPDATE_TOOL_HINT};
pub use header::{IndexCompression, IndexHeader, ObjectKind};
pub use keyfile::RecoveryKeyfile;
pub use keys::RecoveryIndexKeys;
pub use names::{
    HOW_TO_NAME, KEYFILE_NAME, MAX_PARTS, RecoveryObjectName, Slot, object_key, part_name,
    root_name,
};
pub use slots::{SlotState, choose_slot_to_read, choose_slot_to_write, read_order};

/// First four bytes of every root and part object.
pub const MAGIC: [u8; 4] = *b"CLRX";
/// Value of the `format` byte (and keyfile `format` field) for this layout.
pub const FORMAT_V1: u8 = 1;
/// `alg` byte for AES-256-GCM.
pub const ALG_AES_256_GCM: u8 = 1;
/// `kind` byte of a root object.
pub const KIND_ROOT: u8 = 1;
/// `kind` byte of a part object.
pub const KIND_PART: u8 = 2;
/// `compression` byte for zstd.
pub const COMPRESSION_ZSTD: u8 = 1;
/// The only key version that exists today: the account's current DEK.
pub const CURRENT_KEY_VERSION: u32 = 1;
/// Number of round-robin slots per storage.
pub const SLOT_COUNT: usize = 3;
/// HKDF-SHA256 info label of the index key.
pub const HKDF_INFO: &[u8] = b"cloudless-recovery-index-v1";
/// Header length in bytes (magic through nonce).
pub const HEADER_LEN: usize = 24;
/// AES-GCM nonce length in bytes.
pub const NONCE_LEN: usize = 12;
/// AES-GCM tag length in bytes.
pub const TAG_LEN: usize = 16;
/// Largest root or part object in bytes, header and tag included (4 MiB).
pub const MAX_OBJECT_LEN: usize = 4 * 1024 * 1024;
/// Largest decompressed body a reader accepts (1 GiB), so a damaged or hostile
/// index cannot exhaust memory.
pub const MAX_BODY_LEN: u64 = 1024 * 1024 * 1024;
