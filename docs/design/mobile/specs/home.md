# Home (screens 13-14)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-home). Decisions: [README](../README.md).

`UI` = `rust/leptos_ui/src/components`. Home is the first tab. It answers one question: are my files safe, and since when.

<a id="s13"></a>
## 13. Home (v1)

[Wireframe](../screens/13-home.html)

- **Purpose:** protection status and the last successful backup, with one action.
- **Entry:** after unlock; Home tab. **Exits:** 14 (running card), 25 (Back up now), 27 (activity row), 19/20 (restore banners), 12b (restore-only), setup (not set up).
- **Layout:**
  1. Status card using desktop `protection_status()` (`UI/main_layout/dashboard.rs:240`) states and wording.
  2. "Last successful backup: {relative}" / "No successful backup yet" (`dashboard.rs:351-358`), large type, always visible.
  3. "Back up now": runs each enabled folder of this phone in turn, foreground only (proposed; no batch command, the UI loops `start_backup_command` (`rust/tauri/src/commands.rs:2188`)).
  4. Recent Activity: latest backup and latest restore, tap for 27.
  5. Two stats (files protected, storage used) from `get_dashboard_stats` (`rust/tauri/src/commands.rs:2320`) (`GetDashboardStatsResponse` (`rust/api_types/src/dashboard.rs:5`)); the rest move to Backups.
  6. Stale state: last success older than 7 days (*proposed*, open questions 6). Stale outranks "protected" and uses the warning colour. *Proposed copy:* "Last backup was 9 days ago. Open CloudLess on Wi-Fi and tap Back up now."
  7. Running card replaces the status card; tap opens 14.
- **Commands and types:** `list_all_backup_configs` (`rust/tauri/src/commands.rs:629`), `list_backup_jobs` (`rust/tauri/src/commands.rs:2270`) with `ListBackupJobsRequest` (`rust/api_types/src/backup_job.rs:140`), `get_latest_backup_job` (`rust/tauri/src/commands.rs:2298`), `get_latest_restore_job` (`rust/tauri/src/commands.rs:2611`), `get_dashboard_stats` (`rust/tauri/src/commands.rs:2320`), `get_capabilities` (`rust/tauri/src/commands.rs:2342`), `check_interrupted_restore` (`rust/tauri/src/commands.rs:2530`) (`InterruptedRestoreSummary` (`rust/api_types/src/restore_job.rs:221`)).
- **States and copy:** protected, stale, running, latest failed, not set up, ready for first backup, loading (skeleton), load error (`LoadError` with Retry; never "not set up" on a failed load), restore-only (`RETIRED_DEVICE_MESSAGE` (`rust/api_types/src/local_device.rs:142`) plus the restore-only hint, reworded for phones, open questions 9).
- **Touch and platform:** pull to refresh reloads everything above; Back up now sits in the lower half; the tab bar respects the home indicator inset. No haptics except a light one on refresh end (proposed).
- **Locked:** Home is never shown while locked; foregrounding after Lock shows 05.
- **Reuse:** `Dashboard` (`UI/main_layout/dashboard.rs:33`): `ProtectionStatusBar` (`:369`), `StatsRow` (`:583`), `RecentActivitySection` (`:1082`), `QuickBackupButton` (`:1021`). `LocalDeviceWidget` (`:1242`) is dropped on phones.

<a id="s14"></a>
## 14. Active job card and sheet (v1)

[Wireframe](../screens/14-active-job.html)

- **Purpose:** show a running backup and let the user stop it.
- **Entry:** running card on 13 or 22. **Exits:** sheet closes back; 27 for the finished report.
- **Layout:**
  1. Compact card: phase, current name line, files line, overall bar, time left.
  2. Sheet: all desktop progress-card fields, the Stored explanation, keep-open note, "Cancel backup" destructive at the bottom.
  3. Outcome banner with desktop outcome-panel wording (completed, with errors, cancelled: "You stopped this backup. Files already uploaded are kept. The next run continues from where it stopped.", nothing new).
  4. Interrupted by background (*proposed copy*): the job stays resumable and 25 offers "Continue backup".
- **Commands and types:** progress via the `backup-progress` event carrying `BackupResult` (`rust/api_types/src/backup.rs:5`); `cancel_backup_command` (`rust/tauri/src/commands.rs:2261`); `get_resumable_job_for_config` (`rust/tauri/src/commands.rs:2306`) after an interruption.
- **States and copy:** see layout; ETA from `rust/leptos_ui/src/backup_eta.rs`.
- **Touch and platform:** sheet snaps to half and full height; drag down to close. iOS suspends the WebView and the Rust runtime shortly after backgrounding, so the job stops; the next launch must show the interrupted state rather than "running" forever. Android has no foreground service in v1 (Later, L2/L3).
- **Locked:** proposed: Lock does not stop a running foreground job; the card is hidden behind 05 until unlock (open questions 10).
- **Reuse:** `LiveBackupProgressCard` (`UI/main_layout/backup_progress_card.rs:81`), `LiveBackupProgressStrip` (`:226`), `BackupOutcomePanel` (`UI/main_layout/backup_outcome_panel.rs:175`).
