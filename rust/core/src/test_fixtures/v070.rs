//! Output of the released desktop app v0.7.0 (commit `4aea051`): a wrapped
//! password key, a chunk row and its object. See `v070/README.md` for how the
//! bytes were produced. Tests use them to prove this version unlocks and
//! restores what an existing install has stored.

/// Password the v0.7.0 key in [`WRAPPED_KEY_JSON`] was wrapped with.
pub(crate) const PASSWORD: &str = "v0.7.0 compatibility fixture password";

/// User id the chunk object name is scoped to.
pub(crate) const USER_ID: &str = "0193a5b0-7c00-7000-8000-000000000070";

/// `StoreEncryptedDekRequest` JSON v0.7.0 sent for the password key.
pub(crate) const WRAPPED_KEY_JSON: &str = include_str!("v070/wrapped_key.json");

/// `CreateChunkRequest` JSON v0.7.0 sent for the file's only chunk.
pub(crate) const CHUNK_ROW_JSON: &str = include_str!("v070/chunk_row.json");

/// The chunk object v0.7.0 uploaded.
pub(crate) const CHUNK_OBJECT: &[u8] = include_bytes!("v070/object.bin");

/// The file v0.7.0 backed up: 200 numbered lines (9690 bytes).
pub(crate) fn plaintext() -> Vec<u8> {
    let mut text = String::new();
    for i in 0..200 {
        text.push_str(&format!(
            "CloudLess v0.7.0 compatibility fixture, line {i}\n"
        ));
    }
    text.into_bytes()
}
