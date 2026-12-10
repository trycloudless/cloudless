use argon2::password_hash::SaltString;
use argon2::{Algorithm, Argon2, Params, Version};
use zeroize::Zeroizing;

use crate::domain::kdf_settings::{KdfSettings, WrappedKeySalt};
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
    ///
    /// Uses the V1 settings ([`KdfSettings::V1`]). Unlocking a stored key goes
    /// through [`Kek::derive_for`], which uses the settings stored with it.
    pub fn derive(password: &str, salt: &SaltString) -> AppResult<Self> {
        derive_with_settings(password, salt, KdfSettings::V1)
    }

    /// Derives the key-encryption key for a parsed `salt` column: the salt
    /// text and the settings recorded with the wrapped key (V1 for a legacy
    /// bare salt).
    pub fn derive_for(password: &str, salt: &WrappedKeySalt) -> AppResult<Self> {
        derive_with_settings(password, salt.salt(), salt.settings())
    }
}

/// Runs Argon2id over the password and the bytes of the salt *text*.
///
/// The settings are checked against the client bounds first, so a value that
/// did not come through [`WrappedKeySalt::parse`] is still refused.
fn derive_with_settings(
    password: &str,
    salt: &SaltString,
    settings: KdfSettings,
) -> AppResult<Kek> {
    settings.validate()?;
    let mut key = Zeroizing::new([0u8; 32]);

    build_argon2(settings)?.hash_password_into(
        password.as_bytes(),
        salt.as_str().as_bytes(),
        &mut key[..],
    )?;

    Ok(Kek { key })
}

/// Argon2 memory cost in KiB (19 MiB) of the V1 settings.
///
/// Legacy rows (bare salt) do not record their settings, so these values must
/// never change: they are what such rows mean. They are pinned here instead
/// of taken from `Argon2::default()`, so a crate upgrade can't change them.
/// New rows record their settings in the PHC form (see `kdf_settings`).
pub const KEK_ARGON2_M_COST_KIB: u32 = KdfSettings::V1.m_cost_kib;
/// Argon2 iterations of the V1 settings (see [`KEK_ARGON2_M_COST_KIB`]).
pub const KEK_ARGON2_T_COST: u32 = KdfSettings::V1.t_cost;
/// Argon2 lanes of the V1 settings (see [`KEK_ARGON2_M_COST_KIB`]).
pub const KEK_ARGON2_P_COST: u32 = KdfSettings::V1.p_cost;
/// KEK length in bytes (AES-256 key).
pub const KEK_LEN: usize = 32;

/// Builds the Argon2 hasher used for key derivation.
///
/// Normal builds use Argon2id, version 0x13, with `settings` (V1 equals what
/// `Argon2::default()` had in argon2 0.5.3, which is what existing keys were
/// derived with). e2e test builds ignore `settings` and use minimal ones so
/// derivation is fast in unoptimised debug binaries; such builds must never
/// ship.
fn build_argon2(settings: KdfSettings) -> AppResult<Argon2<'static>> {
    #[cfg(feature = "e2e")]
    {
        let _ = settings;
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
            settings.m_cost_kib,
            settings.t_cost,
            settings.p_cost,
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
        build_argon2(KdfSettings::V1)
            .expect("valid settings")
            .hash_password_into(KAT_PASSWORD.as_bytes(), decoded, &mut from_bytes)
            .expect("derivation succeeds");
        assert_ne!(from_bytes, KAT_KEK);
    }

    /// Known answer for Argon2id m=32768 KiB, t=1, p=2 over the same password
    /// and salt text, computed independently with `openssl kdf -keylen 32
    /// -kdfopt pass:... -kdfopt salt:c2FsdHNhbHRzYWx0c2FsdA -kdfopt iter:1
    /// -kdfopt memcost:32768 -kdfopt lanes:2 ARGON2ID` (OpenSSL 3.6). Proves
    /// that settings read from a PHC row are the ones actually used.
    const KAT_KEK_M32768_T1_P2: [u8; 32] = [
        0x88, 0x03, 0xc2, 0x29, 0xf8, 0xf3, 0x8f, 0xc0, 0xd1, 0xdf, 0x97, 0xa3, 0x47, 0x20, 0x6f,
        0x8f, 0x2d, 0xb8, 0x2f, 0xd1, 0xf2, 0x9f, 0x36, 0xa7, 0x2f, 0x61, 0xed, 0xc2, 0x35, 0x88,
        0x2a, 0xdf,
    ];

    /// Golden, PHC form with V1 settings: derives exactly the legacy known
    /// answer, because the salt input is the same text and the settings are
    /// the same.
    #[test]
    fn phc_v1_derives_the_legacy_known_answer() {
        let stored = format!("$argon2id$v=19$m=19456,t=2,p=1${KAT_SALT}");
        let salt = WrappedKeySalt::parse(&stored).expect("phc parses");
        let kek = Kek::derive_for(KAT_PASSWORD, &salt).expect("derivation succeeds");
        assert_eq!(*kek.key, KAT_KEK);
    }

    /// Golden, legacy bare salt through the parser: the same known answer.
    #[test]
    fn legacy_bare_salt_derives_the_known_answer() {
        let salt = WrappedKeySalt::parse(KAT_SALT).expect("legacy parses");
        let kek = Kek::derive_for(KAT_PASSWORD, &salt).expect("derivation succeeds");
        assert_eq!(*kek.key, KAT_KEK);
    }

    /// Golden, PHC form with non-V1 settings: the stored settings are used
    /// (independent known answer), not the V1 ones.
    #[test]
    fn phc_settings_are_used_for_derivation() {
        let stored = format!("$argon2id$v=19$m=32768,t=1,p=2${KAT_SALT}");
        let salt = WrappedKeySalt::parse(&stored).expect("phc parses");
        let kek = Kek::derive_for(KAT_PASSWORD, &salt).expect("derivation succeeds");
        assert_eq!(*kek.key, KAT_KEK_M32768_T1_P2);
        assert_ne!(*kek.key, KAT_KEK);
    }
}
