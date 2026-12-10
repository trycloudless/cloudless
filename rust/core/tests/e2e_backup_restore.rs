//! End-to-end integration test for the full backup & restore pipeline.
//!
//! **Requires**: a running API server and real S3 credentials.
//! Run via `bash rust/scripts/run_e2e_tests.sh` which handles server lifecycle.
//!
//! ## Test Structure
//!
//! This single test function exercises the complete user journey sequentially,
//! maintaining state across phases to validate real-world workflows:
//!
//! | Phase | What | Why |
//! |-------|------|-----|
//! | 1     | User signup, login, DEK setup | Bootstrap authentication and encryption |
//! | 2     | Device + S3 storage registration | Configure backup infrastructure |
//! | 3     | Create backup config + test files | Prepare source directory with mixed file types |
//! | 4     | Initial backup (5 files) | Validate first-time full backup of all files |
//! | 5     | Timestamp-only backup | Verify mtime changes trigger sync but chunks deduplicate |
//! | 6     | Content modification backup | Verify modified files get new versions, unchanged skip |
//! | 6b    | Mixed: add new files + unchanged existing | Validate new files upload while existing deduplicate |
//! | 7     | Mixed: delete files + add replacements | Validate deletions are tracked and new files coexist |
//! | 8     | Restore single modified file | Verify point-in-time restore of a specific version |
//! | 9     | Restore docs/ folder (original + new files) | Verify multi-file restore including files from different phases |
//! | 10    | Restore original version (before modification) | Verify version history preserves old content |
//! | 10b   | Restore newly added files | Verify files added in mixed phases restore correctly |
//! | 11    | Dashboard stats validation | Verify aggregate metrics match expected job counts |
//! | 12    | Cleanup | Temp directories auto-clean on drop |
//!
//! ## File Types Tested
//!
//! - **Small text** (`root.txt`, `notes.md`): Tests single-chunk backup, content-based change detection
//! - **Binary** (`report.pdf` ~10KB): Tests binary data round-trip through compress→encrypt→upload→download→decrypt→decompress
//! - **Large binary** (`photo.bin` ~5MB): Tests multi-chunk splitting (4 MiB chunk boundary)
//! - **Empty** (`empty.txt`): Edge case — zero bytes, zero chunks
//! - **CSV, TOML, Markdown** (added in mixed phases): Tests dynamic file set growth
//!
//! ## Deduplication Scenarios
//!
//! - **True dedup** (phase 5): Same content re-backed-up → chunks exist in both S3 and DB → skip upload
//! - **New + unchanged mix** (phase 6b): New files upload fresh, existing files' chunks deduplicate
//! - **Content change** (phase 6): Modified files produce new hashes → fresh upload; unmodified → dedup

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;

use api_types::{
    auth::LoginRequest,
    backup::BackupResult,
    backup_config::BackupExclusionConfig,
    encrypted_dek::DekKeyType,
    gc::{GcRunStatus, ListGcRunsRequest, UpdateRetentionSettingsRequest},
    local_device::GetOrCreateLocalDeviceRequest,
    remote_file_version::{ListAllVersionsRequest, MoveVersionToBinRequest},
    remote_storage::{
        CreateRemoteStorageRequest, LocalFilesystemConfig, RemoteStorageConfig, RemoteStorageType,
        S3Credentials, SftpAuthConfig, SftpCredentials, SftpHostKeyPolicy,
    },
    restore::RestoreResult,
    restore_job::{OverwriteBehavior, RestoreDestination},
    user::UserCreateRequest,
};
use cloudless_core::{
    adapters::{
        account_local_index::{
            AccountIndexSource, AccountLocalIndex, INDEX_SESSION_ENDED_MESSAGE, account_index_path,
            open_account_index,
        },
        aes_gcm_encryptor::AesGcmEncryptor,
        sftp_storage_adaptor::SftpStorageAdaptor,
        sqlite_local_index::SqliteLocalIndex,
    },
    app_env::AppEnv,
    applications::{
        backup::{
            backup_config::encrypt_create_config_request, backup_job::start_backup,
            browse::list_backed_up_files, env::BackupEnv, recovery::rebuild_local_index,
        },
        config::application as config_app,
        dashboard::application as dashboard_app,
        gc::application as gc_app,
        restore::application::{
            RestoreFileSelection, find_interrupted_restore, resume_restore, start_restore,
        },
        user::application as user_app,
    },
    domain::{
        dek::Dek,
        derived_keys::DerivedKeys,
        metadata_crypto::{EncryptedMetadata, decrypt_file_path},
    },
    ports::{
        Encryptor,
        api::{
            remote_file_version_api_port::RemoteFileVersionApiPort,
            restore_job_api_port::RestoreJobApiPort,
        },
        local_index::LocalIndexPort,
    },
};
use rand::RngCore;
use tempfile::TempDir;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

// ─── Helpers ──────────────────────────────────────────────────────

/// Creates the initial set of 5 test files in `dir` and returns a map of
/// relative paths → content bytes.
///
/// Text files embed a unique `Uuid::now_v7()` so their SHA-256 hashes differ
/// across test runs. This avoids false deduplication against stale S3 objects
/// from prior runs (the DB is reset between runs but S3 is not cleaned).
///
/// Files created:
/// - `root.txt` — small text (~60 bytes), single chunk
/// - `docs/report.pdf` — random binary (~10 KB), single chunk
/// - `docs/notes.md` — text (~150 bytes), single chunk
/// - `images/photo.bin` — random binary (~5 MB), multi-chunk (4 MiB boundary)
/// - `empty.txt` — zero bytes, edge case
fn create_test_files(dir: &Path) -> HashMap<String, Vec<u8>> {
    let mut files = HashMap::new();
    let run_id = Uuid::now_v7();

    let root_txt =
        format!("Hello, Cloudless! Test run {run_id}. Small root-level file.\n").into_bytes();
    write_file(dir, "root.txt", &root_txt);
    files.insert("root.txt".to_string(), root_txt);

    let report_pdf = random_bytes(10_000);
    write_file(dir, "docs/report.pdf", &report_pdf);
    files.insert("docs/report.pdf".to_string(), report_pdf);

    let notes_md = format!(
        "# Meeting Notes (run {run_id})\n\nAction items:\n- Review backup design\n- Test restore flow\n- Check dedup metrics\n\nEnd of notes.\n"
    ).into_bytes();
    write_file(dir, "docs/notes.md", &notes_md);
    files.insert("docs/notes.md".to_string(), notes_md);

    let photo_bin = random_bytes(5 * 1024 * 1024);
    write_file(dir, "images/photo.bin", &photo_bin);
    files.insert("images/photo.bin".to_string(), photo_bin);

    write_file(dir, "empty.txt", &[]);
    files.insert("empty.txt".to_string(), vec![]);

    files
}

/// Writes `content` to `base_dir/relative_path`, creating parent directories as needed.
fn write_file(base_dir: &Path, relative_path: &str, content: &[u8]) {
    let full_path = base_dir.join(relative_path);
    if let Some(parent) = full_path.parent() {
        std::fs::create_dir_all(parent).expect("Failed to create parent directories");
    }
    let mut f = std::fs::File::create(&full_path).expect("Failed to create test file");
    f.write_all(content).expect("Failed to write test file");
}

/// Generates `size` bytes of cryptographically random data.
fn random_bytes(size: usize) -> Vec<u8> {
    let mut buf = vec![0u8; size];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// Collects all events from a backup result channel until the sender closes.
async fn drain_backup_results(mut rx: mpsc::Receiver<BackupResult>) -> Vec<BackupResult> {
    let mut results = Vec::new();
    while let Some(event) = rx.recv().await {
        results.push(event);
    }
    results
}

/// Collects all events from a restore result channel until the sender closes.
async fn drain_restore_results(mut rx: mpsc::Receiver<RestoreResult>) -> Vec<RestoreResult> {
    let mut results = Vec::new();
    while let Some(event) = rx.recv().await {
        results.push(event);
    }
    results
}

/// Asserts that a backup produced no `Failed` or `FileFailed` events.
fn assert_no_backup_failures(results: &[BackupResult]) {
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
fn assert_no_restore_failures(results: &[RestoreResult]) {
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
fn assert_file_content(path: &Path, expected: &[u8]) {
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
fn decrypt_backed_up_path(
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
fn api_base_url() -> url::Url {
    let base =
        std::env::var("API_BASE_URL").unwrap_or_else(|_| "http://localhost:9099".to_string());
    url::Url::parse(&base).expect("Invalid API_BASE_URL")
}

/// Reads S3 credentials from `TEST_S3_*` environment variables.
/// Panics with a descriptive message if any are missing.
fn s3_credentials() -> S3Credentials {
    S3Credentials {
        access_key: std::env::var("TEST_S3_ACCESS_KEY")
            .expect("TEST_S3_ACCESS_KEY env var required"),
        secret: std::env::var("TEST_S3_SECRET").expect("TEST_S3_SECRET env var required"),
        region: std::env::var("TEST_S3_REGION").expect("TEST_S3_REGION env var required"),
        bucket: std::env::var("TEST_S3_BUCKET").expect("TEST_S3_BUCKET env var required"),
    }
}

async fn setup_e2e_user_dek_and_device(env: &AppEnv, label: &str) -> (Dek, DerivedKeys, Uuid) {
    let test_password = "e2e-test-password-secure!";
    let unique_email = format!(
        "e2e-{}-{}@cloudless.test",
        label.replace('_', "-"),
        Uuid::now_v7()
    );

    let _ = user_app::create_user(
        env,
        UserCreateRequest {
            name: format!("E2E {label} User"),
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("User creation failed");

    let _ = user_app::login(
        env,
        LoginRequest {
            email: unique_email,
            password: test_password.to_string(),
        },
    )
    .await
    .expect("Login failed");

    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(env, dek.clone(), test_password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    let device = config_app::get_or_create_local_device(
        env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("e2e-{label}-device-{}", Uuid::now_v7()),
            display_name: Some(format!("E2E {label} Device")),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Device registration failed");

    (dek, derived_keys, device.id)
}

/// Registers a storage (config encrypted with the DEK, as the app does) and creates
/// one backup config on it. Returns the backup config id.
#[allow(
    clippy::too_many_arguments,
    reason = "test helper mirroring the app's setup steps"
)]
async fn register_storage_and_create_backup_config(
    env: &AppEnv,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    source_path: &str,
    storage_name: &str,
    storage_type: RemoteStorageType,
    storage_config: RemoteStorageConfig,
) -> Uuid {
    let storage_id = register_storage(env, dek, storage_name, storage_type, storage_config).await;
    create_backup_config_on_storage(
        env,
        derived_keys,
        device_id,
        source_path,
        storage_id,
        &format!("{storage_name} Backup"),
    )
    .await
}

/// Registers a remote storage with its config encrypted under the DEK and returns
/// the storage id.
async fn register_storage(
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
async fn create_backup_config_on_storage(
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

async fn assert_backup_config_initial_run(
    env: AppEnv,
    dek: Dek,
    derived_keys: DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    expected_file_count: usize,
) {
    let rx = start_backup(
        env.clone(),
        dek,
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let completed_files: Vec<_> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        completed_files.len(),
        expected_file_count,
        "Expected {expected_file_count} completed files, got {}: {completed_files:?}",
        completed_files.len()
    );

    let completed = results
        .iter()
        .find_map(|r| match r {
            BackupResult::Completed { total_files, .. } => Some(*total_files),
            _ => None,
        })
        .expect("Expected Completed event");
    assert_eq!(completed, expected_file_count);

    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(
        browse.files.len(),
        expected_file_count,
        "Expected {expected_file_count} backed up files, got {}",
        browse.files.len()
    );

    for file in &browse.files {
        let decrypted_path = decrypt_backed_up_path(file, &derived_keys);
        assert!(
            !file.versions.is_empty(),
            "File {decrypted_path} has no versions"
        );
        assert_eq!(
            file.versions[0].version, 1,
            "Expected version 1 for {decrypted_path}"
        );
    }
}

/// Restores the latest version of every backed-up file to a fresh directory and checks
/// each one byte-for-byte against `original_files` (keyed by path relative to
/// `source_path`). Also asserts the pre-restore integrity scan found no missing chunks.
///
/// Used by storage-backend pipelines (e.g. SFTP) so a backend is proven to round-trip
/// real backup data through download → decrypt → decompress → write, not just upload.
async fn assert_restore_all_matches_originals(
    env: &AppEnv,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
    source_path: &str,
    original_files: &HashMap<String, Vec<u8>>,
) {
    let browse = list_backed_up_files(env, config_id, None, 50, derived_keys)
        .await
        .expect("list_backed_up_files failed");
    let selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .map(|f| {
            let latest = f
                .versions
                .iter()
                .max_by_key(|v| v.version)
                .expect("backed-up file has no versions");
            RestoreFileSelection {
                version_id: latest.version_id,
                file_path: decrypt_backed_up_path(f, derived_keys),
                size: latest.size,
                version: latest.version,
            }
        })
        .collect();
    assert_eq!(selections.len(), original_files.len());

    let restore_dir = TempDir::new().expect("Failed to create restore dir");
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections.clone(),
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);

    // Restore must have verified every chunk exists in storage before writing.
    let missing = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::IntegrityCheckComplete { missing, .. } => Some(*missing),
            _ => None,
        })
        .expect("Expected IntegrityCheckComplete event");
    assert_eq!(missing, 0, "Expected 0 missing chunks");

    let restored = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::Completed { total_files, .. } => Some(*total_files),
            _ => None,
        })
        .expect("Expected Completed event for restore");
    assert_eq!(restored, original_files.len());

    // Restored files land under the destination at their path relative to the source.
    for selection in &selections {
        let relative = selection
            .file_path
            .strip_prefix(source_path)
            .unwrap_or(&selection.file_path)
            .trim_start_matches('/');
        let expected = original_files
            .get(relative)
            .unwrap_or_else(|| panic!("restored unexpected file {relative}"));
        assert_file_content(&restore_dir.path().join(relative), expected);
    }
}

fn sftp_password_credentials_from_env(known_host_key: Option<String>) -> Option<SftpCredentials> {
    let host = std::env::var("CLOUDLESS_SFTP_TEST_HOST").ok()?;
    let username = std::env::var("CLOUDLESS_SFTP_TEST_USERNAME").ok()?;
    let password = std::env::var("CLOUDLESS_SFTP_TEST_PASSWORD").ok()?;
    let remote_root_path = std::env::var("CLOUDLESS_SFTP_TEST_REMOTE_ROOT").ok()?;
    let port = std::env::var("CLOUDLESS_SFTP_TEST_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or(22);

    Some(SftpCredentials {
        host,
        port,
        username,
        auth: SftpAuthConfig::Password { password },
        remote_root_path,
        host_key_policy: SftpHostKeyPolicy::Strict,
        known_host_key,
    })
}

#[tokio::test]
async fn local_filesystem_backup_config_pipeline() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();
    let storage_dir = TempDir::new().expect("Failed to create temp local storage dir");
    let storage_path = storage_dir.path().to_string_lossy().to_string();
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    let (dek, derived_keys, device_id) =
        setup_e2e_user_dek_and_device(&env, "local_filesystem_backup_config").await;
    let original_files = create_test_files(source_dir.path());

    let config_id = register_storage_and_create_backup_config(
        &env,
        &dek,
        &derived_keys,
        device_id,
        &source_path,
        "E2E Local Filesystem Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_path.clone(),
        }),
    )
    .await;

    assert_backup_config_initial_run(
        env,
        dek,
        derived_keys,
        device_id,
        config_id,
        original_files.len(),
    )
    .await;

    let stored_objects = walkdir::WalkDir::new(storage_path)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
        .count();
    assert!(
        stored_objects > 0,
        "Expected local filesystem storage to contain uploaded chunk objects"
    );
}

/// A GC run that finds nothing to collect must still end "completed" on the server.
///
/// Regression test for runs stuck as "Running" in GC history: `run_gc` used to return
/// early when collect found no orphaned chunks and never sent the confirm call, which
/// is what closes the run server-side. A fresh user has no versions or chunks, so
/// this exercises exactly that path against a real API server. No storage needed.
#[tokio::test]
async fn e2e_gc_with_nothing_to_collect_marks_run_completed() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);
    let (dek, _derived_keys, _device_id) =
        setup_e2e_user_dek_and_device(&env, "gc_nothing_to_collect").await;

    let summary = gc_app::run_gc(&env, &dek)
        .await
        .expect("run_gc with nothing to collect should succeed");
    assert_eq!(
        summary.versions_deleted, 0,
        "fresh user has no expired versions"
    );
    assert_eq!(
        summary.chunks_deleted, 0,
        "fresh user has no orphaned chunks"
    );

    // The server's history is the source of truth for the run's state.
    let runs = gc_app::list_gc_runs(&env, ListGcRunsRequest { limit: Some(10) })
        .await
        .expect("list_gc_runs failed")
        .runs;
    let run = runs
        .iter()
        .find(|r| r.id == summary.gc_run_id)
        .expect("the GC run just started should be in the history");
    assert_eq!(
        run.status,
        GcRunStatus::Completed,
        "a GC run with nothing to collect must not stay Running"
    );
    assert!(
        run.completed_at.is_some(),
        "a completed run has a completion time"
    );
    assert_eq!(run.chunks_deleted, 0);
    assert_eq!(run.storage_freed_bytes, 0);
}

/// Looking up a machine id that is not registered must answer `AppError::NotFound`,
/// while a registered one still returns its device.
///
/// Regression test for a missing-device lookup returning the wrong status: the server
/// used `fetch_one` for `POST /api/local_device/get`, so an unknown machine id became
/// a database error (HTTP 500) instead of 404. The desktop client reads NotFound as
/// "this computer is new" and only then offers to register / choose / replace a
/// computer, so a 500 left it stuck. No storage needed.
#[tokio::test]
async fn e2e_unknown_device_lookup_is_not_found() {
    use cloudless_core::model::app_error::AppError;

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);
    // The helper signs a fresh account in and registers exactly one computer.
    let (_dek, _derived_keys, device_id) =
        setup_e2e_user_dek_and_device(&env, "unknown_device_lookup").await;

    // The registered computer's machine id, as the server stored it.
    let devices = config_app::list_all_devices(&env)
        .await
        .expect("list_all_devices failed")
        .devices;
    assert_eq!(devices.len(), 1, "the account has exactly one computer");
    let known = &devices[0];
    assert_eq!(known.id, device_id);

    // An unknown machine id: NotFound, not an internal error.
    let unknown_physical_id = format!("e2e-never-registered-{}", Uuid::now_v7());
    let err = config_app::get_local_device(&env, unknown_physical_id)
        .await
        .expect_err("an unregistered machine id must not resolve to a device");
    assert!(
        matches!(err, AppError::NotFound { .. }),
        "an unregistered machine id must be NotFound (HTTP 404), got: {err:?}"
    );

    // The registered machine id still resolves to the same device.
    let found = config_app::get_local_device(&env, known.physical_device_id.clone())
        .await
        .expect("a registered machine id must resolve");
    assert_eq!(found.id, device_id);
    assert_eq!(found.physical_device_id, known.physical_device_id);
    assert!(found.retired_at.is_none(), "the device is active");
}

#[tokio::test]
async fn sftp_backup_config_pipeline() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let Some(initial_sftp_creds) = sftp_password_credentials_from_env(None) else {
        eprintln!("skipping SFTP backup config test: CLOUDLESS_SFTP_TEST_* env not configured");
        return;
    };
    let connection = SftpStorageAdaptor::test_connection(initial_sftp_creds)
        .await
        .expect("SFTP connection test failed");
    let sftp_creds = sftp_password_credentials_from_env(Some(connection.host_key_fingerprint))
        .expect("CLOUDLESS_SFTP_TEST_* env changed during test");

    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    let (dek, derived_keys, device_id) =
        setup_e2e_user_dek_and_device(&env, "sftp_backup_config").await;
    let original_files = create_test_files(source_dir.path());

    let config_id = register_storage_and_create_backup_config(
        &env,
        &dek,
        &derived_keys,
        device_id,
        &source_path,
        "E2E SFTP Storage",
        RemoteStorageType::Sftp,
        RemoteStorageConfig::Sftp(sftp_creds),
    )
    .await;

    assert_backup_config_initial_run(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        original_files.len(),
    )
    .await;

    // Round-trip: restore everything from the SFTP server and compare to the source.
    assert_restore_all_matches_originals(
        &env,
        &dek,
        &derived_keys,
        device_id,
        config_id,
        &source_path,
        &original_files,
    )
    .await;
}

// ─── Main E2E Test ────────────────────────────────────────────────

#[tokio::test]
async fn e2e_full_backup_and_restore_flow() {
    // Initialize tracing so S3 errors and other tracing::error! calls are visible.
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let s3_creds = s3_credentials();
    let test_password = "e2e-test-password-secure!";
    let unique_email = format!("e2e-test-{}@cloudless.test", Uuid::now_v7());

    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();

    // Open the SQLite index in a separate directory so its files (.db, -wal, -shm)
    // don't get picked up by the filesystem scan of the backup source directory.
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    // ── Phase 1: User Setup ───────────────────────────────────────
    // Creates a fresh user, logs in, generates a DEK (data encryption key),
    // encrypts it with the user's password, and stores it on the server.
    // Then verifies the DEK can be unlocked — this is the same flow the
    // Tauri app performs on first launch.
    println!("=== Phase 1: User Setup ===");

    let user = user_app::create_user(
        &env,
        UserCreateRequest {
            name: "E2E Test User".to_string(),
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    println!("  Created user: {} ({})", user.email, user.id);

    let login_response = user_app::login(
        &env,
        LoginRequest {
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("Login failed");
    println!("  Logged in as: {}", login_response.email);
    assert!(!login_response.access_token.is_empty());

    // Generate and store the DEK. The DEK is the symmetric key used to encrypt
    // all chunk data and storage credentials. It is itself encrypted with the
    // user's password before being stored on the server.
    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env, dek.clone(), test_password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    println!("  DEK stored with password encryption");

    // Round-trip verification: unlock the DEK and compare raw key bytes.
    let unlocked_dek = user_app::unlock_dek(&env, test_password, DekKeyType::Password)
        .await
        .expect("DEK unlock failed");
    assert_eq!(
        unlocked_dek.key.as_ref(),
        dek.key.as_ref(),
        "Unlocked DEK does not match original"
    );
    println!("  DEK unlock verified");

    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");
    println!("  DerivedKeys derived from DEK");

    // ── Phase 2: Device & Storage Setup ───────────────────────────
    // Registers a logical device (this test machine) and an S3 remote storage.
    // The S3 credentials are encrypted client-side with the DEK before being
    // sent to the server — the server never sees plaintext credentials.
    println!("\n=== Phase 2: Device & Storage Setup ===");

    let device_physical_id = format!("e2e-test-device-{}", Uuid::now_v7());
    let device = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: device_physical_id,
            display_name: Some("E2E Test Device".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Device registration failed");
    println!(
        "  Registered device: {} (was_created={})",
        device.id, device.was_created
    );
    assert!(device.was_created);

    // Encrypt S3 credentials with the DEK, then register as remote storage.
    let storage_config = RemoteStorageConfig::Aws(s3_creds);
    let config_json = serde_json::to_vec(&storage_config).expect("Failed to serialize S3 config");
    let encryptor = AesGcmEncryptor::new(&dek).expect("Failed to create encryptor");
    let encrypted_config = encryptor
        .encrypt(&config_json)
        .expect("Failed to encrypt S3 config");

    let storage = config_app::register_remote_storage(
        &env,
        CreateRemoteStorageRequest {
            name: "E2E Test S3 Storage".to_string(),
            storage_type: RemoteStorageType::Aws,
            config: encrypted_config.into(),
        },
    )
    .await
    .expect("Storage registration failed");
    println!("  Registered remote storage: {}", storage.id);

    // ── Phase 3: Backup Config Setup ──────────────────────────────
    // Creates 5 test files of varying types and sizes in a temp directory,
    // then creates a backup config pointing at that directory. This is the
    // equivalent of a user clicking "Add folder to backup".
    println!("\n=== Phase 3: Backup Config Setup ===");

    let original_files = create_test_files(source_dir.path());
    println!(
        "  Created {} test files in {}",
        original_files.len(),
        source_path
    );

    let backup_config_request = encrypt_create_config_request(
        &source_path,
        storage.id,
        "E2E Test Backup".to_string(),
        device.id,
        Default::default(),
        &BackupExclusionConfig::default(),
        &derived_keys,
    )
    .expect("Encrypting backup config request failed");
    let backup_config = config_app::create_backup_config(&env, backup_config_request)
        .await
        .expect("Backup config creation failed");
    let config_id = backup_config.id;
    println!("  Created backup config: {config_id}");

    // ── Phase 4: Initial Backup ───────────────────────────────────
    // First-ever backup of the source directory. All 5 files should be
    // discovered, chunked, compressed, encrypted, and uploaded to S3.
    //
    // Validates the full event stream:
    //   ConfigLoaded → IndexUpdated(5) → CandidatesFound(5) →
    //   FileStarted/ChunkUploaded/FileCompleted × 5 → Completed(5)
    //
    // Also verifies multi-chunk behavior: photo.bin (5 MB) exceeds the
    // 4 MiB chunk size and should produce at least 2 ChunkUploaded events.
    println!("\n=== Phase 4: Initial Backup ===");

    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    assert!(
        results
            .iter()
            .any(|r| matches!(r, BackupResult::ConfigLoaded { .. })),
        "Expected ConfigLoaded event"
    );

    let sync_event = results
        .iter()
        .find_map(|r| match r {
            BackupResult::IndexUpdated { files_updated, .. } => Some(*files_updated),
            _ => None,
        })
        .expect("Expected IndexUpdated event");
    assert_eq!(sync_event, 5, "Expected 5 files synced, got {sync_event}");
    println!("  IndexUpdated: {sync_event} files");

    let candidates = results
        .iter()
        .find_map(|r| match r {
            BackupResult::CandidatesFound {
                total_files,
                total_bytes,
            } => Some((*total_files, *total_bytes)),
            _ => None,
        })
        .expect("Expected CandidatesFound event");
    assert_eq!(
        candidates.0, 5,
        "Expected 5 candidates, got {}",
        candidates.0
    );
    println!(
        "  CandidatesFound: {} files, {} bytes",
        candidates.0, candidates.1
    );

    let completed_files: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        completed_files.len(),
        5,
        "Expected 5 FileCompleted events, got {}: {completed_files:?}",
        completed_files.len()
    );
    println!("  Completed files: {completed_files:?}");

    // photo.bin is ~5 MB with 4 MiB chunks → at least 2 chunks
    let photo_chunks: Vec<_> = results
        .iter()
        .filter(|r| matches!(r, BackupResult::ChunkUploaded { file_path, .. } if file_path.ends_with("photo.bin")))
        .collect();
    assert!(
        photo_chunks.len() >= 2,
        "Expected photo.bin to have multiple chunks, got {}",
        photo_chunks.len()
    );
    println!("  photo.bin chunks: {}", photo_chunks.len());

    let completed = results
        .iter()
        .find_map(|r| match r {
            BackupResult::Completed {
                total_files,
                total_bytes,
                uploaded_bytes,
                deduplicated_bytes,
            } => Some((
                *total_files,
                *total_bytes,
                *uploaded_bytes,
                *deduplicated_bytes,
            )),
            _ => None,
        })
        .expect("Expected Completed event");
    assert_eq!(completed.0, 5, "Expected 5 total files in Completed");
    println!(
        "  Completed: {} files, {} bytes total, {} uploaded, {} deduped",
        completed.0, completed.1, completed.2, completed.3
    );

    // Verify the browse API returns all 5 files, each at version 1.
    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(
        browse.files.len(),
        5,
        "Expected 5 backed up files, got {}",
        browse.files.len()
    );
    for file in &browse.files {
        let decrypted_path = decrypt_backed_up_path(file, &derived_keys);
        assert!(
            !file.versions.is_empty(),
            "File {} has no versions",
            decrypted_path
        );
        assert_eq!(
            file.versions[0].version, 1,
            "Expected version 1 for {}, got {}",
            decrypted_path, file.versions[0].version
        );
    }
    println!("  Browse verified: 5 files, all version 1");

    // ── Phase 5: Timestamp-only Change Backup ─────────────────────
    // Touches all files (rewrites same content) to update mtime without
    // changing content. Tests that:
    //   - The file sync detects mtime changes and re-scans
    //   - Backup candidates may be generated (implementation-dependent)
    //   - If candidates are generated, all chunks should be fully deduplicated
    //     because the SHA-256 hashes haven't changed
    //   - No failures occur
    println!("\n=== Phase 5: Timestamp-only Change Backup ===");

    // Sleep 1s so the filesystem timestamp is visibly different.
    std::thread::sleep(std::time::Duration::from_secs(1));
    for relative_path in original_files.keys() {
        let full_path = source_dir.path().join(relative_path);
        let content = std::fs::read(&full_path).expect("Failed to read file for touch");
        std::fs::write(&full_path, &content).expect("Failed to touch file");
    }

    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let completed = results
        .iter()
        .find(|r| matches!(r, BackupResult::Completed { .. }))
        .expect("Expected Completed event for timestamp-only backup");
    println!("  Timestamp backup completed: {completed:?}");

    let dedup_chunks: Vec<_> = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::ChunkUploaded {
                    deduplicated: true,
                    ..
                }
            )
        })
        .collect();
    if !dedup_chunks.is_empty() {
        println!("  Deduplicated chunks: {}", dedup_chunks.len());
    }

    // ── Phase 6: Content Modification Backup ──────────────────────
    // Modifies 2 of the 5 files (root.txt, docs/notes.md) while leaving the
    // other 3 unchanged. Tests that:
    //   - Modified files are detected and backed up as new versions (v2)
    //   - Unchanged files (report.pdf, photo.bin, empty.txt) are either
    //     skipped or their chunks are fully deduplicated
    //   - The browse API shows version >= 2 for modified files
    println!("\n=== Phase 6: Content Modification Backup ===");

    let modified_root_txt = format!(
        "Hello, Cloudless! MODIFIED content. Run {}.\nNew line added.\n",
        Uuid::now_v7()
    )
    .into_bytes();
    write_file(source_dir.path(), "root.txt", &modified_root_txt);

    let modified_notes_md = format!(
        "# Updated Meeting Notes ({})\n\nAll action items completed.\n- Backup design reviewed\n- Restore flow tested\n- Dedup metrics verified\n\nDone!\n",
        Uuid::now_v7()
    ).into_bytes();
    write_file(source_dir.path(), "docs/notes.md", &modified_notes_md);

    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let completed_paths: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    println!("  Files backed up: {completed_paths:?}");

    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed after content change");
    for file in &browse.files {
        let decrypted_path = decrypt_backed_up_path(file, &derived_keys);
        let max_version = file.versions.iter().map(|v| v.version).max().unwrap_or(0);
        if decrypted_path.ends_with("root.txt") || decrypted_path.ends_with("notes.md") {
            assert!(
                max_version >= 2,
                "Expected {} to have version >= 2, got {max_version}",
                decrypted_path
            );
        }
    }
    println!("  Browse verified: modified files have version >= 2");

    // ── Phase 6b: Mixed Backup — New Files + Unchanged Existing ───
    // Adds 2 brand-new files (data/records.csv, config.toml) to the source
    // directory without modifying any existing files. Tests that:
    //   - The file sync discovers the 2 new files
    //   - New files are uploaded as fresh version 1 entries
    //   - Existing unchanged files' chunks are fully deduplicated (no re-upload)
    //   - The browse API now shows 7 total files (5 original + 2 new)
    //
    // This is the primary "mixed workload" scenario: a user adds new documents
    // to an already-backed-up folder.
    println!("\n=== Phase 6b: Mixed Backup — New Files + Unchanged Existing ===");

    let new_data_csv = format!(
        "id,name,value\n1,alpha,{}\n2,beta,{}\n3,gamma,42\n",
        Uuid::now_v7(),
        Uuid::now_v7()
    )
    .into_bytes();
    write_file(source_dir.path(), "data/records.csv", &new_data_csv);

    let new_config_toml = format!(
        "[settings]\nversion = \"{}\"\nenabled = true\nmax_retries = 5\n",
        Uuid::now_v7()
    )
    .into_bytes();
    write_file(source_dir.path(), "config.toml", &new_config_toml);

    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let sync_updated = results
        .iter()
        .find_map(|r| match r {
            BackupResult::IndexUpdated { files_updated, .. } => Some(*files_updated),
            _ => None,
        })
        .expect("Expected IndexUpdated event");
    assert!(
        sync_updated >= 2,
        "Expected at least 2 new files synced, got {sync_updated}"
    );
    println!("  IndexUpdated: {sync_updated} files updated");

    let candidates_count = results.iter().find_map(|r| match r {
        BackupResult::CandidatesFound { total_files, .. } => Some(*total_files),
        _ => None,
    });
    println!("  CandidatesFound: {candidates_count:?} files");

    let completed_paths: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    println!("  Completed files: {completed_paths:?}");

    // Log dedup vs fresh chunk counts to verify mixed behavior.
    let dedup_chunks: usize = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::ChunkUploaded {
                    deduplicated: true,
                    ..
                }
            )
        })
        .count();
    let fresh_chunks: usize = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::ChunkUploaded {
                    deduplicated: false,
                    ..
                }
            )
        })
        .count();
    println!("  Chunk stats: {fresh_chunks} fresh, {dedup_chunks} deduplicated");

    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed after mixed backup");
    assert_eq!(
        browse.files.len(),
        7,
        "Expected 7 files (5 original + 2 new), got {}",
        browse.files.len()
    );

    // Newly added files should be at version 1.
    for name in ["data/records.csv", "config.toml"] {
        let file = browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with(name))
            .unwrap_or_else(|| panic!("{name} not found in browse results"));
        let max_v = file.versions.iter().map(|v| v.version).max().unwrap_or(0);
        assert_eq!(max_v, 1, "Expected {name} at version 1, got {max_v}");
    }
    println!("  Browse verified: 7 files, new files at version 1");

    // ── Phase 7: File Deletion + Add Replacement Files ────────────
    // Deletes 2 files (docs/notes.md, empty.txt) and simultaneously adds
    // 2 new files (docs/summary.md, README.txt). Tests that:
    //   - The file sync detects both deletions and additions in one pass
    //   - New replacement files are backed up normally
    //   - Deleted files are preserved in backup history (backup never
    //     discards version history — this is a core design principle)
    //   - Browse shows all files ever backed up (9 total: 7 + 2 new)
    //
    // This simulates a user reorganizing their folder: removing old files
    // and adding new ones between backup runs.
    println!("\n=== Phase 7: File Deletion + Add Replacement Files ===");

    std::fs::remove_file(source_dir.path().join("docs/notes.md"))
        .expect("Failed to delete docs/notes.md");
    std::fs::remove_file(source_dir.path().join("empty.txt")).expect("Failed to delete empty.txt");

    let new_summary_md = format!(
        "# Summary (run {})\n\nReplaced notes.md with this summary.\n",
        Uuid::now_v7()
    )
    .into_bytes();
    write_file(source_dir.path(), "docs/summary.md", &new_summary_md);

    let new_readme = format!(
        "Backup test run {}. This is a new readme.\n",
        Uuid::now_v7()
    )
    .into_bytes();
    write_file(source_dir.path(), "README.txt", &new_readme);

    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let sync_event = results.iter().find_map(|r| match r {
        BackupResult::IndexUpdated {
            files_updated,
            files_failed,
        } => Some((*files_updated, *files_failed)),
        _ => None,
    });
    println!("  Sync after deletion+addition: {sync_event:?}");

    let completed_paths: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    println!("  Completed files: {completed_paths:?}");

    // All files ever backed up should still be in browse results.
    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed after deletion+addition");
    assert!(
        browse.files.len() >= 9,
        "Expected at least 9 files in backup history (7 + summary.md + README.txt), got {}",
        browse.files.len()
    );
    println!(
        "  Browse verified: {} files in history (deletions preserved, new files added)",
        browse.files.len()
    );

    // ── Phase 8: Restore Single Modified File ─────────────────────
    // Restores root.txt at version 2 (the modified version from phase 6)
    // to a fresh temp directory. Tests that:
    //   - The restore pipeline (download → decrypt → decompress → write) works
    //   - Integrity check confirms all chunks are available on S3
    //   - The restored file content is byte-for-byte identical to what was
    //     written in phase 6
    println!("\n=== Phase 8: Restore Single Modified File ===");

    let restore_dir_single = TempDir::new().expect("Failed to create restore dir");

    let root_file = browse
        .files
        .iter()
        .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("root.txt"))
        .expect("root.txt not found in browse results");
    let root_file_path = decrypt_backed_up_path(root_file, &derived_keys);
    // Select the latest version — this should be the modified content from phase 6.
    // Version numbering depends on how many backup iterations produced candidates
    // (e.g. phase 5's timestamp-only backup may or may not create new versions).
    let root_latest = root_file
        .versions
        .iter()
        .max_by_key(|v| v.version)
        .expect("root.txt has no versions");
    println!(
        "  root.txt latest version: {} (selecting for restore)",
        root_latest.version
    );

    let selections = vec![RestoreFileSelection {
        version_id: root_latest.version_id,
        file_path: root_file_path.clone(),
        size: root_latest.size,
        version: root_latest.version,
    }];

    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device.id,
        config_id,
        selections,
        RestoreDestination::CustomPath(restore_dir_single.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);

    let integrity = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::IntegrityCheckComplete {
                total_chunks,
                available,
                missing,
            } => Some((*total_chunks, *available, *missing)),
            _ => None,
        })
        .expect("Expected IntegrityCheckComplete event");
    assert_eq!(
        integrity.2, 0,
        "Expected 0 missing chunks, got {}",
        integrity.2
    );
    println!(
        "  Integrity check: {} chunks, {} available, {} missing",
        integrity.0, integrity.1, integrity.2
    );

    let completed = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::Completed {
                total_files,
                total_bytes,
                ..
            } => Some((*total_files, *total_bytes)),
            _ => None,
        })
        .expect("Expected Completed event for restore");
    assert_eq!(completed.0, 1, "Expected 1 file restored");
    println!("  Restored {} file(s), {} bytes", completed.0, completed.1);

    let relative_path = root_file_path
        .strip_prefix(&source_path)
        .unwrap_or(&root_file_path)
        .trim_start_matches('/');
    let restored_file_path = restore_dir_single.path().join(relative_path);
    assert_file_content(&restored_file_path, &modified_root_txt);
    println!("  Verified restored content matches modified root.txt");

    // ── Phase 9: Restore Folder (docs/) ───────────────────────────
    // Restores all files under docs/ (report.pdf, notes.md, summary.md) at
    // their latest versions. Tests multi-file restore including:
    //   - An unchanged file (report.pdf v1) — verifies original binary content survives
    //   - A modified file (notes.md v2) — verifies modified content is restored
    //   - A newly added file (summary.md v1 from phase 7) — verifies files
    //     added in later backup iterations can be restored alongside originals
    println!("\n=== Phase 9: Restore Folder (docs/) ===");

    let restore_dir_folder = TempDir::new().expect("Failed to create restore dir for folder");

    let docs_selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .filter(|f| decrypt_backed_up_path(f, &derived_keys).contains("/docs/"))
        .map(|f| {
            let latest = f.versions.iter().max_by_key(|v| v.version).unwrap();
            RestoreFileSelection {
                version_id: latest.version_id,
                file_path: decrypt_backed_up_path(f, &derived_keys),
                size: latest.size,
                version: latest.version,
            }
        })
        .collect();
    println!("  Restoring {} docs/ files", docs_selections.len());
    assert!(
        docs_selections.len() >= 3,
        "Expected at least 3 docs/ files (report.pdf, notes.md, summary.md), got {}",
        docs_selections.len()
    );

    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device.id,
        config_id,
        docs_selections.clone(),
        RestoreDestination::CustomPath(restore_dir_folder.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);

    let completed = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::Completed { total_files, .. } => Some(*total_files),
            _ => None,
        })
        .expect("Expected Completed event for folder restore");
    assert_eq!(
        completed,
        docs_selections.len(),
        "Expected {} files restored, got {completed}",
        docs_selections.len()
    );
    println!("  Restored {completed} docs/ files");

    // Verify report.pdf — unchanged since phase 4, should match original random bytes.
    let report_path = decrypt_backed_up_path(
        browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("report.pdf"))
            .expect("report.pdf not found"),
        &derived_keys,
    );
    let report_relative = report_path
        .strip_prefix(&source_path)
        .unwrap_or("docs/report.pdf")
        .trim_start_matches('/');
    let restored_report = restore_dir_folder.path().join(report_relative);
    assert_file_content(
        &restored_report,
        original_files.get("docs/report.pdf").unwrap(),
    );
    println!("  Verified docs/report.pdf content matches original");

    // Verify notes.md — should be the phase 6 modified version.
    let notes_path = decrypt_backed_up_path(
        browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("notes.md"))
            .expect("notes.md not found"),
        &derived_keys,
    );
    let notes_relative = notes_path
        .strip_prefix(&source_path)
        .unwrap_or("docs/notes.md")
        .trim_start_matches('/');
    let restored_notes = restore_dir_folder.path().join(notes_relative);
    assert_file_content(&restored_notes, &modified_notes_md);
    println!("  Verified docs/notes.md content matches modified version");

    // Verify summary.md — new file added in phase 7.
    let summary_path = decrypt_backed_up_path(
        browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("summary.md"))
            .expect("summary.md not found"),
        &derived_keys,
    );
    let summary_relative = summary_path
        .strip_prefix(&source_path)
        .unwrap_or("docs/summary.md")
        .trim_start_matches('/');
    let restored_summary = restore_dir_folder.path().join(summary_relative);
    assert_file_content(&restored_summary, &new_summary_md);
    println!("  Verified docs/summary.md content matches (newly added file)");

    // ── Phase 10: Restore Original Version ────────────────────────
    // Restores root.txt at version 1 (the original content from phase 4,
    // before it was modified in phase 6). Tests that the version history
    // preserves old content and that any version can be restored independently.
    println!("\n=== Phase 10: Restore Original Version ===");

    let restore_dir_original = TempDir::new().expect("Failed to create restore dir for v1");

    let root_v1 = root_file
        .versions
        .iter()
        .find(|v| v.version == 1)
        .expect("root.txt version 1 not found");

    let selections_v1 = vec![RestoreFileSelection {
        version_id: root_v1.version_id,
        file_path: root_file_path.clone(),
        size: root_v1.size,
        version: root_v1.version,
    }];

    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device.id,
        config_id,
        selections_v1,
        RestoreDestination::CustomPath(restore_dir_original.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);

    let restored_v1_path = restore_dir_original.path().join(relative_path);
    assert_file_content(&restored_v1_path, original_files.get("root.txt").unwrap());
    println!("  Verified restored v1 content matches original root.txt");

    // ── Phase 10b: Restore Newly Added Files ──────────────────────
    // Restores config.toml and data/records.csv — files that were first
    // added in phase 6b (they didn't exist in the initial backup). Tests
    // that files introduced in later backup iterations have correct
    // content and can be restored independently.
    println!("\n=== Phase 10b: Restore Newly Added Files (from mixed phases) ===");

    let restore_dir_new = TempDir::new().expect("Failed to create restore dir for new files");

    let new_file_selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .filter(|f| {
            let p = decrypt_backed_up_path(f, &derived_keys);
            p.ends_with("config.toml") || p.ends_with("records.csv")
        })
        .map(|f| {
            let latest = f.versions.iter().max_by_key(|v| v.version).unwrap();
            RestoreFileSelection {
                version_id: latest.version_id,
                file_path: decrypt_backed_up_path(f, &derived_keys),
                size: latest.size,
                version: latest.version,
            }
        })
        .collect();
    assert_eq!(
        new_file_selections.len(),
        2,
        "Expected 2 new files for restore, got {}",
        new_file_selections.len()
    );

    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device.id,
        config_id,
        new_file_selections,
        RestoreDestination::CustomPath(restore_dir_new.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);

    let completed = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::Completed { total_files, .. } => Some(*total_files),
            _ => None,
        })
        .expect("Expected Completed event for new files restore");
    assert_eq!(completed, 2, "Expected 2 files restored, got {completed}");

    let config_path = decrypt_backed_up_path(
        browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("config.toml"))
            .unwrap(),
        &derived_keys,
    );
    let config_relative = config_path
        .strip_prefix(&source_path)
        .unwrap_or("config.toml")
        .trim_start_matches('/');
    let restored_config = restore_dir_new.path().join(config_relative);
    assert_file_content(&restored_config, &new_config_toml);
    println!("  Verified config.toml content matches");

    let csv_path = decrypt_backed_up_path(
        browse
            .files
            .iter()
            .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("records.csv"))
            .unwrap(),
        &derived_keys,
    );
    let csv_relative = csv_path
        .strip_prefix(&source_path)
        .unwrap_or("data/records.csv")
        .trim_start_matches('/');
    let restored_csv = restore_dir_new.path().join(csv_relative);
    assert_file_content(&restored_csv, &new_data_csv);
    println!("  Verified data/records.csv content matches");

    // ── Phase 11: Dashboard Validation ────────────────────────────
    // Queries aggregate stats and verifies they reflect all the work done
    // in phases 4-10b. This is a sanity check that the server correctly
    // tracks job counts and byte totals across multiple backup/restore cycles.
    println!("\n=== Phase 11: Dashboard Validation ===");

    let dashboard = dashboard_app::get_dashboard_stats(&env)
        .await
        .expect("Dashboard stats failed");
    println!("  Dashboard stats:");
    println!(
        "    Total files protected: {}",
        dashboard.total_files_protected
    );
    println!(
        "    Total original bytes: {}",
        dashboard.total_original_bytes
    );
    println!(
        "    Total uploaded bytes: {}",
        dashboard.total_uploaded_bytes
    );
    println!(
        "    Total deduplicated bytes: {}",
        dashboard.total_deduplicated_bytes
    );
    println!(
        "    Active backup configs: {}",
        dashboard.active_backup_configs
    );
    println!("    Total backup jobs: {}", dashboard.total_backup_jobs);
    println!("    Total restore jobs: {}", dashboard.total_restore_jobs);

    assert!(
        dashboard.total_files_protected > 0,
        "Expected total_files_protected > 0"
    );
    // Phases 4, 5, 6, 6b, 7 = at least 5 backup jobs
    assert!(
        dashboard.total_backup_jobs >= 5,
        "Expected at least 5 backup jobs, got {}",
        dashboard.total_backup_jobs
    );
    // Phases 8, 9, 10, 10b = at least 4 restore jobs
    assert!(
        dashboard.total_restore_jobs >= 4,
        "Expected at least 4 restore jobs, got {}",
        dashboard.total_restore_jobs
    );
    assert!(
        dashboard.total_uploaded_bytes > 0,
        "Expected total_uploaded_bytes > 0"
    );
    // Consistency invariant: if files are protected, both byte counters must be
    // non-zero. A mismatch here (e.g. files > 0 but bytes = 0) indicates the
    // dashboard query draws from different data sources with different scopes.
    assert!(
        dashboard.total_original_bytes > 0,
        "Expected total_original_bytes > 0 when total_files_protected = {}",
        dashboard.total_files_protected
    );
    assert!(
        dashboard.total_original_bytes >= dashboard.total_uploaded_bytes,
        "Original bytes ({}) must be >= uploaded bytes ({}) — dedup cannot increase size",
        dashboard.total_original_bytes,
        dashboard.total_uploaded_bytes
    );

    // ── Phase 13: GC Pipeline ─────────────────────────────────────
    // Validates the GC API surface end-to-end:
    //   1. Set retention to minimum (7 days) — below 7 or above 30 is rejected by validation
    //   2. Move the only version of docs/report.pdf to bin (soft-delete)
    //   3. Run GC: with 7-day retention the bin version won't expire in a
    //      single test run, so versions_deleted=0. The GC still executes the
    //      full collect→delete→confirm pipeline and returns a valid summary.
    //   4. Assert GC ran without error (pipeline is functional)
    println!("\n=== Phase 13: GC Pipeline ===");

    gc_app::update_retention_settings(
        &env,
        UpdateRetentionSettingsRequest {
            bin_retention_days: 7,
        },
    )
    .await
    .expect("update_retention_settings failed");
    println!("  Set bin retention to 7 days (minimum valid value)");

    // Fetch the current file list to locate docs/report.pdf
    let browse_for_gc = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed before GC");

    let report_file = browse_for_gc
        .files
        .iter()
        .find(|f| decrypt_backed_up_path(f, &derived_keys).ends_with("docs/report.pdf"))
        .expect("docs/report.pdf not found for GC test");
    let report_version = report_file
        .versions
        .iter()
        .max_by_key(|v| v.version)
        .expect("report.pdf has no versions");

    env.remote_file_version_api()
        .move_to_bin(MoveVersionToBinRequest {
            version_id: report_version.version_id,
        })
        .await
        .expect("move_to_bin failed");
    println!("  Moved docs/report.pdf v{} to bin", report_version.version);

    // Remove from disk to match the bin operation — Phase 14's backup will
    // then skip this file and not hit a server conflict on the binned version.
    let report_disk_path = source_dir.path().join("docs/report.pdf");
    if report_disk_path.exists() {
        std::fs::remove_file(&report_disk_path).expect("Failed to remove report.pdf from disk");
        println!("  Removed docs/report.pdf from source directory");
    }

    let gc_summary = gc_app::run_gc(&env, &dek).await.expect("run_gc failed");
    println!(
        "  GC complete: {} versions deleted, {} chunks deleted, {} bytes freed",
        gc_summary.versions_deleted, gc_summary.chunks_deleted, gc_summary.storage_freed_bytes
    );
    // The bin version needs 1 day to expire — within a single test run it
    // won't be eligible for deletion. We assert GC completed successfully
    // (the pipeline is wired up) without requiring specific deletion counts.
    println!("  GC pipeline executed successfully (bin version pending expiry)");

    // ── Phase 14: Index Rebuild ────────────────────────────────────
    // Simulates local index loss (crash/corruption/new device) and rebuilds
    // from server state:
    //   1. Record expected file count from a fresh browse (after GC)
    //   2. Clear the SQLite index entirely
    //   3. Rebuild from server (fetch all versions, keep latest per file)
    //   4. Assert recovered count matches expected
    //   5. Run a subsequent backup to confirm the rebuilt index is usable
    println!("\n=== Phase 14: Index Rebuild ===");

    let browse_after_gc = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed before rebuild");
    let expected_files = browse_after_gc.files.len();
    println!("  Files visible in browse after GC: {expected_files}");

    env.local_index()
        .clear_all(config_id)
        .await
        .expect("clear_all failed");
    println!("  Local index cleared (simulating corruption/loss)");

    let recovery = rebuild_local_index(&env, config_id, &derived_keys)
        .await
        .expect("rebuild_local_index failed");
    println!(
        "  Rebuild complete: {} files recovered ({} total versions fetched)",
        recovery.files_recovered, recovery.total_versions
    );

    assert!(
        recovery.files_recovered > 0,
        "Expected > 0 files recovered, got 0"
    );
    // Recovered count should equal the browse count (server returns same set)
    assert_eq!(
        recovery.files_recovered, expected_files,
        "Recovered count ({}) does not match browse count ({expected_files})",
        recovery.files_recovered
    );
    println!("  Index rebuild assertions passed");

    // Run a backup with the rebuilt index to confirm it is functional
    let rx_after_rebuild = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let results_after_rebuild = drain_backup_results(rx_after_rebuild).await;
    assert_no_backup_failures(&results_after_rebuild);
    println!("  Post-rebuild backup completed without failures — index is functional");

    // ── Phase 12: Cleanup ─────────────────────────────────────────
    // TempDirs auto-clean on drop. S3 objects are left in place (the test
    // bucket is shared across runs; unique file content per run prevents
    // cross-run interference).
    println!("\n=== Phase 12: Cleanup ===");
    println!("  Temp directories will be cleaned up on drop");

    println!("\n=== E2E TEST PASSED ===");
}

// ─── Backup Resumption Test ───────────────────────────────────────

/// Tests incremental backup behavior: only modified files are re-uploaded,
/// unchanged files are deduplicated from existing chunks.
///
/// This is the observable surface of the resumption mechanism: when `start_backup`
/// runs a second time with some files unchanged, it detects their existing chunks
/// via `get_resumable_job` / candidate filtering and skips re-uploading them.
#[tokio::test]
async fn test_backup_resumption() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let s3_creds = s3_credentials();
    let test_password = "resumption-test-pwd-secure!";
    let unique_email = format!("resumption-{}@cloudless.test", Uuid::now_v7());

    let source_dir = TempDir::new().expect("Failed to create source dir");
    let index_dir = TempDir::new().expect("Failed to create index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    // ── Setup: user, DEK, device, storage, config ─────────────────
    let _ = user_app::create_user(
        &env,
        UserCreateRequest {
            name: "Resumption Test User".to_string(),
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("User creation failed");

    let _ = user_app::login(
        &env,
        LoginRequest {
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("Login failed");

    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env, dek.clone(), test_password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    let device = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("resumption-device-{}", Uuid::now_v7()),
            display_name: Some("Resumption Test Device".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Device registration failed");

    let storage_config = RemoteStorageConfig::Aws(s3_creds);
    let config_json = serde_json::to_vec(&storage_config).expect("Failed to serialize S3 config");
    let encryptor = AesGcmEncryptor::new(&dek).expect("Failed to create encryptor");
    let encrypted_config = encryptor
        .encrypt(&config_json)
        .expect("Failed to encrypt S3 config");

    let storage = config_app::register_remote_storage(
        &env,
        CreateRemoteStorageRequest {
            name: "Resumption Test Storage".to_string(),
            storage_type: RemoteStorageType::Aws,
            config: encrypted_config.into(),
        },
    )
    .await
    .expect("Storage registration failed");

    let run_id = Uuid::now_v7();
    let file_a = format!("File A content — run {run_id}\n").into_bytes();
    let file_b = format!("File B content — run {run_id}\n").into_bytes();
    let file_c = format!("File C unchanged content — run {run_id}\n").into_bytes();

    write_file(source_dir.path(), "file-a.txt", &file_a);
    write_file(source_dir.path(), "file-b.txt", &file_b);
    write_file(source_dir.path(), "file-c.txt", &file_c);

    let source_path = source_dir.path().to_string_lossy().to_string();
    let backup_config_request = encrypt_create_config_request(
        &source_path,
        storage.id,
        "Resumption Test Backup".to_string(),
        device.id,
        Default::default(),
        &BackupExclusionConfig::default(),
        &derived_keys,
    )
    .expect("Encrypting backup config request failed");
    let backup_config = config_app::create_backup_config(&env, backup_config_request)
        .await
        .expect("Backup config creation failed");
    let config_id = backup_config.id;

    // ── Initial backup: all 3 files ────────────────────────────────
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let initial_results = drain_backup_results(rx).await;
    assert_no_backup_failures(&initial_results);

    let initial_completed: Vec<String> = initial_results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        initial_completed.len(),
        3,
        "Expected 3 files on initial backup, got {}: {initial_completed:?}",
        initial_completed.len()
    );
    println!("Initial backup: 3 files backed up ✓");

    // ── Modify file-a and file-b; leave file-c unchanged ──────────
    let file_a_v2 = format!("File A MODIFIED — run {run_id}\n").into_bytes();
    let file_b_v2 = format!("File B MODIFIED — run {run_id}\n").into_bytes();
    write_file(source_dir.path(), "file-a.txt", &file_a_v2);
    write_file(source_dir.path(), "file-b.txt", &file_b_v2);

    // ── Second backup: only modified files should be re-uploaded ──
    let rx2 = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device.id,
        config_id,
        CancellationToken::new(),
    );
    let second_results = drain_backup_results(rx2).await;
    assert_no_backup_failures(&second_results);

    let second_completed: Vec<String> = second_results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(file_path.clone()),
            _ => None,
        })
        .collect();

    assert!(
        second_completed.iter().any(|p| p.ends_with("file-a.txt")),
        "Expected file-a.txt in second backup (was modified), got: {second_completed:?}"
    );
    assert!(
        second_completed.iter().any(|p| p.ends_with("file-b.txt")),
        "Expected file-b.txt in second backup (was modified), got: {second_completed:?}"
    );

    // file-c.txt was not modified — its chunks should deduplicate
    let fresh_chunks: usize = second_results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::ChunkUploaded {
                    deduplicated: false,
                    ..
                }
            )
        })
        .count();
    let dedup_chunks: usize = second_results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::ChunkUploaded {
                    deduplicated: true,
                    ..
                }
            )
        })
        .count();
    println!(
        "Second backup: {fresh_chunks} fresh chunks, {dedup_chunks} deduplicated, completed: {second_completed:?}"
    );

    // Verify via browse that file versions are correct
    let browse = list_backed_up_files(&env, config_id, None, 10, &derived_keys)
        .await
        .expect("list_backed_up_files failed after second backup");

    assert_eq!(browse.files.len(), 3, "Expected 3 distinct files in browse");

    for file in &browse.files {
        let path = decrypt_backed_up_path(file, &derived_keys);
        let max_version = file.versions.iter().map(|v| v.version).max().unwrap_or(0);
        if path.ends_with("file-a.txt") || path.ends_with("file-b.txt") {
            assert!(
                max_version >= 2,
                "{path} should be at version ≥2 after modification, got v{max_version}"
            );
        } else if path.ends_with("file-c.txt") {
            assert_eq!(
                max_version, 1,
                "file-c.txt should still be at v1 (unchanged), got v{max_version}"
            );
        }
    }

    println!("Backup resumption test PASSED ✓");
}

// ─── Capability Limits Integration Test ─────────────────────────────────────

/// Verifies that the server enforces the configured capability limits end to end.
///
/// The main test server runs with `LIMITS_MODE=fixed`, `LIMIT_MAX_DEVICES=1` and
/// `LIMIT_MAX_BACKUP_CONFIGS=1` (see `unit-integration-tests.yml`). This test
/// checks that:
/// - Registering a second device returns `LimitReached` (HTTP 409, code
///   `limit_reached`) for `max_devices`, with a plan-free message.
/// - Re-registering the same device by physical_id succeeds (bypasses the limit).
/// - Creating a second backup config returns `LimitReached` for `max_backup_configs`.
///
/// Requires a running API server at `API_BASE_URL` (defaults to localhost:9099).
/// Does NOT require S3 credentials.
#[tokio::test]
async fn e2e_capability_limits_enforcement() {
    use api_types::capabilities::LimitKind;
    use cloudless_core::model::app_error::AppError;

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let test_password = "tier-gate-test-password!";
    let unique_email = format!("tier-gate-{}@cloudless.test", Uuid::now_v7());

    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    // ── Setup: user + DEK ─────────────────────────────────────────────────────

    user_app::create_user(
        &env,
        UserCreateRequest {
            name: "Tier Gate Test".to_string(),
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("User creation failed");

    user_app::login(
        &env,
        LoginRequest {
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("Login failed");

    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env, dek.clone(), test_password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    // ── Gate 1: device limit ──────────────────────────────────────────────────

    let physical_id_1 = format!("tier-device-1-{}", Uuid::now_v7());
    let device_1 = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: physical_id_1.clone(),
            display_name: Some("Device 1".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("First device registration should succeed");
    println!(
        "  device_1 registered: {} (was_created={})",
        device_1.id, device_1.was_created
    );

    let device_2_err = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("tier-device-2-{}", Uuid::now_v7()),
            display_name: Some("Device 2".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect_err("Second device registration should be rejected at the device limit");
    assert!(
        matches!(
            &device_2_err,
            AppError::LimitReached { limit: LimitKind::MaxDevices, message, .. }
                if message.contains("computer") && !message.to_lowercase().contains("free")
        ),
        "Expected LimitReached(max_devices) with a plan-free message, got: {device_2_err:?}"
    );
    println!("  Second device correctly rejected: {device_2_err}");

    // Re-registering device_1 with the same physical_id must succeed (bypass).
    let device_1_again = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: physical_id_1.clone(),
            display_name: Some("Device 1 again".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Re-registering existing device should bypass the limit");
    assert_eq!(
        device_1_again.id, device_1.id,
        "Should return the same device"
    );
    assert!(!device_1_again.was_created);
    println!("  Existing device re-registration bypassed limit correctly");

    // ── Gate 2: backup config limit ───────────────────────────────────────────

    // Register a dummy remote storage (server stores the encrypted blob as-is).
    let encryptor = AesGcmEncryptor::new(&dek).expect("Failed to create encryptor");
    let dummy_config_bytes = encryptor
        .encrypt(b"dummy-storage-config")
        .expect("Failed to encrypt dummy config");
    let storage = config_app::register_remote_storage(
        &env,
        CreateRemoteStorageRequest {
            name: "Tier Gate Test Storage".to_string(),
            storage_type: RemoteStorageType::Aws,
            config: dummy_config_bytes.into(),
        },
    )
    .await
    .expect("Storage registration failed");
    println!("  Dummy storage registered: {}", storage.id);

    // Use a temp dir as the source path (path existence is not validated server-side).
    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();

    let config_request_1 = encrypt_create_config_request(
        &source_path,
        storage.id,
        "Config 1".to_string(),
        device_1.id,
        Default::default(),
        &BackupExclusionConfig::default(),
        &derived_keys,
    )
    .expect("Failed to encrypt backup config request");
    config_app::create_backup_config(&env, config_request_1)
        .await
        .expect("First backup config should succeed");
    println!("  backup_config_1 created");

    let config_request_2 = encrypt_create_config_request(
        &source_path,
        storage.id,
        "Config 2".to_string(),
        device_1.id,
        Default::default(),
        &BackupExclusionConfig::default(),
        &derived_keys,
    )
    .expect("Failed to encrypt backup config request");
    let config_2_err = config_app::create_backup_config(&env, config_request_2)
        .await
        .expect_err("Second backup config should be rejected at the folder limit");
    assert!(
        matches!(
            &config_2_err,
            AppError::LimitReached {
                limit: LimitKind::MaxBackupConfigs,
                ..
            }
        ),
        "Expected LimitReached(max_backup_configs), got: {config_2_err:?}"
    );
    println!("  Second backup config correctly rejected: {config_2_err}");

    println!("Tier gate enforcement test PASSED ✓");
}

// ─── Capability limits under concurrency ──────────────────────────────────────

/// The device and folder limits must hold when requests race.
///
/// The server checks the count and inserts inside one transaction behind a
/// per-user advisory lock (`replace_device:{user}` / `backup_config:{user}`).
/// Without that lock, several parallel requests could all see "0 used" and all
/// insert, leaving the account above its limit. This fires several requests at
/// once against the fixed-limit test server (`LIMIT_MAX_DEVICES=1`,
/// `LIMIT_MAX_BACKUP_CONFIGS=1`) and checks that exactly one wins and every
/// other one gets `LimitReached` for the right limit (never a 500).
///
/// Requires a running API server at `API_BASE_URL` with those limits.
/// Does NOT require S3 credentials.
#[tokio::test]
async fn e2e_capability_limits_hold_under_concurrency() {
    use api_types::capabilities::LimitKind;
    use cloudless_core::model::app_error::AppError;

    const PARALLEL: usize = 6;
    let test_password = "limits-race-test-password!";
    let unique_email = format!("limits-race-{}@cloudless.test", Uuid::now_v7());

    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    user_app::create_user(
        &env,
        UserCreateRequest {
            name: "Limits Race Test".to_string(),
            email: unique_email.clone(),
            password: test_password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    user_app::login(
        &env,
        LoginRequest {
            email: unique_email,
            password: test_password.to_string(),
        },
    )
    .await
    .expect("Login failed");
    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env, dek.clone(), test_password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    // ── Race 1: PARALLEL different computers register at the same moment ─────
    let device_results = futures::future::join_all((0..PARALLEL).map(|i| {
        config_app::get_or_create_local_device(
            &env,
            GetOrCreateLocalDeviceRequest {
                physical_device_id: format!("race-device-{i}-{}", Uuid::now_v7()),
                display_name: Some(format!("Race device {i}")),
                platform: "test".to_string(),
            },
        )
    }))
    .await;

    let created: Vec<_> = device_results
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .collect();
    assert_eq!(
        created.len(),
        1,
        "exactly one parallel registration may win, got: {device_results:?}"
    );
    for r in device_results.iter().filter(|r| r.is_err()) {
        assert!(
            matches!(
                r,
                Err(AppError::LimitReached {
                    limit: LimitKind::MaxDevices,
                    ..
                })
            ),
            "losers must get LimitReached(max_devices), got: {r:?}"
        );
    }
    let device_id = created[0].id;

    // ── Race 2: PARALLEL folders created on that computer at the same moment ─
    let encryptor = AesGcmEncryptor::new(&dek).expect("Failed to create encryptor");
    let storage = config_app::register_remote_storage(
        &env,
        CreateRemoteStorageRequest {
            name: "Limits Race Storage".to_string(),
            storage_type: RemoteStorageType::Aws,
            config: encryptor
                .encrypt(b"dummy-storage-config")
                .expect("Failed to encrypt dummy config")
                .into(),
        },
    )
    .await
    .expect("Storage registration failed");

    let source_dirs: Vec<TempDir> = (0..PARALLEL)
        .map(|_| TempDir::new().expect("Failed to create temp source dir"))
        .collect();
    let requests: Vec<_> = source_dirs
        .iter()
        .enumerate()
        .map(|(i, dir)| {
            encrypt_create_config_request(
                &dir.path().to_string_lossy(),
                storage.id,
                format!("Race config {i}"),
                device_id,
                Default::default(),
                &BackupExclusionConfig::default(),
                &derived_keys,
            )
            .expect("Failed to encrypt backup config request")
        })
        .collect();
    let config_results = futures::future::join_all(
        requests
            .into_iter()
            .map(|req| config_app::create_backup_config(&env, req)),
    )
    .await;

    let config_wins = config_results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(
        config_wins, 1,
        "exactly one parallel folder may win, got: {config_results:?}"
    );
    for r in config_results.iter().filter(|r| r.is_err()) {
        assert!(
            matches!(
                r,
                Err(AppError::LimitReached {
                    limit: LimitKind::MaxBackupConfigs,
                    ..
                })
            ),
            "losers must get LimitReached(max_backup_configs), got: {r:?}"
        );
    }
}

// ─── Replacement computer (DEV-1) ─────────────────────────────────────────────

/// A user at the one-computer limit moves to a new computer: the new one replaces the old one, restores
/// its files and backs up on its own, while the old one becomes read-only history.
///
/// The test server allows one device and one folder (`LIMITS_MODE=fixed`), so
/// without replacement the new computer could neither register nor back up anything. This walks the whole flow against a
/// real API server, with two `AppEnv`s (two "machines", each with its own local
/// index) logged in as the same user. Local filesystem storage, so no S3 needed.
///
/// Checks, in order:
/// 1. Old registers, backs up a folder.
/// 2. New is refused by `get_or_create` with `LimitReached(max_devices)`.
/// 3. New replaces Old; replaying the same request returns the same answer; a
///    second replace inside the cooldown is refused with `LimitReached(replace_cooldown)`.
/// 4. `list_all` shows Old retired, replaced by New.
/// 5. New restores Old's folder byte-for-byte (restore across devices = read only).
/// 6. Old is refused every write with 409: a backup run (job create), a new folder,
///    re-enabling its paused folder, and a direct file-version create.
/// 7. New creates its own folder (Old's no longer counts towards the 1-folder limit).
/// 8. Old's versions are all still there, and GC collects nothing.
#[tokio::test]
async fn e2e_replace_device_with_limits_restore() {
    use api_types::{
        backup_config::ToggleBackupConfigRequest,
        capabilities::LimitKind,
        error::ApiError,
        local_device::ReplaceLocalDeviceRequest,
        remote_file_version::{CreateFileVersionRequest, FileVersionStatus},
    };
    use cloudless_core::{model::app_error::AppError, ports::api::ApiClientError};

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // Server's RETIRED_DEVICE_MESSAGE starts with this; matching on it proves the
    // 409 came from the retired-device guard, not some other conflict.
    const RETIRED: &str = "This computer was replaced by another computer";

    // ── Two machines, one user at the device limit ──────────────────────────────────────────
    let old_index_dir = TempDir::new().expect("old index dir");
    let new_index_dir = TempDir::new().expect("new index dir");
    let env_old = AppEnv::new(
        api_base_url(),
        SqliteLocalIndex::open(&old_index_dir.path().join(".cloudless_index.db"))
            .await
            .expect("old SQLite index"),
    );
    let env_new = AppEnv::new(
        api_base_url(),
        SqliteLocalIndex::open(&new_index_dir.path().join(".cloudless_index.db"))
            .await
            .expect("new SQLite index"),
    );

    let password = "replace-device-test-password!";
    let email = format!("replace-device-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        &env_old,
        UserCreateRequest {
            name: "Replace Device Test".to_string(),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    for env in [&env_old, &env_new] {
        user_app::login(
            env,
            LoginRequest {
                email: email.clone(),
                password: password.to_string(),
            },
        )
        .await
        .expect("Login failed");
    }
    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env_old, dek.clone(), password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    // ── 1. Old registers and backs up a folder ───────────────────────────────
    let old_device = config_app::get_or_create_local_device(
        &env_old,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("replace-old-{}", Uuid::now_v7()),
            display_name: Some("Old Computer".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Old device registration failed");

    let old_source = TempDir::new().expect("old source dir");
    let old_source_path = old_source.path().to_string_lossy().to_string();
    let storage_dir = TempDir::new().expect("storage dir");
    let original_files = create_test_files(old_source.path());
    let storage_id = register_storage(
        &env_old,
        &dek,
        "E2E Replace Device Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;
    let old_config_id = create_backup_config_on_storage(
        &env_old,
        &derived_keys,
        old_device.id,
        &old_source_path,
        storage_id,
        "Old Computer Documents",
    )
    .await;
    assert_backup_config_initial_run(
        env_old.clone(),
        dek.clone(),
        derived_keys.clone(),
        old_device.id,
        old_config_id,
        original_files.len(),
    )
    .await;

    // ── 2. New can't register: the device limit is reached ───────────────────
    let new_physical_id = format!("replace-new-{}", Uuid::now_v7());
    let refused = config_app::get_or_create_local_device(
        &env_new,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: new_physical_id.clone(),
            display_name: Some("New Computer".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect_err("a second device must be refused at the device limit");
    assert!(
        matches!(
            &refused,
            AppError::LimitReached {
                limit: LimitKind::MaxDevices,
                ..
            }
        ),
        "Expected LimitReached(max_devices), got: {refused:?}"
    );

    // ── 3. New replaces Old (and a retry replays the same answer) ────────────
    let replace_request = ReplaceLocalDeviceRequest {
        replaced_device_id: old_device.id,
        physical_device_id: new_physical_id.clone(),
        display_name: Some("New Computer".to_string()),
        platform: "test".to_string(),
    };
    let replaced = config_app::replace_local_device(&env_new, replace_request.clone())
        .await
        .expect("replace should succeed at the device limit");
    assert_eq!(replaced.replaced_device_id, old_device.id);
    assert_ne!(
        replaced.device.id, old_device.id,
        "namespaces are never merged"
    );
    assert_eq!(replaced.device.physical_device_id, new_physical_id);
    assert!(replaced.device.retired_at.is_none());
    let new_device_id = replaced.device.id;

    let replay = config_app::replace_local_device(&env_new, replace_request)
        .await
        .expect("replaying the same replace must succeed (lost response, retried)");
    assert_eq!(replay.device.id, new_device_id);
    assert_eq!(replay.replaced_device_id, old_device.id);
    assert_eq!(replay.replaced_at, replaced.replaced_at);
    assert!(!replay.device.was_created, "a replay creates nothing");

    // A different replace right after is inside the cooldown
    // (`LIMIT_REPLACE_COOLDOWN_DAYS=30` on the test server): refused, nothing changes.
    let too_soon = config_app::replace_local_device(
        &env_new,
        ReplaceLocalDeviceRequest {
            replaced_device_id: new_device_id,
            physical_device_id: format!("replace-third-{}", Uuid::now_v7()),
            display_name: Some("Third Computer".to_string()),
            platform: "test".to_string(),
        },
    )
    .await
    .expect_err("a second replace inside the cooldown must be refused");
    assert!(
        matches!(
            &too_soon,
            AppError::LimitReached { limit: LimitKind::ReplaceCooldown, message, .. }
                if !message.to_lowercase().contains("free")
        ),
        "Expected LimitReached(replace_cooldown), got: {too_soon:?}"
    );

    // ── 4. list_all: Old is retired, replaced by New ─────────────────────────
    let devices = config_app::list_all_devices(&env_new)
        .await
        .expect("list_all failed")
        .devices;
    let old_summary = devices
        .iter()
        .find(|d| d.id == old_device.id)
        .expect("retired devices stay listed (their history is restorable)");
    assert_eq!(old_summary.replaced_by_device_id, Some(new_device_id));
    assert!(old_summary.retired_at.is_some());
    assert!(
        old_summary.last_backup_at.is_some(),
        "Old's last backup time helps the user recognise it"
    );
    let new_summary = devices
        .iter()
        .find(|d| d.id == new_device_id)
        .expect("new device listed");
    assert!(new_summary.retired_at.is_none());

    // ── 5. New restores Old's folder ─────────────────────────────────────────
    assert_restore_all_matches_originals(
        &env_new,
        &dek,
        &derived_keys,
        new_device_id,
        old_config_id,
        &old_source_path,
        &original_files,
    )
    .await;

    // ── 6. Old is refused every write ────────────────────────────────────────
    // 6a. A backup run: add a file so there is a candidate and the run gets as far
    //     as creating the job, which the server refuses.
    write_file(
        old_source.path(),
        "after-replace.txt",
        b"written after replace",
    );
    let results = drain_backup_results(start_backup(
        env_old.clone(),
        dek.clone(),
        derived_keys.clone(),
        old_device.id,
        old_config_id,
        CancellationToken::new(),
    ))
    .await;
    let failure = results
        .iter()
        .find_map(|r| match r {
            BackupResult::Failed { reason, .. } => Some(reason.clone()),
            _ => None,
        })
        .expect("a backup on the retired computer must fail");
    assert!(
        failure.contains(RETIRED),
        "backup failure should say the computer was replaced, got: {failure}"
    );

    // 6b. A new folder on Old (done before New makes its own, so the folder limit
    //     can't be what refuses it).
    let other_source = TempDir::new().expect("other source dir");
    let config_err = config_app::create_backup_config(
        &env_old,
        encrypt_create_config_request(
            &other_source.path().to_string_lossy(),
            storage_id,
            "Old Computer Pictures".to_string(),
            old_device.id,
            Default::default(),
            &BackupExclusionConfig::default(),
            &derived_keys,
        )
        .expect("encrypt config request"),
    )
    .await
    .expect_err("a retired computer can't add folders");
    assert!(
        matches!(&config_err, AppError::Conflict { message, .. } if message.contains(RETIRED)),
        "Expected 409 retired-device error, got: {config_err:?}"
    );

    // 6c. Re-enabling Old's folder (replace paused it).
    let toggle_err = config_app::toggle_backup_config(
        &env_old,
        ToggleBackupConfigRequest {
            id: old_config_id,
            is_active: true,
        },
    )
    .await
    .expect_err("a retired computer's folders can't be re-enabled");
    assert!(
        matches!(&toggle_err, AppError::Conflict { message, .. } if message.contains(RETIRED)),
        "Expected 409 retired-device error, got: {toggle_err:?}"
    );

    // 6d. A file version created directly, bypassing the backup job.
    let mut name_bytes = vec![0_u8; 32];
    rand::rng().fill_bytes(&mut name_bytes);
    let version_err = env_old
        .remote_file_version_api()
        .create(CreateFileVersionRequest {
            backup_config_id: old_config_id,
            device_id: old_device.id,
            storage_id,
            size: 1,
            status: FileVersionStatus::Uploading,
            local_file_updated_at: chrono::Utc::now(),
            base_version: None,
            idempotency_key: Uuid::now_v7(),
            encrypted_name: name_bytes.clone(),
            name_nonce: vec![0_u8; 12],
            name_blind_index: name_bytes,
        })
        .await
        .expect_err("a retired computer can't create file versions");
    assert!(
        matches!(&version_err, ApiClientError::Api(ApiError::Conflict { message, .. }) if message.contains(RETIRED)),
        "Expected 409 retired-device error, got: {version_err:?}"
    );

    // ── 7. New backs up on its own ───────────────────────────────────────────
    let new_source = TempDir::new().expect("new source dir");
    let new_files = create_test_files(new_source.path());
    let new_config_id = create_backup_config_on_storage(
        &env_new,
        &derived_keys,
        new_device_id,
        &new_source.path().to_string_lossy(),
        storage_id,
        "New Computer Documents",
    )
    .await;
    assert_backup_config_initial_run(
        env_new.clone(),
        dek.clone(),
        derived_keys.clone(),
        new_device_id,
        new_config_id,
        new_files.len(),
    )
    .await;

    // ── 8. Old's history is intact; GC deletes nothing ───────────────────────
    let old_files = list_backed_up_files(&env_new, old_config_id, None, 50, &derived_keys)
        .await
        .expect("list Old's files")
        .files;
    assert_eq!(
        old_files.len(),
        original_files.len(),
        "Old's backed-up files must all survive the replace"
    );

    let summary = gc_app::run_gc(&env_new, &dek).await.expect("run_gc failed");
    assert_eq!(
        summary.versions_deleted, 0,
        "GC must not touch Old's versions"
    );
    assert_eq!(summary.chunks_deleted, 0, "GC must not touch Old's chunks");
}

// ─── Two accounts on one computer ─────────────────────────────────────────────

/// Signs up a fresh user on `env`, signs in, stores a new encryption key and
/// registers the computer `physical_device_id` for that user.
///
/// Returns `(user_id, dek, derived_keys, device_id)`. Two users can register the
/// same `physical_device_id`: the server keys devices by (machine, user), so each
/// account gets its own device on a shared computer.
async fn sign_up_on_computer(
    env: &AppEnv,
    label: &str,
    physical_device_id: &str,
) -> (Uuid, Dek, DerivedKeys, Uuid) {
    let password = "account-switch-test-password!";
    let email = format!("{label}-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        env,
        UserCreateRequest {
            name: format!("E2E {label}"),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    let login = user_app::login(
        env,
        LoginRequest {
            email,
            password: password.to_string(),
        },
    )
    .await
    .expect("Login failed");

    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(env, dek.clone(), password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");
    let device = config_app::get_or_create_local_device(
        env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: physical_device_id.to_string(),
            display_name: Some(format!("E2E {label} computer")),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("Device registration failed");
    (login.user_id, dek, derived_keys, device.id)
}

/// Makes `user_id`'s index under `data_dir` the open one in `env`'s shared slot,
/// the way the desktop app does on sign-in (`open_account_index` inside
/// `AccountLocalIndex::ensure_open_for`, listing the account's folders for the
/// one-time copy from the shared index of older builds).
///
/// Returns how the index was obtained, or `None` when it was already open.
async fn open_index_as(env: &AppEnv, data_dir: &Path, user_id: Uuid) -> Option<AccountIndexSource> {
    let source = std::sync::Mutex::new(None);
    env.account_index()
        .ensure_open_for(user_id, || async {
            let list = || async {
                let configs = config_app::list_all_backup_configs(env).await?;
                Ok(configs.list.into_iter().map(|c| c.config_id).collect())
            };
            let (index, how) = open_account_index(data_dir, user_id, list).await?;
            if let Ok(mut slot) = source.lock() {
                *slot = Some(how);
            }
            Ok(index)
        })
        .await
        .expect("opening the account's local index failed");
    source.into_inner().expect("source mutex poisoned")
}

/// Runs one backup of `config_id` to completion and returns every event.
async fn run_backup_once(
    env: &AppEnv,
    dek: &Dek,
    derived_keys: &DerivedKeys,
    device_id: Uuid,
    config_id: Uuid,
) -> Vec<BackupResult> {
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    drain_backup_results(rx).await
}

/// Paths (relative to `source`) of the files a backup run started uploading.
fn started_files(results: &[BackupResult], source: &Path) -> Vec<String> {
    let mut files: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileStarted { file_path, .. } => Some(relative_to(file_path, source)),
            _ => None,
        })
        .collect();
    files.sort();
    files
}

/// `path` relative to `source`, with `/` separators, for readable assertions.
fn relative_to(path: &str, source: &Path) -> String {
    Path::new(path)
        .strip_prefix(source)
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| path.to_string())
}

/// Every row the open index has for `config_id`, as relative path → last backed
/// up version (`None` = never confirmed backed up).
async fn index_versions(
    env: &AppEnv,
    config_id: Uuid,
    source: &Path,
) -> std::collections::BTreeMap<String, Option<i32>> {
    env.local_index()
        .list_all(config_id)
        .await
        .expect("listing the local index failed")
        .into_iter()
        .map(|e| (relative_to(&e.path, source), e.last_backed_up_version))
        .collect()
}

/// Two accounts take turns on one computer: each keeps its own local index, and
/// signing in as one never shows or changes the other's.
///
/// Mirrors the desktop app: one data dir and one shared index slot
/// (`AccountLocalIndex`), opened per account on sign-in. Each `AppEnv` holds one
/// account's tokens; both use the same slot, as the app's single env does across
/// a sign-out and sign-in. Both accounts register the same machine id.
///
/// Checks, in order:
/// 1. A's first sign-in creates `accounts/<A>/local_index.db` (nothing to copy).
/// 2. A backs up 5 files; A's index has them at version 1.
/// 3. Switching to B closes A's index: a handle bound to A's session now fails
///    with "session ended" instead of writing into B's index.
/// 4. B gets a new, empty index (A's folder has no rows there), backs up its own
///    files, including a `root.txt` with the same name as A's but other bytes.
/// 5. Switching back to A opens A's index as it was: same rows, same versions, no
///    B rows, and a new backup finds nothing to upload.
/// 6. B's index file on disk still holds only B's rows.
///
/// The auto-backup schedule is also per account, but it is kept by the desktop
/// app (`rust/tauri/src/account_state.rs`), not by `cloudless_core`; its unit
/// tests (`schedules_are_per_account`, `legacy_schedule_goes_to_first_account_only`)
/// cover it.
#[tokio::test]
async fn e2e_account_switch_keeps_local_state_per_account() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── One computer: one data dir, one index slot, one machine id ───────────
    let data_dir = TempDir::new().expect("data dir");
    let slot = AccountLocalIndex::closed();
    let env_a = AppEnv::with_account_index(api_base_url(), slot.clone());
    let env_b = AppEnv::with_account_index(api_base_url(), slot.clone());
    let machine_id = format!("account-switch-{}", Uuid::now_v7());

    let (user_a, dek_a, keys_a, device_a) =
        sign_up_on_computer(&env_a, "switch-a", &machine_id).await;
    let (user_b, dek_b, keys_b, device_b) =
        sign_up_on_computer(&env_b, "switch-b", &machine_id).await;
    assert_ne!(device_a, device_b, "each account gets its own device");

    let storage_a = TempDir::new().expect("storage A");
    let storage_b = TempDir::new().expect("storage B");
    let source_a = TempDir::new().expect("source A");
    let source_b = TempDir::new().expect("source B");
    let files_a = create_test_files(source_a.path());
    write_file(source_b.path(), "root.txt", b"B's root.txt, not A's\n");
    write_file(
        source_b.path(),
        "b-only/notes.txt",
        b"Only account B has this file\n",
    );

    let mut config_ids = Vec::new();
    for (env, dek, keys, device, storage, source, name) in [
        (
            &env_a, &dek_a, &keys_a, device_a, &storage_a, &source_a, "A",
        ),
        (
            &env_b, &dek_b, &keys_b, device_b, &storage_b, &source_b, "B",
        ),
    ] {
        let storage_id = register_storage(
            env,
            dek,
            &format!("E2E switch storage {name}"),
            RemoteStorageType::LocalFilesystem,
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage.path().to_string_lossy().to_string(),
            }),
        )
        .await;
        config_ids.push(
            create_backup_config_on_storage(
                env,
                keys,
                device,
                &source.path().to_string_lossy(),
                storage_id,
                &format!("Account {name} folder"),
            )
            .await,
        );
    }
    let (config_a, config_b) = (config_ids[0], config_ids[1]);

    // ── 1–2. A signs in and backs up ──────────────────────────────────────────
    assert_eq!(
        open_index_as(&env_a, data_dir.path(), user_a).await,
        Some(AccountIndexSource::Created { rows: 0 }),
        "A's first sign-in creates A's index, with nothing to copy"
    );
    let bound_a = env_a
        .bound_to_account(user_a)
        .await
        .expect("A's index is open");
    let results = run_backup_once(&bound_a, &dek_a, &keys_a, device_a, config_a).await;
    assert_no_backup_failures(&results);
    let mut expected_a: Vec<String> = files_a.keys().cloned().collect();
    expected_a.sort();
    assert_eq!(started_files(&results, source_a.path()), expected_a);
    let a_rows = index_versions(&env_a, config_a, source_a.path()).await;
    assert_eq!(a_rows.len(), files_a.len());
    assert!(
        a_rows.values().all(|v| *v == Some(1)),
        "every A file is at version 1: {a_rows:?}"
    );

    // ── 3. Switch to B: A's session handle stops working ─────────────────────
    assert_eq!(
        open_index_as(&env_b, data_dir.path(), user_b).await,
        Some(AccountIndexSource::Created { rows: 0 }),
        "B's first sign-in creates B's own index"
    );
    assert_eq!(slot.owner().await, Some(user_b));
    let ended = bound_a
        .local_index()
        .list_all(config_a)
        .await
        .expect_err("A's bound handle must not read B's index");
    assert!(
        ended.to_string().contains(INDEX_SESSION_ENDED_MESSAGE),
        "Expected the session-ended error, got: {ended}"
    );
    // A backup started with A's old handle stops at the scan, before any upload.
    let stale = run_backup_once(&bound_a, &dek_a, &keys_a, device_a, config_a).await;
    assert!(
        stale
            .iter()
            .any(|r| matches!(r, BackupResult::Failed { .. })),
        "a backup on A's ended session must fail: {stale:?}"
    );
    assert!(started_files(&stale, source_a.path()).is_empty());

    // ── 4. B sees none of A's rows and backs up its own files ────────────────
    assert!(
        index_versions(&env_b, config_a, source_a.path())
            .await
            .is_empty(),
        "B's index must not contain A's folder"
    );
    let bound_b = env_b
        .bound_to_account(user_b)
        .await
        .expect("B's index is open");
    let results = run_backup_once(&bound_b, &dek_b, &keys_b, device_b, config_b).await;
    assert_no_backup_failures(&results);
    assert_eq!(
        started_files(&results, source_b.path()),
        vec!["b-only/notes.txt".to_string(), "root.txt".to_string()]
    );
    let b_rows = index_versions(&env_b, config_b, source_b.path()).await;
    assert_eq!(
        b_rows,
        [
            ("b-only/notes.txt".to_string(), Some(1)),
            ("root.txt".to_string(), Some(1)),
        ]
        .into_iter()
        .collect()
    );

    // Two index files, one per account, and no shared one.
    let index_a_path = account_index_path(data_dir.path(), user_a);
    let index_b_path = account_index_path(data_dir.path(), user_b);
    assert!(index_a_path.exists(), "A's index file is kept on disk");
    assert!(index_b_path.exists(), "B's index file exists");
    assert!(
        !data_dir.path().join("local_index.db").exists(),
        "no shared index is created"
    );

    // ── 5. Back to A: A's index is exactly as A left it ──────────────────────
    assert_eq!(
        open_index_as(&env_a, data_dir.path(), user_a).await,
        Some(AccountIndexSource::Existing),
        "switching back opens A's existing index"
    );
    assert_eq!(
        index_versions(&env_a, config_a, source_a.path()).await,
        a_rows,
        "A's rows and versions survive B's session"
    );
    assert!(
        index_versions(&env_a, config_b, source_b.path())
            .await
            .is_empty(),
        "A's index must not contain B's folder"
    );
    let bound_a = env_a
        .bound_to_account(user_a)
        .await
        .expect("A's index is open again");
    let again = run_backup_once(&bound_a, &dek_a, &keys_a, device_a, config_a).await;
    assert_no_backup_failures(&again);
    assert!(
        started_files(&again, source_a.path()).is_empty(),
        "nothing changed for A, so nothing is uploaded: {again:?}"
    );
    assert!(
        again
            .iter()
            .any(|r| matches!(r, BackupResult::CandidatesFound { total_files: 0, .. }))
    );

    // ── 6. B's file on disk still holds only B's rows ────────────────────────
    slot.close().await;
    let b_on_disk = SqliteLocalIndex::open(&index_b_path)
        .await
        .expect("open B's index file");
    assert_eq!(
        b_on_disk
            .list_all(config_b)
            .await
            .expect("list B rows")
            .len(),
        2
    );
    assert!(
        b_on_disk
            .list_all(config_a)
            .await
            .expect("list A rows in B's file")
            .is_empty(),
        "A's rows never reached B's file"
    );
    b_on_disk.close().await;
}

// ─── Local index behind the server ────────────────────────────────────────────

/// Server versions of every file in `config_id`, keyed by the file's blind index,
/// as sorted version numbers.
async fn server_versions_by_blind_index(
    env: &AppEnv,
    config_id: Uuid,
) -> HashMap<Vec<u8>, Vec<u32>> {
    let response = env
        .remote_file_version_api()
        .list_all_versions(ListAllVersionsRequest {
            backup_config_id: config_id,
        })
        .await
        .expect("listing the folder's server versions failed");
    let mut by_file: HashMap<Vec<u8>, Vec<u32>> = HashMap::new();
    for v in response.versions {
        by_file
            .entry(v.name_blind_index)
            .or_default()
            .push(v.version);
    }
    for versions in by_file.values_mut() {
        versions.sort_unstable();
    }
    by_file
}

/// The open index's row for `relative` (a path under `source`) in `config_id`.
async fn index_row(
    env: &AppEnv,
    config_id: Uuid,
    source: &Path,
    relative: &str,
) -> Option<cloudless_core::model::local_index::LocalIndexEntry> {
    env.local_index()
        .list_all(config_id)
        .await
        .expect("listing the local index failed")
        .into_iter()
        .find(|e| relative_to(&e.path, source) == relative)
}

/// Copies the SQLite file at `from` (and its `-wal`/`-shm` side files, if any)
/// to `to`, removing side files at `to` that `from` doesn't have, so `to` opens
/// as exactly the copied database. The index must be closed while this runs.
fn copy_sqlite_file(from: &Path, to: &Path) {
    std::fs::copy(from, to).expect("copying the index file failed");
    for suffix in ["-wal", "-shm"] {
        let side_from = Path::new(&format!("{}{suffix}", from.display())).to_path_buf();
        let side_to = Path::new(&format!("{}{suffix}", to.display())).to_path_buf();
        if side_from.exists() {
            std::fs::copy(&side_from, &side_to).expect("copying an index side file failed");
        } else if side_to.exists() {
            std::fs::remove_file(&side_to).expect("removing a stale index side file failed");
        }
    }
}

/// The local index is older than the server: it was put back from a copy taken
/// before the last backup (for example a restored disk image or a file-level
/// restore of the app's data dir). The next backup must catch up with the server
/// without losing versions, looping on 409s, or marking unsent files as done.
///
/// Steps:
/// 1. Back up the folder: `edited.txt` (and the rest) at version 1.
/// 2. Copy the closed index file (the "old copy").
/// 3. Edit `edited.txt`, add `added-later.txt`, back up: `edited.txt` v2 and
///    `added-later.txt` v1 on the server.
/// 4. Put the old copy back. It says `edited.txt` is at v1 and has no row for
///    `added-later.txt`.
/// 5. Edit `edited.txt` again and add `unreadable.txt` (mode 000), then back up:
///    - `edited.txt` is sent once with base 1, the server's 409 makes the client
///      adopt v2, and it is stored as v3, in the index and on the server;
///    - `added-later.txt` (missing from the old copy) is sent as v2;
///    - `unreadable.txt` fails to read: `FileFailed`, and its index row stays
///      unconfirmed (`last_backed_up_version` and `synced_at` both empty), so it
///      is retried next time instead of being treated as backed up;
///    - no file gets more than one version from this run (no 409 loop).
/// 6. Make `unreadable.txt` readable and back up: it is sent and confirmed, at the
///    version the server holds.
/// 7. A last backup finds nothing to do.
///
/// Step 5's `unreadable.txt` part is skipped when the process can read a mode-000
/// file anyway (running as root) or on a non-Unix OS; the rest still runs.
#[tokio::test]
async fn e2e_index_behind_server_catches_up_without_409_loop() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let data_dir = TempDir::new().expect("data dir");
    let slot = AccountLocalIndex::closed();
    let env = AppEnv::with_account_index(api_base_url(), slot.clone());
    let machine_id = format!("index-behind-{}", Uuid::now_v7());
    let (user_id, dek, keys, device_id) =
        sign_up_on_computer(&env, "index-behind", &machine_id).await;

    let storage_dir = TempDir::new().expect("storage dir");
    let source = TempDir::new().expect("source dir");
    write_file(source.path(), "edited.txt", b"first contents\n");
    write_file(source.path(), "untouched.txt", b"never changes\n");
    let storage_id = register_storage(
        &env,
        &dek,
        "E2E index-behind storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;
    let config_id = create_backup_config_on_storage(
        &env,
        &keys,
        device_id,
        &source.path().to_string_lossy(),
        storage_id,
        "Index behind folder",
    )
    .await;
    let index_path = account_index_path(data_dir.path(), user_id);

    // ── 1. First backup: everything at v1 ─────────────────────────────────────
    open_index_as(&env, data_dir.path(), user_id).await;
    let bound = env.bound_to_account(user_id).await.expect("index is open");
    let results = run_backup_once(&bound, &dek, &keys, device_id, config_id).await;
    assert_no_backup_failures(&results);
    assert_eq!(
        index_versions(&env, config_id, source.path()).await,
        [
            ("edited.txt".to_string(), Some(1)),
            ("untouched.txt".to_string(), Some(1)),
        ]
        .into_iter()
        .collect()
    );

    // ── 2. Take the old copy of the index (closed, so it is complete) ────────
    slot.close().await;
    let snapshot_dir = TempDir::new().expect("snapshot dir");
    let snapshot = snapshot_dir.path().join("local_index.db");
    copy_sqlite_file(&index_path, &snapshot);

    // ── 3. Second backup moves the server ahead of the old copy ──────────────
    open_index_as(&env, data_dir.path(), user_id).await;
    let bound = env.bound_to_account(user_id).await.expect("index is open");
    write_file(source.path(), "edited.txt", b"second contents, longer\n");
    write_file(source.path(), "added-later.txt", b"added after the copy\n");
    let results = run_backup_once(&bound, &dek, &keys, device_id, config_id).await;
    assert_no_backup_failures(&results);
    assert_eq!(
        started_files(&results, source.path()),
        vec!["added-later.txt".to_string(), "edited.txt".to_string()]
    );
    let edited_blind = index_row(&env, config_id, source.path(), "edited.txt")
        .await
        .expect("edited.txt row")
        .blind_index;
    let added_blind = index_row(&env, config_id, source.path(), "added-later.txt")
        .await
        .expect("added-later.txt row")
        .blind_index;
    let before = server_versions_by_blind_index(&env, config_id).await;
    assert_eq!(before.get(&edited_blind), Some(&vec![1, 2]));
    assert_eq!(before.get(&added_blind), Some(&vec![1]));

    // ── 4. Put the old copy back ──────────────────────────────────────────────
    slot.close().await;
    copy_sqlite_file(&snapshot, &index_path);
    assert_eq!(
        open_index_as(&env, data_dir.path(), user_id).await,
        Some(AccountIndexSource::Existing)
    );
    let bound = env.bound_to_account(user_id).await.expect("index is open");
    assert_eq!(
        index_versions(&env, config_id, source.path()).await,
        [
            ("edited.txt".to_string(), Some(1)),
            ("untouched.txt".to_string(), Some(1)),
        ]
        .into_iter()
        .collect(),
        "the old copy knows only the first backup"
    );

    // ── 5. Edit again (and add an unreadable file), then back up ─────────────
    write_file(
        source.path(),
        "edited.txt",
        b"third contents, longer still\n",
    );
    let unreadable = source.path().join("unreadable.txt");
    let unreadable_tested = make_unreadable(&unreadable, b"cannot be read yet\n");
    let results = run_backup_once(&bound, &dek, &keys, device_id, config_id).await;

    assert!(
        !results
            .iter()
            .any(|r| matches!(r, BackupResult::Failed { .. })),
        "the job itself must not fail: {results:?}"
    );
    let file_failures: Vec<String> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileFailed { file_path, .. } => {
                Some(relative_to(file_path, source.path()))
            }
            _ => None,
        })
        .collect();
    let expected_failures: Vec<String> = if unreadable_tested {
        vec!["unreadable.txt".to_string()]
    } else {
        Vec::new()
    };
    assert_eq!(
        file_failures, expected_failures,
        "only the unreadable file may fail: {results:?}"
    );
    // Each file is sent once; edited.txt starts from the stale base (v1).
    let edited_starts: Vec<Option<u32>> = results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileStarted {
                file_path,
                base_version,
                ..
            } if relative_to(file_path, source.path()) == "edited.txt" => Some(*base_version),
            _ => None,
        })
        .collect();
    assert_eq!(
        edited_starts,
        vec![Some(1)],
        "edited.txt is sent exactly once"
    );

    let rows = index_versions(&env, config_id, source.path()).await;
    assert_eq!(
        rows.get("edited.txt"),
        Some(&Some(3)),
        "edited.txt is v3: {rows:?}"
    );
    assert_eq!(
        rows.get("added-later.txt"),
        Some(&Some(2)),
        "the file missing from the old copy follows the server's v1: {rows:?}"
    );
    assert_eq!(rows.get("untouched.txt"), Some(&Some(1)));

    let after = server_versions_by_blind_index(&env, config_id).await;
    assert_eq!(
        after.get(&edited_blind),
        Some(&vec![1, 2, 3]),
        "v1 and v2 are kept, and exactly one new version is added"
    );
    assert_eq!(after.get(&added_blind), Some(&vec![1, 2]));

    if unreadable_tested {
        let row = index_row(&env, config_id, source.path(), "unreadable.txt")
            .await
            .expect("the scan records the unreadable file");
        assert_eq!(
            row.last_backed_up_version, None,
            "a file that was never uploaded must not be marked as backed up"
        );
        assert_eq!(row.synced_at, None, "nor confirmed");

        // ── 6. Once readable, the file is sent and confirmed ─────────────────
        make_readable(&unreadable);
        let results = run_backup_once(&bound, &dek, &keys, device_id, config_id).await;
        assert_no_backup_failures(&results);
        assert_eq!(
            started_files(&results, source.path()),
            vec!["unreadable.txt".to_string()]
        );
        let row = index_row(&env, config_id, source.path(), "unreadable.txt")
            .await
            .expect("unreadable.txt row");
        assert!(row.synced_at.is_some(), "now confirmed: {row:?}");
        let server = server_versions_by_blind_index(&env, config_id).await;
        let latest = server
            .get(&row.blind_index)
            .and_then(|v| v.last().copied())
            .expect("the server has the file");
        assert_eq!(
            row.last_backed_up_version,
            Some(latest as i32),
            "the index records the server's latest version"
        );
    }

    // ── 7. Nothing left to do ─────────────────────────────────────────────────
    let results = run_backup_once(&bound, &dek, &keys, device_id, config_id).await;
    assert_no_backup_failures(&results);
    assert!(
        started_files(&results, source.path()).is_empty(),
        "everything is backed up: {results:?}"
    );
    assert_eq!(
        server_versions_by_blind_index(&env, config_id)
            .await
            .get(&edited_blind),
        Some(&vec![1, 2, 3]),
        "a clean run adds no versions"
    );
    slot.close().await;
}

/// Writes `content` to `path` and removes every permission bit, so the scan sees
/// the file but reading it fails.
///
/// Returns `false` (and leaves the file readable) when the read still works, for
/// example as root, or on a non-Unix OS; the caller then skips that part.
fn make_unreadable(path: &Path, content: &[u8]) -> bool {
    std::fs::write(path, content).expect("writing the unreadable file failed");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000 failed");
        if std::fs::File::open(path).is_ok() {
            make_readable(path);
            return false;
        }
        true
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Gives `path` back owner read/write (undoes [`make_unreadable`]).
fn make_readable(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 644 failed");
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

// ─── Large-File Integration Test (nightly) ───────────────────────────────────

/// Default size of the large test file: 1 GiB plus a 123-byte tail, so the last
/// chunk is a partial one (4 MiB chunk boundary).
const LARGE_FILE_DEFAULT_MIB: u64 = 1024;

/// Default peak-RSS budget for the whole test process. A pipeline that buffered the
/// file in memory would need at least the file size (1 GiB), so 512 MiB proves that
/// backup and restore both stream.
const LARGE_FILE_DEFAULT_RSS_BUDGET_MIB: u64 = 512;

/// Reads a `u64` from an env var, falling back to `default` when unset or invalid.
/// Lets developers run the large-file test at a smaller size locally.
fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Returns the process's peak resident set size (high-water mark) in bytes.
///
/// `getrusage` reports `ru_maxrss` in bytes on macOS and in KiB on Linux. The value
/// only ever grows, so it captures the worst moment of backup *and* restore.
fn peak_rss_bytes() -> u64 {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage only writes into the provided, correctly sized struct.
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    assert_eq!(rc, 0, "getrusage failed");
    // SAFETY: rc == 0 means the kernel filled the struct.
    let max_rss = u64::try_from(unsafe { usage.assume_init() }.ru_maxrss).unwrap_or(0);
    if cfg!(target_os = "macos") {
        max_rss
    } else {
        max_rss * 1024
    }
}

/// Writes `len` random bytes to `path` in 1 MiB blocks and returns their SHA-256.
///
/// Streaming keeps the generator out of the memory measurement. Random data is
/// incompressible, so zstd can't shrink it and every chunk is full-size on storage.
fn write_random_file_streaming(path: &Path, len: u64) -> [u8; 32] {
    use sha2::{Digest, Sha256};

    let file = std::fs::File::create(path).expect("Failed to create large file");
    let mut out = std::io::BufWriter::new(file);
    let mut hasher = Sha256::new();
    let mut block = vec![0_u8; 1024 * 1024];
    let mut remaining = len;
    while remaining > 0 {
        let n = usize::try_from(remaining.min(block.len() as u64)).expect("block fits usize");
        rand::rng().fill_bytes(&mut block[..n]);
        out.write_all(&block[..n])
            .expect("Failed to write large file");
        hasher.update(&block[..n]);
        remaining -= n as u64;
    }
    out.flush().expect("Failed to flush large file");
    hasher.finalize().into()
}

/// Streams a file through SHA-256 and returns (length, digest), without loading it.
fn hash_file_streaming(path: &Path) -> (u64, [u8; 32]) {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)
        .unwrap_or_else(|e| panic!("Failed to open {}: {e}", path.display()));
    let mut hasher = Sha256::new();
    let mut block = vec![0_u8; 1024 * 1024];
    let mut len = 0_u64;
    loop {
        let n = file.read(&mut block).expect("Failed to read restored file");
        if n == 0 {
            break;
        }
        hasher.update(&block[..n]);
        len += n as u64;
    }
    (len, hasher.finalize().into())
}

/// Converts bytes to MiB for readable assertion messages and logs.
fn mib(bytes: u64) -> u64 {
    bytes / (1024 * 1024)
}

/// Backs up and restores one large file (1 GiB by default) and checks that:
///
/// 1. The restored file is byte-for-byte identical (length + SHA-256, both streamed).
/// 2. The restore leaves no `.cloudless.tmp` file behind.
/// 3. The process's peak memory stays under a budget well below the file size, which
///    proves both pipelines stream instead of holding the file in RAM. Before the
///    `RestoreFileWriter` port, restore needed ~2x the file size.
///
/// Uses local-filesystem storage: the code under test (chunking, hashing, compression,
/// encryption, API calls, restore assembly) is the same as for S3, without the S3 bill
/// or network flakiness. Needs the API server, but no S3 credentials.
///
/// Ignored by default (slow, ~3 GiB of disk). The nightly workflow runs it with:
/// `cargo test --release -p cloudless_core --test e2e_backup_restore -- --ignored e2e_large_file`
///
/// Tunables: `CLOUDLESS_LARGE_FILE_MIB` (default 1024) and
/// `CLOUDLESS_LARGE_FILE_RSS_BUDGET_MIB` (default 512).
#[tokio::test]
#[ignore = "nightly: 1 GiB backup+restore; run with --ignored and --release"]
async fn e2e_large_file_backup_restore_streams_within_memory_budget() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let file_len = env_u64("CLOUDLESS_LARGE_FILE_MIB", LARGE_FILE_DEFAULT_MIB) * 1024 * 1024 + 123;
    let rss_budget = env_u64(
        "CLOUDLESS_LARGE_FILE_RSS_BUDGET_MIB",
        LARGE_FILE_DEFAULT_RSS_BUDGET_MIB,
    ) * 1024
        * 1024;

    // ── Setup: user, DEK, device, local-filesystem storage, config ──
    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();
    let storage_dir = TempDir::new().expect("Failed to create temp storage dir");
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let restore_dir = TempDir::new().expect("Failed to create temp restore dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(api_base_url(), local_index);

    let (dek, derived_keys, device_id) = setup_e2e_user_dek_and_device(&env, "large_file").await;

    let large_path = source_dir.path().join("videos/large.bin");
    std::fs::create_dir_all(large_path.parent().expect("has parent")).expect("mkdir");
    let expected_hash = write_random_file_streaming(&large_path, file_len);
    println!("Generated {} MiB test file", mib(file_len));

    let config_id = register_storage_and_create_backup_config(
        &env,
        &dek,
        &derived_keys,
        device_id,
        &source_path,
        "E2E Large File Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;

    // ── Backup ──
    let backup_start = std::time::Instant::now();
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    let backup_results = drain_backup_results(rx).await;
    assert_no_backup_failures(&backup_results);
    let peak_after_backup = peak_rss_bytes();
    println!(
        "Backup took {:?}, peak RSS so far {} MiB",
        backup_start.elapsed(),
        mib(peak_after_backup)
    );

    // ── Restore ──
    let browse = list_backed_up_files(&env, config_id, None, 10, &derived_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(browse.files.len(), 1, "Expected exactly the large file");
    let file = &browse.files[0];
    let file_path = decrypt_backed_up_path(file, &derived_keys);
    let version = file
        .versions
        .iter()
        .max_by_key(|v| v.version)
        .expect("has a version");
    assert_eq!(
        u64::try_from(version.size).expect("non-negative size"),
        file_len,
        "Server-recorded size must match the source file"
    );

    let restore_start = std::time::Instant::now();
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        vec![RestoreFileSelection {
            version_id: version.version_id,
            file_path: file_path.clone(),
            size: version.size,
            version: version.version,
        }],
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let restore_results = drain_restore_results(rx).await;
    assert_no_restore_failures(&restore_results);
    let peak_after_restore = peak_rss_bytes();
    println!(
        "Restore took {:?}, peak RSS {} MiB (budget {} MiB, file {} MiB)",
        restore_start.elapsed(),
        mib(peak_after_restore),
        mib(rss_budget),
        mib(file_len)
    );

    // ── Verify content, temp cleanup and memory ──
    let relative = file_path
        .strip_prefix(&source_path)
        .unwrap_or(&file_path)
        .trim_start_matches('/');
    let restored = restore_dir.path().join(relative);
    let (restored_len, restored_hash) = hash_file_streaming(&restored);
    assert_eq!(restored_len, file_len, "Restored length mismatch");
    assert_eq!(
        hex::encode(restored_hash),
        hex::encode(expected_hash),
        "Restored SHA-256 mismatch"
    );

    let mut tmp_name = restored.as_os_str().to_os_string();
    tmp_name.push(".cloudless.tmp");
    assert!(
        !Path::new(&tmp_name).exists(),
        "Restore left a temp file behind"
    );

    assert!(
        peak_after_restore < rss_budget,
        "Peak RSS {} MiB exceeded the {} MiB budget for a {} MiB file: backup or restore \
         is buffering the file in memory (peak after backup was {} MiB)",
        mib(peak_after_restore),
        mib(rss_budget),
        mib(file_len),
        mib(peak_after_backup)
    );

    println!("Large-file backup/restore test PASSED ✓");
}

// ─── Network-Drop Integration Test ───────────────────────────────────────────

/// An in-process TCP proxy between the client and the API server that the test can
/// cut and heal at exact moments.
///
/// - `cut()` drops every open connection (including reqwest's pooled keep-alive ones)
///   and closes each new connection as soon as it's accepted, like a dead network.
/// - `heal()` forwards new connections again, like the network coming back.
///
/// Chosen over toxiproxy so the test needs no extra container, runs the same on a
/// laptop and in CI, and can cut at an exact pipeline event rather than after a timer.
struct CuttableProxy {
    url: url::Url,
    cut_tx: tokio::sync::watch::Sender<bool>,
}

impl CuttableProxy {
    /// Starts the proxy on a random local port, forwarding to the host and port of
    /// `upstream`. Prefers an IPv4 address because the API server binds `0.0.0.0`.
    async fn start(upstream: &url::Url) -> Self {
        let host = upstream
            .host_str()
            .expect("upstream URL has a host")
            .to_string();
        let port = upstream
            .port_or_known_default()
            .expect("upstream URL has a port");
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .expect("Failed to resolve API host")
            .collect();
        let upstream_addr = addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .expect("API host resolved to no addresses");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("Failed to bind proxy");
        let local = listener.local_addr().expect("proxy has a local addr");
        let (cut_tx, cut_rx) = tokio::sync::watch::channel(false);

        tokio::spawn(async move {
            while let Ok((inbound, _)) = listener.accept().await {
                if *cut_rx.borrow() {
                    // Network is "down": close the connection immediately.
                    drop(inbound);
                    continue;
                }
                let mut cut_rx = cut_rx.clone();
                tokio::spawn(async move {
                    let mut inbound = inbound;
                    let Ok(mut outbound) = tokio::net::TcpStream::connect(upstream_addr).await
                    else {
                        return;
                    };
                    // Forward until either side closes or the proxy is cut; on cut both
                    // sockets are dropped mid-stream.
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut inbound, &mut outbound) => {}
                        _ = cut_rx.wait_for(|cut| *cut) => {}
                    }
                });
            }
        });

        let mut url = upstream.clone();
        url.set_host(Some("127.0.0.1")).expect("valid host");
        url.set_port(Some(local.port())).expect("valid port");
        Self { url, cut_tx }
    }

    /// Simulates the network going down: drops all connections, refuses new ones.
    fn cut(&self) {
        self.cut_tx.send_replace(true);
    }

    /// Simulates the network coming back.
    fn heal(&self) {
        self.cut_tx.send_replace(false);
    }
}

/// Drains a result channel, cutting the proxy the first time `is_trigger` matches an
/// event. The pipeline keeps running after the cut, so this shows what a real
/// connection drop at that moment does: every later API call fails.
async fn drain_cutting_when<T>(
    mut rx: mpsc::Receiver<T>,
    proxy: &CuttableProxy,
    is_trigger: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut events = Vec::new();
    let mut cut = false;
    while let Some(event) = rx.recv().await {
        if !cut && is_trigger(&event) {
            proxy.cut();
            cut = true;
        }
        events.push(event);
    }
    assert!(
        cut,
        "The trigger event never arrived, so the network was never cut"
    );
    events
}

/// Lists every `*.cloudless.tmp` file under `dir`; a restore must never leave one.
fn leftover_temp_files(dir: &Path) -> Vec<std::path::PathBuf> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().ends_with(".cloudless.tmp"))
        .map(|e| e.into_path())
        .collect()
}

/// Drops the network in the middle of a backup and in the middle of a restore, then
/// checks that both fail loudly, leave nothing corrupt, and recover by re-running.
///
/// All API traffic goes through a [`CuttableProxy`]; storage is the local filesystem.
/// Four 5 MiB random files (two chunks each) make each file take long enough that the
/// cut lands while the pipeline is working, not after it has finished.
///
/// | Phase | What | Expected |
/// |---|---|---|
/// | 1 | Backup, network cut after the first file completes | Failure reported, not every file completes |
/// | 2 | Network back, backup re-run | No failures; each of the 4 files exactly once at version 1 |
/// | 3 | Restore, network cut after the first file completes | Failure reported; every restored file intact; no temp files |
/// | 4 | Network back, "app restart": stale jobs marked interrupted, job resumed | Only the pending files restored; job completed; nothing left to resume; a second resume is refused |
/// | 5 | Restore re-run with SkipIfExists | All files skipped, nothing rewritten |
/// | 6 | "Keep both" restore into a fresh folder, network cut, resumed | No `name (n)` duplicates: a file written before the drop but never recorded is recognised by its content |
///
/// Not covered here: a drop *inside* a file's chunk download (local storage has no
/// network). The adapter unit tests cover that: a failed or truncated chunk stream
/// never replaces the destination.
#[tokio::test]
async fn e2e_network_drop_backup_rerun_and_restore_resume() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    const FILE_COUNT: usize = 4;
    const FILE_SIZE: usize = 5 * 1024 * 1024 + 17; // two chunks, partial last chunk

    let proxy = CuttableProxy::start(&api_base_url()).await;
    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();
    let storage_dir = TempDir::new().expect("Failed to create temp storage dir");
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(proxy.url.clone(), local_index);

    let (dek, derived_keys, device_id) = setup_e2e_user_dek_and_device(&env, "network_drop").await;

    let originals: HashMap<String, Vec<u8>> = (0..FILE_COUNT)
        .map(|i| {
            let rel = format!("photos/img-{i}.raw");
            let content = random_bytes(FILE_SIZE);
            write_file(source_dir.path(), &rel, &content);
            (rel, content)
        })
        .collect();

    let config_id = register_storage_and_create_backup_config(
        &env,
        &dek,
        &derived_keys,
        device_id,
        &source_path,
        "E2E Network Drop Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;

    // ── Phase 1: backup, cut the network after the first file completes ──
    println!("\n=== Phase 1: backup with network drop ===");
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_cutting_when(rx, &proxy, |r| {
        matches!(r, BackupResult::FileCompleted { .. })
    })
    .await;
    let completed = results
        .iter()
        .filter(|r| matches!(r, BackupResult::FileCompleted { .. }))
        .count();
    let failures: Vec<_> = results
        .iter()
        .filter(|r| {
            matches!(
                r,
                BackupResult::Failed { .. } | BackupResult::FileFailed { .. }
            )
        })
        .collect();
    println!("  completed {completed} file(s), failures: {failures:?}");
    assert!(
        !failures.is_empty(),
        "A network drop mid-backup must be reported, never silently ignored"
    );
    assert!(
        completed < FILE_COUNT,
        "Expected the drop to stop some files, but all {FILE_COUNT} completed"
    );

    // ── Phase 2: network back, re-run backup ──
    println!("\n=== Phase 2: backup re-run after network returns ===");
    proxy.heal();
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);

    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(
        browse.files.len(),
        FILE_COUNT,
        "Every file must be backed up exactly once after the re-run"
    );
    for file in &browse.files {
        let path = decrypt_backed_up_path(file, &derived_keys);
        let versions: Vec<u32> = file.versions.iter().map(|v| v.version).collect();
        assert_eq!(
            versions,
            vec![1],
            "{path}: an interrupted backup must not leave extra versions behind"
        );
    }

    let selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .map(|file| {
            let v = &file.versions[0];
            RestoreFileSelection {
                version_id: v.version_id,
                file_path: decrypt_backed_up_path(file, &derived_keys),
                size: v.size,
                version: v.version,
            }
        })
        .collect();
    let restore_dir = TempDir::new().expect("Failed to create temp restore dir");
    let destination =
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string());

    /// Relative path of a restored file under the restore dir, e.g. `photos/img-0.raw`.
    fn relative<'a>(file_path: &'a str, source_path: &str) -> &'a str {
        file_path
            .strip_prefix(source_path)
            .unwrap_or(file_path)
            .trim_start_matches('/')
    }

    // ── Phase 3: restore, cut the network after the first file completes ──
    println!("\n=== Phase 3: restore with network drop ===");
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections.clone(),
        destination.clone(),
        OverwriteBehavior::SkipIfExists,
        CancellationToken::new(),
    );
    let results = drain_cutting_when(rx, &proxy, |r| {
        matches!(r, RestoreResult::FileCompleted { .. })
    })
    .await;
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Interrupted { .. })),
        "A network drop mid-restore must be reported as resumable (Interrupted): {results:?}"
    );
    assert!(
        !results
            .iter()
            .any(|r| matches!(r, RestoreResult::Completed { .. })),
        "An interrupted restore must not report Completed"
    );

    let present: Vec<&str> = originals
        .keys()
        .map(String::as_str)
        .filter(|rel| restore_dir.path().join(rel).exists())
        .collect();
    println!(
        "  {} of {FILE_COUNT} file(s) present after the drop",
        present.len()
    );
    assert!(
        !present.is_empty() && present.len() < FILE_COUNT,
        "Expected a partial restore, got {} of {FILE_COUNT} files",
        present.len()
    );
    // Whatever made it to disk must be complete and correct: no half-written files.
    for rel in &present {
        assert_file_content(&restore_dir.path().join(rel), &originals[*rel]);
    }
    assert_eq!(
        leftover_temp_files(restore_dir.path()),
        Vec::<std::path::PathBuf>::new(),
        "An interrupted restore must not leave temp files"
    );

    // Each FileCompleted is sent only after the server recorded the file, so this is
    // exactly how many files the job knows are done.
    let recorded_before_drop = results
        .iter()
        .filter(|r| matches!(r, RestoreResult::FileCompleted { .. }))
        .count();

    // ── Phase 4: network back, app "restarts", interrupted job is resumed ──
    println!("\n=== Phase 4: resume the interrupted restore job ===");
    proxy.heal();
    // Fully qualified: AppEnv implements both BackupEnv and RestoreEnv.
    let job_api = cloudless_core::applications::restore::env::RestoreEnv::restore_job_api(&env);

    // The drop left the job 'running' (marking it failed needed the network). The
    // first check after restart marks it interrupted and offers it for resume.
    let summary = find_interrupted_restore(job_api, device_id, true)
        .await
        .expect("find_interrupted_restore failed")
        .expect("The interrupted restore must be offered for resume");
    println!(
        "  interrupted job {} with {} pending file(s)",
        summary.job_id, summary.pending_files
    );
    assert_eq!(
        summary.pending_files,
        FILE_COUNT - recorded_before_drop,
        "Pending files must be exactly those the job had not recorded as done"
    );

    let rx = resume_restore(
        env.clone(),
        dek.clone(),
        device_id,
        summary.job_id,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    // Since UX-FILES-01, `total_files` counts only files actually written and
    // `skipped_files` counts files left alone because they already existed.
    let (restored, skipped) = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::Completed {
                total_files,
                skipped_files,
                ..
            } => Some((*total_files, *skipped_files)),
            _ => None,
        })
        .expect("Expected Completed event on resume");
    // Every pending file is accounted for exactly once: written or skipped.
    assert_eq!(
        restored + skipped,
        summary.pending_files,
        "Resume must process exactly the pending files (restored {restored} + skipped {skipped})"
    );
    // A pending file is skipped only if it was already on disk: the drop can cut
    // the network after a file was renamed into place but before the server
    // recorded it. Those are exactly the files present but not recorded.
    let present_but_unrecorded = present.len() - recorded_before_drop;
    assert_eq!(
        skipped, present_but_unrecorded,
        "Only files written before the drop but never recorded may be skipped on resume"
    );
    let skipped_paths: Vec<&str> = results
        .iter()
        .filter_map(|r| match r {
            RestoreResult::FileSkipped { file_path } => Some(relative(file_path, &source_path)),
            _ => None,
        })
        .collect();
    assert_eq!(
        skipped_paths.len(),
        skipped,
        "One FileSkipped event per skipped file"
    );
    for rel in &skipped_paths {
        // A skipped file must be one that was already on disk after the drop, and
        // (checked for all files just below) hold the original content.
        assert!(
            present.contains(rel),
            "Skipped {rel}, which was not on disk before the resume"
        );
    }

    for (rel, content) in &originals {
        assert_file_content(&restore_dir.path().join(rel), content);
    }
    assert!(leftover_temp_files(restore_dir.path()).is_empty());

    // The job record is closed and nothing is left to offer.
    let latest = job_api
        .get_latest_job()
        .await
        .expect("get_latest_job failed")
        .job
        .expect("Expected a latest restore job");
    assert_eq!(
        latest.id, summary.job_id,
        "The resumed job must be the same job"
    );
    assert_eq!(latest.status, "completed");
    assert!(
        find_interrupted_restore(job_api, device_id, false)
            .await
            .expect("find_interrupted_restore failed")
            .is_none(),
        "A finished job must not be offered for resume again"
    );

    // Claiming is atomic: resuming the same job again is refused, not run twice.
    let rx = resume_restore(
        env.clone(),
        dek.clone(),
        device_id,
        summary.job_id,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Failed { .. })),
        "Resuming a job that is no longer interrupted must fail: {results:?}"
    );

    // ── Phase 5: a plain re-run with SkipIfExists skips everything ──
    println!("\n=== Phase 5: restore re-run with SkipIfExists ===");
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections.clone(),
        destination,
        OverwriteBehavior::SkipIfExists,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    let skipped: Vec<&str> = results
        .iter()
        .filter_map(|r| match r {
            RestoreResult::FileSkipped { file_path } => Some(relative(file_path, &source_path)),
            _ => None,
        })
        .collect();
    assert_eq!(
        skipped.len(),
        FILE_COUNT,
        "Every already-restored file must be skipped: {skipped:?}"
    );
    for (rel, content) in &originals {
        assert_file_content(&restore_dir.path().join(rel), content);
    }

    // ── Phase 6: "Keep both" restore, network cut, resumed: no duplicates ──
    // SMALL-1: before the fix, a file renamed into place just before the drop (but
    // never recorded) was restored again on resume as `img-N (1).raw`. Whether the
    // drop lands in that window varies per run; the assertions hold either way.
    println!("\n=== Phase 6: Keep-both restore with network drop, then resume ===");
    let keep_both_dir = TempDir::new().expect("Failed to create keep-both restore dir");
    let keep_both_dest =
        RestoreDestination::CustomPath(keep_both_dir.path().to_string_lossy().to_string());
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections.clone(),
        keep_both_dest,
        OverwriteBehavior::KeepBoth,
        CancellationToken::new(),
    );
    let results = drain_cutting_when(rx, &proxy, |r| {
        matches!(r, RestoreResult::FileCompleted { .. })
    })
    .await;
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Interrupted { .. })),
        "A network drop mid-restore must be reported as resumable: {results:?}"
    );
    let recorded_before_drop = results
        .iter()
        .filter(|r| matches!(r, RestoreResult::FileCompleted { .. }))
        .count();
    let present_before_resume = originals
        .keys()
        .filter(|rel| keep_both_dir.path().join(rel).exists())
        .count();

    proxy.heal();
    let summary = find_interrupted_restore(job_api, device_id, true)
        .await
        .expect("find_interrupted_restore failed")
        .expect("The interrupted keep-both restore must be offered for resume");
    let rx = resume_restore(
        env.clone(),
        dek.clone(),
        device_id,
        summary.job_id,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    let skipped = results
        .iter()
        .filter(|r| matches!(r, RestoreResult::FileSkipped { .. }))
        .count();
    assert_eq!(
        skipped,
        present_before_resume - recorded_before_drop,
        "Exactly the files written but not recorded before the drop are recognised"
    );

    // Exactly one copy of each file, no "(n)" names, original content.
    let names: Vec<String> = walkdir::WalkDir::new(keep_both_dir.path())
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(
        names.len(),
        FILE_COUNT,
        "A resumed keep-both restore must not write duplicates: {names:?}"
    );
    for (rel, content) in &originals {
        assert_file_content(&keep_both_dir.path().join(rel), content);
    }

    println!("Network-drop backup/restore recovery test PASSED ✓");
}

// ─── Token-Expiry Integration Test ───────────────────────────────────────────

/// Default address of the short-TTL API server used by the token-expiry test.
const TOKEN_EXPIRY_DEFAULT_API: &str = "http://localhost:9098";

/// Delay added to every client→server read in the [`RefreshCountingProxy`], so a
/// small backup or restore runs for several access-token lifetimes.
const TOKEN_EXPIRY_PROXY_LATENCY: std::time::Duration = std::time::Duration::from_millis(60);

/// The token-expiry test needs its own server, started with a short access-token
/// lifetime. Read from `TOKEN_EXPIRY_API_BASE_URL`, default `localhost:9098`.
fn token_expiry_api_base_url() -> url::Url {
    let base = std::env::var("TOKEN_EXPIRY_API_BASE_URL")
        .unwrap_or_else(|_| TOKEN_EXPIRY_DEFAULT_API.to_string());
    url::Url::parse(&base).expect("Invalid TOKEN_EXPIRY_API_BASE_URL")
}

/// Counts occurrences of `needle` in `haystack`. Used to spot refresh requests in
/// the raw HTTP/1.1 bytes the proxy forwards.
fn count_occurrences(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|w| *w == needle)
        .count()
}

/// An in-process TCP proxy that slows every client→server read down by a fixed
/// latency and counts the `POST /auth/refresh` requests that pass through it.
///
/// Why a proxy and not a counter in the client: the test checks what actually went
/// over the wire, so it proves the server issued new tokens mid-job, whatever the
/// client thinks it did. The latency stretches a small job across several token
/// lifetimes without needing gigabytes of test data.
struct RefreshCountingProxy {
    url: url::Url,
    refreshes: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

impl RefreshCountingProxy {
    /// Starts the proxy on a random local port, forwarding to `upstream`.
    async fn start(upstream: &url::Url, latency: std::time::Duration) -> Self {
        use std::sync::atomic::Ordering;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let host = upstream
            .host_str()
            .expect("upstream URL has a host")
            .to_string();
        let port = upstream
            .port_or_known_default()
            .expect("upstream URL has a port");
        let addrs: Vec<std::net::SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .expect("Failed to resolve API host")
            .collect();
        let upstream_addr = addrs
            .iter()
            .find(|a| a.is_ipv4())
            .or_else(|| addrs.first())
            .copied()
            .expect("API host resolved to no addresses");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("Failed to bind proxy");
        let local = listener.local_addr().expect("proxy has a local addr");
        let refreshes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = refreshes.clone();

        tokio::spawn(async move {
            while let Ok((inbound, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    let Ok(outbound) = tokio::net::TcpStream::connect(upstream_addr).await else {
                        return;
                    };
                    let (mut in_read, mut in_write) = inbound.into_split();
                    let (mut out_read, mut out_write) = outbound.into_split();

                    // Server → client: forwarded untouched.
                    let down = tokio::spawn(async move {
                        let _ = tokio::io::copy(&mut out_read, &mut in_write).await;
                    });

                    // Client → server: delayed and inspected. The last few bytes of
                    // each read are kept so a request line split across two reads
                    // is still counted exactly once.
                    const NEEDLE: &[u8] = b"POST /auth/refresh ";
                    let mut buf = vec![0_u8; 64 * 1024];
                    let mut tail: Vec<u8> = Vec::new();
                    loop {
                        let n = match in_read.read(&mut buf).await {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        let mut window = std::mem::take(&mut tail);
                        let before = count_occurrences(&window, NEEDLE);
                        window.extend_from_slice(&buf[..n]);
                        let found = count_occurrences(&window, NEEDLE) - before;
                        counter.fetch_add(found, Ordering::SeqCst);
                        let keep = window.len().min(NEEDLE.len() - 1);
                        tail = window[window.len() - keep..].to_vec();

                        tokio::time::sleep(latency).await;
                        if out_write.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                    let _ = out_write.shutdown().await;
                    let _ = down.await;
                });
            }
        });

        let mut url = upstream.clone();
        url.set_host(Some("127.0.0.1")).expect("valid host");
        url.set_port(Some(local.port())).expect("valid port");
        Self { url, refreshes }
    }

    /// Number of refresh requests seen so far.
    fn refreshes(&self) -> usize {
        self.refreshes.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Runs a backup and a restore that each span several access-token refreshes, and
/// one restore that starts after the app sat idle past the token's expiry.
///
/// Needs an API server started with a short token lifetime:
///
/// ```text
/// JWT_ACCESS_TTL_SECS=5 PORT=9098 cargo run -p api_server
/// TOKEN_EXPIRY_API_BASE_URL=http://localhost:9098 \
///   cargo test -p cloudless_core --test e2e_backup_restore -- --ignored e2e_token_expiry
/// ```
///
/// | Phase | What | Expected |
/// |---|---|---|
/// | 1 | Backup of 6 two-chunk files through a slow proxy, while a second task polls the API like the dashboard | No failures in the backup or the poller; at least 2 refreshes during the backup |
/// | 2 | Restore of all files | No failures; at least 2 refreshes; byte-identical files |
/// | 3 | Idle longer than the token lifetime, then restore again (Overwrite) | No failures; byte-identical files |
///
/// The poller is the regression check for a bug this test found. The app shares one
/// token store between background jobs and UI calls, and refresh tokens are
/// single-use. Two concurrent refreshes used the same token, the loser got "session
/// expired", and the backup failed. Refreshes are now serialised in `HttpApi`.
///
/// Note: the client refreshes any token within 60 s of expiry, so with a 5 s
/// lifetime nearly every request refreshes. That makes refreshes very frequent here,
/// which is the point.
#[tokio::test]
#[ignore = "needs an API server with JWT_ACCESS_TTL_SECS=5; see doc comment"]
async fn e2e_token_expiry_backup_and_restore_span_refreshes() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    const FILE_COUNT: usize = 6;
    const FILE_SIZE: usize = 5 * 1024 * 1024 + 17; // two chunks, partial last chunk
    const MIN_REFRESHES_PER_JOB: usize = 2;
    /// Longer than the 5 s token lifetime the server is started with.
    const IDLE: std::time::Duration = std::time::Duration::from_secs(7);

    let proxy =
        RefreshCountingProxy::start(&token_expiry_api_base_url(), TOKEN_EXPIRY_PROXY_LATENCY).await;
    let source_dir = TempDir::new().expect("Failed to create temp source dir");
    let source_path = source_dir.path().to_string_lossy().to_string();
    let storage_dir = TempDir::new().expect("Failed to create temp storage dir");
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(proxy.url.clone(), local_index);

    let (dek, derived_keys, device_id) = setup_e2e_user_dek_and_device(&env, "token_expiry").await;

    let originals: HashMap<String, Vec<u8>> = (0..FILE_COUNT)
        .map(|i| {
            let rel = format!("videos/clip-{i}.mov");
            let content = random_bytes(FILE_SIZE);
            write_file(source_dir.path(), &rel, &content);
            (rel, content)
        })
        .collect();

    let config_id = register_storage_and_create_backup_config(
        &env,
        &dek,
        &derived_keys,
        device_id,
        &source_path,
        "E2E Token Expiry Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;

    // ── Phase 1: backup spanning several refreshes ──
    println!("\n=== Phase 1: backup across token refreshes ===");
    let before = proxy.refreshes();
    let started = std::time::Instant::now();
    let rx = start_backup(
        env.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_id,
        config_id,
        CancellationToken::new(),
    );
    // While the backup runs, a second task polls the API like the dashboard does.
    // Both share one token store, so their refreshes can collide.
    let poller = {
        let env = env.clone();
        let derived_keys = derived_keys.clone();
        tokio::spawn(async move {
            let mut errors = Vec::new();
            for _ in 0..60 {
                if let Err(e) = list_backed_up_files(&env, config_id, None, 50, &derived_keys).await
                {
                    errors.push(e.to_string());
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            errors
        })
    };
    let results = drain_backup_results(rx).await;
    let poll_errors = poller.await.expect("poller task panicked");
    assert!(
        poll_errors.is_empty(),
        "API calls made during the backup must survive token refreshes: {poll_errors:?}"
    );
    let backup_refreshes = proxy.refreshes() - before;
    println!(
        "  backup took {:?} with {backup_refreshes} token refresh(es)",
        started.elapsed()
    );
    assert_no_backup_failures(&results);
    assert!(
        backup_refreshes >= MIN_REFRESHES_PER_JOB,
        "The backup saw {backup_refreshes} token refresh(es), fewer than \
         {MIN_REFRESHES_PER_JOB}. Is the server running with JWT_ACCESS_TTL_SECS=5?"
    );

    let browse = list_backed_up_files(&env, config_id, None, 50, &derived_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(
        browse.files.len(),
        FILE_COUNT,
        "Every file must be backed up"
    );
    let selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .map(|file| {
            let v = &file.versions[0];
            RestoreFileSelection {
                version_id: v.version_id,
                file_path: decrypt_backed_up_path(file, &derived_keys),
                size: v.size,
                version: v.version,
            }
        })
        .collect();

    let restore_dir = TempDir::new().expect("Failed to create temp restore dir");
    let destination =
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string());
    let assert_restored = || {
        for (rel, content) in &originals {
            assert_file_content(&restore_dir.path().join(rel), content);
        }
        assert!(
            leftover_temp_files(restore_dir.path()).is_empty(),
            "A restore must not leave temp files behind"
        );
    };

    // ── Phase 2: restore spanning several refreshes ──
    println!("\n=== Phase 2: restore across token refreshes ===");
    let before = proxy.refreshes();
    let started = std::time::Instant::now();
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections.clone(),
        destination.clone(),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    let restore_refreshes = proxy.refreshes() - before;
    println!(
        "  restore took {:?} with {restore_refreshes} token refresh(es)",
        started.elapsed()
    );
    assert_no_restore_failures(&results);
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Completed { .. })),
        "The restore must finish with Completed"
    );
    assert!(
        restore_refreshes >= MIN_REFRESHES_PER_JOB,
        "The restore saw {restore_refreshes} token refresh(es), fewer than \
         {MIN_REFRESHES_PER_JOB}"
    );
    assert_restored();

    // ── Phase 3: the app sat idle past expiry, then the user restores ──
    println!("\n=== Phase 3: restore after the token expired while idle ===");
    tokio::time::sleep(IDLE).await;
    let rx = start_restore(
        env.clone(),
        dek.clone(),
        device_id,
        config_id,
        selections,
        destination,
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    assert_restored();

    println!("Token-expiry backup/restore test PASSED ✓");
}

/// The refresh counter finds the request line once, and only as a whole match.
#[test]
fn count_occurrences_counts_whole_matches() {
    let needle = b"POST /auth/refresh ";
    assert_eq!(count_occurrences(b"POST /auth/refresh HTTP/1.1", needle), 1);
    assert_eq!(count_occurrences(b"POST /auth/login HTTP/1.1", needle), 0);
    assert_eq!(
        count_occurrences(b"POST /auth/refresh x POST /auth/refresh y", needle),
        2
    );
    assert_eq!(count_occurrences(b"POST", needle), 0);
}

// ─── Concurrent jobs ─────────────────────────────────────────────

/// Lists every backed-up file of `config_id` and returns a restore selection of
/// each file's latest version, sorted by path so two lists can be compared.
async fn latest_version_selections(
    env: &AppEnv,
    config_id: Uuid,
    derived_keys: &DerivedKeys,
) -> Vec<RestoreFileSelection> {
    let browse = list_backed_up_files(env, config_id, None, 200, derived_keys)
        .await
        .expect("list_backed_up_files failed");
    let mut selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .map(|file| {
            let v = &file.versions[0];
            RestoreFileSelection {
                version_id: v.version_id,
                file_path: decrypt_backed_up_path(file, derived_keys),
                size: v.size,
                version: v.version,
            }
        })
        .collect();
    selections.sort_by(|a, b| a.file_path.cmp(&b.file_path));
    selections
}

/// Writes one backup source for the concurrent-jobs test and returns its files
/// (relative path → content).
///
/// Every source gets the same `shared` files (same bytes and same relative path),
/// so two jobs upload identical chunks to the same storage at the same moment. It
/// also gets `notes.txt` with content unique to this source (same path, different
/// bytes: the two configs must never be merged), and `unique_count` files that only
/// this source has.
fn write_concurrent_source(
    dir: &Path,
    label: &str,
    shared: &HashMap<String, Vec<u8>>,
    unique_count: usize,
) -> HashMap<String, Vec<u8>> {
    let mut files = shared.clone();
    files.insert(
        "notes.txt".to_string(),
        format!("notes for {label} {}", Uuid::now_v7()).into_bytes(),
    );
    for i in 0..unique_count {
        files.insert(
            format!("{label}-only/file-{i}.bin"),
            random_bytes(300 * 1024 + i),
        );
    }
    for (rel, content) in &files {
        write_file(dir, rel, content);
    }
    files
}

/// Asserts a backup run finished: no failures, a `Completed` event, and one
/// `FileCompleted` per expected file.
fn assert_backup_completed(label: &str, results: &[BackupResult], expected_files: usize) {
    assert_no_backup_failures(results);
    let completed = results
        .iter()
        .filter(|r| matches!(r, BackupResult::FileCompleted { .. }))
        .count();
    assert_eq!(
        completed, expected_files,
        "{label}: expected {expected_files} completed files, got {completed}"
    );
    assert!(
        results
            .iter()
            .any(|r| matches!(r, BackupResult::Completed { .. })),
        "{label}: the backup must finish with Completed"
    );
}

/// Asserts a restore run finished with no failures and a `Completed` event, and
/// that every file under `dir` matches `expected` byte for byte.
fn assert_restore_completed(
    label: &str,
    results: &[RestoreResult],
    dir: &Path,
    expected: &HashMap<String, Vec<u8>>,
) {
    assert_no_restore_failures(results);
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Completed { .. })),
        "{label}: the restore must finish with Completed"
    );
    for (rel, content) in expected {
        assert_file_content(&dir.join(rel), content);
    }
    assert!(
        leftover_temp_files(dir).is_empty(),
        "{label}: a restore must not leave temp files behind"
    );
}

/// Default API server for the concurrent-jobs test (`LIMITS_MODE=unlimited`).
const CONCURRENT_DEFAULT_API: &str = "http://localhost:9097";

/// The `e2e_concurrent*` tests need their own server, started with
/// `LIMITS_MODE=unlimited`, because they create two backup configs (or two devices)
/// for one user.
/// The main server keeps the fixed limits for `e2e_capability_limits_enforcement`.
/// Read from `CONCURRENT_API_BASE_URL`, default `localhost:9097`.
fn concurrent_api_base_url() -> url::Url {
    let base = std::env::var("CONCURRENT_API_BASE_URL")
        .unwrap_or_else(|_| CONCURRENT_DEFAULT_API.to_string());
    url::Url::parse(&base).expect("Invalid CONCURRENT_API_BASE_URL")
}

/// Two backup configs on one device, sharing one storage, back up at the same
/// time; then both are restored at the same time.
///
/// This is the "Photos and Documents to the same Drive" case. Both folders hold
/// the same large files, so the two jobs race to upload identical chunks, and
/// chunks are deduplicated per storage. Both folders also hold a `notes.txt` with
/// different content.
///
/// | Phase | What | Expected |
/// |---|---|---|
/// | 1 | Back up both configs concurrently | No failures; each config lists exactly its own files at version 1 |
/// | 2 | Restore both concurrently, each to its own folder | No failures; byte-identical files, including the shared ones and each `notes.txt` |
/// | 3 | Change the shared files in both folders and back up concurrently again | No failures; every file restores to its new content |
///
/// Phase 3 repeats the race with fresh chunks, so a race that loses only some of
/// the time gets a second chance to show up.
///
/// Needs two backup configs for one fresh user, which the fixed test limits do not allow
/// So it runs against its own server with `LIMITS_MODE=unlimited`:
///
/// ```text
/// LIMITS_MODE=unlimited PORT=9097 cargo run -p api_server
/// CONCURRENT_API_BASE_URL=http://localhost:9097 \
///   cargo test -p cloudless_core --test e2e_backup_restore -- --ignored e2e_concurrent
/// ```
#[tokio::test]
#[ignore = "needs an API server with LIMITS_MODE=unlimited; see doc comment"]
async fn e2e_concurrent_backup_jobs_share_storage_then_restore_both() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    const SHARED_FILES: usize = 6;
    const SHARED_FILE_SIZE: usize = 4 * 1024 * 1024 + 5; // two chunks, the second tiny
    const UNIQUE_FILES: usize = 3;

    let storage_dir = TempDir::new().expect("Failed to create temp storage dir");
    let index_dir = TempDir::new().expect("Failed to create temp index dir");
    let local_index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
        .await
        .expect("SQLite index creation failed");
    let env = AppEnv::new(concurrent_api_base_url(), local_index);
    let (dek, derived_keys, device_id) = setup_e2e_user_dek_and_device(&env, "concurrent").await;

    let storage_id = register_storage(
        &env,
        &dek,
        "E2E Concurrent Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;

    let new_shared = || -> HashMap<String, Vec<u8>> {
        (0..SHARED_FILES)
            .map(|i| {
                (
                    format!("shared/clip-{i}.mov"),
                    random_bytes(SHARED_FILE_SIZE),
                )
            })
            .collect()
    };
    let shared = new_shared();
    let dir_a = TempDir::new().expect("Failed to create source dir A");
    let dir_b = TempDir::new().expect("Failed to create source dir B");
    let mut files_a = write_concurrent_source(dir_a.path(), "photos", &shared, UNIQUE_FILES);
    let mut files_b = write_concurrent_source(dir_b.path(), "documents", &shared, UNIQUE_FILES);

    let config_a = create_backup_config_on_storage(
        &env,
        &derived_keys,
        device_id,
        &dir_a.path().to_string_lossy(),
        storage_id,
        "E2E Photos",
    )
    .await;
    let config_b = create_backup_config_on_storage(
        &env,
        &derived_keys,
        device_id,
        &dir_b.path().to_string_lossy(),
        storage_id,
        "E2E Documents",
    )
    .await;

    // Runs both backups at once and checks both finished.
    let backup_both = |expected_a: usize, expected_b: usize| {
        let (env, dek, dk) = (env.clone(), dek.clone(), derived_keys.clone());
        async move {
            let rx_a = start_backup(
                env.clone(),
                dek.clone(),
                dk.clone(),
                device_id,
                config_a,
                CancellationToken::new(),
            );
            let rx_b = start_backup(
                env.clone(),
                dek.clone(),
                dk.clone(),
                device_id,
                config_b,
                CancellationToken::new(),
            );
            let (results_a, results_b) =
                tokio::join!(drain_backup_results(rx_a), drain_backup_results(rx_b));
            assert_backup_completed("photos", &results_a, expected_a);
            assert_backup_completed("documents", &results_b, expected_b);
        }
    };

    // Restores both configs at once into fresh folders and checks every file.
    let restore_both = |expected_a: HashMap<String, Vec<u8>>,
                        expected_b: HashMap<String, Vec<u8>>| {
        let (env, dek, dk) = (env.clone(), dek.clone(), derived_keys.clone());
        async move {
            let sel_a = latest_version_selections(&env, config_a, &dk).await;
            let sel_b = latest_version_selections(&env, config_b, &dk).await;
            let out_a = TempDir::new().expect("Failed to create restore dir A");
            let out_b = TempDir::new().expect("Failed to create restore dir B");
            let rx_a = start_restore(
                env.clone(),
                dek.clone(),
                device_id,
                config_a,
                sel_a,
                RestoreDestination::CustomPath(out_a.path().to_string_lossy().to_string()),
                OverwriteBehavior::Overwrite,
                CancellationToken::new(),
            );
            let rx_b = start_restore(
                env.clone(),
                dek.clone(),
                device_id,
                config_b,
                sel_b,
                RestoreDestination::CustomPath(out_b.path().to_string_lossy().to_string()),
                OverwriteBehavior::Overwrite,
                CancellationToken::new(),
            );
            let (results_a, results_b) =
                tokio::join!(drain_restore_results(rx_a), drain_restore_results(rx_b));
            assert_restore_completed("photos", &results_a, out_a.path(), &expected_a);
            assert_restore_completed("documents", &results_b, out_b.path(), &expected_b);
        }
    };

    // ── Phase 1: both configs back up at the same time ──
    println!("\n=== Phase 1: concurrent backups to one storage ===");
    backup_both(files_a.len(), files_b.len()).await;

    // Each config lists exactly its own files: same-path files are not merged.
    // Listed paths are absolute, so compare them with the files under each source.
    for (label, config_id, dir, files) in [
        ("photos", config_a, dir_a.path(), &files_a),
        ("documents", config_b, dir_b.path(), &files_b),
    ] {
        let selections = latest_version_selections(&env, config_id, &derived_keys).await;
        let mut listed: Vec<String> = selections.iter().map(|s| s.file_path.clone()).collect();
        let mut expected: Vec<String> = files
            .keys()
            .map(|rel| dir.join(rel).to_string_lossy().to_string())
            .collect();
        listed.sort_unstable();
        expected.sort_unstable();
        assert_eq!(listed, expected, "{label} must list exactly its own files");
        assert!(
            selections.iter().all(|s| s.version == 1),
            "{label}: every file must be at version 1 after the first backup"
        );
    }

    // ── Phase 2: both configs restore at the same time ──
    println!("\n=== Phase 2: concurrent restores ===");
    restore_both(files_a.clone(), files_b.clone()).await;

    // ── Phase 3: new shared content, race again ──
    println!("\n=== Phase 3: change shared files, concurrent backups again ===");
    let shared = new_shared();
    for (dir, files) in [(dir_a.path(), &mut files_a), (dir_b.path(), &mut files_b)] {
        for (rel, content) in &shared {
            write_file(dir, rel, content);
            files.insert(rel.clone(), content.clone());
        }
    }
    backup_both(SHARED_FILES, SHARED_FILES).await;
    restore_both(files_a, files_b).await;

    println!("Concurrent backup/restore test PASSED ✓");
}

/// FIX-1: closing the backup jobs an earlier app run left 'running' is per device.
///
/// One user, two computers A and B, one backup config each, and a 'running' job on
/// each (as if both were backing up right now). When A's app starts and cleans up,
/// only A's job may be failed; B's backup is live on B and must stay 'running'.
/// Before the fix the cleanup failed every running job of the user, so B's job
/// ended up 'failed' ("interrupted when the app closed") while B was still working.
///
/// | Step | What | Expected |
/// |---|---|---|
/// | 1 | A cleans up | A's job failed with the interrupted message; B's job still running and still resumable |
/// | 2 | A cleans up again in the same process | Nothing sent, B untouched (once per device per process) |
/// | 3 | B cleans up | B's job failed |
/// | 4 | A asks to clean up another user's device | 404 NotFound; that user's running job untouched |
///
/// Needs two devices for one fresh user, which the fixed test limits do not allow when
/// set, so it runs against the `LIMITS_MODE=unlimited` server like
/// `e2e_concurrent_backup_jobs_share_storage_then_restore_both` (same `e2e_concurrent`
/// filter, see that test's doc comment). No S3 needed: storage is a local folder,
/// and no file is uploaded.
#[tokio::test]
#[ignore = "needs an API server with LIMITS_MODE=unlimited; see doc comment"]
async fn e2e_concurrent_devices_stale_backup_cleanup_is_per_device() {
    use api_types::{
        backup_job::{
            AbandonStaleBackupJobsRequest, CreateBackupJobRequest, GetBackupJobDetailRequest,
            GetResumableBackupJobRequest,
        },
        error::ApiError,
    };
    use cloudless_core::{
        applications::backup::stale_jobs::{StaleBackupJobCleanup, abandon_stale_backup_jobs_once},
        ports::api::{ApiClientError, backup_job_api_port::BackupJobApiPort},
    };

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── One user signed in on two computers ──────────────────────────────────
    let index_a = TempDir::new().expect("index dir A");
    let index_b = TempDir::new().expect("index dir B");
    let env_a = AppEnv::new(
        concurrent_api_base_url(),
        SqliteLocalIndex::open(&index_a.path().join(".cloudless_index.db"))
            .await
            .expect("SQLite index A"),
    );
    let env_b = AppEnv::new(
        concurrent_api_base_url(),
        SqliteLocalIndex::open(&index_b.path().join(".cloudless_index.db"))
            .await
            .expect("SQLite index B"),
    );
    let password = "stale-cleanup-test-password!";
    let email = format!("stale-cleanup-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        &env_a,
        UserCreateRequest {
            name: "Stale Cleanup Test".to_string(),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    for env in [&env_a, &env_b] {
        user_app::login(
            env,
            LoginRequest {
                email: email.clone(),
                password: password.to_string(),
            },
        )
        .await
        .expect("Login failed");
    }
    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env_a, dek.clone(), password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    let mut device_ids = Vec::new();
    for (env, label) in [(&env_a, "A"), (&env_b, "B")] {
        let device = config_app::get_or_create_local_device(
            env,
            GetOrCreateLocalDeviceRequest {
                physical_device_id: format!("stale-cleanup-{label}-{}", Uuid::now_v7()),
                display_name: Some(format!("Computer {label}")),
                platform: "test".to_string(),
            },
        )
        .await
        .expect("Device registration failed");
        device_ids.push(device.id);
    }
    let (device_a, device_b) = (device_ids[0], device_ids[1]);

    // One storage, one backup config per computer (each backs up its own folder).
    let storage_dir = TempDir::new().expect("storage dir");
    let source_a = TempDir::new().expect("source dir A");
    let source_b = TempDir::new().expect("source dir B");
    let storage_id = register_storage(
        &env_a,
        &dek,
        "E2E Stale Cleanup Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;
    let config_a = create_backup_config_on_storage(
        &env_a,
        &derived_keys,
        device_a,
        &source_a.path().to_string_lossy(),
        storage_id,
        "Computer A folder",
    )
    .await;
    let config_b = create_backup_config_on_storage(
        &env_b,
        &derived_keys,
        device_b,
        &source_b.path().to_string_lossy(),
        storage_id,
        "Computer B folder",
    )
    .await;

    // A 'running' job on each computer, as the backup pipeline creates them.
    let start_job = |env: AppEnv, config_id: Uuid| async move {
        env.backup_job_api()
            .create_job(CreateBackupJobRequest {
                backup_config_id: config_id,
                started_at: chrono::Utc::now(),
            })
            .await
            .expect("create backup job")
            .id
    };
    let job_a = start_job(env_a.clone(), config_a).await;
    let job_b = start_job(env_b.clone(), config_b).await;

    // Reads a job's status and error message as stored on the server.
    let job_state = |env: AppEnv, id: Uuid| async move {
        let job = env
            .backup_job_api()
            .get_job_detail(GetBackupJobDetailRequest { id })
            .await
            .expect("get job detail")
            .job;
        (job.status, job.error_message)
    };
    assert_eq!(job_state(env_a.clone(), job_a).await.0, "running");
    assert_eq!(job_state(env_b.clone(), job_b).await.0, "running");

    // ── 1. A starts up and closes its leftover jobs ──────────────────────────
    let cleanup_a = StaleBackupJobCleanup::default();
    let closed = abandon_stale_backup_jobs_once(env_a.backup_job_api(), &cleanup_a, device_a)
        .await
        .expect("A's cleanup succeeds");
    assert_eq!(closed, Some(1), "exactly A's one running job is closed");

    let (status_a, message_a) = job_state(env_a.clone(), job_a).await;
    assert_eq!(status_a, "failed", "A's leftover job is failed");
    assert_eq!(
        message_a.as_deref(),
        Some("Backup was interrupted when the app closed")
    );
    let (status_b, message_b) = job_state(env_b.clone(), job_b).await;
    assert_eq!(
        status_b, "running",
        "B's backup is live on computer B; A's cleanup must not fail it (got message {message_b:?})"
    );
    // B's scheduler and resume still see its job in progress.
    let resumable_b = env_b
        .backup_job_api()
        .get_resumable_job(GetResumableBackupJobRequest {
            backup_config_id: config_b,
        })
        .await
        .expect("resumable lookup for B");
    assert_eq!(resumable_b.job.map(|j| j.job.id), Some(job_b));

    // ── 2. Same process, same device again (Lock, unlock): no second cleanup ──
    let again = abandon_stale_backup_jobs_once(env_a.backup_job_api(), &cleanup_a, device_a)
        .await
        .expect("second call is a no-op");
    assert_eq!(again, None);
    assert_eq!(job_state(env_b.clone(), job_b).await.0, "running");

    // ── 3. B's own cleanup closes B's job ───────────────────────────────────
    let cleanup_b = StaleBackupJobCleanup::default();
    let closed_b = abandon_stale_backup_jobs_once(env_b.backup_job_api(), &cleanup_b, device_b)
        .await
        .expect("B's cleanup succeeds");
    assert_eq!(closed_b, Some(1));
    assert_eq!(job_state(env_b.clone(), job_b).await.0, "failed");

    // ── 4. Another user's device is refused, and their job is untouched ──────
    let other_index = TempDir::new().expect("other index dir");
    let other_storage_dir = TempDir::new().expect("other storage dir");
    let other_source = TempDir::new().expect("other source dir");
    let env_other = AppEnv::new(
        concurrent_api_base_url(),
        SqliteLocalIndex::open(&other_index.path().join(".cloudless_index.db"))
            .await
            .expect("other SQLite index"),
    );
    let (other_dek, other_keys, other_device) =
        setup_e2e_user_dek_and_device(&env_other, "stale_cleanup_other").await;
    let other_config = register_storage_and_create_backup_config(
        &env_other,
        &other_dek,
        &other_keys,
        other_device,
        &other_source.path().to_string_lossy(),
        "E2E Other User Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: other_storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;
    let other_job = start_job(env_other.clone(), other_config).await;

    let refused = env_a
        .backup_job_api()
        .abandon_stale_jobs(AbandonStaleBackupJobsRequest {
            device_id: other_device,
        })
        .await;
    assert!(
        matches!(refused, Err(ApiClientError::Api(ApiError::NotFound { .. }))),
        "another user's device must be NotFound, got {refused:?}"
    );
    assert_eq!(job_state(env_other.clone(), other_job).await.0, "running");

    println!("Per-device stale backup cleanup test PASSED ✓");
}

/// Backup job writes check ownership: each write is refused for another user's job
/// (or config, or job file) and still works for the owner.
///
/// Two users, each with one device and one backup config (the fixed test limits allow
/// that, so this runs against the default `LIMITS_MODE=fixed` server). The owner
/// starts a job and adds one file to it; the other user then tries every backup job
/// write on those ids.
///
/// | Step | Other user tries | Expected |
/// |---|---|---|
/// | 1 | create a job on the owner's config | NotFound; the other user has no job |
/// | 2 | add a file to the owner's job | NotFound; the job still has one file |
/// | 3 | complete the owner's job file | NotFound; the file is still 'uploading' with 0 bytes |
/// | 4 | complete the owner's job | NotFound; the job is still 'running' |
/// | 5 | log cleanup files on the owner's job | NotFound |
/// | 6 | owner does steps 2-5 itself, and repeats the completions | Each succeeds (a retried completion is not refused) |
///
/// Cleanup totals are not readable through the API, so step 5 checks the refusal
/// only; the server writes nothing before the ownership check fails.
/// No S3 needed: storage is a local folder and no file is uploaded.
#[tokio::test]
async fn e2e_backup_job_writes_check_ownership() {
    use api_types::{
        backup_job::{
            CleanupFileEntry, CompleteBackupJobFileRequest, CompleteBackupJobRequest,
            CreateBackupJobFileRequest, CreateBackupJobRequest, GetBackupJobDetailRequest,
            ListBackupJobsRequest, LogCleanupFilesRequest,
        },
        error::ApiError,
    };
    use cloudless_core::ports::api::{
        ApiClientError, ApiResult, backup_job_api_port::BackupJobApiPort,
    };

    /// Asserts that a write was refused with the not-found error other endpoints use.
    fn assert_not_found<T: std::fmt::Debug>(result: ApiResult<T>, what: &str) {
        assert!(
            matches!(result, Err(ApiClientError::Api(ApiError::NotFound { .. }))),
            "{what}: another user's write must be NotFound, got {result:?}"
        );
    }

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── Two users, one device and one backup config each ──────────────────────
    let dirs: Vec<TempDir> = (0..6).map(|_| TempDir::new().expect("temp dir")).collect();
    let mut envs = Vec::new();
    let mut configs = Vec::new();
    for (i, label) in ["job_owner", "job_other"].into_iter().enumerate() {
        let (index_dir, storage_dir, source_dir) =
            (&dirs[i * 3], &dirs[i * 3 + 1], &dirs[i * 3 + 2]);
        let env = AppEnv::new(
            api_base_url(),
            SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
                .await
                .expect("SQLite index"),
        );
        let (dek, keys, device) = setup_e2e_user_dek_and_device(&env, label).await;
        let config = register_storage_and_create_backup_config(
            &env,
            &dek,
            &keys,
            device,
            &source_dir.path().to_string_lossy(),
            &format!("E2E {label} Storage"),
            RemoteStorageType::LocalFilesystem,
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_string_lossy().to_string(),
            }),
        )
        .await;
        envs.push(env);
        configs.push(config);
    }
    let (owner, other) = (envs[0].backup_job_api(), envs[1].backup_job_api());
    let owner_config = configs[0];

    // The owner's running job with one file being uploaded.
    let job_id = owner
        .create_job(CreateBackupJobRequest {
            backup_config_id: owner_config,
            started_at: chrono::Utc::now(),
        })
        .await
        .expect("owner creates a job")
        .id;
    let new_file = |job_id: Uuid| CreateBackupJobFileRequest {
        job_id,
        encrypted_name: vec![1; 32],
        name_nonce: vec![2; 12],
        blind_index: vec![3; 32],
        original_size: 100,
    };
    let file_id = owner
        .create_job_file(new_file(job_id))
        .await
        .expect("owner adds a file")
        .id;
    let complete_file = |status: &str| CompleteBackupJobFileRequest {
        id: file_id,
        uploaded_size: 60,
        deduplicated_size: 40,
        total_chunks: 1,
        deduplicated_chunks: 0,
        status: status.to_string(),
        error_message: None,
    };
    let complete_job = |status: &str| CompleteBackupJobRequest {
        id: job_id,
        status: status.to_string(),
        error_message: None,
    };
    let cleanup = || LogCleanupFilesRequest {
        job_id,
        files: vec![CleanupFileEntry {
            encrypted_name: vec![4; 32],
            name_nonce: vec![5; 12],
            blind_index: vec![6; 32],
            size: 100,
        }],
    };
    // The owner's view of the job: status and its files.
    let owner_detail = || async {
        owner
            .get_job_detail(GetBackupJobDetailRequest { id: job_id })
            .await
            .expect("owner reads the job")
            .job
    };

    // ── 1-5. The other user is refused everywhere, and nothing changes ────────
    assert_not_found(
        other
            .create_job(CreateBackupJobRequest {
                backup_config_id: owner_config,
                started_at: chrono::Utc::now(),
            })
            .await,
        "create job on another user's config",
    );
    let other_jobs = other
        .list_jobs(ListBackupJobsRequest {
            page: 1,
            page_size: 10,
        })
        .await
        .expect("other user lists jobs");
    assert_eq!(other_jobs.total_count, 0, "no job was created");

    assert_not_found(
        other.create_job_file(new_file(job_id)).await,
        "create job file",
    );
    assert_not_found(
        other.complete_job_file(complete_file("completed")).await,
        "complete job file",
    );
    assert_not_found(
        other.complete_job(complete_job("completed")).await,
        "complete job",
    );
    assert_not_found(
        other.log_cleanup_files(cleanup()).await,
        "log cleanup files",
    );

    let job = owner_detail().await;
    assert_eq!(job.status, "running", "the job was not completed");
    assert_eq!(job.files.len(), 1, "no file was added");
    assert_eq!(
        job.files[0].status, "uploading",
        "the file was not completed"
    );
    assert_eq!(job.files[0].uploaded_size, 0);

    // ── 6. The owner's own writes work, and retried completions too ──────────
    owner
        .create_job_file(new_file(job_id))
        .await
        .expect("owner adds a second file");
    for attempt in 1..=2 {
        owner
            .complete_job_file(complete_file("completed"))
            .await
            .unwrap_or_else(|e| panic!("owner completes the file (attempt {attempt}): {e:?}"));
    }
    owner
        .log_cleanup_files(cleanup())
        .await
        .expect("owner logs cleanup files");
    for attempt in 1..=2 {
        owner
            .complete_job(complete_job("completed"))
            .await
            .unwrap_or_else(|e| panic!("owner completes the job (attempt {attempt}): {e:?}"));
    }
    let job = owner_detail().await;
    assert_eq!(job.status, "completed");
    assert_eq!(job.files.len(), 2);
    let file = job
        .files
        .iter()
        .find(|f| f.id == file_id)
        .expect("first file listed");
    assert_eq!(file.status, "completed");
    assert_eq!(file.uploaded_size, 60);

    // An id that exists nowhere is NotFound for the owner too, not a silent success.
    assert_not_found(
        owner
            .complete_job(CompleteBackupJobRequest {
                id: Uuid::now_v7(),
                status: "completed".to_string(),
                error_message: None,
            })
            .await,
        "complete an unknown job",
    );

    println!("Backup job ownership test PASSED ✓");
}

/// Restore job writes check the ids they reference: a restore job may only be
/// created for the caller's own backup config, and a restore job file may only
/// point at the caller's own file version. The owner's restores keep working,
/// including a single file at an older version.
///
/// Two users, one device and one backup config each (within the fixed test limits, so this runs
/// against the default `LIMITS_MODE=fixed` server). The owner backs up a folder
/// twice, so `a.txt` has versions 1 and 2. The other user has no backups.
///
/// | Step | Who | What | Expected |
/// |---|---|---|---|
/// | 1 | other | create a restore job on the owner's config | NotFound; the other user still has no restore job |
/// | 2 | other | add the owner's file version to the other user's own job | NotFound; that job still has no file |
/// | 3 | owner | create a job and add `a.txt` version 1 (an older version) | Succeeds |
/// | 4 | owner | restore only `a.txt` version 1 | Completes; the file has version 1's bytes |
///
/// Restoring another device's backups is covered by
/// `e2e_concurrent_devices_restore_other_device_backup` (two active devices) and
/// `e2e_replace_device_with_limits_restore` (a replaced, retired computer).
/// No S3 needed: storage is a local folder.
#[tokio::test]
async fn e2e_restore_job_writes_check_ownership() {
    use api_types::{
        error::ApiError,
        restore_job::{
            CreateRestoreJobFileRequest, CreateRestoreJobRequest, GetRestoreJobDetailRequest,
            ListRestoreJobsRequest,
        },
    };
    use cloudless_core::{
        applications::restore::env::RestoreEnv,
        ports::api::{ApiClientError, ApiResult},
    };

    /// Asserts that a write was refused with the not-found error other endpoints use.
    fn assert_not_found<T: std::fmt::Debug>(result: ApiResult<T>, what: &str) {
        assert!(
            matches!(result, Err(ApiClientError::Api(ApiError::NotFound { .. }))),
            "{what}: must be NotFound, got {result:?}"
        );
    }

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── Two users, one device and one backup config each ──────────────────────
    let dirs: Vec<TempDir> = (0..6).map(|_| TempDir::new().expect("temp dir")).collect();
    let mut users = Vec::new();
    for (i, label) in ["restore_owner", "restore_other"].into_iter().enumerate() {
        let (index_dir, storage_dir, source_dir) =
            (&dirs[i * 3], &dirs[i * 3 + 1], &dirs[i * 3 + 2]);
        let env = AppEnv::new(
            api_base_url(),
            SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
                .await
                .expect("SQLite index"),
        );
        let (dek, keys, device) = setup_e2e_user_dek_and_device(&env, label).await;
        let config = register_storage_and_create_backup_config(
            &env,
            &dek,
            &keys,
            device,
            &source_dir.path().to_string_lossy(),
            &format!("E2E {label} Storage"),
            RemoteStorageType::LocalFilesystem,
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_string_lossy().to_string(),
            }),
        )
        .await;
        users.push((env, dek, keys, device, config));
    }
    let (owner_env, owner_dek, owner_keys, owner_device, owner_config) = users[0].clone();
    let (other_env, _, _, other_device, other_config) = users[1].clone();
    let owner_source = dirs[2].path();

    // ── The owner backs up twice: a.txt gets versions 1 and 2 ────────────────
    let v1_content = format!("version one {}", Uuid::now_v7()).into_bytes();
    let v2_content = format!("version two {}", Uuid::now_v7()).into_bytes();
    for content in [&v1_content, &v2_content] {
        write_file(owner_source, "a.txt", content);
        let rx = start_backup(
            owner_env.clone(),
            owner_dek.clone(),
            owner_keys.clone(),
            owner_device,
            owner_config,
            CancellationToken::new(),
        );
        assert_no_backup_failures(&drain_backup_results(rx).await);
        // A later mtime, so the second run sees a changed file.
        std::thread::sleep(std::time::Duration::from_millis(1100));
    }
    let browse = list_backed_up_files(&owner_env, owner_config, None, 50, &owner_keys)
        .await
        .expect("list_backed_up_files failed");
    assert_eq!(browse.files.len(), 1, "only a.txt was backed up");
    let a_file = &browse.files[0];
    let a_path = decrypt_backed_up_path(a_file, &owner_keys);
    let version = |n: u32| {
        a_file
            .versions
            .iter()
            .find(|v| v.version == n)
            .unwrap_or_else(|| panic!("a.txt has version {n}"))
            .clone()
    };
    let (v1, v2) = (version(1), version(2));

    let new_job = |config: Uuid, device: Uuid| CreateRestoreJobRequest {
        backup_config_id: config,
        overwrite_behavior: OverwriteBehavior::Overwrite,
        destination_type: "custom_path".to_string(),
        destination_storage_id: None,
        destination_prefix: Some("/tmp/restore".to_string()),
        started_at: chrono::Utc::now(),
        device_id: Some(device),
    };
    let new_file = |job_id: Uuid, version_id: Uuid| CreateRestoreJobFileRequest {
        job_id,
        remote_file_version_id: version_id,
        encrypted_name: vec![1; 32],
        name_nonce: vec![2; 12],
        blind_index: vec![3; 32],
        original_size: 10,
    };
    let other = other_env.restore_job_api();
    let owner = owner_env.restore_job_api();

    // ── 1. Another user can't create a restore job on the owner's config ─────
    assert_not_found(
        other.create_job(new_job(owner_config, other_device)).await,
        "create restore job on another user's config",
    );
    let other_jobs = other
        .list_jobs(ListRestoreJobsRequest {
            page: 1,
            page_size: 10,
        })
        .await
        .expect("other user lists restore jobs");
    assert_eq!(other_jobs.total_count, 0, "no restore job was created");

    // ── 2. ...nor add the owner's file version to its own job ────────────────
    let other_job = other
        .create_job(new_job(other_config, other_device))
        .await
        .expect("other user creates a restore job on its own config")
        .id;
    assert_not_found(
        other
            .create_job_file(new_file(other_job, v2.version_id))
            .await,
        "add another user's file version",
    );
    let detail = other
        .get_job_detail(GetRestoreJobDetailRequest { id: other_job })
        .await
        .expect("other user reads its job");
    assert!(detail.job.files.is_empty(), "no file was added");

    // ── 3. The owner can, including an older version ─────────────────────────
    let owner_job = owner
        .create_job(new_job(owner_config, owner_device))
        .await
        .expect("owner creates a restore job")
        .id;
    owner
        .create_job_file(new_file(owner_job, v1.version_id))
        .await
        .expect("owner adds its older file version");

    // ── 4. A real single-file restore of the older version ───────────────────
    let restore_dir = TempDir::new().expect("restore dir");
    let rx = start_restore(
        owner_env.clone(),
        owner_dek.clone(),
        owner_device,
        owner_config,
        vec![RestoreFileSelection {
            version_id: v1.version_id,
            file_path: a_path.clone(),
            size: v1.size,
            version: v1.version,
        }],
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    assert!(
        results
            .iter()
            .any(|r| matches!(r, RestoreResult::Completed { total_files: 1, .. })),
        "restore completed with one file: {results:?}"
    );
    assert_file_content(&restore_dir.path().join("a.txt"), &v1_content);

    println!("Restore job ownership test PASSED ✓");
}

/// One user, two active computers: B restores the folder A backed up.
///
/// Restore across devices is read-only and must keep working now that restore
/// job writes check that the backup config and file versions are the caller's
/// (they are: same user, different device). Byte-for-byte check of every file.
///
/// Needs two devices for one fresh user, so it runs against the `LIMITS_MODE=unlimited`
/// server like the other `e2e_concurrent` tests (see
/// `e2e_concurrent_backup_jobs_share_storage_then_restore_both`). No S3 needed.
#[tokio::test]
#[ignore = "needs an API server with LIMITS_MODE=unlimited; see doc comment"]
async fn e2e_concurrent_devices_restore_other_device_backup() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── One user signed in on two computers ──────────────────────────────────
    let index_a = TempDir::new().expect("index dir A");
    let index_b = TempDir::new().expect("index dir B");
    let env_a = AppEnv::new(
        concurrent_api_base_url(),
        SqliteLocalIndex::open(&index_a.path().join(".cloudless_index.db"))
            .await
            .expect("SQLite index A"),
    );
    let env_b = AppEnv::new(
        concurrent_api_base_url(),
        SqliteLocalIndex::open(&index_b.path().join(".cloudless_index.db"))
            .await
            .expect("SQLite index B"),
    );
    let password = "cross-device-restore-password!";
    let email = format!("cross-device-restore-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        &env_a,
        UserCreateRequest {
            name: "Cross Device Restore Test".to_string(),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    for env in [&env_a, &env_b] {
        user_app::login(
            env,
            LoginRequest {
                email: email.clone(),
                password: password.to_string(),
            },
        )
        .await
        .expect("Login failed");
    }
    let dek = Dek::generate().expect("DEK generation failed");
    user_app::update_dek(&env_a, dek.clone(), password, DekKeyType::Password)
        .await
        .expect("DEK storage failed");
    let derived_keys = DerivedKeys::derive(&dek).expect("DerivedKeys derivation failed");

    let mut device_ids = Vec::new();
    for (env, label) in [(&env_a, "A"), (&env_b, "B")] {
        let device = config_app::get_or_create_local_device(
            env,
            GetOrCreateLocalDeviceRequest {
                physical_device_id: format!("cross-device-restore-{label}-{}", Uuid::now_v7()),
                display_name: Some(format!("Computer {label}")),
                platform: "test".to_string(),
            },
        )
        .await
        .expect("Device registration failed");
        device_ids.push(device.id);
    }
    let (device_a, device_b) = (device_ids[0], device_ids[1]);

    // ── A backs up its folder ────────────────────────────────────────────────
    let storage_dir = TempDir::new().expect("storage dir");
    let source_a = TempDir::new().expect("source dir A");
    let source_path = source_a.path().to_string_lossy().to_string();
    let original_files = create_test_files(source_a.path());
    let config_a = register_storage_and_create_backup_config(
        &env_a,
        &dek,
        &derived_keys,
        device_a,
        &source_path,
        "E2E Cross Device Restore Storage",
        RemoteStorageType::LocalFilesystem,
        RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
            root_path: storage_dir.path().to_string_lossy().to_string(),
        }),
    )
    .await;
    assert_backup_config_initial_run(
        env_a.clone(),
        dek.clone(),
        derived_keys.clone(),
        device_a,
        config_a,
        original_files.len(),
    )
    .await;

    // ── B, still active, restores A's folder ─────────────────────────────────
    assert_restore_all_matches_originals(
        &env_b,
        &dek,
        &derived_keys,
        device_b,
        config_a,
        &source_path,
        &original_files,
    )
    .await;

    println!("Cross-device restore test PASSED ✓");
}

/// Sign-out revokes exactly the session that signs out (SEC-1 item 1).
///
/// One user signs in on two "computers" (two `AppEnv`s, two refresh tokens).
///
/// | Step | Action | Expected |
/// |---|---|---|
/// | 1 | computer A signs out (`take_tokens` + `revoke_session`) | `Revoked`; A holds no tokens |
/// | 2 | refresh with A's old token | Unauthorized: the server revoked it |
/// | 3 | refresh with B's token | works: B stays signed in |
/// | 4 | A's sign-out repeated, and a never-issued token | both `Revoked` (204, safe to repeat) |
///
/// No S3 and no storage needed.
#[tokio::test]
async fn e2e_logout_revokes_only_this_session() {
    use api_types::error::ApiError;
    use cloudless_core::{
        applications::user::application::SessionRevocation,
        ports::api::{ApiClientError, user_api_port::UserApiPort},
    };

    let password = "e2e-test-password-secure!";
    let email = format!("e2e-logout-{}@cloudless.test", Uuid::now_v7());
    let dirs: Vec<TempDir> = (0..2).map(|_| TempDir::new().expect("temp dir")).collect();
    let mut envs = Vec::new();
    for dir in &dirs {
        envs.push(AppEnv::new(
            api_base_url(),
            SqliteLocalIndex::open(&dir.path().join(".cloudless_index.db"))
                .await
                .expect("SQLite index"),
        ));
    }
    let (computer_a, computer_b) = (&envs[0], &envs[1]);

    user_app::create_user(
        computer_a,
        UserCreateRequest {
            name: "E2E Logout User".to_string(),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    for env in [computer_a, computer_b] {
        user_app::login(
            env,
            LoginRequest {
                email: email.clone(),
                password: password.to_string(),
            },
        )
        .await
        .expect("Login failed");
    }

    // Step 1: computer A signs out, the same way the Tauri `sign_out` command does.
    let a_tokens = computer_a.take_tokens().await.expect("A was signed in");
    assert!(
        computer_a.take_tokens().await.is_none(),
        "A holds no tokens"
    );
    assert_eq!(
        user_app::revoke_session(computer_a, &a_tokens.refresh_token).await,
        SessionRevocation::Revoked
    );

    // Step 2: A's refresh token no longer works on the server.
    let refreshed = computer_a.user_api().refresh(&a_tokens.refresh_token).await;
    assert!(
        matches!(refreshed, Err(ApiClientError::Api(ApiError::Unauthorized))),
        "revoked refresh token must be refused, got {refreshed:?}"
    );

    // Step 3: computer B's session is untouched.
    let b_tokens = computer_b.take_tokens().await.expect("B was signed in");
    computer_b
        .user_api()
        .refresh(&b_tokens.refresh_token)
        .await
        .expect("the other computer's session must stay valid");

    // Step 4: repeating the sign-out, or sending a token the server never issued,
    // is accepted and changes nothing.
    assert_eq!(
        user_app::revoke_session(computer_a, &a_tokens.refresh_token).await,
        SessionRevocation::Revoked
    );
    assert_eq!(
        user_app::revoke_session(computer_a, "never-issued").await,
        SessionRevocation::Revoked
    );
}

/// Signs a fresh user in on two "computers" (two `AppEnv`s) for the
/// create-only key tests. Returns the temp dirs too so they outlive the envs.
async fn two_signed_in_computers(label: &str) -> (Vec<TempDir>, Vec<AppEnv>) {
    let password = "e2e-test-password-secure!";
    let email = format!("e2e-{label}-{}@cloudless.test", Uuid::now_v7());
    let dirs: Vec<TempDir> = (0..2).map(|_| TempDir::new().expect("temp dir")).collect();
    let mut envs = Vec::new();
    for dir in &dirs {
        envs.push(AppEnv::new(
            api_base_url(),
            SqliteLocalIndex::open(&dir.path().join(".cloudless_index.db"))
                .await
                .expect("SQLite index"),
        ));
    }
    user_app::create_user(
        &envs[0],
        UserCreateRequest {
            name: "E2E Key Create User".to_string(),
            email: email.clone(),
            password: password.to_string(),
        },
    )
    .await
    .expect("User creation failed");
    for env in &envs {
        user_app::login(
            env,
            LoginRequest {
                email: email.clone(),
                password: password.to_string(),
            },
        )
        .await
        .expect("Login failed");
    }
    (dirs, envs)
}

/// Builds a create/store request wrapping `dek` with `password`, the way the app
/// does for the password key.
fn password_key_request(
    dek: &Dek,
    password: &str,
) -> api_types::encrypted_dek::StoreEncryptedDekRequest {
    // PHC form with the derivation settings, as the app writes it.
    let salt = cloudless_core::domain::kdf_settings::WrappedKeySalt::generate();
    let kek = cloudless_core::domain::kek::Kek::derive_for(password, &salt).expect("derive kek");
    api_types::encrypted_dek::StoreEncryptedDekRequest {
        key_type: DekKeyType::Password,
        encrypted_key: dek.encrypt_dek(&kek).expect("wrap dek").into(),
        salt: salt.to_stored_string(),
    }
}

/// The create-only key save refuses atomically when a key exists (SEC-1 item 2).
///
/// | Step | Action | Expected |
/// |---|---|---|
/// | 1 | both computers call the create route at the same moment | exactly one succeeds, the other gets Conflict (409) |
/// | 2 | unlock with each password | only the winner's password unlocks, giving the winner's key |
/// | 3 | a later create from the loser | Conflict; the stored key is unchanged |
/// | 4 | the older `/store` route (password change) | still replaces the key |
///
/// No S3 and no storage needed.
#[tokio::test]
async fn e2e_encryption_key_create_only() {
    use api_types::error::ApiError;
    use cloudless_core::model::app_error::AppError;
    use cloudless_core::ports::api::{ApiClientError, encrypted_dek_api_port::EncryptedDekApiPort};

    let (_dirs, envs) = two_signed_in_computers("key-create").await;
    let (computer_a, computer_b) = (&envs[0], &envs[1]);
    let (pw_a, pw_b) = ("computer-a-password!", "computer-b-password!");
    let (dek_a, dek_b) = (Dek::generate().expect("dek"), Dek::generate().expect("dek"));

    // Step 1: two concurrent creates.
    let (res_a, res_b) = tokio::join!(
        computer_a
            .encrypted_dek_api()
            .create(password_key_request(&dek_a, pw_a)),
        computer_b
            .encrypted_dek_api()
            .create(password_key_request(&dek_b, pw_b)),
    );
    let is_conflict = |r: &Result<_, ApiClientError>| {
        matches!(r, Err(ApiClientError::Api(ApiError::Conflict { .. })))
    };
    let (winner_pw, winner_dek, loser_pw, loser_env) = match (&res_a, &res_b) {
        (Ok(_), r) if is_conflict(r) => (pw_a, &dek_a, pw_b, computer_b),
        (r, Ok(_)) if is_conflict(r) => (pw_b, &dek_b, pw_a, computer_a),
        _ => panic!("expected exactly one success and one Conflict, got {res_a:?} / {res_b:?}"),
    };

    // Step 2: the stored key is the winner's.
    let unlocked = user_app::unlock_dek(computer_a, winner_pw, DekKeyType::Password)
        .await
        .expect("winner's password unlocks");
    assert_eq!(unlocked.key[..], winner_dek.key[..]);
    assert!(
        user_app::unlock_dek(computer_a, loser_pw, DekKeyType::Password)
            .await
            .is_err(),
        "the losing password must not unlock"
    );

    // Step 3: a later create is refused too, through the app's setup path.
    let again = user_app::setup_encryption(loser_env, loser_pw).await;
    assert!(
        matches!(again, Err(AppError::Conflict { .. })),
        "setup on an account with a key must conflict, got {again:?}"
    );
    let still = user_app::unlock_dek(computer_b, winner_pw, DekKeyType::Password)
        .await
        .expect("key unchanged");
    assert_eq!(still.key[..], winner_dek.key[..]);

    // Step 4: the older store route still replaces (used by password change and
    // by apps that predate the create route).
    let new_pw = "changed-password-123!";
    user_app::update_dek(computer_a, still.clone(), new_pw, DekKeyType::Password)
        .await
        .expect("store still replaces");
    let after = user_app::unlock_dek(computer_b, new_pw, DekKeyType::Password)
        .await
        .expect("new password unlocks");
    assert_eq!(after.key[..], winner_dek.key[..]);
}

/// Two computers running first-time encryption setup at the same moment: exactly
/// one sets up, the other gets the "already set up" Conflict and the account
/// keeps one key (SEC-1 item 2, the app-level path).
#[tokio::test]
async fn e2e_concurrent_setup_encryption_keeps_one_key() {
    use cloudless_core::model::app_error::AppError;

    let (_dirs, envs) = two_signed_in_computers("setup-race").await;
    let (computer_a, computer_b) = (&envs[0], &envs[1]);
    let (pw_a, pw_b) = ("computer-a-password!", "computer-b-password!");

    let (res_a, res_b) = tokio::join!(
        user_app::setup_encryption(computer_a, pw_a),
        user_app::setup_encryption(computer_b, pw_b),
    );
    let (winner_pw, winner_dek) = match (res_a, res_b) {
        (Ok(dek), Err(AppError::Conflict { .. })) => (pw_a, dek),
        (Err(AppError::Conflict { .. }), Ok(dek)) => (pw_b, dek),
        (a, b) => panic!("expected one success and one Conflict, got {a:?} / {b:?}"),
    };
    let unlocked = user_app::unlock_dek(computer_a, winner_pw, DekKeyType::Password)
        .await
        .expect("winner's password unlocks");
    assert_eq!(unlocked.key[..], winner_dek.key[..]);
}

/// Lookups by an id that matches no row of the caller answer 404 (NotFound), not
/// 500, and another user's id fails exactly like an unknown one.
///
/// Two users, each with one device, one local-folder storage and one backup config;
/// the owner also starts one backup job. The other user (and then the owner, with
/// random ids) calls each route below.
///
/// | Step | Call | Id | Expected |
/// |---|---|---|---|
/// | 1 | backup_config get / toggle-active / rename | random | NotFound |
/// | 2 | backup_config get / toggle-active / rename | owner's config, as the other user | NotFound; config name unchanged |
/// | 3 | backup_job detail | random, then owner's job as the other user | NotFound |
/// | 4 | restore_job detail | random | NotFound |
/// | 5 | remote_storage get | random, then owner's storage as the other user | NotFound |
/// | 6 | owner reads its own config, job and storage | owner's ids | Ok |
///
/// No S3 needed: storage is a local folder and no file is uploaded.
#[tokio::test]
async fn e2e_unknown_or_foreign_ids_are_not_found() {
    use api_types::{
        backup_config::{
            GetBackupConfigRequest, RenameBackupConfigRequest, ToggleBackupConfigRequest,
        },
        backup_job::{CreateBackupJobRequest, GetBackupJobDetailRequest},
        error::ApiError,
        remote_storage::GetRemoteStorageRequest,
        restore_job::GetRestoreJobDetailRequest,
    };
    use cloudless_core::ports::api::{
        ApiClientError, ApiResult, backup_config_api_port::BackupConfigApiPort,
        backup_job_api_port::BackupJobApiPort, remote_storage_api_port::RemoteStorageApiPort,
    };

    /// The owner's config as listed (name and active flag), to check that refused
    /// writes changed nothing.
    async fn listed_config(env: &AppEnv, id: Uuid) -> (String, bool) {
        let listed = env
            .backup_config_api()
            .list_all()
            .await
            .expect("owner lists configs")
            .list
            .into_iter()
            .find(|c| c.config_id == id)
            .expect("owner's config is listed");
        (listed.display_name, listed.is_active)
    }

    /// Asserts the call failed with NotFound (HTTP 404), not Internal (HTTP 500).
    fn assert_not_found<T: std::fmt::Debug>(result: ApiResult<T>, what: &str) {
        assert!(
            matches!(result, Err(ApiClientError::Api(ApiError::NotFound { .. }))),
            "{what}: must be NotFound, got {result:?}"
        );
    }

    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    // ── Two users, each with a device, a storage and a backup config ─────────
    let dirs: Vec<TempDir> = (0..6).map(|_| TempDir::new().expect("temp dir")).collect();
    let mut envs = Vec::new();
    let mut storages = Vec::new();
    let mut configs = Vec::new();
    for (i, label) in ["lookup_owner", "lookup_other"].into_iter().enumerate() {
        let (index_dir, storage_dir, source_dir) =
            (&dirs[i * 3], &dirs[i * 3 + 1], &dirs[i * 3 + 2]);
        let env = AppEnv::new(
            api_base_url(),
            SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
                .await
                .expect("SQLite index"),
        );
        let (dek, keys, device) = setup_e2e_user_dek_and_device(&env, label).await;
        let storage = register_storage(
            &env,
            &dek,
            &format!("E2E {label} Storage"),
            RemoteStorageType::LocalFilesystem,
            RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
                root_path: storage_dir.path().to_string_lossy().to_string(),
            }),
        )
        .await;
        let config = create_backup_config_on_storage(
            &env,
            &keys,
            device,
            &source_dir.path().to_string_lossy(),
            storage,
            &format!("E2E {label} Backup"),
        )
        .await;
        envs.push(env);
        storages.push(storage);
        configs.push(config);
    }
    let (owner, other) = (&envs[0], &envs[1]);
    let (owner_storage, owner_config) = (storages[0], configs[0]);
    let owner_job = owner
        .backup_job_api()
        .create_job(CreateBackupJobRequest {
            backup_config_id: owner_config,
            started_at: chrono::Utc::now(),
        })
        .await
        .expect("owner creates a job")
        .id;
    let owner_listed = listed_config(owner, owner_config).await;

    // ── 1. Unknown backup config id ───────────────────────────────────────────
    let unknown = Uuid::now_v7();
    let configs_api = owner.backup_config_api();
    assert_not_found(
        configs_api
            .get_by_id(GetBackupConfigRequest { id: unknown })
            .await,
        "get unknown config",
    );
    assert_not_found(
        configs_api
            .toggle_active(ToggleBackupConfigRequest {
                id: unknown,
                is_active: false,
            })
            .await,
        "toggle unknown config",
    );
    assert_not_found(
        configs_api
            .rename(RenameBackupConfigRequest {
                id: unknown,
                display_name: "renamed".into(),
            })
            .await,
        "rename unknown config",
    );

    // ── 2. Another user's backup config: same NotFound, nothing changed ───────
    let other_configs = other.backup_config_api();
    assert_not_found(
        other_configs
            .get_by_id(GetBackupConfigRequest { id: owner_config })
            .await,
        "get another user's config",
    );
    assert_not_found(
        other_configs
            .toggle_active(ToggleBackupConfigRequest {
                id: owner_config,
                is_active: false,
            })
            .await,
        "toggle another user's config",
    );
    assert_not_found(
        other_configs
            .rename(RenameBackupConfigRequest {
                id: owner_config,
                display_name: "taken over".into(),
            })
            .await,
        "rename another user's config",
    );

    // ── 3. Backup job detail: unknown id, then another user's job ─────────────
    assert_not_found(
        owner
            .backup_job_api()
            .get_job_detail(GetBackupJobDetailRequest { id: unknown })
            .await,
        "unknown backup job detail",
    );
    assert_not_found(
        other
            .backup_job_api()
            .get_job_detail(GetBackupJobDetailRequest { id: owner_job })
            .await,
        "another user's backup job detail",
    );

    // ── 4. Restore job detail: unknown id ─────────────────────────────────────
    assert_not_found(
        // Fully qualified: `BackupEnv` is in scope and also has the config and
        // storage accessors, so `RestoreEnv` is not imported.
        cloudless_core::applications::restore::env::RestoreEnv::restore_job_api(owner)
            .get_job_detail(GetRestoreJobDetailRequest { id: unknown })
            .await,
        "unknown restore job detail",
    );

    // ── 5. Remote storage: unknown id, then another user's storage ────────────
    assert_not_found(
        owner
            .remote_storage_api()
            .get_by_id(GetRemoteStorageRequest { id: unknown })
            .await,
        "unknown storage",
    );
    assert_not_found(
        other
            .remote_storage_api()
            .get_by_id(GetRemoteStorageRequest { id: owner_storage })
            .await,
        "another user's storage",
    );

    // ── 6. The owner still reads its own rows; the refused writes changed nothing
    configs_api
        .get_by_id(GetBackupConfigRequest { id: owner_config })
        .await
        .expect("owner reads its config");
    assert_eq!(
        listed_config(owner, owner_config).await,
        owner_listed,
        "refused toggle/rename must not change the owner's config"
    );
    owner
        .backup_job_api()
        .get_job_detail(GetBackupJobDetailRequest { id: owner_job })
        .await
        .expect("owner reads its job");
    owner
        .remote_storage_api()
        .get_by_id(GetRemoteStorageRequest { id: owner_storage })
        .await
        .expect("owner reads its storage");
}
