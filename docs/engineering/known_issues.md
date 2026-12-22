# Known Issues

Tracked issues that are acknowledged but not yet fixed.

## Older Apps and New Storage Types

**Files:** `rust/api_types/src/remote_storage.rs`
**Severity:** Medium (needs an app update)

An app built before `RemoteStorageType::Unknown` was added can't parse a storage type it
doesn't know (for example `Dropbox` in builds older than 0.9.0-rc.1). Unlock then fails
with "couldn't load this device's backups" once the account has such a storage. Builds
with `Unknown` load the storage, show it as unsupported and keep working; older builds
need to be updated. The server does not filter storage types by client version.

## Stale S3 Chunk Detection and Re-upload

**File:** `rust/core/src/applications/backup/backup_file.rs`
**Severity:** Low (handled automatically)

When a chunk's object exists in storage but its row is not in the DB (e.g. DB was reset
while S3 retained old objects), the backup detects this via
`CreateChunkResponse.existed_in_db`. It writes the complete chunk object again in format
v2 (nonce in the object header), and only then updates the DB row's `storage_meta` via
`update_storage_meta` (no encryption metadata in the row). The header is what restore
reads, so the stored object and the row always agree.

Normal dedup (chunk exists in both S3 and DB) skips the upload entirely, preserving
bandwidth savings.

A crash after the row is registered but before the object is rewritten leaves the row
pointing at the earlier object. Its name is the keyed chunk id, which depends on the DEK,
so it was written under the same DEK and carries its own nonce: it restores if it is
intact, and restore verification fails loudly if it is not.

## DEK Rotation

**Files:** `rust/core/src/domain/chunk_format_v2.rs`, `rust/core/src/domain/chunk_codec.rs`
**Status:** Not implemented. Password and recovery-key changes re-wrap the same DEK
(`test_key_rotation_preserves_dek`), and `rotate_dek` has been removed from the
`KeyManager` port so it can't be wired up by accident.

Format v2 chunk objects carry a `key_version` field in their header (`1` = the account's
current DEK). Readers refuse any other value with a message asking the user to update the
app. How a rotation would use it:

- Objects written under a new DEK would carry a new `key_version`, so a reader knows which
  DEK opens each object. Older DEKs would have to stay available (wrapped) for as long as
  objects that use them exist; that needs server and schema support that does not exist.
- Chunk ids are keyed by the DEK (`HMAC-SHA256` under a key derived from it), so the same
  plaintext gets a different id under a new DEK. New uploads never reuse an existing row
  made under the old DEK; the cost is that chunks are not deduplicated across DEKs.
- Legacy chunks (written before format v2) keep their nonce in the DB row and are opened
  with the raw DEK they were written with; a rotation must keep that DEK for them.

## Older App Versions Cannot Read Data Written by This Version

**Files:** `rust/core/src/domain/chunk_format_v2.rs`, `rust/core/src/domain/kdf_settings.rs`
**Severity:** Expected; every computer of an account must run this version or later.

This version writes new chunks in format v2 and new password-wrapped keys with the
key-derivation settings in PHC form. App versions before it (up to and including
desktop v0.7.0) cannot read either:

- **Chunks.** A v2 chunk row has no encryption metadata, and an older app refuses it
  ("Chunk N has no encryption metadata — cannot decrypt"). The restore stops before
  anything is written. Files backed up only before the upgrade stay restorable by older
  apps.
- **Wrapped key.** After setting up encryption or changing the encryption password on
  this version, an older app cannot unlock the account ("Password hash error: salt
  invalid: contains invalid character: '$'"). Rows that were never rewritten keep the
  bare-salt form and still unlock everywhere. Unlocking never rewrites a row.

Both failures are loud; neither corrupts data. Behaviour of v0.7.0 on both kinds of data
was checked against the code of the v0.7.0 release. This version reads everything older
versions wrote (see `released_app_compat.rs`).

## Chunks Written Before Format v2 Are Not Deduplicated Against

**File:** `rust/core/src/applications/backup/backup_file.rs`
**Severity:** Low (costs storage, not correctness)

Chunk ids changed from the plaintext SHA-256 to a keyed hash, so a v2 chunk never has the
same id or object name as a legacy chunk with the same content. After the upgrade, a
changed file's unchanged chunks are uploaded again as v2 objects, and a file that is new
to one device is not deduplicated against legacy chunks of other devices. Storage grows by
up to one more copy of the data that is backed up again; GC removes legacy chunks once no
remaining version references them. Files that do not change are not re-uploaded.

## Resumed Upload After Upgrade Moves the File to a New Version

**File:** `rust/core/src/applications/backup/backup_file.rs` (`adopt_registered_slot`,
`upload_version_chunks`)
**Severity:** Low (storage only)

If an older app started a file version and stopped part-way, this version resumes the same
version. For a chunk slot the older app already registered, the server refuses the new v2
chunk id ("chunk_index already registered with a different chunk for this file version").
The backup then reads the version's chunks once:

- If the slot holds the same data (same bytes under the legacy id), it keeps the slot. The
  v2 object uploaded just before the refusal has no row, so GC never sees it; it stays in
  storage until the same chunk is backed up again (same object name).
- If the slot holds other data (older apps wrote chunks of at most 2 MiB, this version
  writes 4 MiB chunks, or the file changed), the backup leaves that version as it is and
  creates the next version with the normal create call, then uploads the whole file into
  it. This happens at most once per file per run. The abandoned version stays in the
  `uploading` state and keeps its chunks referenced, so their storage is not reclaimed.

Before a version is marked complete, its chunk list on the server must be exactly the
chunks this run produced, in order; otherwise the file is not marked backed up.

## Old Desktop Apps Still Fail Every Device's Running Backup Jobs

**File:** `rust/api_server/src/web/routes/backup_job_route.rs` (`/api/backup_job/abandon_stale`)
**Severity:** Medium while desktop apps older than the FIX-1 change are in use

Apps released after FIX-1 close only their own device's leftover 'running' backup jobs,
through `/api/backup_job/abandon_stale_for_device`, once per device per app run. The old
`/api/backup_job/abandon_stale` endpoint is kept unchanged for apps that predate it, and it
still fails every 'running' backup job of the user. So when someone unlocks an old app on
one computer while a backup runs on another, that other backup is marked failed. (Its
uploaded chunks and finished file versions are kept; the job record ends failed.)

**Why it is kept:** an old app has no other way to close its own leftover jobs. A no-op
endpoint would leave them 'running' and the scheduler would skip those folders ("backup
already in progress") until the app is upgraded. Removing it, or making it a no-op, is a
decision for when old apps are gone.

**Also:** a new app talking to a server without the new endpoint (server-v0.3.0) gets a
404, logs a warning and carries on; its leftover jobs stay 'running' until the server is
upgraded. Release the server first.

## Two OS Accounts on One Computer Share a Device

**Severity:** Low

The device id comes from the machine id, so two OS user accounts on one computer signed in
to the same CloudLess account are one device. Starting the app in one account closes that
device's 'running' backup jobs, including one the other account's app is running right now.

---

## Recovery Index Can Lag and Keeps Old Names (REC-3)

**File:** `rust/core/src/applications/recovery_export/application.rs`
**Severity:** Low

The recovery index in storage is written by the desktop app after a backup, GC, a new
recovery key or unlock. It is a snapshot: a backup that finishes while an export runs is
picked up by the next export (one rerun is queued), so the index can lag a backup by one
export. An export that fails leaves the previous index in place (status OutOfDate).

The writer keeps three slots and overwrites the oldest. Encrypted names of files deleted
since (by GC or retention) stay in the two older slots until those are overwritten by later
exports. They are encrypted with the account key, as in the database, but they are not
removed at once. "Remove recovery data" deletes every slot for a storage.

---

## Recovery Settings UI: Per-Computer Status and Notice (REC-6)

**Files:** `rust/leptos_ui/src/components/main_layout/recovery_export_card.rs`, `rust/tauri/src/recovery_notice.rs`
**Severity:** Low

- The status in Settings › Security is what **this computer** recorded. A storage that only
  another computer writes to shows "Not written yet" here even if it is Ready there.
- The "notice seen" flag is kept per account **on each computer**
  (`accounts/<user id>/recovery-notice.json`), not on the server. An existing account sees the
  one-time notice once on every computer it uses after the upgrade. A new account is marked as
  seen only on the computer where it ran the setup wizard.
- "Remove recovery data from storage" with the setting still on: another computer of the same
  account writes the files again at its next backup. "Turn off and remove" turns the account
  setting off first, which stops every computer.
- The card refreshes when the tab opens, after each action and on Refresh. A background export
  (after a backup, a new recovery key or turning the setting on) is not followed live.

---

## Capability Limits: Gaps (BOUND-1)

**Files:** `rust/api_server/src/core/remote_file_version/application.rs`,
`rust/api_server/src/core/backup_config/application.rs`, `rust/tauri/src/commands.rs`
**Severity:** Low (only matters on servers with limits; the public default is unlimited)

The account's limits come from `GET /api/account/capabilities` (see
`docs/architecture.md`, "Capabilities and limits"). Known gaps:

- **History cutoff (`history_days`) is applied to listings only.** Audit of every
  endpoint that reads file versions:
  - `list_all_versions`: cutoff applied.
  - `list_backed_up_files`: cutoff applied (it returned all versions before BOUND-1).
  - `list_bin_versions`: no cutoff. The Bin shows everything a user moved there.
  - Restore by explicit version id (restore job files, chunks for a version): not
    checked against the cutoff. An app that already holds an older version id can
    still restore it. Follow-up if the cutoff must be a hard boundary.
  - Dashboard and GC queries are aggregates or internal and are not filtered.
- **Scheduled backups are enforced in the app only.** The server does not see
  schedules; a modified client can run backups on a timer. Manual backups are allowed
  either way, so this only affects automation.
- **A reactivated computer's folders are not re-checked against `max_backup_configs`.**
  The folder limit is checked only when a folder is created, counting folders of
  computers that are not replaced. When a replaced computer is made current again
  ("Make this my computer again"), its folders count again without a check. With
  unchanged limits this can't exceed the limit, but if the limit was lowered meanwhile
  the account ends up above it: nothing is deleted, and new folders are refused until
  it is back under the limit.

## Dropbox Storage Is a Preview (DBX)

Dropbox (`adapters/dropbox_storage_adaptor.rs`, `tauri/src/dropbox_auth.rs`) is offered as
"Dropbox (preview)". Design notes: `docs/engineering/dropbox-design.md`.

- **No live Dropbox test.** The adaptor is tested only against the in-process fake
  (`adapters/fake_dropbox.rs`). The real sign-in, App folder access, rate limits and
  upload behaviour still need a manual run with a registered app (design doc, section 8).
- **A build needs `DROPBOX_APP_KEY`.** Without it the Connect button fails with a clear
  error. The app must be registered by hand (design doc, section 7).
- **Fixed redirect port.** Dropbox matches redirect URIs exactly, so the sign-in listens
  on `localhost:3000` (`DROPBOX_REDIRECT_URI`). If another program holds port 3000, Connect
  fails until it is freed.
- **Revoked-token detection is by status code.** Dropbox does not document the error body
  for a revoked refresh token, so any 400 or 401 from the token endpoint is treated as
  revoked and shows the Reconnect card. A different 400 (for example a wrong app key)
  shows the same card.
- **Names that differ only in case collide.** Dropbox paths are case-insensitive, so two
  keys such as `A.txt` and `a.txt` in the restored-files layout map to one Dropbox file
  and the later write replaces the earlier (`case_insensitive_paths_collide`). Chunk and
  recovery objects use lowercase hex or fixed names and are not affected.
- **No "open in Dropbox" for restored files.** Opening a restored file in the provider's
  web page is not supported for Dropbox yet.
- **Removing the storage does not revoke the token.** The refresh token is deleted from
  CloudLess but stays valid at Dropbox until the user removes the app under Dropbox
  Settings › Connected apps.

## Not Yet Covered by E2E Integration Tests

The following scenarios are acknowledged gaps in the end-to-end test suite.

### Google Drive Storage

Partly covered. The nightly `e2e_gdrive_restore.rs` (`nightly-google-drive.yml`) backs up
and restores through the real Google Drive adaptor, in a per-run folder of a dedicated test
account, and restores on a new computer. See `docs/engineering/google-drive-nightly-test.md`.

**Still not covered:** the desktop browser sign-in and reauth flow (it needs a person; the
nightly test starts from a stored refresh token), revoked or expired tokens, Drive quota
errors, and backups larger than about 20 MiB on Drive. It runs nightly, not on pull requests.

### Concurrent Backup Jobs

Covered by `e2e_concurrent_backup_jobs_share_storage_then_restore_both`. Two configs on
one device share one storage and hold identical files. They back up at the same time,
then restore at the same time, twice. It creates two backup configs for one user,
which the CI server's fixed limits forbid, so it runs against its own API server started
with `LIMITS_MODE=unlimited` (`CONCURRENT_API_BASE_URL`). CI runs it in
`unit-integration-tests.yml`.

**Concurrent uploads of the same chunk made it unrestorable (fixed for one app).**
Chunks are deduplicated per storage, and each upload is encrypted with a fresh random
nonce. Two jobs uploading the same chunk to the same storage could both find it missing
and both upload it. Storage kept the upload that finished last; the database kept the
nonce of the job that registered first. When those differed, restore failed with
"Encryption failed", although both backups had reported success. In the app this
happens when "Back up now" runs while the scheduler backs up another folder on the
same storage. `backup_file` now holds a per-chunk lock (`chunk_lock.rs`) from the
existence check until the chunk is registered, so the second job waits and then
deduplicates.

Not covered:

- **Two devices, same storage, same chunk, same moment.** The lock is per app process,
  so two devices of one user can both upload the same chunk to the same storage at the
  same moment. For chunks written by this version (format v2) this is harmless: each
  object carries its own nonce in its header and the row stores none, so whichever
  upload storage keeps can be decrypted. The only cost is the duplicate upload. Chunks
  written by older app versions (nonce in the DB row) can still end up unreadable in
  this case, if two older apps upload the same chunk at the same moment.
- **Two jobs on the same config at once.** Not tested. The scheduler skips a config
  with a running job, but the manual "Back up now" does not check.

### DEK Rotation During Active Backup

**Reason:** DEK rotation does not exist (see "DEK Rotation" above). Add this test if
rotation is ever implemented.

### Token Expiry and Auto-Refresh

Covered by `e2e_token_expiry_backup_and_restore_span_refreshes`. It runs against a second
API server started with `JWT_ACCESS_TTL_SECS=5`. Both a backup and a restore span dozens
of token refreshes. A restore after the token expired while the app was idle also
succeeds. CI runs it in `unit-integration-tests.yml`.

**Concurrent refreshes failed a backup (fixed).** Refresh tokens are single-use, because
the server revokes each one when it issues the next. The desktop app shares one token
store between background jobs and UI calls. If a UI call refreshed at the same moment as
a running backup, both sent the same refresh token. The loser got "Your session has
expired. Please sign in again." and the backup failed. This was reproduced by the test
above, with a dashboard-like poller running during the backup. In production it can
happen only in the last 60 s of each 30-minute token. `HttpApi` now lets only one refresh
run at a time. A request that waited reuses the new token instead of sending the revoked
one.

Not covered:

- **The 401 retry path end to end.** The server accepts tokens for 60 s past expiry (the
  `jsonwebtoken` default leeway), and the client refreshes any token within 60 s of
  expiry. A token therefore never actually expires in the E2E test. The 401 path is
  covered by `http_api_with_auth.rs` unit tests against a fake server.
- **Server-side refresh race.** `auth::refresh` reads the refresh token and revokes it in
  two separate queries, not one atomic step. Two refreshes arriving at the same instant
  with the same token could, rarely, both succeed and leave two valid refresh tokens. The
  client fix stops our own app from doing this. Making it atomic would need an
  `UPDATE ... WHERE revoked = false RETURNING` query.
  `auth::logout` (sign-out) uses the same two-step read and revoke. If a refresh with
  the same token runs at the same instant as sign-out, the refresh can still issue a new
  token pair; the signing-out app has already dropped its tokens and never receives it.
- **Sign-out against servers up to v0.3.1.** Those servers have no `/auth/logout` route.
  The app still signs out locally and clears its keys, but the refresh token stays valid
  on the server until it expires (30 days), as before. The app logs a warning.
- **Website sign-out does not revoke yet.** The website's `POST /logout` handler
  (`website/src/pages/login_page.rs`) only removes its cookies. It should also send the
  `mvs_refresh` cookie's token to `/auth/logout`, best effort, like the desktop app.
- **Older apps still save the encryption key with a replacing store.** First-time
  setup and a first recovery key now use `POST /api/encrypted_dek/create`, which the
  server refuses atomically when a key already exists. Apps released before this
  change only know `POST /api/encrypted_dek/store`, which replaces: they check first,
  then store, so two computers setting up at the same moment could still overwrite
  each other's key. The new app against a server up to v0.3.1 (no create route) falls
  back to the same check-then-store, so it is never less safe than before. Password
  change and recovery key Replace keep using `/store` by design.

### Network Failure Recovery

Covered by `e2e_network_drop_backup_rerun_and_restore_resume`. The test cuts the
client-to-API connection with an in-process TCP proxy, once mid-backup and once
mid-restore. Both fail loudly and leave no partial or temp files. A backup recovers
when it is re-run. An interrupted restore is resumed from its stored job record.

Fixed (December 2026):

- **Restore jobs stayed `running` after a drop (fixed).** The client cannot reach the
  server to mark a job failed while the network is down. The job is now marked
  `interrupted` the next time the app starts. Tauri's `check_interrupted_restore`
  calls `abandon_stale_jobs` once per process, scoped to this device; the new
  `restore_jobs.device_id` column provides that scope. The migration is
  `20261203000000_restore_job_interrupted_and_device.sql`.
- **No automatic restore resumption (fixed).** Every job file is registered as
  `pending` before any file is restored. Recording `completed` or `skipped` on the
  server is now fatal if it fails. This means the server always knows which files are
  left. On start, the dashboard and the files view show a banner for an interrupted
  restore, with Resume and Discard buttons. Resume (`resume_restore`) claims the job
  atomically with `interrupted` → `running`, so it cannot be resumed twice. It then
  restores only the pending files, to the original destination and with the original
  overwrite mode. Discard marks the job `failed`.
- **Restore-job file writes did not check ownership (fixed).** `create_job_file`,
  `complete_job_file` and `complete_job` now require the job to belong to the calling
  user, and return Not Found otherwise.
- **KeepBoth could duplicate one file on resume (fixed).** A file written just before
  the drop, whose `completed` record never reached the server, was restored again
  under a suffixed name. On a KeepBoth resume the restore now checks the desired name
  and the suffixed names the first run could have used
  (`restore/already_restored.rs`); a file whose size and chunk hashes all match is
  recorded as skipped. The check only reads.

Remaining gaps:

- **No drop inside a chunk transfer.** Storage in this test is the local filesystem;
  a drop mid-chunk against S3/SFTP is covered only by the restore-writer unit tests
  (a failed or truncated stream never replaces the destination).

### Local Restore With "Skip If Exists" Overwrote Files (fixed)

Local restores ignored `SkipIfExists` and overwrote existing files; only restores to
remote storage skipped. Fixed in `restore_job.rs` (`skip_existing_local_file`): the
file is skipped, marked `skipped` on the server, and reported as `FileSkipped`.

### Very Large Files on Remote Storage

Covered for local-filesystem storage by the nightly
`e2e_large_file_backup_restore_streams_within_memory_budget` (1 GiB, peak-RSS check).
Restore streams each verified chunk to `<dest>.cloudless.tmp` through the
`RestoreFileWriter` port, so memory stays at a few chunks regardless of file size.

Not covered: a 1 GiB run against S3 or Google Drive (cost and time), and restoring
*to configured remote storage* (`restore_file_to_configured_storage`), which still
buffers the whole file because `StoragePort::put` takes a `Vec<u8>`.

### Cloud-Drive Rate Limits

Google Drive and OneDrive 429/5xx responses and dropped connections are now retried with
exponential backoff and full jitter (`adapters/transient_retry.rs`, up to 6 attempts,
~15 s worst case) before a file is failed. `Retry-After` headers are not read yet.

### Slow or Stalled Cloud-Drive Transfers

Google Drive and OneDrive chunk uploads and downloads have a deadline of 60 s plus the
payload at 32 KiB/s (about 3 minutes for a full 4 MiB chunk object,
`adapters/transfer_deadline.rs`); metadata calls keep the 60-second timeout. SFTP times
out per SFTP request (at most one 256 KiB packet) and S3 uses the SDK's stalled-stream
check (fails only below 1 byte/s after a 5 s grace period), so neither has a limit that
depends on chunk size.

- **A stalled connection is detected late.** The deadline covers the whole request, so a
  connection that stops sending data entirely is only abandoned when the deadline passes.
  With up to 6 attempts per object, a dead link can hold one chunk for about 25 minutes
  on Google Drive (file search plus transfer per attempt) and about 19 minutes on
  OneDrive before the file is failed. Before this change it was about 12 and 6 minutes.
- **Cancelling a backup does not stop the chunk upload already in flight.** The job ends
  at once (the file is marked failed and the job cancelled), but the background task for
  that file finishes its current upload, including retries, and registers that chunk
  before it notices the cancel. The version is never marked complete. Cancelling a
  restore drops the download in flight immediately.

