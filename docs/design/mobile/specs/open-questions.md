# Open questions and facts

Status: proposal, not implemented. Numbers are stable: screen pages and specs refer to them as "open questions N".

Each item has the evidence first, then the question. Items marked **stop-and-ask** touch schemas, dependencies, encryption or key handling, the storage format, production or money, and need a decision before any code.

## Facts that change the estimate

- **Command count.** `generate_handler!` in `rust/tauri/src/lib.rs:90` registers 111 commands. `.agent/rules/architecture.md:50` and `:149` still say 46.
- **No mobile gating in Settings.** `rust/leptos_ui/src/components/main_layout/settings_view.rs` has no platform check; updater, display density, GC history and auto-backup all render on phones (see 16).
- **Only two runtime platform checks in the UI:** `rust/leptos_ui/src/components/auth/unlock_form.rs:59` and `rust/leptos_ui/src/components/setup/device_registration.rs:53`. Everything else "mobile" is CSS at the `md` breakpoint, with both trees rendered.
- **Biggest files:** `settings_view.rs` 5612 lines, `backup_view.rs` 3460, `files_view.rs` 3326, `dashboard.rs` 1744.

## v1 questions

1. **OAuth on phones** (stop-and-ask: new client IDs, possibly a plugin). Google Drive, OneDrive and Dropbox sign-in binds a loopback listener (`rust/tauri/src/oauth_flow.rs:139`) and validates `http://localhost` redirects (`oauth_flow.rs:196`). On iOS the app is suspended while the browser is in front; Android may kill it. Use `ASWebAuthenticationSession` / Custom Tabs with app-link redirects and per-platform client IDs, or ship v1 with S3 and SFTP only?
2. **Replace from a phone.** `replace_device` (`rust/tauri/src/commands.rs:878`) calls `desktop_physical_device_id()` which returns "Replacing a computer is only available in the desktop app." on phones (`commands.rs:763-766`). Phones count toward the device limit, so a phone at the limit or a replaced phone has no way forward on the phone. Add a phone path using the stored physical id? `replace_cooldown_days` (`rust/api_types/src/capabilities.rs:15`) applies too.
3. **Unlock must never silently register or adopt a device.** `resolve_mobile_device` (`commands.rs:914`) adopts a single same-platform device without asking (`commands.rs:966-982`), saves its id and starts the scheduler. Two Android phones on one account would share one device namespace, which the backup rules forbid. On the stored-id path (`commands.rs:922-948`) it starts the scheduler and the recovery export before anything checks `retired_at`; the UI checks it only afterwards (`rust/leptos_ui/src/components/auth/unlock_form.rs:169`, `:204`). Any lookup error there, including a network error, falls through to the platform query and so to the silent adoption. Proposal: always show 08 when the stored id is missing; check `retired_at` and route to 12b. (Also: `.expect("checked len == 1")` at `commands.rs:971` is an `expect` in production code.)
4. **Android folder picker.** The mobile branch of `pick_directory` (`commands.rs:2630-2640`) returns whatever the folder-picker plugin gives, which can be a `content://` URI for cloud providers or the Downloads root for any Downloads subfolder. There is no explainer before the system "All files access" screen and no command to read the permission state (`MANAGE_EXTERNAL_STORAGE` is declared at `rust/tauri/gen/android/app/src/main/AndroidManifest.xml:4`). Add a permission-status command and reject non-filesystem results?
5. **Restore destinations on phones.** `resolve_base_destination` (`rust/core/src/applications/restore/restore_job.rs:1391-1401`) maps `DownloadFolder` to `dirs::download_dir()` with a home/`/tmp` fallback, and `OriginalPath` to `/`. On Android that is not `Download/CloudLess`; on iOS it is meaningless. iOS also needs `UIFileSharingEnabled` and `LSSupportsOpeningDocumentsInPlace` (absent from `rust/tauri/gen/apple/cloudless_tauri_iOS/Info.plist`) for a Documents/CloudLess folder to show in Files. Security-scoped bookmarks for picked folders are never removed and are lost on reinstall (resume in 20 must ask again). Proposal: the UI sends `CustomPath` for the defaults; no core change in v1.
6. **Stale threshold.** Home has no stale state today (`rust/leptos_ui/src/components/main_layout/dashboard.rs:351-358`). Proposed 7 days for v1 (manual backups only). Fixed or a setting?
7. **Opening files.** `open_file` (`commands.rs:2688`), `open_restored_file` (`commands.rs:2699`) and `open_path_in_explorer` (`commands.rs:2673`) are desktop-shaped. Android has a FileProvider (`AndroidManifest.xml:30-36`); iOS needs Quick Look. Verify on devices; hide "Show in folder" on phones.
8. **Which storage providers ship in v1**, and is the "configured storage" restore destination (`rust/api_types/src/restore_job.rs:20-23`) offered on phones? Depends on 1.
9. **Device-neutral wording.** `RETIRED_DEVICE_MESSAGE` (`rust/api_types/src/local_device.rs:142`), `RESTORE_ONLY_HINT` (`rust/leptos_ui/src/components/main_layout/main_layout.rs:35`), the Devices section and the cleanup confirmation all say "computer". Change shared copy to "device", or keep per-platform strings?
10. **Lock during a job.** Does Lock (`lock_app`, `commands.rs:3064`) stop a running backup or restore on a phone? Proposal: no; the job keeps the key it already has and the UI hides behind 05. Security review needed (stop-and-ask: key handling).
11. **Local cleanup on phones.** `CleanupType::DaysAfterLastBackup` (`rust/api_types/src/backup_config.rs:13`) deletes local files after backup. Offer it on phones, where the folder may be the camera roll's folder? Proposal: hide in v1.
12. **Keep-awake and network type** (stop-and-ask: new dependencies). "Keep screen on" and the mobile-data warning on 25 need plugins. Ship v1 without them?
13. **Plan purchase in store apps.** `open_plan_page` (`commands.rs:2384`) opens the web plan page. App Store and Play rules on external purchase links need checking before the iOS build shows "Upgrade" (stop-and-ask: money).
14. **GC on phones.** `run_garbage_collection` (`commands.rs:3622`) lists and deletes storage objects and can run long; iOS suspends it. Offer it on phones or leave it to desktop?
15. **About and logs.** No command returns the app version or exports logs. Add one (plus share sheet) or show only the version from Tauri's app API?
16. **Gate desktop-only Settings in the UI.** Updater (`settings_view.rs:4569`), display density (`:5254`), GC history (`:5055`), auto-backup (`:459`) and the Device ID row (`:4313`) render on phones. Commands are gated (updater, start at login, tray no-op), the UI is not.
17. **In-process scheduler on phones.** `auto_start_scheduler_if_enabled` (`commands.rs:353`) runs after device resolution on every platform; on phones it can only run while the app is open. Disable it on phones until L2?
18. **Forgot password URL.** `forgot_password_form.rs:8` reads `API_BASE_URL` at compile time with a localhost default and calls it with `fetch` (`:21`). Mobile builds must set it, and the server must accept the app WebView origin.
19. **Recovery key handling on phones** (stop-and-ask: key handling). Clipboard sensitivity flags and a "Save to Files" export for the recovery key replace the desktop `.txt` download (`rust/leptos_ui/src/components/recovery_key_flow.rs`). Allowed, and with which expiry?
20. **History limit copy.** `history_days` in `Capabilities` (`capabilities.rs:15`) can hide older versions; desktop does not say so. Add the note on 17?
21. **`get_hostname` on phones** returns a fixed placeholder (`commands.rs:1018`); 08 proposes "iPhone" / "Android phone". Use the OS device name where the platform allows it?

## Later questions (not blocking v1)

- **L1 Photos source** (stop-and-ask: storage format, schema). A source type that is not a path; Live Photos, edits and iCloud-only originals.
- **L2 Background scheduling** (stop-and-ask: key handling). Background runs need the key while the app is locked or not running.
- **L3-L5** need notification and battery plugins (new dependencies).
- **L6** restore into Photos needs a new destination or a post-restore action.
