---
trigger: always_on
---

# architecture.md
## CloudLess – System Architecture

This document describes the **business and technical architecture** of CloudLess.

It explains *why* decisions exist so they are not accidentally reversed.

---

## 1. SYSTEM OVERVIEW

CloudLess is an encrypted backup engine. It provides:
- Client-side encryption (zero-knowledge: server never sees plaintext)
- Chunk-based deduplication (addressed by a keyed hash of the plaintext)
- Per-device file versioning with soft-delete bin
- Multi-device support (desktop, iOS, Android)
- Hybrid storage backends (AWS S3, Google Drive)
- File restoration with integrity verification
- Recovery key and biometric unlock support
- Garbage collection with configurable retention
- Policy management (ToS, privacy policy acceptance)
- Admin website for blog, email templates, and user management

It is explicitly **not** a synchronization system.

---

## 2. HIGH-LEVEL ARCHITECTURE DIAGRAM

```
                          CloudLess Architecture
    ================================================================

    CLIENTS (Tauri + Leptos WASM)
    ┌──────────────────────────────────────────────────────────────┐
    │                                                              │
    │  ┌──────────┐  ┌──────────┐  ┌───────────┐  ┌───────────┐  │
    │  │  macOS   │  │  iOS     │  │  Android  │  │  Website  │  │
    │  │ Desktop  │  │  App     │  │   App     │  │   (SSR)   │  │
    │  └────┬─────┘  └────┬─────┘  └─────┬─────┘  └─────┬─────┘  │
    │       │              │              │              │         │
    │       └──────────┬───┴──────────────┘              │         │
    │                  │                                 │         │
    │    ┌─────────────▼──────────────┐    ┌─────────────▼──────┐  │
    │    │     Tauri Shell            │    │   Leptos SSR       │  │
    │    │  (46 commands, events)     │    │   (Axum server)    │  │
    │    └─────────────┬──────────────┘    └─────────────┬──────┘  │
    │                  │                                 │         │
    │    ┌─────────────▼──────────────┐                  │         │
    │    │     cloudless_core         │                  │         │
    │    │  (ports & adapters)        │                  │         │
    │    │                            │                  │         │
    │    │  ┌────────┐ ┌───────────┐  │                  │         │
    │    │  │Encrypt │ │ Compress  │  │                  │         │
    │    │  │AES-256 │ │  zstd     │  │                  │         │
    │    │  └────────┘ └───────────┘  │                  │         │
    │    │  ┌────────┐ ┌───────────┐  │                  │         │
    │    │  │Chunker │ │ SQLite    │  │                  │         │
    │    │  │ 4 MiB  │ │Local Index│  │                  │         │
    │    │  └────────┘ └───────────┘  │                  │         │
    │    └─────────────┬──────────────┘                  │         │
    └──────────────────┼─────────────────────────────────┼─────────┘
                       │                                 │
         ─ ─ ─ ─ ─ ─ ─│─ ─ ─ NETWORK ─ ─ ─ ─ ─ ─ ─ ─ ─│─ ─ ─ ─
                       │                                 │
    CONTROL PLANE      │              ┌──────────────────┘
    ┌──────────────────▼──────────────▼────────────────────────────┐
    │                                                              │
    │              API Server (Axum + REST + JSON)                 │
    │            JWT auth, ~70 endpoints, stateless                │
    │                                                              │
    │    ┌─────────────────────────────────────────────────────┐   │
    │    │                  PostgreSQL                         │   │
    │    │                                                     │   │
    │    │  users, devices, backup_configs, remote_storages    │   │
    │    │  remote_file_versions, chunks, file_version_chunks  │   │
    │    │  backup_jobs, restore_jobs, gc_runs                 │   │
    │    │  encrypted_deks, policies, security_events          │   │
    │    │  blog_posts, email_templates, refresh_tokens        │   │
    │    │                                                     │   │
    │    └─────────────────────────────────────────────────────┘   │
    └──────────────────────────────────────────────────────────────┘

    DATA PLANE (client uploads directly: never through API server)
    ┌──────────────────────────────────────────────────────────────┐
    │                                                              │
    │   ┌──────────────────┐        ┌──────────────────────────┐  │
    │   │     AWS S3       │        │     Google Drive          │  │
    │   │  (user-owned)    │        │  (user-owned, OAuth2)     │  │
    │   │                  │        │  drive.file scope only    │  │
    │   │  Encrypted       │        │                           │  │
    │   │  chunks only     │        │  Encrypted chunks only    │  │
    │   └──────────────────┘        └──────────────────────────┘  │
    │                                                              │
    └──────────────────────────────────────────────────────────────┘
```

### Key Principles
- **Control Plane** (PostgreSQL): Single source of truth for all metadata
- **Data Plane** (S3/Google Drive): Dumb, untrusted blob storage: encrypted chunks only
- **Clients**: All encryption/decryption happens here: server never sees plaintext
- **Direct upload**: Chunks flow directly from client to storage, never through the API server

---

## 3. CRATE STRUCTURE

```
rust/
├── api_types/        Shared DTOs (request/response types, enums)
├── api_server/       Axum HTTP server (control plane)
│   ├── core/ports/   Repository traits (18 traits)
│   ├── infra/psql/   PostgreSQL implementations
│   ├── core/*/       Application services (per domain)
│   └── web/routes/   HTTP route handlers + JWT middleware
├── core/             Client core library (cloudless_core)
│   ├── ports/        Port traits (storage, API, local index, crypto)
│   │   ├── api/      API port traits (remote service abstractions)
│   │   ├── storage.rs Storage port trait
│   │   └── local_index.rs Local index port trait
│   ├── adapters/     Concrete implementations
│   │   ├── api/      HTTP API adapters (17 port implementations)
│   │   ├── s3_storage_adaptor.rs           S3StorageAdaptor
│   │   ├── google_drive_storage_adaptor.rs GoogleDriveStorageAdaptor
│   │   ├── local_fs_storage_adaptor.rs     LocalFsStorageAdaptor (dev/test)
│   │   ├── sftp_storage_adaptor.rs         SftpStorageAdaptor
│   │   ├── sqlite_local_index.rs           SqliteLocalIndex
│   │   ├── account_local_index.rs          Per-account index file + AccountLocalIndex handle
│   │   ├── aes_gcm_encryptor.rs            AES-256-GCM encryption
│   │   ├── zstd_compressor.rs              Zstd compression
│   │   └── fixed_size_chunker.rs           4 MiB fixed-size chunker
│   ├── applications/ Business logic orchestrators (Env-based DI per domain)
│   │   ├── backup/   Backup pipeline (scan, chunk, compress, encrypt, upload)
│   │   ├── restore/  Restore pipeline (download, decrypt, decompress, verify, write)
│   │   ├── user/     Auth, DEK management, recovery key, password rotation
│   │   ├── gc/       Client-side garbage collection (storage deletion)
│   │   ├── config/   Backup config management
│   │   └── dashboard/ Stats retrieval
│   ├── domain/       Cryptographic primitives (DEK, KEK, HKDF, recovery key)
│   ├── model/        Core data types (Chunk, EncryptedData, ObjectKey, etc.)
│   ├── entities/     Domain entity types (User)
│   ├── services/     Domain services (file_service)
│   └── app_env.rs    Concrete AppEnv wiring all adapters to port traits
├── bindings/         TypeScript bindings for Tauri commands
├── tauri/            Tauri desktop+mobile shell (46 commands, event bridge)
├── tauri-plugin-folder-picker/ Custom Tauri plugin for folder selection
├── leptos_ui/        CSR Leptos UI for Tauri (WASM, phase-based state machine)
├── shared_ui/        Shared presentational components (no CSR/SSR coupling)
├── website/          SSR Leptos website (admin portal, blog, policies)
├── cli/              CLI utility (placeholder)
├── recovery_cli/     cloudless-recover: offline restore with the recovery key
├── scripts/          Build and deployment scripts
└── playground/       Development sandbox
```

---

## 4. DEVICE MODEL

- Each device is an independent namespace
- File identity: `(backup_config_id, blind_index)`: path encrypted, blind index for equality search
- Same path on different devices = different files
- Deduplication is per user and storage, by content hash (cross-device and cross-config within one storage)
- Desktop: device matched by machine UID
- Mobile: device resolved by platform + display name (no stable machine UID)

This avoids false conflicts and unintended merges.

---

## 5. FILE VERSIONING MODEL

- Each file has a linear version history (monotonically increasing integers)
- New versions reference a base version
- Conflicts only occur when base version is stale (same device, same file)
- Soft-delete: versions can be moved to bin, restored from bin
- Bin retention: configurable per-user (default 30 days), enforced by GC

There are no snapshots or DAGs.

---

## 6. ENCRYPTION MODEL

### Key Hierarchy

```
  User Password
       │
       ▼ Argon2id(password, salt)
  ┌─────────┐
  │   KEK   │  Key Encryption Key (256-bit, password-derived)
  └────┬────┘
       │ AES-256-GCM
       ▼
  ┌─────────┐
  │   DEK   │  Data Encryption Key (256-bit, random, stored encrypted on server)
  └────┬────┘
       │ HKDF-SHA256 (domain separation)
       ├──────────────────┬──────────────────┬──────────────────┐
       ▼                  ▼                  ▼                  ▼
  ┌──────────────┐ ┌──────────────┐  ┌──────────────┐   ┌──────────────┐
  │  chunk_key   │ │ chunk_id_key │  │metadata_key  │   │  index_key   │
  │AES-256-GCM   │ │HMAC-SHA256   │  │AES-256-GCM   │   │HMAC-SHA256   │
  │chunk objects │ │chunk ids     │  │file paths    │   │blind indexes │
  └──────────────┘ └──────────────┘  └──────────────┘   └──────────────┘
```

- `chunk_key = HKDF-SHA256(DEK, "cloudless-chunk-v2")`,
  `chunk_id_key = HKDF-SHA256(DEK, "cloudless-chunk-id-v1")`
  (`core/src/domain/chunk_format_v2.rs`).
- Chunks written before format v2 are encrypted with the DEK itself and are still read.
  The `content_key` in `derived_keys.rs` is not used.

### Password-wrapped key settings
- New wraps store the salt as `$argon2id$v=19$m=19456,t=2,p=1$<salt>`; the Argon2id salt
  input is the salt text, as before. A bare salt (written by older versions) uses
  m = 19456 KiB, t = 2, p = 1. Existing rows are not rewritten on unlock.
- The client accepts m 19456 KiB..1 GiB, t 1..10, p 1..4. Anything else, or a form it
  cannot parse, fails with a message asking the user to update the app
  (`core/src/domain/kdf_settings.rs`).

### Unlock Methods
- **Password**: `Argon2id(password, salt, stored settings) -> KEK -> decrypt DEK`
- **Recovery Key**: `HKDF-SHA256(recovery_secret) -> recovery_key -> decrypt DEK`
  - Display format: `CLRK-XXXX-XXXX-...` (Base32 with 2-byte checksum)
- **Biometric**: OS keychain stores raw key -> `decrypt DEK`
  - Backed by Face ID / Touch ID / fingerprint
  - One enrolment per (app identifier, server, user); the owner is bound in as AES-GCM
    associated data and the key is checked against the account's records before caching
    (`rust/tauri/src/biometric.rs`)

### File Path Encryption
- Encrypted with `metadata_key` (AES-256-GCM, random nonce per encryption)
- Blind index computed via `HMAC-SHA256(path, index_key)` for server-side equality search
- Server stores: `encrypted_name`, `nonce`, `blind_index`: never sees plaintext path

### All sensitive keys zeroized on drop (`Zeroizing<T>`)

---

## 7. BACKUP PIPELINE

```
  Local File
       │
       ▼
  ┌──────────────┐
  │  Filesystem   │  Walk source dir, compare mtime/size against SQLite local index
  │    Scan       │  Encrypt new file paths, compute blind indexes
  └──────┬───────┘
         │ candidates (new + modified files)
         ▼
  ┌──────────────┐
  │  Fixed-Size   │  4 MiB chunks (last one shorter), keyed chunk id per chunk
  │   Chunker     │  Reads until each chunk is full; streams via mpsc channel
  └──────┬───────┘
         │ chunks
         ▼
  ┌──────────────┐
  │   Compress    │  zstd (level 4 default, adaptive for mobile)
  └──────┬───────┘
         │ compressed
         ▼
  ┌──────────────┐
  │   Encrypt     │  Format v2: 24-byte header + AES-256-GCM with chunk_key
  │               │  (random nonce in the header; AAD = header || chunk id)
  └──────┬───────┘
         │ encrypted ciphertext
         ▼
  ┌──────────────┐
  │  Dedup Check  │  Check if an object named by the chunk id exists in storage
  │               │  If yes: skip upload (deduplicated)
  │               │  If no: PUT to S3/Google Drive
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │  Register     │  POST chunk metadata to API server
  │  Chunk        │  (chunk id, index, storage_meta; no nonce: it is in the object)
  └──────────────┘
```

### Job Tracking
- Server creates `backup_job` + `backup_job_files` per run
- Resumable: interrupted jobs can be resumed from last incomplete file
- Progress events emitted via Tauri events: `ConfigLoaded -> IndexUpdated -> CandidatesFound -> FileProgress -> Completed`

---

## 8. RESTORE PIPELINE

```
  Selected File Versions
       │
       ▼
  ┌──────────────┐
  │  Integrity    │  For each chunk: verify exists in storage (HEAD request)
  │    Check      │  Abort if any chunk missing
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │  Download     │  GET encrypted ciphertext from S3/Google Drive
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │   Decrypt     │  Row without nonce: format v2 only (header, chunk_key)
  │               │  Row with nonce: v2 if the object starts with "CLv2" and
  │               │  opens, otherwise legacy (DEK, nonce from the row)
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │  Decompress   │  zstd
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │  Verify Hash  │  Chunk id of the plaintext must match the row
  │               │  (keyed hash for v2, SHA-256 for legacy)
  │               │  Abort on mismatch (integrity failure)
  └──────┬───────┘
         │
         ▼
  ┌──────────────┐
  │  Atomic Write │  Reassemble chunks in order
  │               │  Write to temp file -> rename (atomic)
  └──────────────┘
```

Restored files keep their original modified time when the backup recorded it. Every file
version stores the file's modified time at backup (`local_file_updated_at`, server-side
metadata next to the size); a restore to local disk reads it with one `list_all_versions`
call and sets it on the temp file before the rename, for new files, Overwrite and Keep-both
copies alike. Creation and access times are not changed. This is best effort: if the lookup
fails or the filesystem refuses the time, the file is still restored, with the restore time.
Restores to a configured storage and the offline recovery tool do not set it.

---

## 9. CHUNKING & DEDUPLICATION

### Chunk Properties
- Fixed-size: exactly 4 MiB (`BACKUP_CHUNK_SIZE`) except the last chunk of a file. The
  chunker reads until the chunk is full or the file ends, so boundaries are fixed offsets
  and do not depend on how many bytes one read returns. Backups made by older versions
  hold chunks of at most 2 MiB
- Restore never assumes a chunk size: each chunk row records its size and index
- Resuming a version whose registered chunks differ from the ones being produced (another
  chunk size, or the file changed) moves the file to a new version; a version is marked
  complete only when its server chunk list is exactly the produced chunks
- Chunk id: `HMAC-SHA256(chunk_id_key, plaintext)` (before compression/encryption); chunks
  written before format v2 keep their SHA-256 id
- The chunk id names the object in storage (`{user_id}/{hex(chunk id)}`)
- Each chunk independently compressed then encrypted
- Object format v2 header (24 bytes, then ciphertext and 16-byte tag):

  | offset | size | field | value |
  |---:|---:|---|---|
  | 0 | 4 | magic | `CLv2` |
  | 4 | 1 | format | 2 |
  | 5 | 1 | alg | 1 = AES-256-GCM |
  | 6 | 1 | id_scheme | 1 = SHA-256, 2 = HMAC-SHA256 (written today) |
  | 7 | 1 | flags | 0x01 = zstd |
  | 8 | 4 | key_version | u32 big-endian, 1 |
  | 12 | 12 | nonce | random per object |

  Readers refuse any value they do not know, with a message to update the app.

### Compatibility with older app versions
- This version reads chunks and password-wrapped keys written by older versions.
- Older app versions cannot restore data written by this version: they cannot unlock a key
  wrapped in the PHC form, and cannot read format v2 chunks (their rows carry no nonce).
  Every computer on an account must be updated. See `docs/engineering/known_issues.md`.

### Deduplication
- Per user and storage: one chunk row per `(hash, user_id, storage_id)`, shared by every
  device and backup config of the user that writes to that storage
- Id-addressed: same content under the same DEK = same chunk id and object name. Chunks
  written before format v2 have SHA-256 ids, so new backups do not deduplicate against
  them and upload that content again under its keyed id
- One chunk stored once per storage backend (the same content on two storages is stored twice)
- Stale chunks (exist in storage but not in DB) are re-encrypted and re-registered

---

## 10. STORAGE BACKENDS

### Google Drive
- User-owned storage
- OAuth2 with `drive.file` scope only (app can only access files it creates)
- REST API v3 with automatic token refresh on 401
- Client-side prefix filtering (Drive substring matching is insufficient)
- Multipart upload for new files, PATCH for updates

### AWS S3
- User-owned storage (user provides access key + secret + bucket + region)
- AWS SDK v2 with custom TLS (webpki-roots for Android compatibility)
- Avoids EC2 IMDS probing (hangs on mobile)

### Microsoft OneDrive
- User-owned storage
- OAuth2 via Microsoft Graph API v1.0, `Files.ReadWrite.AppFolder` scope only (app can only access its own app folder)
- Automatic token refresh, mirrors the Google Drive adapter's consent model

### Dropbox (preview)
- User-owned storage, `core/src/adapters/dropbox_storage_adaptor.rs` (plain `reqwest`, no SDK)
- Dropbox API v2 with an App folder app (`Apps/<app name>/` is the app's root); scopes
  `account_info.read files.metadata.read files.content.read files.content.write`
- OAuth2 PKCE public client (no secret) with `token_access_type=offline`; the app key comes
  from `DROPBOX_APP_KEY` (runtime env, then build-time `option_env!`), the loopback redirect
  from `DROPBOX_REDIRECT_URI` (default `http://localhost:3000/api/storage/dropbox/callback`,
  fixed port because Dropbox matches redirect URIs exactly). Desktop flow: `tauri/src/dropbox_auth.rs`
- Access token refreshed once on 401; a refused refresh token becomes `AuthTokenExpired`
  (reconnect card). 429 and 503 honour `Retry-After` (capped), 5xx and dropped connections
  are retried with the shared transient policy
- Uploads are single `files/upload` calls (`mode=overwrite`, `content_hash` checked by
  Dropbox); chunk objects stay below the 150 MiB single-call limit. Design notes:
  [`docs/engineering/dropbox-design.md`](../../docs/engineering/dropbox-design.md)
- Tests run against an in-process fake server (`core/src/adapters/fake_dropbox.rs`)

### SFTP
- User-owned storage (user provides host, port, and credentials: password or private key)
- Host key fingerprint verified on connection; no OAuth flow, trust is established directly with the user's server
- Suited for self-hosted or on-premises targets outside the OAuth-based providers

### Common Properties
- Storage never owns metadata: PostgreSQL is truth
- Client uploads directly to storage (never through API server)
- Storage adapter implements `StoragePort` trait: `put`, `get`, `delete`, `list`, `exists`

### Adding a storage type
- A new storage type must be added as a known `RemoteStorageType` variant, and older clients
  tolerate it through `RemoteStorageType::Unknown`: the raw value is kept, the storage list,
  folder list and unlock still load, and the storage shows as "Unsupported storage" with
  "This storage type needs a newer version of CloudLess."
- `Unknown` is read-only: create requests refuse to serialize it, and backup, restore,
  cleanup, reconnect and recovery export stop at `ensure_supported_storage_type` before any
  credentials are decrypted. Folders on such a storage are listed as unreadable and never run,
  scheduled, changed or deleted by that client.
- This only helps clients built with `Unknown`; an older build still fails on a type it
  doesn't know.

### Recovery index (server-free recovery)
- So that files can be restored with only the storage folder and the recovery key, the app
  will write an encrypted recovery index and a recovery-key keyfile next to the chunks in
  `{user_id}/`. It is a derived, write-only copy; PostgreSQL stays the source of truth
- Format, keys and the restore steps: [`docs/recovery-format.md`](../../docs/recovery-format.md).
  The pure encode/decode code is `core/src/domain/recovery_index/`; the writer and the
  recovery tool are not built yet
- Server export: `POST /api/recovery_export/page` `{storage_id, cursor?}` returns the
  devices, configs and exportable versions (with their chunk lists inline) of one storage the
  caller owns; any other storage is a 404. Keyset pages by version id close at 500 versions or
  5000 chunk refs and never split a version (a bigger version gets a page of its own). Devices
  (retired ones too) and configs come on the first page only. Exported: UploadCompleted,
  VerifiedOnRemoteStorage, Restored (`active`) and MovedToBin (`bin`). Versions with
  unreadable `storage_meta` or an incomplete chunk list, and versions stuck `Uploading` for
  over 24 h (first page), are left out and counted in `skipped_versions`, never exported
  with a placeholder. Each page is read in one `REPEATABLE READ, READ ONLY` transaction
  (`core/recovery_export/`, `infra/psql/pg_recovery_export_repo.rs`). Byte fields are
  standard padded base64 through `api_types::base64_bytes`, the same helper the index body
  uses, so the export maps 1:1 onto the body types
- Setting: `users.recovery_export_enabled` (default on), read and changed with
  `POST /api/recovery_export/settings` and `/settings/update`. The server does not gate the
  export on it, nor on plan or capabilities; the app decides whether to write the index

---

## 11. GARBAGE COLLECTION

### Three-Phase Design (client-driven)

**Phase A: Server Collect** (`POST /api/gc/collect`):
1. Find `MovedToBin` versions past retention period (`bin_retention_days`, default 30)
2. Mark expired versions as `Deleted`
3. Remove chunk-version junction entries
4. Identify orphaned chunks (no remaining version references)
5. Record audit trail in `gc_run_versions` and `gc_run_chunks`
6. Return orphaned chunk list to client

**Phase B: Client Delete** (client-side):
1. Group orphaned chunks by storage_id
2. Build storage adapter per storage (S3 or Google Drive)
3. Delete chunks from storage
4. Handle partial failures gracefully

**Phase C: Server Confirm** (`POST /api/gc/confirm_chunk_deletions`):
1. Re-verify chunks still orphaned (race condition protection)
2. Delete chunk rows from database
3. Mark gc_run as completed with stats

### Safety Measures
- Two-phase verification (server re-checks before DB delete)
- Audit trail preserved in `gc_runs`, `gc_run_versions`, `gc_run_chunks`
- Configurable retention per user

---

## 12. MANIFEST DESIGN

- One manifest per file version (ordered list of chunk hashes in `remote_file_version_chunks`)
- Stored only in PostgreSQL (junction table with chunk index ordering)
- Immutable once file version is `VerifiedOnRemoteStorage`
- Manifests define the restore truth

---

## 13. REST API MODEL

- Axum server, REST + JSON, ~70 endpoints
- JWT authentication (access + refresh token pair)
- Stateless: client drives all workflows
- Device-scoped operations
- Designed for mobile reliability (resumable jobs, retry-safe)
- Chunk data never flows through API server

### Route Groups
| Group | Endpoints | Purpose |
|-------|-----------|---------|
| `/auth/*` | 4 | Login, signup, refresh, password reset |
| `/api/backup_config/*` | 5 | Config CRUD, toggle active |
| `/api/backup_job/*` | 8 | Job lifecycle, file tracking, resume |
| `/api/restore_job/*` | 8 | Mirror of backup jobs for restore |
| `/api/remote_file_version/*` | 8 | File versions, bin operations |
| `/api/chunk/*` | 3 | Chunk registration, retrieval |
| `/api/remote_storage/*` | 3 | Storage config management |
| `/api/local_device/*` | 5 | Device registration and lookup |
| `/api/encrypted_dek/*` | 2 | DEK storage (password, biometric, recovery) |
| `/api/gc/*` | 6 | Garbage collection lifecycle |
| `/api/recovery_export/*` | 3 | Recovery index export pages and setting |
| `/api/security_event/*` | 2 | Audit trail |
| `/api/dashboard/*` | 1 | Stats |
| `/api/policy/*` | 12 | Public policy page (no auth); policy acceptance (signed in); policy management and version reads, drafts included (super admin) |
| `/api/account/capabilities` | 1 | What the signed-in account may do (see "Capabilities and limits" below) |
| `/api/blog/*` | 5 | Blog create, update, delete, draft lookup, list all (super admin) |
| `/api/email_template/*` | 5 | Email template CRUD (super admin) |
| `/api/media/upload` | 1 | Blog image upload (super admin) |
| `/api/user/*` | 3 | `me` (signed in); `create`, `list` (super admin) |
| `/blog/*` | 2 | Public blog, published posts only (no auth) |

All `/api/*` routes need a valid access token (`jwt_auth`, 401 otherwise).
Routes marked "super admin" are also wrapped in `require_admin`
(`web/routes/mod.rs`), which calls `core::user::application::require_super_admin`:
the caller's role is read from PostgreSQL on every request and anyone who is not
`SUPER_ADMIN` gets 403.

### Capabilities and limits
The public server knows nothing about plans or prices. What an account may do is a
`Capabilities` value (`api_types::capabilities`): `max_devices`, `max_backup_configs`,
`scheduled_backups`, `min_schedule_interval_secs`, `history_days` and
`replace_cooldown_days`, where `None` means "no limit". It comes from a
`CapabilityProvider` port. `AppEnv` holds it as a plain field,
`capabilities: Arc<dyn CapabilityProvider>`. It is a trait object rather than a type
parameter because the provider is chosen at start-up and a private (hosted) binary
supplies its own implementation; a generic `AppEnv<C>` would force `C` into every
router, handler and middleware signature. The public binary picks one from
`LIMITS_MODE` (`AppServerConfig::capabilities()`):

- `unlimited` (default): no limits for anyone. Self-hosted.
- `fixed`: the same limits for every account from `LIMIT_MAX_DEVICES`,
  `LIMIT_MAX_BACKUP_CONFIGS`, `LIMIT_SCHEDULED_BACKUPS`,
  `LIMIT_MIN_SCHEDULE_INTERVAL_SECS`, `LIMIT_HISTORY_DAYS`,
  `LIMIT_REPLACE_COOLDOWN_DAYS`. Meant for tests and CI. `LIMIT_*` without
  `LIMITS_MODE=fixed`, or an unknown mode, stops the server at start-up.

`GET /api/account/capabilities` returns `{ capabilities, plan }`. `plan` is optional
display data from the provider (label, upgrade URL, manage URL); the public providers
never send it, so the app shows no plan row and no upgrade button.

The desktop app reads it through two Tauri commands. `get_capabilities` returns the
whole answer and, when `scheduled_backups` is off, also stops the scheduler and turns
the saved auto-backup setting off. `get_plan_limits` returns only `Capabilities` and
has no side effect, so screens that just show limits use it (for example the
versions list's "Your plan shows the last 7 days of versions. Older versions are
kept." note, `shared_ui::history_note`, shown only when `history_days` is set and
loaded once per account and app session).

Enforcement:
- Device and folder limits are checked and inserted in one transaction behind a
  per-user advisory lock (`replace_device:{user}`, `backup_config:{user}`), so racing
  requests cannot go over the limit.
- `replace_cooldown_days` limits how often a computer can be replaced.
- `history_days` hides versions older than the cutoff on version-listing endpoints,
  except each file's newest version, which is always kept visible.
- `scheduled_backups` is enforced in the app (the scheduler and the auto-backup
  switch); the server does not see schedules.
- `min_schedule_interval_secs` is enforced in the app: the schedule picker greys out
  shorter intervals, turning on auto-backup with a shorter interval is refused with
  `limit_reached(schedule_interval)`, and at start the scheduler raises a saved
  interval that is too short to the minimum.

A refused request returns HTTP 409 with code `limit_reached` (`ApiError::LimitReached`:
which `LimitKind`, the allowed value, a message and an optional upgrade URL). Messages
never name a plan or price. The app shows the message and an "Upgrade" button only
when the server sent a URL.


### Extension points for a downstream server build
The public `api_server` crate is also a library. A downstream binary (for example a
hosted build) can add its own routes and limits without patching this repo:

- `AppEnv` (not generic): the server environment. All fields are pub; build it with
  a struct literal (as `main.rs` does) and set
  `capabilities: Arc::new(YourProvider { .. })` (type `Arc<dyn CapabilityProvider>`).
  `AppEnv` is `Clone`; the provider is shared through the `Arc`, so it does not
  need to be `Clone` itself.
- `core::ports::capabilities::CapabilityProvider` (`#[async_trait]`, supertraits
  `Send + Sync + 'static`, object safe): `resolve(user_id)` returns the account's
  `Entitlements` (capabilities plus optional plan display data);
  `limit_message(kind, &capabilities)` lets the provider word refusals. Built-in
  adapters (`UnlimitedCapabilities`, `FixedCapabilities`) live in `infra::capabilities`.
- `web::create_router(env: AppEnv, RouterOptions) -> Router` and
  `web::create_router_with_extra_routes(env: AppEnv, RouterOptions, extra: Router) -> Router`: the full
  public router plus `extra`, merged before the CORS and trace layers so extra routes
  get the same CORS and tracing. `web::create_router` is the same with no extras.
- `web::require_auth<S>(router: Router<S>, env: AppEnv) -> Router<S>`: wraps any router in the JWT middleware
  (`middlewares::jwt_auth`); handlers then read `Extension<AuthContext>`.
- `core::CoreError` (implements `IntoResponse`) and `web::WebAppResult<T>`: the
  error type and handler result, so extra routes answer with the same error shape.
- `MIGRATOR`: the public migrations. Run them before your own.

The public repo holds no plan, price or payment code; those belong downstream.

---

## 14. CLIENT APPLICATION (Tauri + Leptos)

### Phase-Based State Machine
```
Auth -> Setup -> PolicyAcceptance -> Main
              (EncryptionPassword -> Device -> RemoteStorage -> BackupConfig)
```

### Main Views
- **Dashboard**: Stats cards, backup/restore summaries, quick actions
- **Files**: File browser (list/folder/bin views), version history, restore modal
- **Backup**: Manual trigger, job history, progress tracking
- **Settings**: System (auto-backup, configs), Infrastructure (storages, devices), Security (password, recovery key, biometric), Data (GC, retention), Preferences

### Event Bridge
Tauri emits real-time events that the Leptos UI listens to:
- `backup-progress` -> `BackupResult` (ConfigLoaded, IndexUpdated, CandidatesFound, FileProgress, Completed, Failed)
- `restore-progress` -> `RestoreResult` (ConfigLoaded, IntegrityCheckPassed, FileProgress, Completed, Failed)
- `scheduler-event` -> `SchedulerEvent` (NextBackupAt, BackupStarted, BackupCompleted, BackupFailed)

### Auto-Backup Scheduler
- Configurable interval, enabled/disabled toggle
- Runs sequentially across all active configs for the device
- Graceful cancellation via `CancellationToken`
- Survives config changes without restart
- Schedule saved per account (`auto-backup.json`, key `settings.<user id>`)

### Local state on the computer
Several accounts can use one computer. Base directory: `CLOUDLESS_DATA_DIR` if set,
otherwise `data_local_dir()/cloudless` (desktop) or the app data dir (mobile).

| State | Scope | Where |
|---|---|---|
| Local file index | per account | `<base>/accounts/<user id>/local_index.db` |
| Auto-backup schedule | per account | `auto-backup.json`, key `settings.<user id>` |
| Biometric enrolment and key | per account, server and app | `biometric.json` + keychain (`tauri/src/biometric.rs`) |
| Recovery key "verified on" date (UI) | per account | localStorage `cloudless_rk_verified_at.<user id>` |
| Keys, device id, restore-only, running jobs, tokens, tray config names | session (memory) | cleared on lock, sign-out and sign-in |
| Leftover-job cleanup done (memory) | per device, per process | `StaleBackupJobCleanup` |
| Start at login, window, theme, date format, logs, mobile `device.json` | per machine | |

Paths use the account id, never the email address.

- The index is opened lazily for the signed-in account (`tauri/src/account_state.rs`)
  when a backup, the scheduler or an index rebuild starts. Lock, sign-out and sign-in
  close it, after operations in flight finish.
- Backups and the scheduler use an env bound to that open index
  (`AppEnv::bound_to_account`): once it is closed or reopened, the bound env's index
  calls fail. Work from one session can therefore never read or write the index of
  the next session's account.
- The first time an account's index is needed, it is created from the shared
  `<base>/local_index.db` of earlier builds: only rows whose backup config id the
  server lists for the account are copied (`open_account_index`). The copy is built in
  a temporary file under an exclusive lock and renamed into place, so it happens once,
  survives a crash part way (the leftover is rebuilt) and fails visibly (backups don't
  start) if the configs can't be listed. The shared file is opened read-only and its
  contents are never changed. Once the account index is in place, the shared file is
  renamed to `local_index.db.migrated-<date>` (never deleted; skipped while it has a
  rollback journal or a non-empty WAL file). An account that signs in after that
  starts with an empty index; its backups recover through the version-conflict
  retry (see "Local index behind the server").
- The auto-backup schedule saved by earlier builds is taken over by the first account
  that reads its schedule.

---

## 15. DEPENDENCY INJECTION (Env Pattern)

All layers use **Env traits** that group port dependencies:

```rust
pub trait BackupEnv {
    type UserApi: UserApiPort;
    type BackupConfigApi: BackupConfigApiPort;
    type LocalIndex: LocalIndexPort;
    type ChunkApi: ChunkApiPort;
    // ... 8 associated types total
    fn user_api(&self) -> &Self::UserApi;
    // ... accessor methods
}

pub async fn start_backup<E: BackupEnv>(env: &E, req: StartBackupRequest) -> Result<()> {
    let config = env.backup_config_api().get_config(req.config_id).await?;
    // ...
}
```

### Env Traits by Domain
| Env Trait | Ports Grouped |
|-----------|--------------|
| `UserEnv` | UserApi, EncryptedDekApi |
| `ConfigEnv` | LocalDeviceApi, RemoteStorageApi, BackupConfigApi |
| `BackupEnv` | UserApi, BackupConfigApi, LocalIndex, LocalDeviceApi, RemoteStorageApi, RemoteFileVersionApi, ChunkApi, BackupJobApi |
| `RestoreEnv` | BackupConfigApi, RemoteStorageApi, RemoteFileVersionApi, ChunkApi, RestoreJobApi |
| `GcEnv` | GcApi, RemoteStorageApi |
| `DashboardEnv` | DashboardApi |
| `WebsiteEnv` | UserApi, BlogApi, EmailTemplateApi, PolicyApi |

---

## 16. MOBILE SUPPORT

### Platform Handling
- **Desktop**: Machine UID for device identification, `dirs` crate for paths
- **iOS/Android**: Tauri plugin store for device ID persistence, `app_data_dir()` for sandbox paths
- **Android-specific**: `rustls_platform_verifier` with JVM context for TLS, bundled Mozilla root certs (avoids EC2 IMDS probe)
- **iOS-specific**: Security-scoped file access restoration after app restart

### Device Resolution (Mobile)
No stable machine UID on mobile. Resolution flow:
1. Check stored device ID in local store
2. If not found: query server by platform + display name
3. Single match -> auto-resolve; Multiple -> picker UI; None -> create new

---

## 17. SECURITY MODEL

- Client-side encryption only (zero-knowledge server)
- DEK stored encrypted on server (3 key types: password, biometric, recovery)
- File paths encrypted in transit and at rest (blind index for server search)
- Per-chunk random nonces (IND-CPA security)
- All sensitive keys `Zeroizing<T>` (zeroed on drop)
- Security events logged: `export_recovery_key`, `change_password`, `recover_with_recovery_key`
- OAuth refresh tokens scoped to minimum permissions
- JWT access + refresh token pair with rotation

---

## 18. CONFLICT HANDLING

Conflicts occur only when:
- Same device, same file, based on stale version

Resolution: reject with HTTP `409`, preserve existing data, allow client retry.

Enforced server-side via a per-`(backup_config_id, name_blind_index)` advisory transaction lock plus a `base_version` compare-and-insert: the server serializes concurrent writers for the same file identity, checks the client's `base_version` against the current max version, and only assigns the next version if they match. File-version creation and chunk registration additionally carry a deterministic idempotency key (derived from the request's own identity, not randomly generated), so a retried request either replays the original stored response or gets a `409` if the payload diverged: never a silent duplicate or a second side effect.

### Local index behind the server

The client takes `base_version` from its local index. The index can be behind the server: it was rebuilt, an older copy was restored, or an upload was interrupted and the file then changed (the version created by the interrupted run exists on the server, the index never recorded it). The server then answers the create request with one of two `409`s: the idempotency key was already used with a different request, or `base_version` does not match the server's latest version.

The `409` body carries a machine-readable `code` (`idempotency_key_reused` or `base_version_mismatch`) and, when the server knows it, the file's `latest_version`. Both fields are optional and left out when absent, and the messages are unchanged (shared constants in `api_types::error`), so older clients and older servers keep working. The client classifies the conflict by `code` when present and by the exact message otherwise (`applications/backup/version_conflict.rs`). On those two conflicts only, the backup:

1. takes the file's latest version from `latest_version` when the server sent it; otherwise reads the folder's versions once per job (`list_all_versions` plus `list_bin_versions`, highest number per file; the result, or the failure to read it, is shared by every file of the job);
2. adopts the server's latest version of the file as `base_version`, even when it is lower than the local one;
3. sends the create request once more with a retry-only idempotency key (`fv-adopt:` prefix, adopted version, size and mtime), so it can't collide with a key an earlier run used.

The server still checks the key and the base on the retry. The adopted number is only the precondition: the file is uploaded in full as a new version, and the local index records that new version only after the upload completes. Nothing is overwritten or removed. Any other `409` (retired device and so on), a plan limit, a second version conflict, or a base mismatch with nothing newer to adopt fails the file with a clear message; the other files of the job continue. Versions in `Deleted` status are listed by no endpoint, so with an older server (no `latest_version` in the `409`) a file whose newest versions were all permanently deleted keeps failing this way. A current server's `latest_version` counts versions in every status.

Cross-device conflicts do not exist by design.

---

## 19. FAILURE MODES & RECOVERY

| Failure | Handling |
|---------|----------|
| Network interruption | Resumable backup/restore jobs |
| App crash mid-backup | Job stays `running`, client resumes from last incomplete file |
| Partial chunk upload | Chunk not registered in DB until upload verified |
| Storage chunk missing | Pre-restore integrity check aborts before any writes |
| Stale S3 chunks | Re-encrypted and re-registered during backup |
| Local index behind the server | Server's latest version adopted once per file, one retry (section 18) |
| Password forgotten | Recovery key unlocks DEK |
| Device lost | New device, same account: all metadata in PostgreSQL |

Detection happens on restore and GC. Recovery is explicit and user-visible.

---

## 20. DESIGN PRIORITIES

```
Correctness > Idempotency > Recoverability > Security > Performance
```

This system trades convenience for correctness.

---

## 21. ONE-SENTENCE SUMMARY

> PostgreSQL defines reality, devices are isolated, content is global, encryption is client-side, and storage is replaceable.
