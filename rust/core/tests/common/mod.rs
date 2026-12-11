//! Helpers shared by the end-to-end test binaries (`e2e_backup_restore`,
//! `e2e_gdrive_restore`).
//!
//! Each file under `tests/` is its own crate, so a helper used by one binary and
//! not the other would warn as dead code there; hence the `allow` below.

#![allow(dead_code)]

use std::io::Write;
use std::path::Path;

use api_types::{
    backup::BackupResult,
    backup_config::BackupExclusionConfig,
    remote_storage::{CreateRemoteStorageRequest, RemoteStorageConfig, RemoteStorageType},
    restore::RestoreResult,
};
use cloudless_core::{
    adapters::aes_gcm_encryptor::AesGcmEncryptor,
    app_env::AppEnv,
    applications::{
        backup::backup_config::encrypt_create_config_request, config::application as config_app,
    },
    domain::{
        dek::Dek,
        derived_keys::DerivedKeys,
        metadata_crypto::{EncryptedMetadata, decrypt_file_path},
    },
    ports::Encryptor,
};
use rand::RngCore;
use tokio::sync::mpsc;
use uuid::Uuid;

/// Writes `content` to `base_dir/relative_path`, creating parent directories as needed.
pub fn write_file(base_dir: &Path, relative_path: &str, content: &[u8]) {
    let full_path = base_dir.join(relative_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent).expect("Failed to create parent directories");
    }
    let mut f = std::fs::File::create(&full_path).expect("Failed to create test file");
    f.write_all(content).expect("Failed to write test file");
}

/// Generates `size` bytes of cryptographically random data.
pub fn random_bytes(size: usize) -> Vec<u8> {
    let mut buf = vec![0u8; size];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// Collects all events from a backup result channel until the sender closes.
pub async fn drain_backup_results(mut rx: mpsc::Receiver<BackupResult>) -> Vec<BackupResult> {
    let mut results = Vec::new();
    while let Some(event) = rx.recv().await {
        results.push(event);
    }
    results
}

/// Collects all events from a restore result channel until the sender closes.
pub async fn drain_restore_results(mut rx: mpsc::Receiver<RestoreResult>) -> Vec<RestoreResult> {
    let mut results = Vec::new();
    while let Some(event) = rx.recv().await {
        results.push(event);
    }
    results
}

/// Asserts that a backup produced no `Failed` or `FileFailed` events.
pub fn assert_no_backup_failures(results: &[BackupResult]) {
    let failures: Vec<_> = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::Failed { .. } | BackupResult::FileFailed { .. }
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "Expected no failures, but got: {failures:?}"
    );
}

/// Asserts that a restore produced no `Failed` or `Interrupted` events.
pub fn assert_no_restore_failures(results: &[RestoreResult]) {
    let failures: Vec<_> = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                RestoreResult::Failed { .. } | RestoreResult::Interrupted { .. }
            )
        })
        .collect();
    assert!(
        failures.is_empty(),
        "Expected no failures, but got: {failures:?}"
    );
}

/// Reads a file from disk and asserts its content matches `expected` byte-for-byte.
pub fn assert_file_content(path: &Path, expected: &[u8]) {
    let actual =
        std::fs::read(path).unwrap_or_else(|e| panic!("Failed to read {}: {e}", path.display()));
    assert_eq!(
        actual,
        expected,
        "File content mismatch for {}. Expected {} bytes, got {} bytes",
        path.display(),
        expected.len(),
        actual.len(),
    );
}

/// Decrypts the file path from a `BackedUpFile`'s encrypted metadata fields.
pub fn decrypt_backed_up_path(
    file: &api_types::remote_file_version::BackedUpFile,
    derived_keys: &DerivedKeys,
) -> String {
    let encrypted = EncryptedMetadata {
        encrypted_name: file.encrypted_name.clone(),
        nonce: file.name_nonce.clone(),
        blind_index: file.blind_index.clone(),
    };
    decrypt_file_path(&encrypted, &derived_keys.metadata_key).expect("Failed to decrypt file path")
}

/// Returns the API base URL from the `API_BASE_URL` env var, defaulting to localhost:9099.
pub fn api_base_url() -> url::Url {
    let base =
        std::env::var("API_BASE_URL").unwrap_or_else(|_| "http://localhost:9099".to_string());
    url::Url::parse(&base).expect("Invalid API_BASE_URL")
}

/// Registers a remote storage with its config encrypted under the DEK and returns
/// the storage id.
pub async fn register_storage(
    env: &AppEnv,
    dek: &Dek,
    storage_name: &str,
    storage_type: RemoteStorageType,
    storage_config: RemoteStorageConfig,
) -> Uuid {
    let config_json =
        serde_json::to_vec(&storage_config).expect("Failed to serialize storage config");
    let encryptor = AesGcmEncryptor::new(dek).expect("Failed to create encryptor");
    let encrypted_config = encryptor
        .encrypt(&config_json)
        .expect("Failed to encrypt storage config");

    config_app::register_remote_storage(
        env,
        CreateRemoteStorageRequest {
            name: storage_name.to_string(),
            storage_type,
            config: encrypted_config.into(),
        },
    )
    .await
    .expect("Storage registration failed")
    .id
}

/// Creates a backup config for `source_path` on an already registered storage and
/// returns its id. Several configs can share one storage this way, like a user who
/// backs up two folders to the same Google Drive.
pub async fn create_backup_config_on_storage(
    env: &AppEnv,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    source_path: &str,
    storage_id: Uuid,
    config_name: &str,
) -> Uuid {
    let backup_config_request = encrypt_create_config_request(
        source_path,
        storage_id,
        config_name.to_string(),
        device_id,
        Default::default(),
        &BackupExclusionConfig::default(),
        derived_keys,
    )
    .expect("Encrypting backup config request failed");

    config_app::create_backup_config(env, backup_config_request)
        .await
        .expect("Backup config creation failed")
        .id
}

/// `path` relative to `source`, with `/` separators, for readable assertions.
pub fn relative_to(path: &str, source: &Path) -> String {
    Path::new(path)
        .strip_prefix(source)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string())
}
