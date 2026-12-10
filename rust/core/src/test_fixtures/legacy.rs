//! Golden fixtures for the legacy (pre-v2) formats.
//!
//! Every backup written so far uses these formats, and they must stay readable
//! for as long as the app exists. The expected values were computed once from the
//! fixed inputs below, independently of the app code (AES-256-GCM, SHA-256,
//! HKDF-SHA256 and HMAC-SHA256 called directly), and the tests check that the app
//! still produces and accepts exactly these bytes.
//!
//! Legacy chunk object: `AES-256-GCM(key = raw DEK, nonce from the DB row,
//! no AAD, zstd level 4 of the plaintext)`; the object holds only the ciphertext
//! and the 16-byte tag. Its name is `{user_id}/{hex(SHA-256(plaintext))}`.

use uuid::Uuid;

/// Fixed DEK: bytes 0x00, 0x01, ..., 0x1f.
pub(crate) const DEK: [u8; 32] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
];

/// Fixed chunk nonce (stored in the DB row for legacy chunks): 0xa0, ..., 0xab.
pub(crate) const CHUNK_NONCE: [u8; 12] = [
    0xa0, 0xa1, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xab,
];

/// Fixed chunk plaintext (one chunk; well under the 4 MiB chunk size).
pub(crate) const CHUNK_PLAINTEXT: &[u8] = b"CloudLess golden chunk fixture: the quick brown fox jumps over the lazy dog. The quick brown fox jumps over the lazy dog.\n";

/// zstd level 4 of [`CHUNK_PLAINTEXT`] (zstd 0.13 crate, as in Cargo.lock).
pub(crate) const CHUNK_COMPRESSED_HEX: &str = "28b52ffd0058850200a204111780ab0e60842c89a03512dd4d44441ce4011888d358019c40f140b1de790c0797e1472569e493d35fc3f07843ac97ef921716b69c2cbdbd5ee86fd5b17a8c4b68b31b0202004065bc0b414101";

/// The exact legacy object bytes: AES-256-GCM of [`CHUNK_COMPRESSED_HEX`] under
/// [`DEK`] with [`CHUNK_NONCE`] and no AAD (ciphertext followed by the tag).
pub(crate) const CHUNK_OBJECT_HEX: &str = "cead53d0459387bd62c783c210fa6bd010287599328250b1d14a629a9baa6d89012e4663efd3138c81e508cf9e9bc4dc2effd59b3d13ea0602f29cb136679306289038d26e4d8b3545987353e77dd7b8cf0bebc179cad83bef01710a65c1f77bab1275c25faa219430";

/// SHA-256 of [`CHUNK_PLAINTEXT`]: the legacy chunk hash (`chunks.hash`,
/// `storage_meta.hash`, the object name and the restore check).
pub(crate) const CHUNK_SHA256_HEX: &str =
    "72df293b5ab50db1009377a9482cd63f97324c5ccf3503610b3f73cd62b8812a";

/// A legacy chunk nonce chosen so that the legacy object below starts with the
/// v2 magic `CLv2`. It was found by search over nonces of the form
/// `"FMT1" || counter`; nothing about it is special apart from that prefix.
pub(crate) const MAGIC_PREFIXED_CHUNK_NONCE: [u8; 12] = [
    0x46, 0x4d, 0x54, 0x31, 0x00, 0x00, 0x00, 0x02, 0xc0, 0x9e, 0x75, 0x14,
];

/// The legacy object for [`CHUNK_COMPRESSED_HEX`] under [`DEK`] with
/// [`MAGIC_PREFIXED_CHUNK_NONCE`] (AES-256-GCM, no AAD). Its first four bytes are
/// `434c7632` ("CLv2"), so readers must not treat the magic alone as proof of v2.
pub(crate) const MAGIC_PREFIXED_CHUNK_OBJECT_HEX: &str = "434c763216a74aa035f7e965e59af200bd95e79d1bc0c3a2db5c9675bb20c6fc55964b6e68b28e76557f3a16d6b5c97bc0be2ca60059f85aea8d9a3dd7c5eff565c82a44026739dd2f017e359073db4b7897e4c520a18f5430592971470bdbba9c87f299931eaafbf5";

/// Fixed user id used to build object names.
pub(crate) const USER_ID: Uuid = Uuid::from_u128(0x0190a1b2_c3d4_7e5f_8a9b_0c1d2e3f4a5b);

/// Legacy object name for [`CHUNK_PLAINTEXT`] under [`USER_ID`].
pub(crate) const CHUNK_OBJECT_KEY: &str = "0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b/72df293b5ab50db1009377a9482cd63f97324c5ccf3503610b3f73cd62b8812a";

/// `content_key = HKDF-SHA256(DEK, "cloudless-content-v1")` for [`DEK`].
pub(crate) const CONTENT_KEY_HEX: &str =
    "b573a6339662fddf66e78ba456dbe454d4ef191337a5020a4130464a0071672a";
/// `metadata_key = HKDF-SHA256(DEK, "cloudless-metadata-v1")` for [`DEK`].
pub(crate) const METADATA_KEY_HEX: &str =
    "bf03f557527483e5de8cb30d88e1305e3ff44260e483c7fab2b87d81854580dc";
/// `index_key = HKDF-SHA256(DEK, "cloudless-index-v1")` for [`DEK`].
pub(crate) const INDEX_KEY_HEX: &str =
    "844e5dfad1dcaa4d0d434e40dceb01e46e30f8bb712d33b8482c532e61729aca";

/// Fixed file path for the blind index fixture.
pub(crate) const BLIND_INDEX_PATH: &str = "/Users/alice/Documents/report.pdf";
/// `HMAC-SHA256(index_key, BLIND_INDEX_PATH)` for [`DEK`].
pub(crate) const BLIND_INDEX_HEX: &str =
    "188654c4e3bad0e51b71dcf18345ab9c030895dce1e9782acf75477d95f9a336";

/// Password of the legacy wrapped-DEK fixture (same as the KEK known-answer test).
// Used only by the non-e2e unlock test (e2e builds use weak Argon2 settings).
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub(crate) const WRAP_PASSWORD: &str = "correct horse battery staple";
/// Legacy salt: a bare base64 salt string, as every wrapped key stored so far has.
// Used only by the non-e2e unlock test (e2e builds use weak Argon2 settings).
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub(crate) const WRAP_SALT: &str = "c2FsdHNhbHRzYWx0c2FsdA";
/// Nonce of the wrapped DEK: 0x50, ..., 0x5b.
// Used only by the non-e2e unlock test (e2e builds use weak Argon2 settings).
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub(crate) const WRAP_NONCE: [u8; 12] = [
    0x50, 0x51, 0x52, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x5b,
];
/// AES-256-GCM of [`DEK`] under the KEK that Argon2id (m=19456, t=2, p=1) derives
/// from [`WRAP_PASSWORD`] and the text of [`WRAP_SALT`], with [`WRAP_NONCE`].
// Used only by the non-e2e unlock test (e2e builds use weak Argon2 settings).
#[cfg_attr(feature = "e2e", allow(dead_code))]
pub(crate) const WRAPPED_DEK_HEX: &str = "4c955ce15d12df6ff151d334317d74791290b9fa3b041a308452b7e50867b73e6f3d425f36242e9da3c1df35cc8b2be5";

/// Decodes a hex fixture; panics on a malformed constant (tests only).
pub(crate) fn unhex(hex_str: &str) -> Vec<u8> {
    hex::decode(hex_str).expect("fixture constants are valid hex")
}

/// The fixed DEK as the app's key type.
pub(crate) fn dek() -> crate::domain::dek::Dek {
    crate::domain::dek::Dek {
        key: zeroize::Zeroizing::new(DEK),
    }
}
