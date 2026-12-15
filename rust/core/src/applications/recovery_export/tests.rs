//! Tests of the recovery export writer against a fake environment: a scripted
//! server, an in-memory (or real local-folder) storage and an in-memory state.
//!
//! Reminder for future readers: the writer must never write a partial index,
//! must write the root only after all parts, and must leave the two slots it
//! did not choose untouched. Most tests below check one of those promises.

use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use api_types::{
    chunk::{ChunkObjectStoreMeta, ChunkStorageMeta},
    encrypted_dek::{
        GetEncryptedDekRequest, GetEncryptedDekResponse, StoreEncryptedDekRequest,
        StoreEncryptedDekResponse,
    },
    error::ApiError,
    recovery_export::{
        GetRecoveryExportSettingsResponse, RecoveryExportChunk, RecoveryExportConfig,
        RecoveryExportDevice, RecoveryExportPageRequest, RecoveryExportPageResponse,
        RecoveryExportStatus, RecoveryExportVersion, RecoveryExportVersionState,
        UpdateRecoveryExportSettingsRequest,
    },
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use uuid::Uuid;

use super::{
    application::{
        ExportOutcome, HOW_TO_RECOVER_TEXT, RecoveryExportError, body_hash, build_body,
        export_status, export_storage, export_storages, get_export_setting, is_unchanged,
        remove_recovery_data, set_export_enabled, status_rows,
    },
    env::RecoveryExportEnv,
    state::{ExportFlights, memory_store::InMemoryStateStore},
};
use crate::{
    adapters::local_fs_storage_adaptor::LocalFsStorageAdaptor,
    domain::{
        dek::Dek,
        recovery_index::{
            HOW_TO_NAME, KEYFILE_NAME, MAX_OBJECT_LEN, RecoveryIndexBody, RecoveryIndexKeys,
            RecoveryKeyfile, Slot, assemble, decode_root, object_key, part_name, root_name,
        },
        recovery_key::{RecoveryKey, RecoverySecret},
    },
    model::{
        app_error::AppError,
        base::{AppResult, EncryptedData},
        file::ObjectKey,
        recovery_export::{RecoveryExportState, StorageExportRecord},
    },
    ports::{
        api::{
            ApiClientError, ApiResult,
            encrypted_dek_api_port::EncryptedDekApiPort,
            recovery_export_api_port::{RECOVERY_EXPORT_ROUTE_RESOURCE, RecoveryExportApiPort},
        },
        storage::StoragePort,
        storage_opener::StorageOpenerPort,
    },
};

// ---------------------------------------------------------------------------
// Fixture data
// ---------------------------------------------------------------------------

/// Ids shared by one test's pages.
#[derive(Clone, Copy)]
struct Ids {
    user: Uuid,
    storage: Uuid,
    device: Uuid,
    config: Uuid,
}

impl Ids {
    fn new() -> Self {
        Self {
            user: Uuid::now_v7(),
            storage: Uuid::now_v7(),
            device: Uuid::now_v7(),
            config: Uuid::now_v7(),
        }
    }
}

fn at(secs: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(secs, 0).expect("valid time")
}

/// A chunk whose hash, object key and size derive from `tag`.
fn chunk(tag: u8) -> RecoveryExportChunk {
    RecoveryExportChunk {
        hash: vec![tag; 32],
        size: 1000 + u64::from(tag),
        storage_meta: ChunkStorageMeta::ObjectStore(ChunkObjectStoreMeta {
            key: format!("user/chunk-{tag}"),
            hash: hex::encode([tag; 32]),
            encryption: None,
        }),
    }
}

/// Version `n` of a file, made of the chunks `tags`.
fn version(ids: &Ids, n: u32, tags: &[u8]) -> RecoveryExportVersion {
    RecoveryExportVersion {
        id: Uuid::now_v7(),
        config_id: ids.config,
        device_id: ids.device,
        encrypted_name: vec![n as u8; 24],
        name_nonce: vec![7; 12],
        version: n,
        size: 4096,
        modified_at: at(1_700_000_000),
        state: RecoveryExportVersionState::Active,
        chunks: tags.iter().map(|t| chunk(*t)).collect(),
    }
}

/// The first page of an export: devices and configs plus `versions`.
fn first_page(
    ids: &Ids,
    generated_at: DateTime<Utc>,
    versions: Vec<RecoveryExportVersion>,
    skipped_versions: u64,
    next_cursor: Option<Uuid>,
) -> RecoveryExportPageResponse {
    RecoveryExportPageResponse {
        generated_at,
        devices: vec![RecoveryExportDevice {
            id: ids.device,
            display_name: Some("laptop".to_string()),
            platform: "macos".to_string(),
        }],
        configs: vec![RecoveryExportConfig {
            id: ids.config,
            device_id: ids.device,
            display_name: "Documents".to_string(),
            encrypted_source_dir: vec![1; 20],
            source_dir_nonce: vec![2; 12],
        }],
        versions,
        skipped_versions,
        next_cursor,
    }
}

/// A later page: versions only.
fn later_page(
    generated_at: DateTime<Utc>,
    versions: Vec<RecoveryExportVersion>,
    skipped_versions: u64,
    next_cursor: Option<Uuid>,
) -> RecoveryExportPageResponse {
    RecoveryExportPageResponse {
        generated_at,
        devices: vec![],
        configs: vec![],
        versions,
        skipped_versions,
        next_cursor,
    }
}

/// A one-page export with `count` versions (each a different file content).
fn single_page(
    ids: &Ids,
    generated_at: DateTime<Utc>,
    count: u32,
) -> Vec<RecoveryExportPageResponse> {
    let versions = (1..=count)
        .map(|n| version(ids, n, &[n as u8, (n + 100) as u8]))
        .collect();
    vec![first_page(ids, generated_at, versions, 0, None)]
}

// ---------------------------------------------------------------------------
// Signed-in account (switchable mid-export)
// ---------------------------------------------------------------------------

/// Where a planned account switch happens. The fakes call
/// [`AccountSwitch::hit`] at these points, so a test can switch the signed-in
/// account at an exact step of the export.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SwitchPoint {
    /// While the server answers the settings call (before the first page).
    Settings,
    /// While the server answers the recovery-key read (after all pages).
    KeyRow,
    /// On the first `exists` call (after the storage was opened, before the
    /// first part put).
    Exists,
    /// Right after a successful put whose object name ends with the suffix.
    AfterPut(String),
    /// Right after the first successful delete.
    AfterDelete,
}

/// The signed-in account as the env reports it, plus one planned switch.
#[derive(Default)]
struct AccountSwitch {
    current: Mutex<Option<Uuid>>,
    plan: Mutex<Option<(SwitchPoint, Option<Uuid>)>>,
}

impl AccountSwitch {
    fn signed_in(user: Uuid) -> Arc<Self> {
        Arc::new(Self {
            current: Mutex::new(Some(user)),
            plan: Mutex::new(None),
        })
    }

    /// Switches to `to` (`None` = signed out) when the export reaches `at`.
    fn plan(&self, at: SwitchPoint, to: Option<Uuid>) {
        *self.plan.lock().expect("test lock") = Some((at, to));
    }

    /// Switches to `to` now.
    fn set(&self, to: Option<Uuid>) {
        *self.current.lock().expect("test lock") = to;
    }

    fn current(&self) -> Option<Uuid> {
        *self.current.lock().expect("test lock")
    }

    /// Carries out the planned switch if the export just reached `point`.
    fn hit(&self, point: &SwitchPoint) {
        let mut plan = self.plan.lock().expect("test lock");
        if plan.as_ref().is_some_and(|(at, _)| at == point)
            && let Some((_, to)) = plan.take()
        {
            self.set(to);
        }
    }

    /// Like [`Self::hit`] for "after a put of `name`".
    fn hit_put(&self, name: &str) {
        let planned = self.plan.lock().expect("test lock").clone();
        if let Some((SwitchPoint::AfterPut(suffix), _)) = planned
            && name.ends_with(&suffix)
        {
            self.hit(&SwitchPoint::AfterPut(suffix));
        }
    }
}

// ---------------------------------------------------------------------------
// Fake server
// ---------------------------------------------------------------------------

/// One scripted answer of the page route.
enum PageAnswer {
    Page(RecoveryExportPageResponse),
    RouteMissing,
    ServerError,
}

/// How the settings route answers.
#[derive(Clone, Copy)]
enum SettingsAnswer {
    On,
    Off,
    RouteMissing,
}

fn route_missing() -> ApiClientError {
    ApiClientError::Api(ApiError::NotFound {
        resource: RECOVERY_EXPORT_ROUTE_RESOURCE.to_string(),
    })
}

/// Scripted recovery export server. `script` answers first, in order; when it
/// is empty, pages are served from `pages` by cursor.
#[derive(Default)]
struct FakeExportApi {
    script: Mutex<VecDeque<PageAnswer>>,
    pages: Mutex<Vec<RecoveryExportPageResponse>>,
    settings: Mutex<Option<SettingsAnswer>>,
    page_calls: AtomicUsize,
    settings_calls: AtomicUsize,
    updates: Mutex<Vec<bool>>,
    /// The test's account switch (set by `World::new`).
    account: Mutex<Option<Arc<AccountSwitch>>>,
    /// When set, every page call waits for a permit (single-flight test).
    gate: Mutex<Option<Arc<Semaphore>>>,
}

impl FakeExportApi {
    fn set_pages(&self, pages: Vec<RecoveryExportPageResponse>) {
        *self.pages.lock().expect("test lock") = pages;
    }

    fn push(&self, answer: PageAnswer) {
        self.script.lock().expect("test lock").push_back(answer);
    }

    fn set_settings(&self, answer: SettingsAnswer) {
        *self.settings.lock().expect("test lock") = Some(answer);
    }

    fn page_calls(&self) -> usize {
        self.page_calls.load(Ordering::SeqCst)
    }

    fn settings_calls(&self) -> usize {
        self.settings_calls.load(Ordering::SeqCst)
    }

    /// Serves the page after `cursor` from `pages`.
    fn serve(&self, cursor: Option<Uuid>) -> ApiResult<RecoveryExportPageResponse> {
        let pages = self.pages.lock().expect("test lock");
        let index = match cursor {
            None => Some(0),
            Some(c) => pages
                .iter()
                .position(|p| p.next_cursor == Some(c))
                .map(|i| i + 1),
        };
        index
            .and_then(|i| pages.get(i).cloned())
            .ok_or(ApiClientError::Api(ApiError::Internal))
    }
}

#[async_trait]
impl RecoveryExportApiPort for FakeExportApi {
    async fn page(
        &self,
        request: RecoveryExportPageRequest,
    ) -> ApiResult<RecoveryExportPageResponse> {
        self.page_calls.fetch_add(1, Ordering::SeqCst);
        let gate = self.gate.lock().expect("test lock").clone();
        if let Some(gate) = gate {
            gate.acquire().await.expect("gate open").forget();
        }
        let scripted = self.script.lock().expect("test lock").pop_front();
        match scripted {
            Some(PageAnswer::Page(page)) => Ok(page),
            Some(PageAnswer::RouteMissing) => Err(route_missing()),
            Some(PageAnswer::ServerError) => Err(ApiClientError::Api(ApiError::Internal)),
            None => self.serve(request.cursor),
        }
    }

    async fn get_settings(&self) -> ApiResult<GetRecoveryExportSettingsResponse> {
        self.settings_calls.fetch_add(1, Ordering::SeqCst);
        if let Some(account) = self.account.lock().expect("test lock").as_ref() {
            account.hit(&SwitchPoint::Settings);
        }
        match self
            .settings
            .lock()
            .expect("test lock")
            .unwrap_or(SettingsAnswer::On)
        {
            SettingsAnswer::On => Ok(GetRecoveryExportSettingsResponse { enabled: true }),
            SettingsAnswer::Off => Ok(GetRecoveryExportSettingsResponse { enabled: false }),
            SettingsAnswer::RouteMissing => Err(route_missing()),
        }
    }

    async fn update_settings(&self, request: UpdateRecoveryExportSettingsRequest) -> ApiResult<()> {
        if matches!(
            *self.settings.lock().expect("test lock"),
            Some(SettingsAnswer::RouteMissing)
        ) {
            return Err(route_missing());
        }
        self.updates
            .lock()
            .expect("test lock")
            .push(request.enabled);
        Ok(())
    }
}

/// Serves the account's recovery row, or 404 when there is none.
#[derive(Default)]
struct FakeDekApi {
    recovery_row: Mutex<Option<EncryptedData>>,
    /// The test's account switch (set by `World::new`).
    account: Mutex<Option<Arc<AccountSwitch>>>,
}

#[async_trait]
impl EncryptedDekApiPort for FakeDekApi {
    async fn store(&self, _: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        Err(ApiClientError::InvalidUrl(
            "not used by the writer".to_string(),
        ))
    }

    async fn create(&self, _: StoreEncryptedDekRequest) -> ApiResult<StoreEncryptedDekResponse> {
        Err(ApiClientError::InvalidUrl(
            "not used by the writer".to_string(),
        ))
    }

    async fn get(&self, _: GetEncryptedDekRequest) -> ApiResult<GetEncryptedDekResponse> {
        if let Some(account) = self.account.lock().expect("test lock").as_ref() {
            account.hit(&SwitchPoint::KeyRow);
        }
        match self.recovery_row.lock().expect("test lock").clone() {
            Some(row) => Ok(GetEncryptedDekResponse {
                encrypted_key: row.into(),
                salt: String::new(),
            }),
            None => Err(ApiClientError::Api(ApiError::NotFound {
                resource: "encrypted dek".to_string(),
            })),
        }
    }
}

// ---------------------------------------------------------------------------
// Fake storage
// ---------------------------------------------------------------------------

/// In-memory storage that logs every put and can fail chosen puts.
#[derive(Clone, Default)]
struct MemStorage {
    inner: Arc<Mutex<MemInner>>,
}

#[derive(Default)]
struct MemInner {
    objects: BTreeMap<String, Vec<u8>>,
    /// Object names (without the user prefix) in put order.
    puts: Vec<String>,
    /// Puts whose name ends with this fail.
    fail_put_suffix: Option<String>,
    /// Every `exists` call fails.
    fail_exists: bool,
    /// Object names (without the user prefix) in delete order.
    deletes: Vec<String>,
    /// The test's account switch (set by `World::new`).
    account: Option<Arc<AccountSwitch>>,
}

impl MemStorage {
    fn name_of(key: &ObjectKey) -> String {
        key.as_str()
            .split_once('/')
            .map_or(key.as_str(), |(_, name)| name)
            .to_string()
    }

    fn puts(&self) -> Vec<String> {
        self.inner.lock().expect("test lock").puts.clone()
    }

    fn deletes(&self) -> Vec<String> {
        self.inner.lock().expect("test lock").deletes.clone()
    }

    fn clear_puts(&self) {
        self.inner.lock().expect("test lock").puts.clear();
    }

    fn object(&self, user: Uuid, name: &str) -> Option<Vec<u8>> {
        self.inner
            .lock()
            .expect("test lock")
            .objects
            .get(object_key(user, name).as_str())
            .cloned()
    }

    fn fail_puts_ending_with(&self, suffix: Option<&str>) {
        self.inner.lock().expect("test lock").fail_put_suffix = suffix.map(str::to_string);
    }

    fn fail_exists(&self) {
        self.inner.lock().expect("test lock").fail_exists = true;
    }
}

fn storage_error(what: &str) -> AppError {
    AppError::Network {
        message: format!("test: {what} failed"),
        source: None,
    }
}

#[async_trait]
impl StoragePort for MemStorage {
    async fn put(&self, key: &ObjectKey, data: Vec<u8>) -> AppResult<()> {
        let mut inner = self.inner.lock().expect("test lock");
        let name = Self::name_of(key);
        if inner
            .fail_put_suffix
            .as_deref()
            .is_some_and(|suffix| name.ends_with(suffix))
        {
            return Err(storage_error("put"));
        }
        inner.objects.insert(key.as_str().to_string(), data);
        if let Some(account) = &inner.account {
            account.hit_put(&name);
        }
        inner.puts.push(name);
        Ok(())
    }

    async fn get(&self, key: &ObjectKey) -> AppResult<Vec<u8>> {
        self.inner
            .lock()
            .expect("test lock")
            .objects
            .get(key.as_str())
            .cloned()
            .ok_or(AppError::NotFound {
                message: "test: missing".to_string(),
                source: None,
            })
    }

    async fn delete(&self, key: &ObjectKey) -> AppResult<()> {
        let mut inner = self.inner.lock().expect("test lock");
        inner.objects.remove(key.as_str());
        inner.deletes.push(Self::name_of(key));
        if let Some(account) = &inner.account {
            account.hit(&SwitchPoint::AfterDelete);
        }
        Ok(())
    }

    async fn list(&self, _: &ObjectKey) -> AppResult<Vec<ObjectKey>> {
        Err(storage_error("list (the writer must never list)"))
    }

    async fn exists(&self, key: &ObjectKey) -> AppResult<bool> {
        let inner = self.inner.lock().expect("test lock");
        if let Some(account) = &inner.account {
            account.hit(&SwitchPoint::Exists);
        }
        if inner.fail_exists {
            return Err(storage_error("exists"));
        }
        Ok(inner.objects.contains_key(key.as_str()))
    }
}

/// Which storage the opener hands out.
enum OpenerTarget {
    Memory(MemStorage),
    Folder(PathBuf),
    Fail,
}

/// Opens the test storage and counts the opens.
struct FakeOpener {
    target: Mutex<OpenerTarget>,
    opens: AtomicUsize,
}

impl FakeOpener {
    fn opens(&self) -> usize {
        self.opens.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl StorageOpenerPort for FakeOpener {
    async fn open(&self, _dek: &Dek, _storage_id: Uuid) -> AppResult<Box<dyn StoragePort>> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        match &*self.target.lock().expect("test lock") {
            OpenerTarget::Memory(storage) => Ok(Box::new(storage.clone())),
            OpenerTarget::Folder(path) => Ok(Box::new(LocalFsStorageAdaptor::new(
                path.to_str().expect("utf-8 temp path"),
            )?)),
            OpenerTarget::Fail => Err(storage_error("open")),
        }
    }
}

// ---------------------------------------------------------------------------
// Test environment
// ---------------------------------------------------------------------------

struct TestEnv {
    api: FakeExportApi,
    dek_api: FakeDekApi,
    store: InMemoryStateStore,
    opener: FakeOpener,
    flights: ExportFlights,
    object_limit: usize,
    account: Arc<AccountSwitch>,
}

impl RecoveryExportEnv for TestEnv {
    type RecoveryExportApi = FakeExportApi;
    type EncryptedDekApi = FakeDekApi;
    type StateStore = InMemoryStateStore;
    type StorageOpener = FakeOpener;

    fn recovery_export_api(&self) -> &FakeExportApi {
        &self.api
    }
    fn encrypted_dek_api(&self) -> &FakeDekApi {
        &self.dek_api
    }
    fn state_store(&self) -> &InMemoryStateStore {
        &self.store
    }
    fn storage_opener(&self) -> &FakeOpener {
        &self.opener
    }
    fn export_flights(&self) -> &ExportFlights {
        &self.flights
    }
    fn index_object_limit(&self) -> usize {
        self.object_limit
    }
    async fn current_user(&self) -> Option<Uuid> {
        self.account.current()
    }
}

/// A test world: env, DEK, recovery key and the in-memory storage.
struct World {
    env: TestEnv,
    ids: Ids,
    dek: Dek,
    recovery_key: RecoveryKey,
    storage: MemStorage,
}

impl World {
    /// An account with a recovery key and an in-memory storage.
    fn new() -> Self {
        let dek = Dek::generate().expect("dek");
        let recovery_key = RecoveryKey::derive(&RecoverySecret::generate().expect("secret"))
            .expect("recovery key");
        let row = recovery_key.encrypt_dek(&dek).expect("wrap");
        let ids = Ids::new();
        let account = AccountSwitch::signed_in(ids.user);
        let storage = MemStorage::default();
        storage.inner.lock().expect("test lock").account = Some(account.clone());
        let api = FakeExportApi::default();
        *api.account.lock().expect("test lock") = Some(account.clone());
        let env = TestEnv {
            api,
            dek_api: FakeDekApi {
                recovery_row: Mutex::new(Some(row)),
                account: Mutex::new(Some(account.clone())),
            },
            store: InMemoryStateStore::default(),
            opener: FakeOpener {
                target: Mutex::new(OpenerTarget::Memory(storage.clone())),
                opens: AtomicUsize::new(0),
            },
            flights: ExportFlights::new(),
            object_limit: MAX_OBJECT_LEN,
            account,
        };
        Self {
            env,
            ids,
            dek,
            recovery_key,
            storage,
        }
    }

    async fn export(&self) -> ExportOutcome {
        export_storage(&self.env, &self.dek, self.ids.user, self.ids.storage).await
    }

    fn record(&self) -> StorageExportRecord {
        self.env
            .store
            .get(self.ids.user)
            .storages
            .get(&self.ids.storage)
            .cloned()
            .unwrap_or_default()
    }

    fn root(&self, slot: Slot) -> Option<Vec<u8>> {
        self.storage
            .object(self.ids.user, &root_name(self.ids.storage, slot))
    }

    /// Decodes a slot from the in-memory storage with the DEK from the keyfile.
    fn read_slot(&self, slot: Slot) -> RecoveryIndexBody {
        let keyfile = self
            .storage
            .object(self.ids.user, KEYFILE_NAME)
            .expect("keyfile written");
        let dek = RecoveryKeyfile::from_json(&keyfile)
            .expect("keyfile parses")
            .unwrap_dek(&self.recovery_key)
            .expect("recovery key opens keyfile");
        let keys = RecoveryIndexKeys::derive(&dek).expect("keys");
        let name = root_name(self.ids.storage, slot);
        let root =
            decode_root(&keys, &name, &self.root(slot).expect("root")).expect("root decodes");
        let parts: Vec<Vec<u8>> = (0..root.part_count())
            .map(|i| {
                self.storage
                    .object(
                        self.ids.user,
                        &part_name(self.ids.storage, slot, i).expect("name"),
                    )
                    .expect("part present")
            })
            .collect();
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        assemble(&keys, &root, &refs).expect("index assembles")
    }
}

fn slot(index: u8) -> Slot {
    Slot::new(index).expect("valid slot")
}

fn ready(index: u8) -> ExportOutcome {
    ExportOutcome::Written {
        slot: slot(index),
        status: RecoveryExportStatus::Ready,
    }
}

// ---------------------------------------------------------------------------
// Writer tests
// ---------------------------------------------------------------------------

/// The first export writes parts, then the root, then the keyfile, then the
/// HOW-TO, into slot 0, and records Ready with the snapshot data.
#[tokio::test]
async fn first_export_writes_in_order_and_records_ready() {
    let world = World::new();
    let ids = world.ids;
    world.env.api.set_pages(single_page(&ids, at(100), 3));

    assert_eq!(world.export().await, ready(0));

    let s0 = slot(0);
    assert_eq!(
        world.storage.puts(),
        vec![
            part_name(ids.storage, s0, 0).expect("name"),
            root_name(ids.storage, s0),
            KEYFILE_NAME.to_string(),
            HOW_TO_NAME.to_string(),
        ]
    );
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::Ready));
    assert_eq!(record.generated_at, Some(at(100)));
    assert!(record.last_success_at.is_some());
    assert!(record.body_hash.is_some() && record.keyfile_hash.is_some());
    assert_eq!(record.last_error, None);

    // What was written decodes with the recovery key alone.
    let body = world.read_slot(s0);
    assert_eq!(body.versions.len(), 3);
    assert_eq!(body.generated_at, at(100));
    assert_eq!(
        world.storage.object(ids.user, HOW_TO_NAME).as_deref(),
        Some(HOW_TO_RECOVER_TEXT.as_bytes())
    );
}

/// A second export of the same content is skipped without opening the storage,
/// even though the server's snapshot time and skipped count changed.
#[tokio::test]
async fn unchanged_content_is_skipped_without_storage_calls() {
    let world = World::new();
    let ids = world.ids;
    world.env.api.set_pages(single_page(&ids, at(100), 2));
    assert_eq!(world.export().await, ready(0));
    let opens = world.env.opener.opens();

    // Same versions as before (same ids and data), new time and skip count.
    let mut same = world.env.api.pages.lock().expect("test lock").clone();
    same[0].generated_at = at(200);
    same[0].skipped_versions = 4;
    world.env.api.set_pages(same);
    world.storage.clear_puts();

    assert_eq!(world.export().await, ExportOutcome::Skipped);
    assert_eq!(world.env.opener.opens(), opens, "storage not opened");
    assert!(world.storage.puts().is_empty());
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::Ready));
    // The record still describes the index that is in storage.
    assert_eq!(record.generated_at, Some(at(100)));
}

/// A new recovery key (different keyfile) is not skipped even when the index
/// content is the same.
#[tokio::test]
async fn changed_keyfile_is_not_skipped() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    assert_eq!(world.export().await, ready(0));

    let other_key = RecoveryKey::derive(&RecoverySecret::generate().expect("secret")).expect("key");
    *world.env.dek_api.recovery_row.lock().expect("test lock") =
        Some(other_key.encrypt_dek(&world.dek).expect("wrap"));
    assert_eq!(world.export().await, ready(1));
}

/// Four exports of changing content rotate through slots 0, 1, 2 and then
/// overwrite the oldest (slot 0) again.
#[tokio::test]
async fn four_exports_rotate_slots() {
    let world = World::new();
    for (round, expected) in [(1u32, 0u8), (2, 1), (3, 2), (4, 0)] {
        world
            .env
            .api
            .set_pages(single_page(&world.ids, at(100 * i64::from(round)), round));
        assert_eq!(world.export().await, ready(expected), "round {round}");
    }
    // Slot 0 now holds round 4, slots 1 and 2 rounds 2 and 3.
    assert_eq!(world.read_slot(slot(0)).versions.len(), 4);
    assert_eq!(world.read_slot(slot(1)).versions.len(), 2);
    assert_eq!(world.read_slot(slot(2)).versions.len(), 3);
}

/// A failed root put leaves the two existing slots byte-for-byte unchanged and
/// records OutOfDate (an earlier index exists) with the error.
#[tokio::test]
async fn failed_root_put_keeps_old_slots() {
    let world = World::new();
    for round in 1..=2u32 {
        world
            .env
            .api
            .set_pages(single_page(&world.ids, at(100 * i64::from(round)), round));
        world.export().await;
    }
    let (root0, root1) = (world.root(slot(0)), world.root(slot(1)));

    world.env.api.set_pages(single_page(&world.ids, at(300), 3));
    world.storage.fail_puts_ending_with(Some("-2-root"));
    let outcome = world.export().await;

    assert!(
        matches!(outcome, ExportOutcome::Failed { .. }),
        "{outcome:?}"
    );
    assert_eq!(world.root(slot(0)), root0);
    assert_eq!(world.root(slot(1)), root1);
    assert_eq!(world.root(slot(2)), None);
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::OutOfDate));
    assert!(
        record
            .last_error
            .as_deref()
            .is_some_and(|e| e.contains("index root"))
    );
    // The record still points at the last good index.
    assert_eq!(record.generated_at, Some(at(200)));
}

/// With small parts, a failure on part 1 stops before any root is written:
/// a partial index is never made valid.
#[tokio::test]
async fn failure_on_part_n_writes_no_root() {
    let mut world = World::new();
    world.env.object_limit = 240;
    world
        .env
        .api
        .set_pages(single_page(&world.ids, at(100), 20));
    world.storage.fail_puts_ending_with(Some("-0-001"));

    let outcome = world.export().await;

    assert!(
        matches!(outcome, ExportOutcome::Failed { .. }),
        "{outcome:?}"
    );
    assert_eq!(
        world.storage.puts(),
        vec![part_name(world.ids.storage, slot(0), 0).expect("name")],
        "only part 000 got through"
    );
    assert_eq!(world.root(slot(0)), None);
    assert_eq!(world.record().status, Some(RecoveryExportStatus::Failed));
}

/// Setting off: Disabled, recorded, and neither pages nor storage touched.
#[tokio::test]
async fn disabled_setting_makes_no_calls() {
    let world = World::new();
    world.env.api.set_settings(SettingsAnswer::Off);

    assert_eq!(world.export().await, ExportOutcome::Disabled);
    assert_eq!(world.env.api.page_calls(), 0);
    assert_eq!(world.env.opener.opens(), 0);
    assert_eq!(world.record().status, Some(RecoveryExportStatus::Disabled));
}

/// No recovery row: the index is written, the keyfile is not, and the status
/// asks for a recovery key (never Ready).
#[tokio::test]
async fn no_recovery_key_writes_index_without_keyfile() {
    let world = World::new();
    *world.env.dek_api.recovery_row.lock().expect("test lock") = None;
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));

    let outcome = world.export().await;

    assert_eq!(
        outcome,
        ExportOutcome::Written {
            slot: slot(0),
            status: RecoveryExportStatus::NeedsRecoveryKey,
        }
    );
    assert!(world.storage.object(world.ids.user, KEYFILE_NAME).is_none());
    assert!(world.root(slot(0)).is_some());
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::NeedsRecoveryKey));
    assert_eq!(record.keyfile_hash, None);
}

/// An old server (empty 404 on both routes) counts as on, then records
/// NotSupported without touching storage.
#[tokio::test]
async fn missing_route_is_not_supported() {
    let world = World::new();
    world.env.api.set_settings(SettingsAnswer::RouteMissing);
    world.env.api.push(PageAnswer::RouteMissing);

    assert_eq!(world.export().await, ExportOutcome::NotSupported);
    assert_eq!(world.env.opener.opens(), 0);
    assert_eq!(
        world.record().status,
        Some(RecoveryExportStatus::NotSupported)
    );
    assert_eq!(world.record().last_error, None);
}

/// A version whose config is not in the first page restarts the paging once;
/// a second inconsistent snapshot fails without writing anything.
#[tokio::test]
async fn inconsistent_pages_restart_once_then_fail() {
    let world = World::new();
    let ids = world.ids;
    let mut orphan = version(&ids, 1, &[1]);
    orphan.config_id = Uuid::now_v7();
    for _ in 0..2 {
        world.env.api.push(PageAnswer::Page(first_page(
            &ids,
            at(100),
            vec![orphan.clone()],
            0,
            None,
        )));
    }

    let outcome = world.export().await;

    assert_eq!(world.env.api.page_calls(), 2, "one restart");
    match outcome {
        ExportOutcome::Failed { message } => assert!(message.contains("inconsistent"), "{message}"),
        other => panic!("expected Failed, got {other:?}"),
    }
    assert_eq!(world.env.opener.opens(), 0);
    assert!(world.storage.puts().is_empty());
}

/// One inconsistent snapshot followed by a good one is written normally.
#[tokio::test]
async fn inconsistent_pages_recover_on_restart() {
    let world = World::new();
    let ids = world.ids;
    let mut orphan = version(&ids, 1, &[1]);
    orphan.device_id = Uuid::now_v7();
    world.env.api.push(PageAnswer::Page(first_page(
        &ids,
        at(100),
        vec![orphan],
        0,
        None,
    )));
    world.env.api.set_pages(single_page(&ids, at(101), 1));

    assert_eq!(world.export().await, ready(0));
    assert_eq!(world.read_slot(slot(0)).generated_at, at(101));
}

/// Several pages: the first page's time is kept, versions are concatenated,
/// the skipped counts are summed into the body and the record.
#[tokio::test]
async fn paging_keeps_first_time_and_sums_skipped() {
    let world = World::new();
    let ids = world.ids;
    let (c1, c2) = (Uuid::now_v7(), Uuid::now_v7());
    world.env.api.set_pages(vec![
        first_page(&ids, at(100), vec![version(&ids, 1, &[1, 2])], 2, Some(c1)),
        later_page(at(999), vec![version(&ids, 2, &[2, 3])], 3, Some(c2)),
        later_page(at(999), vec![version(&ids, 3, &[3])], 0, None),
    ]);

    assert_eq!(world.export().await, ready(0));

    let body = world.read_slot(slot(0));
    assert_eq!(body.generated_at, at(100));
    assert_eq!(body.skipped_versions, 5);
    assert_eq!(body.versions.len(), 3);
    assert_eq!(body.chunks.len(), 3, "chunks 1, 2, 3 listed once each");
    assert_eq!(world.record().skipped_versions, 5);
}

/// A server that repeats a cursor fails the export instead of looping forever.
#[tokio::test]
async fn repeated_cursor_fails() {
    let world = World::new();
    let ids = world.ids;
    let c = Uuid::now_v7();
    world.env.api.push(PageAnswer::Page(first_page(
        &ids,
        at(100),
        vec![],
        0,
        Some(c),
    )));
    world
        .env
        .api
        .push(PageAnswer::Page(later_page(at(100), vec![], 0, Some(c))));

    let outcome = world.export().await;
    assert!(
        matches!(&outcome, ExportOutcome::Failed { message } if message.contains("cursor")),
        "{outcome:?}"
    );
}

/// A server error is recorded as Failed (no earlier index) with its message.
#[tokio::test]
async fn server_error_is_recorded() {
    let world = World::new();
    world.env.api.push(PageAnswer::ServerError);

    assert!(matches!(world.export().await, ExportOutcome::Failed { .. }));
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::Failed));
    assert!(record.last_error.is_some());
}

/// A storage that cannot be opened is recorded, not fatal.
#[tokio::test]
async fn storage_open_failure_is_recorded() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    *world.env.opener.target.lock().expect("test lock") = OpenerTarget::Fail;

    let outcome = world.export().await;
    assert!(
        matches!(&outcome, ExportOutcome::Failed { message } if message.contains("open the storage")),
        "{outcome:?}"
    );
}

/// An error reading the slots (not "missing") stops the export: guessing
/// could overwrite the newest slot.
#[tokio::test]
async fn slot_read_error_writes_nothing() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    world.storage.fail_exists();

    assert!(matches!(world.export().await, ExportOutcome::Failed { .. }));
    assert!(world.storage.puts().is_empty());
}

/// A damaged root is overwritten before an older valid slot.
#[tokio::test]
async fn invalid_root_is_overwritten_first() {
    let world = World::new();
    for round in 1..=3u32 {
        world
            .env
            .api
            .set_pages(single_page(&world.ids, at(100 * i64::from(round)), round));
        world.export().await;
    }
    // Damage slot 1's root; slot 0 holds the oldest valid index.
    let key = object_key(world.ids.user, &root_name(world.ids.storage, slot(1)));
    world
        .storage
        .put(&key, b"garbage".to_vec())
        .await
        .expect("put");

    world.env.api.set_pages(single_page(&world.ids, at(400), 4));
    assert_eq!(world.export().await, ready(1));
}

/// A keyfile put failure after the root: the new index is recorded, but the
/// status is OutOfDate and the next export rewrites instead of skipping.
#[tokio::test]
async fn keyfile_failure_after_root_forces_rewrite() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    world.storage.fail_puts_ending_with(Some(KEYFILE_NAME));

    assert!(matches!(world.export().await, ExportOutcome::Failed { .. }));
    let record = world.record();
    assert_eq!(record.status, Some(RecoveryExportStatus::OutOfDate));
    assert!(record.last_success_at.is_some());
    assert_eq!(record.body_hash, None);

    world.storage.fail_puts_ending_with(None);
    assert_eq!(world.export().await, ready(1));
}

/// A state that cannot be saved turns the outcome into Failed (it would
/// otherwise look recorded when it is not).
#[tokio::test]
async fn unsaved_state_reports_failure() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    world.env.store.fail_saves();

    assert!(matches!(world.export().await, ExportOutcome::Failed { .. }));
}

/// Single-flight: while an export runs, another call returns AlreadyRunning;
/// the running export then runs once more (here: unchanged, so Skipped).
#[tokio::test]
async fn concurrent_export_runs_once_more_instead_of_twice() {
    let world = Arc::new(World::new());
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    let gate = Arc::new(Semaphore::new(0));
    *world.env.api.gate.lock().expect("test lock") = Some(gate.clone());

    let running = {
        let world = world.clone();
        tokio::spawn(async move { world.export().await })
    };
    // Wait until the first export is inside the page call.
    while world.env.api.page_calls() == 0 {
        tokio::task::yield_now().await;
    }
    assert_eq!(world.export().await, ExportOutcome::AlreadyRunning);
    assert_eq!(world.export().await, ExportOutcome::AlreadyRunning);

    gate.add_permits(10);
    let outcome = running.await.expect("task");

    // First run wrote slot 0; the single rerun found nothing new.
    assert_eq!(outcome, ExportOutcome::Skipped);
    assert_eq!(world.env.api.page_calls(), 2, "two runs, not three");
    assert!(world.root(slot(0)).is_some() && world.root(slot(1)).is_none());
    assert!(
        !world
            .env
            .flights
            .is_running(world.ids.user, world.ids.storage)
    );
}

/// Several storages export one after the other, each with its own record.
#[tokio::test]
async fn export_storages_records_each_storage() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    let other = Uuid::now_v7();

    let outcomes = export_storages(
        &world.env,
        &world.dek,
        world.ids.user,
        &[world.ids.storage, other],
    )
    .await;

    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcomes[0], (world.ids.storage, ready(0)));
    // The fake server serves the same pages for the other storage, whose
    // storage id does not match the body: it still gets its own record.
    let state = world.env.store.get(world.ids.user);
    assert!(state.storages.contains_key(&world.ids.storage));
    assert!(state.storages.contains_key(&other));
}

// ---------------------------------------------------------------------------
// Setting and status
// ---------------------------------------------------------------------------

/// The setting reads through; an old server reports "on, not supported", and
/// turning it off there fails loudly.
#[tokio::test]
async fn setting_round_trip_and_old_server() {
    let world = World::new();
    world.env.api.set_settings(SettingsAnswer::Off);
    assert_eq!(
        get_export_setting(&world.env).await.expect("read"),
        (false, true)
    );
    set_export_enabled(&world.env, true).await.expect("update");
    assert_eq!(
        *world.env.api.updates.lock().expect("test lock"),
        vec![true]
    );

    world.env.api.set_settings(SettingsAnswer::RouteMissing);
    assert_eq!(
        get_export_setting(&world.env).await.expect("read"),
        (true, false)
    );
    assert!(set_export_enabled(&world.env, false).await.is_err());
}

/// The status lists the device's storages and every recorded one, once each.
#[tokio::test]
async fn status_lists_device_and_recorded_storages() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    world.export().await;
    let never = Uuid::now_v7();

    let status = export_status(&world.env, world.ids.user, &[never, world.ids.storage])
        .await
        .expect("status");

    assert!(status.enabled && status.setting_supported);
    assert_eq!(status.storages.len(), 2);
    let row = |id: Uuid| {
        status
            .storages
            .iter()
            .find(|s| s.storage_id == id)
            .expect("row")
    };
    assert_eq!(
        row(world.ids.storage).status,
        Some(RecoveryExportStatus::Ready)
    );
    assert_eq!(row(never).status, None);
}

// ---------------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------------

/// Chunks shared by versions are listed once; a hash seen with other storage
/// metadata stays a separate entry; refs keep file order.
#[test]
fn build_body_deduplicates_chunks() {
    let ids = Ids::new();
    let mut odd = chunk(1);
    odd.size = 5;
    let mut v3 = version(&ids, 3, &[]);
    v3.chunks = vec![odd];
    let body = build_body(
        ids.user,
        ids.storage,
        at(1),
        0,
        vec![],
        vec![],
        vec![version(&ids, 1, &[1, 2, 1]), version(&ids, 2, &[2, 3]), v3],
    )
    .expect("builds");

    assert_eq!(body.chunks.len(), 4);
    assert_eq!(body.versions[0].chunk_refs, vec![0, 1, 0]);
    assert_eq!(body.versions[1].chunk_refs, vec![1, 2]);
    assert_eq!(body.versions[2].chunk_refs, vec![3]);
    assert_eq!(body.chunks[3].size, 5);
}

/// The content hash ignores the snapshot time and skipped count, and changes
/// with anything else.
#[test]
fn body_hash_ignores_time_and_skipped() {
    let ids = Ids::new();
    let make = |generated_at, skipped, n| {
        build_body(
            ids.user,
            ids.storage,
            generated_at,
            skipped,
            vec![],
            vec![],
            vec![version(&ids, n, &[1])],
        )
        .expect("builds")
    };
    let a = make(at(1), 0, 1);
    let mut b = a.clone();
    b.generated_at = at(2);
    b.skipped_versions = 9;
    assert_eq!(body_hash(&a).expect("hash"), body_hash(&b).expect("hash"));
    let c = make(at(1), 0, 2);
    assert_ne!(body_hash(&a).expect("hash"), body_hash(&c).expect("hash"));
}

/// Skip only when an index was written and both hashes match.
#[test]
fn unchanged_needs_written_index_and_both_hashes() {
    let record = StorageExportRecord {
        last_success_at: Some(at(1)),
        body_hash: Some("b".into()),
        keyfile_hash: Some("k".into()),
        ..Default::default()
    };
    assert!(is_unchanged(&record, "b", &Some("k".into())));
    assert!(!is_unchanged(&record, "x", &Some("k".into())));
    assert!(!is_unchanged(&record, "b", &None));
    let never = StorageExportRecord {
        body_hash: Some("b".into()),
        ..Default::default()
    };
    assert!(!is_unchanged(&never, "b", &None));
}

/// Status rows: union of given and recorded storages, sorted, no duplicates.
#[test]
fn status_rows_union_sorted() {
    let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
    let mut state = RecoveryExportState::default();
    state.storages.insert(b, StorageExportRecord::default());
    let rows = status_rows(&state, &[b, a, a]);
    assert_eq!(
        rows.iter().map(|r| r.storage_id).collect::<Vec<_>>(),
        vec![a, b]
    );
}

/// The HOW-TO text is static ASCII, names the tool and its commands, points
/// to the one stable docs page, and carries no placeholders or personal data.
#[test]
fn how_to_text_is_static_instructions() {
    // The docs page explains where the CLI releases are (tags
    // `recovery-cli-v*`), how to check them and how to build from source.
    // The bare Releases page is not used: it lists every release (app,
    // server, CLI) and has no CLI release until the first one is cut.
    const DOCS_URL: &str =
        "https://github.com/trycloudless/cloudless/blob/main/docs/recovery-without-cloudless.md";

    assert!(HOW_TO_RECOVER_TEXT.is_ascii());
    assert!(HOW_TO_RECOVER_TEXT.contains("cloudless-recover list"));
    assert!(HOW_TO_RECOVER_TEXT.contains("cloudless-recover restore"));
    assert!(HOW_TO_RECOVER_TEXT.contains("recovery key"));
    assert!(HOW_TO_RECOVER_TEXT.contains("recovery-key-v1"));
    // The URL stands alone on its line so it can be copied whole.
    assert!(
        HOW_TO_RECOVER_TEXT.lines().any(|l| l.trim() == DOCS_URL),
        "the docs URL is on its own line"
    );
    assert!(
        !HOW_TO_RECOVER_TEXT.contains("/releases"),
        "no link to the bare Releases page"
    );
    assert!(
        !HOW_TO_RECOVER_TEXT.contains('{'),
        "no template placeholders"
    );
    assert!(!HOW_TO_RECOVER_TEXT.contains('@'), "no e-mail address");
    // A plain-text file: every line fits a narrow window, except the URL
    // line, which must not be broken.
    assert!(
        HOW_TO_RECOVER_TEXT
            .lines()
            .all(|l| l.len() <= 80 || l.trim() == DOCS_URL)
    );
}

/// Export errors map to the matching application errors.
#[test]
fn export_errors_map_to_app_errors() {
    assert!(matches!(
        AppError::from(RecoveryExportError::NotSupported),
        AppError::NotFound { .. }
    ));
    assert!(matches!(
        AppError::from(RecoveryExportError::Busy),
        AppError::Conflict { .. }
    ));
    // An account switch is a conflict with the session, not an internal fault.
    assert!(matches!(
        AppError::from(RecoveryExportError::AccountChanged),
        AppError::Conflict { .. }
    ));
    assert!(matches!(
        AppError::from(RecoveryExportError::CursorRepeated),
        AppError::Integrity { .. }
    ));
    assert!(matches!(
        AppError::from(RecoveryExportError::OpenStorage(storage_error("open"))),
        AppError::Internal { .. }
    ));
}

// ---------------------------------------------------------------------------
// Round trip and removal through a real local folder
// ---------------------------------------------------------------------------

/// Every file under `root`, as paths relative to it.
fn files_under(root: &Path) -> BTreeSet<String> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let rel = path.strip_prefix(root).expect("under root");
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    let mut out = BTreeSet::new();
    walk(root, root, &mut out);
    out
}

/// A world whose storage is a temp folder behind `LocalFsStorageAdaptor`.
fn folder_world(dir: &Path, object_limit: usize) -> World {
    let mut world = World::new();
    *world.env.opener.target.lock().expect("test lock") = OpenerTarget::Folder(dir.to_path_buf());
    world.env.object_limit = object_limit;
    world
}

/// Reads and decodes the newest slot from the folder with nothing but the
/// recovery key, as the offline tool does.
fn decode_from_folder(dir: &Path, world: &World) -> RecoveryIndexBody {
    let read = |name: &str| {
        std::fs::read(dir.join(object_key(world.ids.user, name).as_str())).expect("object on disk")
    };
    let dek = RecoveryKeyfile::from_json(&read(KEYFILE_NAME))
        .expect("keyfile")
        .unwrap_dek(&world.recovery_key)
        .expect("recovery key opens it");
    let keys = RecoveryIndexKeys::derive(&dek).expect("keys");
    let name = root_name(world.ids.storage, slot(0));
    let root = decode_root(&keys, &name, &read(&name)).expect("root");
    let parts: Vec<Vec<u8>> = (0..root.part_count())
        .map(|i| read(&part_name(world.ids.storage, slot(0), i).expect("name")))
        .collect();
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    assemble(&keys, &root, &refs).expect("assembles")
}

/// The index written to a real folder decodes with the recovery key alone and
/// equals what the server sent, with 4 MiB parts and with 240-byte parts.
#[tokio::test]
async fn round_trip_through_local_folder() {
    for limit in [MAX_OBJECT_LEN, 240] {
        let dir = tempfile::tempdir().expect("temp dir");
        let world = folder_world(dir.path(), limit);
        let pages = single_page(&world.ids, at(100), 12);
        world.env.api.set_pages(pages.clone());

        assert_eq!(world.export().await, ready(0), "limit {limit}");

        let body = decode_from_folder(dir.path(), &world);
        let expected = build_body(
            world.ids.user,
            world.ids.storage,
            at(100),
            0,
            pages[0].devices.clone(),
            pages[0].configs.clone(),
            pages[0].versions.clone(),
        )
        .expect("builds");
        assert_eq!(body, expected, "limit {limit}");

        let parts = files_under(dir.path())
            .iter()
            .filter(|f| f.contains("-0-0"))
            .count();
        if limit == 240 {
            assert!(parts > 1, "small limit splits into several parts ({parts})");
        } else {
            assert_eq!(parts, 1);
        }
    }
}

/// Removal deletes exactly the objects the writer created (all slots, all
/// parts, keyfile, HOW-TO), leaves chunk objects alone, and clears the record.
#[tokio::test]
async fn remove_deletes_exactly_what_the_writer_created() {
    let dir = tempfile::tempdir().expect("temp dir");
    let world = folder_world(dir.path(), 240);
    // A chunk object next to the index, as a backup would leave it.
    let chunk_key = ObjectKey::new(format!("{}/chunk-abc", world.ids.user));
    LocalFsStorageAdaptor::new(dir.path().to_str().expect("utf-8"))
        .expect("adapter")
        .put(&chunk_key, b"ciphertext".to_vec())
        .await
        .expect("chunk put");
    let before = files_under(dir.path());

    // Three exports of different sizes fill all three slots with several parts.
    for round in [12u32, 3, 8] {
        world.env.api.set_pages(single_page(
            &world.ids,
            at(i64::from(round) * 10 + 1000),
            round,
        ));
        assert!(matches!(
            world.export().await,
            ExportOutcome::Written { .. }
        ));
    }
    let written: BTreeSet<String> = files_under(dir.path())
        .difference(&before)
        .cloned()
        .collect();
    assert!(
        written.len() > 6,
        "parts, 3 roots, keyfile, HOW-TO: {written:?}"
    );

    let response = remove_recovery_data(&world.env, &world.dek, world.ids.user, world.ids.storage)
        .await
        .expect("removal");

    let removed: BTreeSet<String> = response
        .removed
        .iter()
        .map(|name| object_key(world.ids.user, name).as_str().to_string())
        .collect();
    assert_eq!(removed, written, "removed exactly what was written");
    assert!(response.failed.is_empty());
    assert_eq!(files_under(dir.path()), before, "chunk object survives");
    assert!(
        !world
            .env
            .store
            .get(world.ids.user)
            .storages
            .contains_key(&world.ids.storage)
    );
}

/// Parts left behind by a longer earlier index in the same slot are found
/// through the root's part count even when a part in between is missing.
#[tokio::test]
async fn remove_finds_parts_past_a_gap() {
    let mut world = World::new();
    world.env.object_limit = 240;
    world
        .env
        .api
        .set_pages(single_page(&world.ids, at(100), 12));
    world.export().await;
    // Delete part 001 of slot 0: probing alone would stop there.
    let gap = object_key(
        world.ids.user,
        &part_name(world.ids.storage, slot(0), 1).expect("name"),
    );
    world.storage.delete(&gap).await.expect("delete");
    let last = part_name(world.ids.storage, slot(0), 2).expect("name");
    assert!(world.storage.object(world.ids.user, &last).is_some());

    let response = remove_recovery_data(&world.env, &world.dek, world.ids.user, world.ids.storage)
        .await
        .expect("removal");

    assert!(response.removed.contains(&last), "{:?}", response.removed);
    assert!(world.storage.object(world.ids.user, &last).is_none());
}

/// Removal refuses to run beside an export of the same storage.
#[tokio::test]
async fn remove_refuses_while_export_runs() {
    let world = World::new();
    let _flight = world
        .env
        .flights
        .try_begin(world.ids.user, world.ids.storage)
        .expect("flight");

    let error = remove_recovery_data(&world.env, &world.dek, world.ids.user, world.ids.storage)
        .await
        .expect_err("busy");
    assert!(matches!(error, AppError::Conflict { .. }));
}

// ---------------------------------------------------------------------------
// Account switch while an export or removal runs
// ---------------------------------------------------------------------------
//
// The trigger captures the account (and its DEK) when it fires. If the user
// signs out or another account signs in while the export runs, nothing more
// may be read or written for the old account, and nothing may be recorded in
// the new account's state. Each test below switches at one exact step.

/// Checks the promises of an export stopped by an account switch: outcome
/// `AccountChanged`, exactly `expected_puts` reached the storage (nothing
/// after the switch), no keyfile, and no state recorded for either account.
fn assert_stopped_by_switch(
    world: &World,
    outcome: ExportOutcome,
    new_user: Uuid,
    expected_puts: Vec<String>,
) {
    assert_eq!(outcome, ExportOutcome::AccountChanged);
    assert_eq!(
        world.storage.puts(),
        expected_puts,
        "no put after the switch"
    );
    assert!(world.storage.object(world.ids.user, KEYFILE_NAME).is_none());
    assert!(world.storage.object(new_user, KEYFILE_NAME).is_none());
    assert_eq!(
        world.env.store.get(new_user),
        RecoveryExportState::default(),
        "the new account's state is untouched"
    );
    assert_eq!(
        world.env.store.get(world.ids.user),
        RecoveryExportState::default(),
        "nothing is recorded for the old account either"
    );
    assert!(
        !world
            .env
            .flights
            .is_running(world.ids.user, world.ids.storage),
        "the flight is released"
    );
}

/// (a) Another account signs in before the first page: no page is fetched,
/// the storage is never opened, nothing is written.
#[tokio::test]
async fn switch_before_first_page_stops_without_server_or_storage_calls() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 3));
    let new_user = Uuid::now_v7();
    world
        .env
        .account
        .plan(SwitchPoint::Settings, Some(new_user));

    let outcome = world.export().await;

    assert_eq!(world.env.api.page_calls(), 0);
    assert_eq!(world.env.opener.opens(), 0);
    assert_stopped_by_switch(&world, outcome, new_user, vec![]);
}

/// (b) The user signs out after paging (while the recovery key is read): the
/// storage is never opened.
#[tokio::test]
async fn sign_out_after_paging_stops_before_opening_the_storage() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 3));
    world.env.account.plan(SwitchPoint::KeyRow, None);

    let outcome = world.export().await;

    assert_eq!(world.env.api.page_calls(), 1, "paging had finished");
    assert_eq!(world.env.opener.opens(), 0);
    assert_stopped_by_switch(&world, outcome, Uuid::now_v7(), vec![]);
}

/// (b) Another account signs in after paging and after the storage was
/// opened (while the slots are read), before the first part put: no part is
/// written.
#[tokio::test]
async fn switch_before_first_part_put_writes_nothing() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 3));
    let new_user = Uuid::now_v7();
    world.env.account.plan(SwitchPoint::Exists, Some(new_user));

    let outcome = world.export().await;

    assert_eq!(world.env.opener.opens(), 1, "the storage had been opened");
    assert_stopped_by_switch(&world, outcome, new_user, vec![]);
}

/// (c) Another account signs in between the last part and the root: the
/// root is not written, so slot 0 never becomes valid.
#[tokio::test]
async fn switch_between_last_part_and_root_skips_the_root() {
    let world = World::new();
    let ids = world.ids;
    world.env.api.set_pages(single_page(&ids, at(100), 3));
    let last_part = part_name(ids.storage, slot(0), 0).expect("name");
    let new_user = Uuid::now_v7();
    world
        .env
        .account
        .plan(SwitchPoint::AfterPut(last_part.clone()), Some(new_user));

    let outcome = world.export().await;

    assert!(world.root(slot(0)).is_none(), "no root after the switch");
    assert_stopped_by_switch(&world, outcome, new_user, vec![last_part]);
}

/// (d) Another account signs in between the root and the keyfile: neither
/// the keyfile nor the HOW-TO is written.
#[tokio::test]
async fn switch_between_root_and_keyfile_skips_keyfile_and_how_to() {
    let world = World::new();
    let ids = world.ids;
    world.env.api.set_pages(single_page(&ids, at(100), 3));
    let root = root_name(ids.storage, slot(0));
    let new_user = Uuid::now_v7();
    world
        .env
        .account
        .plan(SwitchPoint::AfterPut(root.clone()), Some(new_user));

    let outcome = world.export().await;

    assert!(world.storage.object(ids.user, HOW_TO_NAME).is_none());
    assert_stopped_by_switch(
        &world,
        outcome,
        new_user,
        vec![part_name(ids.storage, slot(0), 0).expect("name"), root],
    );
}

/// A trigger fired for account A but started only after account B signed in
/// (queued): it makes no server call and no storage call.
#[tokio::test]
async fn queued_export_does_not_start_for_a_signed_out_account() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 3));
    let new_user = Uuid::now_v7();
    world.env.account.set(Some(new_user));

    let outcome = world.export().await;

    assert_eq!(world.env.api.settings_calls(), 0);
    assert_eq!(world.env.api.page_calls(), 0);
    assert_eq!(world.env.opener.opens(), 0);
    assert_stopped_by_switch(&world, outcome, new_user, vec![]);
}

/// A trigger that exports several storages stops at the first switch: the
/// storages after it are not started and report `AccountChanged`; only the
/// storage finished before the switch is recorded, in the old account's state.
#[tokio::test]
async fn export_storages_stops_after_a_switch() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 1));
    let (second, third) = (Uuid::now_v7(), Uuid::now_v7());
    let new_user = Uuid::now_v7();
    // The switch happens on the last write of the first storage's export.
    world.env.account.plan(
        SwitchPoint::AfterPut(HOW_TO_NAME.to_string()),
        Some(new_user),
    );

    let outcomes = export_storages(
        &world.env,
        &world.dek,
        world.ids.user,
        &[world.ids.storage, second, third],
    )
    .await;

    assert_eq!(
        outcomes,
        vec![
            (world.ids.storage, ready(0)),
            (second, ExportOutcome::AccountChanged),
            (third, ExportOutcome::AccountChanged),
        ]
    );
    assert_eq!(
        world.env.api.settings_calls(),
        1,
        "later storages not started"
    );
    assert_eq!(world.env.opener.opens(), 1);
    let old_state = world.env.store.get(world.ids.user);
    assert!(old_state.storages.contains_key(&world.ids.storage));
    assert!(!old_state.storages.contains_key(&second));
    assert_eq!(
        world.env.store.get(new_user),
        RecoveryExportState::default()
    );
}

/// Removal stops deleting at the first delete after a switch, fails with a
/// conflict and keeps the state record (the old account's data stays as it
/// is apart from the object already deleted).
#[tokio::test]
async fn remove_stops_deleting_after_a_switch() {
    let world = World::new();
    world.env.api.set_pages(single_page(&world.ids, at(100), 3));
    assert_eq!(world.export().await, ready(0));
    let new_user = Uuid::now_v7();
    world
        .env
        .account
        .plan(SwitchPoint::AfterDelete, Some(new_user));

    let error = remove_recovery_data(&world.env, &world.dek, world.ids.user, world.ids.storage)
        .await
        .expect_err("stopped by the switch");

    assert!(matches!(error, AppError::Conflict { .. }), "{error:?}");
    assert_eq!(
        world.storage.deletes().len(),
        1,
        "no delete after the switch"
    );
    assert!(world.storage.object(world.ids.user, KEYFILE_NAME).is_some());
    assert!(world.storage.object(world.ids.user, HOW_TO_NAME).is_some());
    assert!(
        world
            .env
            .store
            .get(world.ids.user)
            .storages
            .contains_key(&world.ids.storage),
        "the record is kept"
    );
    assert_eq!(
        world.env.store.get(new_user),
        RecoveryExportState::default()
    );
}

/// Removal for an account that is no longer signed in never opens the
/// storage.
#[tokio::test]
async fn remove_does_not_start_for_a_signed_out_account() {
    let world = World::new();
    world.env.account.set(None);

    let error = remove_recovery_data(&world.env, &world.dek, world.ids.user, world.ids.storage)
        .await
        .expect_err("signed out");

    assert!(matches!(error, AppError::Conflict { .. }), "{error:?}");
    assert_eq!(world.env.opener.opens(), 0);
    assert!(world.storage.deletes().is_empty());
}
