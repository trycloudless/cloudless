//! "Delete the server database, then restore": the exit criterion of
//! server-free recovery.
//!
//! Everything up to the database drop is the real system:
//! - a real `api_server` (the same router and PostgreSQL repositories as
//!   production), started in-process on a free port against a database this
//!   test creates for itself and runs the real migrations on;
//! - the real desktop client core (`AppEnv` over HTTP): sign-up, recovery key,
//!   devices, backup configs, backups, move-to-bin and GC;
//! - the real recovery export writer (`export_storage`) after each backup and
//!   after the GC run, on a local-folder storage.
//!
//! Then the server is stopped and its database is dropped (and proven gone),
//! and only the real `cloudless-recover` binary, the storage folder and the
//! recovery key are left. The test checks what a user who lost the server would
//! get back, and the failure cases the tool must report.
//!
//! One file of the set (`legacy.txt`) is switched to a legacy-format chunk
//! (AES-GCM under the raw account key, nonce in the chunk row, plain SHA-256
//! id) by the test itself: the object is written with the same primitives the
//! app used before format v2 and the chunk row is put in place with SQL,
//! exactly as an account backed up by an older app looks in the database. No
//! production code is involved in that step.
//!
//! The test needs PostgreSQL, so it is `#[ignore]`d: plain `cargo test` stays
//! offline. Run it with an admin URL of a server you may create and drop
//! databases on (it never touches the database named in the URL):
//!
//! ```text
//! DATABASE_URL=postgres://postgres:postgres@localhost:5432/cloudless \
//!   cargo test -p recovery_cli --test recover_without_server -- --ignored \
//!   recover_after_server_database_is_dropped --nocapture
//! ```
//!
//! The second test here, `measure_export_paging_at_scale`, is a measurement
//! (not a gate): it seeds many versions with SQL and times every
//! `POST /api/recovery_export/page`. It only runs when
//! `RECOVERY_PAGING_VERSIONS` is set.

use std::{
    collections::BTreeMap,
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::Arc,
    time::{Duration, Instant},
};

use api_server::{
    MIGRATOR,
    app_env::AppEnv as ServerEnv,
    core::auth::jwt_service::JwtService,
    infra::{
        capabilities::UnlimitedCapabilities,
        psql::{
            pg_auth_repo::PgAuthRepo, pg_backup_config_repo::PgBackupConfigRepo,
            pg_backup_job_repo::PgBackupJobRepo, pg_blog_repo::PgBlogPostRepo,
            pg_chunk_repo::PgChunkRepo, pg_dashboard_repo::PgDashboardRepo,
            pg_email_template_repo::PgEmailTemplateRepo, pg_encrypted_dek_repo::PgEncryptedDekRepo,
            pg_gc_repo::PgGcRepo, pg_local_device_repo::PgLocalDeviceRepo,
            pg_password_reset_token_repo::PgPasswordResetTokenRepo, pg_policy_repo::PgPolicyRepo,
            pg_recovery_export_repo::PgRecoveryExportRepo,
            pg_refresh_token_repo::PgRefreshTokenRepo,
            pg_remote_file_version::PgRemoteFileVersionRepo,
            pg_remote_storage_repo::PgRemoteStorageRepo, pg_restore_job_repo::PgRestoreJobRepo,
            pg_security_event_repo::PgSecurityEventRepo, pg_user_repo::PgUserRepo,
            pg_verification_code_repo::PgVerificationCodeRepo,
        },
        ses::{EmailAdapter, LogEmailAdapter},
    },
    web::{RouterOptions, create_router},
};
use api_types::{
    auth::LoginRequest,
    backup::BackupResult,
    backup_config::BackupExclusionConfig,
    encrypted_dek::DekKeyType,
    local_device::GetOrCreateLocalDeviceRequest,
    recovery_export::{RecoveryExportPageRequest, RecoveryExportStatus},
    remote_file_version::MoveVersionToBinRequest,
    remote_storage::{
        CreateRemoteStorageRequest, LocalFilesystemConfig, RemoteStorageConfig, RemoteStorageType,
    },
    user::UserCreateRequest,
};
use cloudless_core::{
    adapters::{
        aes_gcm_encryptor::AesGcmEncryptor,
        api::{
            http_encrypted_dek_api::HttpEncryptedDekApi,
            http_recovery_export_api::HttpRecoveryExportApi,
            http_remote_storage_api::HttpRemoteStorageApi,
        },
        json_file_recovery_export_state::JsonFileRecoveryExportState,
        local_fs_storage_adaptor::LocalFsStorageAdaptor,
        sqlite_local_index::SqliteLocalIndex,
        zstd_compressor::ZstdCompressor,
    },
    app_env::AppEnv,
    applications::{
        backup::{
            backup_config::encrypt_create_config_request, backup_job::start_backup,
            browse::list_backed_up_files, env::BackupEnv,
        },
        config::application as config_app,
        gc::application as gc_app,
        recovery_export::{
            application::{ExportOutcome, export_storage},
            env::RecoveryExportEnv,
            state::ExportFlights,
        },
        restore::storage_factory::RemoteStorageOpener,
        user::application::{self as user_app, RecoveryKeyStoreMode},
    },
    domain::{
        chunk_format_v2::MAGIC as CHUNK_V2_MAGIC,
        dek::Dek,
        derived_keys::DerivedKeys,
        metadata_crypto::{EncryptedMetadata, decrypt_file_path},
        recovery_index::{Slot, root_name},
        recovery_key::RecoverySecret,
    },
    ports::{
        Compressor, Encryptor,
        api::{
            recovery_export_api_port::RecoveryExportApiPort,
            remote_file_version_api_port::RemoteFileVersionApiPort,
        },
        storage::StoragePort,
    },
};
use sha2::{Digest, Sha256};
use sqlx::{Connection, PgConnection, PgPool, postgres::PgPoolOptions};
use tokio::{sync::oneshot, task::JoinHandle};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Prefix of every database this file creates. The drop refuses any other
/// name, so a bug here can never drop a database the test did not create.
const DB_PREFIX: &str = "cl_rec_e2e_";

/// Password of the test account (local throwaway server only).
const PASSWORD: &str = "recover-without-server-password!";

// ---------------------------------------------------------------------------
// The isolated server: own database, real migrations, real router.
// ---------------------------------------------------------------------------

/// An `api_server` running in this process on its own, freshly created
/// database. Stopped and dropped by [`IsolatedServer::stop_and_drop`].
struct IsolatedServer {
    /// URL of the server's maintenance database (from `DATABASE_URL`); only
    /// used to create and drop the test database.
    admin_url: String,
    /// Name of the database this test created (always starts with [`DB_PREFIX`]).
    db_name: String,
    /// URL of that database.
    db_url: String,
    /// Pool on that database, shared with the server.
    pool: PgPool,
    /// Where the server listens.
    addr: SocketAddr,
    /// Stops the server gracefully.
    shutdown: oneshot::Sender<()>,
    /// The serving task.
    task: JoinHandle<()>,
    /// Folder for the server's media storage (unused by these tests, but the
    /// server needs one).
    _media_dir: tempfile::TempDir,
}

impl IsolatedServer {
    /// Creates a new database next to the one in `DATABASE_URL`, runs the real
    /// migrations on it and starts the real router on a free port.
    async fn start() -> Self {
        let admin_url = std::env::var("DATABASE_URL").expect(
            "DATABASE_URL must point at a PostgreSQL server this test may create databases on",
        );
        let db_name = format!("{DB_PREFIX}{}", Uuid::now_v7().simple());
        let mut admin = PgConnection::connect(&admin_url)
            .await
            .expect("connect to the admin database");
        sqlx::query(&format!("CREATE DATABASE \"{db_name}\""))
            .execute(&mut admin)
            .await
            .expect("create the test database");
        admin.close().await.expect("close admin connection");

        let mut url = url::Url::parse(&admin_url).expect("DATABASE_URL is a URL");
        url.set_path(&format!("/{db_name}"));
        let db_url = url.to_string();
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&db_url)
            .await
            .expect("connect to the test database");
        MIGRATOR.run(&pool).await.expect("run the real migrations");

        let media_dir = tempfile::tempdir().expect("media dir");
        let media_storage: Arc<Box<dyn StoragePort>> = Arc::new(Box::new(
            LocalFsStorageAdaptor::new(&media_dir.path().display().to_string())
                .expect("media storage"),
        ));
        let env = ServerEnv {
            user_repo: PgUserRepo::new(pool.clone()),
            auth_repo: PgAuthRepo::new(pool.clone()),
            refresh_token_repo: PgRefreshTokenRepo::new(pool.clone()),
            remote_storage_repo: PgRemoteStorageRepo::new(pool.clone()),
            remote_file_version_repo: PgRemoteFileVersionRepo::new(pool.clone()),
            backup_config_repo: PgBackupConfigRepo::new(pool.clone()),
            local_device_repo: PgLocalDeviceRepo::new(pool.clone()),
            chunk_repo: PgChunkRepo::new(pool.clone()),
            dashboard_repo: PgDashboardRepo::new(pool.clone()),
            backup_job_repo: PgBackupJobRepo::new(pool.clone()),
            encrypted_dek_repo: PgEncryptedDekRepo::new(pool.clone()),
            gc_repo: PgGcRepo::new(pool.clone()),
            security_event_repo: PgSecurityEventRepo::new(pool.clone()),
            blog_repo: PgBlogPostRepo::new(pool.clone()),
            email_template_repo: PgEmailTemplateRepo::new(pool.clone()),
            password_reset_token_repo: PgPasswordResetTokenRepo::new(pool.clone()),
            policy_repo: PgPolicyRepo::new(pool.clone()),
            recovery_export_repo: PgRecoveryExportRepo::new(pool.clone()),
            restore_job_repo: PgRestoreJobRepo::new(pool.clone()),
            verification_code_repo: PgVerificationCodeRepo::new(pool.clone()),
            // "log" e-mail: nothing is sent and new accounts are verified at once.
            email_adapter: EmailAdapter::Log(LogEmailAdapter::new(false)),
            frontend_base_url: "http://localhost".to_string(),
            media_storage,
            jwt_service: JwtService::new("recover-without-server-test-secret".to_string(), 900),
            email_sending_enabled: false,
            capabilities: Arc::new(UnlimitedCapabilities),
        };
        let app = create_router(
            env,
            RouterOptions {
                extra_cors_origins: Vec::new(),
            },
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind a free port");
        let addr = listener.local_addr().expect("local addr");
        let (shutdown, stop) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let served = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = stop.await;
                })
                .await;
            if let Err(error) = served {
                eprintln!("test server stopped with an error: {error}");
            }
        });
        Self {
            admin_url,
            db_name,
            db_url,
            pool,
            addr,
            shutdown,
            task,
            _media_dir: media_dir,
        }
    }

    /// Base URL for the client.
    fn base_url(&self) -> url::Url {
        url::Url::parse(&format!("http://{}", self.addr)).expect("base url")
    }

    /// Stops the server, drops its database and proves both are gone: the
    /// database is no longer in `pg_database`, a new connection to it fails,
    /// and nothing accepts connections on the server's port.
    async fn stop_and_drop(self) {
        let _ = self.shutdown.send(());
        let mut task = self.task;
        if tokio::time::timeout(Duration::from_secs(15), &mut task)
            .await
            .is_err()
        {
            // Graceful shutdown waits for open connections; never hang the run.
            task.abort();
            let _ = task.await;
        }
        self.pool.close().await;

        assert!(
            self.db_name.starts_with(DB_PREFIX),
            "refusing to drop a database this test did not create: {}",
            self.db_name
        );
        let mut admin = PgConnection::connect(&self.admin_url)
            .await
            .expect("connect to the admin database");
        sqlx::query(&format!(
            "DROP DATABASE IF EXISTS \"{}\" WITH (FORCE)",
            self.db_name
        ))
        .execute(&mut admin)
        .await
        .expect("drop the test database");
        let still_there: Option<i32> =
            sqlx::query_scalar("SELECT 1 FROM pg_database WHERE datname = $1")
                .bind(&self.db_name)
                .fetch_optional(&mut admin)
                .await
                .expect("look the database up");
        admin.close().await.expect("close admin connection");
        assert!(still_there.is_none(), "the test database still exists");
        assert!(
            PgConnection::connect(&self.db_url).await.is_err(),
            "connecting to the dropped database must fail"
        );
        assert!(
            tokio::net::TcpStream::connect(self.addr).await.is_err(),
            "the server must no longer accept connections"
        );
    }
}

// ---------------------------------------------------------------------------
// Client side: the real core, the way the desktop app wires it.
// ---------------------------------------------------------------------------

/// [`RecoveryExportEnv`] built like the desktop's: the app's HTTP clients, a
/// JSON state file in a temp folder and a fixed signed-in account.
struct TestExportEnv {
    app: AppEnv,
    store: JsonFileRecoveryExportState,
    opener: RemoteStorageOpener<HttpRemoteStorageApi>,
    flights: ExportFlights,
    user: Uuid,
}

impl TestExportEnv {
    fn new(app: &AppEnv, state_dir: &Path, user: Uuid) -> Self {
        Self {
            app: app.clone(),
            store: JsonFileRecoveryExportState::new(state_dir),
            opener: RemoteStorageOpener::new(app.remote_storage_client().clone()),
            flights: ExportFlights::new(),
            user,
        }
    }
}

impl RecoveryExportEnv for TestExportEnv {
    type RecoveryExportApi = HttpRecoveryExportApi;
    type EncryptedDekApi = HttpEncryptedDekApi;
    type StateStore = JsonFileRecoveryExportState;
    type StorageOpener = RemoteStorageOpener<HttpRemoteStorageApi>;

    fn recovery_export_api(&self) -> &HttpRecoveryExportApi {
        self.app.recovery_export_api()
    }
    fn encrypted_dek_api(&self) -> &HttpEncryptedDekApi {
        self.app.encrypted_dek_api()
    }
    fn state_store(&self) -> &JsonFileRecoveryExportState {
        &self.store
    }
    fn storage_opener(&self) -> &RemoteStorageOpener<HttpRemoteStorageApi> {
        &self.opener
    }
    fn export_flights(&self) -> &ExportFlights {
        &self.flights
    }
    /// The test never signs out, so the account is fixed.
    fn current_user(&self) -> impl std::future::Future<Output = Option<Uuid>> + Send {
        let user = self.user;
        async move { Some(user) }
    }
}

/// Runs the real export writer once and returns the slot it wrote. The export
/// must have written a new index together with the keyfile (`Ready`).
async fn export(env: &TestExportEnv, dek: &Dek, user: Uuid, storage: Uuid) -> Slot {
    match export_storage(env, dek, user, storage).await {
        ExportOutcome::Written { slot, status } => {
            assert_eq!(status, RecoveryExportStatus::Ready, "keyfile written too");
            slot
        }
        other => panic!("the export did not write a new index: {other:?}"),
    }
}

/// A client "computer": its own local index and HTTP session.
struct Computer {
    env: AppEnv,
    _index_dir: tempfile::TempDir,
}

impl Computer {
    async fn new(base_url: url::Url) -> Self {
        let index_dir = tempfile::tempdir().expect("index dir");
        let index = SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
            .await
            .expect("local index");
        Self {
            env: AppEnv::new(base_url, index),
            _index_dir: index_dir,
        }
    }
}

/// Signs in on `env` (the account must exist).
async fn login(env: &AppEnv, email: &str) -> Uuid {
    user_app::login(
        env,
        LoginRequest {
            email: email.to_string(),
            password: PASSWORD.to_string(),
        },
    )
    .await
    .expect("login")
    .user_id
}

/// Registers this computer as a device with the given name and platform.
async fn device(env: &AppEnv, name: &str, platform: &str) -> Uuid {
    config_app::get_or_create_local_device(
        env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("{name}-{}", Uuid::now_v7()),
            display_name: Some(name.to_string()),
            platform: platform.to_string(),
        },
    )
    .await
    .expect("device")
    .id
}

/// Creates a backup config named `name` for `source` on `storage`.
async fn backup_config(
    env: &AppEnv,
    keys: &DerivedKeys,
    device_id: Uuid,
    source: &Path,
    storage: Uuid,
    name: &str,
) -> Uuid {
    let request = encrypt_create_config_request(
        &source.display().to_string(),
        storage,
        name.to_string(),
        device_id,
        Default::default(),
        &BackupExclusionConfig::default(),
        keys,
    )
    .expect("encrypt config request");
    config_app::create_backup_config(env, request)
        .await
        .expect("create backup config")
        .id
}

/// Runs one real backup of `config` and fails the test on any failed file.
async fn backup(env: &AppEnv, dek: &Dek, keys: &DerivedKeys, device_id: Uuid, config: Uuid) {
    let mut rx = start_backup(
        env.clone(),
        dek.clone(),
        keys.clone(),
        device_id,
        config,
        CancellationToken::new(),
    );
    let mut failures = Vec::new();
    while let Some(event) = rx.recv().await {
        if matches!(
            event,
            BackupResult::Failed { .. } | BackupResult::FileFailed { .. }
        ) {
            failures.push(event);
        }
    }
    assert!(failures.is_empty(), "backup failures: {failures:?}");
}

/// The server's view of a config: relative path → `(version, version_id)` of
/// every version, newest last.
async fn server_versions(
    env: &AppEnv,
    keys: &DerivedKeys,
    config: Uuid,
    source: &Path,
) -> BTreeMap<String, Vec<(u32, Uuid)>> {
    let listing = list_backed_up_files(env, config, None, 500, keys)
        .await
        .expect("list backed-up files");
    let mut out = BTreeMap::new();
    for file in listing.files {
        let path = decrypt_file_path(
            &EncryptedMetadata {
                encrypted_name: file.encrypted_name.clone(),
                nonce: file.name_nonce.clone(),
                blind_index: file.blind_index.clone(),
            },
            &keys.metadata_key,
        )
        .expect("decrypt path");
        let relative = Path::new(&path)
            .strip_prefix(source)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or(path);
        let mut versions: Vec<(u32, Uuid)> = file
            .versions
            .iter()
            .map(|v| (v.version, v.version_id))
            .collect();
        versions.sort();
        out.insert(relative, versions);
    }
    out
}

/// The newest version id of `relative` on the server.
fn latest_id(versions: &BTreeMap<String, Vec<(u32, Uuid)>>, relative: &str) -> Uuid {
    versions
        .get(relative)
        .and_then(|v| v.last())
        .map(|(_, id)| *id)
        .unwrap_or_else(|| panic!("{relative} is not on the server: {versions:?}"))
}

/// Deterministic, incompressible content of `len` bytes for `seed` (a SHA-256
/// counter stream, so no random-number crate is needed and reruns are equal).
fn pseudo(seed: &str, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 32);
    let mut counter = 0u64;
    while out.len() < len {
        let mut hasher = Sha256::new();
        hasher.update(seed.as_bytes());
        hasher.update(counter.to_le_bytes());
        out.extend_from_slice(&hasher.finalize());
        counter += 1;
    }
    out.truncate(len);
    out
}

/// Writes `content` to `dir/relative`, creating folders.
fn put(dir: &Path, relative: &str, content: &[u8]) {
    let path = dir.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create folders");
    }
    fs::write(&path, content).expect("write file");
}

/// Replaces chunk 0 of `version_id` with a legacy-format chunk, the way a
/// pre-v2 app stored it: zstd, then AES-256-GCM under the raw DEK with a random
/// nonce, no AAD; object `{user}/{sha256 hex}`; chunk row with the plain SHA-256
/// as id and the nonce in `storage_meta.encryption`. The version must have a
/// single chunk holding `plaintext`.
async fn make_chunk_legacy(
    pool: &PgPool,
    dek: &Dek,
    storage_root: &Path,
    user: Uuid,
    version_id: Uuid,
    plaintext: &[u8],
) {
    let sha = Sha256::digest(plaintext);
    let hex_id = hex::encode(sha);
    let compressed = ZstdCompressor::new(4)
        .compress(plaintext)
        .expect("compress");
    let sealed = AesGcmEncryptor::new(dek)
        .expect("encryptor")
        .encrypt(&compressed)
        .expect("encrypt");
    let key = format!("{user}/{hex_id}");
    fs::write(storage_root.join(&key), &sealed.ciphertext).expect("write legacy object");

    let storage_meta = serde_json::json!({
        "ObjectStore": {
            "key": key,
            "hash": hex_id,
            "encryption": { "nonce": sealed.nonce, "algorithm": "Aes256Gcm" }
        }
    });
    let new_chunk = Uuid::now_v7();
    let inserted = sqlx::query(
        "INSERT INTO chunks (id, hash, size, user_id, storage_id, storage_meta, status_history)
         SELECT $1, $2, $3, c.user_id, c.storage_id, $4, c.status_history
           FROM remote_file_version_chunks j JOIN chunks c ON c.id = j.chunk_id
          WHERE j.remote_file_version_id = $5 AND j.chunk_index = 0",
    )
    .bind(new_chunk)
    .bind(sha.to_vec())
    .bind(i32::try_from(plaintext.len()).expect("small file"))
    .bind(storage_meta)
    .bind(version_id)
    .execute(pool)
    .await
    .expect("insert legacy chunk row");
    assert_eq!(inserted.rows_affected(), 1, "the version has a chunk 0");
    let pointed = sqlx::query(
        "UPDATE remote_file_version_chunks SET chunk_id = $1
          WHERE remote_file_version_id = $2 AND chunk_index = 0 AND user_id = $3",
    )
    .bind(new_chunk)
    .bind(version_id)
    .bind(user)
    .execute(pool)
    .await
    .expect("point the version at the legacy chunk");
    assert_eq!(pointed.rows_affected(), 1);
    let chunk_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM remote_file_version_chunks WHERE remote_file_version_id = $1",
    )
    .bind(version_id)
    .fetch_one(pool)
    .await
    .expect("count chunks");
    assert_eq!(chunk_count, 1, "the legacy file must be a single chunk");
}

/// Moves the bin timestamp of `version_id` `days` into the past, so the next
/// GC run sees its bin retention as expired.
async fn backdate_bin(pool: &PgPool, version_id: Uuid, days: i32) {
    let updated = sqlx::query(
        "UPDATE remote_file_versions SET status_history = (
             SELECT jsonb_agg(CASE WHEN elem->1 = '\"MovedToBin\"'
                                   THEN jsonb_build_array(to_jsonb(now() - make_interval(days => $2)), elem->1)
                                   ELSE elem END)
               FROM jsonb_array_elements(status_history) AS elem)
          WHERE id = $1 AND status = '\"MovedToBin\"'",
    )
    .bind(version_id)
    .bind(days)
    .execute(pool)
    .await
    .expect("backdate bin entry");
    assert_eq!(updated.rows_affected(), 1, "the version is in the bin");
}

/// The object keys of the chunks of `version_id`, in chunk order.
async fn chunk_keys(pool: &PgPool, version_id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT c.storage_meta->'ObjectStore'->>'key'
           FROM remote_file_version_chunks j JOIN chunks c ON c.id = j.chunk_id
          WHERE j.remote_file_version_id = $1
          ORDER BY j.chunk_index",
    )
    .bind(version_id)
    .fetch_all(pool)
    .await
    .expect("chunk keys")
}

// ---------------------------------------------------------------------------
// Running the tool
// ---------------------------------------------------------------------------

/// Runs the binary with no stdin (so a missing key can never block).
fn run_tool(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cloudless-recover"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// stdout and stderr together, for messages whose stream does not matter.
fn all_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Asserts the exit code, showing the output on failure.
fn assert_code(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "unexpected exit code; output:\n{}",
        all_output(output)
    );
}

/// Every file below `dir` → SHA-256 hex, keyed by path relative to `dir`
/// with `/` separators.
fn hashes_below(dir: &Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).expect("read_dir") {
            let path = entry.expect("entry").path();
            let meta = fs::symlink_metadata(&path).expect("metadata");
            if meta.is_dir() {
                stack.push(path);
            } else {
                let relative = path
                    .strip_prefix(dir)
                    .expect("below")
                    .to_string_lossy()
                    .replace('\\', "/");
                found.insert(
                    relative,
                    hex::encode(Sha256::digest(fs::read(&path).expect("read"))),
                );
            }
        }
    }
    found
}

/// `{prefix}/{relative}` → SHA-256 hex of `content`, for the expected side.
fn expect_files<'a>(
    prefix: &str,
    files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
) -> BTreeMap<String, String> {
    files
        .into_iter()
        .map(|(relative, content)| {
            (
                format!("{prefix}/{relative}"),
                hex::encode(Sha256::digest(content)),
            )
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The scenario
// ---------------------------------------------------------------------------

/// Everything the offline half of the test needs, captured while the server
/// still ran.
struct Prepared {
    user: Uuid,
    storage: Uuid,
    /// Slot of the export after the second backup (still lists the bin file
    /// that GC later deleted).
    slot_after_second_backup: Slot,
    /// Slot of the newest export (after GC).
    slot_after_gc: Slot,
    /// Chunk object keys of `media/big.bin` (several chunks).
    big_chunk_keys: Vec<String>,
    /// Object key of the legacy chunk of `legacy.txt`.
    legacy_chunk_key: String,
    /// Display string of the account's recovery key.
    recovery_key: String,
}

/// The files of the laptop's "Documents" folder at the first backup.
fn laptop_files_v1() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("empty.txt", Vec::new()),
        ("small.txt", b"a small text file\n".to_vec()),
        ("docs/report.bin", pseudo("report", 10_000)),
        // Above the 4 MiB chunk size: several chunks.
        ("media/big.bin", pseudo("big", 5 * 1024 * 1024 + 4321)),
        (
            "nested/deeper/still/deep.txt",
            b"five folders down\n".to_vec(),
        ),
        (
            "unicode/caf\u{e9} \u{65e5}\u{672c} \u{fc}.txt",
            "unicode \u{2713}\n".as_bytes().to_vec(),
        ),
        ("with spaces/my notes.txt", b"notes with spaces\n".to_vec()),
        ("changing.txt", b"first version\n".to_vec()),
        (
            "legacy.txt",
            b"written by an older app, legacy chunk format\n".to_vec(),
        ),
        ("bin-kept.txt", b"in the bin, still recoverable\n".to_vec()),
        ("bin-expired.txt", b"in the bin past retention\n".to_vec()),
    ]
}

/// Second content of `changing.txt` (version 2).
const CHANGING_V2: &[u8] = b"second version, a bit longer than the first\n";

/// The files of the work PC's "Projects" folder.
fn work_pc_files() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        (
            "plan.md",
            b"# Plan\n\n- recover without the server\n".to_vec(),
        ),
        ("data/table.bin", pseudo("table", 200_000)),
    ]
}

/// The online half: account, devices, backups, bin, GC and three exports.
async fn prepare(
    base_url: url::Url,
    pool: PgPool,
    storage_root: PathBuf,
    laptop_source: PathBuf,
    work_source: PathBuf,
    state_dir: PathBuf,
) -> Prepared {
    // Account, unlocked key and recovery key, on the laptop.
    let laptop = Computer::new(base_url.clone()).await;
    let email = format!("rec-e2e-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        &laptop.env,
        UserCreateRequest {
            name: "Recovery E2E".to_string(),
            email: email.clone(),
            password: PASSWORD.to_string(),
        },
    )
    .await
    .expect("create user");
    let user = login(&laptop.env, &email).await;
    let dek = Dek::generate().expect("dek");
    user_app::update_dek(&laptop.env, dek.clone(), PASSWORD, DekKeyType::Password)
        .await
        .expect("store the password-wrapped key");
    let keys = DerivedKeys::derive(&dek).expect("derived keys");
    let secret: RecoverySecret = user_app::new_recovery_secret().expect("recovery secret");
    user_app::store_recovery_key(&laptop.env, &dek, &secret, RecoveryKeyStoreMode::CreateOnly)
        .await
        .expect("store the recovery key");

    // One local-folder storage shared by both computers.
    let storage_config = RemoteStorageConfig::LocalFilesystem(LocalFilesystemConfig {
        root_path: storage_root.display().to_string(),
    });
    let encrypted_config = AesGcmEncryptor::new(&dek)
        .expect("encryptor")
        .encrypt(&serde_json::to_vec(&storage_config).expect("config json"))
        .expect("encrypt storage config");
    let storage = config_app::register_remote_storage(
        &laptop.env,
        CreateRemoteStorageRequest {
            name: "Backup folder".to_string(),
            storage_type: RemoteStorageType::LocalFilesystem,
            config: encrypted_config.into(),
        },
    )
    .await
    .expect("register storage")
    .id;

    let laptop_device = device(&laptop.env, "Laptop", "macos").await;
    let documents = backup_config(
        &laptop.env,
        &keys,
        laptop_device,
        &laptop_source,
        storage,
        "Documents",
    )
    .await;

    // The second computer signs in to the same account (the test hands it the
    // unlocked key, as unlocking with the password would).
    let work = Computer::new(base_url).await;
    assert_eq!(login(&work.env, &email).await, user);
    let work_device = device(&work.env, "Work PC", "windows").await;
    let projects = backup_config(
        &work.env,
        &keys,
        work_device,
        &work_source,
        storage,
        "Projects",
    )
    .await;

    // First backups.
    for (relative, content) in laptop_files_v1() {
        put(&laptop_source, relative, &content);
    }
    for (relative, content) in work_pc_files() {
        put(&work_source, relative, &content);
    }
    backup(&laptop.env, &dek, &keys, laptop_device, documents).await;
    backup(&work.env, &dek, &keys, work_device, projects).await;

    // legacy.txt as an older app stored it.
    let first = server_versions(&laptop.env, &keys, documents, &laptop_source).await;
    assert_eq!(
        first.len(),
        laptop_files_v1().len(),
        "every file backed up: {first:?}"
    );
    let legacy_content = laptop_files_v1()
        .into_iter()
        .find(|(name, _)| *name == "legacy.txt")
        .map(|(_, content)| content)
        .expect("legacy.txt");
    make_chunk_legacy(
        &pool,
        &dek,
        &storage_root,
        user,
        latest_id(&first, "legacy.txt"),
        &legacy_content,
    )
    .await;
    let legacy_chunk_key = format!("{user}/{}", hex::encode(Sha256::digest(&legacy_content)));

    let export_env = TestExportEnv::new(&laptop.env, &state_dir, user);
    let settings = laptop
        .env
        .recovery_export_api()
        .get_settings()
        .await
        .expect("export settings");
    assert!(settings.enabled, "the export is on by default");
    let slot_1 = export(&export_env, &dek, user, storage).await;

    // Second backup: changing.txt gets version 2; two files go to the bin (and
    // off the disk, as the app's bin action leaves them).
    put(&laptop_source, "changing.txt", CHANGING_V2);
    for relative in ["bin-kept.txt", "bin-expired.txt"] {
        laptop
            .env
            .remote_file_version_api()
            .move_to_bin(MoveVersionToBinRequest {
                version_id: latest_id(&first, relative),
            })
            .await
            .expect("move to bin");
        fs::remove_file(laptop_source.join(relative)).expect("remove binned file");
    }
    backup(&laptop.env, &dek, &keys, laptop_device, documents).await;
    let second = server_versions(&laptop.env, &keys, documents, &laptop_source).await;
    assert_eq!(
        second.get("changing.txt").map(Vec::len),
        Some(2),
        "changing.txt has two versions: {second:?}"
    );
    let slot_2 = export(&export_env, &dek, user, storage).await;
    assert_ne!(slot_1, slot_2, "a new export goes to another slot");

    // GC after bin-expired.txt passed its bin retention (default 30 days).
    backdate_bin(&pool, latest_id(&first, "bin-expired.txt"), 60).await;
    let summary = gc_app::run_gc(&laptop.env, &dek).await.expect("run GC");
    assert_eq!(
        summary.versions_deleted, 1,
        "GC deletes exactly the expired bin version"
    );
    let slot_3 = export(&export_env, &dek, user, storage).await;
    assert!(
        slot_3 != slot_1 && slot_3 != slot_2,
        "three exports use the three slots"
    );

    let big_chunk_keys = chunk_keys(&pool, latest_id(&second, "media/big.bin")).await;
    assert!(
        big_chunk_keys.len() >= 2,
        "big.bin spans several chunks: {big_chunk_keys:?}"
    );

    Prepared {
        user,
        storage,
        slot_after_second_backup: slot_2,
        slot_after_gc: slot_3,
        big_chunk_keys,
        legacy_chunk_key,
        recovery_key: secret.to_display_string(),
    }
}

/// The exit criterion: after the server and its database are gone, the
/// recovery key and the storage folder alone give every file back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs PostgreSQL (DATABASE_URL); creates and drops its own database"]
async fn recover_after_server_database_is_dropped() {
    let work_dir = tempfile::tempdir().expect("work dir");
    let storage_root = work_dir.path().join("storage");
    let laptop_source = work_dir.path().join("laptop/Documents");
    let work_source = work_dir.path().join("workpc/Projects");
    let state_dir = work_dir.path().join("export-state");
    for dir in [&storage_root, &laptop_source, &work_source, &state_dir] {
        fs::create_dir_all(dir).expect("create dir");
    }

    // ── Online: real server, real backups, real exports ───────────────────
    let server = IsolatedServer::start().await;
    // Run in a task so the database is dropped even when a step panics.
    let online = tokio::spawn(prepare(
        server.base_url(),
        server.pool.clone(),
        storage_root.clone(),
        laptop_source.clone(),
        work_source.clone(),
        state_dir.clone(),
    ))
    .await;
    // ── The server and its database go away ───────────────────────────────
    server.stop_and_drop().await;
    let prepared = match online {
        Ok(prepared) => prepared,
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    };
    println!("server stopped and database dropped; recovering offline");

    // ── Offline: only the storage folder, the key and the tool ────────────
    let key_file = work_dir.path().join("recovery-key.txt");
    fs::write(
        &key_file,
        format!("Recovery key: {}\n", prepared.recovery_key),
    )
    .expect("key file");
    let from = storage_root.display().to_string();
    let key = key_file.display().to_string();
    let user_dir = storage_root.join(prepared.user.to_string());

    // The legacy chunk is really in the old format (no v2 header).
    let legacy_object = fs::read(storage_root.join(&prepared.legacy_chunk_key)).expect("legacy");
    assert_ne!(
        legacy_object[..4],
        CHUNK_V2_MAGIC,
        "legacy object has no v2 header"
    );

    // verify: every chunk of every listed version is present and intact.
    let verify = run_tool(&["verify", "--from", &from, "--key-file", &key]);
    assert_code(&verify, 0);
    assert!(
        stdout(&verify).contains("0 missing, 0 corrupt"),
        "{}",
        stdout(&verify)
    );

    // list: both devices, both folders, every file; the GC-deleted version is gone.
    let list = run_tool(&[
        "list",
        "--from",
        &from,
        "--key-file",
        &key,
        "--all-versions",
        "--include-bin",
    ]);
    assert_code(&list, 0);
    let listed = stdout(&list);
    println!("{listed}");
    assert!(
        listed.contains(&format!("(slot {})", prepared.slot_after_gc)),
        "the newest index (after GC) is used"
    );
    for expected in [
        "Device: Laptop (macos)",
        "Folder: Documents (",
        "Device: Work PC (windows)",
        "Folder: Projects (",
    ] {
        assert!(listed.contains(expected), "missing {expected:?}");
    }
    for (relative, _) in laptop_files_v1().iter().chain(work_pc_files().iter()) {
        if *relative == "bin-expired.txt" {
            continue;
        }
        assert!(
            listed.contains(&format!("    {relative}  v")),
            "{relative} not listed"
        );
    }
    assert!(listed.contains("    changing.txt  v2  "), "latest version");
    assert!(
        listed.contains("    changing.txt (v1)  v1  "),
        "older version"
    );
    assert!(
        !listed.contains("bin-expired.txt"),
        "a version GC deleted after its bin expiry is not listed"
    );
    // 10 laptop files + changing v1 + 2 work files (bin-expired gone).
    assert!(listed.contains("13 version(s) listed."), "{listed}");

    let default_list = run_tool(&["list", "--from", &from, "--key-file", &key]);
    assert_code(&default_list, 0);
    let default_listed = stdout(&default_list);
    assert!(
        default_listed.contains("11 version(s) listed."),
        "{default_listed}"
    );
    assert!(
        !default_listed.contains("bin-kept.txt"),
        "bin hidden by default"
    );

    // restore (latest, no bin): byte-identical to what was backed up last.
    let laptop_latest: Vec<(&str, Vec<u8>)> = laptop_files_v1()
        .into_iter()
        .filter(|(name, _)| !name.starts_with("bin-"))
        .map(|(name, content)| {
            if name == "changing.txt" {
                (name, CHANGING_V2.to_vec())
            } else {
                (name, content)
            }
        })
        .collect();
    let mut expected = expect_files(
        "Laptop/Documents",
        laptop_latest.iter().map(|(n, c)| (*n, c.as_slice())),
    );
    let work_files = work_pc_files();
    expected.extend(expect_files(
        "Work PC/Projects",
        work_files.iter().map(|(n, c)| (*n, c.as_slice())),
    ));
    let out = work_dir.path().join("restore-latest");
    let out_arg = out.display().to_string();
    let restore = run_tool(&[
        "restore",
        "--from",
        &from,
        "--key-file",
        &key,
        "--out",
        &out_arg,
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        hashes_below(&out),
        expected,
        "latest restore is byte-identical"
    );

    // --all-versions --include-bin: plus changing.txt v1 and the kept bin file.
    let out_all = work_dir.path().join("restore-all");
    let out_all_arg = out_all.display().to_string();
    let restore_all = run_tool(&[
        "restore",
        "--from",
        &from,
        "--key-file",
        &key,
        "--out",
        &out_all_arg,
        "--all-versions",
        "--include-bin",
    ]);
    assert_code(&restore_all, 0);
    let mut expected_all = expected.clone();
    expected_all.extend(expect_files(
        "Laptop/Documents",
        [
            ("changing (v1).txt", b"first version\n".as_slice()),
            (
                "bin-kept.txt",
                b"in the bin, still recoverable\n".as_slice(),
            ),
        ],
    ));
    assert_eq!(
        hashes_below(&out_all),
        expected_all,
        "older version and bin file"
    );

    // --all-versions alone: the older version, but not the bin file.
    let out_versions = work_dir.path().join("restore-versions");
    let out_versions_arg = out_versions.display().to_string();
    let restore_versions = run_tool(&[
        "restore",
        "--from",
        &from,
        "--key-file",
        &key,
        "--out",
        &out_versions_arg,
        "--all-versions",
    ]);
    assert_code(&restore_versions, 0);
    let versions_restored = hashes_below(&out_versions);
    assert!(versions_restored.contains_key("Laptop/Documents/changing (v1).txt"));
    assert!(
        !versions_restored.contains_key("Laptop/Documents/bin-kept.txt"),
        "the bin file needs --include-bin"
    );

    // A wrong key: exit 2, with a clear message.
    let wrong_key_file = work_dir.path().join("wrong-key.txt");
    let wrong = RecoverySecret::generate().expect("another key");
    fs::write(&wrong_key_file, wrong.to_display_string()).expect("wrong key file");
    let wrong_key = wrong_key_file.display().to_string();
    let refused = run_tool(&["list", "--from", &from, "--key-file", &wrong_key]);
    assert_code(&refused, 2);
    assert!(
        all_output(&refused).contains("does not open this backup"),
        "{}",
        all_output(&refused)
    );

    // The newest slot corrupted: the older slot is used and the skip reported.
    let newest_root = user_dir.join(root_name(prepared.storage, prepared.slot_after_gc));
    let original_root = fs::read(&newest_root).expect("newest root");
    let mut corrupted = original_root.clone();
    let middle = corrupted.len() / 2;
    corrupted[middle] ^= 0xFF;
    fs::write(&newest_root, &corrupted).expect("corrupt newest root");
    let fallback = run_tool(&["list", "--from", &from, "--key-file", &key, "--include-bin"]);
    let fallback_out = stdout(&fallback);
    println!("{fallback_out}");
    assert_code(&fallback, 0);
    assert!(
        fallback_out.contains(&format!("(slot {})", prepared.slot_after_second_backup)),
        "the next-newest slot is used: {fallback_out}"
    );
    assert!(
        fallback_out.contains(&format!("skipped slot {}", prepared.slot_after_gc)),
        "the skipped newest slot is reported: {fallback_out}"
    );
    assert!(
        fallback_out.contains("bin-expired.txt"),
        "the older index still lists the version GC deleted later"
    );
    fs::write(&newest_root, &original_root).expect("restore newest root");

    // A chunk deleted from storage: only its file fails (exit 1).
    let missing_chunk = storage_root.join(&prepared.big_chunk_keys[1]);
    fs::remove_file(&missing_chunk).expect("delete one chunk of big.bin");
    let verify_missing = run_tool(&["verify", "--from", &from, "--key-file", &key]);
    assert_code(&verify_missing, 1);
    let verify_out = stdout(&verify_missing);
    assert!(
        verify_out.contains("big.bin: 1 chunk(s) missing, 0 corrupt"),
        "{verify_out}"
    );
    assert_eq!(
        verify_out.matches("FAIL").count(),
        1,
        "only big.bin fails: {verify_out}"
    );
    let out_partial = work_dir.path().join("restore-partial");
    let out_partial_arg = out_partial.display().to_string();
    let partial = run_tool(&[
        "restore",
        "--from",
        &from,
        "--key-file",
        &key,
        "--out",
        &out_partial_arg,
    ]);
    assert_code(&partial, 1);
    let mut expected_partial = expected.clone();
    expected_partial.remove("Laptop/Documents/media/big.bin");
    assert_eq!(
        hashes_below(&out_partial),
        expected_partial,
        "every other file is restored and big.bin is not left half-written"
    );
}

// ---------------------------------------------------------------------------
// Measurement: server-side export paging at scale
// ---------------------------------------------------------------------------

/// Times `POST /api/recovery_export/page` over `RECOVERY_PAGING_VERSIONS`
/// versions (3 chunks each) seeded with SQL. A measurement, not a gate: it
/// prints the numbers and only fails if paging itself fails or loses rows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "measurement; needs PostgreSQL (DATABASE_URL) and RECOVERY_PAGING_VERSIONS"]
async fn measure_export_paging_at_scale() {
    let Some(count) = std::env::var("RECOVERY_PAGING_VERSIONS")
        .ok()
        .and_then(|v| v.parse::<i32>().ok())
    else {
        println!("RECOVERY_PAGING_VERSIONS not set; nothing measured");
        return;
    };
    let work_dir = tempfile::tempdir().expect("work dir");
    let server = IsolatedServer::start().await;
    let measured = tokio::spawn(measure_paging(
        server.base_url(),
        server.pool.clone(),
        work_dir.path().to_path_buf(),
        count,
    ))
    .await;
    server.stop_and_drop().await;
    if let Err(error) = measured {
        std::panic::resume_unwind(error.into_panic());
    }
}

/// Seeds `count` versions for a fresh account and pages through its export.
async fn measure_paging(base_url: url::Url, pool: PgPool, work_dir: PathBuf, count: i32) {
    let computer = Computer::new(base_url).await;
    let email = format!("rec-paging-{}@cloudless.test", Uuid::now_v7());
    user_app::create_user(
        &computer.env,
        UserCreateRequest {
            name: "Paging".to_string(),
            email: email.clone(),
            password: PASSWORD.to_string(),
        },
    )
    .await
    .expect("create user");
    let user = login(&computer.env, &email).await;
    let dek = Dek::generate().expect("dek");
    let keys = DerivedKeys::derive(&dek).expect("keys");
    let encrypted_config = AesGcmEncryptor::new(&dek)
        .expect("encryptor")
        .encrypt(
            &serde_json::to_vec(&RemoteStorageConfig::LocalFilesystem(
                LocalFilesystemConfig {
                    root_path: work_dir.display().to_string(),
                },
            ))
            .expect("json"),
        )
        .expect("encrypt");
    let storage = config_app::register_remote_storage(
        &computer.env,
        CreateRemoteStorageRequest {
            name: "Paging storage".to_string(),
            storage_type: RemoteStorageType::LocalFilesystem,
            config: encrypted_config.into(),
        },
    )
    .await
    .expect("storage")
    .id;
    let device_id = device(&computer.env, "Laptop", "macos").await;
    let config = backup_config(&computer.env, &keys, device_id, &work_dir, storage, "Docs").await;

    // Seed: `count` versions with 80-byte names, 3 distinct chunks each with
    // realistic storage_meta (key `{user}/{64 hex}`), and their junction rows.
    let seeding = Instant::now();
    sqlx::query(
        "INSERT INTO remote_file_versions (id, user_id, device_id, storage_id, encrypted_name,
             name_nonce, name_blind_index, version, size, status, status_history, backup_config_id)
         SELECT gen_random_uuid(), $1, $2, $3,
                decode(md5(i::text) || md5((i + 1)::text) || md5((i + 2)::text)
                       || md5((i + 3)::text) || md5((i + 4)::text), 'hex'),
                decode(substr(md5(i::text || 'n'), 1, 24), 'hex'),
                decode(md5(i::text || 'b'), 'hex'), 1, 12000000,
                '\"UploadCompleted\"'::jsonb, '[]'::jsonb, $4
           FROM generate_series(1, $5) AS i",
    )
    .bind(user)
    .bind(device_id)
    .bind(storage)
    .bind(config)
    .bind(count)
    .execute(&pool)
    .await
    .expect("seed versions");
    sqlx::query(
        "INSERT INTO chunks (id, hash, size, user_id, storage_id, storage_meta, status_history)
         SELECT gen_random_uuid(), sha256(i::text::bytea), 4194304, $1, $2,
                jsonb_build_object('ObjectStore', jsonb_build_object(
                    'key', $1::text || '/' || encode(sha256(i::text::bytea), 'hex'),
                    'hash', encode(sha256(i::text::bytea), 'hex'))),
                '[]'::jsonb
           FROM generate_series(1, $3 * 3) AS i",
    )
    .bind(user)
    .bind(storage)
    .bind(count)
    .execute(&pool)
    .await
    .expect("seed chunks");
    sqlx::query(
        "WITH v AS (SELECT id, row_number() OVER (ORDER BY id) - 1 AS n
                      FROM remote_file_versions WHERE user_id = $1),
              c AS (SELECT id, row_number() OVER (ORDER BY id) - 1 AS n
                      FROM chunks WHERE user_id = $1)
         INSERT INTO remote_file_version_chunks (remote_file_version_id, chunk_id, chunk_index, user_id)
         SELECT v.id, c.id, (c.n % 3)::int, $1 FROM v JOIN c ON c.n / 3 = v.n",
    )
    .bind(user)
    .execute(&pool)
    .await
    .expect("seed chunk refs");
    sqlx::query("ANALYZE remote_file_versions")
        .execute(&pool)
        .await
        .expect("analyze");
    sqlx::query("ANALYZE chunks")
        .execute(&pool)
        .await
        .expect("analyze");
    sqlx::query("ANALYZE remote_file_version_chunks")
        .execute(&pool)
        .await
        .expect("analyze");
    println!(
        "seeded {count} versions x 3 chunks in {:.1} s",
        seeding.elapsed().as_secs_f64()
    );

    // The plan of the version scan the export page runs (same predicate and order).
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id FROM remote_file_versions
          WHERE user_id = $1 AND storage_id = $2 AND id > $3
          ORDER BY id LIMIT 500",
    )
    .bind(user)
    .bind(storage)
    .bind(Uuid::nil())
    .fetch_all(&pool)
    .await
    .expect("explain");
    println!("plan of the version scan:\n  {}", plan.join("\n  "));

    let api = computer.env.recovery_export_api();
    let mut cursor = None;
    let mut times_ms = Vec::new();
    let mut versions = 0usize;
    let mut chunk_refs = 0usize;
    let mut response_bytes = 0usize;
    let total = Instant::now();
    loop {
        let started = Instant::now();
        let page = api
            .page(RecoveryExportPageRequest {
                storage_id: storage,
                cursor,
            })
            .await
            .expect("export page");
        times_ms.push(started.elapsed().as_secs_f64() * 1000.0);
        versions += page.versions.len();
        chunk_refs += page.versions.iter().map(|v| v.chunks.len()).sum::<usize>();
        response_bytes += serde_json::to_vec(&page).map(|b| b.len()).unwrap_or(0);
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    let total_s = total.elapsed().as_secs_f64();
    assert_eq!(
        versions,
        usize::try_from(count).unwrap_or(0),
        "every version paged once"
    );
    let mut sorted = times_ms.clone();
    sorted.sort_by(f64::total_cmp);
    let pick = |q: f64| sorted[((sorted.len() - 1) as f64 * q).round() as usize];
    let first: f64 = times_ms.iter().take(10).sum::<f64>() / times_ms.len().min(10) as f64;
    let last: f64 = times_ms.iter().rev().take(10).sum::<f64>() / times_ms.len().min(10) as f64;
    println!(
        "paging: {count} versions, {chunk_refs} chunk refs, {} pages, total {total_s:.2} s, \
         per page min {:.1} / median {:.1} / p95 {:.1} / max {:.1} ms, \
         first 10 avg {first:.1} ms, last 10 avg {last:.1} ms, ~{:.1} MiB JSON",
        times_ms.len(),
        pick(0.0),
        pick(0.5),
        pick(0.95),
        pick(1.0),
        response_bytes as f64 / (1024.0 * 1024.0)
    );
}
