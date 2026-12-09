use argon2::password_hash::SaltString;
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use crate::model::base::AppResult;

pub struct Kek {
    pub key: Zeroizing<[u8; 32]>,
}

impl Kek {
    /// Derives the key-encryption key from the user's encryption password.
    ///
    /// The salt input is the bytes of the base64 salt *text* (not the decoded
    /// bytes); every wrapped key stored so far was made that way, so it must
    /// not change.
    pub fn derive(password: &str, salt: &SaltString) -> AppResult<Self> {
        let mut key = Zeroizing::new([0u8; 32]);

        build_argon2()?.hash_password_into(
            password.as_bytes(),
            salt.as_str().as_bytes(),
            &mut key[..],
        )?;

        Ok(Self { key })
    }
}

/// Argon2 memory cost in KiB (19 MiB) for key derivation.
///
/// These settings are not stored with the wrapped key, so changing any of
/// them makes every existing key unreadable. They are pinned here instead of
/// taken from `Argon2::default()`, so a crate upgrade can't change them.
pub const KEK_ARGON2_M_COST_KIB: u32 = 19_456;
/// Argon2 iterations for key derivation (see [`KEK_ARGON2_M_COST_KIB`]).
pub const KEK_ARGON2_T_COST: u32 = 2;
/// Argon2 lanes for key derivation (see [`KEK_ARGON2_M_COST_KIB`]).
pub const KEK_ARGON2_P_COST: u32 = 1;
/// KEK length in bytes (AES-256 key).
pub const KEK_LEN: usize = 32;

/// Builds the Argon2 hasher used for key derivation.
///
/// Normal builds use Argon2id, version 0x13, with the pinned settings above
/// (the same values `Argon2::default()` had in argon2 0.5.3, which is what
/// existing keys were derived with). e2e test builds use minimal settings so
/// derivation is fast in unoptimised debug binaries; such builds must never
/// ship.
fn build_argon2() -> AppResult<Argon2<'static>> {
    #[cfg(feature = "e2e")]
    {
        tracing::info!("Using lightweight argon2 params for e2e testing");
        let params = Params::new(
            Params::MIN_M_COST, // 8 KiB
            1,                  // 1 iteration
            1,                  // 1 lane
            Some(KEK_LEN),
        )?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }

    #[cfg(not(feature = "e2e"))]
    {
        let params = Params::new(
            KEK_ARGON2_M_COST_KIB,
            KEK_ARGON2_T_COST,
            KEK_ARGON2_P_COST,
            Some(KEK_LEN),
        )?;
        Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    }
}

#[cfg(all(test, not(feature = "e2e")))]
mod tests {
    use super::*;

    /// Known answer for `Kek::derive("correct horse battery staple",
    /// "c2FsdHNhbHRzYWx0c2FsdA")` with Argon2id v0x13, m=19456 KiB, t=2, p=1,
    /// 32-byte output. The value was computed independently with
    /// `openssl kdf -keylen 32 -kdfopt pass:... -kdfopt salt:... -kdfopt iter:2
    /// -kdfopt memcost:19456 -kdfopt lanes:1 ARGON2ID` (OpenSSL 3.6), and is
    /// what the app has derived since it first shipped.
    const KAT_PASSWORD: &str = "correct horse battery staple";
    const KAT_SALT: &str = "c2FsdHNhbHRzYWx0c2FsdA";
    const KAT_KEK: [u8; 32] = [
        0x6e, 0xc7, 0x71, 0x17, 0xe0, 0x10, 0x5e, 0xfd, 0xe9, 0x94, 0x4f, 0xc2, 0x48, 0x52, 0xba,
        0x95, 0x57, 0x55, 0x14, 0x28, 0xc7, 0xfc, 0x86, 0x16, 0x6c, 0x98, 0x4a, 0x6b, 0x14, 0x44,
        0x07, 0xc6,
    ];

    /// A fixed password and salt always give the same KEK. If this fails,
    /// existing users could no longer unwrap their key: do not change the
    /// expected value, fix the derivation.
    #[test]
    fn derive_matches_known_answer() {
        let salt = SaltString::from_b64(KAT_SALT).expect("valid test salt");
        let kek = Kek::derive(KAT_PASSWORD, &salt).expect("derivation succeeds");
        assert_eq!(*kek.key, KAT_KEK);
    }

    /// The pinned settings give exactly what `Argon2::default()` gives with
    /// the argon2 version in Cargo.lock, so pinning changed nothing for
    /// existing keys. If a crate upgrade changes its defaults, this test
    /// fails while `derive_matches_known_answer` keeps passing: keep the
    /// pinned values and update this test.
    #[test]
    fn pinned_settings_equal_the_crate_default_used_so_far() {
        let mut from_default = [0u8; 32];
        Argon2::default()
            .hash_password_into(
                KAT_PASSWORD.as_bytes(),
                KAT_SALT.as_bytes(),
                &mut from_default,
            )
            .expect("default derivation succeeds");
        let salt = SaltString::from_b64(KAT_SALT).expect("valid test salt");
        let kek = Kek::derive(KAT_PASSWORD, &salt).expect("derivation succeeds");
        assert_eq!(*kek.key, from_default);

        // The individual settings, for a readable failure message.
        let default = Params::default();
        assert_eq!(default.m_cost(), KEK_ARGON2_M_COST_KIB);
        assert_eq!(default.t_cost(), KEK_ARGON2_T_COST);
        assert_eq!(default.p_cost(), KEK_ARGON2_P_COST);
        assert_eq!(Algorithm::default(), Algorithm::Argon2id);
        assert_eq!(Version::default(), Version::V0x13);
    }

    /// The salt is fed in as its base64 text: deriving from the decoded salt
    /// bytes gives a different key. Guards against a "fix" that would lock
    /// every existing user out.
    #[test]
    fn derive_uses_the_salt_text_not_the_decoded_bytes() {
        let salt = SaltString::from_b64(KAT_SALT).expect("valid test salt");
        let mut decoded = [0u8; 64];
        let decoded = salt.decode_b64(&mut decoded).expect("salt decodes");
        let mut from_bytes = [0u8; 32];
        build_argon2()
            .expect("valid settings")
            .hash_password_into(KAT_PASSWORD.as_bytes(), decoded, &mut from_bytes)
            .expect("derivation succeeds");
        assert_ne!(from_bytes, KAT_KEK);
    }
}
