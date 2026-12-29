# Photos and videos backup on phones: design

Status: proposal, waiting for approval. No photo code is written until Rohit approves this
document. Base: `main` at `f9b32c3`. Phone app facts come from branch `feat/mobile-ui`
(draft PR #86, not merged).

Labels used on statements:

- **[code]**: verified in code. The file is named.
- **[docs]**: from platform documentation (Apple, Android, Google Play, AWS). Not tested by us.
- **[verify]**: assumption or not confirmed. Each one names the test that settles it.

## 1. Summary and goals / non-goals

Phones hold most of a user's photos and videos. CloudLess on phones backs up folders today.
This design adds photos and videos with the least change to the engine.

Decided (by Rohit, not reopened here):

- **Android:** photos are plain files (`DCIM/Camera`, `Pictures`, ...). The current path-based
  engine is used. We add a "Photos & videos" preset, default exclusions and a media scan
  after restore.
- **iOS:** PhotoKit. The Photos library has no file paths. The engine gets a source-provider
  trait in `core` (option B), so it lists entries and opens streams without paths. Desktop
  keeps a filesystem provider with byte-identical behaviour.
- This spec comes first. No photo code before approval.
- Cleanup of originals on the phone (delete after backup) is out of scope (decision Q11/L1).
- v1 phones back up in the foreground ("Keep CloudLess open"). Background backup is
  section 6.

Goals:

1. Back up every photo and video original, byte for byte, with its metadata (EXIF, location,
   HDR gain maps). No conversion.
2. Keep the invariants: device-scoped files, PostgreSQL is truth, read → hash → compress →
   encrypt → upload, dedup by `(hash, user_id, storage_id)`, versions never dropped.
3. Restore so photos show again in Gallery (Android) or Photos (iOS), or as plain files.
4. Desktop behaviour does not change by one byte.

Non-goals (v1):

- Deleting photos from the phone after backup.
- Sync between devices, or a photo viewer / timeline in CloudLess.
- Thumbnails stored on the server or in storage.
- HEIC to JPEG conversion, video transcoding.
- Unattended background backup on iOS (see section 6).

## 1A. Iteration 1: Android only (decided)

Decided by Rohit after review. Numbered 1A so the section numbers used elsewhere stay valid.

In scope:

- Slices A1, A2 and A3 (code), and A4 (the Play All files access declaration, which Rohit
  files in the Play console). See section 9.
- Android uses the existing path-based engine (section 3). No change to `core`, no index
  migration, no `api_types` change, no iOS plugin.

Deferred to a later release (the text stays unchanged and still valid):

- Slices E1–E4, I1–I6, B1 and B2.
- The iOS-only questions Q1, Q2, Q3, Q5, Q8, Q9, Q10 and Q11. Q9 (index migration) and Q10
  (restore into Photos) are needed only when the iOS work starts.

Decided answers for Android:

- **Q4:** videos are in v1, Wi-Fi only by default.
- **Q6:** option (a), All files access plus `ACCESS_MEDIA_LOCATION`. So the new permission in
  A2 is approved.
- **Q7:** foreground only in v1. B1 (Android background) comes later.

iOS in iteration 1:

- No Photos library backup. Backup of folders picked in Files only, as today.
- Where Android shows the "Photos & videos" card, the iOS UI shows a plain note instead. Copy
  proposal: "Backup of your Photos library is not available on iPhone yet; you can back up
  folders from the Files app with Add folder."

Revised estimate for iteration 1: A1 (~3 d) + A2 (~1.5 d) + A3 (~2 d) = **~6.5
engineer-days**. On top of that: A4 filing (~1 d, Rohit) and the Play review time, which we
do not control.

## 2. Current state: how the engine finds and reads files today

### 2.1 Scan: `sync_filesystem_to_index`

File: `rust/core/src/applications/backup/filesystem_scan.rs` [code].

- `ensure_source_root_is_directory` (`tokio::fs::metadata`) fails the run on a missing or
  unreadable root, before the index is touched.
- `WalkDir` walks the tree; `filter_entry` drops excluded entries, so excluded folders are
  never entered. `compile_exclusions` builds a `globset::GlobSet` from presets
  (`preset_globs`, `BackupExclusionPreset` in `rust/api_types/src/backup_config.rs`), custom
  rules and raw `Glob` entries, matched against the path **relative** to the root
  (`normalize_relative_path`).
- Per regular file: `metadata.len()` and `modified()`, then `local_index.get_by_path`. Same
  size and mtime → unchanged. Else `encrypt_file_path` (`rust/core/src/domain/metadata_crypto.rs`)
  encrypts the path and computes the blind index; the row is upserted with `synced_at = None`.
- The index key is the **absolute path**. The blind index, and so the server identity
  `(backup_config_id, name_blind_index)`, is over that absolute path. Relative paths are used
  only for exclusions.
- `remove_missing(config_id, source_directory, &existing_paths)` then deletes unseen rows.

### 2.2 Local index

Files: `rust/core/src/model/local_index.rs`, `rust/core/src/ports/local_index.rs`,
`rust/core/migrations/sqlite/001_initial.sql` [code].

- `LocalIndexEntry { backup_config_id, path, size: i64, mtime, content_hash, encrypted_name,
  encrypted_name_nonce, blind_index, remote_file_id, last_backed_up_version, synced_at }`.
- Table `files`, `PRIMARY KEY (backup_config_id, path)`, `size` and `mtime` NOT NULL.
- `LocalIndexPort` is keyed by `path` (`get_by_path`, `mark_backed_up`) or a path prefix
  (`list_by_prefix`, `remove_missing`).

### 2.3 Candidates and the job

Files: `backup_candidates.rs`, `backup_job.rs`, `backup_file.rs` in
`rust/core/src/applications/backup/` [code].

- `find_backup_candidates` takes `list_by_prefix(config_id, source_directory)` rows with
  `last_backed_up_version` or `synced_at` empty.
- `run_backup` sums `candidate.size` into `total_bytes` for `BackupResult::CandidatesFound`
  (`rust/api_types/src/backup.rs`) before any upload.
- `run_backup_job_with_storage` calls `encrypt_create_job_file_request(job_id,
  &candidate.path, candidate.size, ..)` per file, then `backup_file`.
- `backup_file` builds `PathBuf::from(&candidate.path)`; `upload_version_chunks` calls
  `FixedSizeChunker::new(BACKUP_CHUNK_SIZE).stream_chunks(path)` (4 MiB,
  `rust/core/src/adapters/fixed_size_chunker.rs`), which does `File::open` and the generic
  `chunk_reader<R>`.
- On `VersionUpload::NeedsNewVersion` the file is chunked **again**: one run can read a file
  twice.
- Chunk id = keyed HMAC of the plaintext, so equal bytes dedup (`upload_or_deduplicate_chunk`).

### 2.4 Restore

`rust/core/src/applications/restore/restore_job.rs` [code]: `resolve_file_destination`
writes `OriginalPath` to the decrypted path; other destinations `strip_prefix(source_directory)`
and join the rest to the base. Phone default (`rust/tauri/src/restore_dir.rs`, `feat/mobile-ui`
[code]): `CustomPath` Android `Download/CloudLess`, iOS `Documents/CloudLess`.

### 2.5 Phone folder picker (branch `feat/mobile-ui`)

Plugin `rust/tauri-plugin-folder-picker` [code]:

- Android: `ACTION_OPEN_DOCUMENT_TREE`; `src/tree_path.rs` (`resolve_tree_document`) maps
  `primary:`, `<volume>:` and `raw:` ids to a real path and refuses other providers. Path
  reads need `MANAGE_EXTERNAL_STORAGE` (in the plugin and app `AndroidManifest.xml`);
  `hasAllFilesAccess()` checks `Environment.isExternalStorageManager()`.
- iOS: `UIDocumentPickerViewController` plus a security-scoped bookmark in `UserDefaults`
  (`FolderPickerBookmarks`), resolved in `restoreAccess` at launch.
- Android `minSdk = 28`, `targetSdk = 36` (`tauri/gen/android/app/build.gradle.kts`).

### 2.6 What assumes a path

| Place | Assumption |
|---|---|
| `ensure_source_root_is_directory`, `WalkDir`, `entry.metadata()` | root is a folder; entries have `len()`, `modified()` |
| `CompiledExclusions::is_match` | entries have a relative path |
| `LocalIndexEntry.path`, `encrypt_file_path` | identity is a path string |
| `list_by_prefix`, `remove_missing` | a config's rows share the root as a prefix |
| `run_backup`, `encrypt_create_job_file_request` | size is known before upload |
| `FixedSizeChunker::stream_chunks(PathBuf)` | content opens with `File::open`, re-readable |
| `resolve_file_destination` | restore target is a path under a folder |

Not path-bound, reused unchanged: `chunk_reader<R>`, chunk ids, compression, encryption,
upload, version and job APIs.

## 3. Android design

Engine: unchanged path-based engine. All Android work is a preset, exclusions, permissions,
a restore option and a media scan.

### 3.1 Preset folders

The "Photos & videos" card creates one normal backup config per existing folder
(`max_backup_configs` applies, section 7):

- `<primary>/DCIM` (camera; covers `DCIM/Camera`).
- `<primary>/Pictures` (screenshots on many phones, edits, app exports).
- `<primary>/Movies` (screen recordings on some phones).

`<primary>` is `StorageRoots.primary_root` (`tree_path.rs`) [code]. Missing folders are not
offered. An SD card `DCIM` under `/storage/<volume>/DCIM` is offered [verify on a phone with
an SD card]. Messaging app media (`Android/media/...`) is not in the preset; Add folder covers
it. One config at `<primary>` with include rules is not possible: the engine has only
exclusions.

### 3.2 Default exclusions

Added as `BackupExclusionEntry::Glob` entries, not a new `BackupExclusionPreset` variant:
the enum has no `#[serde(other)]`, so an older app would fail to parse a config with a new
variant [code: `rust/api_types/src/backup_config.rs`]. Globs need no `api_types` change.

- `**/.thumbnails/**` (Gallery thumbnail cache).
- `**/.trashed-*` (MediaStore trash, Android 11+) [docs].
- `**/.pending-*` (files being written, `IS_PENDING`) [docs].
- `**/.cache/**`, `**/cache/**`, `**/*.tmp` (caches; the first and last are already in
  `TemporaryAndCache`).
- `.nomedia` files are kept (tiny, part of the user's layout).

### 3.3 Permissions and Play Store policy

**M1. All files access (`MANAGE_EXTERNAL_STORAGE`)**, as the folder picker uses today [code].

- Play allows it when the core function needs broad file access; backup apps are a permitted
  use [docs]. The app files the Permissions Declaration Form (core feature, why scoped
  storage is not enough, a short video [verify when filing]). Rejection blocks release.
- Reads any file by path, also non-media folders.
- EXIF GPS: Android 10+ redacts location for apps without `ACCESS_MEDIA_LOCATION` [docs];
  whether this applies to path reads under All files access is **[verify]**. T-A-GPS: take
  a geotagged photo, back up, restore elsewhere, `adb pull` both, compare SHA-256 and
  `exiftool -gps:all`. Both models request `ACCESS_MEDIA_LOCATION`, so the answer does not
  change the design.

**M2. `READ_MEDIA_IMAGES` + `READ_MEDIA_VIDEO` (Android 13+; `READ_EXTERNAL_STORAGE` below)
+ `ACCESS_MEDIA_LOCATION`.** No declaration form [docs].

- Android 14+ partial access (`READ_MEDIA_VISUAL_USER_SELECTED`) [docs] is a silent gap we
  must detect ("CloudLess can see only some of your photos").
- Path reads of media go through FUSE [docs; verify on 13/14/15 with T-A-PATH]; non-media
  files are not readable. Unredacted location needs `MediaStore.setRequireOriginal(uri)` on
  a content URI [docs]: possibly a MediaStore reader (option B work, not decided). Restore
  into `DCIM` may need MediaStore inserts [verify].

Recommendation: M1 (Q6). One model for folders and photos, originals by path; the app ships
`MANAGE_EXTERNAL_STORAGE` for folders already, so the form is needed anyway.

**Update 29 Dec 2026 (measured, T-A-GPS settled).** On a Samsung phone with Android 17, path
reads under All files access are not redacted: a geotagged JPEG backed up with
`ACCESS_MEDIA_LOCATION` revoked uploaded 0 bytes (its chunks deduplicated against the earlier
backup, so the bytes read were identical) and restored with an identical SHA-1 and a
byte-identical 47 KB EXIF block, GPS present. The app therefore no longer requests
`ACCESS_MEDIA_LOCATION` and shows no photo-location prompt or notice; the M1 text above and
the warning row in 3.6 are kept as the record of the proposal.

### 3.4 Restore into the right folder and media scan

- Photo configs get "Back to the original folder" (`OriginalPath`, writes `DCIM/Camera/...`).
  `Download/CloudLess` stays the default for other folders [code: `restore_dir.rs`].
- After restored files are written, `MediaScannerConnection.scanFile` [docs] with paths and
  MIME types, so Gallery and Google Photos show them. New command `scan_media_files` on
  `tauri-plugin-cloudless-device`, called by the Tauri restore command, never by `core`.
- Best effort: a failure is logged without paths and shown as "Restored. Some photos may take
  a while to show in Gallery."
- Gallery sorts by `DATE_TAKEN` from EXIF, then file date [docs]. Whether the restore writer
  keeps the backed-up mtime is [verify in the `RestoreWriter` adapter].

### 3.5 Large videos

- 4K video can be several GB. The engine streams 4 MiB chunks with bounded memory [code:
  `chunk_reader`, channel of 16].
- A recording in progress is `.pending-*` and excluded. A file that changes while it is read
  must fail, not store a mix [verify whether `backup_file` checks the read length against
  `candidate.size`; add a test if not].

### 3.6 Settings / Add folder UI

- Backups tab: a "Photos & videos" card above "Add folder". Tap → permission sheet → found
  folders with item counts and sizes → "Back up these folders".
- Each preset folder then is a normal folder row with a camera icon and the label "Camera",
  "Pictures" or "Movies" (path in small text). Add folder still works for any folder.
- If `ACCESS_MEDIA_LOCATION` is refused and T-A-GPS shows redaction: a warning row "Photo
  locations will not be backed up" with a link to app settings.

## 4. iOS design

### 4.1 Plugin

New in-repo plugin `rust/tauri-plugin-photo-library`, same layout as the two existing plugins
(`src/lib.rs`, `src/mobile.rs`, `ios/Sources/PhotoLibraryPlugin.swift`, permissions). iOS
only; elsewhere its commands return "not supported". No new third-party crate expected.

Commands (our names; Apple APIs in brackets) [docs]:

- `authorization_status`, `request_authorization` [`PHPhotoLibrary.authorizationStatus(for:)`,
  `requestAuthorization(for:)` with `.readWrite`].
- `present_limited_picker` [`presentLimitedLibraryPicker(from:)`].
- `list_assets(cursor, limit)` → asset records (5.2).
- `export_resource(local_id, kind, dest, allow_network)`, progress through a Tauri channel
  [`PHAssetResourceManager.writeData(for:toFile:options:completionHandler:)`,
  `PHAssetResourceRequestOptions.isNetworkAccessAllowed`, `progressHandler`].
- `cancel_export` [`PHAssetResourceManager.cancelDataRequest(_:)`].
- `import_asset` for restore [`PHAssetCreationRequest`].
- Later (I6): `changes_since(token)` [`fetchPersistentChanges(since:)`, iOS 16+].

### 4.2 Authorization [docs]

- **Full read-write** backs up the library. **Limited** (iOS 14+): only picked items, and the
  UI says so (Q5). **Add only**: restore into Photos only.
- **Denied / restricted** fails the run like an unreadable folder: "CloudLess can't open
  your photos. Allow access in Settings › Privacy › Photos." with a Settings button.
- New Info.plist strings (`cloudless_tauri_iOS/Info.plist` has `NSFaceIDUsageDescription`
  and file sharing keys today [code]):
  - `NSPhotoLibraryUsageDescription`: "CloudLess reads your photos and videos to back them up
    to your storage. They are encrypted on this iPhone before upload."
  - `NSPhotoLibraryAddUsageDescription`: "CloudLess adds restored photos and videos back to
    your library."
- `PHPhotoLibraryPreventAutomaticLimitedAccessAlert = YES` stops the system re-prompt; we
  show our own banner [verify the key on current iOS].

### 4.3 What to include

- **Included:** the library (`PHAsset.fetchAssets(with:)`, `.typeUserLibrary`) [docs];
  Hidden by default (`includeHiddenAssets = true` [docs], Q3); iCloud Shared Library items,
  which appear in the fetch [verify] (our versions stay if another participant removes one).
- **Views, backed up once per asset:** favourites, albums, screenshots, smart albums. Album
  membership is not kept in v1 (follow-up: an encrypted album manifest).
- **Not included:** Recently Deleted (not exposed to apps [verify]); Shared Albums
  (`.typeCloudShared`, reduced copies owned by others [docs]); `.typeiTunesSynced`
  (originals are on a computer).

### 4.4 Asset resources

`PHAssetResource.assetResources(for:)` returns typed resources [docs]:

| Resource type | Backed up | Note |
|---|---|---|
| `.photo` / `.video` | yes | the original |
| `.fullSizePhoto` / `.fullSizeVideo` | if present | the current edited render |
| `.adjustmentData` | if present | edit recipe |
| `.pairedVideo` / `.fullSizePairedVideo` | yes / if present | Live Photo motion (Q1) |
| `.alternatePhoto` | yes | other half of RAW+JPEG |
| `.adjustmentBasePhoto`, others | not in v1 | [verify] on real data |

- Edited and original: both (Q2). Each resource is one backed-up file; a Live Photo is two.
- Bursts: the library shows picked frames; `includeAllBurstAssets = true` gives all [docs].
  v1: picked frames (Q3).

### 4.5 Stable identity and change detection

- `PHAsset.localIdentifier` is stable on this device [docs]. It changes on a new phone or a
  phone restored from iCloud backup [verify].
- `PHCloudIdentifier` (iOS 15+, `cloudIdentifierMappings(forLocalIdentifiers:)`) is shared
  across the user's devices with iCloud Photos on [docs]. Not used for identity: devices are
  separate worlds. A later hint for "this phone replaced that one" (Q11).
- Change token = `modificationDate` + sorted resource types [docs for `modificationDate`]. It
  may also change on favourite and other non-content edits [verify T-I-MOD]. A false change
  re-exports the file; chunks dedup; one extra version row; no upload, no loss.
- `PHPhotoLibraryChangeObserver` only runs with the app; used to refresh on-screen counts,
  never for backup decisions.
- v1 lists the full library each run (simple, correct). Persistent change tokens (I6) only
  speed it up; an expired or rejected token falls back to a full scan [docs].

### 4.6 iCloud "Optimize iPhone Storage"

The original may be only in iCloud [docs].

- Export with `isNetworkAccessAllowed = true`; the UI shows "Downloading from iCloud" with
  progress. "Wi-Fi only" waits for Wi-Fi [verify the reachability source in
  `tauri-plugin-cloudless-device`].
- On failure: 3 attempts with backoff, then the file fails with "This photo is only in iCloud
  and could not be downloaded." Other files go on; the next run retries (no `synced_at`).
- First run note: "Many originals are in iCloud. CloudLess downloads each one before backup.
  This uses data and takes longer."

### 4.7 Export: staging file, not a streamed read

- PhotoKit offers a stream (`requestData(for:options:dataReceivedHandler:completionHandler:)`)
  or a file (`writeData(for:toFile:options:completionHandler:)`) [docs].
- Chosen: **one staging file per resource** in `Caches/photo-staging/`: `backup_file` may
  read twice (2.3) [code], the size is known before `create_job_file`, and a Swift-to-Rust
  stream would need back-pressure we do not have.
- Deleted when the file ends and wiped at run start; Caches is not in the iCloud device
  backup [docs]. At most one export plus one prefetch (5.5): two resources on disk.
- Free space must exceed `max(2 GiB, 2 × largest size seen)` [assumption]; else the file
  fails with "Not enough space on this iPhone to back up this video."

### 4.8 Formats and metadata

- HEIC, HEVC, ProRAW (DNG), ProRes, HDR gain maps and Live Photo files are stored exactly as
  exported. No conversion. EXIF, location and HDR data stay inside the file.
- Asset data outside the file (favourite, hidden flag, albums, captions, people) is not kept
  in v1. Follow-up.

### 4.9 File naming and the restore path

- Root string: `photos:` (not a path). Key: `photos:/<id16>/<originalFilename>`, `<id16>` =
  first 16 hex chars of SHA-256 of `localIdentifier` [proposal]. Example:
  `photos:/3fa2c1d09b7e4a11/IMG_0001.HEIC`, `.../IMG_0001.MOV` (paired video),
  `.../edited/IMG_0001.HEIC` (edit, named after the original's stem).
- One folder per asset avoids clashes (iOS reuses `IMG_0001` after its counter wraps). Two
  assets with the same key in one listing: the second fails loudly, never merges.
- `OriginalPath` restore is refused for `photos:` configs (there is no original path).

### 4.10 Restore into Photos versus Files

- **Files** (today's phone default [code: `restore_dir.rs`]): the tree goes under
  `Documents/CloudLess/...`, one folder per asset. Works with any authorization.
- **Photos** (new): restore to staging, then one `PHAssetCreationRequest` per asset with
  `addResource(with: .photo, fileURL:options:)` and `.pairedVideo`, so Live Photos come back
  as Live Photos [docs]. Needs add-only access. v1 restores originals; re-applying
  `.adjustmentData` is [verify].
- It always creates **new** assets, never changes existing ones. A second restore makes
  duplicates; the sheet says so. API shape in Q10.

### 4.11 Deleted in Photos

- The asset is gone from the next listing; `remove_missing` drops the index row [code]
  (subject to the shrink rule in 5.3). Server versions stay. History shows "No longer on
  this iPhone", like a deleted desktop file.
- Deleting a photo never deletes a backup.

## 5. Engine design, option B

### 5.1 Data flow

```
                      BackupSourcePort (new, core/ports/backup_source.rs)
                 ┌──────────────────────────┬────────────────────────────┐
                 │ FilesystemSource         │ PhotoLibrarySource         │
                 │ (core/adapters, desktop  │ (core/adapters, iOS)       │
                 │  + Android, = today)     │      │                     │
                 │  WalkDir, File::open     │      ▼ PhotoLibraryPort    │
                 │                          │  (core/ports, impl in tauri│
                 │                          │   → tauri-plugin-photo-    │
                 │                          │   library → PhotoKit)      │
                 └────────────┬─────────────┴──────────────┬─────────────┘
                              │ list(): SourceEntry stream │ open(): SourceReader
                              ▼                            │
  sync_source_to_index  ──►  LocalIndexPort (SQLite)       │
  (was sync_filesystem_         │                          │
   to_index)                    ▼                          │
                       find_backup_candidates              │
                                │                          │
                                ▼                          ▼
                  run_backup_job_with_storage ──► backup_file ──► chunk_reader<R>
                                                          │   (4 MiB, unchanged)
                                                          ▼
                       chunk id (HMAC) → zstd → AES-256-GCM → StoragePort.put
                                                          │
                                                          ▼
                           API server (versions, chunks, jobs) — unchanged
```

### 5.2 Traits

New file `rust/core/src/ports/backup_source.rs`. Names follow the `*Port` rule
(`CLAUDE.md` 14.1). Signatures are the proposal; final names may change in review.

```rust
/// Change detection. SizeMtime: today's filesystem rule. Opaque: compared
/// for equality only (PhotoKit: modificationDate + resource types).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeToken { SizeMtime { size: i64, mtime: DateTime<Utc> }, Opaque(String) }

/// For counts and UI, not identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceEntryKind { File, Photo, Video, LivePhotoVideo, Edit, Hidden }

/// One backup-able item a source lists.
#[derive(Debug, Clone)]
pub struct SourceEntry {
    pub key: String,          // index path + encrypted name; filesystem: absolute path
    pub relative_key: String, // for exclusion matching
    pub size: Option<i64>,    // known before reading? (filesystem: always)
    pub modified_at: DateTime<Utc>,
    pub change_token: ChangeToken,
    pub kind: SourceEntryKind,
}

/// Listing item; an Error is recorded and the scan goes on.
pub enum SourceListItem {
    Entry(SourceEntry),
    Excluded { is_dir: bool },
    Error { display_name: String, error: String },
}

/// Open content of one entry. `size` is exact once opened.
pub struct SourceReader {
    pub reader: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
    pub size: i64,
}

/// A place the engine backs up from: a folder, or the iOS Photos library.
#[async_trait]
pub trait BackupSourcePort: Send + Sync {
    fn root(&self) -> &str; // `source_directory` of the config
    /// Fails on a missing folder or denied Photos access; runs before the index is touched.
    async fn check_readable(&self) -> AppResult<()>;
    fn list(&self, exclusions: Arc<CompiledExclusions>) -> mpsc::Receiver<SourceListItem>;
    /// Opens one entry for reading. May export or download first (PhotoKit).
    /// Calling it again for the same key must give the same bytes or fail.
    async fn open(&self, key: &str, progress: &dyn OpenProgress) -> AppResult<SourceReader>;
    async fn prefetch(&self, _key: &str) -> AppResult<()> { Ok(()) } // prepare next
    async fn release(&self, _key: &str) -> AppResult<()> { Ok(()) } // drop staging
}

/// Progress of the preparing step of `open` (iCloud download, export).
pub trait OpenProgress: Send + Sync {
    fn preparing(&self, done: u64, total: Option<u64>);
}

/// Builds the source of a backup config (folder or Photos).
pub trait BackupSourceFactoryPort: Send + Sync {
    type Source: BackupSourcePort + 'static;
    fn for_config(&self, source_directory: &str) -> AppResult<Self::Source>;
}
```

The phone side, new file `rust/core/src/ports/photo_library.rs`, implemented in the Tauri
crate over the plugin (core never depends on Tauri):

```rust
/// Asset record as the plugin returns it (one per PHAsset).
pub struct PhotoAssetRecord {
    pub local_id: String,
    pub modified_at: DateTime<Utc>,
    pub is_hidden: bool,
    pub resources: Vec<PhotoResourceRecord>,
}
pub struct PhotoResourceRecord {
    pub kind: PhotoResourceKind,          // Photo, Video, FullSizePhoto, PairedVideo, ...
    pub original_filename: String,
}

#[async_trait]
pub trait PhotoLibraryPort: Send + Sync {
    async fn authorization(&self) -> AppResult<PhotoAuthorization>; // Full, Limited, Denied, ...
    /// One page of assets in a stable order; `None` cursor = first page.
    async fn list_assets(&self, cursor: Option<String>, limit: u32)
        -> AppResult<(Vec<PhotoAssetRecord>, Option<String>)>;
    /// Writes one resource to `dest` and returns its size. Fails with
    /// `AppError::Network` when an iCloud download fails.
    async fn export_resource(&self, local_id: &str, kind: PhotoResourceKind,
        dest: &Path, allow_network: bool, progress: &dyn OpenProgress) -> AppResult<i64>;
}
```

Env wiring: `BackupEnv` gains `type SourceFactory: BackupSourceFactoryPort` and
`fn backup_sources(&self) -> &Self::SourceFactory`. Desktop `AppEnv` returns a factory that
always builds `FilesystemSource`. The phone `AppEnv` builds `PhotoLibrarySource` when
`source_directory == "photos:"`, else `FilesystemSource`.

### 5.3 Scan and the local index

- `sync_filesystem_to_index` becomes `sync_source_to_index(env, source, derived_keys,
  options, config_id)` with the same rules: `check_readable` first, per-entry errors
  collected, unchanged = equal change token, `remove_missing(config_id, source.root(), ..)`
  at the end. `sync_filesystem_to_index` stays as a thin wrapper for callers and tests.
- Filesystem tokens are `SizeMtime`, kept in the existing `size` and `mtime` columns:
  identical rows and comparisons.
- Photo rows need an opaque token and a "size not known yet" state. **A SQLite migration is
  needed** (`rust/core/migrations/sqlite/003_source_tokens.sql`): `change_token TEXT NULL`
  (NULL for folder rows) and `size_known INTEGER NOT NULL DEFAULT 1` (photo rows start at 0).
  This is a **device schema change and needs approval** (Q9). No server schema change.
- Fallback without a migration: token in `mtime` (`modificationDate`), last exported size in
  `size`, compare only `mtime` for `photos:` rows. Works, but hides a rule in a column
  meaning. Not recommended.
- Prefix `photos:` for `list_by_prefix` / `remove_missing`. Keys never start with `/`, so
  they cannot overlap a folder config.
- Identity: the key `photos:/<id16>/<originalFilename>` (4.9) goes through
  `encrypt_file_path` like a path; server identity stays `(backup_config_id,
  name_blind_index)` [code].
- **A shrinking listing is not a deletion.** With Limited access, or a listing much smaller
  than the index, `remove_missing` must not run; the run warns instead. Same reason as the
  unreadable-root rule in `ensure_source_root_is_directory` [code]. Threshold [proposal]: skip
  when access is Limited, or when more than 20 % of rows would be removed, and tell the user.

### 5.4 Exclusions

- Exclusions match `relative_key`; for files it is today's relative path.
- Photos have no user rules in v1. The source applies fixed rules (shared albums,
  iTunes-synced, 4.3) in `list`. Hidden is a setting (Q3), not a glob.

### 5.5 `backup_job`: unknown size, progress and totals

- `CandidatesFound` keeps `total_bytes` = sum of known sizes and adds
  `unknown_size_files: usize` with `#[serde(default)]` (`rust/api_types/src/backup.rs`).
- Per file, for every source: `source.open(key)` → real size →
  `encrypt_create_job_file_request(job_id, key, size, ..)` → `backup_file` reads the reader.
  For `FilesystemSource`, `open` is `File::open` and the size is the scanned size, so the
  request is the same as today [verify the size rule when they differ; the golden run pins it].
- UI: "1,240 of 15,300 items" is exact. Bytes: "4.2 GB uploaded of about 51 GB", where the
  total is known sizes + average known size × unknown count [proposal].
- New event `FilePreparing { done, total }` for export and iCloud download.
- Prefetch: while file N uploads, `prefetch(N+1)` exports the next resource; at most one.
  Filesystem `prefetch` does nothing.

### 5.6 Chunking and dedup

- `backup_file` gets a reader from the source instead of a path. A second read after
  `NeedsNewVersion` calls `open` again: the same staging file for photos, `File::open` for
  files, as today.
- `FixedSizeChunker` gets `stream_chunks_from_reader(R)`; `stream_chunks(PathBuf)` becomes
  `File::open` + that function. `chunk_reader<R>` is already generic [code].
- Dedup: chunk id = HMAC of plaintext, fixed 4 MiB chunks [code]. A re-export of the same
  asset dedups fully only if exports are byte-stable [verify T-I-REEXP: export twice,
  compare SHA-256]. If bytes change near the start, the file uploads again: correct, costly.

### 5.7 Resume after an interrupted run

- Today a file is marked backed up only after its version completes; an interrupted file
  stays a candidate and uploaded chunks dedup next time [code: `run_backup_job_with_storage`,
  `backup_chunk`]. Photos keep this. Staging is wiped at run start, so an interrupted export
  is redone.
- iOS suspends the app in the background; calls in flight fail and the next run resumes
  [code: `RUN_KEEP_OPEN_IOS` in `leptos_ui/src/mobile/copy.rs`, `feat/mobile-ui`].

### 5.8 Per-file errors and the report

- iCloud download failed, export failed, out of space: the job file fails with a user
  message and the run goes on. Three out-of-space failures stop the run.
- Asset deleted between list and open: skipped, not failed; the next scan drops the row.
- `ensure_scan_read_something` [code] keeps its meaning: 0 assets with full access is "up to
  date"; denied access is a failure.
- Report: "Photos 12,010 · Videos 830 · Live Photo videos 2,400 · Edits 60" from
  `SourceEntryKind`. Hidden items are inside these counts, never listed by name.

### 5.9 Desktop stays byte-identical, and the proof

`FilesystemSource` is a move of today's code, not a rewrite: same `WalkDir` options,
`filter_entry`, error strings, metadata calls and `remove_missing` call. The 5.3 shrink rule
applies only to `photos:`. `PhotoLibrarySource` is iOS-only, behind flag
`photo_library_source` (E4). Proof:

1. Existing tests in `filesystem_scan.rs`, `backup_candidates.rs`, `backup_job.rs`,
   `backup_file.rs` and restore pass with no edits except imports.
2. **Golden run** (new in E1): a fixed tree (nested and excluded folders, an unreadable file,
   a symlink, 0-byte and 9 MiB files) through scan + backup with fake APIs and storage at a
   fixed DEK. Recorded on `main` before the refactor and compared after: API calls with
   decrypted bodies, chunk ids, object keys, decrypted object plaintexts, every
   `LocalIndexEntry` field except nonces, and `BackupResult` events. Any diff fails.
3. Manual: one desktop backup of a real folder before and after on a test account; compare
   file count, bytes and dedup counts.

### 5.10 Option A versus option B

Option A: mirror the library into a folder in the app container and back it up with today's
engine.

- A needs no engine change; B needs E1–E3.
- A doubles storage on the phone (50 GB library → 50 GB free needed); B needs one or two
  staging files.
- A still needs PhotoKit identity, change detection and iCloud download; the hard part is
  the same, plus a mirror that must be complete: a second place to be wrong.
- B gives one truth on the phone and room for later sources (a MediaStore reader if M2).

Chosen: **B**, as decided. A is the fallback if E1 cannot prove byte identity.

## 6. Background execution

### 6.1 Android [docs]

- `WorkManager` with constraints (unmetered network, battery not low, optional charging).
  Long uploads run as a foreground service: `foregroundServiceType="dataSync"`,
  `FOREGROUND_SERVICE` + `FOREGROUND_SERVICE_DATA_SYNC`, a progress notification with Stop.
- Android 15+ limits `dataSync` to about 6 h per 24 h; the work stops and reschedules. Play
  asks for a foreground service declaration [verify on filing].
- The large part: a worker must start the Rust engine from Kotlin without the WebView, with
  the DEK available [verify on `feat/mobile-ui`].

### 6.2 iOS [docs]

- `BGProcessingTask`: system-chosen time (often night, charging), can stop any time, no
  guaranteed runs; needs `BGTaskSchedulerPermittedIdentifiers` and the `processing` mode.
- `BGAppRefreshTask` (about 30 s): enough to count new photos and post a reminder.
- `beginBackgroundTask`: short grace period; enough to finish the current chunk.
- `BGContinuedProcessingTask` (iOS 26+): a user-started task continues after leaving the app
  with system progress UI [verify limits].
- Background `URLSession` needs files on disk; our chunks are sealed in memory and sent with
  `reqwest`. Not proposed.
- Any locked-phone run needs the DEK while locked: a gated key-handling change [verify the
  Keychain class on `feat/mobile-ui`].

### 6.3 Recommendation

- v1: foreground only, keep-awake (`leptos_ui/src/mobile/keep_awake.rs`, `feat/mobile-ui`
  [code]), resume on next open.
- v1.1: Android WorkManager + `dataSync`, opt-in, Wi-Fi + charging default. iOS: grace
  period and a "New photos to back up" reminder.
- Later: iOS `BGContinuedProcessingTask`, then nightly `BGProcessingTask`, after the
  locked-key decision.

## 7. Plans, limits and cost

### 7.1 Plan limits

`rust/api_types/src/capabilities.rs` on `main` [code]:

- No storage quota (users bring their own storage).
- `max_devices`: the copy says "computer" (`LimitKind::default_message`); a phone counts as
  a device [verify on the server]. Change the copy to "device" (string only).
- `max_backup_configs`: the Android preset makes up to 3 configs, iOS Photos 1. The preset
  screen checks `allows_another_backup_config` and offers fewer folders.
- `scheduled_backups`, `min_schedule_interval_secs` apply to later background runs.

### 7.2 Storage providers

- An object is at most 4 MiB plaintext plus zstd worst case and header (about 4.2 MB)
  [code: `transfer_deadline.rs`]. Fits Google Drive `uploadType=multipart`
  ([code] `google_drive_storage_adaptor.rs`; 5 MB limit [docs]), S3 `PutObject` and SFTP.
- 50 GB ≈ 12,000 objects. S3: ≈ $0.06 of PUTs once, ≈ $1.15 per month Standard [docs: AWS
  pricing us-east-1; verify region].
- Media is already compressed; zstd level 4 saves little [assumption; measure in A1].
  Skipping compression changes the storage format: not proposed.

### 7.3 First backup time

Model [assumption, calibrate in A1 and I3]: `T = B / (U × e) + N_files × c_file +
N_chunks × c_chunk + T_icloud`, with `e` ≈ 0.8 and `c_file` = 5 server calls per file
[code: `run_backup_job_with_storage`, `backup_file`].

Example: 50 GB, 15,000 items, 20 Mbit/s up, 100 ms per call, sequential: transfer ≈ 7 h,
per-file calls ≈ 2.1 h, per-chunk ≈ 0.3 h [verify one call per chunk]; total ≈ 9.5 h. Half
the library in iCloud at 100 Mbit/s down adds ≈ 0.6 h. Overlapping calls with uploads is a
later optimization.

## 8. Privacy and security

- Encryption unchanged (read → hash → compress → encrypt → upload); names encrypted by
  `encrypt_file_path`; the server never sees names, dates or locations [code]. EXIF location
  stays inside the encrypted file; CloudLess never parses it.
- Hidden items are never listed by name or thumbnail. Restore lists show "Hidden item" until
  the user opens "Show hidden items" with Face ID / passcode [proposal]. Setting hidden on
  import is [verify].
- Diagnostics (`build_diagnostics_report`, redacted, consent sheet, upload off [code:
  `leptos_ui/src/mobile/diagnostics.rs`, `feat/mobile-ui`]) and logs never include file or
  original names, `localIdentifier`, `cloudIdentifier`, album names, EXIF, locations,
  per-item dates or staging paths. Allowed: counts by kind, byte totals, error kinds,
  authorization level, OS version. The chunker already logs without paths [code].
- Staging holds plaintext: `Caches/`, file protection at least
  `completeUntilFirstUserAuthentication` [verify default], deleted after each file and at
  run start.
- Permission copy: iOS in 4.2. Android: "CloudLess needs access to all files to back up your
  photos and folders." and "Allow CloudLess to read photo locations, so they are kept in your
  backup."
- Threat model (`.agent/rules/threat-model.md`): no invariant weakened. The new input, the
  plugin's asset list, can cause missed or extra backups (5.3 stops it hiding deletions),
  never a read of other data.

## 9. Phased delivery

> **Iteration 1 (section 1A):** A1, A2, A3 and A4 only. Deferred to a later release: E1–E4,
> I1–I6, B1, B2 (kept below unchanged).

Estimates in engineer-days, one person, tests included. "Device" = a physical phone.
**Gate** = needs Rohit's approval before merge.

- **A1. Android preset** (~3 d). Card, folder discovery, glob exclusions, configs, limit
  check. Accept: three folders back up on a phone; `.thumbnails`, `.trashed-*`, `.pending-*`
  skipped. Tests: host (discovery, exclusions), leptos model, emulator, device; measure zstd
  gain and throughput. Risk: OEM folder names.
- **A2. `ACCESS_MEDIA_LOCATION`** (~1.5 d). Request, warning row, T-A-GPS, T-A-PATH on
  Android 13/14/15. Device. **Gate:** new permission.
- **A3. Restore to original folder + media scan** (~2 d). Accept: restored items show in
  Google Photos and Gallery with the right date. Device.
- **A4. Play All files access declaration** (~1 d + review). **Gate:** store form.
- **E1. `BackupSourcePort` + `FilesystemSource`** (~5 d). Traits, Env factory,
  `sync_source_to_index`, reader chunker, `open` before `create_job_file`. Golden run recorded
  on `main` first. Accept: existing tests unedited, golden run identical. Host only. Risk:
  hidden ordering of events and error strings.
- **E2. Index migration `003_source_tokens.sql`** (~2 d). Accept: a copy of a real desktop
  index keeps every row; folder scans unchanged. **Gate:** schema change.
- **E3. Unknown-size totals, `FilePreparing`** (~2 d). Serde compatibility tests.
- **E4. Flag `photo_library_source`**, off by default (~0.5 d).
- **I1. Plugin skeleton** (~3 d). Authorization, usage strings, limited picker. Simulator;
  device for Limited. **Gate:** plugin permissions, Info.plist keys.
- **I2. Listing and resources** (~4 d). Pages, resource mapping, filters, keys, duplicate-key
  rule. Accept: counts match the Photos app on a library with Live Photos, edits, RAW+JPEG,
  bursts. Host tests for keys; seeded simulator; device.
- **I3. Export, staging, iCloud, `PhotoLibrarySource`** (~6 d). Progress, retries, space
  check, cleanup, prefetch. Accept: an Optimize Storage library backs up fully on Wi-Fi;
  airplane mode mid-run fails only the current file. Runs T-I-REEXP, T-I-MOD. Device with
  iCloud Photos. Risk: throttling, unstable export bytes.
- **I4. iOS Photos card and run UI** (~3 d). Counts by kind, "about" sizes, hidden, Limited
  banner. Simulator + device.
- **I5. Restore into Photos** (~4 d). Live Photo pairing, add-only access, duplicate warning.
  Device. **Gate:** `RestoreDestination` change (Q10).
- **I6. Persistent change tokens, iOS 16+** (~2 d). Full-scan fallback. Device.
- **B1. Android background, v1.1** (~8–12 d, most uncertain). WorkManager, `dataSync`,
  headless engine. **Gate:** permissions, FGS declaration, key access without UI.
- **B2. iOS background, later** (~3 d + spike). Grace period, reminder,
  `BGContinuedProcessingTask` spike. **Gate:** Keychain accessibility.

Order: A1 → A4 (no engine change), E1 → E4 on `main` with the flag off, I1 → I6, then B1,
B2. No new third-party dependency is planned; one that appears stops the slice for approval.

## 10. Open questions for Rohit

> **Iteration 1 (section 1A):** Q4, Q6 (a) and Q7 (a) are decided for Android. Deferred to the
> iOS release: Q1, Q2, Q3, Q5, Q8, Q9, Q10, Q11 (kept below unchanged).

Numbering is new to this document (not the earlier Q11/L1 series). Rec = recommendation.

- **Q1. Live Photos.** (a) photo + paired video, restored as Live Photo; (b) still only.
  Rec (a): motion kept, 2–4 MB more per item [assumption].
- **Q2. Edited vs original.** (a) original + edit + adjustment data; (b) original only;
  (c) edit only. Rec (a): small extra cost; (c) loses originals.
- **Q3. Hidden, Recently Deleted, bursts.** Hidden: (a) include, (b) exclude, (c) setting,
  default include. Recently Deleted: not available to apps [verify]. Bursts: (a) picked
  frames, (b) all. Rec hidden (c), bursts (a); the UI must hide hidden items (section 8).
- **Q4. Videos in v1.** (a) yes, Wi-Fi only by default; (b) later. Rec (a): longer first
  backup, but users expect videos.
- **Q5. Limited Library.** (a) back up the selection with a "CloudLess can see N of your
  photos" banner; (b) refuse. Rec (a): partial backups, always visible.
- **Q6. Android permissions.** (a) M1 All files access + `ACCESS_MEDIA_LOCATION`; (b) M2
  media permissions, maybe a MediaStore reader. Rec (a): Play review risk, no engine change.
- **Q7. v1 background.** (a) foreground only; (b) Android background in v1; (c) both. Rec
  (a), B1 in v1.1: users keep the app open for the first backup (hours).
- **Q8. iOS Photos UI.** (a) own "Photos" card; (b) a row in the folder list. Rec (a):
  counts, permissions and restore choices differ from folders.
- **Q9. Index migration (E2).** (a) add `change_token`, `size_known`; (b) overload
  `mtime`/`size`. Rec (a): one SQLite migration on every device.
- **Q10. Restore into Photos.** (a) new `RestoreDestination` variant, old-client safe;
  (b) phone-only flag on `CustomPath`. Rec (a): an `api_types` change.
- **Q11. New phone, same library.** (a) new device, full re-list, chunks dedup; (b) map via
  `PHCloudIdentifier`. Rec (a) for v1: two devices in history, no storage cost.

## STATUS

- Status: done (document only; no code, Cargo, CI or other docs changed).
- Iteration 1 is Android only (section 1A).
- Commits on branch `docs/photos-backup-spec`: `6abc2c9` adds this document. The follow-up
  commit "docs: scope photos backup iteration 1 to Android" adds section 1A and the banners
  in sections 9 and 10. A file cannot hold its own commit hash, so that hash is in the run
  report.
- Not determined (all marked [verify] above): EXIF GPS redaction for path reads under All
  files access; Play declaration form fields; whether PhotoKit exports are byte-stable;
  whether `modificationDate` changes on favourite; Recently Deleted and Shared Library
  visibility in PhotoKit; iOS 26 `BGContinuedProcessingTask` limits; whether `max_devices`
  counts phones; whether `backup_file` checks read length against the scanned size; staging
  file protection class; the Keychain accessibility class of the DEK on phones.
