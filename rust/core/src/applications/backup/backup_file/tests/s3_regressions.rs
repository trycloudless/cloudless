//! S3 regression scenarios for the v0.10.0 release, run on the in-memory fakes of
//! `backup_file`'s test module (no network, no AWS account, no API server).
//!
//! 1. **Credential denial -> reconnect -> resume -> byte-identical restore.** The
//!    access keys of an S3 storage are revoked in the middle of a backup. The
//!    run must fail loudly with `AuthTokenExpired` for that storage (what the
//!    job uses to mark it for reconnect) and never mark the version complete. The user then
//!    reconnects with new keys (the real `rekey_s3_credentials`, which keeps the
//!    bucket and region). The next run resumes the same server version, uploads
//!    the missing chunks, completes, and restores the exact original bytes.
//!    (Known extra cost, pinned by the test: a chunk registered before the
//!    denial is written once more on resume.) Restoring with the revoked keys fails with an error,
//!    never with partial data.
//! 2. **Two devices sharing one bucket.** Two computers of one user back up the
//!    same path to the same S3 bucket. Each gets its own version history (both
//!    start at version 1, neither sees a 409 from the other), each restores its
//!    own bytes, and identical content is stored once and shared (dedup by user
//!    and storage, CLAUDE.md 2.3) without merging the version histories.
//!
//! What these tests do not prove (see `docs/engineering/functional-tests-list.md`):
//! the denial error here is the `AppError` the real storage-bound
//! `S3StorageAdaptor` returns for a 403 `InvalidAccessKeyId` (checked against a
//! local HTTP stub in `s3_storage_adaptor.rs`, and through the job loop in
//! `backup_job.rs`), not a live AWS response; and the per-device version isolation of the real PostgreSQL
//! server is modelled by `FakeVersionServer` (keyed by `(backup_config_id,
//! name_blind_index)` like the server), not run against it.

use std::collections::HashSet;

use api_types::remote_storage::{RemoteStorageConfig, S3Credentials};

use super::*;
use crate::applications::config::application::rekey_s3_credentials;

// -------------------------------------------------------------------------
// Fake S3 account: buckets plus the access keys IAM currently accepts
// -------------------------------------------------------------------------

/// The error a storage-bound `S3StorageAdaptor` returns when S3 rejects the
/// access keys themselves (403 `InvalidAccessKeyId`: deleted or deactivated key):
/// `AuthTokenExpired` for that storage, which the job turns into "mark storage
/// for reconnect" (see the credential tests in `s3_storage_adaptor.rs`).
fn s3_keys_rejected_error(storage_id: Uuid) -> AppError {
    AppError::AuthTokenExpired { storage_id }
}

/// The error the real adaptor returns for any other S3 service error, here a
/// missing bucket (`NoSuchBucket`).
fn s3_service_error() -> AppError {
    AppError::Internal {
        message: "unexpected s3 error".into(),
        source: None,
    }
}

/// Shared state of the fake S3 account.
#[derive(Default)]
struct FakeS3State {
    /// Access key ids IAM accepts right now.
    valid_keys: HashSet<String>,
    /// When set, `(access key, n)`: the key is revoked right after its n-th
    /// successful upload, as if the user deleted it in the IAM console mid-run.
    revoke_after_puts: Option<(String, usize)>,
}

/// One S3 account: named buckets (each a [`MockStorage`]) and the set of access
/// keys that are currently allowed to use them.
#[derive(Clone, Default)]
struct FakeS3Account {
    buckets: Arc<Mutex<HashMap<String, MockStorage>>>,
    state: Arc<Mutex<FakeS3State>>,
}

impl FakeS3Account {
    /// Creates an empty bucket named `name`.
    fn create_bucket(&self, name: &str) {
        self.buckets
            .lock()
            .unwrap()
            .insert(name.to_string(), MockStorage::new());
    }

    /// The bucket's in-memory store, for assertions; panics if it does not exist.
    fn bucket(&self, name: &str) -> MockStorage {
        self.buckets
            .lock()
            .unwrap()
            .get(name)
            .cloned()
            .expect("bucket exists")
    }

    /// Lets IAM accept `access_key`.
    fn allow_key(&self, access_key: &str) {
        self.state
            .lock()
            .unwrap()
            .valid_keys
            .insert(access_key.to_string());
    }

    /// Revokes `access_key` right after its `n`-th successful upload.
    fn revoke_after_puts(&self, access_key: &str, n: usize) {
        self.state.lock().unwrap().revoke_after_puts = Some((access_key.to_string(), n));
    }

    /// A client for these credentials, like
    /// `S3StorageAdaptor::new(creds).with_storage_id(storage_id)` in the backup
    /// job: building it never contacts S3, so wrong keys only show on first use.
    fn connect(&self, creds: &S3Credentials, storage_id: Uuid) -> FakeS3Client {
        FakeS3Client {
            account: self.clone(),
            access_key: creds.access_key.clone(),
            bucket: creds.bucket.clone(),
            storage_id,
        }
    }
}

/// A `StoragePort` bound to one access key and one bucket of a [`FakeS3Account`].
/// Every call first checks the key with "IAM"; a rejected key returns the error
/// the real storage-bound adaptor returns for a 403 `InvalidAccessKeyId`.
#[derive(Clone)]
struct FakeS3Client {
    account: FakeS3Account,
    access_key: String,
    bucket: String,
    /// The remote storage the client serves (named in the rejection error).
    storage_id: Uuid,
}

impl FakeS3Client {
    /// The bucket to use, or the rejected-keys error when IAM no longer accepts
    /// the key. A missing bucket is a generic service error, as in the real adaptor.
    fn authorised_bucket(&self) -> AppResult<MockStorage> {
        if !self
            .account
            .state
            .lock()
            .unwrap()
            .valid_keys
            .contains(&self.access_key)
        {
            return Err(s3_keys_rejected_error(self.storage_id));
        }
        self.account
            .buckets
            .lock()
            .unwrap()
            .get(&self.bucket)
            .cloned()
            .ok_or_else(s3_service_error)
    }

    /// Counts a successful upload and revokes the key when its budget runs out.
    fn after_successful_put(&self) {
        let mut state = self.account.state.lock().unwrap();
        let revoke = match &mut state.revoke_after_puts {
            Some((key, left)) if *key == self.access_key => {
                *left = left.saturating_sub(1);
                *left == 0
            }
            _ => false,
        };
        if revoke {
            state.valid_keys.remove(&self.access_key);
            state.revoke_after_puts = None;
        }
    }
}

#[async_trait]
impl StoragePort for FakeS3Client {
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        self.authorised_bucket()?.put(key, data).await?;
        self.after_successful_put();
        Ok(())
    }
    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        self.authorised_bucket()?.get(key).await
    }
    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        self.authorised_bucket()?.delete(key).await
    }
    async fn list(&self, prefix: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        self.authorised_bucket()?.list(prefix).await
    }
    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        self.authorised_bucket()?.exists(key).await
    }
}

/// Restores a version through any storage, like `restore_version` but returning
/// the first error instead of panicking, so a denied restore can be asserted.
async fn try_restore_version(
    env: &TestEnv,
    storage: &dyn StoragePort,
    dek: &Dek,
    version_id: Uuid,
) -> AppResult<Vec<u8>> {
    let codec = ChunkCodec::new(dek)?;
    let compressor = ZstdCompressor::new(4);
    let chunks = env
        .chunk_api
        .get_chunks_for_version(GetFileVersionChunksRequest { version_id })
        .await?
        .chunks;
    let mut out = vec![];
    for chunk in &chunks {
        let (data, _) = restore_single_chunk(storage, &codec, &compressor, chunk).await?;
        out.extend_from_slice(&data);
    }
    Ok(out)
}

/// Object keys uploaded to `bucket` so far (from its `put:` log), in order.
fn uploaded_keys(bucket: &MockStorage) -> Vec<String> {
    bucket
        .log
        .lock()
        .unwrap()
        .iter()
        .filter_map(|entry| entry.strip_prefix("put:").map(str::to_string))
        .collect()
}

// -------------------------------------------------------------------------
// Scenario 1: credential denial -> reconnect -> resume -> restore
// -------------------------------------------------------------------------

/// The S3 keys are revoked after the first chunk of a three-chunk file is
/// uploaded. The run ends with the rejected-keys error (`AuthTokenExpired` for
/// the storage) and the version is not marked
/// complete. After reconnecting with new keys (same bucket and region, through
/// the real `rekey_s3_credentials`), the next run:
/// - replays the same server version (version 1, same id; no second version);
/// - uploads the missing chunks, each at most once (and, today, rewrites the one
///   chunk registered before the denial; see the comment at the assertion);
/// - marks the version complete;
/// - restores byte-identical with the new keys.
///
/// A restore with the revoked keys fails with the same error and yields no bytes.
#[tokio::test]
async fn s3_keys_revoked_mid_backup_then_reconnect_resumes_and_restores_byte_identical() {
    let data = multi_chunk_data(); // 4 MiB + 4 MiB + tail: three chunks
    let (_dir, candidate) = temp_candidate(&data);
    let dek = Dek::generate().unwrap();
    let user_id = Uuid::now_v7();
    let storage_id = Uuid::now_v7();
    let env = TestEnv {
        file_version_api: MockFileVersionApi::with_server(FakeVersionServer::default()),
        ..make_env().await
    };

    // The storage as registered: old keys, bucket "family-backups".
    let account = FakeS3Account::default();
    account.create_bucket("family-backups");
    let old_creds = S3Credentials {
        access_key: "AKIAOLDKEY".into(),
        secret: "old-secret".into(),
        region: "eu-west-1".into(),
        bucket: "family-backups".into(),
    };
    account.allow_key(&old_creds.access_key);
    // The user deletes the old key in IAM while the first chunk is in flight.
    account.revoke_after_puts(&old_creds.access_key, 1);
    let old_client = account.connect(&old_creds, storage_id);

    // --- Run 1: denied part-way ---------------------------------------------
    let first = collect_events(backup_file(
        env.clone(),
        old_client.clone(),
        candidate.clone(),
        FAKE_DEFAULT_CONFIG,
        Uuid::from_u128(2),
        storage_id,
        user_id,
        dek.clone(),
        ServerVersionCache::new(),
    ))
    .await;
    assert!(!first.completed, "a denied run must not report Completed");
    let error = first
        .error
        .expect("the 403 must surface, never be swallowed");
    assert!(
        matches!(error, AppError::AuthTokenExpired { storage_id: id } if id == storage_id),
        "the rejected-keys error reaches the caller unchanged (so the job marks \
         this storage for reconnect), got {error:?}"
    );
    assert_eq!(
        first.versions.len(),
        1,
        "the version was created before uploads"
    );
    let (version_id, version) = first.versions[0];
    assert_eq!(version, 1);
    assert!(
        statuses_of(&env, version_id).is_empty(),
        "a partly uploaded version is never marked UploadCompleted"
    );
    let bucket = account.bucket("family-backups");
    let stored_after_denial: HashSet<String> = bucket.stored_keys().into_iter().collect();
    assert_eq!(
        stored_after_denial.len(),
        1,
        "exactly the one chunk uploaded before the revocation is in the bucket"
    );

    // --- Reconnect with new keys --------------------------------------------
    // The real rekey keeps bucket and region from the stored config, so the new
    // client addresses the same bucket (and the chunks already in it).
    let new_creds = rekey_s3_credentials(
        RemoteStorageConfig::Aws(old_creds.clone()),
        "  AKIANEWKEY ",
        " new-secret ",
    )
    .expect("rekey");
    assert_eq!(new_creds.bucket, old_creds.bucket);
    assert_eq!(new_creds.region, old_creds.region);
    assert_eq!(new_creds.access_key, "AKIANEWKEY", "keys are trimmed");
    account.allow_key(&new_creds.access_key);
    let new_client = account.connect(&new_creds, storage_id);

    // --- Run 2: resume with the new keys ------------------------------------
    let puts_before_resume = uploaded_keys(&bucket).len();
    let second = collect_events(backup_file(
        env.clone(),
        new_client.clone(),
        candidate.clone(),
        FAKE_DEFAULT_CONFIG,
        Uuid::from_u128(2),
        storage_id,
        user_id,
        dek.clone(),
        ServerVersionCache::new(),
    ))
    .await;
    assert!(second.error.is_none(), "{:?}", second.error);
    assert!(second.completed);
    assert_eq!(
        second.versions,
        vec![(version_id, 1)],
        "the resumed run replays the same server version; no version 2"
    );
    assert_eq!(
        env.file_version_api
            .server()
            .max_version(&candidate.blind_index),
        Some(1)
    );
    let resumed_puts: Vec<String> = uploaded_keys(&bucket)[puts_before_resume..].to_vec();
    // Pinned current behaviour (correct, but costs one extra upload; follow-up in
    // the test inventory): chunk 0 was uploaded *and registered* by run 1. On
    // resume its registration is a replay, and the server replays the stored
    // response, which says `existed_in_db: false` (the row was new back then).
    // Together with "object already in storage" that reads as "object without a
    // row", so the client rewrites the object and patches the row (storage is
    // untrusted). Every chunk is written at most once per run, and the two
    // missing chunks are uploaded.
    let resumed_set: HashSet<&String> = resumed_puts.iter().collect();
    assert_eq!(
        resumed_set.len(),
        resumed_puts.len(),
        "no chunk is uploaded twice in one run"
    );
    let missing: Vec<&String> = resumed_puts
        .iter()
        .filter(|key| !stored_after_denial.contains(*key))
        .collect();
    assert_eq!(missing.len(), 2, "both missing chunks are uploaded");
    assert_eq!(
        resumed_puts.len(),
        3,
        "known extra cost: the chunk registered before the denial is rewritten once"
    );
    assert_eq!(
        env.chunk_api.meta_updates.lock().unwrap().len(),
        1,
        "the rewritten chunk's row is patched to the new object"
    );
    assert_eq!(
        env.chunk_api.created.lock().unwrap().len(),
        3,
        "three chunk rows in total; the resumed registration of chunk 0 is a replay"
    );
    assert_eq!(
        statuses_of(&env, version_id),
        vec![
            FileVersionStatus::UploadCompleted,
            FileVersionStatus::VerifiedOnRemoteStorage
        ]
    );

    // --- Restore -------------------------------------------------------------
    let denied = try_restore_version(&env, &old_client, &dek, version_id).await;
    assert!(
        matches!(denied, Err(AppError::AuthTokenExpired { storage_id: id }) if id == storage_id),
        "restoring with revoked keys fails loudly, never with partial bytes"
    );
    let restored = try_restore_version(&env, &new_client, &dek, version_id)
        .await
        .expect("restore with the reconnected keys");
    assert_eq!(restored.len(), data.len());
    assert!(restored == data, "restored bytes differ from the original");
}

/// Keys that are wrong from the start (e.g. pasted with a typo): the very first
/// storage call is refused, the run fails with the rejected-keys error, nothing is
/// uploaded and the version stays incomplete. After reconnecting, the same
/// version completes and restores.
#[tokio::test]
async fn s3_keys_denied_from_the_start_upload_nothing_then_reconnect_completes() {
    let data = b"quarterly report, final".to_vec();
    let (_dir, candidate) = temp_candidate(&data);
    let dek = Dek::generate().unwrap();
    let user_id = Uuid::now_v7();
    let storage_id = Uuid::now_v7();
    let env = TestEnv {
        file_version_api: MockFileVersionApi::with_server(FakeVersionServer::default()),
        ..make_env().await
    };
    let account = FakeS3Account::default();
    account.create_bucket("b");
    let bad = S3Credentials {
        access_key: "AKIATYPO".into(),
        secret: "s".into(),
        region: "us-east-1".into(),
        bucket: "b".into(),
    };
    // "AKIATYPO" is never allowed.

    let first = collect_events(start_backup_with(
        &env,
        account.connect(&bad, storage_id),
        &candidate,
        storage_id,
        user_id,
        &dek,
    ))
    .await;
    assert!(!first.completed);
    assert!(
        matches!(first.error, Some(AppError::AuthTokenExpired { storage_id: id }) if id == storage_id),
        "{:?}",
        first.error
    );
    assert!(account.bucket("b").stored_keys().is_empty());
    let (version_id, _) = first.versions[0];
    assert!(statuses_of(&env, version_id).is_empty());

    let good = rekey_s3_credentials(RemoteStorageConfig::Aws(bad), "AKIAGOOD", "s2").unwrap();
    account.allow_key("AKIAGOOD");
    let client = account.connect(&good, storage_id);
    let second = collect_events(start_backup_with(
        &env,
        client.clone(),
        &candidate,
        storage_id,
        user_id,
        &dek,
    ))
    .await;
    assert!(second.error.is_none(), "{:?}", second.error);
    assert!(second.completed);
    assert_eq!(second.versions, vec![(version_id, 1)]);
    assert_eq!(
        try_restore_version(&env, &client, &dek, version_id)
            .await
            .unwrap(),
        data
    );
}

/// `start_backup` with any storage (the module's helper takes a `MockStorage`).
fn start_backup_with<S: StoragePort + 'static>(
    env: &TestEnv,
    storage: S,
    candidate: &ClientBackupCandidate,
    storage_id: Uuid,
    user_id: Uuid,
    dek: &Dek,
) -> mpsc::Receiver<AppResult<BackupFileEvent>> {
    backup_file(
        env.clone(),
        storage,
        candidate.clone(),
        FAKE_DEFAULT_CONFIG,
        Uuid::from_u128(2),
        storage_id,
        user_id,
        dek.clone(),
        ServerVersionCache::new(),
    )
}

// -------------------------------------------------------------------------
// Scenario 2: two devices, one bucket
// -------------------------------------------------------------------------

/// One computer of the user: its own backup config, device id and local index.
/// The server (versions and chunks) and the bucket are shared.
struct Device {
    env: TestEnv,
    backup_config_id: Uuid,
    device_id: Uuid,
}

impl Device {
    /// A device whose server-side state lives in `server_versions` and `chunks`.
    async fn new(
        server_versions: &MockFileVersionApi,
        chunks: &MockChunkApi,
        backup_config_id: u128,
        device_id: u128,
    ) -> Self {
        Self {
            env: TestEnv {
                file_version_api: server_versions.clone(),
                chunk_api: chunks.clone(),
                local_index: SqliteLocalIndex::open_in_memory().await.unwrap(),
            },
            backup_config_id: Uuid::from_u128(backup_config_id),
            device_id: Uuid::from_u128(device_id),
        }
    }

    /// Backs up `data` as `candidate`'s path with `base_version`, to completion.
    /// Returns `(version id, version number)`; panics on any error.
    #[allow(
        clippy::too_many_arguments,
        reason = "test helper; the arguments are one backup_file call's context"
    )]
    async fn back_up(
        &self,
        bucket: &MockStorage,
        candidate: &ClientBackupCandidate,
        data: &[u8],
        base_version: Option<u32>,
        storage_id: Uuid,
        user_id: Uuid,
        dek: &Dek,
    ) -> (Uuid, u32) {
        std::fs::write(&candidate.path, data).unwrap();
        let candidate = ClientBackupCandidate {
            size: data.len() as i64,
            base_version,
            ..candidate.clone()
        };
        let events = collect_events(backup_file(
            self.env.clone(),
            bucket.clone(),
            candidate,
            self.backup_config_id,
            self.device_id,
            storage_id,
            user_id,
            dek.clone(),
            ServerVersionCache::new(),
        ))
        .await;
        assert!(events.error.is_none(), "{:?}", events.error);
        assert!(events.completed);
        assert_eq!(events.versions.len(), 1, "no conflict retry expected");
        events.versions[0]
    }
}

/// Two computers of one user back up the same path ("same blind index") to the
/// same bucket and storage:
/// - both get version 1 with `base_version = None`: the other device's history
///   never causes a 409 and is never adopted;
/// - device A's version 2 does not move device B's history;
/// - each version restores its own device's bytes;
/// - identical content on both devices is one chunk row and one object (dedup
///   by user and storage), yet two distinct versions in two histories;
/// - every object is a content-addressed chunk under the user's prefix: the
///   bucket holds no per-device state that could be read back as metadata.
#[tokio::test]
async fn two_devices_sharing_a_bucket_keep_separate_version_histories_and_restore_own_bytes() {
    let dek = Dek::generate().unwrap();
    let user_id = Uuid::now_v7();
    let storage_id = Uuid::now_v7();
    let server = MockFileVersionApi::with_server(FakeVersionServer::default());
    let chunks = MockChunkApi::new();
    let bucket = MockStorage::new();
    let laptop = Device::new(&server, &chunks, 0xA1, 0xA2).await;
    let desktop = Device::new(&server, &chunks, 0xB1, 0xB2).await;

    // The same relative path on both computers: same blind index, different
    // local files.
    let (_laptop_dir, laptop_file) = temp_candidate(b"");
    let (_desktop_dir, desktop_file) = temp_candidate(b"");
    assert_eq!(laptop_file.blind_index, desktop_file.blind_index);

    let laptop_v1 = b"laptop: plan v1".to_vec();
    let desktop_v1 = b"desktop: a different plan".to_vec();
    let laptop_v2 = b"laptop: plan v2, edited".to_vec();

    let (l1, n) = laptop
        .back_up(
            &bucket,
            &laptop_file,
            &laptop_v1,
            None,
            storage_id,
            user_id,
            &dek,
        )
        .await;
    assert_eq!(n, 1);
    let (d1, n) = desktop
        .back_up(
            &bucket,
            &desktop_file,
            &desktop_v1,
            None,
            storage_id,
            user_id,
            &dek,
        )
        .await;
    assert_eq!(n, 1, "the desktop starts its own history at 1, not 2");
    let (l2, n) = laptop
        .back_up(
            &bucket,
            &laptop_file,
            &laptop_v2,
            Some(1),
            storage_id,
            user_id,
            &dek,
        )
        .await;
    assert_eq!(n, 2);
    assert_ne!(l1, d1);

    {
        let s = server.server();
        let blind = &laptop_file.blind_index;
        assert_eq!(s.max_version_in(laptop.backup_config_id, blind), Some(2));
        assert_eq!(
            s.max_version_in(desktop.backup_config_id, blind),
            Some(1),
            "the laptop's version 2 does not move the desktop's history"
        );
    }

    // Each version restores its own device's bytes.
    assert_eq!(
        restore_version(&laptop.env, &bucket, &dek, l1).await,
        laptop_v1
    );
    assert_eq!(
        restore_version(&laptop.env, &bucket, &dek, l2).await,
        laptop_v2
    );
    assert_eq!(
        restore_version(&desktop.env, &bucket, &dek, d1).await,
        desktop_v1
    );

    // The desktop now saves the laptop's first version byte for byte.
    let rows_before = chunks.rows.lock().unwrap().len();
    let puts_before = uploaded_keys(&bucket).len();
    let (d2, n) = desktop
        .back_up(
            &bucket,
            &desktop_file,
            &laptop_v1,
            Some(1),
            storage_id,
            user_id,
            &dek,
        )
        .await;
    assert_eq!(n, 2, "next version in the desktop's own history");
    assert_ne!(d2, l1, "same bytes, still a separate version");
    assert_eq!(
        chunks.rows.lock().unwrap().len(),
        rows_before,
        "identical content shares the existing chunk row"
    );
    assert_eq!(
        uploaded_keys(&bucket).len(),
        puts_before,
        "identical content is not uploaded again"
    );
    assert_eq!(
        restore_version(&desktop.env, &bucket, &dek, d2).await,
        laptop_v1
    );
    assert_eq!(
        server
            .server()
            .max_version_in(laptop.backup_config_id, &laptop_file.blind_index),
        Some(2),
        "the desktop's dedup did not touch the laptop's history"
    );

    // Every object is a chunk under `{user_id}/`, named by its keyed id.
    let prefix = format!("{user_id}/");
    for key in bucket.stored_keys() {
        assert!(key.starts_with(&prefix), "unexpected object {key}");
    }
    assert_eq!(bucket.stored_keys().len(), 3, "three distinct contents");
}

/// A replay of the laptop's exact create request from the desktop (same path,
/// same base version) is not answered with the laptop's stored version: the
/// idempotency key includes the backup config, so two devices never share a
/// replayed response.
#[tokio::test]
async fn same_request_from_two_devices_never_replays_the_other_devices_version() {
    let blind = vec![7, 8, 9];
    let laptop_key = file_version_idempotency_key(Uuid::from_u128(0xA1), &blind, None);
    let desktop_key = file_version_idempotency_key(Uuid::from_u128(0xB1), &blind, None);
    assert_ne!(laptop_key, desktop_key);
}
