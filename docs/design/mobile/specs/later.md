# Later (screens L1-L6)

Status: proposal, not implemented, **not in v1**. Wireframes: [index](../index.html#g-later). Decisions: [README](../README.md).

These screens exist so the v1 layouts leave room for them. None has a command today. Each needs a separate design review; most need new plugins (new dependencies) and some need storage-format or schema decisions, which are stop-and-ask items.

<a id="sl1"></a>
## L1. Photos and videos source (Later)

[Wireframe](../screens/L1-photos-source.html)

- **Purpose:** back up the photo library, not a folder.
- **Entry:** 23 "Add photos". **Exits:** 22.
- **Layout:** 1. All photos or selected albums. 2. Album list with switches. 3. "Back up photos". 4. iOS limited-library state.
- **Commands and types:** none. Needs a source type next to folder configs (today `CreateBackupConfigUiRequest` (`rust/api_types/src/backup_config.rs:384`) takes a path), PhotoKit / MediaStore plugins, and a decision on how Live Photos, edits and iCloud-only originals are stored.
- **States and copy:** limited access, denied (*proposed copy*).
- **Touch and platform:** iOS `NSPhotoLibraryUsageDescription`; Android `READ_MEDIA_IMAGES` / `READ_MEDIA_VIDEO`.

<a id="sl2"></a>
## L2. Schedule and conditions (Later)

[Wireframe](../screens/L2-schedule.html)

- **Purpose:** automatic background backups with conditions.
- **Layout:** 1. On/off and interval. 2. Wi-Fi only, charging only, mobile data allowance. 3. Note that the OS decides when work runs.
- **Commands and types:** `enable_auto_backup` (`rust/tauri/src/commands.rs:3156`), `disable_auto_backup` (`rust/tauri/src/commands.rs:3191`), `get_auto_backup_settings` (`rust/tauri/src/commands.rs:3207`) exist for the desktop in-process scheduler; phones need BGTaskScheduler / WorkManager instead. Plan gating from `scheduled_backups` and `min_schedule_interval_secs` in `Capabilities` (`rust/api_types/src/capabilities.rs:15`).
- **States and copy:** not on plan.
- **Touch and platform:** background work must unlock the key without the user: needs a decision on keeping the key in the Keychain/Keystore while locked (security review).

<a id="sl3"></a>
## L3. Background status and notifications (Later)

[Wireframe](../screens/L3-background-status.html)

- **Purpose:** what background work did and will do; failure notifications.
- **Layout:** 1. Last and next run. 2. Notify on failure. 3. Permission prompt when notifications are off.
- **Commands and types:** none; needs a notification plugin.
- **Touch and platform:** Android 13+ `POST_NOTIFICATIONS`; iOS provisional authorisation.

<a id="sl4"></a>
## L4. Backup overdue (Later)

[Wireframe](../screens/L4-overdue.html)

- **Purpose:** warn when scheduled backups have not run.
- **Layout:** 1. Overdue card on Home with "Back up now"; lock-screen notification.
- **Commands and types:** builds on the v1 stale state of 13 and L3 notifications.

<a id="sl5"></a>
## L5. Android battery and OEM guidance (Later)

[Wireframe](../screens/L5-battery-guidance.html)

- **Purpose:** help background work survive vendor battery savers.
- **Layout:** 1. Why. 2. Steps (battery "Unrestricted", vendor auto-launch).
- **Commands and types:** none; `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` intent.

<a id="sl6"></a>
## L6. Share sheet and restore into Photos (Later)

[Wireframe](../screens/L6-share-photos.html)

- **Purpose:** more restore destinations on iOS.
- **Layout:** 1. Save to Photos, Share..., Choose a folder.
- **Commands and types:** a new destination beside `RestoreDestination` (`rust/api_types/src/restore_job.rs:17`) or a post-restore action; `PHPhotoLibrary` add-only permission (`NSPhotoLibraryAddUsageDescription`).
