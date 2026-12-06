use crate::core::{CoreResult, encrypted_dek::env::EncryptedDekEnv, ports::EncryptedDekRepo};
use api_types::encrypted_dek::{
    GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
    StoreEncryptedDekResponse,
};
use uuid::Uuid;

pub async fn store<E: EncryptedDekEnv>(
    env: E,
    user_id: Uuid,
    request: StoreEncryptedDekRequest,
) -> CoreResult<StoreEncryptedDekResponse> {
    let response = env.encrypted_dek_repo().store(user_id, request).await?;
    Ok(response)
}

/// Stores the user's key of `request.key_type` only if the account has none yet.
///
/// First-time encryption setup (and creating a first recovery key) uses this so two
/// computers setting up at the same moment cannot overwrite each other's key: the
/// repository refuses atomically with `Conflict` and leaves the existing key as it
/// is. Replacing a key on purpose (password change, recovery key replace) keeps
/// using [`store`].
pub async fn create<E: EncryptedDekEnv>(
    env: E,
    user_id: Uuid,
    request: StoreEncryptedDekRequest,
) -> CoreResult<StoreEncryptedDekResponse> {
    let key_type = request.key_type.to_string();
    let response = env.encrypted_dek_repo().create(user_id, request).await?;
    tracing::info!(%user_id, %key_type, "Encryption key created");
    Ok(response)
}

pub async fn get<E: EncryptedDekEnv>(
    env: E,
    user_id: Uuid,
    request: GetEncryptedDekRequest,
) -> CoreResult<GetEncryptedDekResponse> {
    let response = env
        .encrypted_dek_repo()
        .get(user_id, request.key_type)
        .await?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    //! `create` must never replace an existing key, while `store` still does.
    //! The in-memory repo mirrors the SQL: one row per (user, key type). The
    //! atomicity of the real insert is covered by the
    //! `e2e_encryption_key_create_only` integration test.

    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
    };

    use api_types::{
        common::{Base64EncryptedData, EncryptionAlgorithm},
        encrypted_dek::DekKeyType,
    };
    use async_trait::async_trait;

    use super::*;
    use crate::core::CoreError;

    #[derive(Clone, Default)]
    struct MemDeks {
        rows: Arc<Mutex<HashMap<(Uuid, String), String>>>,
    }

    impl MemDeks {
        /// The stored salt, used here as a marker of which write won.
        fn salt(&self, user_id: Uuid, key_type: DekKeyType) -> Option<String> {
            self.rows
                .lock()
                .ok()?
                .get(&(user_id, key_type.to_string()))
                .cloned()
        }
    }

    #[async_trait]
    impl EncryptedDekRepo for MemDeks {
        async fn store(
            &self,
            user_id: Uuid,
            request: StoreEncryptedDekRequest,
        ) -> CoreResult<StoreEncryptedDekResponse> {
            self.rows
                .lock()
                .map_err(|_| CoreError::internal("lock"))?
                .insert((user_id, request.key_type.to_string()), request.salt);
            Ok(StoreEncryptedDekResponse { id: Uuid::now_v7() })
        }

        async fn create(
            &self,
            user_id: Uuid,
            request: StoreEncryptedDekRequest,
        ) -> CoreResult<StoreEncryptedDekResponse> {
            let mut rows = self.rows.lock().map_err(|_| CoreError::internal("lock"))?;
            let key = (user_id, request.key_type.to_string());
            if rows.contains_key(&key) {
                return Err(CoreError::conflict("exists"));
            }
            rows.insert(key, request.salt);
            Ok(StoreEncryptedDekResponse { id: Uuid::now_v7() })
        }

        async fn get(
            &self,
            _user_id: Uuid,
            _key_type: DekKeyType,
        ) -> CoreResult<GetEncryptedDekResponse> {
            Err(CoreError::not_found("unused in these tests"))
        }
    }

    #[derive(Clone)]
    struct TestEnv(MemDeks);

    impl EncryptedDekEnv for TestEnv {
        type Repo = MemDeks;
        fn encrypted_dek_repo(&self) -> &Self::Repo {
            &self.0
        }
    }

    fn req(key_type: DekKeyType, salt: &str) -> StoreEncryptedDekRequest {
        StoreEncryptedDekRequest {
            key_type,
            encrypted_key: Base64EncryptedData {
                ciphertext: "AAAA".to_string(),
                nonce: "AAAA".to_string(),
                algorithm: EncryptionAlgorithm::Aes256Gcm,
            },
            salt: salt.to_string(),
        }
    }

    /// The first create stores the key; a second create of the same type is a
    /// Conflict and the first key stays.
    #[tokio::test]
    async fn create_refuses_when_a_key_exists_and_keeps_it() {
        let env = TestEnv(MemDeks::default());
        let user = Uuid::now_v7();
        create(env.clone(), user, req(DekKeyType::Password, "first"))
            .await
            .expect("first create");
        let second = create(env.clone(), user, req(DekKeyType::Password, "second")).await;
        assert!(
            matches!(second, Err(CoreError::Conflict { .. })),
            "{second:?}"
        );
        assert_eq!(
            env.0.salt(user, DekKeyType::Password).as_deref(),
            Some("first")
        );
    }

    /// Key types and users are independent: a password key does not block a first
    /// recovery key, and one user's key does not block another user.
    #[tokio::test]
    async fn create_is_per_user_and_key_type() {
        let env = TestEnv(MemDeks::default());
        let (alice, bob) = (Uuid::now_v7(), Uuid::now_v7());
        create(env.clone(), alice, req(DekKeyType::Password, "a"))
            .await
            .expect("alice password");
        create(env.clone(), alice, req(DekKeyType::Recovery, "a-rec"))
            .await
            .expect("alice recovery");
        create(env.clone(), bob, req(DekKeyType::Password, "b"))
            .await
            .expect("bob password");
    }

    /// The upsert stays available for deliberate replacement (password change,
    /// recovery key replace, older apps).
    #[tokio::test]
    async fn store_still_replaces() {
        let env = TestEnv(MemDeks::default());
        let user = Uuid::now_v7();
        create(env.clone(), user, req(DekKeyType::Password, "old"))
            .await
            .expect("create");
        store(env.clone(), user, req(DekKeyType::Password, "new"))
            .await
            .expect("store");
        assert_eq!(
            env.0.salt(user, DekKeyType::Password).as_deref(),
            Some("new")
        );
    }
}
