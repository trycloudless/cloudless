# CloudLess mobile UI: wireframes and specs

**Status: proposal, not implemented.** Nothing here changes the app. These pages describe a phone UI for the existing Tauri app (iOS and Android) and record the open questions that must be settled before it is built.

## Purpose

The desktop UI runs on phones today with responsive CSS only. This folder proposes a separate mobile shell for the existing Leptos UI that calls the same Tauri commands. It covers each screen: what it shows, its primary action, thumb reach, offline and error states, and what happens when the app is locked.

## How to view

```sh
open docs/design/mobile/index.html
```

`index.html` is a gallery of every screen grouped by flow, with links to the specs. Each page in `screens/` is a self-contained wireframe that uses `assets/wireframe.css`. Nothing is loaded from the network, and the pages contain no scripts.

| Path | What it is |
|------|------------|
| `index.html` | Gallery: flows, thumbnails, links to specs, dark-theme checks |
| `screens/NN-*.html` | One page per screen: v1 is `01`-`36` plus `12b`; Later is `L1`-`L6` |
| `specs/*.md` | Screen-by-screen specs with the exact commands, types and copy |
| `specs/open-questions.md` | Decisions still needed, with code references |
| `nav-map.svg` | Navigation map (below) |
| `assets/wireframe.css` | Shared wireframe styles (phone frame, sheets, tab bar, light and dark) |

The map is hand-written SVG. There is no `.excalidraw` source: the SVG is the only copy, and you edit it as text.

## Navigation map

![CloudLess mobile navigation map](nav-map.svg)

Solid boxes are v1, green boxes are sheets or modals, and dashed grey boxes are Later.

## Scope

**v1:** browse backed-up files, restore, and run a manual "Back up now" while the app is open. Setup happens on the phone: account, encryption password, recovery key, storage and the first folder.

**Later:** Photos library as a backup source (L1, L6), background scheduling (L2, L3), overdue reminders (L4) and battery guidance (L5). The Later screens exist so the v1 layout leaves room for them; they are not part of v1.

This is a backup app, not a sync app. A phone is its own device, with its own folders and versions. Nothing on Home or Files suggests two-way sync, and the copy never says "synced".

## Decisions

These are settled. The specs build on them.

1. **Separate mobile shell, same Tauri commands.** The mobile UI is new layout code; no new commands are needed for v1, except where open questions say so.
2. **v1 = browse + restore + manual foreground "Back up now".** The Photos source and background scheduling come later.
3. **Setup happens on the phone.** A phone can create an account and finish first-time setup without a computer.
4. **Phones count toward the device limit**, and need the replace and restore-only paths (12b). Unlock must never silently register or adopt a device (open question 3).
5. **iOS restores** to a folder the user picks (`CustomPath` plus a security-scoped bookmark) or to a suggested `Documents/CloudLess` folder. `OriginalPath` and `DownloadFolder` are hidden on iOS.
6. **Android** uses `MANAGE_EXTERNAL_STORAGE` and ships as a signed APK. Restores default to `Download/CloudLess`, and `OriginalPath` is valid. The Storage Access Framework comes later; v1 shows only an explainer.
7. **Tabs: Home | Files | Backups | Settings.** Backup and restore reports are a segmented control under Backups. Restore and file versions open as bottom sheets.
8. **Not on mobile:** tray, start at login, updater, machine id, display density, GC history.

## Conventions

- **Security promise.** Wherever the user sets up or reviews encryption, the screen says: "Your data is encrypted before it leaves this device. The server never sees your plaintext."
- **Last successful backup.** Home shows when the last backup succeeded, not when the app last ran. After 7 days it turns stale (amber, with "Back up now"); the threshold is open question 6.
- **Thumb reach.** Primary actions sit in the bottom third or in the sheet footer. Destructive actions are never the default button.
- **Every screen states:** its primary action, thumb reach, offline/error behaviour, and what happens when locked. These appear in a note box on each screen page and in each spec.
- **Code references** in the specs are `` `name` (`path:line`) ``, generated against this commit. Line numbers drift; the names are the stable part.
- **Example data** (names, folders, sizes) is made up.
- **Numbering** follows the specs: `01`-`36` (plus `12b`) for v1 and `L1`-`L6` for Later. Spec anchors are `#s01`, `#s12b`, `#sl1`.

## Screens merged, split or changed from desktop

| Mobile screen | Desktop today | Change |
|---|---|---|
| 07 Enable biometric | Settings toggle | Becomes a one-time sheet over Home after the first unlock. The toggle stays in 32 Security. |
| 12b Device limit | none (error toast) | **Added.** A full screen: replace a device or continue restore-only. |
| 16 Folder tree / search | Indented tree | A drill-down list, one folder level per screen, with search at the top. |
| 11 / 30 Storage | Includes External Folder | External Folder (local disk target) is hidden on phones. |
| 21 Bin | Files view toggle | Reached from the folder overflow menu in Files. |
| 26 Reports | Separate backup and restore report views | **Merged** into one screen under Backups with a Backup / Restore segmented control. |
| 29 Settings | Five tabs | A single grouped list. Folder settings move out of Settings into the Backups tab (22-24). |
| 23 Add folder / 24 Folder settings | One add-folder flow including local cleanup | **Split.** Adding a folder no longer asks about cleanup; cleanup lives in 24 and is hidden in v1 (open question 11). |
| 35 Data retention | Retention settings and GC history | Bin retention is read-only and the GC history list is dropped. The manual GC run stays, pending open question 14. |
| 36 About | Updater panel | **Replaces** the updater: version, platform, diagnostic logs and legal links (open question 15). Phones update through the store or a new APK. |
| 14 Active job | Dashboard progress card | A compact card on Home that opens a bottom sheet with the full progress and Cancel. |

## Desktop-only features: what the code gates today

The mobile UI is CSS-only at the `md` breakpoint. The only runtime platform checks in the UI are `is_mobile_platform` in `rust/leptos_ui/src/components/auth/unlock_form.rs:59` and `rust/leptos_ui/src/components/setup/device_registration.rs:53`.

| Feature | Gated in Rust (`rust/tauri`) | Gated in the UI |
|---|---|---|
| Tray | Yes. The tray is built only on desktop (`lib.rs:254`); `set_tray_configs` is a no-op on phones (`commands.rs:4084`). | n/a |
| Start at login | Yes. The autostart plugin is desktop-only (`lib.rs:46`). | No |
| Updater | Yes. The plugin is desktop-only (`lib.rs:46`); `check_for_updates` and `install_update` are cfg-gated (`commands.rs:3866`, `:3919`). | **No**: the panel renders (`settings_view.rs:4569`) |
| Machine id | Yes. `machine_id` is desktop-only (`lib.rs:13`); `get_machine_id` returns the stored per-install id on phones (`commands.rs:1023`). | **No**: the Device ID row renders (`settings_view.rs:4313`) |
| Display density | n/a (UI-only setting) | **No** (`settings_view.rs:5254`) |
| GC history | No | **No** (`settings_view.rs:5055`) |
| Auto-backup schedule | No. `auto_start_scheduler_if_enabled` runs on every platform (`commands.rs:353`). | **No** (`settings_view.rs:459`) |
| Replace device | Refused on phones (`commands.rs:763-766`) | No; it fails with an error |

Open questions 16 and 17 propose the fixes. The mobile shell would simply not include these screens.

## How to implement (outline)

1. **Add a `mobile` Cargo feature** to `rust/leptos_ui/Cargo.toml`, which has no `[features]` section yet. The mobile Tauri build enables it; desktop does not. Use it for the shell and the tab bar, not for scattered `if` checks inside shared components.
2. **Shared vs mobile-only code.**
   - Shared: every Tauri command wrapper, the state and resources, view models, copy strings, and the presentational pieces in `shared_ui` (buttons, inputs, file rows, progress, status badges).
   - Mobile-only: the shell (tab bar, stack navigation, safe areas), bottom sheets, the drill-down file browser, and the restore destination picker for iOS and Android.
3. **Extract the large views first** so both shells can reuse their logic:
   - `rust/leptos_ui/src/components/main_layout/settings_view.rs`: 5612 lines. Split it per section (storage, devices, security, account, appearance, retention, updater) before building 29-36.
   - `files_view.rs`: 3326 lines. Separate the data and restore logic from the tree rendering so 15-21 can use it.
   - `backup_view.rs` (3460 lines) and `dashboard.rs` (1744 lines) come next, for 22-28 and 13-14.
4. **Commands.** v1 uses only commands already registered in `rust/tauri/src/lib.rs:90` (`generate_handler!`). That macro registers 111 commands; `.agent/rules/architecture.md` (lines 50 and 149) still says 46 and should be updated separately. Each spec cites the commands that a screen calls.
5. **Settle the blocking open questions first**: 1 (OAuth), 2-3 (device replace and adoption), 5 (restore destinations) and 19 (recovery key on phones).

## Open questions

See [`specs/open-questions.md`](specs/open-questions.md). The ones that block v1:

- **1. OAuth on phones.** Loopback redirects do not survive app suspension. Ship v1 with S3 and SFTP only, or add per-platform client IDs?
- **2. Replace from a phone.** `replace_device` refuses on phones, so a phone at the device limit has no way forward.
- **3. Silent device adoption.** `resolve_mobile_device` adopts a single same-platform device without asking, which breaks device isolation.
- **5. Restore destinations.** `DownloadFolder` and `OriginalPath` resolve wrongly on phones; iOS needs `UIFileSharingEnabled`.
- **10 and 19. Key handling.** Locking during a job, and recovery key clipboard and export, need a security review.
- **12 and 13. New dependencies and money.** Keep-awake and network-type plugins, and store purchase rules.

## Specs

- [Auth and unlock](specs/auth.md): 01-08
- [First-time setup](specs/setup.md): 09-12b
- [Home](specs/home.md): 13-14, 20
- [Files and restore](specs/files-restore.md): 15-21
- [Backups and reports](specs/backups.md): 22-28
- [Settings](specs/settings.md): 29-36
- [Later](specs/later.md): L1-L6
- [Open questions](specs/open-questions.md)
