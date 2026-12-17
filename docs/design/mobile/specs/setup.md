# First-time setup (screens 09-12b)

Status: proposal, not implemented. Wireframes: [index](../index.html#g-setup). Decisions: [README](../README.md).

Setup happens on the phone in v1. The order matches desktop `SetupWizard` (`rust/leptos_ui/src/components/setup/setup_wizard.rs:129`): Encryption, Recovery key, Device, Storage, Backup. The mobile stepper uses the desktop format "Step {n} of {total} — {label}" (`setup_wizard.rs:180`). Back is allowed only on Storage and Backup, as on desktop. `UI` = `rust/leptos_ui/src/components`.

Common: no tab bar; primary button pinned to the bottom safe area; errors in `ErrorAlert`; offline shows the network error and keeps input; leaving the app mid-setup resumes at the same step after unlock (the wizard step is derived from server state, not stored locally).

<a id="s09"></a>
## 09. Encryption password (v1)

[Wireframe](../screens/09-encryption-password.html)

- **Purpose:** create the encryption password that protects the key.
- **Entry:** first unlock of an account without a key. **Exits:** 10.
- **Layout:**
  1. Stepper "Step 1 of 5 — Encryption".
  2. Heading and promise: "Your data is encrypted before it leaves this device. The server never sees your plaintext."
  3. Password and confirm, Show toggles; OS strong-password suggestion allowed.
  4. Recommendation hints (length, mix), not enforced beyond the 12-character minimum (`MIN_ENCRYPTION_PASSWORD_CHARS` (`rust/api_types/src/encryption.rs:18`)).
  5. "How recovery works" expandable.
- **Commands and types:** `setup_encryption` (`rust/tauri/src/commands.rs:223`) with `SetupEncryptionRequest` (`rust/tauri/src/models.rs:126`).
- **States and copy:** typing with live match ("Passwords do not match." from `UI/setup/encryption_setup.rs:245`), in progress (Argon2id takes seconds on a phone: spinner plus *proposed copy* "Creating your key..."), error.
- **Touch and platform:** `autocomplete=new-password`; the screen must not be captured in the app switcher snapshot (iOS: blur overlay on `willResignActive`; Android: `FLAG_SECURE` on this screen, proposed).
- **Reuse:** `EncryptionSetup` (`UI/setup/encryption_setup.rs:19`).

<a id="s10"></a>
## 10. Recovery key (v1)

[Wireframe](../screens/10-recovery-key.html)

- **Purpose:** show the recovery key once and make sure it is saved.
- **Entry:** 09; Settings › Security (32) for replace. **Exits:** 11 (setup) or back to 32.
- **Layout:**
  1. "Save Your Recovery Key" and warning.
  2. Key in large monospace; "Copy to Clipboard"; "Save to Files" replaces desktop "Download .txt".
  3. Both acknowledgements: "I understand that CloudLess cannot recover this key." and "I understand that CloudLess cannot reset my encryption password..." (`UI/recovery_key_flow.rs:288-298`).
  4. Continue disabled until both are ticked.
  5. Type-to-confirm step, paste allowed.
  6. Recovery-without-CloudLess toggle, then the done panel.
- **Commands and types:** `begin_recovery_key` (`rust/tauri/src/commands.rs:3257`), `confirm_recovery_key` (`rust/tauri/src/commands.rs:3279`), `cancel_recovery_key` (`rust/tauri/src/commands.rs:3324`) (Settings flow only), `get_recovery_export_status` (`rust/tauri/src/commands.rs:3726`) returning `RecoveryExportStatusResponse` (`rust/api_types/src/recovery_export.rs:195`), `set_recovery_export_enabled` (`rust/tauri/src/commands.rs:3745`).
- **States and copy:** loading, saved, error with Retry.
- **Touch and platform:** checkbox rows 44 pt; clipboard marked sensitive (Android 13+ `ClipDescription.EXTRA_IS_SENSITIVE`) and local-only with expiry on iOS (`UIPasteboard` options) — needs platform code (open questions 19). Screenshot protection as in 09. Success haptic on confirm (proposed).
- **Reuse:** `RecoveryKeyFlow` (`UI/recovery_key_flow.rs:108`), step wrapper `UI/setup/recovery_key_step.rs`.

<a id="s11"></a>
## 11. Connect storage (v1)

[Wireframe](../screens/11-connect-storage.html)

- **Purpose:** choose where encrypted chunks go.
- **Entry:** setup; "+ Add storage" on 30. **Exits:** 12; Home on "Skip for now"; back to 30.
- **Layout:**
  1. Heading.
  2. Providers as 56 pt radio rows: Amazon S3, Google Drive, OneDrive, Dropbox (preview), SFTP Server.
  3. External Folder hidden on phones (proposed; a phone has no external drive path worth backing up to).
  4. Continue; "Skip for now" (`UI/setup/remote_storage_config.rs:823`).
  5. Provider form with "Test Connection" ("Testing...") and "Stored encrypted on this device." helper (`remote_storage_config.rs:559`).
  6. OAuth waiting view (`UI/storage/oauth_waiting.rs`).
- **Commands and types:** `add_remote_storage` (`rust/tauri/src/commands.rs:1053`) with `AddRemoteStorageRequest` (`rust/tauri/src/models.rs:161`), `test_s3_connection` (`rust/tauri/src/commands.rs:1163`), `test_sftp_connection` (`rust/tauri/src/commands.rs:1416`), `add_sftp_storage` (`rust/tauri/src/commands.rs:1443`), `add_google_drive_storage` (`rust/tauri/src/commands.rs:1527`), `add_onedrive_storage` (`rust/tauri/src/commands.rs:1705`), `add_dropbox_storage` (`rust/tauri/src/commands.rs:1936`), `reopen_oauth_url` (`rust/tauri/src/commands.rs:1498`), `cancel_oauth` (`rust/tauri/src/commands.rs:1516`), `list_remote_storages` (`rust/tauri/src/commands.rs:1041`) (already connected). `complete_storage_setup` (`rust/tauri/src/commands.rs:1093`) exists but the UI never calls it.
- **States and copy:** browser open, still waiting, permission missing, already connected.
- **Touch and platform:** OAuth today binds a loopback listener (`rust/tauri/src/oauth_flow.rs:139`) and opens the browser. On iOS the app is suspended while Safari is in front, so the listener can't answer; Android may kill it. Mobile needs `ASWebAuthenticationSession` / Custom Tabs with an app-link redirect and per-platform client IDs (open questions 1). Until then only S3 and SFTP are safe for v1 (open questions 8).
- **Reuse:** `RemoteStorageConfig` (`UI/setup/remote_storage_config.rs:109`), `UI/storage/sftp_storage_form.rs`.

<a id="s12"></a>
## 12. First backup folder (v1)

[Wireframe](../screens/12-first-folder.html)

- **Purpose:** pick the first folder to protect and finish setup.
- **Entry:** 11. **Exits:** Home (13), optionally starting 25.
- **Layout:**
  1. Heading.
  2. Chosen path and "Choose Folder" (`UI/setup/backup_config.rs:232`).
  3. Android quick chips: Documents, Pictures, Downloads via `resolve_standard_dir` (`rust/tauri/src/commands.rs:2646`). No Desktop/Home ("Desktop directory is not available on Android", `rust/tauri/src/commands.rs:2656-2660`). iOS: no chips.
  4. "Complete Setup" ("Setting up...") disabled until a folder is chosen.
  5. Exclusion preview, collapsed.
  6. Ready panel with "Back up now" and the keep-the-app-open note (*proposed copy*).
- **Commands and types:** `pick_directory` (`rust/tauri/src/commands.rs:2618`), `preview_backup_exclusions` (`rust/tauri/src/commands.rs:704`) with `PreviewBackupExclusionsRequest` (`rust/api_types/src/backup_config.rs:215`), `create_backup_config` (`rust/tauri/src/commands.rs:557`) with `CreateBackupConfigUiRequest` (`rust/api_types/src/backup_config.rs:384`), `start_backup_command` (`rust/tauri/src/commands.rs:2188`) with `StartBackupRequest` (`rust/tauri/src/models.rs:215`).
- **States and copy:** Android all-files permission denied (explainer from 23 first), missing storage (back to 11), picker returned an unusable path (open questions 4).
- **Touch and platform:** the picker is the system UI; on iOS the result is a security-scoped URL kept as a bookmark.
- **Reuse:** `BackupConfigSetup` (`UI/setup/backup_config.rs:23`); exclusion preview from Settings › Backups.

<a id="s12b"></a>
## 12b. Device limit reached / replace device (v1, added screen)

[Wireframe](../screens/12b-device-limit.html)

- **Purpose:** handle "this phone would exceed the device limit" and "this phone was replaced", without ever registering silently.
- **Entry:** 08 "new device" at the limit; registration conflict; resolution of a retired device. **Exits:** Home (after replace), restore-only Home, plan page, 01.
- **Layout:**
  1. Heading (*proposed copy* "Device limit reached") and the desktop at-limit text.
  2. Replaceable devices from `list_all_devices` (`rust/tauri/src/commands.rs:745`) (`ListAllDevicesResponse` (`rust/api_types/src/local_device.rs:107`)), active only.
  3. Consequences, desktop `replace_consequences_text` (`rust/leptos_ui/src/components/device_card.rs:119`).
  4. "Replace" primary, "Upgrade plan" (`open_plan_page` (`rust/tauri/src/commands.rs:2384`)), "Sign out".
  5. Confirm sheet, destructive.
  6. Restore-only: `RETIRED_DEVICE_MESSAGE` (`rust/api_types/src/local_device.rs:142`) with "computer" changed to "phone" (*proposed copy*).
- **Commands and types:** `get_capabilities` (`rust/tauri/src/commands.rs:2342`) (`max_devices`, `replace_cooldown_days` in `Capabilities` (`rust/api_types/src/capabilities.rs:15`)), `replace_device` (`rust/tauri/src/commands.rs:878`) — refuses on phones today: "Replacing a computer is only available in the desktop app." (`rust/tauri/src/commands.rs:763-766`) (open questions 2). Restore-only is session state set by the internal helper `set_restore_only` (`rust/tauri/src/commands.rs:786`), not a command; it follows from `retired_at` on the device.
- **States and copy:** cooldown error, gap-today frame.
- **Touch and platform:** destructive button red, separated from the primary by spacing; warning haptic on confirm (proposed).
- **Reuse:** desktop `DeviceStep` states in `UI/setup/device_registration.rs`; `DeviceCard` (`UI/device_card.rs:222`).
- **Change note:** 12b is an added screen (listed in the README).
