//! Compatibility with data written by the released desktop app v0.7.0.
//!
//! The fixtures in `test_fixtures/v070` were produced by v0.7.0's own code
//! (see the README there). These tests run them through this version's
//! normal unlock and restore paths, end to end: the password unlocks the
//! wrapped key, and the DEK it yields restores the chunk object from its row.
//!
//! Only built without the `e2e` feature, because the v0.7.0 key was derived
//! with the real Argon2id settings.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use api_types::{
    auth::{LoginRequest, LoginResponse, Tokens},
    chunk::{ChunkStorageMeta, CreateChunkRequest},
    email_verification::{
        ResendVerificationRequest, ResendVerificationResponse, VerifyEmailRequest,
        VerifyEmailResponse,
    },
    encrypted_dek::{
        DekKeyType, GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
        StoreEncryptedDekResponse,
    },
    restore_file_info::RestoreChunkInfo,
    user::{AdminUserListResponse, UserCreateRequest, UserCreateResponse, UserInfo},
};
use async_trait::async_trait;
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::{
    adapters::local_fs_restore_file_writer::LocalFsRestoreFileWriter,
    applications::{
        restore::{already_restored::reader_matches_chunks, restore_file::restore_file},
        user::{application::unlock_dek, env::UserEnv},
    },
    domain::{
        chunk_codec::ChunkCodec,
        kdf_settings::{SaltForm, WrappedKeySalt},
    },
    model::{base::AppResult, file::ObjectKey},
    ports::{
        api::{ApiResult, encrypted_dek_api_port::EncryptedDekApiPort, user_api_port::UserApiPort},
        storage::StoragePort,
    },
    test_fixtures::v070,
};

/// User API that is never called by these tests.
struct UnusedUserApi;

#[async_trait]
impl UserApiPort for UnusedUserApi {
    async fn create_user(&self, _: UserCreateRequest) -> ApiResult<UserCreateResponse> {
        unimplemented!()
    }
    async fn login(&self, _: LoginRequest) -> ApiResult<LoginResponse> {
        unimplemented!()
    }
    async fn get_me(&self, _: &str) -> ApiResult<UserInfo> {
        unimplemented!()
    }
    async fn refresh(&self, _: &str) -> ApiResult<Tokens> {
        unimplemented!()
    }
    async fn logout(&self, _: &str) -> ApiResult<()> {
        unimplemented!()
    }
    async fn list_all_users(&self, _: &str, _: u32, _: u32) -> ApiResult<AdminUserListResponse> {
        unimplemented!()
    }
    async fn verify_email(&self, _: VerifyEmailRequest) -> ApiResult<VerifyEmailResponse> {
        unimplemented!()
    }
    async fn resend_verification(
        &self,
        _: ResendVerificationRequest,
    ) -> ApiResult<ResendVerificationResponse> {
        unimplemented!()
    }
    async fn request_password_reset(
        &self,
        _: api_types::password_reset::PasswordResetRequest,
    ) -> ApiResult<api_types::password_reset::PasswordResetResponse> {
        unimplemented!()
    }
}

/// Encrypted-key API that serves the one stored v0.7.0 row, the way the
/// server returns it, and counts writes (there must be none).
struct StoredKeyApi {
    row: StoreEncryptedDekRequest,
    writes: Arc<Mutex<usize>>,
}

#[async_trait]
impl EncryptedDekApiPort for StoredKeyApi {
    async fn store(&self, _: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        *self.writes.lock().expect("lock") += 1;
        unimplemented!("unlock must not write")
    }
    async fn create(&self, _: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        *self.writes.lock().expect("lock") += 1;
        unimplemented!("unlock must not write")
    }
    async fn get(&self, _: GetEncryptedDekRequest) -> ApiResult<GetEncryptedDekResponse> {
        Ok(GetEncryptedDekResponse {
            encrypted_key: self.row.encrypted_key.clone(),
            salt: self.row.salt.clone(),
        })
    }
}

/// User env over [`StoredKeyApi`].
struct CompatUserEnv {
    keys: StoredKeyApi,
}

impl UserEnv for CompatUserEnv {
    type UserApi = UnusedUserApi;
    type EncryptedDekApi = StoredKeyApi;

    fn user_api(&self) -> &Self::UserApi {
        &UnusedUserApi
    }
    fn encrypted_dek_api(&self) -> &Self::EncryptedDekApi {
        &self.keys
    }
}

/// Read-only storage holding the v0.7.0 objects by key.
#[derive(Clone, Default)]
struct FixtureStorage {
    objects: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}

#[async_trait]
impl StoragePort for FixtureStorage {
    async fn put(&self, _: &ObjectKey, _: Vec<u8>) -> AppResult<()> {
        unimplemented!("restore must not write to storage")
    }
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        self.objects
            .lock()
            .expect("lock")
            .get(key.as_str())
            .cloned()
            .ok_or_else(|| crate::model::app_error::AppError::NotFound {
                message: format!("no object {}", key.as_str()),
                source: None,
            })
    }
    async fn delete(&self, _: &ObjectKey) -> AppResult<()> {
        unimplemented!()
    }
    async fn list(&self, _: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        unimplemented!()
    }
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        Ok(self
            .objects
            .lock()
            .expect("lock")
            .contains_key(key.as_str()))
    }
}

/// The v0.7.0 wrapped-key row, parsed with this version's API types.
fn wrapped_key_row() -> StoreEncryptedDekRequest {
    serde_json::from_str(v070::WRAPPED_KEY_JSON).expect("v0.7.0 key row parses")
}

/// The v0.7.0 chunk row, parsed with this version's API types, as the
/// restore manifest entry the server returns for it.
fn restore_entry() -> RestoreChunkInfo {
    let row: CreateChunkRequest =
        serde_json::from_str(v070::CHUNK_ROW_JSON).expect("v0.7.0 chunk row parses");
    RestoreChunkInfo {
        chunk_id: uuid::Uuid::now_v7(),
        chunk_index: row.chunk_index,
        hash: row.hash,
        size: row.size as i64,
        storage_meta: row.storage_meta,
    }
}

/// The fixtures are what v0.7.0 writes: a bare-salt key row, and a chunk row
/// whose id is the plaintext SHA-256, named `{user_id}/{hex}`, with the nonce
/// in the row.
#[test]
fn v070_fixtures_have_the_released_shape() {
    let key = wrapped_key_row();
    assert_eq!(
        WrappedKeySalt::parse(&key.salt)
            .expect("salt parses")
            .form(),
        SaltForm::LegacyBare
    );

    let entry = restore_entry();
    let sha: [u8; 32] = Sha256::digest(v070::plaintext()).into();
    assert_eq!(entry.hash, sha.to_vec());
    assert_eq!(entry.size as usize, v070::plaintext().len());
    let ChunkStorageMeta::ObjectStore(meta) = &entry.storage_meta;
    assert_eq!(meta.key, format!("{}/{}", v070::USER_ID, hex::encode(sha)));
    assert_eq!(meta.hash, hex::encode(sha));
    let nonce = &meta
        .encryption
        .as_ref()
        .expect("legacy row has a nonce")
        .nonce;
    assert_eq!(nonce.len(), 12);
    // A legacy object has no header; it is not mistaken for anything else.
    assert!(!v070::CHUNK_OBJECT.starts_with(b"CLv2"));
}

/// End to end: the v0.7.0 password unlocks the v0.7.0 wrapped key without
/// rewriting it, and the DEK restores the v0.7.0 chunk to the original file.
/// The "already restored" check also recognises the restored copy.
#[tokio::test]
async fn v070_key_unlocks_and_its_chunk_restores() {
    let writes = Arc::new(Mutex::new(0));
    let env = CompatUserEnv {
        keys: StoredKeyApi {
            row: wrapped_key_row(),
            writes: writes.clone(),
        },
    };

    let dek = unlock_dek(&env, v070::PASSWORD, DekKeyType::Password)
        .await
        .expect("v0.7.0 key unlocks");
    assert_eq!(*writes.lock().expect("lock"), 0, "unlock must not re-wrap");

    let entry = restore_entry();
    let ChunkStorageMeta::ObjectStore(meta) = &entry.storage_meta;
    let storage = FixtureStorage::default();
    storage
        .objects
        .lock()
        .expect("lock")
        .insert(meta.key.clone(), v070::CHUNK_OBJECT.to_vec());

    let dir = tempfile::tempdir().expect("temp dir");
    let dest = dir.path().join("restored.txt");
    let mut rx = restore_file(
        storage,
        LocalFsRestoreFileWriter,
        vec![entry.clone()],
        dest.clone(),
        dek.clone(),
        CancellationToken::new(),
    );
    let mut restored_chunks = 0;
    while let Some(result) = rx.recv().await {
        result.expect("v0.7.0 chunk restores");
        restored_chunks += 1;
    }
    assert_eq!(restored_chunks, 1);
    assert_eq!(
        std::fs::read(&dest).expect("restored file"),
        v070::plaintext()
    );

    let codec = ChunkCodec::new(&dek).expect("codec");
    let mut file = tokio::fs::File::open(&dest).await.expect("open");
    assert!(
        reader_matches_chunks(&mut file, &[entry], &codec)
            .await
            .expect("check runs")
    );
}

/// A wrong password does not unlock the v0.7.0 key.
#[tokio::test]
async fn v070_key_refuses_a_wrong_password() {
    let env = CompatUserEnv {
        keys: StoredKeyApi {
            row: wrapped_key_row(),
            writes: Arc::default(),
        },
    };
    assert!(
        unlock_dek(&env, "not the password", DekKeyType::Password)
            .await
            .is_err()
    );
}
