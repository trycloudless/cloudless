//! Key-derivation settings stored with a password-wrapped DEK.
//!
//! The `salt` column of a password-wrapped DEK row holds one of two forms:
//!
//! * **PHC form** (written by this version):
//!   `$argon2id$v=19$m=<KiB>,t=<iterations>,p=<lanes>$<salt-b64>`.
//!   The settings travel with the key, so they can be raised later without
//!   locking anyone out.
//! * **Legacy form**: a bare base64 salt with no `$`. Rows stored before the
//!   PHC form existed look like this; they always use [`KdfSettings::V1`].
//!
//! In both forms the Argon2 salt input is the bytes of the base64 salt *text*
//! (not the decoded bytes), exactly as before, so a PHC row and a legacy row
//! with the same salt text and V1 settings derive the same key.
//!
//! Anything else (another algorithm or version, extra or reordered
//! parameters, settings outside [`KdfSettings::validate`]'s bounds, a salt
//! that is not valid base64) is refused with a message telling the user to
//! update the app. Nothing is guessed, and an unlock never rewrites the row:
//! a legacy row stays legacy until the user sets a new password.
//!
//! Recovery-key rows store a fixed marker in the same column and are never
//! parsed here.

use argon2::password_hash::{SaltString, rand_core::OsRng};

use crate::model::{app_error::AppError, base::AppResult};

/// Argon2id settings used to derive the key-encryption key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfSettings {
    /// Memory cost in KiB.
    pub m_cost_kib: u32,
    /// Number of iterations.
    pub t_cost: u32,
    /// Degree of parallelism (lanes).
    pub p_cost: u32,
}

impl KdfSettings {
    /// The settings every key has been derived with so far (m=19456 KiB,
    /// t=2, p=1). Legacy bare-salt rows always mean these, and new wraps
    /// still use them; only the way they are recorded changes.
    pub const V1: Self = Self {
        m_cost_kib: 19_456,
        t_cost: 2,
        p_cost: 1,
    };

    /// Smallest memory cost this app accepts (the V1 value), in KiB.
    pub const MIN_M_COST_KIB: u32 = 19_456;
    /// Largest memory cost this app accepts: 1 GiB, in KiB.
    pub const MAX_M_COST_KIB: u32 = 1_048_576;
    /// Smallest iteration count this app accepts.
    pub const MIN_T_COST: u32 = 1;
    /// Largest iteration count this app accepts.
    pub const MAX_T_COST: u32 = 10;
    /// Smallest lane count this app accepts.
    pub const MIN_P_COST: u32 = 1;
    /// Largest lane count this app accepts.
    pub const MAX_P_COST: u32 = 4;

    /// Checks the settings against the client bounds.
    ///
    /// The bounds keep a row from making the app derive with settings that are
    /// too weak to be intended, or so expensive that unlocking would exhaust
    /// memory or hang.
    pub fn validate(&self) -> AppResult<()> {
        let in_range = (Self::MIN_M_COST_KIB..=Self::MAX_M_COST_KIB).contains(&self.m_cost_kib)
            && (Self::MIN_T_COST..=Self::MAX_T_COST).contains(&self.t_cost)
            && (Self::MIN_P_COST..=Self::MAX_P_COST).contains(&self.p_cost);
        if in_range {
            Ok(())
        } else {
            Err(AppError::Validation {
                message: format!(
                    "{KEY_SETTINGS_UNSUPPORTED} (stored settings m={}, t={}, p={} are outside \
                     the range this version supports)",
                    self.m_cost_kib, self.t_cost, self.p_cost
                ),
                source: None,
            })
        }
    }
}

/// Start of the message shown when a wrapped key's settings cannot be used.
/// Callers that turn unlock errors into "wrong password" must check
/// [`is_unsupported_key_settings`] first, so this message reaches the user.
pub const KEY_SETTINGS_UNSUPPORTED: &str = "The encryption key for this account was saved in a \
     form this version of CloudLess cannot read. Update the app on this computer and try again";

/// True when `err` is the "update the app" error from parsing key settings.
pub fn is_unsupported_key_settings(err: &AppError) -> bool {
    matches!(err, AppError::Validation { message, .. } if message.starts_with(KEY_SETTINGS_UNSUPPORTED))
}

/// Which form a stored salt was in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaltForm {
    /// Bare base64 salt; settings are implicitly [`KdfSettings::V1`].
    LegacyBare,
    /// `$argon2id$v=19$m=..,t=..,p=..$<salt>`.
    Phc,
}

/// A parsed `salt` column of a password-wrapped DEK: the salt text plus the
/// settings to derive with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrappedKeySalt {
    salt: SaltString,
    settings: KdfSettings,
    form: SaltForm,
}

/// Fixed prefix of the PHC form: algorithm and Argon2 version 0x13 (= 19).
const PHC_PREFIX: &str = "$argon2id$v=19$";

impl WrappedKeySalt {
    /// A fresh random salt with [`KdfSettings::V1`], to be stored in PHC form.
    pub fn generate() -> Self {
        Self {
            salt: SaltString::generate(&mut OsRng),
            settings: KdfSettings::V1,
            form: SaltForm::Phc,
        }
    }

    /// Parses the stored `salt` column.
    ///
    /// No `$` at all means the legacy bare salt (V1 settings). Otherwise the
    /// value must be exactly [`PHC_PREFIX`], then `m=<n>,t=<n>,p=<n>` in that
    /// order, then `$` and the salt, with nothing after it. Every other value
    /// is refused with the [`KEY_SETTINGS_UNSUPPORTED`] message.
    pub fn parse(stored: &str) -> AppResult<Self> {
        if !stored.contains('$') {
            return Ok(Self {
                salt: parse_salt_text(stored)?,
                settings: KdfSettings::V1,
                form: SaltForm::LegacyBare,
            });
        }

        let rest = stored.strip_prefix(PHC_PREFIX).ok_or_else(unsupported)?;
        let (params, salt_text) = rest.split_once('$').ok_or_else(unsupported)?;
        // A trailing `$...` (a hash part, or anything else) is not a form we write.
        if salt_text.contains('$') {
            return Err(unsupported());
        }

        let mut fields = params.split(',');
        let m_cost_kib = parse_param(fields.next(), "m")?;
        let t_cost = parse_param(fields.next(), "t")?;
        let p_cost = parse_param(fields.next(), "p")?;
        if fields.next().is_some() {
            return Err(unsupported());
        }

        let settings = KdfSettings {
            m_cost_kib,
            t_cost,
            p_cost,
        };
        settings.validate()?;

        Ok(Self {
            salt: parse_salt_text(salt_text)?,
            settings,
            form: SaltForm::Phc,
        })
    }

    /// The value to store in the `salt` column: always the PHC form.
    pub fn to_stored_string(&self) -> String {
        format!(
            "{PHC_PREFIX}m={},t={},p={}${}",
            self.settings.m_cost_kib,
            self.settings.t_cost,
            self.settings.p_cost,
            self.salt.as_str()
        )
    }

    /// The salt text whose bytes are the Argon2 salt input.
    pub fn salt(&self) -> &SaltString {
        &self.salt
    }

    /// The settings to derive with.
    pub fn settings(&self) -> KdfSettings {
        self.settings
    }

    /// Which form the value was parsed from (or [`SaltForm::Phc`] if generated).
    pub fn form(&self) -> SaltForm {
        self.form
    }
}

/// The "update the app" error for a value that is not a known form.
fn unsupported() -> AppError {
    AppError::Validation {
        message: KEY_SETTINGS_UNSUPPORTED.to_string(),
        source: None,
    }
}

/// Validates the base64 salt text (alphabet and length, as `SaltString`
/// checks it).
fn parse_salt_text(text: &str) -> AppResult<SaltString> {
    SaltString::from_b64(text).map_err(|_| unsupported())
}

/// Parses one `<name>=<decimal>` field. Only plain decimal digits without a
/// leading zero are accepted, so each value has exactly one spelling.
fn parse_param(field: Option<&str>, name: &str) -> AppResult<u32> {
    let value = field
        .and_then(|f| f.strip_prefix(name))
        .and_then(|f| f.strip_prefix('='))
        .ok_or_else(unsupported)?;
    let canonical = !value.is_empty()
        && value.bytes().all(|b| b.is_ascii_digit())
        && !(value.len() > 1 && value.starts_with('0'));
    if !canonical {
        return Err(unsupported());
    }
    value.parse::<u32>().map_err(|_| unsupported())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SALT: &str = "c2FsdHNhbHRzYWx0c2FsdA";

    /// Asserts `stored` is refused with the "update the app" message.
    fn assert_unsupported(stored: &str) {
        let err = WrappedKeySalt::parse(stored).expect_err(stored);
        assert!(is_unsupported_key_settings(&err), "{stored}: {err:?}");
        assert!(err.to_string().contains("Update the app"), "{err}");
    }

    /// A bare base64 salt is the legacy form and means the V1 settings.
    #[test]
    fn bare_salt_is_legacy_with_v1_settings() {
        let parsed = WrappedKeySalt::parse(SALT).expect("legacy salt parses");
        assert_eq!(parsed.form(), SaltForm::LegacyBare);
        assert_eq!(parsed.settings(), KdfSettings::V1);
        assert_eq!(parsed.salt().as_str(), SALT);
    }

    /// The PHC form with V1 settings parses to the same salt text and settings
    /// as the legacy form, so both derive the same key.
    #[test]
    fn phc_v1_parses_to_the_same_salt_and_settings() {
        let stored = format!("$argon2id$v=19$m=19456,t=2,p=1${SALT}");
        let parsed = WrappedKeySalt::parse(&stored).expect("phc parses");
        assert_eq!(parsed.form(), SaltForm::Phc);
        assert_eq!(parsed.settings(), KdfSettings::V1);
        assert_eq!(parsed.salt().as_str(), SALT);
        // Writing it back gives the identical string.
        assert_eq!(parsed.to_stored_string(), stored);
    }

    /// Settings other than V1 but inside the bounds are read as stored.
    #[test]
    fn phc_reads_other_settings_inside_the_bounds() {
        let parsed = WrappedKeySalt::parse(&format!("$argon2id$v=19$m=32768,t=1,p=2${SALT}"))
            .expect("parses");
        assert_eq!(
            parsed.settings(),
            KdfSettings {
                m_cost_kib: 32_768,
                t_cost: 1,
                p_cost: 2
            }
        );
    }

    /// Every bound is inclusive at both ends.
    #[test]
    fn bounds_are_inclusive() {
        for (m, t, p) in [(19_456, 1, 1), (1_048_576, 10, 4)] {
            let stored = format!("$argon2id$v=19$m={m},t={t},p={p}${SALT}");
            assert!(WrappedKeySalt::parse(&stored).is_ok(), "{stored}");
        }
    }

    /// One step outside any bound is refused, and the message names the
    /// stored settings.
    #[test]
    fn settings_outside_the_bounds_are_refused() {
        for (m, t, p) in [
            (19_455, 2, 1),
            (1_048_577, 2, 1),
            (19_456, 0, 1),
            (19_456, 11, 1),
            (19_456, 2, 0),
            (19_456, 2, 5),
        ] {
            let stored = format!("$argon2id$v=19$m={m},t={t},p={p}${SALT}");
            assert_unsupported(&stored);
            let err = WrappedKeySalt::parse(&stored).expect_err("refused");
            assert!(
                err.to_string().contains(&format!("m={m}, t={t}, p={p}")),
                "{err}"
            );
        }
    }

    /// Other algorithms, versions, parameter orders, extra parameters,
    /// non-canonical numbers, a hash part or a bad salt are all refused with
    /// the "update the app" message: nothing is guessed.
    #[test]
    fn unknown_forms_are_refused() {
        for stored in [
            format!("$argon2i$v=19$m=19456,t=2,p=1${SALT}"),
            format!("$argon2d$v=19$m=19456,t=2,p=1${SALT}"),
            format!("$argon2id$v=16$m=19456,t=2,p=1${SALT}"),
            format!("$argon2id$m=19456,t=2,p=1${SALT}"),
            format!("$argon2id$v=19$t=2,m=19456,p=1${SALT}"),
            format!("$argon2id$v=19$m=19456,t=2${SALT}"),
            format!("$argon2id$v=19$m=19456,t=2,p=1,keyid=1${SALT}"),
            format!("$argon2id$v=19$m=019456,t=2,p=1${SALT}"),
            format!("$argon2id$v=19$m=+19456,t=2,p=1${SALT}"),
            format!("$argon2id$v=19$m=19456,t=2,p=${SALT}"),
            format!("$argon2id$v=19$m=99999999999,t=2,p=1${SALT}"),
            format!("$argon2id$v=19$m=19456,t=2,p=1${SALT}$aGFzaA"),
            "$argon2id$v=19$m=19456,t=2,p=1$".to_string(),
            "$argon2id$v=19$m=19456,t=2,p=1$not base64!".to_string(),
            "$argon2id$v=19$m=19456,t=2,p=1".to_string(),
            "$scrypt$ln=15,r=8,p=1$abcd".to_string(),
            "$".to_string(),
        ] {
            assert_unsupported(&stored);
        }
    }

    /// A bare value that is not valid base64 salt text fails loudly too.
    #[test]
    fn invalid_bare_salt_is_refused() {
        assert_unsupported("");
        assert_unsupported("abc");
        assert_unsupported("not base64!");
    }

    /// A generated salt is written in the PHC form with V1 settings and parses
    /// back to the same value.
    #[test]
    fn generated_salt_is_written_as_phc_v1_and_round_trips() {
        let generated = WrappedKeySalt::generate();
        let stored = generated.to_stored_string();
        assert!(
            stored.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
            "{stored}"
        );
        assert_eq!(WrappedKeySalt::parse(&stored).expect("parses"), generated);
    }

    /// Other errors are not mistaken for the "update the app" error.
    #[test]
    fn other_errors_are_not_unsupported_settings() {
        let other = AppError::Validation {
            message: "something else".to_string(),
            source: None,
        };
        assert!(!is_unsupported_key_settings(&other));
    }
}
