//! Golden fixtures for chunk object format v2.
//!
//! Inputs are the legacy fixture DEK and plaintext (see [`super::legacy`]) plus
//! the fixed nonce below. Expected values were computed independently of
//! `domain::chunk_format_v2`: HKDF-SHA256 and HMAC-SHA256 with Python's standard
//! library, and AES-256-GCM by calling the `aes-gcm` crate directly on a
//! hand-built header and AAD.

/// Fixed v2 nonce: 0xc0, ..., 0xcb.
pub(crate) const NONCE: [u8; 12] = [
    0xc0, 0xc1, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7, 0xc8, 0xc9, 0xca, 0xcb,
];

/// Keyed chunk id of the legacy fixture plaintext:
/// `HMAC-SHA256(HKDF-SHA256(DEK, "cloudless-chunk-id-v1"), plaintext)`.
pub(crate) const CHUNK_ID_HEX: &str =
    "0d16e7219e635dc9b40c0a2cdf4884fdef9b286a4d36109887c5fa45fa388c1d";

/// Header for format 2, AES-256-GCM, id scheme 2 (HMAC), zstd, key version 1
/// and [`NONCE`].
pub(crate) const HEADER_HEX: &str = "434c76320201020100000001c0c1c2c3c4c5c6c7c8c9cacb";

/// The complete v2 object: [`HEADER_HEX`] followed by AES-256-GCM of the legacy
/// fixture's compressed plaintext under
/// `chunk_key = HKDF-SHA256(DEK, "cloudless-chunk-v2")`, with
/// `AAD = header || chunk id`.
pub(crate) const OBJECT_HEX: &str = "434c76320201020100000001c0c1c2c3c4c5c6c7c8c9cacb85e4273d0f20a9b23b7bb6ddc017264f656b53b62c76fafcd1e3dcba1083cdfcf75053efeeec4a91dead1abd6222bd232598d005db902227bcd85dad619dd3f89adb703431c9868836ae84e472283455282fdf77241ff7ced7fb08ad9adf1bcae007d0b2e0a4381643";
