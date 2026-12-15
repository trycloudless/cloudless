//! The recovery export writer: pages the server's export of one storage, and
//! writes it encrypted into that storage, next to the chunks.
//!
//! Order of writes (see `docs/recovery-format.md`): parts, then the root (which
//! makes the slot valid), then the keyfile, then `HOW-TO-RECOVER.txt`. Parts go
//! to the slot with the missing, invalid or oldest root, so a failed or torn
//! write leaves the two other slots readable.
//!
//! Never logs keys, the DEK, the recovery key, file names or credentials: only
//! storage ids, slot numbers, counts and error categories.

use std::collections::{HashMap, HashSet};

use api_types::{
    encrypted_dek::{DekKeyType, GetEncryptedDekRequest},
    error::ApiError,
    recovery_export::{
        RecoveryExportChunk, RecoveryExportConfig, RecoveryExportDevice, RecoveryExportPageRequest,
        RecoveryExportStatus, RecoveryExportStatusResponse, RecoveryExportVersion,
        RecoveryExportVersionState, RemoveRecoveryDataResponse,
        UpdateRecoveryExportSettingsRequest,
    },
};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    applications::recovery_export::{
        env::RecoveryExportEnv,
        state::{
            record_disabled, record_failure, record_not_supported, record_partial_write,
            record_unchanged, record_written,
        },
    },
    domain::{
        dek::Dek,
        recovery_index::{
            HOW_TO_NAME, IndexChunk, IndexConfig, IndexDevice, IndexVersion, KEYFILE_NAME,
            MAX_PARTS, RecoveryIndexBody, RecoveryIndexError, RecoveryIndexKeys, RecoveryKeyfile,
            Slot, SlotState, VersionState, choose_slot_to_write, codec::encode_with_part_limit,
            decode_root, object_key, part_name, root_name,
        },
    },
    model::{
        app_error::AppError,
        base::{AppResult, EncryptedData},
        recovery_export::{RecoveryExportState, StorageExportRecord},
    },
    ports::{
        api::{
            ApiClientError,
            encrypted_dek_api_port::EncryptedDekApiPort,
            recovery_export_api_port::{RecoveryExportApiPort, is_route_missing},
        },
        recovery_export_state::RecoveryExportStateStore,
        storage::StoragePort,
        storage_opener::StorageOpenerPort,
    },
};

/// Plain-text instructions written next to the index as `HOW-TO-RECOVER.txt`.
/// Static: no account, device, storage or file data.
pub const HOW_TO_RECOVER_TEXT: &str = "\
CloudLess recovery data
=======================

This folder holds backups made by CloudLess. Everything in it is encrypted
on your device before upload.

The objects named recovery-v1-... are an encrypted index of the backed-up
files. The object named recovery-key-v1 holds your backup key, locked with
your CloudLess recovery key. Together they let you restore your files
without the CloudLess service.

To restore:

1. Download this whole folder (or bucket) to your computer.
2. Get the CloudLess recovery tool, cloudless-recover. This page says
   where to download it, how to check the download and how to build it
   from source:

   https://github.com/trycloudless/cloudless/blob/main/docs/recovery-without-cloudless.md

3. List the files, then restore them:

     cloudless-recover list    --from <downloaded folder>
     cloudless-recover restore --from <downloaded folder> --out <new folder>

   The tool asks for your recovery key. It never sends anything over the
   network.

Without the recovery key nobody, including CloudLess, can read these files.
Keep the key somewhere safe, and not in this storage account.

If recovery-key-v1 is missing, create a recovery key in the CloudLess app;
the app writes it here with the next update of the index.
";

/// Why an export did not complete. Messages carry no keys, names or
/// credentials, so they are safe to store and show.
#[derive(Debug, thiserror::Error)]
pub enum RecoveryExportError {
    /// The server has no recovery export route (older server).
    #[error("the server does not support the recovery export yet")]
    NotSupported,
    /// The server's pages did not form a consistent snapshot, twice.
    #[error("the server's export stayed inconsistent after a restart: {0}")]
    Inconsistent(String),
    /// The server sent a cursor it had sent before (paging would never end).
    #[error("the server repeated an export page cursor")]
    CursorRepeated,
    /// Reading the export or the setting from the server failed.
    #[error("could not read the export from the server: {0}")]
    Server(#[source] AppError),
    /// Reading the recovery-wrapped key from the server failed.
    #[error("could not read the recovery key from the server: {0}")]
    RecoveryKey(#[source] AppError),
    /// The storage could not be opened (credentials, network, token expired).
    #[error("could not open the storage: {0}")]
    OpenStorage(#[source] AppError),
    /// An existing root could not be read (not "missing": a real error), so
    /// the slot to overwrite cannot be chosen safely.
    #[error("could not read the existing recovery index: {0}")]
    ReadSlots(#[source] AppError),
    /// The index could not be built or encrypted.
    #[error("could not build the recovery index: {0}")]
    Encode(#[source] RecoveryIndexError),
    /// A put to the storage failed.
    #[error("could not write {object} to the storage: {source}")]
    Write {
        object: &'static str,
        #[source]
        source: AppError,
    },
    /// The device's export state could not be saved.
    #[error("could not save the recovery export state: {0}")]
    State(#[source] AppError),
    /// An export or removal of this storage is already running.
    #[error("a recovery export of this storage is running, try again shortly")]
    Busy,
    /// The signed-in account is no longer the one the export or removal
    /// started for (sign-out or a switch to another account). Nothing more is
    /// read or written for the old account and nothing is recorded.
    #[error("the signed-in account changed; the recovery export stopped")]
    AccountChanged,
}

impl From<RecoveryExportError> for AppError {
    /// Maps to the closest application error; the message is the export
    /// error's own (no secrets in it).
    fn from(error: RecoveryExportError) -> Self {
        let message = error.to_string();
        match error {
            RecoveryExportError::NotSupported => AppError::NotFound {
                message,
                source: None,
            },
            RecoveryExportError::Busy | RecoveryExportError::AccountChanged => AppError::Conflict {
                message,
                source: None,
            },
            RecoveryExportError::Inconsistent(_) | RecoveryExportError::CursorRepeated => {
                AppError::Integrity {
                    message,
                    source: Some(Box::new(error)),
                }
            }
            RecoveryExportError::Server(source)
            | RecoveryExportError::RecoveryKey(source)
            | RecoveryExportError::OpenStorage(source)
            | RecoveryExportError::ReadSlots(source)
            | RecoveryExportError::Write { source, .. }
            | RecoveryExportError::State(source) => AppError::Internal {
                message,
                source: Some(Box::new(source)),
            },
            RecoveryExportError::Encode(source) => AppError::Internal {
                message,
                source: Some(Box::new(source)),
            },
        }
    }
}

/// Result of one [`export_storage`] call. Every outcome except
/// `AlreadyRunning` and `AccountChanged` is also recorded in the account state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExportOutcome {
    /// A new index was written to `slot`. `status` is `Ready` when the keyfile
    /// was written too, `NeedsRecoveryKey` when the account has no recovery key.
    Written {
        slot: Slot,
        status: RecoveryExportStatus,
    },
    /// Nothing changed since the last written index; no storage call was made.
    Skipped,
    /// The account setting is off; no storage call was made.
    Disabled,
    /// The server has no export route; no storage call was made.
    NotSupported,
    /// The export failed (see the message, also stored as `last_error`).
    Failed { message: String },
    /// Another export of this storage was running. It runs once more when it
    /// finishes, so this trigger is not lost.
    AlreadyRunning,
    /// The signed-in account changed before or during the export. It stopped
    /// before its next server call or storage write; nothing was recorded for
    /// either account. The next trigger of the old account exports again.
    AccountChanged,
}

/// How far an attempt got.
enum Done {
    Disabled,
    Unchanged,
    Written {
        slot: Slot,
        body_hash: String,
        keyfile_hash: Option<String>,
        generated_at: DateTime<Utc>,
        skipped_versions: u64,
    },
}

/// A failed attempt; `root_written` carries the new index's snapshot data
/// when the failure came after the root put.
struct Failure {
    error: RecoveryExportError,
    root_written: Option<(DateTime<Utc>, u64)>,
}

impl From<RecoveryExportError> for Failure {
    /// A failure before anything valid was written.
    fn from(error: RecoveryExportError) -> Self {
        Failure {
            error,
            root_written: None,
        }
    }
}

/// Exports `storage_id` of account `user_id`: writes a new recovery index to
/// that storage when its content changed, and records the outcome.
///
/// `user_id` names the objects (`{user_id}/recovery-v1-...`) and the state
/// file; the app env is not per account, so the caller passes it with the DEK.
///
/// Single-flight per storage: if an export of this storage is running, returns
/// [`ExportOutcome::AlreadyRunning`] at once and the running export runs once
/// more afterwards. Never panics; every failure becomes
/// [`ExportOutcome::Failed`] and is recorded.
///
/// Account guard: `user_id` is the account the trigger captured. The export
/// checks the signed-in account (via [`RecoveryExportEnv::current_user`])
/// before each server call group, before opening the storage and before every
/// storage write, and returns [`ExportOutcome::AccountChanged`] at the first
/// mismatch without recording anything, so nothing is ever written on behalf
/// of an account that is no longer signed in.
pub async fn export_storage<E: RecoveryExportEnv>(
    env: &E,
    dek: &Dek,
    user_id: Uuid,
    storage_id: Uuid,
) -> ExportOutcome {
    // A trigger queued for one account must not start after another signed in.
    if ensure_account(env, user_id, storage_id).await.is_err() {
        return ExportOutcome::AccountChanged;
    }
    let Some(flight) = env.export_flights().try_begin(user_id, storage_id) else {
        info!(%storage_id, "Recovery export already running; it will run again");
        return ExportOutcome::AlreadyRunning;
    };
    loop {
        let outcome = export_once(env, dek, user_id, storage_id).await;
        // A rerun after an account change would only stop again at once.
        if outcome == ExportOutcome::AccountChanged || !flight.take_rerun() {
            return outcome;
        }
        info!(%storage_id, "Recovery export requested again while running; rerunning");
    }
}

/// Exports each storage in turn (one at a time, so a device never uploads
/// several indexes at once) and returns the outcomes in the same order. Once
/// one storage reports [`ExportOutcome::AccountChanged`], the remaining ones
/// are not started and report it too.
pub async fn export_storages<E: RecoveryExportEnv>(
    env: &E,
    dek: &Dek,
    user_id: Uuid,
    storage_ids: &[Uuid],
) -> Vec<(Uuid, ExportOutcome)> {
    let mut outcomes = Vec::with_capacity(storage_ids.len());
    let mut account_changed = false;
    for storage_id in storage_ids {
        let outcome = if account_changed {
            ExportOutcome::AccountChanged
        } else {
            export_storage(env, dek, user_id, *storage_id).await
        };
        account_changed = outcome == ExportOutcome::AccountChanged;
        outcomes.push((*storage_id, outcome));
    }
    outcomes
}

/// `Ok` while `user_id` is still the signed-in account; otherwise
/// [`RecoveryExportError::AccountChanged`]. Logs the storage id only (never
/// an account id next to a name or a secret).
async fn ensure_account<E: RecoveryExportEnv>(
    env: &E,
    user_id: Uuid,
    storage_id: Uuid,
) -> Result<(), RecoveryExportError> {
    if env.current_user().await == Some(user_id) {
        Ok(())
    } else {
        info!(%storage_id, "Signed-in account changed; recovery export stopped");
        Err(RecoveryExportError::AccountChanged)
    }
}

/// One attempt, then the record of its outcome.
async fn export_once<E: RecoveryExportEnv>(
    env: &E,
    dek: &Dek,
    user_id: Uuid,
    storage_id: Uuid,
) -> ExportOutcome {
    let result = attempt_export(env, dek, user_id, storage_id).await;
    if matches!(
        result,
        Err(Failure {
            error: RecoveryExportError::AccountChanged,
            ..
        })
    ) {
        // Nothing is recorded: not for the new account (its state is not this
        // export's), and not for the old one (its session ended; its next
        // export compares against the last recorded success and redoes this).
        return ExportOutcome::AccountChanged;
    }
    let now = Utc::now();
    let outcome = match &result {
        Ok(Done::Disabled) => ExportOutcome::Disabled,
        Ok(Done::Unchanged) => ExportOutcome::Skipped,
        Ok(Done::Written {
            slot, keyfile_hash, ..
        }) => ExportOutcome::Written {
            slot: *slot,
            status: if keyfile_hash.is_some() {
                RecoveryExportStatus::Ready
            } else {
                RecoveryExportStatus::NeedsRecoveryKey
            },
        },
        Err(Failure {
            error: RecoveryExportError::NotSupported,
            ..
        }) => ExportOutcome::NotSupported,
        Err(failure) => ExportOutcome::Failed {
            message: failure.error.to_string(),
        },
    };
    match &outcome {
        ExportOutcome::Failed { message } => {
            warn!(%storage_id, error = %message, "Recovery export failed");
        }
        other => info!(%storage_id, outcome = ?other, "Recovery export finished"),
    }

    let saved = update_record(env, user_id, storage_id, move |record| match result {
        Ok(Done::Disabled) => record_disabled(record),
        Ok(Done::Unchanged) => record_unchanged(record),
        Ok(Done::Written {
            body_hash,
            keyfile_hash,
            generated_at,
            skipped_versions,
            ..
        }) => record_written(
            record,
            now,
            body_hash,
            keyfile_hash,
            generated_at,
            skipped_versions,
        ),
        Err(Failure {
            error: RecoveryExportError::NotSupported,
            ..
        }) => record_not_supported(record),
        Err(Failure {
            error,
            root_written: Some((generated_at, skipped_versions)),
        }) => record_partial_write(
            record,
            now,
            generated_at,
            skipped_versions,
            error.to_string(),
        ),
        Err(Failure {
            error,
            root_written: None,
        }) => record_failure(record, error.to_string()),
    })
    .await;

    match saved {
        Ok(()) => outcome,
        Err(error) => {
            // The storage may hold a new index, but without the record the next
            // trigger rewrites it; report the export as failed so it is retried.
            error!(%storage_id, %error, "Could not record the recovery export outcome");
            ExportOutcome::Failed {
                message: error.to_string(),
            }
        }
    }
}

/// The steps of one export, without recording.
async fn attempt_export<E: RecoveryExportEnv>(
    env: &E,
    dek: &Dek,
    user_id: Uuid,
    storage_id: Uuid,
) -> Result<Done, Failure> {
    // (a) The account setting. Checked before every export; off = no storage call.
    ensure_account(env, user_id, storage_id).await?;
    if !export_enabled(env.recovery_export_api()).await? {
        return Ok(Done::Disabled);
    }

    // (b, c) The server snapshot, mapped to the index body. Each page and the
    // recovery-key read are preceded by an account check.
    let body = fetch_body(env, user_id, storage_id).await?;
    ensure_account(env, user_id, storage_id).await?;
    let keyfile = load_keyfile(env.encrypted_dek_api(), user_id).await?;

    // (d) Unchanged since the last written index: nothing to write.
    let body_hash = body_hash(&body)?;
    let keyfile_hash = keyfile.as_deref().map(sha256_hex);
    let state = env
        .state_store()
        .load(user_id)
        .await
        .map_err(RecoveryExportError::State)?;
    if let Some(record) = state.storages.get(&storage_id)
        && is_unchanged(record, &body_hash, &keyfile_hash)
    {
        return Ok(Done::Unchanged);
    }

    // (e) Write to the storage.
    ensure_account(env, user_id, storage_id).await?;
    let storage = env
        .storage_opener()
        .open(dek, storage_id)
        .await
        .map_err(RecoveryExportError::OpenStorage)?;
    let slot = write_index(
        env,
        &storage,
        dek,
        user_id,
        &body,
        keyfile.as_deref(),
        env.index_object_limit(),
    )
    .await?;

    Ok(Done::Written {
        slot,
        body_hash,
        keyfile_hash,
        generated_at: body.generated_at,
        skipped_versions: body.skipped_versions,
    })
}

/// True when the last written index has the same content and keyfile, so a
/// new export would only rewrite the same data. `generated_at` and the skipped
/// count are not part of the comparison (see [`body_hash`]).
pub(super) fn is_unchanged(
    record: &StorageExportRecord,
    body_hash: &str,
    keyfile_hash: &Option<String>,
) -> bool {
    record.has_written_index()
        && record.body_hash.as_deref() == Some(body_hash)
        && &record.keyfile_hash == keyfile_hash
}

/// The account setting. A server without the setting route counts as on (the
/// page route then says whether the export exists at all).
async fn export_enabled<A: RecoveryExportApiPort + ?Sized>(
    api: &A,
) -> Result<bool, RecoveryExportError> {
    match api.get_settings().await {
        Ok(settings) => Ok(settings.enabled),
        Err(error) if is_route_missing(&error) => Ok(true),
        Err(error) => Err(RecoveryExportError::Server(error.into())),
    }
}

/// Pages the whole export into one body. A snapshot that does not hold
/// together (a version whose config or device is not in the first page) is
/// fetched once more from the start; a second inconsistency fails the export,
/// so a partial index is never written.
async fn fetch_body<E: RecoveryExportEnv>(
    env: &E,
    user_id: Uuid,
    storage_id: Uuid,
) -> Result<RecoveryIndexBody, RecoveryExportError> {
    let mut last_reason = String::new();
    for attempt in 1..=2u8 {
        match fetch_body_once(env, user_id, storage_id).await {
            Ok(body) => return Ok(body),
            Err(RecoveryExportError::Inconsistent(reason)) => {
                warn!(%storage_id, attempt, %reason, "Recovery export pages were inconsistent");
                last_reason = reason;
            }
            Err(other) => return Err(other),
        }
    }
    Err(RecoveryExportError::Inconsistent(last_reason))
}

/// Maps a page error: an empty 404 means the server has no export route.
fn page_error(error: ApiClientError) -> RecoveryExportError {
    if is_route_missing(&error) {
        RecoveryExportError::NotSupported
    } else {
        RecoveryExportError::Server(error.into())
    }
}

/// One pass over the pages, from the first to the last. The account is
/// checked before every page.
async fn fetch_body_once<E: RecoveryExportEnv>(
    env: &E,
    user_id: Uuid,
    storage_id: Uuid,
) -> Result<RecoveryIndexBody, RecoveryExportError> {
    let api = env.recovery_export_api();
    ensure_account(env, user_id, storage_id).await?;
    let first = api
        .page(RecoveryExportPageRequest {
            storage_id,
            cursor: None,
        })
        .await
        .map_err(page_error)?;
    // The first page fixes the snapshot time and carries every device and
    // config; later pages carry versions only.
    let generated_at = first.generated_at;
    let devices = first.devices;
    let configs = first.configs;
    let mut versions = first.versions;
    let mut skipped_versions = first.skipped_versions;
    let mut seen_cursors = HashSet::new();
    let mut cursor = first.next_cursor;

    while let Some(next) = cursor {
        if !seen_cursors.insert(next) {
            return Err(RecoveryExportError::CursorRepeated);
        }
        ensure_account(env, user_id, storage_id).await?;
        let page = api
            .page(RecoveryExportPageRequest {
                storage_id,
                cursor: Some(next),
            })
            .await
            .map_err(page_error)?;
        versions.extend(page.versions);
        skipped_versions = skipped_versions.saturating_add(page.skipped_versions);
        cursor = page.next_cursor;
    }

    let body = build_body(
        user_id,
        storage_id,
        generated_at,
        skipped_versions,
        devices,
        configs,
        versions,
    )?;
    body.validate()
        .map_err(|e| RecoveryExportError::Inconsistent(e.to_string()))?;
    Ok(body)
}

/// Maps the server's export 1:1 to the index body, listing each chunk once
/// (first-seen order) and pointing versions at it by index.
///
/// Two chunk entries are the same chunk only when hash, size and storage
/// metadata all match; a hash that appears with different metadata is kept
/// as separate entries, so nothing the server sent is dropped.
pub(super) fn build_body(
    user_id: Uuid,
    storage_id: Uuid,
    generated_at: DateTime<Utc>,
    skipped_versions: u64,
    devices: Vec<RecoveryExportDevice>,
    configs: Vec<RecoveryExportConfig>,
    versions: Vec<RecoveryExportVersion>,
) -> Result<RecoveryIndexBody, RecoveryExportError> {
    let mut chunks: Vec<IndexChunk> = Vec::new();
    let mut by_hash: HashMap<Vec<u8>, Vec<u32>> = HashMap::new();
    let mut index_versions = Vec::with_capacity(versions.len());

    for version in versions {
        let mut chunk_refs = Vec::with_capacity(version.chunks.len());
        for chunk in version.chunks {
            chunk_refs.push(intern_chunk(&mut chunks, &mut by_hash, chunk)?);
        }
        index_versions.push(IndexVersion {
            id: version.id,
            config_id: version.config_id,
            device_id: version.device_id,
            encrypted_name: version.encrypted_name,
            name_nonce: version.name_nonce,
            version: version.version,
            size: version.size,
            modified_at: version.modified_at,
            state: match version.state {
                RecoveryExportVersionState::Active => VersionState::Active,
                RecoveryExportVersionState::Bin => VersionState::Bin,
            },
            chunk_refs,
        });
    }

    Ok(RecoveryIndexBody {
        user_id,
        storage_id,
        generated_at,
        skipped_versions,
        devices: devices
            .into_iter()
            .map(|d| IndexDevice {
                id: d.id,
                display_name: d.display_name,
                platform: d.platform,
            })
            .collect(),
        configs: configs
            .into_iter()
            .map(|c| IndexConfig {
                id: c.id,
                device_id: c.device_id,
                display_name: c.display_name,
                encrypted_source_dir: c.encrypted_source_dir,
                source_dir_nonce: c.source_dir_nonce,
            })
            .collect(),
        chunks,
        versions: index_versions,
    })
}

/// Index of `chunk` in `chunks`, appending it when not listed yet.
fn intern_chunk(
    chunks: &mut Vec<IndexChunk>,
    by_hash: &mut HashMap<Vec<u8>, Vec<u32>>,
    chunk: RecoveryExportChunk,
) -> Result<u32, RecoveryExportError> {
    let candidates = by_hash.entry(chunk.hash.clone()).or_default();
    for &index in candidates.iter() {
        let listed = usize::try_from(index)
            .ok()
            .and_then(|i| chunks.get(i))
            .filter(|c| c.size == chunk.size && c.storage_meta == chunk.storage_meta);
        if listed.is_some() {
            return Ok(index);
        }
    }
    let index = u32::try_from(chunks.len()).map_err(|_| {
        RecoveryExportError::Encode(RecoveryIndexError::TooLarge(
            "more chunks than an index can reference".to_string(),
        ))
    })?;
    chunks.push(IndexChunk {
        hash: chunk.hash,
        size: chunk.size,
        storage_meta: chunk.storage_meta,
    });
    candidates.push(index);
    Ok(index)
}

/// Hex SHA-256 of the body's content: the body JSON with `generated_at` and
/// `skipped_versions` zeroed, so a new snapshot of the same data hashes the
/// same and the export can be skipped.
pub(super) fn body_hash(body: &RecoveryIndexBody) -> Result<String, RecoveryExportError> {
    let mut content = body.clone();
    content.generated_at = DateTime::<Utc>::UNIX_EPOCH;
    content.skipped_versions = 0;
    let json = serde_json::to_vec(&content)
        .map_err(|e| RecoveryExportError::Encode(RecoveryIndexError::json("body", &e)))?;
    Ok(sha256_hex(&json))
}

/// Lowercase hex SHA-256 of `bytes`.
fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The keyfile JSON for the account's recovery row, or `None` when the account
/// has no recovery key.
async fn load_keyfile<A: EncryptedDekApiPort + ?Sized>(
    api: &A,
    user_id: Uuid,
) -> Result<Option<Vec<u8>>, RecoveryExportError> {
    let response = match api
        .get(GetEncryptedDekRequest {
            key_type: DekKeyType::Recovery,
        })
        .await
    {
        Ok(response) => response,
        Err(ApiClientError::Api(ApiError::NotFound { .. })) => return Ok(None),
        Err(error) => return Err(RecoveryExportError::RecoveryKey(error.into())),
    };
    let row: EncryptedData = response
        .encrypted_key
        .try_into()
        .map_err(RecoveryExportError::RecoveryKey)?;
    let keyfile = RecoveryKeyfile::from_recovery_row(user_id, &row)
        .and_then(|k| k.to_json())
        .map_err(RecoveryExportError::Encode)?;
    Ok(Some(keyfile))
}

/// The state of each slot's root, in `Slot::ALL` order.
///
/// `exists` decides "missing" (every adapter answers it without an error for
/// an absent object). A root that exists but does not decode is invalid and
/// gets overwritten first. Any storage error stops the export: guessing
/// "missing" on a network error could overwrite the newest slot.
async fn read_slot_states<S: StoragePort + ?Sized>(
    storage: &S,
    keys: &RecoveryIndexKeys,
    user_id: Uuid,
    storage_id: Uuid,
) -> Result<[SlotState; 3], RecoveryExportError> {
    let mut states = [SlotState::Missing; 3];
    for (state, slot) in states.iter_mut().zip(Slot::ALL) {
        let name = root_name(storage_id, slot);
        let key = object_key(user_id, &name);
        if !storage
            .exists(&key)
            .await
            .map_err(RecoveryExportError::ReadSlots)?
        {
            continue;
        }
        let bytes = storage
            .get(&key)
            .await
            .map_err(RecoveryExportError::ReadSlots)?;
        *state = match decode_root(keys, &name, &bytes) {
            Ok(root) => SlotState::Valid {
                generated_at: root.generated_at,
            },
            Err(error) => {
                warn!(%storage_id, slot = slot.index(), %error, "Recovery index root is invalid; it will be overwritten first");
                SlotState::Invalid
            }
        };
    }
    Ok(states)
}

/// Writes the index into the chosen slot: parts, root, keyfile (when the
/// account has one), HOW-TO. Returns the slot written. The account is checked
/// immediately before every put; a mismatch stops the writes at once.
async fn write_index<E: RecoveryExportEnv, S: StoragePort + ?Sized>(
    env: &E,
    storage: &S,
    dek: &Dek,
    user_id: Uuid,
    body: &RecoveryIndexBody,
    keyfile: Option<&[u8]>,
    object_limit: usize,
) -> Result<Slot, Failure> {
    let keys = RecoveryIndexKeys::derive(dek).map_err(RecoveryExportError::Encode)?;
    let states = read_slot_states(storage, &keys, user_id, body.storage_id).await?;
    let slot = choose_slot_to_write(&states);
    let encoded = encode_with_part_limit(&keys, body, slot, object_limit)
        .map_err(RecoveryExportError::Encode)?;
    info!(
        storage_id = %body.storage_id,
        slot = slot.index(),
        parts = encoded.parts.len(),
        versions = body.versions.len(),
        "Writing recovery index"
    );

    let storage_id = body.storage_id;
    for part in encoded.parts {
        ensure_account(env, user_id, storage_id).await?;
        storage
            .put(&object_key(user_id, &part.name), part.bytes)
            .await
            .map_err(|source| RecoveryExportError::Write {
                object: "an index part",
                source,
            })?;
    }
    // The root makes the slot valid; until here the other slots are untouched.
    ensure_account(env, user_id, storage_id).await?;
    storage
        .put(&object_key(user_id, &encoded.root.name), encoded.root.bytes)
        .await
        .map_err(|source| RecoveryExportError::Write {
            object: "the index root",
            source,
        })?;

    let after_root = |object: &'static str| {
        move |source| Failure {
            error: RecoveryExportError::Write { object, source },
            root_written: Some((body.generated_at, body.skipped_versions)),
        }
    };
    if let Some(keyfile) = keyfile {
        ensure_account(env, user_id, storage_id).await?;
        storage
            .put(&object_key(user_id, KEYFILE_NAME), keyfile.to_vec())
            .await
            .map_err(after_root("the recovery keyfile"))?;
    }
    ensure_account(env, user_id, storage_id).await?;
    storage
        .put(
            &object_key(user_id, HOW_TO_NAME),
            HOW_TO_RECOVER_TEXT.as_bytes().to_vec(),
        )
        .await
        .map_err(after_root("the recovery instructions"))?;
    Ok(slot)
}

/// Loads the account state, applies `change` to the storage's record and saves
/// it, holding the shared state lock so exports of different storages do not
/// overwrite each other's records.
async fn update_record<E, F>(env: &E, user_id: Uuid, storage_id: Uuid, change: F) -> AppResult<()>
where
    E: RecoveryExportEnv,
    F: FnOnce(&mut StorageExportRecord),
{
    let _lock = env.export_flights().lock_state().await;
    let mut state = env.state_store().load(user_id).await?;
    change(state.storages.entry(storage_id).or_default());
    env.state_store().save(user_id, &state).await
}

/// Whether the export is on for the account, and whether the server supports
/// the setting at all (`false` for older servers, where the export counts as
/// on).
pub async fn get_export_setting<E: RecoveryExportEnv>(env: &E) -> AppResult<(bool, bool)> {
    match env.recovery_export_api().get_settings().await {
        Ok(settings) => Ok((settings.enabled, true)),
        Err(error) if is_route_missing(&error) => Ok((true, false)),
        Err(error) => Err(error.into()),
    }
}

/// Turns the account's export on or off. Off only stops writes: what is in
/// storage stays until [`remove_recovery_data`] removes it.
pub async fn set_export_enabled<E: RecoveryExportEnv>(env: &E, enabled: bool) -> AppResult<()> {
    match env
        .recovery_export_api()
        .update_settings(UpdateRecoveryExportSettingsRequest { enabled })
        .await
    {
        Ok(()) => Ok(()),
        Err(error) if is_route_missing(&error) => Err(RecoveryExportError::NotSupported.into()),
        Err(error) => Err(error.into()),
    }
}

/// The setting and the recorded status of `storage_ids` plus every storage the
/// state has a record for, sorted by storage id. A storage without a record has
/// `status: None` (never exported from this device).
pub async fn export_status<E: RecoveryExportEnv>(
    env: &E,
    user_id: Uuid,
    storage_ids: &[Uuid],
) -> AppResult<RecoveryExportStatusResponse> {
    let (enabled, setting_supported) = get_export_setting(env).await?;
    let state = env.state_store().load(user_id).await?;
    Ok(RecoveryExportStatusResponse {
        enabled,
        setting_supported,
        storages: status_rows(&state, storage_ids),
    })
}

/// One status row per storage in `storage_ids` or in `state`, sorted, no
/// duplicates.
pub(super) fn status_rows(
    state: &RecoveryExportState,
    storage_ids: &[Uuid],
) -> Vec<api_types::recovery_export::RecoveryExportStorageStatus> {
    let mut ids: Vec<Uuid> = storage_ids
        .iter()
        .copied()
        .chain(state.storages.keys().copied())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            state
                .storages
                .get(&id)
                .cloned()
                .unwrap_or_default()
                .to_status(id)
        })
        .collect()
}

/// Deletes the recovery data the writer created in `storage_id`: every slot's
/// root and parts, the keyfile and `HOW-TO-RECOVER.txt`. Chunks are never
/// touched. Best effort: each object is tried, and the response lists what was
/// removed and what failed. The storage's state record is cleared.
///
/// Parts are found by probing `000`, `001`, ... until the first absent one, and
/// at least as far as the slot's root lists (so parts left behind by a longer
/// earlier index are found too). Fails with `Busy` while an export of the
/// storage runs. Providers that keep revisions may keep old copies; the UI
/// must say so.
///
/// Account guard: checked before opening the storage and before every delete.
/// On a mismatch the removal stops at once, keeps the state record and fails
/// with [`RecoveryExportError::AccountChanged`] (what was already deleted
/// belonged to the account that asked for it).
pub async fn remove_recovery_data<E: RecoveryExportEnv>(
    env: &E,
    dek: &Dek,
    user_id: Uuid,
    storage_id: Uuid,
) -> AppResult<RemoveRecoveryDataResponse> {
    let Some(_flight) = env
        .export_flights()
        .try_begin_exclusive(user_id, storage_id)
    else {
        return Err(RecoveryExportError::Busy.into());
    };
    ensure_account(env, user_id, storage_id).await?;
    let storage = env
        .storage_opener()
        .open(dek, storage_id)
        .await
        .map_err(RecoveryExportError::OpenStorage)?;
    let keys = RecoveryIndexKeys::derive(dek).map_err(RecoveryExportError::Encode)?;

    let mut names = Vec::new();
    for slot in Slot::ALL {
        let root = root_name(storage_id, slot);
        let listed_parts = root_part_count(&storage, &keys, user_id, &root).await;
        for index in 0..MAX_PARTS {
            let name = part_name(storage_id, slot, index).map_err(RecoveryExportError::Encode)?;
            let present = storage.exists(&object_key(user_id, &name)).await?;
            if present {
                names.push(name);
            } else if index >= listed_parts {
                break;
            }
        }
        names.push(root);
    }
    names.push(KEYFILE_NAME.to_string());
    names.push(HOW_TO_NAME.to_string());

    let mut removed = Vec::new();
    let mut failed = Vec::new();
    for name in names {
        let key = object_key(user_id, &name);
        match storage.exists(&key).await {
            Ok(false) => continue,
            Ok(true) => {}
            Err(error) => {
                failed.push((name, error.to_string()));
                continue;
            }
        }
        ensure_account(env, user_id, storage_id).await?;
        match storage.delete(&key).await {
            Ok(()) => removed.push(name),
            Err(error) => {
                warn!(%storage_id, %error, "Could not delete a recovery object");
                failed.push((name, error.to_string()));
            }
        }
    }
    info!(
        %storage_id,
        removed = removed.len(),
        failed = failed.len(),
        "Removed recovery data from storage"
    );

    {
        let _lock = env.export_flights().lock_state().await;
        let mut state = env.state_store().load(user_id).await?;
        state.storages.remove(&storage_id);
        env.state_store().save(user_id, &state).await?;
    }

    Ok(RemoveRecoveryDataResponse {
        storage_id,
        removed,
        failed,
    })
}

/// Number of parts the root `name` lists, or 0 when it is absent, unreadable
/// or invalid (then probing alone finds the parts).
async fn root_part_count<S: StoragePort + ?Sized>(
    storage: &S,
    keys: &RecoveryIndexKeys,
    user_id: Uuid,
    name: &str,
) -> usize {
    let key = object_key(user_id, name);
    if !matches!(storage.exists(&key).await, Ok(true)) {
        return 0;
    }
    match storage.get(&key).await {
        Ok(bytes) => decode_root(keys, name, &bytes).map_or(0, |root| root.part_count()),
        Err(_) => 0,
    }
}
