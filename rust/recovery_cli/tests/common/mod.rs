//! Shared fixture for the `cloudless-recover` integration tests.
//!
//! Builds a backup folder the way a real one is: chunks sealed with the real
//! chunk codec (format v2), one golden chunk written by the released app
//! v0.7.0, and the recovery index written by the real export writer
//! (`export_storage`) through `LocalFsStorageAdaptor`. Only the server is
//! faked (it hands the writer its pages and the recovery-wrapped key).
//!
//! Used by `tests/recover.rs` (behaviour tests) and
//! `tests/artifact_fixture.rs` (the fixture the release workflow runs the
//! built artifacts against). Not every test crate uses every helper.

#![allow(dead_code)]

use std::{
    collections::HashMap,
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Mutex, OnceLock},
};

use api_types::{
    chunk::{ChunkObjectStoreMeta, ChunkStorageMeta, CreateChunkRequest},
    encrypted_dek::{
        GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
        StoreEncryptedDekResponse,
    },
    error::ApiError,
    recovery_export::{
        GetRecoveryExportSettingsResponse, RecoveryExportChunk, RecoveryExportConfig,
        RecoveryExportDevice, RecoveryExportPageRequest, RecoveryExportPageResponse,
        RecoveryExportVersion, RecoveryExportVersionState, UpdateRecoveryExportSettingsRequest,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use cloudless_core::{
    adapters::{local_fs_storage_adaptor::LocalFsStorageAdaptor, zstd_compressor::ZstdCompressor},
    applications::recovery_export::{
        application::{ExportOutcome, export_storage},
        env::RecoveryExportEnv,
        state::ExportFlights,
    },
    domain::{
        chunk_codec::ChunkCodec,
        chunk_format_v2::{ChunkIdScheme, seal_chunk_v2},
        dek::Dek,
        derived_keys::DerivedKeys,
        kdf_settings::WrappedKeySalt,
        kek::Kek,
        metadata_crypto::encrypt_bytes,
        recovery_index::Slot,
        recovery_key::{RecoveryKey, RecoverySecret},
    },
    model::{
        base::{AppResult, EncryptedData},
        recovery_export::RecoveryExportState,
    },
    ports::{
        Compressor,
        api::{
            ApiClientError, ApiResult, encrypted_dek_api_port::EncryptedDekApiPort,
            recovery_export_api_port::RecoveryExportApiPort,
        },
        recovery_export_state::RecoveryExportStateStore,
        storage::StoragePort,
        storage_opener::StorageOpenerPort,
    },
};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// The v0.7.0 golden data (shared with the core crate's compatibility tests)
// ---------------------------------------------------------------------------

/// Password the v0.7.0 account key was wrapped with.
pub const V070_PASSWORD: &str = "v0.7.0 compatibility fixture password";
/// The v0.7.0 account (its chunk object is named under it).
pub const V070_USER: &str = "0193a5b0-7c00-7000-8000-000000000070";
/// The storage the v0.7.0 chunk was uploaded to.
pub const V070_STORAGE: &str = "0193a5b0-7c00-7000-8000-0000000000a1";
pub const V070_KEY_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/wrapped_key.json"
));
pub const V070_CHUNK_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/chunk_row.json"
));
pub const V070_OBJECT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/object.bin"
));

/// A valid recovery key (checksum included) used for every fixture.
pub const KEY: &str = "CLRK-EAQS-EIZE-EUTC-OKBJ-FIVS-YLJO-F4YD-CMRT-GQ2T-MNZY-HE5D-WPB5-HY7X-FWY";

/// The file v0.7.0 backed up: 200 numbered lines.
pub fn v070_plaintext() -> Vec<u8> {
    (0..200)
        .map(|i| format!("CloudLess v0.7.0 compatibility fixture, line {i}\n"))
        .collect::<String>()
        .into_bytes()
}

/// The v0.7.0 account key. Unwrapping it runs Argon2, so it is done once.
pub fn v070_dek() -> Dek {
    static DEK: OnceLock<Dek> = OnceLock::new();
    DEK.get_or_init(|| {
        let row: StoreEncryptedDekRequest =
            serde_json::from_str(V070_KEY_JSON).expect("v0.7.0 key row parses");
        let salt = WrappedKeySalt::parse(&row.salt).expect("salt parses");
        let kek = Kek::derive_for(V070_PASSWORD, &salt).expect("kek");
        let blob = EncryptedData::try_from(row.encrypted_key).expect("blob");
        Dek::decrypt_dek(&kek, &blob).expect("v0.7.0 key unlocks")
    })
    .clone()
}

pub fn uuid(text: &str) -> Uuid {
    Uuid::parse_str(text).expect("uuid")
}

pub fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).expect("time")
}

// ---------------------------------------------------------------------------
// Fake server and state for the real export writer
// ---------------------------------------------------------------------------

/// Serves one page holding everything, and the recovery-wrapped key.
pub struct FakeServer {
    pub page: RecoveryExportPageResponse,
    pub recovery_row: EncryptedData,
}

#[async_trait]
impl RecoveryExportApiPort for FakeServer {
    async fn page(
        &self,
        _request: RecoveryExportPageRequest,
    ) -> ApiResult<RecoveryExportPageResponse> {
        Ok(self.page.clone())
    }
    async fn get_settings(&self) -> ApiResult<GetRecoveryExportSettingsResponse> {
        Ok(GetRecoveryExportSettingsResponse { enabled: true })
    }
    async fn update_settings(
        &self,
        _request: UpdateRecoveryExportSettingsRequest,
    ) -> ApiResult<()> {
        Ok(())
    }
}

#[async_trait]
impl EncryptedDekApiPort for FakeServer {
    async fn store(&self, _r: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        Err(ApiClientError::Api(ApiError::Forbidden))
    }
    async fn create(&self, _r: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        Err(ApiClientError::Api(ApiError::Forbidden))
    }
    async fn get(&self, _r: GetEncryptedDekRequest) -> ApiResult<GetEncryptedDekResponse> {
        Ok(GetEncryptedDekResponse {
            encrypted_key: self.recovery_row.clone().into(),
            salt: String::new(),
        })
    }
}

/// Export state kept in memory; each export starts empty so it always writes.
#[derive(Default)]
pub struct MemoryState(pub Mutex<HashMap<Uuid, RecoveryExportState>>);

#[async_trait]
impl RecoveryExportStateStore for MemoryState {
    async fn load(&self, user_id: Uuid) -> AppResult<RecoveryExportState> {
        Ok(self
            .0
            .lock()
            .expect("lock")
            .get(&user_id)
            .cloned()
            .unwrap_or_default())
    }
    async fn save(&self, user_id: Uuid, state: &RecoveryExportState) -> AppResult<()> {
        self.0.lock().expect("lock").insert(user_id, state.clone());
        Ok(())
    }
}

/// Opens the backup folder as a local-folder storage.
pub struct Opener(pub PathBuf);

#[async_trait]
impl StorageOpenerPort for Opener {
    async fn open(&self, _dek: &Dek, _storage_id: Uuid) -> AppResult<Box<dyn StoragePort>> {
        let root = self.0.to_str().expect("utf-8 temp path");
        Ok(Box::new(LocalFsStorageAdaptor::new(root)?))
    }
}

/// The writer's environment: fake server, memory state, local storage.
pub struct ExportEnv {
    pub server: FakeServer,
    pub state: MemoryState,
    pub opener: Opener,
    pub flights: ExportFlights,
    pub user: Uuid,
}

impl RecoveryExportEnv for ExportEnv {
    type RecoveryExportApi = FakeServer;
    type EncryptedDekApi = FakeServer;
    type StateStore = MemoryState;
    type StorageOpener = Opener;

    fn recovery_export_api(&self) -> &FakeServer {
        &self.server
    }
    fn encrypted_dek_api(&self) -> &FakeServer {
        &self.server
    }
    fn state_store(&self) -> &MemoryState {
        &self.state
    }
    fn storage_opener(&self) -> &Opener {
        &self.opener
    }
    fn export_flights(&self) -> &ExportFlights {
        &self.flights
    }
    fn current_user(&self) -> impl Future<Output = Option<Uuid>> + Send {
        let user = self.user;
        async move { Some(user) }
    }
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// Chunk size used when sealing fixture files (small, so files have several).
pub const CHUNK: usize = 1000;

/// Two devices, one backed-up folder each:
/// - "Laptop" (macos), folder "Documents" = `/home/me/Documents`
/// - "Work PC" (windows), folder "Docs" = `C:\Users\me\Docs`
pub const LAPTOP: usize = 0;
pub const WORK_PC: usize = 1;

/// A backup folder under construction, plus the key file and output folder.
pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub dek: Dek,
    pub metadata_key: [u8; 32],
    pub user: Uuid,
    pub storage: Uuid,
    pub devices: [Uuid; 2],
    pub configs: [Uuid; 2],
    pub versions: Vec<RecoveryExportVersion>,
}

impl Fixture {
    /// An empty backup of the v0.7.0 account with two devices.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let dek = v070_dek();
        let metadata_key = *DerivedKeys::derive(&dek).expect("keys").metadata_key;
        let fixture = Self {
            dir,
            dek,
            metadata_key,
            user: uuid(V070_USER),
            storage: uuid(V070_STORAGE),
            devices: [Uuid::now_v7(), Uuid::now_v7()],
            configs: [Uuid::now_v7(), Uuid::now_v7()],
            versions: Vec::new(),
        };
        fs::create_dir_all(fixture.user_dir()).expect("store");
        fs::write(fixture.key_file(), format!("Recovery key: {KEY}\n")).expect("key file");
        fixture
    }

    /// The downloaded storage folder (what `--from` points at).
    pub fn store(&self) -> PathBuf {
        self.dir.path().join("store")
    }

    /// The account folder inside the storage.
    pub fn user_dir(&self) -> PathBuf {
        self.store().join(self.user.to_string())
    }

    pub fn key_file(&self) -> PathBuf {
        self.dir.path().join("key.txt")
    }

    pub fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    /// Encrypts a name with the account's metadata key.
    pub fn encrypt(&self, text: &str) -> (Vec<u8>, Vec<u8>) {
        encrypt_bytes(text.as_bytes(), &self.metadata_key).expect("encrypt")
    }

    /// Seals `content` as v2 chunks of [`CHUNK`] bytes into the storage;
    /// returns their index rows.
    pub fn seal(&self, content: &[u8]) -> Vec<RecoveryExportChunk> {
        self.seal_with_chunk_size(content, CHUNK)
    }

    /// Seals `content` as v2 chunks of `chunk_size` bytes. Large files use a
    /// realistic size (1 MiB) so the fixture does not hold thousands of
    /// tiny chunk objects.
    pub fn seal_with_chunk_size(
        &self,
        content: &[u8],
        chunk_size: usize,
    ) -> Vec<RecoveryExportChunk> {
        let codec = ChunkCodec::new(&self.dek).expect("codec");
        let compressor = ZstdCompressor::new(4);
        content
            .chunks(chunk_size)
            .map(|plaintext| {
                let id = codec.v2_keys().chunk_id(plaintext);
                let compressed = compressor.compress(plaintext).expect("compress");
                let object =
                    seal_chunk_v2(codec.v2_keys(), ChunkIdScheme::HmacSha256, &id, &compressed)
                        .expect("seal");
                let name = hex::encode(id);
                fs::write(self.user_dir().join(&name), object).expect("chunk");
                RecoveryExportChunk {
                    hash: id.to_vec(),
                    size: plaintext.len() as u64,
                    storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
                        key: format!("{}/{name}", self.user),
                        hash: name,
                        encryption: None,
                    }),
                }
            })
            .collect()
    }

    /// Adds version `number` of `path` (an original absolute path) in the
    /// folder of `device`.
    pub fn add(
        &mut self,
        device: usize,
        path: &str,
        number: u32,
        content: &[u8],
        state: RecoveryExportVersionState,
    ) {
        let chunks = self.seal(content);
        self.push(device, path, number, content.len(), state, chunks);
    }

    /// Like [`Fixture::add`], with chunks of `chunk_size` bytes.
    pub fn add_with_chunk_size(
        &mut self,
        device: usize,
        path: &str,
        number: u32,
        content: &[u8],
        state: RecoveryExportVersionState,
        chunk_size: usize,
    ) {
        let chunks = self.seal_with_chunk_size(content, chunk_size);
        self.push(device, path, number, content.len(), state, chunks);
    }

    /// Adds the v0.7.0 golden chunk as `path` (legacy format, nonce in the row).
    pub fn add_legacy(&mut self, device: usize, path: &str) {
        let row: CreateChunkRequest = serde_json::from_str(V070_CHUNK_JSON).expect("chunk row");
        let ChunkStorageMeta::ObjectStore(meta) = &row.storage_meta;
        fs::write(self.user_dir().join(&meta.hash), V070_OBJECT).expect("legacy chunk");
        let chunk = RecoveryExportChunk {
            hash: row.hash.clone(),
            size: row.size,
            storage_meta: row.storage_meta.clone(),
        };
        self.push(
            device,
            path,
            1,
            v070_plaintext().len(),
            RecoveryExportVersionState::Active,
            vec![chunk],
        );
    }

    pub fn push(
        &mut self,
        device: usize,
        path: &str,
        number: u32,
        size: usize,
        state: RecoveryExportVersionState,
        chunks: Vec<RecoveryExportChunk>,
    ) {
        let (encrypted_name, name_nonce) = self.encrypt(path);
        self.versions.push(RecoveryExportVersion {
            id: Uuid::now_v7(),
            config_id: self.configs[device],
            device_id: self.devices[device],
            encrypted_name,
            name_nonce,
            version: number,
            size: size as u64,
            modified_at: at(1_700_000_000 + i64::from(number)),
            state,
            chunks,
        });
    }

    /// Runs the real export writer once; returns the slot it wrote.
    pub fn export(&self, generated_at: DateTime<Utc>) -> Slot {
        let (laptop_dir, laptop_nonce) = self.encrypt("/home/me/Documents");
        let (pc_dir, pc_nonce) = self.encrypt(r"C:\Users\me\Docs");
        let page = RecoveryExportPageResponse {
            generated_at,
            devices: vec![
                RecoveryExportDevice {
                    id: self.devices[LAPTOP],
                    display_name: Some("Laptop".into()),
                    platform: "macos".into(),
                },
                RecoveryExportDevice {
                    id: self.devices[WORK_PC],
                    display_name: Some("Work PC".into()),
                    platform: "windows".into(),
                },
            ],
            configs: vec![
                RecoveryExportConfig {
                    id: self.configs[LAPTOP],
                    device_id: self.devices[LAPTOP],
                    display_name: "Documents".into(),
                    encrypted_source_dir: laptop_dir,
                    source_dir_nonce: laptop_nonce,
                },
                RecoveryExportConfig {
                    id: self.configs[WORK_PC],
                    device_id: self.devices[WORK_PC],
                    display_name: "Docs".into(),
                    encrypted_source_dir: pc_dir,
                    source_dir_nonce: pc_nonce,
                },
            ],
            versions: self.versions.clone(),
            skipped_versions: 0,
            next_cursor: None,
        };
        let secret = RecoverySecret::from_display_string(KEY).expect("key");
        let recovery_row = RecoveryKey::derive(&secret)
            .expect("derive")
            .encrypt_dek(&self.dek)
            .expect("wrap");
        let env = ExportEnv {
            server: FakeServer { page, recovery_row },
            state: MemoryState::default(),
            opener: Opener(self.store()),
            flights: ExportFlights::new(),
            user: self.user,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        match runtime.block_on(export_storage(&env, &self.dek, self.user, self.storage)) {
            ExportOutcome::Written { slot, .. } => slot,
            other => panic!("export did not write: {other:?}"),
        }
    }

    /// Runs the tool with `args` and the fixture's key file.
    pub fn run(&self, args: &[&str]) -> Output {
        let mut all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        all.push("--key-file".into());
        all.push(self.key_file().display().to_string());
        run_tool(&all)
    }

    /// `<out>/<device>/<folder>/<relative>`.
    pub fn restored(&self, device: &str, folder: &str, relative: &str) -> PathBuf {
        self.out().join(device).join(folder).join(relative)
    }
}

/// Environment variable that points the tests at an already built
/// `cloudless-recover` (for example a release artifact) instead of the binary
/// cargo just built for this test run.
pub const EXTERNAL_BINARY_ENV: &str = "CLOUDLESS_RECOVER_BIN";

/// The binary under test: `$CLOUDLESS_RECOVER_BIN` when set and not empty,
/// otherwise the one cargo built for this package.
pub fn tool_path() -> PathBuf {
    match std::env::var_os(EXTERNAL_BINARY_ENV) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => PathBuf::from(env!("CARGO_BIN_EXE_cloudless-recover")),
    }
}

/// Runs the binary with no stdin (so a missing key file can never block).
pub fn run_tool(args: &[String]) -> Output {
    Command::new(tool_path())
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs")
}

pub fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

pub fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Asserts the exit code, showing the output on failure.
pub fn assert_code(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output)
    );
}

/// Content of `n` bytes that differs per `seed` and spans several chunks.
pub fn content(seed: u8, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// Every file below `dir` (recursively), as paths relative to `dir`.
pub fn files_below(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).expect("read_dir") {
            let path = entry.expect("entry").path();
            let meta = fs::symlink_metadata(&path).expect("meta");
            if meta.is_dir() {
                stack.push(path);
            } else {
                found.push(path.strip_prefix(dir).expect("below").display().to_string());
            }
        }
    }
    found.sort();
    found
}
