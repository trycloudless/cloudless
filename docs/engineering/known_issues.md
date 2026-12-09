# Known Issues

Tracked issues that are acknowledged but not yet fixed.

## Stale S3 Chunk Detection and Re-upload

**File:** `rust/core/src/applications/backup/backup_file.rs`
**Severity:** Low (handled automatically)

When a chunk's SHA-256 hash exists in S3 but not in the DB (e.g. DB was reset while S3
retained old objects), the backup detects this via `CreateChunkResponse.existed_in_db` and
automatically re-encrypts, re-uploads the chunk, then updates the DB row's `storage_meta`
via `update_storage_meta`. This ensures the nonce in the DB always matches the ciphertext
in storage.

Normal dedup (chunk exists in both S3 and DB) skips the upload entirely, preserving
bandwidth savings.

## DEK Rotation and Deduplication

**File:** `rust/core/src/applications/backup/backup_file.rs`
**Severity:** Medium if DEK rotation is ever added. **Unreachable today:** there is no DEK
rotation. Password and recovery-key changes re-wrap the same DEK
(`test_key_rotation_preserves_dek`), and `rotate_dek` has been removed from the
`KeyManager` port so it can't be wired up by accident without this fix.

If the DEK is rotated between backups, deduplicated chunks will be re-encrypted with the new
DEK (since we always encrypt now). However, the DB's `ON CONFLICT DO NOTHING` preserves the
original chunk row, which still references the old DEK's nonce. Restore would use the old
nonce against ciphertext encrypted with the new DEK, causing decryption failure.

**Workaround:** Do not rotate the DEK while deduplicated chunks from the old DEK still exist
in storage. A full re-backup after DEK rotation avoids this issue.

**Proper fix:** Change `ON CONFLICT DO NOTHING` to `ON CONFLICT DO UPDATE SET storage_meta = ...`
so the encryption metadata is always updated to match the latest upload.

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

## Not Yet Covered by E2E Integration Tests

The following scenarios are acknowledged gaps in the end-to-end test suite.

### Google Drive Storage

**Reason:** Requires OAuth browser flow; cannot be automated in a headless test. S3 covers
the storage adapter code path. Google Drive uses the same `StoragePort` trait.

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

- **Two devices, same storage, same chunk, same moment.** The lock is per app process.
  Two devices of one user backing up the same file to the same storage at the same
  moment can still hit the race above. Rare: it needs the same file on two devices
  backed up within the same few seconds. When it happens, both backups report
  success and the affected chunk can't be decrypted; nothing shows it until a
  restore of a file using that chunk fails. Planned fix: store the nonce at the start of
  each uploaded object, so whichever upload survives can be decrypted. Restore keeps
  reading the database nonce for older chunks.
- **Two jobs on the same config at once.** Not tested. The scheduler skips a config
  with a running job, but the manual "Back up now" does not check.

### DEK Rotation During Active Backup

**Reason:** DEK rotation does not exist (see above). Add this test together with the
upsert fix if rotation is ever implemented.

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
