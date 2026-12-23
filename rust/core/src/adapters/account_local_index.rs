//! One local file index per signed-in account.
//!
//! Each account has its own SQLite index under the app's data directory:
//!
//! ```text
//! <data dir>/local_index.db                         shared index of older builds (read only)
//! <data dir>/local_index.db.migrated-<date>         the shared index once moved out of the way
//! <data dir>/accounts/<user id>/local_index.db      the account's index
//! ```
//!
//! [`AccountLocalIndex`] is the [`LocalIndexPort`] the desktop app uses. It holds
//! at most one open index, owned by one account. Sign-in, sign-out and lock close
//! it; [`AccountLocalIndex::ensure_open_for`] opens the signed-in account's index.
//! Closing waits for operations in flight and then closes the database, so after
//! it returns nothing can read or write the previous account's index.
//!
//! Long-running work (backups, index rebuilds) uses a handle from
//! [`AccountLocalIndex::bind_to`]: it only works with the index that was open when
//! it was bound. Once that index is closed, even if the same account opens it
//! again, the bound handle fails instead of reading or writing.
//!
//! ## Moving rows out of the shared index
//!
//! The backup pipeline takes each file's last backed-up version from the local
//! index. An account index that starts empty while the server already has
//! versions would make every backup of an existing file fail. So the first time an
//! account's index is created, [`open_account_index`] copies that account's rows
//! from the shared index of older builds: the rows whose backup config ids the
//! server lists for the account. The copy:
//!
//! - is built in a temporary file and renamed into place only when complete, so
//!   the account index never exists half-filled (a crash leaves the temporary
//!   file, which the next attempt discards and rebuilds);
//! - runs once: when the account index exists it is opened as it is;
//! - only reads the shared index (opened read-only); its contents are never
//!   changed and it is never deleted;
//! - fails with an error, and creates nothing, when the shared index has rows but
//!   the account's backup configs can't be listed or the rows can't be copied.
//!
//! ## Moving the shared index out of the way
//!
//! The shared index holds the file paths of every account that used older builds
//! on this computer. Once the signed-in account's index exists (its copy has been
//! saved and renamed into place), [`open_account_index`] renames the shared file
//! to `local_index.db.migrated-<date>` so it is no longer read. It is renamed, not
//! deleted. The rename:
//!
//! - happens only after the account index is complete, never before or during
//!   the copy, and never when the copy failed;
//! - is skipped while the shared index has a `-journal` file or a non-empty
//!   `-wal` file next to it (it may still be open in another app process or hold
//!   rows not yet written to the main file); a later sign-in tries again;
//! - never replaces an existing file (a numbered suffix is added instead);
//! - is best effort: a failure is logged and does not stop the sign-in.
//!
//! Another account that signs in later finds no shared index, so its index starts
//! empty. Its backups still work: the first upload of each file that the server
//! already has gets a version conflict, adopts the server's latest version and
//! uploads a new version (see `applications::backup::version_conflict`). An empty
//! index never selects files for local cleanup.

use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{
    Connection, SqliteConnection,
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous},
};
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::{
    adapters::{file_lock, sqlite_local_index::SqliteLocalIndex},
    model::{app_error::AppError, base::AppResult, local_index::LocalIndexEntry},
    ports::local_index::LocalIndexPort,
};

/// File name of a local index database (shared or per account).
pub const INDEX_FILE_NAME: &str = "local_index.db";

/// Directory, under the data directory, that holds one directory per account.
pub const ACCOUNTS_DIR_NAME: &str = "accounts";

/// Temporary file the account index is built in before it is renamed into place.
const IMPORT_TEMP_FILE_NAME: &str = "local_index.db.importing";

/// Start of the name the shared index is renamed to once it is no longer read
/// (followed by the date, `YYYY-MM-DD`).
pub const MIGRATED_INDEX_PREFIX: &str = "local_index.db.migrated-";

/// Lock file that keeps two app processes from building the same account index
/// at the same time.
const IMPORT_LOCK_FILE_NAME: &str = "local_index.lock";

/// Columns of the `files` table, in the order both schemas define them.
const FILE_COLUMNS: &str = "backup_config_id, path, size, mtime, content_hash, encrypted_name, \
     encrypted_name_nonce, blind_index, remote_file_id, last_backed_up_version, synced_at";

/// Message of the error returned when no index is open (signed out, locked, or
/// the account index couldn't be prepared).
pub const INDEX_NOT_OPEN_MESSAGE: &str =
    "This account's local file index isn't open. Sign in and unlock to continue.";

/// Message of the error returned by a bound handle after its index was closed.
pub const INDEX_SESSION_ENDED_MESSAGE: &str =
    "The local file index was closed because the session ended.";

/// Path of the index shared by every account in older builds.
pub fn legacy_index_path(data_dir: &Path) -> PathBuf {
    data_dir.join(INDEX_FILE_NAME)
}

/// Directory holding `user_id`'s local state. Named by the account id only.
pub fn account_dir(data_dir: &Path, user_id: Uuid) -> PathBuf {
    data_dir.join(ACCOUNTS_DIR_NAME).join(user_id.to_string())
}

/// Path of `user_id`'s local index.
pub fn account_index_path(data_dir: &Path, user_id: Uuid) -> PathBuf {
    account_dir(data_dir, user_id).join(INDEX_FILE_NAME)
}

/// How [`open_account_index`] got the account's index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountIndexSource {
    /// The account index already existed and was opened as it is.
    Existing,
    /// Created, with `rows` rows copied from the shared index (possibly 0 when
    /// the shared index has no rows for this account, or doesn't exist).
    Created { rows: u64 },
}

/// Opens `user_id`'s index under `data_dir`, creating it on first use.
///
/// On creation, the account's rows are copied from the shared index of older
/// builds. `owned_config_ids` lists the backup config ids the server has for the
/// account; it is called only when the shared index has rows. See the module docs
/// for the guarantees. Errors leave no account index behind, so the next call
/// tries again.
pub async fn open_account_index<F, Fut>(
    data_dir: &Path,
    user_id: Uuid,
    owned_config_ids: F,
) -> AppResult<(SqliteLocalIndex, AccountIndexSource)>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<Vec<Uuid>>>,
{
    let index_path = account_index_path(data_dir, user_id);
    if tokio::fs::try_exists(&index_path).await? {
        let index = SqliteLocalIndex::open(&index_path).await?;
        // The account's copy was saved by an earlier sign-in.
        retire_legacy_index_logged(data_dir).await;
        return Ok((index, AccountIndexSource::Existing));
    }

    let dir = account_dir(data_dir, user_id);
    tokio::fs::create_dir_all(&dir).await?;
    // Another app process may be creating the same index: take the lock, then
    // check again.
    let _lock = lock_file(dir.join(IMPORT_LOCK_FILE_NAME)).await?;
    if tokio::fs::try_exists(&index_path).await? {
        let index = SqliteLocalIndex::open(&index_path).await?;
        retire_legacy_index_logged(data_dir).await;
        return Ok((index, AccountIndexSource::Existing));
    }

    let legacy_path = legacy_index_path(data_dir);
    let legacy_rows = count_legacy_rows(&legacy_path).await?;
    let config_ids = if legacy_rows > 0 {
        owned_config_ids().await.map_err(|e| AppError::Internal {
            message: format!(
                "Couldn't list this account's backup configs to move its rows out of the shared local index: {e}"
            ),
            source: Some(Box::new(e)),
        })?
    } else {
        Vec::new()
    };

    let temp_path = dir.join(IMPORT_TEMP_FILE_NAME);
    remove_temp_files(&temp_path).await?;
    let rows = build_index_file(&temp_path, &legacy_path, &config_ids).await?;
    sync_file(&temp_path).await?;
    tokio::fs::rename(&temp_path, &index_path).await?;
    sync_dir(&dir).await;

    tracing::info!(
        %user_id,
        rows,
        shared_rows = legacy_rows,
        "Created this account's local file index"
    );
    let index = SqliteLocalIndex::open(&index_path).await?;
    // Only now, with the copy saved and in place, is the shared index done with.
    retire_legacy_index_logged(data_dir).await;
    Ok((index, AccountIndexSource::Created { rows }))
}

/// Outcome of [`retire_legacy_index`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum LegacyRetirement {
    /// There is no shared index (new install, or already renamed).
    NotPresent,
    /// Left in place because a `-journal` or non-empty `-wal` file sits next to it.
    Skipped,
    /// Renamed to this path.
    Renamed(PathBuf),
}

/// Renames the shared index, if any, out of the way and logs the outcome. A
/// failure is logged as a warning and otherwise ignored: the account index is
/// already complete, and the next sign-in tries again.
async fn retire_legacy_index_logged(data_dir: &Path) {
    match retire_legacy_index(data_dir, Utc::now().date_naive()).await {
        Ok(LegacyRetirement::NotPresent) => {}
        Ok(LegacyRetirement::Skipped) => tracing::info!(
            "Left the shared local index of older builds in place: it may still be in use"
        ),
        Ok(LegacyRetirement::Renamed(to)) => tracing::info!(
            renamed_to = %to.display(),
            "Moved the shared local index of older builds out of the way"
        ),
        Err(e) => tracing::warn!(
            error = %e,
            "Couldn't move the shared local index of older builds out of the way"
        ),
    }
}

/// Renames `<data dir>/local_index.db` to `local_index.db.migrated-<today>` (with
/// a `.2`, `.3`, ... suffix if that name is taken), and its `-wal`/`-shm` files
/// with it. Leaves it in place while a `-journal` file or a non-empty `-wal` file
/// exists. Never deletes or
/// overwrites a file. Call only once the signed-in account's index is complete.
async fn retire_legacy_index(data_dir: &Path, today: NaiveDate) -> AppResult<LegacyRetirement> {
    let legacy_path = legacy_index_path(data_dir);
    if !tokio::fs::try_exists(&legacy_path).await? {
        return Ok(LegacyRetirement::NotPresent);
    }
    // A rollback journal, or a WAL file with frames in it, may hold rows not yet
    // in the main file (or a process still writing). An empty WAL file holds
    // nothing: the read-only opens used for the copy leave one behind.
    if tokio::fs::try_exists(with_suffix(&legacy_path, "-journal")).await? {
        return Ok(LegacyRetirement::Skipped);
    }
    match tokio::fs::metadata(with_suffix(&legacy_path, "-wal")).await {
        Ok(meta) if meta.len() > 0 => return Ok(LegacyRetirement::Skipped),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }

    let base = format!("{MIGRATED_INDEX_PREFIX}{}", today.format("%Y-%m-%d"));
    let mut target = None;
    for n in 1..=100u32 {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base}.{n}")
        };
        let candidate = data_dir.join(name);
        if !tokio::fs::try_exists(&candidate).await?
            && !tokio::fs::try_exists(with_suffix(&candidate, "-wal")).await?
            && !tokio::fs::try_exists(with_suffix(&candidate, "-shm")).await?
        {
            target = Some(candidate);
            break;
        }
    }
    let Some(target) = target else {
        return Err(AppError::Internal {
            message: format!("No free name to rename the shared local index to ({base}.*)"),
            source: None,
        });
    };

    tokio::fs::rename(&legacy_path, &target).await?;
    // The (empty) -wal and the -shm file hold no rows; they move along so
    // nothing is left under the old name.
    for suffix in ["-wal", "-shm"] {
        let side = with_suffix(&legacy_path, suffix);
        if tokio::fs::try_exists(&side).await?
            && let Err(e) = tokio::fs::rename(&side, with_suffix(&target, suffix)).await
        {
            tracing::debug!("Renaming {} failed: {e}", side.display());
        }
    }
    sync_dir(data_dir).await;
    Ok(LegacyRetirement::Renamed(target))
}

/// `path` with `suffix` appended to its file name (for SQLite's side files).
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Takes an exclusive lock on `path` (created if missing), released when the
/// returned file is dropped. Blocks a worker thread, not the async runtime.
/// Uses [`file_lock::lock_exclusive`] because `File::lock` is unsupported on Android.
async fn lock_file(path: PathBuf) -> AppResult<std::fs::File> {
    tokio::task::spawn_blocking(move || -> std::io::Result<std::fs::File> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)?;
        file_lock::lock_exclusive(&file)?;
        Ok(file)
    })
    .await
    .map_err(|e| AppError::Internal {
        message: format!("Lock task failed: {e}"),
        source: Some(Box::new(e)),
    })?
    .map_err(AppError::from)
}

/// Number of rows in the shared index, read through a read-only connection.
/// 0 when the file or its `files` table doesn't exist.
async fn count_legacy_rows(legacy_path: &Path) -> AppResult<u64> {
    if !tokio::fs::try_exists(legacy_path).await? {
        return Ok(0);
    }
    let options = SqliteConnectOptions::new()
        .filename(legacy_path)
        .read_only(true);
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|e| sqlite_error("open the shared local index", e))?;
    let result = async {
        let has_table: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'files'",
        )
        .fetch_one(&mut conn)
        .await?;
        if has_table == 0 {
            return Ok(0);
        }
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM files")
            .fetch_one(&mut conn)
            .await
    }
    .await
    .map_err(|e| sqlite_error("read the shared local index", e));
    if let Err(e) = conn.close().await {
        tracing::debug!("Closing the shared local index failed: {e}");
    }
    Ok(u64::try_from(result?).unwrap_or(0))
}

/// Creates the index schema in `temp_path` and copies the shared index's rows
/// whose backup config id is in `config_ids`, in one transaction. Returns the
/// number of rows copied. The file uses a rollback journal (not WAL) so that,
/// once the connection is closed, everything is in this single file.
async fn build_index_file(
    temp_path: &Path,
    legacy_path: &Path,
    config_ids: &[Uuid],
) -> AppResult<u64> {
    let options = SqliteConnectOptions::new()
        .filename(temp_path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Delete)
        .synchronous(SqliteSynchronous::Full);
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|e| sqlite_error("create the account's local index", e))?;

    let result = async {
        sqlx::migrate!("./migrations/sqlite")
            .run_direct(&mut conn)
            .await
            .map_err(|e| AppError::Internal {
                message: format!("Failed to run SQLite migrations: {e}"),
                source: Some(Box::new(e)),
            })?;
        if config_ids.is_empty() {
            return Ok(0);
        }
        copy_owned_rows(&mut conn, legacy_path, config_ids).await
    }
    .await;

    if let Err(e) = conn.close().await {
        // An unclosed connection may not have written everything: don't use the file.
        return Err(sqlite_error("close the account's local index", e));
    }
    result
}

/// Copies the rows of `config_ids` from the shared index (attached read-only)
/// into the connection's `files` table, in one transaction, and checks that every
/// matching row was copied.
async fn copy_owned_rows(
    conn: &mut SqliteConnection,
    legacy_path: &Path,
    config_ids: &[Uuid],
) -> AppResult<u64> {
    let legacy_uri = read_only_uri(legacy_path).await?;
    sqlx::query("ATTACH DATABASE ?1 AS legacy")
        .bind(&legacy_uri)
        .execute(&mut *conn)
        .await
        .map_err(|e| sqlite_error("attach the shared local index", e))?;

    // Connection-local scratch table (lives in SQLite's temp schema, not in the file).
    sqlx::query("CREATE TEMP TABLE owned_configs (id TEXT PRIMARY KEY)")
        .execute(&mut *conn)
        .await
        .map_err(|e| sqlite_error("prepare the copy", e))?;
    for id in config_ids {
        sqlx::query("INSERT OR IGNORE INTO temp.owned_configs (id) VALUES (?1)")
            .bind(id.to_string())
            .execute(&mut *conn)
            .await
            .map_err(|e| sqlite_error("prepare the copy", e))?;
    }

    let mut tx = conn
        .begin()
        .await
        .map_err(|e| sqlite_error("start the copy", e))?;
    let expected: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM legacy.files \
         WHERE backup_config_id IN (SELECT id FROM temp.owned_configs)",
    )
    .fetch_one(&mut *tx)
    .await
    .map_err(|e| sqlite_error("count the rows to copy", e))?;
    let copied = sqlx::query(&format!(
        "INSERT INTO main.files ({FILE_COLUMNS}) SELECT {FILE_COLUMNS} FROM legacy.files \
         WHERE backup_config_id IN (SELECT id FROM temp.owned_configs)"
    ))
    .execute(&mut *tx)
    .await
    .map_err(|e| sqlite_error("copy rows from the shared local index", e))?
    .rows_affected();
    if i64::try_from(copied).ok() != Some(expected) {
        // Dropping `tx` rolls back.
        return Err(AppError::Internal {
            message: format!(
                "Copied {copied} rows from the shared local index but expected {expected}"
            ),
            source: None,
        });
    }
    tx.commit()
        .await
        .map_err(|e| sqlite_error("save the copied rows", e))?;

    sqlx::query("DETACH DATABASE legacy")
        .execute(&mut *conn)
        .await
        .map_err(|e| sqlite_error("detach the shared local index", e))?;
    Ok(copied)
}

/// `file:` URI that opens `path` read-only (spaces and other characters encoded).
async fn read_only_uri(path: &Path) -> AppResult<String> {
    let absolute = tokio::fs::canonicalize(path).await?;
    let mut url = url::Url::from_file_path(&absolute).map_err(|()| AppError::Internal {
        message: format!(
            "Shared local index path can't be used: {}",
            absolute.display()
        ),
        source: None,
    })?;
    url.set_query(Some("mode=ro"));
    Ok(url.to_string())
}

/// Removes a temporary index file left by an interrupted attempt, with its
/// journal files. Only ever called on the temporary path, never the shared index.
async fn remove_temp_files(temp_path: &Path) -> AppResult<()> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut name = temp_path.as_os_str().to_owned();
        name.push(suffix);
        match tokio::fs::remove_file(PathBuf::from(name)).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Flushes a file's contents to disk before it is renamed into place.
///
/// Opens the file with write access (never creating or truncating it): on
/// Windows, flushing (`FlushFileBuffers`) fails with "Access is denied" on a
/// read-only handle. Unix accepts either.
async fn sync_file(path: &Path) -> AppResult<()> {
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .await?;
    file.sync_all().await?;
    Ok(())
}

/// Flushes a directory entry change (the rename) to disk. Best effort: not every
/// platform can open a directory for syncing.
async fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(file) = tokio::fs::File::open(dir).await
        && let Err(e) = file.sync_all().await
    {
        tracing::debug!("Syncing {} failed: {e}", dir.display());
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Maps a SQLite error with what was being done.
fn sqlite_error(action: &str, e: sqlx::Error) -> AppError {
    AppError::Internal {
        message: format!("Couldn't {action}: {e}"),
        source: Some(Box::new(e)),
    }
}

// ── Account-scoped index handle ────────────────────────────────────

/// The index currently open and whose it is.
struct OpenIndex {
    /// The account that owns it; `None` for [`AccountLocalIndex::fixed`].
    owner: Option<Uuid>,
    /// Changes every time an index is opened, so bound handles notice a reopen.
    session: u64,
    index: SqliteLocalIndex,
}

/// State shared by every clone of an [`AccountLocalIndex`].
struct Shared {
    /// The open index. Operations hold the read lock while they run, so closing
    /// (write lock) waits for them.
    slot: RwLock<Option<OpenIndex>>,
    /// Serialises opening and closing.
    open_lock: Mutex<()>,
    next_session: AtomicU64,
}

/// [`LocalIndexPort`] over the signed-in account's index. See the module docs.
#[derive(Clone)]
pub struct AccountLocalIndex {
    shared: Arc<Shared>,
    /// `Some` for handles from [`Self::bind_to`]: the session they work with.
    bound_session: Option<u64>,
}

impl AccountLocalIndex {
    /// A handle with no index open (the desktop app before sign-in).
    pub fn closed() -> Self {
        Self::with_slot(None)
    }

    /// A handle that always uses `index`, with no account attached. For tools and
    /// tests that manage a single index themselves.
    pub fn fixed(index: SqliteLocalIndex) -> Self {
        Self::with_slot(Some(OpenIndex {
            owner: None,
            session: 0,
            index,
        }))
    }

    /// Builds a handle around an initial slot value.
    fn with_slot(slot: Option<OpenIndex>) -> Self {
        Self {
            shared: Arc::new(Shared {
                slot: RwLock::new(slot),
                open_lock: Mutex::new(()),
                next_session: AtomicU64::new(1),
            }),
            bound_session: None,
        }
    }

    /// The account whose index is open, if any.
    pub async fn owner(&self) -> Option<Uuid> {
        self.shared.slot.read().await.as_ref().and_then(|o| o.owner)
    }

    /// Makes `user_id`'s index the open one. Does nothing if it already is.
    /// Otherwise closes the open index first (waiting for operations in flight),
    /// then calls `open` and keeps what it returns. If `open` fails, no index is
    /// open afterwards.
    pub async fn ensure_open_for<F, Fut>(&self, user_id: Uuid, open: F) -> AppResult<()>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = AppResult<SqliteLocalIndex>>,
    {
        let _guard = self.shared.open_lock.lock().await;
        {
            let slot = self.shared.slot.read().await;
            if let Some(open) = slot.as_ref()
                && open.owner == Some(user_id)
                && !open.index.is_closed()
            {
                return Ok(());
            }
        }
        self.close_locked().await;
        let index = open().await?;
        let session = self.shared.next_session.fetch_add(1, Ordering::SeqCst);
        *self.shared.slot.write().await = Some(OpenIndex {
            owner: Some(user_id),
            session,
            index,
        });
        Ok(())
    }

    /// Closes the open index, if any, after operations in flight finish. Every
    /// later operation fails until an index is opened again.
    pub async fn close(&self) {
        let _guard = self.shared.open_lock.lock().await;
        self.close_locked().await;
    }

    /// [`Self::close`] for callers already holding `open_lock`.
    async fn close_locked(&self) {
        let previous = self.shared.slot.write().await.take();
        if let Some(previous) = previous {
            previous.index.close().await;
            tracing::debug!("Local file index closed");
        }
    }

    /// A handle tied to the index open now, which must be `user_id`'s. It stops
    /// working when that index is closed, even if the account opens it again.
    pub async fn bind_to(&self, user_id: Uuid) -> AppResult<Self> {
        let slot = self.shared.slot.read().await;
        match slot.as_ref() {
            Some(open) if open.owner == Some(user_id) && !open.index.is_closed() => Ok(Self {
                shared: Arc::clone(&self.shared),
                bound_session: Some(open.session),
            }),
            _ => Err(not_open_error()),
        }
    }

    /// The index this handle may use from the locked slot, or why it can't.
    fn usable<'a>(&self, slot: &'a Option<OpenIndex>) -> AppResult<&'a SqliteLocalIndex> {
        let open = slot.as_ref().ok_or_else(not_open_error)?;
        if let Some(session) = self.bound_session
            && session != open.session
        {
            return Err(AppError::Validation {
                message: INDEX_SESSION_ENDED_MESSAGE.to_string(),
                source: None,
            });
        }
        Ok(&open.index)
    }
}

/// Error for "no index open".
fn not_open_error() -> AppError {
    AppError::Validation {
        message: INDEX_NOT_OPEN_MESSAGE.to_string(),
        source: None,
    }
}

#[async_trait]
impl LocalIndexPort for AccountLocalIndex {
    async fn upsert_file(&self, entry: &LocalIndexEntry) -> AppResult<()> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.upsert_file(entry).await
    }

    async fn get_by_path(&self, config_id: Uuid, path: &str) -> AppResult<Option<LocalIndexEntry>> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.get_by_path(config_id, path).await
    }

    async fn list_all(&self, config_id: Uuid) -> AppResult<Vec<LocalIndexEntry>> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.list_all(config_id).await
    }

    async fn list_by_prefix(
        &self,
        config_id: Uuid,
        prefix: &str,
    ) -> AppResult<Vec<LocalIndexEntry>> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.list_by_prefix(config_id, prefix).await
    }

    async fn remove_missing(
        &self,
        config_id: Uuid,
        prefix: &str,
        existing_paths: &[String],
    ) -> AppResult<u64> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?
            .remove_missing(config_id, prefix, existing_paths)
            .await
    }

    async fn mark_backed_up(
        &self,
        config_id: Uuid,
        path: &str,
        version: i32,
        remote_file_id: Uuid,
    ) -> AppResult<()> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?
            .mark_backed_up(config_id, path, version, remote_file_id)
            .await
    }

    async fn count_backed_up(&self, config_id: Uuid) -> AppResult<u64> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.count_backed_up(config_id).await
    }

    async fn clear_all(&self, config_id: Uuid) -> AppResult<()> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?.clear_all(config_id).await
    }

    async fn find_cleanup_candidates(
        &self,
        config_id: Uuid,
        backed_up_before: DateTime<Utc>,
    ) -> AppResult<Vec<LocalIndexEntry>> {
        let slot = self.shared.slot.read().await;
        self.usable(&slot)?
            .find_cleanup_candidates(config_id, backed_up_before)
            .await
    }
}

/// Reads every row of an index file, sorted, for tests that compare contents.
#[cfg(test)]
async fn dump_rows(path: &Path) -> Vec<(String, String, Option<i64>)> {
    use sqlx::Row;
    let options = SqliteConnectOptions::new().filename(path).read_only(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let rows = sqlx::query(
        "SELECT backup_config_id, path, last_backed_up_version FROM files \
         ORDER BY backup_config_id, path",
    )
    .fetch_all(&mut conn)
    .await
    .unwrap();
    conn.close().await.unwrap();
    rows.iter()
        .map(|r| {
            (
                r.get::<String, _>(0),
                r.get::<String, _>(1),
                r.get::<Option<i64>, _>(2),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    //! Tests for the per-account index: where files go, the one-time copy out of
    //! the shared index, and the handle that sign-in / sign-out / lock swap.
    //! Everything runs in temporary directories.
    use super::*;
    use sha2::{Digest, Sha256};

    /// A row for `config_id` at `path`, last backed up as `version`.
    fn entry(config_id: Uuid, path: &str, version: Option<i32>) -> LocalIndexEntry {
        LocalIndexEntry {
            backup_config_id: config_id,
            path: path.to_string(),
            size: 10,
            mtime: Utc::now(),
            content_hash: Some("h".into()),
            encrypted_name: vec![1, 2, 3],
            encrypted_name_nonce: vec![4, 5, 6],
            blind_index: vec![7, 8, 9],
            remote_file_id: version.map(|_| Uuid::now_v7()),
            last_backed_up_version: version,
            synced_at: None,
        }
    }

    /// Writes `entries` into a shared index at `<data_dir>/local_index.db`, the
    /// way an older build did (WAL mode), and closes it.
    async fn write_shared_index(data_dir: &Path, entries: &[LocalIndexEntry]) {
        let index = SqliteLocalIndex::open(&legacy_index_path(data_dir))
            .await
            .unwrap();
        for e in entries {
            index.upsert_file(e).await.unwrap();
        }
        index.close().await;
    }

    /// SHA-256 of a file, to prove it wasn't changed.
    fn file_hash(path: &Path) -> Vec<u8> {
        Sha256::digest(std::fs::read(path).unwrap()).to_vec()
    }

    /// The config-id lister used when the server must not be asked.
    async fn must_not_list() -> AppResult<Vec<Uuid>> {
        panic!("backup configs must not be listed here")
    }

    /// Account paths use only the account id, under `accounts/`.
    #[test]
    fn account_paths_are_keyed_by_user_id() {
        let base = Path::new("/data");
        let user = Uuid::from_u128(0xabc);
        assert_eq!(
            account_index_path(base, user),
            Path::new("/data/accounts/00000000-0000-0000-0000-000000000abc/local_index.db")
        );
        assert_eq!(legacy_index_path(base), Path::new("/data/local_index.db"));
    }

    /// The single file in `data` whose name starts with [`MIGRATED_INDEX_PREFIX`]
    /// (ignoring `-wal`/`-shm` side files). Panics unless there is exactly one.
    fn migrated_file(data: &Path) -> PathBuf {
        let found: Vec<PathBuf> = std::fs::read_dir(data)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                name.starts_with(MIGRATED_INDEX_PREFIX)
                    && !name.ends_with("-shm")
                    && !name.ends_with("-wal")
            })
            .collect();
        assert_eq!(
            found.len(),
            1,
            "expected one renamed shared index: {found:?}"
        );
        found.into_iter().next().unwrap()
    }

    /// The main upgrade case: one shared index holding rows of two accounts (and a
    /// config the server no longer lists). The first account to sign in gets
    /// exactly its own rows; only after its index is saved is the shared file
    /// renamed to `local_index.db.migrated-<date>`, byte for byte unchanged. A
    /// second run lists and copies nothing.
    #[tokio::test]
    async fn shared_index_is_split_then_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (a1, a2, b1, gone) = (
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
            Uuid::now_v7(),
        );
        write_shared_index(
            data,
            &[
                entry(a1, "/a/one.txt", Some(3)),
                entry(a1, "/a/two.txt", None),
                entry(a2, "/a2/x.txt", Some(1)),
                entry(b1, "/b/one.txt", Some(7)),
                entry(gone, "/old/y.txt", Some(2)),
            ],
        )
        .await;
        let shared_before = file_hash(&legacy_index_path(data));
        let user_a = Uuid::now_v7();

        let (index_a, source_a) =
            open_account_index(data, user_a, || async move { Ok(vec![a1, a2]) })
                .await
                .unwrap();
        assert_eq!(source_a, AccountIndexSource::Created { rows: 3 });

        // Versions came across, so the next backup continues from them.
        let row = index_a
            .get_by_path(a1, "/a/one.txt")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.last_backed_up_version, Some(3));
        assert!(
            index_a.list_all(b1).await.unwrap().is_empty(),
            "no B rows in A"
        );
        assert!(index_a.list_all(gone).await.unwrap().is_empty());
        index_a.close().await;
        let a_rows = dump_rows(&account_index_path(data, user_a)).await;
        assert_eq!(a_rows.len(), 3);

        // The shared file is gone under its old name and kept, unchanged, under
        // the new one, dated today.
        assert!(!legacy_index_path(data).exists());
        let migrated = migrated_file(data);
        let name = migrated.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(
            name,
            format!(
                "{MIGRATED_INDEX_PREFIX}{}",
                Utc::now().date_naive().format("%Y-%m-%d")
            )
        );
        assert_eq!(file_hash(&migrated), shared_before, "renamed, not modified");

        // Second run: the account index exists, nothing is listed or copied.
        let (index_a, again) = open_account_index(data, user_a, must_not_list)
            .await
            .unwrap();
        assert_eq!(again, AccountIndexSource::Existing);
        index_a.close().await;
        assert_eq!(dump_rows(&account_index_path(data, user_a)).await, a_rows);
        assert_eq!(file_hash(&migrated_file(data)), shared_before);
    }

    /// A second account that signs in after the shared index was renamed: it finds
    /// no shared index, so its index is created empty without asking the server
    /// for configs, and the renamed file is neither read into it nor changed.
    /// Its backups then go through the version-conflict recovery (covered by
    /// `empty_index_with_existing_server_versions_uploads_a_new_version` in
    /// `applications::backup::backup_file`).
    #[tokio::test]
    async fn second_account_after_rename_starts_empty() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let (a1, b1) = (Uuid::now_v7(), Uuid::now_v7());
        write_shared_index(
            data,
            &[
                entry(a1, "/a/one.txt", Some(3)),
                entry(b1, "/b/one.txt", Some(7)),
            ],
        )
        .await;
        let (index_a, _) = open_account_index(data, Uuid::now_v7(), || async move { Ok(vec![a1]) })
            .await
            .unwrap();
        index_a.close().await;
        let migrated = migrated_file(data);
        let migrated_before = file_hash(&migrated);

        let user_b = Uuid::now_v7();
        let (index_b, source_b) = open_account_index(data, user_b, must_not_list)
            .await
            .unwrap();
        assert_eq!(source_b, AccountIndexSource::Created { rows: 0 });
        assert!(index_b.list_all(b1).await.unwrap().is_empty());
        index_b.close().await;
        assert!(
            dump_rows(&account_index_path(data, user_b))
                .await
                .is_empty()
        );
        assert_eq!(migrated_file(data), migrated, "no second renamed file");
        assert_eq!(file_hash(&migrated), migrated_before);
    }

    /// A rename never overwrites: if today's name is taken (the shared index was
    /// recreated, for example by an older build, and renamed again the same day),
    /// a numbered name is used and the earlier file is kept as it was.
    #[tokio::test]
    async fn rename_never_overwrites_an_earlier_one() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let earlier = data.join(format!("{MIGRATED_INDEX_PREFIX}2026-12-09"));
        std::fs::write(&earlier, b"earlier").unwrap();
        std::fs::write(legacy_index_path(data), b"current").unwrap();

        let outcome = retire_legacy_index(data, today).await.unwrap();
        let second = data.join(format!("{MIGRATED_INDEX_PREFIX}2026-12-09.2"));
        assert_eq!(outcome, LegacyRetirement::Renamed(second.clone()));
        assert_eq!(std::fs::read(&earlier).unwrap(), b"earlier");
        assert_eq!(std::fs::read(&second).unwrap(), b"current");
        assert!(!legacy_index_path(data).exists());
    }

    /// An empty -wal file and the -shm file move with the shared index; nothing
    /// is left under the old name and nothing is deleted.
    #[tokio::test]
    async fn rename_moves_empty_wal_and_shm_along() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let legacy = legacy_index_path(data);
        std::fs::write(&legacy, b"db").unwrap();
        std::fs::write(with_suffix(&legacy, "-wal"), b"").unwrap();
        std::fs::write(with_suffix(&legacy, "-shm"), b"shm").unwrap();

        let outcome = retire_legacy_index(data, today).await.unwrap();
        let target = data.join(format!("{MIGRATED_INDEX_PREFIX}2026-12-09"));
        assert_eq!(outcome, LegacyRetirement::Renamed(target.clone()));
        assert_eq!(std::fs::read(&target).unwrap(), b"db");
        assert!(with_suffix(&target, "-wal").exists());
        assert_eq!(std::fs::read(with_suffix(&target, "-shm")).unwrap(), b"shm");
        assert_eq!(
            std::fs::read_dir(data).unwrap().count(),
            3,
            "nothing left under the old name, nothing deleted"
        );
    }

    /// A -journal file, or a -wal file with data in it, means the shared index
    /// may be in use or hold rows not yet in the main file: it is left exactly
    /// where it is.
    #[tokio::test]
    async fn rename_is_skipped_while_a_journal_or_non_empty_wal_exists() {
        for suffix in ["-wal", "-journal"] {
            let dir = tempfile::tempdir().unwrap();
            let data = dir.path();
            let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
            std::fs::write(legacy_index_path(data), b"db").unwrap();
            std::fs::write(with_suffix(&legacy_index_path(data), suffix), b"x").unwrap();

            let outcome = retire_legacy_index(data, today).await.unwrap();
            assert_eq!(outcome, LegacyRetirement::Skipped, "{suffix}");
            assert!(legacy_index_path(data).exists(), "{suffix}");
            assert_eq!(std::fs::read_dir(data).unwrap().count(), 2, "{suffix}");
        }
    }

    /// Nothing to rename on a new install.
    #[tokio::test]
    async fn rename_without_shared_index_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let today = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let outcome = retire_legacy_index(dir.path(), today).await.unwrap();
        assert_eq!(outcome, LegacyRetirement::NotPresent);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// An account index from an earlier sign-in (made before the rename existed)
    /// still gets the shared index moved out of the way on the next sign-in.
    #[tokio::test]
    async fn existing_account_index_also_retires_the_shared_index() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let user = Uuid::now_v7();
        let (index, _) = open_account_index(data, user, must_not_list).await.unwrap();
        index.close().await;
        // The shared index appears afterwards (as if left by an older build).
        write_shared_index(data, &[entry(Uuid::now_v7(), "/f.txt", Some(1))]).await;

        let (index, source) = open_account_index(data, user, must_not_list).await.unwrap();
        assert_eq!(source, AccountIndexSource::Existing);
        index.close().await;
        assert!(!legacy_index_path(data).exists());
        migrated_file(data);
    }

    /// After the copy, the account's index is its own: rows deleted from it later
    /// are not brought back from the shared index.
    #[tokio::test]
    async fn copy_runs_only_on_creation() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let config = Uuid::now_v7();
        write_shared_index(data, &[entry(config, "/f.txt", Some(1))]).await;
        let user = Uuid::now_v7();

        let (index, _) = open_account_index(data, user, || async move { Ok(vec![config]) })
            .await
            .unwrap();
        index.clear_all(config).await.unwrap();
        index.close().await;

        let (index, source) = open_account_index(data, user, must_not_list).await.unwrap();
        assert_eq!(source, AccountIndexSource::Existing);
        assert!(index.list_all(config).await.unwrap().is_empty());
        index.close().await;
    }

    /// With no shared index (new install) the account index is created empty and
    /// the server is not asked for configs.
    #[tokio::test]
    async fn no_shared_index_creates_empty_index_without_listing() {
        let dir = tempfile::tempdir().unwrap();
        let user = Uuid::now_v7();
        let (index, source) = open_account_index(dir.path(), user, must_not_list)
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 0 });
        index.close().await;
        assert!(!legacy_index_path(dir.path()).exists());
    }

    /// An empty shared index needs no listing either.
    #[tokio::test]
    async fn empty_shared_index_needs_no_listing() {
        let dir = tempfile::tempdir().unwrap();
        write_shared_index(dir.path(), &[]).await;
        let (index, source) = open_account_index(dir.path(), Uuid::now_v7(), must_not_list)
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 0 });
        index.close().await;
    }

    /// If the account's configs can't be listed while the shared index has rows,
    /// opening fails and no account index is created, so a later attempt copies.
    #[tokio::test]
    async fn listing_failure_creates_nothing_and_retry_copies() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let config = Uuid::now_v7();
        write_shared_index(data, &[entry(config, "/f.txt", Some(4))]).await;
        let user = Uuid::now_v7();

        let failed = open_account_index(data, user, || async {
            Err(AppError::Network {
                message: "offline".into(),
                source: None,
            })
        })
        .await;
        assert!(failed.is_err());
        assert!(!account_index_path(data, user).exists());
        assert!(
            legacy_index_path(data).exists(),
            "a failed copy leaves the shared index where it is"
        );

        let (index, source) = open_account_index(data, user, || async move { Ok(vec![config]) })
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 1 });
        index.close().await;
    }

    /// A temporary file left by a crash half way is discarded and rebuilt, and
    /// never mistaken for a finished index.
    #[tokio::test]
    async fn leftover_temp_file_is_rebuilt() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let config = Uuid::now_v7();
        write_shared_index(data, &[entry(config, "/f.txt", Some(2))]).await;
        let user = Uuid::now_v7();
        let acct = account_dir(data, user);
        std::fs::create_dir_all(&acct).unwrap();
        std::fs::write(acct.join(IMPORT_TEMP_FILE_NAME), b"half written garbage").unwrap();
        std::fs::write(acct.join(format!("{IMPORT_TEMP_FILE_NAME}-journal")), b"x").unwrap();

        let (index, source) = open_account_index(data, user, || async move { Ok(vec![config]) })
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 1 });
        index.close().await;
        assert!(!acct.join(IMPORT_TEMP_FILE_NAME).exists());
        assert!(
            !acct
                .join(format!("{IMPORT_TEMP_FILE_NAME}-journal"))
                .exists()
        );
    }

    /// A shared index that can't be read makes opening fail visibly rather than
    /// starting from an empty index.
    #[tokio::test]
    async fn unreadable_shared_index_fails() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            legacy_index_path(dir.path()),
            b"not a sqlite database at all",
        )
        .unwrap();
        let user = Uuid::now_v7();
        let result = open_account_index(dir.path(), user, || async { Ok(vec![]) }).await;
        assert!(result.is_err());
        assert!(!account_index_path(dir.path(), user).exists());
        assert!(legacy_index_path(dir.path()).exists(), "not renamed");
    }

    /// The shared index may still be open in another app process (for example a
    /// second build), with recent rows only in its WAL file. Those rows are read
    /// and copied too.
    #[tokio::test]
    async fn rows_still_in_shared_wal_are_copied() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let config = Uuid::now_v7();
        // Keep the "other process" connection open: nothing is checkpointed.
        let other = SqliteLocalIndex::open(&legacy_index_path(data))
            .await
            .unwrap();
        other
            .upsert_file(&entry(config, "/wal.txt", Some(9)))
            .await
            .unwrap();
        let (index, source) =
            open_account_index(data, Uuid::now_v7(), || async move { Ok(vec![config]) })
                .await
                .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 1 });
        let row = index
            .get_by_path(config, "/wal.txt")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.last_backed_up_version, Some(9));
        index.close().await;
        // Still open elsewhere (it has a -wal file): left in place.
        assert!(legacy_index_path(data).exists());
        other.close().await;
    }

    /// A data directory with a space in its path (like "Application Support")
    /// works for the read-only attach.
    #[tokio::test]
    async fn data_dir_with_spaces_works() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("Application Support").join("cloud less");
        std::fs::create_dir_all(&data).unwrap();
        let config = Uuid::now_v7();
        write_shared_index(&data, &[entry(config, "/f.txt", Some(1))]).await;
        let (index, source) =
            open_account_index(&data, Uuid::now_v7(), || async move { Ok(vec![config]) })
                .await
                .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 1 });
        index.close().await;
    }

    /// First sign-in on a fresh install: the data dir holds nothing (no shared
    /// index, no `accounts/` dir). Opening must take the create path (build in a
    /// temp file, flush it, rename into place) and return `Created`, leave the
    /// index at its account path with no temp file behind, and a second open must
    /// find it as `Existing`. Regression test for the Windows desktop app, where
    /// this path failed and backups could not start; CI runs it on Windows.
    #[tokio::test]
    async fn first_open_on_fresh_data_dir_creates_then_reuses_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("fresh");
        std::fs::create_dir_all(&data).unwrap();
        let user = Uuid::now_v7();

        let (index, source) = open_account_index(&data, user, must_not_list)
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Created { rows: 0 });
        index.close().await;
        assert!(account_index_path(&data, user).exists());
        assert!(
            !account_dir(&data, user)
                .join(IMPORT_TEMP_FILE_NAME)
                .exists()
        );

        let (index, source) = open_account_index(&data, user, must_not_list)
            .await
            .unwrap();
        assert_eq!(source, AccountIndexSource::Existing);
        index.close().await;
    }

    /// `sync_file` flushes an existing file to disk without changing it. On
    /// Windows, flushing needs a handle opened with write access, so this also
    /// checks the handle `sync_file` opens is usable for that on every platform.
    #[tokio::test]
    async fn sync_file_flushes_an_existing_file_without_changing_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("to-sync.db");
        std::fs::write(&path, b"some index bytes").unwrap();

        sync_file(&path).await.unwrap();

        // Contents untouched (no truncation, nothing appended).
        assert_eq!(std::fs::read(&path).unwrap(), b"some index bytes");
    }

    /// Opens `user`'s index under `data` into the handle (no shared index).
    async fn open_into(handle: &AccountLocalIndex, data: &Path, user: Uuid) {
        let data = data.to_path_buf();
        handle
            .ensure_open_for(user, || async move {
                open_account_index(&data, user, must_not_list)
                    .await
                    .map(|(index, _)| index)
            })
            .await
            .unwrap();
    }

    /// Before sign-in nothing can be read or written.
    #[tokio::test]
    async fn closed_handle_refuses_operations() {
        let handle = AccountLocalIndex::closed();
        let err = handle.list_all(Uuid::now_v7()).await.unwrap_err();
        assert!(err.to_string().contains(INDEX_NOT_OPEN_MESSAGE));
        assert!(handle.bind_to(Uuid::now_v7()).await.is_err());
    }

    /// Switching from A to B: B never sees A's rows, A's rows are still in A's
    /// file afterwards, and switching back gives A its rows again.
    #[tokio::test]
    async fn switching_accounts_swaps_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AccountLocalIndex::closed();
        let (a, b, config_a) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());

        open_into(&handle, dir.path(), a).await;
        assert_eq!(handle.owner().await, Some(a));
        handle
            .upsert_file(&entry(config_a, "/a.txt", Some(1)))
            .await
            .unwrap();

        open_into(&handle, dir.path(), b).await;
        assert_eq!(handle.owner().await, Some(b));
        assert!(handle.list_all(config_a).await.unwrap().is_empty());

        open_into(&handle, dir.path(), a).await;
        assert_eq!(handle.list_all(config_a).await.unwrap().len(), 1);
    }

    /// Opening the account that is already open keeps the same index (no reopen),
    /// so handles bound to it keep working.
    #[tokio::test]
    async fn ensure_open_for_same_account_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AccountLocalIndex::closed();
        let a = Uuid::now_v7();
        open_into(&handle, dir.path(), a).await;
        let bound = handle.bind_to(a).await.unwrap();
        handle
            .ensure_open_for(a, || async { panic!("must not reopen") })
            .await
            .unwrap();
        assert!(bound.list_all(Uuid::now_v7()).await.is_ok());
    }

    /// A handle bound to A (a running backup) stops working when A signs out or
    /// locks, and does not start working again when A, or B, opens an index: it
    /// can never write into another session's index.
    #[tokio::test]
    async fn bound_handle_stops_after_close_and_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AccountLocalIndex::closed();
        let (a, b, config) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
        open_into(&handle, dir.path(), a).await;
        let bound = handle.bind_to(a).await.unwrap();
        assert!(handle.bind_to(b).await.is_err(), "bind checks the owner");

        handle.close().await;
        assert!(bound.list_all(config).await.is_err());
        assert!(handle.list_all(config).await.is_err());

        open_into(&handle, dir.path(), b).await;
        let err = bound
            .upsert_file(&entry(config, "/late.txt", Some(1)))
            .await
            .unwrap_err();
        assert!(err.to_string().contains(INDEX_SESSION_ENDED_MESSAGE));
        assert!(handle.list_all(config).await.unwrap().is_empty());

        open_into(&handle, dir.path(), a).await;
        assert!(bound.list_all(config).await.is_err(), "A's new session too");
    }

    /// A failed open leaves nothing open (the previous account's index is closed
    /// first).
    #[tokio::test]
    async fn failed_open_leaves_nothing_open() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AccountLocalIndex::closed();
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        open_into(&handle, dir.path(), a).await;
        let result = handle
            .ensure_open_for(b, || async {
                Err(AppError::Internal {
                    message: "boom".into(),
                    source: None,
                })
            })
            .await;
        assert!(result.is_err());
        assert_eq!(handle.owner().await, None);
        assert!(handle.list_all(Uuid::now_v7()).await.is_err());
    }

    /// Closing waits for an operation in flight instead of cutting it off.
    #[tokio::test]
    async fn close_waits_for_operations_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let handle = AccountLocalIndex::closed();
        let (a, config) = (Uuid::now_v7(), Uuid::now_v7());
        open_into(&handle, dir.path(), a).await;
        // Hold the read side as an operation would, then start closing.
        let slot = handle.shared.slot.read().await;
        let closer = {
            let handle = handle.clone();
            tokio::spawn(async move { handle.close().await })
        };
        tokio::task::yield_now().await;
        assert!(!closer.is_finished(), "close waits for the reader");
        handle
            .usable(&slot)
            .unwrap()
            .list_all(config)
            .await
            .unwrap();
        drop(slot);
        closer.await.unwrap();
        assert_eq!(handle.owner().await, None);
    }

    /// A fixed handle (tools, tests) always uses its index.
    #[tokio::test]
    async fn fixed_handle_uses_its_index() {
        let handle = AccountLocalIndex::fixed(SqliteLocalIndex::open_in_memory().await.unwrap());
        let config = Uuid::now_v7();
        handle
            .upsert_file(&entry(config, "/f.txt", None))
            .await
            .unwrap();
        assert_eq!(handle.list_all(config).await.unwrap().len(), 1);
        assert_eq!(handle.owner().await, None);
    }
}
