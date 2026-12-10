use aes_gcm::{KeyInit, aead::Aead};
use api_types::common::EncryptionAlgorithm;
use rand::RngCore;

use crate::{
    domain::dek::Dek,
    model::base::{AppResult, EncryptedData},
    ports::Encryptor,
};

pub struct AesGcmEncryptor {
    cipher: aes_gcm::Aes256Gcm,
}

impl AesGcmEncryptor {
    pub fn new(dek: &Dek) -> AppResult<Self> {
        Ok(Self {
            cipher: aes_gcm::Aes256Gcm::new_from_slice(&dek.key[..])?,
        })
    }

    /// Encrypts `plaintext` under the given nonce (no AAD).
    ///
    /// Private on purpose: production code only reaches it through
    /// [`Encryptor::encrypt`], which always draws a fresh random nonce. It exists
    /// so golden tests can run the exact production encryption with a fixed nonce
    /// and compare against fixed bytes.
    fn encrypt_with_nonce(&self, nonce: Vec<u8>, plaintext: &[u8]) -> AppResult<EncryptedData> {
        let ciphertext = self
            .cipher
            .encrypt(aes_gcm::Nonce::from_slice(&nonce), plaintext)?;

        Ok(EncryptedData {
            nonce,
            ciphertext,
            algorithm: EncryptionAlgorithm::Aes256Gcm,
        })
    }
}

impl Encryptor for AesGcmEncryptor {
    /// Encrypts with the DEK and a fresh random 96-bit nonce (the legacy chunk
    /// format: the nonce is returned for the DB row, not stored in the object).
    fn encrypt(&self, plaintext: &[u8]) -> AppResult<EncryptedData> {
        let mut nonce = vec![0u8; 12];
        rand::rng().fill_bytes(&mut nonce);
        self.encrypt_with_nonce(nonce, plaintext)
    }

    fn decrypt(&self, data: &EncryptedData) -> AppResult<Vec<u8>> {
        self.cipher
            .decrypt(
                aes_gcm::Nonce::from_slice(&data.nonce),
                data.ciphertext.as_ref(),
            )
            .map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        adapters::zstd_compressor::ZstdCompressor,
        ports::Compressor,
        test_fixtures::legacy::{
            CHUNK_COMPRESSED_HEX, CHUNK_NONCE, CHUNK_OBJECT_HEX, CHUNK_PLAINTEXT, dek, unhex,
        },
    };

    /// Golden (write direction): the production compressor and encryptor turn the
    /// fixed plaintext, DEK and nonce into exactly the fixture bytes of a legacy
    /// chunk object. If this fails, the legacy write path changed: existing
    /// backups may still read, but the change must be deliberate.
    #[test]
    fn legacy_chunk_object_golden_bytes() {
        let compressed = ZstdCompressor::new(4)
            .compress(CHUNK_PLAINTEXT)
            .expect("compress");
        assert_eq!(hex::encode(&compressed), CHUNK_COMPRESSED_HEX);

        let encrypted = AesGcmEncryptor::new(&dek())
            .expect("encryptor")
            .encrypt_with_nonce(CHUNK_NONCE.to_vec(), &compressed)
            .expect("encrypt");
        assert_eq!(encrypted.nonce, CHUNK_NONCE.to_vec());
        assert_eq!(hex::encode(&encrypted.ciphertext), CHUNK_OBJECT_HEX);
        assert_eq!(encrypted.algorithm, EncryptionAlgorithm::Aes256Gcm);
    }

    /// Golden (read direction): the fixture object decrypts with the raw DEK and
    /// the nonce from the DB row, and decompresses to the original plaintext.
    /// This must hold forever: every existing backup is in this format.
    #[test]
    fn legacy_chunk_object_golden_decrypts() {
        let encryptor = AesGcmEncryptor::new(&dek()).expect("encryptor");
        let compressed = encryptor
            .decrypt(&EncryptedData {
                nonce: CHUNK_NONCE.to_vec(),
                ciphertext: unhex(CHUNK_OBJECT_HEX),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            })
            .expect("legacy object decrypts");
        let plaintext = ZstdCompressor::new(4)
            .decompress(&compressed)
            .expect("decompress");
        assert_eq!(plaintext, CHUNK_PLAINTEXT);
    }

    /// The production `encrypt` draws a new random nonce each call (12 bytes), and
    /// its output still decrypts: the refactor onto `encrypt_with_nonce` kept the
    /// random-nonce behaviour.
    #[test]
    fn encrypt_uses_fresh_random_nonce() {
        let encryptor = AesGcmEncryptor::new(&dek()).expect("encryptor");
        let a = encryptor.encrypt(b"same input").expect("encrypt");
        let b = encryptor.encrypt(b"same input").expect("encrypt");
        assert_eq!(a.nonce.len(), 12);
        assert_ne!(a.nonce, b.nonce);
        assert_ne!(a.ciphertext, b.ciphertext);
        assert_eq!(encryptor.decrypt(&a).expect("decrypt"), b"same input");
    }
}
