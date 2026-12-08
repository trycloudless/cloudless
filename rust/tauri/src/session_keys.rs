//! Which account is signed in, and whose encryption key is in memory.
//!
//! Every unlock (password, recovery key, first setup, biometrics) caches the key
//! through [`KeySlots::cache`], which only accepts it if the account that was
//! signed in when the unlock started is still the one signed in. Sign-in and
//! sign-out clear the signed-in account first (under its write lock) and then
//! the keys, so keys are cached only for the signed-in account. Commands that
//! re-encrypt the key and store it on the server
//! (recovery key, password change after recovery, biometric enrolment) take it
//! through [`KeySlots::owned_dek`], which checks the owner again.

use cloudless_core::domain::{dek::Dek, derived_keys::DerivedKeys};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::{
    error::{TauriError, TauriResult},
    models::AppState,
};

/// Shown when a command needs a signed-in account and there is none.
pub const NOT_SIGNED_IN_MESSAGE: &str = "Sign in to continue.";

/// Shown when the signed-in account changed while an unlock was running.
pub const ACCOUNT_CHANGED_MESSAGE: &str =
    "The signed-in account changed while unlocking. Unlock again.";

/// The parts of [`AppState`] that say who is signed in and whose key is cached.
/// Borrowed so the rules can be unit-tested without a full app.
pub(crate) struct KeySlots<'a> {
    pub signed_in_user: &'a RwLock<Option<Uuid>>,
    pub dek_cache: &'a RwLock<Option<Dek>>,
    pub derived_keys_cache: &'a RwLock<Option<DerivedKeys>>,
    pub dek_owner: &'a RwLock<Option<Uuid>>,
}

impl<'a> KeySlots<'a> {
    /// Borrows the slots from the app state.
    pub fn of(state: &'a AppState) -> Self {
        Self {
            signed_in_user: &state.signed_in_user,
            dek_cache: &state.dek_cache,
            derived_keys_cache: &state.derived_keys_cache,
            dek_owner: &state.dek_owner,
        }
    }

    /// The signed-in account, or a "sign in" error.
    pub async fn current_user(&self) -> TauriResult<Uuid> {
        self.signed_in_user
            .read()
            .await
            .ok_or_else(|| TauriError::user_facing(NOT_SIGNED_IN_MESSAGE))
    }

    /// Caches `dek` and `derived_keys` as `expected_user`'s, but only if that
    /// account is still signed in. The signed-in account is read-locked while
    /// the keys are written, so the keys are written only while that account is
    /// signed in; sign-in and sign-out take the write lock first.
    pub async fn cache(
        &self,
        expected_user: Uuid,
        dek: Dek,
        derived_keys: DerivedKeys,
    ) -> TauriResult<()> {
        let signed_in = self.signed_in_user.read().await;
        if *signed_in != Some(expected_user) {
            tracing::warn!("Not caching an encryption key: the signed-in account changed");
            return Err(TauriError::user_facing(ACCOUNT_CHANGED_MESSAGE));
        }
        *self.dek_cache.write().await = Some(dek);
        *self.derived_keys_cache.write().await = Some(derived_keys);
        *self.dek_owner.write().await = Some(expected_user);
        Ok(())
    }

    /// The cached key with its owner, only when the owner is the signed-in
    /// account. Anything else is reported as locked.
    pub async fn owned_dek(&self) -> TauriResult<(Uuid, Dek)> {
        let signed_in = self.signed_in_user.read().await;
        let owner = *self.dek_owner.read().await;
        let dek = self.dek_cache.read().await.clone();
        match (*signed_in, owner, dek) {
            (Some(user), Some(owner), Some(dek)) if user == owner => Ok((user, dek)),
            (Some(_), Some(_), Some(_)) => {
                tracing::warn!("Cached encryption key isn't the signed-in account's");
                Err(TauriError::not_unlocked())
            }
            _ => Err(TauriError::not_unlocked()),
        }
    }

    /// Clears the signed-in account. Called first by sign-in and sign-out, before
    /// the keys are forgotten, so keys are cached only for the signed-in account.
    pub async fn clear_account(&self) {
        *self.signed_in_user.write().await = None;
    }

    /// Records `user` as signed in after a successful sign-in.
    pub async fn set_account(&self, user: Uuid) {
        *self.signed_in_user.write().await = Some(user);
    }
}

#[cfg(test)]
mod tests {
    //! Tests for the key cache rule: keys are cached only for the signed-in
    //! account. Each test sets up the slots by hand.
    use super::*;
    use zeroize::Zeroizing;

    /// Fresh, empty slots.
    struct Slots {
        user: RwLock<Option<Uuid>>,
        dek: RwLock<Option<Dek>>,
        derived: RwLock<Option<DerivedKeys>>,
        owner: RwLock<Option<Uuid>>,
    }

    impl Slots {
        fn new() -> Self {
            Self {
                user: RwLock::new(None),
                dek: RwLock::new(None),
                derived: RwLock::new(None),
                owner: RwLock::new(None),
            }
        }
        fn slots(&self) -> KeySlots<'_> {
            KeySlots {
                signed_in_user: &self.user,
                dek_cache: &self.dek,
                derived_keys_cache: &self.derived,
                dek_owner: &self.owner,
            }
        }
    }

    fn key(byte: u8) -> (Dek, DerivedKeys) {
        let dek = Dek {
            key: Zeroizing::new([byte; 32]),
        };
        let derived = DerivedKeys::derive(&dek).unwrap();
        (dek, derived)
    }

    /// The signed-in account's key is cached and handed back with its owner.
    #[tokio::test]
    async fn caches_key_for_signed_in_account() {
        let s = Slots::new();
        let a = Uuid::now_v7();
        s.slots().set_account(a).await;
        let (dek, derived) = key(1);
        s.slots().cache(a, dek, derived).await.unwrap();
        let (owner, dek) = s.slots().owned_dek().await.unwrap();
        assert_eq!(owner, a);
        assert_eq!(*dek.key, [1u8; 32]);
    }

    /// A key is cached only while the account that started the unlock is signed in.
    #[tokio::test]
    async fn caches_only_for_account_still_signed_in() {
        let s = Slots::new();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        s.slots().set_account(b).await;
        let (dek, derived) = key(1);
        assert!(s.slots().cache(a, dek, derived).await.is_err());
        assert!(s.dek.read().await.is_none());
        assert!(s.owner.read().await.is_none());
    }

    /// With nobody signed in, nothing is cached.
    #[tokio::test]
    async fn caches_nothing_without_signed_in_account() {
        let s = Slots::new();
        let (dek, derived) = key(1);
        assert!(s.slots().cache(Uuid::now_v7(), dek, derived).await.is_err());
        assert!(s.slots().current_user().await.is_err());
    }

    /// `owned_dek` returns the key for re-encryption (recovery key, password
    /// change, biometric enrolment) only when its owner is the signed-in account.
    #[tokio::test]
    async fn owned_dek_requires_signed_in_owner() {
        let s = Slots::new();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        s.slots().set_account(a).await;
        let (dek, derived) = key(1);
        s.slots().cache(a, dek, derived).await.unwrap();
        // Set up a key whose owner differs from the signed-in account.
        s.slots().set_account(b).await;
        assert!(s.slots().owned_dek().await.is_err());
        s.slots().clear_account().await;
        assert!(s.slots().owned_dek().await.is_err());
    }
}
