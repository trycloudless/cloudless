//! End-to-end tests of the `cloudless-recover` binary.
//!
//! The backup folder is built the way a real one is: chunks sealed with the
//! real chunk codec (format v2), one golden chunk written by the released app
//! v0.7.0, and the recovery index written by the real export writer
//! (`export_storage`) through `LocalFsStorageAdaptor`. Only the server is
//! faked (it hands the writer its pages and the recovery-wrapped key).
//!
//! Reminder for future readers: the tool must never write outside `--out`,
//! never overwrite, and must say so (exit 1) when anything failed. Most tests
//! check one of those promises.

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
        recovery_index::{Slot, root_name},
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
const V070_PASSWORD: &str = "v0.7.0 compatibility fixture password";
/// The v0.7.0 account (its chunk object is named under it).
const V070_USER: &str = "0193a5b0-7c00-7000-8000-000000000070";
/// The storage the v0.7.0 chunk was uploaded to.
const V070_STORAGE: &str = "0193a5b0-7c00-7000-8000-0000000000a1";
const V070_KEY_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/wrapped_key.json"
));
const V070_CHUNK_JSON: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/chunk_row.json"
));
const V070_OBJECT: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../core/src/test_fixtures/v070/object.bin"
));

/// A valid recovery key (checksum included) used for every fixture.
const KEY: &str = "CLRK-EAQS-EIZE-EUTC-OKBJ-FIVS-YLJO-F4YD-CMRT-GQ2T-MNZY-HE5D-WPB5-HY7X-FWY";

/// The file v0.7.0 backed up: 200 numbered lines.
fn v070_plaintext() -> Vec<u8> {
    (0..200)
        .map(|i| format!("CloudLess v0.7.0 compatibility fixture, line {i}\n"))
        .collect::<String>()
        .into_bytes()
}

/// The v0.7.0 account key. Unwrapping it runs Argon2, so it is done once.
fn v070_dek() -> Dek {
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

fn uuid(text: &str) -> Uuid {
    Uuid::parse_str(text).expect("uuid")
}

fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).expect("time")
}

// ---------------------------------------------------------------------------
// Fake server and state for the real export writer
// ---------------------------------------------------------------------------

/// Serves one page holding everything, and the recovery-wrapped key.
struct FakeServer {
    page: RecoveryExportPageResponse,
    recovery_row: EncryptedData,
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
struct MemoryState(Mutex<HashMap<Uuid, RecoveryExportState>>);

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
struct Opener(PathBuf);

#[async_trait]
impl StorageOpenerPort for Opener {
    async fn open(&self, _dek: &Dek, _storage_id: Uuid) -> AppResult<Box<dyn StoragePort>> {
        let root = self.0.to_str().expect("utf-8 temp path");
        Ok(Box::new(LocalFsStorageAdaptor::new(root)?))
    }
}

/// The writer's environment: fake server, memory state, local storage.
struct ExportEnv {
    server: FakeServer,
    state: MemoryState,
    opener: Opener,
    flights: ExportFlights,
    user: Uuid,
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
const CHUNK: usize = 1000;

/// Two devices, one backed-up folder each:
/// - "Laptop" (macos), folder "Documents" = `/home/me/Documents`
/// - "Work PC" (windows), folder "Docs" = `C:\Users\me\Docs`
const LAPTOP: usize = 0;
const WORK_PC: usize = 1;

/// A backup folder under construction, plus the key file and output folder.
struct Fixture {
    dir: tempfile::TempDir,
    dek: Dek,
    metadata_key: [u8; 32],
    user: Uuid,
    storage: Uuid,
    devices: [Uuid; 2],
    configs: [Uuid; 2],
    versions: Vec<RecoveryExportVersion>,
}

impl Fixture {
    /// An empty backup of the v0.7.0 account with two devices.
    fn new() -> Self {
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
    fn store(&self) -> PathBuf {
        self.dir.path().join("store")
    }

    /// The account folder inside the storage.
    fn user_dir(&self) -> PathBuf {
        self.store().join(self.user.to_string())
    }

    fn key_file(&self) -> PathBuf {
        self.dir.path().join("key.txt")
    }

    fn out(&self) -> PathBuf {
        self.dir.path().join("out")
    }

    /// Encrypts a name with the account's metadata key.
    fn encrypt(&self, text: &str) -> (Vec<u8>, Vec<u8>) {
        encrypt_bytes(text.as_bytes(), &self.metadata_key).expect("encrypt")
    }

    /// Seals `content` as v2 chunks into the storage; returns their index rows.
    fn seal(&self, content: &[u8]) -> Vec<RecoveryExportChunk> {
        let codec = ChunkCodec::new(&self.dek).expect("codec");
        let compressor = ZstdCompressor::new(4);
        content
            .chunks(CHUNK)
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
    fn add(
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

    /// Adds the v0.7.0 golden chunk as `path` (legacy format, nonce in the row).
    fn add_legacy(&mut self, device: usize, path: &str) {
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

    fn push(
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
    fn export(&self, generated_at: DateTime<Utc>) -> Slot {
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
    fn run(&self, args: &[&str]) -> Output {
        let mut all: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        all.push("--key-file".into());
        all.push(self.key_file().display().to_string());
        run_tool(&all)
    }

    /// `<out>/<device>/<folder>/<relative>`.
    fn restored(&self, device: &str, folder: &str, relative: &str) -> PathBuf {
        self.out().join(device).join(folder).join(relative)
    }
}

/// Runs the binary with no stdin (so a missing key file can never block).
fn run_tool(args: &[String]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cloudless-recover"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("the binary runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Asserts the exit code, showing the output on failure.
fn assert_code(output: &Output, code: i32) {
    assert_eq!(
        output.status.code(),
        Some(code),
        "stdout:\n{}\nstderr:\n{}",
        stdout(output),
        stderr(output)
    );
}

/// Content of `n` bytes that differs per `seed` and spans several chunks.
fn content(seed: u8, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// Every file below `dir` (recursively), as paths relative to `dir`.
fn files_below(dir: &Path) -> Vec<String> {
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

/// The common fixture: two text files with two versions and a binary file on
/// the laptop, a Windows file on the work PC, and the v0.7.0 golden file.
fn standard_fixture() -> Fixture {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/a.txt",
        1,
        &content(1, 2500),
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/a.txt",
        2,
        &content(2, 3100),
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/sub/b.bin",
        1,
        &content(3, 4321),
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"C:\Users\me\Docs\report.pdf",
        1,
        &content(4, 1800),
        RecoveryExportVersionState::Active,
    );
    f.add_legacy(LAPTOP, "/home/me/Documents/legacy.txt");
    f.export(at(1_765_000_000));
    f
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

/// list shows devices, folders and the latest version of each file; verify
/// finds every chunk intact; restore writes byte-identical files (v2 chunks
/// and the v0.7.0 legacy chunk) and names what is not restored.
#[test]
fn list_verify_and_restore_round_trip() {
    let f = standard_fixture();
    let store = f.store().display().to_string();

    let list = f.run(&["list", "--from", &store]);
    assert_code(&list, 0);
    let text = stdout(&list);
    for expected in [
        "Device: Laptop (macos)",
        "Device: Work PC (windows)",
        "Folder: Documents",
        "a.txt  v2",
        "sub/b.bin",
        "report.pdf",
        "legacy.txt",
        "2025-12-06 05:46:40 UTC",
    ] {
        assert!(text.contains(expected), "list lacks {expected:?}:\n{text}");
    }
    assert!(
        !text.contains("a.txt (v1)"),
        "older versions only with --all-versions"
    );

    let verify = f.run(&["verify", "--from", &store]);
    assert_code(&verify, 0);
    assert!(
        stdout(&verify).contains("0 missing, 0 corrupt"),
        "{}",
        stdout(&verify)
    );
    assert!(!f.out().exists(), "verify writes nothing");

    let out = f.out().display().to_string();
    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "sub/b.bin")).expect("b"),
        content(3, 4321)
    );
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "report.pdf")).expect("pdf"),
        content(4, 1800)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "legacy.txt")).expect("legacy"),
        v070_plaintext()
    );
    let text = stdout(&restore);
    assert!(text.contains("Restored 4 file(s)"), "{text}");
    assert!(text.contains("Not restored: file permissions"), "{text}");
    assert_eq!(files_below(&f.out()).len(), 4, "no temp files are left");

    // A second restore into the same folder never overwrites: ` (1)` names.
    fs::write(
        f.restored("Laptop", "Documents", "a.txt"),
        b"edited by the user",
    )
    .expect("edit");
    let again = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&again, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        b"edited by the user"
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a (1).txt")).expect("a (1)"),
        content(2, 3100)
    );
}

/// --match restores only paths containing the text, ignoring case.
#[test]
fn match_filters_by_original_path() {
    let f = standard_fixture();
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
        "--match",
        "SUB/B",
    ]);
    assert_code(&restore, 0);
    assert_eq!(files_below(&f.out()), ["Laptop/Documents/sub/b.bin"]);
}

/// A wrong key exits 2 with a clear message and is never echoed.
#[test]
fn wrong_key_exits_two_without_echoing_it() {
    let f = standard_fixture();
    let wrong = RecoverySecret::generate()
        .expect("secret")
        .to_display_string();
    let wrong_file = f.dir.path().join("wrong.txt");
    fs::write(&wrong_file, &wrong).expect("write");
    let output = run_tool(&[
        "list".into(),
        "--from".into(),
        f.store().display().to_string(),
        "--key-file".into(),
        wrong_file.display().to_string(),
    ]);
    assert_code(&output, 2);
    assert!(
        stderr(&output).contains("does not open this backup"),
        "{}",
        stderr(&output)
    );
    let all = format!("{}{}", stdout(&output), stderr(&output));
    assert!(
        !all.contains(&wrong) && !all.contains(KEY),
        "the key is never printed"
    );
}

/// A deleted chunk fails its file (exit 1) without a fallback to an older
/// version; every other file is still restored and verify counts it missing.
#[test]
fn deleted_chunk_fails_only_its_file() {
    let f = standard_fixture();
    let store = f.store().display().to_string();
    let b_chunk = f.versions[2].chunks[1].clone();
    let ChunkStorageMeta::ObjectStore(meta) = &b_chunk.storage_meta;
    fs::remove_file(f.user_dir().join(&meta.hash)).expect("delete chunk");

    let verify = f.run(&["verify", "--from", &store]);
    assert_code(&verify, 1);
    assert!(stdout(&verify).contains("1 missing"), "{}", stdout(&verify));

    let out = f.out().display().to_string();
    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 1);
    let text = stdout(&restore);
    assert!(
        text.contains("FAIL Laptop/Documents/sub/b.bin: 1 chunk(s) missing"),
        "{text}"
    );
    assert!(
        text.contains("Restored 3 file(s)") && text.contains("failed 1"),
        "{text}"
    );
    assert!(!f.restored("Laptop", "Documents", "sub/b.bin").exists());
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
}

/// A truncated newest root: the older slot is used, and the skip is reported.
#[test]
fn truncated_newest_slot_falls_back_to_the_older_one() {
    let mut f = standard_fixture();
    f.add(
        LAPTOP,
        "/home/me/Documents/new.txt",
        1,
        b"only in the newer index",
        RecoveryExportVersionState::Active,
    );
    let newest = f.export(at(1_766_000_000));
    let root = f.user_dir().join(root_name(f.storage, newest));
    let bytes = fs::read(&root).expect("root");
    fs::write(&root, &bytes[..bytes.len() / 2]).expect("truncate");

    let list = f.run(&["list", "--from", &f.store().display().to_string()]);
    assert_code(&list, 0);
    let text = stdout(&list);
    assert!(text.contains(&format!("skipped slot {newest}")), "{text}");
    assert!(
        text.contains("index from 2025-12-06 05:46:40 UTC"),
        "older index used:\n{text}"
    );
    assert!(!text.contains("new.txt"), "{text}");
}

/// Hostile names are contained: `..` fails, absolute names land under the
/// folder, Windows paths are stripped of their source folder, and a link
/// planted in --out is never followed.
#[test]
fn malicious_paths_stay_inside_out() {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/../../../tmp/evil.txt",
        1,
        b"evil",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/etc/passwd-copy",
        1,
        b"absolute",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/CON.txt",
        1,
        b"reserved",
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"C:\Users\me\Docs\sub\w.txt",
        1,
        b"windows",
        RecoveryExportVersionState::Active,
    );
    f.add(
        WORK_PC,
        r"c:\users\ME\docs\Case.txt",
        1,
        b"case",
        RecoveryExportVersionState::Active,
    );
    f.export(at(1_765_000_000));

    // A link where the Work PC folder will go, pointing outside --out.
    let outside = f.dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside");
    fs::create_dir_all(f.out()).expect("out");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, f.out().join("Work PC")).expect("symlink");

    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 1);
    let text = stdout(&restore);
    assert!(text.contains("FAIL") && text.contains("evil.txt"), "{text}");
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "etc/passwd-copy")).expect("abs"),
        b"absolute"
    );
    // Reserved Windows names are only renamed where they are reserved.
    let reserved = if cfg!(windows) { "_CON.txt" } else { "CON.txt" };
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", reserved)).expect("reserved"),
        b"reserved"
    );
    assert!(
        files_below(&outside).is_empty(),
        "nothing written through the link"
    );
    assert!(!f.dir.path().join("tmp/evil.txt").exists());

    // Without the link the Windows files restore relative to their folder.
    fs::remove_file(f.out().join("Work PC")).expect("unlink");
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 1);
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "sub/w.txt")).expect("w"),
        b"windows"
    );
    assert_eq!(
        fs::read(f.restored("Work PC", "Docs", "Case.txt")).expect("case"),
        b"case"
    );
}

/// A download split over two folders (one nested) restores fully.
#[test]
fn split_download_folders_are_combined() {
    let f = standard_fixture();
    let second = f.dir.path().join("part2/deeper/user (1)");
    fs::create_dir_all(&second).expect("second");
    // Every other chunk (in name order) goes to the second, nested folder.
    let mut chunks: Vec<String> = fs::read_dir(f.user_dir())
        .expect("read")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .filter(|name| name.len() == 64)
        .collect();
    chunks.sort();
    assert!(chunks.len() > 4, "the fixture has several chunks");
    for name in chunks.iter().step_by(2) {
        fs::rename(f.user_dir().join(name), second.join(name)).expect("move");
    }
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        &f.dir.path().join("part2").display().to_string(),
        "--out",
        &out,
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "sub/b.bin")).expect("b"),
        content(3, 4321)
    );
}

/// A damaged chunk with a good `name (1)` copy (a re-download) is restored
/// from the good copy; verify agrees.
#[test]
fn duplicate_chunk_copy_is_used_when_the_first_is_damaged() {
    let f = standard_fixture();
    let ChunkStorageMeta::ObjectStore(meta) = &f.versions[1].chunks[0].storage_meta;
    let original = f.user_dir().join(&meta.hash);
    fs::rename(&original, f.user_dir().join(format!("{} (1)", meta.hash))).expect("rename");
    fs::write(&original, b"CLv2 damaged download").expect("damage");

    let store = f.store().display().to_string();
    assert_code(&f.run(&["verify", "--from", &store]), 0);
    let out = f.out().display().to_string();
    assert_code(&f.run(&["restore", "--from", &store, "--out", &out]), 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
}

/// --all-versions also restores older versions as `name (vN).ext`.
#[test]
fn all_versions_restores_older_versions_with_a_suffix() {
    let f = standard_fixture();
    let out = f.out().display().to_string();
    let restore = f.run(&[
        "restore",
        "--from",
        &f.store().display().to_string(),
        "--out",
        &out,
        "--all-versions",
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a.txt")).expect("a"),
        content(2, 3100)
    );
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "a (v1).txt")).expect("a v1"),
        content(1, 2500)
    );
}

/// A file only in the bin is skipped by default and restored with
/// --include-bin; a file whose newest version is in the bin restores its
/// newest active version by default.
#[test]
fn include_bin_adds_files_in_the_bin() {
    let mut f = Fixture::new();
    f.add(
        LAPTOP,
        "/home/me/Documents/gone.txt",
        1,
        b"deleted file",
        RecoveryExportVersionState::Bin,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/kept.txt",
        1,
        b"active one",
        RecoveryExportVersionState::Active,
    );
    f.add(
        LAPTOP,
        "/home/me/Documents/kept.txt",
        2,
        b"binned one",
        RecoveryExportVersionState::Bin,
    );
    f.export(at(1_765_000_000));
    let store = f.store().display().to_string();
    let out = f.out().display().to_string();

    let restore = f.run(&["restore", "--from", &store, "--out", &out]);
    assert_code(&restore, 0);
    assert!(
        stdout(&restore).contains("skipped 1"),
        "{}",
        stdout(&restore)
    );
    assert!(!f.restored("Laptop", "Documents", "gone.txt").exists());
    assert_eq!(
        fs::read(f.restored("Laptop", "Documents", "kept.txt")).expect("kept"),
        b"active one"
    );

    let out2 = f.dir.path().join("out2");
    let restore = f.run(&[
        "restore",
        "--from",
        &store,
        "--out",
        &out2.display().to_string(),
        "--include-bin",
    ]);
    assert_code(&restore, 0);
    assert_eq!(
        fs::read(out2.join("Laptop/Documents/gone.txt")).expect("gone"),
        b"deleted file"
    );
}

/// An empty --from folder: nothing to open, exit 2.
#[test]
fn empty_folder_exits_two() {
    let f = Fixture::new();
    fs::remove_dir_all(f.store()).expect("clear");
    fs::create_dir_all(f.store()).expect("empty");
    let output = f.run(&["list", "--from", &f.store().display().to_string()]);
    assert_code(&output, 2);
    assert!(
        stderr(&output).contains("no CloudLess recovery data"),
        "{}",
        stderr(&output)
    );
}
