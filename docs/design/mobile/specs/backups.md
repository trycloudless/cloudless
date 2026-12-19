# Backups (screens 22-28)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-backups). Decisions: [README](../README.md).

`UI` = `rust/leptos_ui/src/components`; `BV` = `UI/main_layout/backup_view.rs` (3460 lines); `SV` = `UI/main_layout/settings_view.rs` (5612 lines). The Backups tab merges the desktop Backup view (folder cards and reports) with the folder management that desktop keeps in Settings › Backups (`SV:841`). Reports are a segmented control at the top of the tab, not a tab of their own.

<a id="s22"></a>
## 22. Backup folders list (v1)

[Wireframe](../screens/22-backup-folders.html)

- **Purpose:** this phone's backup folders, with Run Now and Add.
- **Entry:** Backups tab. **Exits:** 23, 24 (row), 25 (Run Now), 26 (segment), 28 (banner), 14 (running row).
- **Layout:**
  1. Segmented control: Folders | Backup reports | Restore reports (desktop tabs "Backups" | "Backup reports" | "Restore reports").
  2. Unreadable folders banner, hidden when empty.
  3. Rows: name, Active/Disabled, "{n} files protected", last backup; "Run Now" / "Running" / disabled with the desktop reason ("Another backup is running", "Config disabled", "Computer replaced — restore only").
  4. "+ Add folder".
- **Commands and types:** `list_all_backup_configs` (`rust/tauri/src/commands.rs:629`) (filtered to this device), `count_protected_files` (`rust/tauri/src/commands.rs:2086`), `start_backup_command` (`rust/tauri/src/commands.rs:2188`) (`StartBackupRequest` (`rust/tauri/src/models.rs:215`)), `list_unreadable_backup_configs` (`rust/tauri/src/commands.rs:649`), `get_capabilities` (`rust/tauri/src/commands.rs:2342`) (`max_backup_configs` in `Capabilities` (`rust/api_types/src/capabilities.rs:15`)).
- **States and copy:** empty "No folders are being protected yet." with "Add Folder to Protect"; loading; load error with Retry; restore-only; folder limit (desktop `LimitNote`, `SV:96`).
- **Touch and platform:** pull to refresh; Run Now at the right edge, 44 pt; tapping the rest of the row opens 24.
- **Reuse:** `BackupsTab` (`BV:690`), `BackupConfigCard` (`BV:1984`) data as list rows.

<a id="s23"></a>
## 23. Add folder (v1)

[Wireframe](../screens/23-add-folder.html)

- **Purpose:** add a folder of this phone.
- **Entry:** 22. **Exits:** 22 (created), 24 for cleanup/exclusions.
- **Layout:**
  1. "Config Name" (defaults to the folder name, proposed).
  2. "Folder to protect" and "Browse".
  3. Android quick chips (Documents, Pictures, Downloads via `resolve_standard_dir` (`rust/tauri/src/commands.rs:2646`)); no Desktop/Home; none on iOS.
  4. "Create Config" at the bottom. The desktop wizard's Cleanup step moves to 24; exclusions keep the default and are edited in 24.
  5. Android all-files explainer before the system "All files access" screen (*proposed copy*).
- **Commands and types:** `pick_directory` (`rust/tauri/src/commands.rs:2618`), `preview_backup_exclusions` (`rust/tauri/src/commands.rs:704`) (`PreviewBackupExclusionsRequest` (`rust/api_types/src/backup_config.rs:215`)), `create_backup_config` (`rust/tauri/src/commands.rs:557`) (`CreateBackupConfigUiRequest` (`rust/api_types/src/backup_config.rs:384`)).
- **States and copy:** permission denied, iOS picker, unusable folder (`content://` or a cloud provider), picker error.
- **Touch and platform:** Android needs `MANAGE_EXTERNAL_STORAGE` (signed APK outside the Play Store policy); there is no command to read the permission state (open questions 4). iOS keeps access with a security-scoped bookmark.
- **Reuse:** wizard steps from `BackupConfigsSection` (`SV:841`).

<a id="s24"></a>
## 24. Folder settings (v1)

[Wireframe](../screens/24-folder-settings.html)

- **Purpose:** rename, exclusions, cleanup and on/off for one folder.
- **Entry:** 22 row. **Exits:** 22.
- **Layout:**
  1. Facts: Name, Source, Storage, Encryption "AES-256-GCM".
  2. Exclusions and Cleanup rows.
  3. "Back up this folder" switch; turning off asks "Disable this backup?" / "Disable backup" with "Scheduled backups of “{name}” will stop until you enable it again. Files already backed up are kept."
  4. Cleanup: "No cleanup", "Delete after {d} days" (1–3650); confirm "Delete local copies after backup?" / "Confirm cleanup".
- **Commands and types:** `rename_backup_config` (`rust/tauri/src/commands.rs:676`) (`RenameBackupConfigRequest` (`rust/api_types/src/backup_config.rs:368`)), `update_cleanup_type` (`rust/tauri/src/commands.rs:690`) (`UpdateCleanupTypeRequest` (`rust/api_types/src/backup_config.rs:396`), `CleanupType` (`rust/api_types/src/backup_config.rs:13`)), `update_backup_exclusions` (`rust/tauri/src/commands.rs:716`), `preview_backup_exclusions` (`rust/tauri/src/commands.rs:704`), `toggle_backup_config` (`rust/tauri/src/commands.rs:662`) (`ToggleBackupConfigRequest` (`rust/api_types/src/backup_config.rs:356`)).
- **States and copy:** rename error "Couldn't rename this backup. {msg}"; each save keeps the old value on error.
- **Touch and platform:** each editable row pushes its own screen; Save in the app bar for rename. Cleanup copy says "from this computer" (open questions 9); whether to offer cleanup on phones at all is open (open questions 11).
- **Reuse:** rename, cleanup and exclusion editors from `BackupConfigsSection` (`SV:841`).

<a id="s25"></a>
## 25. Back up now, foreground (v1)

[Wireframe](../screens/25-back-up-now.html)

- **Purpose:** run one folder's backup while the app is open.
- **Entry:** 22 Run Now; 13 Back up now (all folders). **Exits:** 14 while running; 27 when done.
- **Layout:**
  1. Folder and "Last successful backup".
  2. Keep-the-app-open note (*proposed copy*).
  3. "Keep screen on while backing up" (*proposed*; needs a keep-awake plugin).
  4. "Back up now" pinned.
  5. Resumable: "Continue backup" with the count of finished files.
- **Commands and types:** `get_resumable_job_for_config` (`rust/tauri/src/commands.rs:2306`) (`GetResumableBackupJobRequest` (`rust/api_types/src/backup_job.rs:173`)), `start_backup_command` (`rust/tauri/src/commands.rs:2188`) (`StartBackupRequest` (`rust/tauri/src/models.rs:215`)), `cancel_backup_command` (`rust/tauri/src/commands.rs:2261`). No desktop UI calls `get_resumable_job_for_config` today.
- **States and copy:** another backup running ("Another backup is running"), on mobile data (*proposed*, needs a network-type check), start error / offline.
- **Touch and platform:** iOS gives a short grace period after backgrounding, then suspends; there is no background task in v1. Android may keep running briefly but has no foreground service in v1. Plugins for keep-awake and network type are new dependencies (open questions 12).
- **Reuse:** `QuickBackupButton` (`UI/main_layout/dashboard.rs:1021`) start logic.

<a id="s26"></a>
## 26. Job report list (v1, merged: backup and restore reports)

[Wireframe](../screens/26-reports.html)

- **Purpose:** backup and restore history.
- **Entry:** segmented control on 22. **Exits:** 27.
- **Layout:**
  1. Segmented control.
  2. Status chips All / Completed / With errors / Failed / Running; the desktop "Search this page" box is dropped (proposed).
  3. Report cards: status pill + date, folder, "{n} files", "{b} stored", "{p}% saved".
  4. Paging, 10 per page, desktop wording.
- **Commands and types:** `list_backup_jobs` (`rust/tauri/src/commands.rs:2270`) (`ListBackupJobsRequest` (`rust/api_types/src/backup_job.rs:140`)), `list_restore_jobs` (`rust/tauri/src/commands.rs:2585`) (`ListRestoreJobsRequest` (`rust/api_types/src/restore_job.rs:136`)).
- **States and copy:** empty "No backup jobs found." / "No restore jobs found."; no match; load error "Couldn't load your backup reports. {msg}" with Retry.
- **Touch and platform:** whole card is the target; pull to refresh.
- **Reuse:** `ReportsTab` (`BV:793`), `BackupJobsList` (`BV:847`), `RestoreJobsList` (`BV:2222`) mobile card layout.

<a id="s27"></a>
## 27. Job report detail (v1)

[Wireframe](../screens/27-report-detail.html)

- **Purpose:** what one job did, and which files failed.
- **Entry:** 26, 13 activity, 14/19 outcomes. **Exits:** back.
- **Layout:** 1. Status, folder, time. 2. Run sentence from `UI/main_layout/report_history.rs`. 3. Failed files with reasons, paged.
- **Commands and types:** `get_backup_job_detail` (`rust/tauri/src/commands.rs:2279`) (`GetBackupJobDetailRequest` (`rust/api_types/src/backup_job.rs:152`) → `DecryptedBackupJobDetailResponse` (`rust/api_types/src/backup_job.rs:219`)), `get_restore_job_detail` (`rust/tauri/src/commands.rs:2593`) (`GetRestoreJobDetailRequest` (`rust/api_types/src/restore_job.rs:148`)), `open_restored_file` (`rust/tauri/src/commands.rs:2699`).
- **States and copy:** cancelled ("You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped."), restore report with Open, load error "Couldn't load this report. {msg}".
- **Touch and platform:** long file paths wrap, monospace not used; long-press on a path copies it.
- **Reuse:** `BackupJobDetailView` (`BV:1242`), `RestoreJobDetailView` (`BV:2517`), `ReportErrorNote` (`BV:2802`).

<a id="s28"></a>
## 28. Unreadable folders (v1)

[Wireframe](../screens/28-unreadable-folders.html)

- **Purpose:** list folders encrypted with a different key and let the user turn them off.
- **Entry:** banner on 22. **Exits:** back.
- **Layout:** 1. `UNREADABLE_BACKUP_CONFIG_MESSAGE` (`rust/api_types/src/backup_config.rs:450`) plus " They still count towards your folder limit." 2. Rows with "Turn off" / "Off".
- **Commands and types:** `list_unreadable_backup_configs` (`rust/tauri/src/commands.rs:649`), `toggle_backup_config` (`rust/tauri/src/commands.rs:662`).
- **States and copy:** turn-off error "Couldn't turn off this folder. {msg}"; load error (*proposed copy*; desktop renders nothing on failure).
- **Touch and platform:** row buttons 44 pt.
- **Reuse:** `rust/leptos_ui/src/components/main_layout/unreadable_folders.rs`.
