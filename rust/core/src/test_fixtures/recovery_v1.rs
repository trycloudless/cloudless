//! Golden fixtures for recovery index format v1 (`domain::recovery_index`).
//!
//! The files in `recovery_v1/` are a slot exactly as it sits in a storage
//! folder: the keyfile, one root and its parts, each under its real object
//! name. See `recovery_v1/README.md` for the inputs and how they were produced.
//! Tests decode them as the offline tool would and re-encode the body to the
//! same bytes. Never edit or regenerate them to make a test pass: once format 1
//! is released, readers must open these bytes forever.

use chrono::{DateTime, Utc};

use crate::domain::recovery_index::Slot;

/// Account the fixture belongs to (the v0.7.0 fixture user).
pub(crate) const USER_ID: &str = "0193a5b0-7c00-7000-8000-000000000070";

/// Storage the fixture index describes.
pub(crate) const STORAGE_ID: &str = "0193a5b0-7c00-7000-8000-0000000000a1";

/// Recovery key that opens [`KEYFILE`]: the display form of the recovery secret
/// 0x20, 0x21, ..., 0x3f.
pub(crate) const RECOVERY_KEY_DISPLAY: &str = include_str!("recovery_v1/RECOVERY-KEY.txt");

/// `HKDF-SHA256(legacy fixture DEK, "cloudless-recovery-index-v1")`, computed
/// with Python's standard library, independently of the Rust code.
pub(crate) const INDEX_KEY_HEX: &str =
    "f7d1de9814f4ac14de7be4563e528e72535ef1a78c6db07e4fc3ebf752ec77b3";

/// Nonce of the keyfile's DEK wrap: 0xe0, ..., 0xeb.
pub(crate) const KEYFILE_NONCE: [u8; 12] = [
    0xe0, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xeb,
];

/// Nonce of part 000; each following object (parts, then the root) adds one to
/// the last byte.
pub(crate) const FIRST_NONCE: [u8; 12] = [
    0xd0, 0xd1, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0x00,
];

/// Object size limit used to write the fixture (forces several parts).
pub(crate) const MAX_OBJECT_LEN: usize = 24 + 16 + 200;

/// The decoded body, as pretty JSON.
pub(crate) const BODY_JSON: &str = include_str!("recovery_v1/body.json");

/// `recovery-key-v1`.
pub(crate) const KEYFILE: &[u8] = include_bytes!("recovery_v1/recovery-key-v1");

/// `recovery-v1-{STORAGE_ID}-1-root`.
pub(crate) const ROOT: &[u8] =
    include_bytes!("recovery_v1/recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-root");

/// `recovery-v1-{STORAGE_ID}-1-000`, `-001`, ... in order.
pub(crate) const PARTS: &[&[u8]] = &[
    include_bytes!("recovery_v1/recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-000"),
    include_bytes!("recovery_v1/recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-001"),
    include_bytes!("recovery_v1/recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-002"),
    include_bytes!("recovery_v1/recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-003"),
];

/// Slot the fixture was written to.
pub(crate) fn slot() -> Slot {
    Slot::ALL[1]
}

/// Server time in the fixture's root and body.
pub(crate) fn generated_at() -> DateTime<Utc> {
    DateTime::from_timestamp(1_765_432_100, 0).unwrap_or_default()
}

/// Object name of the fixture root.
pub(crate) fn root_name() -> String {
    format!("recovery-v1-{STORAGE_ID}-1-root")
}

/// Object name of fixture part `index`.
pub(crate) fn part_name(index: usize) -> String {
    format!("recovery-v1-{STORAGE_ID}-1-{index:03}")
}
