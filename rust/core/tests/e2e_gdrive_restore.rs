//! Nightly backup and restore against a real Google Drive account.
//!
//! **Requires**: a running API server started with `LIMITS_MODE=unlimited` (the test
//! registers two computers for one user), and the credentials of a dedicated test
//! Google account in `GDRIVE_TEST_CLIENT_ID`, `GDRIVE_TEST_CLIENT_SECRET` and
//! `GDRIVE_TEST_REFRESH_TOKEN`. Marked `#[ignore]` so normal CI never runs it; the
//! nightly workflow `.github/workflows/nightly-google-drive.yml` runs it with
//! `--ignored`. When run explicitly with any credential missing it FAILS and names the
//! missing variables; it never passes without touching Drive.
//!
//! ```text
//! LIMITS_MODE=unlimited cargo run -p api_server
//! # in another shell, with the three GDRIVE_TEST_* variables exported:
//! cargo test -p cloudless_core --test e2e_gdrive_restore -- --ignored --nocapture
//! ```
//!
//! | Phase | What | Expected |
//! |---|---|---|
//! | 0 | Delete `cloudless-ci-*` folders older than 7 days; create this run's `cloudless-ci-<run id>` folder | Only folders with that prefix are ever deleted |
//! | 1 | Sign up, set up encryption, register a computer and a Google Drive storage rooted at the run folder | |
//! | 2 | Back up small, unicode and odd names, an empty file, 4 MiB, 4 MiB + 1, about 10 MiB, two identical files | No failures; second identical file uploads nothing; Drive holds exactly one object per distinct chunk |
//! | 3 | Change three files, add one, back up again | Only those four back up; unchanged 4 MiB chunks of the big file deduplicate; Drive object count matches |
//! | 4 | Restore version 1 of every file, then the latest, each into an empty folder | SHA-256 of every file matches; no extra files; no missing chunks |
//! | 5 | New computer (fresh local data dir): sign in, unlock with the password, find the folder, restore latest | SHA-256 of every file matches |
//! | 6 | Delete the run folder, also when a phase failed | |
//!
//! About 20 MiB is uploaded per run (random data does not compress).

mod common;
use common::*;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

use api_types::{
    auth::LoginRequest,
    backup::BackupResult,
    encrypted_dek::DekKeyType,
    local_device::GetOrCreateLocalDeviceRequest,
    remote_storage::{GoogleDriveCredentials, RemoteStorageConfig, RemoteStorageType},
    restore::RestoreResult,
    restore_job::{OverwriteBehavior, RestoreDestination},
    user::UserCreateRequest,
};
use chrono::{DateTime, Utc};
use cloudless_core::{
    adapters::{
        fixed_size_chunker::BACKUP_CHUNK_SIZE,
        google_drive_storage_adaptor::GoogleDriveStorageAdaptor,
        sqlite_local_index::SqliteLocalIndex,
    },
    app_env::AppEnv,
    applications::{
        backup::{backup_job::start_backup, browse::list_backed_up_files},
        config::application as config_app,
        restore::application::{RestoreFileSelection, start_restore},
        user::application as user_app,
    },
    domain::{dek::Dek, derived_keys::DerivedKeys},
    model::file::ObjectKey,
    ports::storage::StoragePort,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

// ─── Constants ────────────────────────────────────────────────────────────────

/// Environment variable holding the OAuth client id of the test app.
const ENV_CLIENT_ID: &str = "GDRIVE_TEST_CLIENT_ID";
/// Environment variable holding the OAuth client secret of the test app.
const ENV_CLIENT_SECRET: &str = "GDRIVE_TEST_CLIENT_SECRET";
/// Environment variable holding the test account's refresh token.
const ENV_REFRESH_TOKEN: &str = "GDRIVE_TEST_REFRESH_TOKEN";

/// Every folder this test creates in Drive starts with this, and nothing without it
/// is ever deleted.
const RUN_FOLDER_PREFIX: &str = "cloudless-ci-";
/// Run folders older than this are swept at the start of every run (left behind
/// by a run that was killed before its own cleanup).
const SWEEP_AFTER_DAYS: i64 = 7;
const DRIVE_FOLDER_MIME: &str = "application/vnd.google-apps.folder";
const DRIVE_FILES_API: &str = "https://www.googleapis.com/drive/v3/files";
const GOOGLE_TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
/// Password of the throwaway CloudLess account (meets the 12-character rule).
const ACCOUNT_PASSWORD: &str = "gdrive-nightly-password!";

// ─── Credentials ──────────────────────────────────────────────────────────────

/// OAuth credentials of the dedicated test Google account.
///
/// `Debug` is written by hand so a panic or log line can never print a secret.
#[derive(Clone)]
struct DriveTestCreds {
    client_id: String,
    client_secret: String,
    refresh_token: String,
}

impl std::fmt::Debug for DriveTestCreds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DriveTestCreds")
            .field("client_id", &"<redacted>")
            .field("client_secret", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .finish()
    }
}

/// Reads the three credentials through `lookup` (the process environment in the
/// test, a map in unit tests). Empty or whitespace-only values count as missing.
///
/// Returns an error naming every missing variable (never a value), so an explicit
/// run without credentials fails with a message that says what to set.
fn drive_test_creds_from(
    lookup: impl Fn(&str) -> Option<String>,
) -> Result<DriveTestCreds, String> {
    let read = |name: &str| lookup(name).filter(|v| !v.trim().is_empty());
    let (client_id, client_secret, refresh_token) = (
        read(ENV_CLIENT_ID),
        read(ENV_CLIENT_SECRET),
        read(ENV_REFRESH_TOKEN),
    );
    match (client_id, client_secret, refresh_token) {
        (Some(client_id), Some(client_secret), Some(refresh_token)) => Ok(DriveTestCreds {
            client_id,
            client_secret,
            refresh_token,
        }),
        (client_id, client_secret, refresh_token) => {
            let missing: Vec<&str> = [
                (ENV_CLIENT_ID, client_id.is_none()),
                (ENV_CLIENT_SECRET, client_secret.is_none()),
                (ENV_REFRESH_TOKEN, refresh_token.is_none()),
            ]
            .into_iter()
            .filter_map(|(name, is_missing)| is_missing.then_some(name))
            .collect();
            Err(format!(
                "Google Drive test credentials missing: {}. Set them (see \
                 docs/engineering/google-drive-nightly-test.md) or do not run this test.",
                missing.join(", ")
            ))
        }
    }
}

/// The storage config the app would store for a Drive storage rooted at `root_folder_id`.
fn drive_storage_credentials(
    creds: &DriveTestCreds,
    root_folder_id: &str,
) -> GoogleDriveCredentials {
    GoogleDriveCredentials {
        client_id: creds.client_id.clone(),
        client_secret: Some(creds.client_secret.clone()),
        refresh_token: creds.refresh_token.clone(),
        root_folder_id: root_folder_id.to_string(),
        google_user_id: None,
        google_user_email: None,
    }
}

// ─── Run folder naming and sweeping ───────────────────────────────────────────

/// Name of this run's folder: `cloudless-ci-<run id>`, where the run id is the
/// GitHub run id and attempt when set, otherwise a fresh UUID. Characters other than
/// ASCII letters, digits and `-` are dropped so the name is always plain.
fn run_folder_name(github_run_id: Option<&str>, github_run_attempt: Option<&str>) -> String {
    let raw = match (github_run_id, github_run_attempt) {
        (Some(id), Some(attempt)) if !id.is_empty() => format!("{id}-{attempt}"),
        (Some(id), _) if !id.is_empty() => id.to_string(),
        _ => Uuid::now_v7().to_string(),
    };
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let id = if clean.is_empty() {
        Uuid::now_v7().to_string()
    } else {
        clean
    };
    format!("{RUN_FOLDER_PREFIX}{id}")
}

/// Whether `name` is a folder this test may delete: it starts with the run prefix
/// and has something after it. The single guard every delete goes through.
fn is_run_folder_name(name: &str) -> bool {
    name.len() > RUN_FOLDER_PREFIX.len() && name.starts_with(RUN_FOLDER_PREFIX)
}

/// Whether a leftover folder is old enough to sweep: a run folder created more than
/// [`SWEEP_AFTER_DAYS`] days before `now`. Younger ones may belong to a run still going.
fn should_sweep(name: &str, created_time: DateTime<Utc>, now: DateTime<Utc>) -> bool {
    is_run_folder_name(name) && now - created_time > chrono::Duration::days(SWEEP_AFTER_DAYS)
}

// ─── Minimal Drive client for the run folder ──────────────────────────────────

/// A Drive folder as listed by [`DriveAdmin`].
#[derive(Debug, Deserialize)]
struct DriveFolder {
    id: String,
    name: String,
    #[serde(rename = "createdTime")]
    created_time: DateTime<Utc>,
    #[serde(default, rename = "mimeType")]
    mime_type: String,
}

/// Creates, lists and deletes this test's run folders, using the same OAuth
/// credentials as the storage. Chunks themselves go only through the real
/// [`GoogleDriveStorageAdaptor`]; this only manages the folder around them.
///
/// Errors carry the HTTP status and Google's error text, never a token.
struct DriveAdmin {
    client: reqwest::Client,
    access_token: String,
}

impl DriveAdmin {
    /// Exchanges the refresh token for an access token.
    async fn sign_in(creds: &DriveTestCreds) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("building HTTP client failed: {e}"))?;
        let resp = client
            .post(GOOGLE_TOKEN_ENDPOINT)
            .form(&[
                ("client_id", creds.client_id.as_str()),
                ("client_secret", creds.client_secret.as_str()),
                ("refresh_token", creds.refresh_token.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .map_err(|e| format!("Google token request failed: {e}"))?;
        let status = resp.status();
        if !status.is_success() {
            // Only the `error` code (e.g. `invalid_grant`): the body never holds a
            // token on failure, but there is no reason to echo more of it.
            #[derive(Deserialize)]
            struct TokenError {
                error: Option<String>,
            }
            let code = resp
                .json::<TokenError>()
                .await
                .ok()
                .and_then(|e| e.error)
                .unwrap_or_default();
            return Err(format!(
                "Google token refresh failed ({status}) {code}. If the refresh token was \
                 revoked or expired, re-authorise with scripts/gdrive-ci-authorize.py."
            ));
        }
        #[derive(Deserialize)]
        struct TokenOk {
            access_token: String,
        }
        let ok: TokenOk = resp
            .json()
            .await
            .map_err(|e| format!("Google token response unreadable: {e}"))?;
        Ok(Self {
            client,
            access_token: ok.access_token,
        })
    }

    /// Turns a non-success response into an error with status and a capped body.
    async fn fail(resp: reqwest::Response, what: &str) -> String {
        let status = resp.status();
        let body: String = resp
            .text()
            .await
            .unwrap_or_default()
            .chars()
            .take(300)
            .collect();
        format!("Drive {what} failed ({status}): {body}")
    }

    /// Creates the folder `name` in My Drive and returns its id.
    async fn create_run_folder(&self, name: &str) -> Result<String, String> {
        if !is_run_folder_name(name) {
            return Err(format!(
                "refusing to create {name:?}: not a run folder name"
            ));
        }
        let resp = self
            .client
            .post(DRIVE_FILES_API)
            .bearer_auth(&self.access_token)
            .query(&[("fields", "id")])
            .json(&serde_json::json!({
                "name": name,
                "mimeType": DRIVE_FOLDER_MIME,
                "parents": ["root"],
            }))
            .send()
            .await
            .map_err(|e| format!("Drive folder create failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp, "folder create").await);
        }
        #[derive(Deserialize)]
        struct Created {
            id: String,
        }
        let created: Created = resp
            .json()
            .await
            .map_err(|e| format!("Drive folder create response unreadable: {e}"))?;
        Ok(created.id)
    }

    /// Lists the run folders in My Drive (the app can only see folders it created).
    async fn list_run_folders(&self) -> Result<Vec<DriveFolder>, String> {
        let query = format!(
            "'root' in parents and mimeType = '{DRIVE_FOLDER_MIME}' and \
             name contains '{RUN_FOLDER_PREFIX}' and trashed = false"
        );
        let mut folders = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let mut req = self
                .client
                .get(DRIVE_FILES_API)
                .bearer_auth(&self.access_token)
                .query(&[
                    ("q", query.as_str()),
                    (
                        "fields",
                        "nextPageToken,files(id,name,createdTime,mimeType)",
                    ),
                    ("pageSize", "100"),
                ]);
            if let Some(token) = &page_token {
                req = req.query(&[("pageToken", token.as_str())]);
            }
            let resp = req
                .send()
                .await
                .map_err(|e| format!("Drive folder list failed: {e}"))?;
            if !resp.status().is_success() {
                return Err(Self::fail(resp, "folder list").await);
            }
            #[derive(Deserialize)]
            struct Page {
                #[serde(default)]
                files: Vec<DriveFolder>,
                #[serde(rename = "nextPageToken")]
                next_page_token: Option<String>,
            }
            let page: Page = resp
                .json()
                .await
                .map_err(|e| format!("Drive folder list response unreadable: {e}"))?;
            // `name contains` matches word prefixes; keep only exact run folders.
            folders.extend(
                page.files
                    .into_iter()
                    .filter(|f| is_run_folder_name(&f.name)),
            );
            match page.next_page_token {
                Some(token) if !token.is_empty() => page_token = Some(token),
                _ => break,
            }
        }
        Ok(folders)
    }

    /// Permanently deletes the folder `id` and everything in it, after reading its
    /// name back from Drive and checking it is a run folder. Anything else is refused.
    async fn delete_run_folder(&self, id: &str) -> Result<(), String> {
        let url = format!("{DRIVE_FILES_API}/{id}");
        let resp = self
            .client
            .get(&url)
            .bearer_auth(&self.access_token)
            .query(&[("fields", "id,name,createdTime,mimeType")])
            .send()
            .await
            .map_err(|e| format!("Drive folder lookup failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp, "folder lookup").await);
        }
        let folder: DriveFolder = resp
            .json()
            .await
            .map_err(|e| format!("Drive folder lookup response unreadable: {e}"))?;
        if !is_run_folder_name(&folder.name) || folder.mime_type != DRIVE_FOLDER_MIME {
            return Err(format!(
                "refusing to delete {:?} ({}): not a run folder",
                folder.name, folder.mime_type
            ));
        }
        let resp = self
            .client
            .delete(&url)
            .bearer_auth(&self.access_token)
            .send()
            .await
            .map_err(|e| format!("Drive folder delete failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(Self::fail(resp, "folder delete").await);
        }
        Ok(())
    }

    /// Deletes run folders older than [`SWEEP_AFTER_DAYS`]. Returns how many.
    async fn sweep_old_run_folders(&self) -> Result<usize, String> {
        let now = Utc::now();
        let mut deleted = 0;
        for folder in self.list_run_folders().await? {
            if should_sweep(&folder.name, folder.created_time, now) {
                self.delete_run_folder(&folder.id).await?;
                deleted += 1;
            }
        }
        Ok(deleted)
    }
}

// ─── Test data ────────────────────────────────────────────────────────────────

/// Files of the first backup, keyed by path relative to the source folder.
///
/// Covers: small text, unicode and odd names, a hidden file, an empty file, exactly
/// one chunk (4 MiB), one chunk plus one byte, about 10 MiB (two full chunks and a
/// partial one), and two identical files for deduplication. About 19 MiB in total.
fn first_backup_files(run_id: Uuid) -> BTreeMap<String, Vec<u8>> {
    let mib = 1024 * 1024;
    let copy = random_bytes(mib + 7);
    let mut files = BTreeMap::new();
    files.insert(
        "notes.txt".to_string(),
        format!("Nightly Google Drive test, run {run_id}.\n").into_bytes(),
    );
    files.insert(
        "docs/readme.md".to_string(),
        format!("# Readme\n\nRun {run_id}.\n").into_bytes(),
    );
    files.insert(
        "unicode/naïve café ☕.txt".to_string(),
        "Ünïcödé content ✓\n".as_bytes().to_vec(),
    );
    files.insert(
        "unicode/日本語のファイル.txt".to_string(),
        "こんにちは\n".as_bytes().to_vec(),
    );
    files.insert(
        "odd names/spaces & 'quotes' (1).txt".to_string(),
        b"spaces and quotes\n".to_vec(),
    );
    files.insert(
        "odd names/semi;colon#hash%percent+plus=equals.txt".to_string(),
        b"punctuation\n".to_vec(),
    );
    files.insert("odd names/.hidden".to_string(), b"hidden file\n".to_vec());
    files.insert(
        "odd names/emoji 😀 file.bin".to_string(),
        random_bytes(3_000),
    );
    files.insert("empty.txt".to_string(), Vec::new());
    files.insert("sizes/exactly-4MiB.bin".to_string(), random_bytes(4 * mib));
    files.insert(
        "sizes/4MiB-plus-1.bin".to_string(),
        random_bytes(4 * mib + 1),
    );
    files.insert(
        "sizes/about-10MiB.bin".to_string(),
        random_bytes(10 * mib + 4_321),
    );
    files.insert("dedup/copy-a.bin".to_string(), copy.clone());
    files.insert("dedup/copy-b.bin".to_string(), copy);
    files
}

/// Path of the large file whose tail changes in the second backup.
const BIG_FILE: &str = "sizes/about-10MiB.bin";

/// The second backup's files: `notes.txt` and a unicode file get new text, the last
/// 100 bytes of [`BIG_FILE`] change (its first two chunks stay the same), and one
/// file is added. Returns the full set and the relative paths that changed or were added.
fn second_backup_files(
    first: &BTreeMap<String, Vec<u8>>,
    run_id: Uuid,
) -> (BTreeMap<String, Vec<u8>>, BTreeSet<String>) {
    let mut files = first.clone();
    let mut changed = BTreeSet::new();
    let mut set = |path: &str, content: Vec<u8>| {
        files.insert(path.to_string(), content);
        changed.insert(path.to_string());
    };
    set(
        "notes.txt",
        format!("Nightly Google Drive test, run {run_id}, second version.\n").into_bytes(),
    );
    set(
        "unicode/naïve café ☕.txt",
        "Ünïcödé content, changed ✓✓\n".as_bytes().to_vec(),
    );
    let mut big = first.get(BIG_FILE).cloned().unwrap_or_default();
    let tail = big.len().saturating_sub(100);
    let new_tail = random_bytes(big.len() - tail);
    big[tail..].copy_from_slice(&new_tail);
    set(BIG_FILE, big);
    set(
        "added after first backup.txt",
        b"new in the second backup\n".to_vec(),
    );
    (files, changed)
}

/// Writes the files listed in `paths` (all of `files` when `None`) under `dir`.
///
/// A file that already existed gets a modification time two seconds past its
/// previous one, so change detection (size + mtime) sees it even when the new
/// content has the same size and the file system has coarse timestamps. Files not
/// listed are left alone, so their mtime stays and the next backup skips them.
fn write_files(dir: &Path, files: &BTreeMap<String, Vec<u8>>, paths: Option<&BTreeSet<String>>) {
    for (path, content) in files {
        if paths.is_some_and(|p| !p.contains(path)) {
            continue;
        }
        let full = dir.join(path);
        let before = std::fs::metadata(&full).and_then(|m| m.modified()).ok();
        write_file(dir, path, content);
        if let Some(before) = before {
            let file = std::fs::File::options()
                .write(true)
                .open(&full)
                .expect("reopen file to set mtime");
            file.set_modified(before + Duration::from_secs(2))
                .expect("set file mtime");
        }
    }
}

/// Distinct chunk contents across all `versions` of the files, using the backup
/// chunk size, as SHA-256 → chunk length. Equal plaintext chunks share one chunk id
/// and so one object in storage; empty files have no chunks.
fn distinct_chunks<'a>(
    versions: impl IntoIterator<Item = &'a Vec<u8>>,
) -> BTreeMap<Vec<u8>, usize> {
    let mut seen = BTreeMap::new();
    for content in versions {
        for chunk in content.chunks(BACKUP_CHUNK_SIZE) {
            seen.insert(Sha256::digest(chunk).to_vec(), chunk.len());
        }
    }
    seen
}

/// Number of chunk objects Drive should hold for `versions` (see [`distinct_chunks`]).
fn distinct_chunk_count<'a>(versions: impl IntoIterator<Item = &'a Vec<u8>>) -> usize {
    distinct_chunks(versions).len()
}

/// Lowercase hex SHA-256 of `data`, for readable comparisons.
fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// SHA-256 of every regular file under `dir`, keyed by `/`-separated relative path.
fn hash_tree(dir: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for entry in walkdir::WalkDir::new(dir) {
        let entry = entry.expect("walk restore dir");
        if entry.file_type().is_file() {
            let rel = entry
                .path()
                .strip_prefix(dir)
                .expect("path under restore dir")
                .to_string_lossy()
                .replace('\\', "/");
            let data = std::fs::read(entry.path()).expect("read restored file");
            out.insert(rel, sha256_hex(&data));
        }
    }
    out
}

/// Expected `hash_tree` output for `files`.
fn expected_hashes(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, String> {
    files
        .iter()
        .map(|(path, content)| (path.clone(), sha256_hex(content)))
        .collect()
}

// ─── Backup and restore steps ─────────────────────────────────────────────────

/// One signed-in computer: its env (with its own local index), keys and device id.
struct Computer {
    env: AppEnv,
    dek: Dek,
    derived_keys: DerivedKeys,
    device_id: Uuid,
    _index_dir: TempDir,
}

/// How [`sign_in_computer`] gets the account and its encryption key.
#[derive(Clone, Copy, PartialEq)]
enum Account {
    /// Sign up, sign in, set up encryption (the first computer).
    New,
    /// Sign in and unlock the existing key with the password (a new computer).
    Existing,
}

/// Brings up a computer with a fresh local data dir: signs up when `account` is
/// [`Account::New`], signs in as `email`, sets up or unlocks the encryption key with
/// the password, and registers the computer. Returns it with the user's id.
async fn sign_in_computer(email: &str, label: &str, account: Account) -> (Computer, Uuid) {
    let index_dir = TempDir::new().expect("index dir");
    let env = AppEnv::new(
        api_base_url(),
        SqliteLocalIndex::open(&index_dir.path().join(".cloudless_index.db"))
            .await
            .expect("SQLite index"),
    );
    if account == Account::New {
        user_app::create_user(
            &env,
            UserCreateRequest {
                name: "Drive Nightly".to_string(),
                email: email.to_string(),
                password: ACCOUNT_PASSWORD.to_string(),
            },
        )
        .await
        .expect("sign-up failed");
    }
    let login = user_app::login(
        &env,
        LoginRequest {
            email: email.to_string(),
            password: ACCOUNT_PASSWORD.to_string(),
        },
    )
    .await
    .expect("login failed");
    let dek = if account == Account::New {
        user_app::setup_encryption(&env, ACCOUNT_PASSWORD)
            .await
            .expect("encryption setup failed")
    } else {
        user_app::unlock_dek(&env, ACCOUNT_PASSWORD, DekKeyType::Password)
            .await
            .expect("unlocking the encryption key with the password failed")
    };
    let derived_keys = DerivedKeys::derive(&dek).expect("deriving keys failed");
    let device = config_app::get_or_create_local_device(
        &env,
        GetOrCreateLocalDeviceRequest {
            physical_device_id: format!("gdrive-nightly-{label}-{}", Uuid::now_v7()),
            display_name: Some(format!("Drive nightly {label}")),
            platform: "test".to_string(),
        },
    )
    .await
    .expect("device registration failed");
    (
        Computer {
            env,
            dek,
            derived_keys,
            device_id: device.id,
            _index_dir: index_dir,
        },
        login.user_id,
    )
}

/// Runs one backup of `config_id` to completion; fails on any failure event.
async fn backup(computer: &Computer, config_id: Uuid) -> Vec<BackupResult> {
    let rx = start_backup(
        computer.env.clone(),
        computer.dek.clone(),
        computer.derived_keys.clone(),
        computer.device_id,
        config_id,
        CancellationToken::new(),
    );
    let results = drain_backup_results(rx).await;
    assert_no_backup_failures(&results);
    results
}

/// `(chunk_index, deduplicated)` of every chunk event for `relative` in a backup
/// run, sorted by chunk index.
fn chunk_dedup_flags(results: &[BackupResult], source: &Path, relative: &str) -> Vec<(u32, bool)> {
    let full = source.join(relative).to_string_lossy().to_string();
    results
        .iter()
        .filter_map(|r| match r {
            BackupResult::ChunkUploaded {
                file_path,
                chunk_index,
                deduplicated,
                ..
            } if *file_path == full => Some((*chunk_index, *deduplicated)),
            _ => None,
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Relative paths of the files a backup run completed.
fn completed_files(results: &[BackupResult], source: &Path) -> BTreeSet<String> {
    results
        .iter()
        .filter_map(|r| match r {
            BackupResult::FileCompleted { file_path, .. } => Some(relative_to(file_path, source)),
            _ => None,
        })
        .collect()
}

/// Number of chunk objects the real Drive adaptor lists for `user_id`.
async fn drive_object_count(creds: &DriveTestCreds, root_folder_id: &str, user_id: Uuid) -> usize {
    let adaptor = GoogleDriveStorageAdaptor::new(
        drive_storage_credentials(creds, root_folder_id),
        Uuid::now_v7(),
    )
    .await
    .expect("opening Google Drive storage failed");
    adaptor
        .list(&ObjectKey::new(format!("{user_id}/")))
        .await
        .expect("listing chunk objects on Google Drive failed")
        .len()
}

/// Which version of each file to restore.
#[derive(Clone, Copy)]
enum Pick {
    /// Version 1; files added later are left out.
    First,
    /// The highest version.
    Latest,
}

/// Restores `pick` of the backed-up files into a new empty folder and checks the
/// folder holds exactly `expected` (relative path → content), compared by SHA-256.
///
/// With [`Pick::First`] only files whose path is in `expected` are selected: a file
/// added by a later backup also starts at version 1, but was not in the first one.
async fn restore_and_compare(
    computer: &Computer,
    config_id: Uuid,
    source: &Path,
    pick: Pick,
    expected: &BTreeMap<String, Vec<u8>>,
    label: &str,
) {
    let browse = list_backed_up_files(&computer.env, config_id, None, 100, &computer.derived_keys)
        .await
        .expect("list_backed_up_files failed");
    let selections: Vec<RestoreFileSelection> = browse
        .files
        .iter()
        .filter_map(|f| {
            let file_path = decrypt_backed_up_path(f, &computer.derived_keys);
            let version = match pick {
                Pick::First => {
                    if !expected.contains_key(&relative_to(&file_path, source)) {
                        return None;
                    }
                    f.versions.iter().find(|v| v.version == 1)
                }
                Pick::Latest => f.versions.iter().max_by_key(|v| v.version),
            }?;
            Some(RestoreFileSelection {
                version_id: version.version_id,
                file_path,
                size: version.size,
                version: version.version,
            })
        })
        .collect();
    assert_eq!(
        selections.len(),
        expected.len(),
        "{label}: number of files to restore"
    );

    let restore_dir = TempDir::new().expect("restore dir");
    let rx = start_restore(
        computer.env.clone(),
        computer.dek.clone(),
        computer.device_id,
        config_id,
        selections,
        RestoreDestination::CustomPath(restore_dir.path().to_string_lossy().to_string()),
        OverwriteBehavior::Overwrite,
        CancellationToken::new(),
    );
    let results = drain_restore_results(rx).await;
    assert_no_restore_failures(&results);
    let missing = results
        .iter()
        .find_map(|r| match r {
            RestoreResult::IntegrityCheckComplete { missing, .. } => Some(*missing),
            _ => None,
        })
        .unwrap_or_else(|| panic!("{label}: no IntegrityCheckComplete event"));
    assert_eq!(missing, 0, "{label}: chunks missing on Google Drive");

    // Restored files land at their path relative to the source folder, so the
    // restore folder must hold exactly the expected tree.
    assert_eq!(
        hash_tree(restore_dir.path()),
        expected_hashes(expected),
        "{label}: restored files differ from the originals (path → SHA-256)"
    );
}

/// The whole scenario after the run folder exists (phases 1 to 5).
async fn run_scenario(creds: DriveTestCreds, root_folder_id: String) {
    let run_id = Uuid::now_v7();

    // ── 1. Account, computer A, Drive storage, folder ─────────────────────────
    let email = format!("gdrive-nightly-{run_id}@cloudless.test");
    let (computer_a, user_id) = sign_in_computer(&email, "A", Account::New).await;

    let storage_id = register_storage(
        &computer_a.env,
        &computer_a.dek,
        "Drive nightly",
        RemoteStorageType::GoogleDrive,
        RemoteStorageConfig::GoogleDrive(drive_storage_credentials(&creds, &root_folder_id)),
    )
    .await;
    let source = TempDir::new().expect("source dir");
    let source_path = source.path().to_string_lossy().to_string();
    let config_id = create_backup_config_on_storage(
        &computer_a.env,
        &computer_a.derived_keys,
        computer_a.device_id,
        &source_path,
        storage_id,
        "Drive nightly folder",
    )
    .await;

    // ── 2. First backup ───────────────────────────────────────────────────────
    let v1 = first_backup_files(run_id);
    write_files(source.path(), &v1, None);
    let first = backup(&computer_a, config_id).await;
    assert_eq!(
        completed_files(&first, source.path()),
        v1.keys().cloned().collect::<BTreeSet<_>>(),
        "first backup must complete every file"
    );
    // Files back up one after another, in scan order: whichever copy goes first
    // uploads the chunk, the other (same bytes) finds it stored and uploads nothing.
    let mut copy_flags = [
        chunk_dedup_flags(&first, source.path(), "dedup/copy-a.bin"),
        chunk_dedup_flags(&first, source.path(), "dedup/copy-b.bin"),
    ];
    copy_flags.sort();
    assert_eq!(
        copy_flags,
        [vec![(0, false)], vec![(0, true)]],
        "one identical copy uploads its chunk, the other must be deduplicated"
    );
    let expected_objects = distinct_chunk_count(v1.values());
    assert_eq!(
        drive_object_count(&creds, &root_folder_id, user_id).await,
        expected_objects,
        "Drive must hold exactly one object per distinct chunk after the first backup"
    );

    // ── 3. Change some files, second backup ───────────────────────────────────
    let (v2, changed) = second_backup_files(&v1, run_id);
    write_files(source.path(), &v2, Some(&changed));
    let second = backup(&computer_a, config_id).await;
    assert_eq!(
        completed_files(&second, source.path()),
        changed,
        "second backup must back up exactly the changed and added files"
    );
    assert_eq!(
        chunk_dedup_flags(&second, source.path(), BIG_FILE),
        vec![(0, true), (1, true), (2, false)],
        "only the changed last chunk of the big file is uploaded again"
    );
    assert_eq!(
        drive_object_count(&creds, &root_folder_id, user_id).await,
        distinct_chunk_count(v1.values().chain(v2.values())),
        "Drive must hold exactly one object per distinct chunk after the second backup"
    );

    // ── 4. Restore both versions on computer A ────────────────────────────────
    restore_and_compare(
        &computer_a,
        config_id,
        source.path(),
        Pick::First,
        &v1,
        "restore of version 1",
    )
    .await;
    restore_and_compare(
        &computer_a,
        config_id,
        source.path(),
        Pick::Latest,
        &v2,
        "restore of the latest versions",
    )
    .await;

    // ── 5. New computer: sign in, unlock, find the folder, restore latest ─────
    let (computer_b, user_b) = sign_in_computer(&email, "B", Account::Existing).await;
    assert_eq!(user_b, user_id, "same account on the new computer");
    let configs = config_app::list_all_backup_configs(&computer_b.env)
        .await
        .expect("listing folders on the new computer failed");
    let found = configs
        .list
        .iter()
        .find(|c| c.config_id == config_id)
        .expect("the new computer must see the backed-up folder");
    assert!(
        matches!(found.storage_type, RemoteStorageType::GoogleDrive),
        "the folder's storage is Google Drive"
    );
    restore_and_compare(
        &computer_b,
        config_id,
        source.path(),
        Pick::Latest,
        &v2,
        "restore of the latest versions on a new computer",
    )
    .await;
}

// ─── The test ─────────────────────────────────────────────────────────────────

/// Backs up to and restores from a real Google Drive; see the module docs.
///
/// The scenario runs in its own task so a failed assertion (a panic) is caught,
/// the run folder is deleted, and the panic is then re-raised.
#[tokio::test]
#[ignore = "nightly: needs Google Drive test credentials and an unlimited API server; see module docs"]
async fn e2e_gdrive_backup_restore_and_new_computer() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_test_writer()
        .try_init()
        .ok();

    let creds = drive_test_creds_from(|name| std::env::var(name).ok())
        .unwrap_or_else(|message| panic!("{message}"));
    let admin = DriveAdmin::sign_in(&creds)
        .await
        .unwrap_or_else(|e| panic!("{e}"));

    // ── 0. Sweep old run folders, create this run's folder ────────────────────
    let swept = admin
        .sweep_old_run_folders()
        .await
        .unwrap_or_else(|e| panic!("sweeping old run folders failed: {e}"));
    println!("Swept {swept} run folder(s) older than {SWEEP_AFTER_DAYS} days");
    let folder_name = run_folder_name(
        std::env::var("GITHUB_RUN_ID").ok().as_deref(),
        std::env::var("GITHUB_RUN_ATTEMPT").ok().as_deref(),
    );
    let folder_id = admin
        .create_run_folder(&folder_name)
        .await
        .unwrap_or_else(|e| panic!("{e}"));
    println!("Using Drive folder {folder_name}");

    let outcome = tokio::spawn(run_scenario(creds.clone(), folder_id.clone())).await;

    // ── 6. Delete the run folder whatever the outcome ─────────────────────────
    // A fresh access token: the first may have expired during a long run.
    let cleanup = match DriveAdmin::sign_in(&creds).await {
        Ok(admin) => admin.delete_run_folder(&folder_id).await,
        Err(e) => Err(e),
    };
    if let Err(e) = &cleanup {
        eprintln!(
            "Deleting run folder {folder_name} failed: {e} (the next run sweeps it after {SWEEP_AFTER_DAYS} days)"
        );
    }
    match outcome {
        Ok(()) => {}
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => panic!("scenario task ended unexpectedly: {e}"),
    }
    cleanup.unwrap_or_else(|e| panic!("deleting run folder failed: {e}"));
    println!("Google Drive nightly test PASSED");
}

// ─── Unit tests for the pure helpers (no network) ─────────────────────────────

/// All three variables set → credentials; values are never shown by `Debug`.
#[test]
fn creds_from_env_reads_all_three_and_redacts_debug() {
    let creds = drive_test_creds_from(|name| Some(format!("value-of-{name}"))).expect("all set");
    assert_eq!(creds.client_id, "value-of-GDRIVE_TEST_CLIENT_ID");
    assert_eq!(creds.client_secret, "value-of-GDRIVE_TEST_CLIENT_SECRET");
    assert_eq!(creds.refresh_token, "value-of-GDRIVE_TEST_REFRESH_TOKEN");
    let debug = format!("{creds:?}");
    assert!(!debug.contains("value-of"), "Debug leaked a value: {debug}");
}

/// Missing or blank variables fail with every missing name, and only names: an
/// explicit run without credentials must fail loudly, never pass.
#[test]
fn creds_from_env_names_every_missing_variable() {
    let err = drive_test_creds_from(|name| match name {
        ENV_CLIENT_ID => Some("id-value".to_string()),
        ENV_CLIENT_SECRET => Some("   ".to_string()),
        _ => None,
    })
    .expect_err("two missing");
    assert!(err.contains(ENV_CLIENT_SECRET), "{err}");
    assert!(err.contains(ENV_REFRESH_TOKEN), "{err}");
    assert!(!err.contains(ENV_CLIENT_ID), "{err}");
    assert!(
        !err.contains("id-value"),
        "error must not echo values: {err}"
    );

    let none = drive_test_creds_from(|_| None).expect_err("all missing");
    for name in [ENV_CLIENT_ID, ENV_CLIENT_SECRET, ENV_REFRESH_TOKEN] {
        assert!(none.contains(name), "{none}");
    }
}

/// The folder name uses the GitHub run id and attempt, drops unsafe characters, and
/// falls back to a UUID locally; it is always a deletable run folder name.
#[test]
fn run_folder_name_uses_run_id_and_is_always_prefixed() {
    assert_eq!(
        run_folder_name(Some("123456"), Some("2")),
        "cloudless-ci-123456-2"
    );
    assert_eq!(run_folder_name(Some("123456"), None), "cloudless-ci-123456");
    assert_eq!(
        run_folder_name(Some("12'/ or 1=1"), Some("1")),
        "cloudless-ci-12or11-1"
    );
    let local = run_folder_name(None, None);
    assert!(is_run_folder_name(&local), "{local}");
    assert!(is_run_folder_name(&run_folder_name(Some(""), Some("1"))));
}

/// Only names that start with the prefix and have more after it may be deleted.
#[test]
fn only_prefixed_names_are_run_folders() {
    assert!(is_run_folder_name("cloudless-ci-1"));
    assert!(!is_run_folder_name("cloudless-ci-"));
    assert!(!is_run_folder_name("cloudless"));
    assert!(!is_run_folder_name("My cloudless-ci-1"));
    assert!(!is_run_folder_name("Cloudless-CI-1"));
    assert!(!is_run_folder_name(""));
}

/// Sweep only run folders older than seven days; a younger one may be a run in progress.
#[test]
fn sweep_takes_only_old_run_folders() {
    let now = Utc::now();
    let old = now - chrono::Duration::days(8);
    let young = now - chrono::Duration::days(6);
    assert!(should_sweep("cloudless-ci-1", old, now));
    assert!(!should_sweep("cloudless-ci-1", young, now));
    assert!(!should_sweep("Photos", old, now));
}

/// Distinct chunk count: identical files share chunks, a 4 MiB + 1 file has two,
/// an empty file none, and a file whose tail changed adds only its last chunk.
#[test]
fn distinct_chunk_count_matches_dedup_rules() {
    let a = vec![1u8; BACKUP_CHUNK_SIZE + 1];
    let b = a.clone();
    let empty: Vec<u8> = Vec::new();
    // a: [full of 1s][one 1]; b identical → 2 distinct chunks total.
    assert_eq!(distinct_chunk_count([&a, &b, &empty]), 2);
    let mut changed = a.clone();
    if let Some(last) = changed.last_mut() {
        *last = 2;
    }
    assert_eq!(distinct_chunk_count([&a, &changed]), 3);
}

/// The second backup set changes exactly the listed files, keeps the big file's
/// size and first two chunks, and stays within the upload budget.
#[test]
fn second_backup_changes_only_listed_files() {
    let run_id = Uuid::now_v7();
    let v1 = first_backup_files(run_id);
    let (v2, changed) = second_backup_files(&v1, run_id);
    for (path, content) in &v2 {
        let same = v1.get(path) == Some(content);
        assert_eq!(!same, changed.contains(path), "{path}");
    }
    let (old, new) = (&v1[BIG_FILE], &v2[BIG_FILE]);
    assert_eq!(old.len(), new.len());
    assert_eq!(old[..2 * BACKUP_CHUNK_SIZE], new[..2 * BACKUP_CHUNK_SIZE]);
    // Upload budget: each distinct chunk is uploaded once across both backups.
    let uploaded: usize = distinct_chunks(v1.values().chain(v2.values()))
        .values()
        .sum();
    assert!(
        uploaded < 25 * 1024 * 1024,
        "{uploaded} bytes uploaded per run"
    );
}
