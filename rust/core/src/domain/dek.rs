use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use api_types::common::EncryptionAlgorithm;
use rand::{TryRngCore, rngs::OsRng};
use zeroize::Zeroizing;

use crate::{
    domain::kek::Kek,
    model::{
        app_error::AppError,
        base::{AppResult, EncryptedData},
    },
};

#[derive(Debug, Clone)]
pub struct Dek {
    pub key: Zeroizing<[u8; 32]>,
}

impl Dek {
    pub fn generate() -> AppResult<Self> {
        let mut key = Zeroizing::new([0u8; 32]);
        OsRng.try_fill_bytes(&mut key[..])?;
        Ok(Self { key })
    }

    pub fn encrypt_dek(&self, kek: &Kek) -> AppResult<EncryptedData> {
        let cipher = Aes256Gcm::new_from_slice(&kek.key[..])?;

        let mut nonce = [0u8; 12];
        OsRng.try_fill_bytes(&mut nonce)?;

        let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce), self.key.as_ref())?;

        Ok(EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    pub fn decrypt_dek(kek: &Kek, blob: &EncryptedData) -> AppResult<Self> {
        let cipher = Aes256Gcm::new_from_slice(&kek.key[..])?;

        let plaintext = cipher.decrypt(Nonce::from_slice(&blob.nonce), blob.ciphertext.as_ref())?;

        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&plaintext);

        Ok(Self { key })
    }

    /// Encrypt DEK with a raw 256-bit key (e.g. biometric key).
    /// Unlike `encrypt_dek` which takes a `Kek` (Argon2id-derived), this accepts
    /// any high-entropy 32-byte key directly — no KDF is applied.
    pub fn encrypt_dek_with_raw_key(&self, raw_key: &[u8; 32]) -> AppResult<EncryptedData> {
        let cipher = Aes256Gcm::new_from_slice(raw_key)?;

        let mut nonce = [0u8; 12];
        OsRng.try_fill_bytes(&mut nonce)?;

        let ciphertext = cipher.encrypt(Nonce::from_slice(&nonce), self.key.as_ref())?;

        Ok(EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    /// Decrypt DEK with a raw 256-bit key (e.g. biometric key retrieved from OS keychain).
    pub fn decrypt_dek_with_raw_key(raw_key: &[u8; 32], blob: &EncryptedData) -> AppResult<Self> {
        let cipher = Aes256Gcm::new_from_slice(raw_key)?;

        let plaintext = Zeroizing::new(
            cipher.decrypt(Nonce::from_slice(&blob.nonce), blob.ciphertext.as_ref())?,
        );

        Self::from_plaintext(&plaintext)
    }

    /// Encrypt the DEK with a raw 256-bit key and bind `aad` (associated data) to
    /// the ciphertext. Same algorithm as [`Dek::encrypt_dek_with_raw_key`]
    /// (AES-256-GCM, random 96-bit nonce); the associated data is authenticated but
    /// not stored, so the blob only decrypts when the caller supplies the same
    /// `aad` again.
    ///
    /// Used by biometric unlock to tie a stored key to one owner (app, server and
    /// account): the blob decrypts only with that owner's associated data.
    pub fn encrypt_dek_with_raw_key_bound(
        &self,
        raw_key: &[u8; 32],
        aad: &[u8],
    ) -> AppResult<EncryptedData> {
        let cipher = Aes256Gcm::new_from_slice(raw_key)?;

        let mut nonce = [0u8; 12];
        OsRng.try_fill_bytes(&mut nonce)?;

        let ciphertext = cipher.encrypt(
            Nonce::from_slice(&nonce),
            Payload {
                msg: self.key.as_ref(),
                aad,
            },
        )?;

        Ok(EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: nonce.to_vec(),
            ciphertext,
        })
    }

    /// Decrypt a blob made by [`Dek::encrypt_dek_with_raw_key_bound`]. Fails unless
    /// both the key and the associated data are exactly the ones used to encrypt.
    pub fn decrypt_dek_with_raw_key_bound(
        raw_key: &[u8; 32],
        aad: &[u8],
        blob: &EncryptedData,
    ) -> AppResult<Self> {
        let cipher = Aes256Gcm::new_from_slice(raw_key)?;
        if blob.nonce.len() != 12 {
            return Err(AppError::Validation {
                message: "Stored key has an invalid nonce length".to_string(),
                source: None,
            });
        }

        let plaintext = Zeroizing::new(cipher.decrypt(
            Nonce::from_slice(&blob.nonce),
            Payload {
                msg: blob.ciphertext.as_ref(),
                aad,
            },
        )?);

        Self::from_plaintext(&plaintext)
    }

    /// True when `blob` (data encrypted directly with this DEK, e.g. a remote
    /// storage config) decrypts with this key. The plaintext is discarded at once.
    ///
    /// Used to tell whether a stored record belongs to the key that is unlocked,
    /// without needing the record's contents.
    pub fn can_decrypt(&self, blob: &EncryptedData) -> bool {
        let Ok(cipher) = Aes256Gcm::new_from_slice(&self.key[..]) else {
            return false;
        };
        if blob.nonce.len() != 12 {
            return false;
        }
        cipher
            .decrypt(Nonce::from_slice(&blob.nonce), blob.ciphertext.as_ref())
            .map(|plain| drop(Zeroizing::new(plain)))
            .is_ok()
    }

    /// Builds a DEK from decrypted bytes, refusing anything that is not exactly
    /// 32 bytes (a malformed blob returns an error).
    fn from_plaintext(plaintext: &[u8]) -> AppResult<Self> {
        if plaintext.len() != 32 {
            return Err(AppError::Validation {
                message: "Decrypted key has an invalid length".to_string(),
                source: None,
            });
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(plaintext);
        Ok(Self { key })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encrypt_decrypt_dek_with_raw_key_round_trip() {
        let dek = Dek::generate().unwrap();
        let mut raw_key = [0u8; 32];
        OsRng.try_fill_bytes(&mut raw_key).unwrap();

        let blob = dek.encrypt_dek_with_raw_key(&raw_key).unwrap();
        let recovered = Dek::decrypt_dek_with_raw_key(&raw_key, &blob).unwrap();

        assert_eq!(dek.key[..], recovered.key[..]);
    }

    #[test]
    fn test_wrong_raw_key_fails_decrypt() {
        let dek = Dek::generate().unwrap();
        let mut raw_key = [0u8; 32];
        OsRng.try_fill_bytes(&mut raw_key).unwrap();

        let blob = dek.encrypt_dek_with_raw_key(&raw_key).unwrap();

        // Use a different key for decryption
        let mut wrong_key = [0u8; 32];
        OsRng.try_fill_bytes(&mut wrong_key).unwrap();

        let result = Dek::decrypt_dek_with_raw_key(&wrong_key, &blob);
        assert!(result.is_err());
    }

    /// A blob bound to one owner decrypts with the same key and the same
    /// associated data, and yields the original DEK.
    #[test]
    fn bound_round_trip_with_same_aad() {
        let dek = Dek::generate().unwrap();
        let raw_key = [7u8; 32];
        let blob = dek
            .encrypt_dek_with_raw_key_bound(&raw_key, b"owner-a")
            .unwrap();
        let recovered = Dek::decrypt_dek_with_raw_key_bound(&raw_key, b"owner-a", &blob).unwrap();
        assert_eq!(dek.key[..], recovered.key[..]);
    }

    /// Decryption requires the associated data used at encryption: the same key
    /// with a different owner's associated data returns an error.
    #[test]
    fn bound_decrypt_requires_same_aad() {
        let dek = Dek::generate().unwrap();
        let raw_key = [7u8; 32];
        let blob = dek
            .encrypt_dek_with_raw_key_bound(&raw_key, b"owner-a")
            .unwrap();
        assert!(Dek::decrypt_dek_with_raw_key_bound(&raw_key, b"owner-b", &blob).is_err());
        // The unbound decrypt returns an error too (no AAD differs from owner-a).
        assert!(Dek::decrypt_dek_with_raw_key(&raw_key, &blob).is_err());
    }

    /// A blob whose plaintext is not 32 bytes is an error, not a panic.
    #[test]
    fn decrypt_rejects_wrong_plaintext_length() {
        let raw_key = [9u8; 32];
        let cipher = Aes256Gcm::new_from_slice(&raw_key).unwrap();
        let nonce = [1u8; 12];
        let ciphertext = cipher
            .encrypt(Nonce::from_slice(&nonce), &[0u8; 16][..])
            .unwrap();
        let blob = EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: nonce.to_vec(),
            ciphertext,
        };
        assert!(Dek::decrypt_dek_with_raw_key(&raw_key, &blob).is_err());
    }

    /// `can_decrypt` tells this key's records from another key's, and never
    /// panics on a malformed blob.
    #[test]
    fn can_decrypt_only_own_records() {
        let mine = Dek::generate().unwrap();
        let other = Dek::generate().unwrap();
        let cipher = Aes256Gcm::new_from_slice(&mine.key[..]).unwrap();
        let nonce = [3u8; 12];
        let blob = EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: nonce.to_vec(),
            ciphertext: cipher
                .encrypt(Nonce::from_slice(&nonce), &b"storage config"[..])
                .unwrap(),
        };
        assert!(mine.can_decrypt(&blob));
        assert!(!other.can_decrypt(&blob));
        let malformed = EncryptedData {
            nonce: vec![1, 2],
            ..blob
        };
        assert!(!mine.can_decrypt(&malformed));
    }

    /// A nonce of the wrong length is rejected with an error before decryption.
    #[test]
    fn bound_decrypt_rejects_bad_nonce_length() {
        let blob = EncryptedData {
            algorithm: EncryptionAlgorithm::Aes256Gcm,
            nonce: vec![0u8; 5],
            ciphertext: vec![0u8; 48],
        };
        assert!(Dek::decrypt_dek_with_raw_key_bound(&[1u8; 32], b"x", &blob).is_err());
    }

    #[test]
    fn test_raw_key_encrypt_produces_different_ciphertext() {
        let dek = Dek::generate().unwrap();
        let mut raw_key = [0u8; 32];
        OsRng.try_fill_bytes(&mut raw_key).unwrap();

        let blob1 = dek.encrypt_dek_with_raw_key(&raw_key).unwrap();
        let blob2 = dek.encrypt_dek_with_raw_key(&raw_key).unwrap();

        // Different random nonces produce different ciphertext
        assert_ne!(blob1.nonce, blob2.nonce);
        assert_ne!(blob1.ciphertext, blob2.ciphertext);
    }
}
