# Settings (screens 29-36)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-settings). Decisions: [README](../README.md).

`SV` = `rust/leptos_ui/src/components/main_layout/settings_view.rs` (5612 lines). Desktop Settings has five tabs (Backups / Storage / Security / Retention / Preferences, `SettingsView` at `SV:265`). On phones Settings is a grouped list; folder settings move to the Backups tab.

Not on phones, and not gated in the UI today (open questions 16): auto-backup schedule `AutoBackupSection` (`SV:459`, Later as L2), Software Update `UpdateSection` (`SV:4569`), Display density `DisplayDensitySection` (`SV:5254`), GC history `GcHistorySection` (`SV:5055`), the Device ID row in `DeviceSecuritySection` (`SV:4287`), start at login, tray.

<a id="s29"></a>
## 29. Settings list (v1)

[Wireframe](../screens/29-settings.html)

- **Purpose:** entry to every setting.
- **Layout:** 1. Backup: Storage (30), Devices (31). 2. Account: Security (32), Account (33). 3. App: Appearance (34), Data retention (35), About (36).
- **Commands and types:** none on the list itself; subtitles reuse data already loaded (storage name, device count, plan).
- **States and copy:** subtitles fall back to blank when not loaded; no error on the list.
- **Touch and platform:** 56 pt rows with chevrons; large title.
- **Reuse:** new list; sections reuse SV components.

<a id="s30"></a>
## 30. Storage (v1)

[Wireframe](../screens/30-storage.html)

- **Purpose:** connected storages, reconnect, add.
- **Layout:** 1. Storages with status. 2. "+ Add storage" opens 11. 3. Expired authorization with "Reconnect". 4. S3 key rotation form with one "Test and save" button (`rust/leptos_ui/src/components/storage/s3_reconnect_form.rs`).
- **Commands and types:** `list_remote_storages` (`rust/tauri/src/commands.rs:1041`), `reconnect_s3_storage` (`rust/tauri/src/commands.rs:1200`) (`ReconnectS3StorageRequest` (`rust/api_types/src/remote_storage.rs:577`)), `test_s3_connection` (`rust/tauri/src/commands.rs:1163`), `reauth_google_drive_storage` (`rust/tauri/src/commands.rs:1595`), `reauth_onedrive_storage` (`rust/tauri/src/commands.rs:1775`), `reauth_dropbox_storage` (`rust/tauri/src/commands.rs:1980`).
- **States and copy:** load error with Retry; OAuth reconnect has the same mobile gap as 11 (open questions 1).
- **Touch and platform:** secret fields use `autocomplete=off`; paste allowed.
- **Reuse:** `StorageSection` (`SV:2612`).

<a id="s31"></a>
## 31. Devices (v1)

[Wireframe](../screens/31-devices.html)

- **Purpose:** see every device on the account; replace from a restore-only phone.
- **Layout:** 1. Device rows: name, platform, This device / Replaced, last backup. 2. Plan coverage (*proposed copy*). 3. "Replace with this phone" (desktop "Replace with this computer").
- **Commands and types:** `list_all_devices` (`rust/tauri/src/commands.rs:745`) (`ListAllDevicesResponse` (`rust/api_types/src/local_device.rs:107`)), `get_capabilities` (`rust/tauri/src/commands.rs:2342`), `replace_device` (`rust/tauri/src/commands.rs:878`) (refuses on phones today, open questions 2).
- **States and copy:** "No devices registered yet."; "Couldn't load your devices. {msg}" with Retry; after replace "This computer is your active computer again." and "This computer's folders stay paused until you turn them back on under Backups." — both need phone wording (open questions 9).
- **Touch and platform:** no Device ID row on phones.
- **Reuse:** `DevicesSection` (`SV:2472`), `DeviceCard` (`rust/leptos_ui/src/components/device_card.rs:222`).

<a id="s32"></a>
## 32. Security (v1)

[Wireframe](../screens/32-security.html)

- **Purpose:** encryption facts, biometric unlock, recovery key, password, recovery without CloudLess.
- **Layout:**
  1. "End-to-End Encryption" card: "Your data is encrypted before it leaves this device. The server never sees your plaintext."; AES-256-GCM, Argon2id, Key Status "Active".
  2. Biometric switch named after the hardware ("Face ID unlock", "Fingerprint unlock"); desktop "Biometric Unlock" "Enabled"/"Available".
  3. Recovery key ("Verified {date}" / "Saved" / "Not created"; "Create Recovery Key" / "Replace Recovery Key") and "Change Password".
  4. "Recovery without CloudLess" screen (desktop `RecoveryExportCard`).
- **Commands and types:** `has_recovery_key` (`rust/tauri/src/commands.rs:3343`), `begin_recovery_key` (`rust/tauri/src/commands.rs:3257`), `confirm_recovery_key` (`rust/tauri/src/commands.rs:3279`), `cancel_recovery_key` (`rust/tauri/src/commands.rs:3324`), `change_encryption_password` (`rust/tauri/src/commands.rs:3407`) (`ChangeEncryptionPasswordRequest` (`rust/tauri/src/models.rs:246`)), `is_biometric_available` (`rust/tauri/src/commands.rs:3494`), `is_biometric_enabled` (`rust/tauri/src/commands.rs:3513`), `enable_biometric_unlock` (`rust/tauri/src/commands.rs:3538`), `disable_biometric_unlock` (`rust/tauri/src/commands.rs:3606`), `get_recovery_export_status` (`rust/tauri/src/commands.rs:3726`) (`RecoveryExportStatusResponse` (`rust/api_types/src/recovery_export.rs:195`)), `set_recovery_export_enabled` (`rust/tauri/src/commands.rs:3745`), `export_recovery_index_now` (`rust/tauri/src/commands.rs:3764`), `remove_recovery_data` (`rust/tauri/src/commands.rs:3811`).
- **States and copy:** no recovery key warning "Recovery key not saved. If you forget your password and lose this device, your backup cannot be unlocked."; change password modal ("Change Encryption Password", "Current Password", "New Password", "Confirm New Password", "New passwords do not match.", "Password changed"); biometric error "Couldn't check biometric unlock. {msg}"; "Replace recovery key?" dialog (`SV:3896`).
- **Touch and platform:** the biometric switch triggers the system prompt when turning on; screenshot protection while the key or password fields are visible.
- **Reuse:** `SecurityTab` (`SV:3492`), `EncryptionSection` (`SV:3587`), `ChangePasswordModal` (`SV:3954`), `RecoveryKeyModal` (`SV:3924`), `RecoveryExportCard` (`rust/leptos_ui/src/components/main_layout/recovery_export_card.rs:112`).

<a id="s33"></a>
## 33. Account (v1)

[Wireframe](../screens/33-account.html)

- **Purpose:** who is signed in, plan, Lock, Sign out.
- **Layout:** 1. Name, Email, Plan with "Upgrade" / "Manage plan". 2. "Lock", "Sign Out" (destructive colour). 3. "Sign out?" sheet: "CloudLess will stop backing up this device until you sign in again. Your backups stay safe in your storage." (`rust/leptos_ui/src/components/main_layout/sidebar.rs:277-278`).
- **Commands and types:** `get_capabilities` (`rust/tauri/src/commands.rs:2342`), `open_plan_page` (`rust/tauri/src/commands.rs:2384`), `lock_app` (`rust/tauri/src/commands.rs:3064`), `sign_out` (`rust/tauri/src/commands.rs:3081`).
- **States and copy:** plan load error with Retry (*proposed copy*); Lock and Sign out work offline.
- **Touch and platform:** Lock has no confirmation (desktop); Sign out confirms. The User ID row is dropped on phones (proposed). Plan purchase in a store-distributed app may be restricted (open questions 13).
- **Reuse:** `AccountSection` (`SV:4339`).

<a id="s34"></a>
## 34. Appearance and date format (v1)

[Wireframe](../screens/34-appearance.html)

- **Purpose:** theme and time format.
- **Layout:** 1. Theme: Auto / Light / Dark, "Choose your preferred color scheme". 2. Time format: 12h / 24h.
- **Commands and types:** none; local storage as on desktop.
- **States and copy:** none beyond the selection.
- **Touch and platform:** segmented controls; proposed default time format from the phone locale.
- **Reuse:** `AppearanceSection` (`SV:4711`), `DateFormatSection` (`SV:5197`).

<a id="s35"></a>
## 35. Data retention (v1, changed: read-only, no GC history)

[Wireframe](../screens/35-retention.html)

- **Purpose:** show Bin retention, run cleanup.
- **Layout:** 1. "Bin Retention" read-only with the desktop note "Versions moved to the Bin are permanently deleted after this period, the next time cleanup runs." 2. "Garbage Collection" card, "Run Garbage Collection Now". 3. Confirm "Run cleanup now?" / "Delete permanently" (`SV:5002-5005`).
- **Commands and types:** `get_retention_settings` (`rust/tauri/src/commands.rs:3667`) (`GetRetentionSettingsResponse` (`rust/api_types/src/gc.rs:119`)), `run_garbage_collection` (`rust/tauri/src/commands.rs:3622`). Not on phones: `update_retention_settings` (`rust/tauri/src/commands.rs:3674`), `list_gc_runs` (`rust/tauri/src/commands.rs:3641`), `get_gc_run_detail` (`rust/tauri/src/commands.rs:3653`).
- **States and copy:** running, done "Garbage collection complete" / "{n} version(s) deleted, {n} chunk(s) removed, {size} freed", error "Couldn't run cleanup", load error "Couldn't load the Bin settings" (`SV:4842`).
- **Touch and platform:** keep-the-app-open note while running. Whether phones should run GC at all is open (open questions 14).
- **Reuse:** `RetentionSettingsSection` (`SV:4827`), `GarbageCollectionSection` (`SV:4946`).

<a id="s36"></a>
## 36. About and logs (v1, gap)

[Wireframe](../screens/36-about.html)

- **Purpose:** version, platform, diagnostic logs, legal links.
- **Layout:** 1. Version and platform. 2. "Share diagnostic logs" (*proposed copy*). 3. Privacy Policy, Terms of Service, licences (open the browser).
- **Commands and types:** `get_platform` (`rust/tauri/src/commands.rs:1036`); no command returns the app version or exports logs. Updates come from the store or the signed APK; `check_for_updates` (`rust/tauri/src/commands.rs:3866`) and `install_update` (`rust/tauri/src/commands.rs:3919`) are not used on phones.
- **States and copy:** gap frame.
- **Touch and platform:** log sharing via the share sheet (open questions 15).
- **Reuse:** replaces `UpdateSection` (`SV:4569`) on phones.
