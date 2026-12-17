# Desktop App Logging

How the desktop app's log file is kept, what one backup prints, and what the timing fields mean.
The settings are in `rust/tauri/src/logging.rs`. The plugin is set up in `rust/tauri/src/lib.rs`.

## Where the log is

The app logs through `tauri-plugin-log` to stdout and to the platform log folder for the app
identifier `com.cloudless.app`. The active file is `CloudLess.log`.

| Platform | Folder |
|---|---|
| macOS | `~/Library/Logs/com.cloudless.app/` |
| Windows | `%LOCALAPPDATA%\com.cloudless.app\logs\` |
| Linux | `$XDG_DATA_HOME/com.cloudless.app/logs/` (usually `~/.local/share/...`) |

### E2E, sanity and dev runs (`CLOUDLESS_DATA_DIR`)

When `CLOUDLESS_DATA_DIR` is set to a non-empty path, the app logs to
`<CLOUDLESS_DATA_DIR>/logs/CloudLess.log` (plus stdout) and does **not** write to the platform
log folder at all. The e2e harness (`e2e/wdio.conf.ts`) always sets the variable to a temp
directory and fails the run if `<temp dir>/logs/CloudLess.log` is missing or empty after the app
starts. The decision is `log_destination_for` in `rust/tauri/src/logging.rs`; it uses the same
override rule as the data directory (`account_state::data_dir_override`), so data and log always
move together. Size and rotation limits are the same in both places.

> **Warning:** a debug or e2e build keeps the production identifier `com.cloudless.app`. Run it
> **without** `CLOUDLESS_DATA_DIR` and it shares the installed app's log file (and its rotation)
> in the platform folder above. Always set the variable for local test runs.

## How many files and how big

- One file grows to at most **5 MB** (`LOG_MAX_FILE_SIZE_BYTES`). The plugin rotates before a
  write would go over that size.
- Rotation keeps the **5 most recent older files** (`RotationStrategy::KeepSome(5)`) plus the
  active file. Older files are named `CloudLess_YYYY-MM-DD_HH-MM-SS.log`. The oldest one is
  deleted when a sixth would be kept.
- At worst that is 5 MB × 6 = 30 MB on disk. A unit test keeps this under 30 MiB.

Before this change the plugin defaults applied (40 KB, `KeepOne`). Each rotation deleted the
whole log, so only the last few minutes of a backup were ever kept.

Levels: everything at DEBUG and above, except `hyper`, `hyper_util`, `reqwest`, `h2` and `sqlx`,
which are kept at WARN. TRACE lines are not written to the file.

## What one backed-up file prints

At **INFO** there is one line per file, written when the file is marked backed up. It has no
file name or path:

```
INFO cloudless_core::applications::backup::backup_job: File backed up job_file_id=0190... version=3 file_size=1048576 chunks=1 uploaded_bytes=524321 deduplicated_chunks=0 elapsed_ms=842 adapter_ms=391 job_file_ms=88 version_ms=120 upload_ms=180 register_ms=60
```

| Field | Meaning |
|---|---|
| `job_file_id` | The backup job file row, to match the line with the job report |
| `version` | The file version this backup wrote (assigned by the server) |
| `file_size` | Plaintext size in bytes |
| `chunks` | Chunks in the version |
| `uploaded_bytes` | Bytes written to storage in this run (encrypted, compressed) |
| `deduplicated_chunks` | Chunks already in storage, so not uploaded again |

If the file fails, there is a **WARN** or **ERROR** line instead. It has `job_file_id`,
`elapsed_ms` and the error, with no path or key: `File backup failed`,
`File backup ended without completing`, or the storage adaptor failure (which also has
`adapter_ms`).

At **DEBUG** each file also adds the `backup_file` span line and `Backing up file`. Building a
Google Drive, OneDrive or Dropbox adaptor (once per job) also adds the token refresh lines.

At **TRACE** (not written to the file by default) there are the per-chunk lines (`Chunk uploaded`,
`Chunk registered`, `Chunk deduplicated (exists in storage)` and others) and `File version created`.
The storage adaptors' per-call spans (local folder, SFTP) are also TRACE now. Before this
change they printed one INFO line per chunk with the storage key.

## What the timing fields mean

All timings are whole milliseconds measured with `std::time::Instant` on the device.

| Field | Covers |
|---|---|
| `elapsed_ms` | The whole file, from the start of its job file step until it is marked backed up |
| `adapter_ms` | Building the storage adaptor. The job builds it once, so this is the build time (with the OAuth token request for Google Drive, OneDrive and Dropbox) on the first file and close to 0 after that |
| `job_file_ms` | Creating the backup job file row on the server |
| `version_ms` | Creating the file version (and a second one if the file moves to a new version) and its status updates |
| `upload_ms` | Checking storage for each chunk and uploading the ones that are missing |
| `register_ms` | Registering chunks with the server and the chunk-list checks |

The rest of `elapsed_ms` is reading, hashing, compressing and encrypting the file, plus the local
index update.

**One storage adaptor per job.** A backup job builds its storage adaptor once, before the first
file, and every file uses it. That means one OAuth token request, one HTTP connection pool and one
lookup of the backup folders per job, not per file. If the build fails at the start, the job tries
again after 2 s and 5 s (cancel stops the wait at once), then fails before any file is started. The
Google Drive, OneDrive and Dropbox adaptors keep the access token until about 60 s before it expires
(`expires_in` from the token response), or until Google, Microsoft or Dropbox answer 401. Then they refresh it
once, behind a lock so parallel requests share one refresh, and retry the request once. A job that
runs longer than the token lives keeps working. After a file fails, the next file builds a fresh
adaptor, so a revoked refresh token still fails the job with the reconnect prompt.

## Command timing lines

These commands log how long they took when they return. The line has only the command name, no
arguments:

`list_backup_configs`, `list_all_backup_configs`, `list_remote_storages`, `list_backed_up_files`,
`list_bin_versions`, `list_backup_jobs`, `get_backup_job_detail`, `get_latest_backup_job`,
`get_dashboard_stats`, `list_all_devices`.

```
DEBUG tauri_lib::logging: Command finished command="list_backup_jobs" elapsed_ms=212
WARN  tauri_lib::logging: Slow command command="get_dashboard_stats" elapsed_ms=1840
```

A command over 1000 ms (`SLOW_COMMAND_THRESHOLD`) logs at WARN. Otherwise it logs at DEBUG.
Tauri 2 has no single hook that sees when an async command finishes, so each of these commands
starts a `CommandTimer` guard. Other commands are not timed. That includes the small settings
commands such as `get_recovery_notice_seen`, `mark_recovery_notice_seen`,
`get_recovery_export_status` and `set_recovery_export_enabled`.

## Personal data

Emails in log lines are masked with `cloudless_core::model::log_redaction::mask_email`
(`r***@example.com`). That covers the login and signup spans, the email verification spans and the
Google sign-in line. Do not add lines with emails, tokens, keys, paths or file names at INFO or
above.
