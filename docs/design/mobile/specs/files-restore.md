# Files and restore (screens 15-21)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-files). Decisions: [README](../README.md).

`UI` = `rust/leptos_ui/src/components`; `FV` = `UI/main_layout/files_view.rs` (3326 lines). The Files tab lists the backup folders of **every** device on the account, so a new phone can restore a laptop's files. Folders are never merged across devices; each row is one `(device, backup config)`.

<a id="s15"></a>
## 15. Folder list (v1)

[Wireframe](../screens/15-folder-list.html)

- **Purpose:** choose which backup folder to browse.
- **Entry:** Files tab. **Exits:** 16; 19 (restore banner); 20.
- **Layout:**
  1. Search field ("Search files...", `FV:1567`); searching asks for a folder first, then opens 16 with search focused.
  2. Folder rows: name, device, short source path; this device first with a "This device" chip.
  3. Device note (*proposed copy*).
  4. Restore progress banner, desktop wording "Restore: {phase} — {n} / {total} files" (`FV:469`); tap opens 19.
- **Commands and types:** `list_all_backup_configs` (`rust/tauri/src/commands.rs:629`), `list_all_devices` (`rust/tauri/src/commands.rs:745`) (`ListAllDevicesResponse` (`rust/api_types/src/local_device.rs:107`)), `get_retention_settings` (`rust/tauri/src/commands.rs:3667`) (`GetRetentionSettingsResponse` (`rust/api_types/src/gc.rs:119`)).
- **States and copy:** loading skeleton (`LoadingSkeleton`, `FV:1238`), empty ("No backups yet" style empty state with "Add folder" going to 23 on this device, *proposed copy*), load error with Retry, restore running.
- **Touch and platform:** pull to refresh; rows 56 pt; large title collapses on scroll.
- **Reuse:** `ConfigGrid` (`FV:1124`) data, rendered as a list.

<a id="s16"></a>
## 16. Folder tree and search (v1, changed: drill-down instead of indented tree)

[Wireframe](../screens/16-folder-tree-search.html)

- **Purpose:** browse one backup folder, pick files or folders to restore.
- **Entry:** 15. **Exits:** 17, 18, 21 (overflow menu "Bin").
- **Layout:**
  1. Breadcrumb; tap a part to go up; app-bar back goes one level up.
  2. Search and type chips (desktop: All, Documents, Images, Videos, Audio, Archives), horizontal scroll. "System files" toggle (`FV:1620`) moves to the overflow menu.
  3. Rows: folders first, then files with size, version count, date.
  4. Selection mode from long-press: 44 pt checkbox areas, "Select all" in the overflow menu.
  5. Bulk bar pinned above the tab bar: Restore (18), Move to Bin.
- **Commands and types:** `list_backed_up_files` (`rust/tauri/src/commands.rs:2053`) returning `ListBackedUpFilesResponse` (`rust/api_types/src/remote_file_version.rs:109`) (pages, cursor); `move_version_to_bin` (`rust/tauri/src/commands.rs:2103`); `move_all_versions_to_bin` (`rust/tauri/src/commands.rs:2114`).
- **States and copy:** selecting, search, no match, empty folder, load error, loading more pages.
- **Touch and platform:** fixed-height rows so virtual scrolling stays correct (desktop `FileListMobile`, `FV:2098`, assumes 56 px rows and drifts when a row expands). Swipe back (iOS edge swipe, Android back gesture) goes up one level. Selection uses a selection haptic.
- **Reuse:** tree building from `FolderTreeView` / `TreeNodeList` / `TreeNodeView` (`FV:2658-2690`); `BulkActionBar` (`FV:1667`) logic.
- **Change note:** drill-down replaces the indented tree (README).

<a id="s17"></a>
## 17. File detail and versions sheet (v1)

[Wireframe](../screens/17-file-versions.html)

- **Purpose:** see the versions of one file and restore or bin one.
- **Entry:** tap a file on 16. **Exits:** 18; back to 16.
- **Layout:**
  1. File name, folder, version count.
  2. Version rows, newest first, 44 pt Restore; "not fully backed up" stated in text (desktop used a tooltip).
  3. "Move all versions to Bin" with desktop confirmation.
  4. Swipe left reveals Move to Bin; same action in the long-press menu.
- **Commands and types:** versions come from the loaded `list_backed_up_files` (`rust/tauri/src/commands.rs:2053`) page; `move_version_to_bin` (`rust/tauri/src/commands.rs:2103`), `restore_version_from_bin` (`rust/tauri/src/commands.rs:2129`) (Undo toast) with `RestoreVersionFromBinRequest` (`rust/api_types/src/remote_file_version.rs:214`), `move_all_versions_to_bin` (`rust/tauri/src/commands.rs:2114`).
- **States and copy:** confirm ("Move version 3 to Bin? It will be permanently deleted after 30 days.", `FV:72`), undo toast, error, plan history limit (`history_days` in `Capabilities` (`rust/api_types/src/capabilities.rs:15`); *proposed copy* "Older versions are kept for {n} days on your plan.", open questions 20).
- **Touch and platform:** sheet half/full; destructive swipe needs a full swipe or a tap on the revealed button, never a partial swipe alone. Warning haptic on bin.
- **Reuse:** `VersionRow` / `VersionRowMobile` (`FV:2382`, `FV:2549`).

<a id="s18"></a>
## 18. Restore sheet (v1)

[Wireframe](../screens/18-restore-sheet.html)

- **Purpose:** choose destination and conflict policy, then restore.
- **Entry:** 16 bulk Restore; 17 version Restore. **Exits:** 19.
- **Layout:**
  1. Title and selection summary.
  2. Destination (`RestoreDestination` (`rust/api_types/src/restore_job.rs:17`)):
     - iOS: suggested "CloudLess" folder in the app's Documents (visible in the Files app) or "Choose folder" (`CustomPath` with a security-scoped bookmark). `OriginalPath` and `DownloadFolder` are hidden.
     - Android: "Original location" (only for this phone's folders, as on desktop), "Downloads/CloudLess" (default), "Choose folder", configured storage.
  3. Conflict policy segmented control: Overwrite / Keep both / Skip; full labels "Overwrite", "Keep both (rename new)", "Skip existing" (`UI/main_layout/restore_modal.rs:253-255`) appear in the confirm step. Default Keep both (`OverwriteBehavior` (`rust/api_types/src/restore_job.rs:9`) `KeepBoth`).
  4. "Review & Restore" at the bottom of the sheet.
  5. Confirm rows and "Confirm & Restore" ("Restoring...", `restore_modal.rs:337`).
- **Commands and types:** `start_restore_command` (`rust/tauri/src/commands.rs:2404`) with `StartRestoreRequest` (`rust/tauri/src/models.rs:228`); `pick_directory` (`rust/tauri/src/commands.rs:2618`).
- **States and copy:** overwrite warning, another restore running (button disabled with reason), picker error.
- **Touch and platform:** today `DownloadFolder` resolves to `dirs::download_dir()` with a `~/Downloads` / `/tmp/Downloads` fallback and `OriginalPath` to `/` (`rust/core/src/applications/restore/restore_job.rs:1391-1401`). On Android the Downloads default must be an explicit `CustomPath` of `/storage/emulated/0/Download/CloudLess`, or the resolver must change (open questions 5). The configured-storage destination writes under `cloudless-restored/{user_id}/` (`rust/api_types/src/restore_job.rs:20-23`).
- **Reuse:** `RestoreModal` (`UI/main_layout/restore_modal.rs:74`) logic, as a sheet.

<a id="s19"></a>
## 19. Restore progress (v1)

[Wireframe](../screens/19-restore-progress.html)

- **Purpose:** follow a restore and open the results.
- **Entry:** 18 confirm; banners on 13/15. **Exits:** back to 16; 27 (restore report).
- **Layout:**
  1. "Restore: {phase}", "Overall", "{n} restored", "{n} total".
  2. "Cancel restore" pinned.
  3. Outcome with Open per file for local destinations.
- **Commands and types:** `restore-progress` event carrying `RestoreResult` (`rust/api_types/src/restore.rs:7`); `cancel_restore_command` (`rust/tauri/src/commands.rs:2452`); `get_restore_job_detail` (`rust/tauri/src/commands.rs:2593`) with `GetRestoreJobDetailRequest` (`rust/api_types/src/restore_job.rs:148`); `open_restored_file` (`rust/tauri/src/commands.rs:2699`) (desktop call site `UI/main_layout/backup_view.rs:2738`).
- **States and copy:** downloading, verifying, completed, completed with skips, failed, cancelled.
- **Touch and platform:** keep-the-app-open note (iOS suspends). Open uses Quick Look on iOS and an `ACTION_VIEW` intent via the FileProvider (`file_paths.xml` exists in the Android project) — to verify on a device (open questions 7). Success haptic on completion.
- **Reuse:** `RestoreProgressBanner` (`FV:509`), `RestoreProgressWidget` (`UI/main_layout/dashboard.rs:771`).

<a id="s20"></a>
## 20. Interrupted restore (v1)

[Wireframe](../screens/20-interrupted-restore.html)

- **Purpose:** offer to resume or discard a restore that stopped.
- **Entry:** app start and after a restore ends when one is interrupted. **Exits:** 19 on resume.
- **Layout:** 1. Desktop banner text and buttons, stacked, 44 pt. 2. Discard confirmation, desktop wording.
- **Commands and types:** `check_interrupted_restore` (`rust/tauri/src/commands.rs:2530`) (`InterruptedRestoreSummary` (`rust/api_types/src/restore_job.rs:221`)), `resume_restore_command` (`rust/tauri/src/commands.rs:2553`), `discard_interrupted_restore_command` (`rust/tauri/src/commands.rs:2574`).
- **States and copy:** check failed (error with Retry), resume failed.
- **Touch and platform:** on iOS a reinstall loses the folder bookmark; resume must ask for the folder again (open questions 5).
- **Reuse:** `InterruptedRestoreBanner` (`UI/main_layout/interrupted_restore_banner.rs:70`).

<a id="s21"></a>
## 21. Recycle bin (v1, changed: reached from the folder overflow menu)

[Wireframe](../screens/21-bin.html)

- **Purpose:** bring back versions moved to the Bin.
- **Entry:** overflow menu on 16. **Exits:** back to 16.
- **Layout:** 1. One retention note: "Items in the bin will be permanently deleted after the retention period expires." (`FV:2926`), with the day count when known. 2. Binned versions with a 44 pt Restore (desktop is 26 px).
- **Commands and types:** `list_bin_versions` (`rust/tauri/src/commands.rs:2140`) with `ListBinVersionsRequest` (`rust/api_types/src/remote_file_version.rs:220`), `restore_version_from_bin` (`rust/tauri/src/commands.rs:2129`), `get_retention_settings` (`rust/tauri/src/commands.rs:3667`).
- **States and copy:** empty ("Bin is empty", `FV:1360`), load error with Retry, restoring.
- **Touch and platform:** no permanent delete here (same as desktop); swipe actions not used.
- **Reuse:** `BinFileList` / `BinVersionRow` (`FV:2914`, `FV:2983`).
