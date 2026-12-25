# Phone UI (Android and iOS)

How the phone frontend of the CloudLess app is built, wired and tested. The
phone apps are the same Tauri app as the desktop app, with a different
frontend build. The backup engine, the Tauri commands and the server are
shared.

## 1. The `mobile` feature and the phone build

- `leptos_ui` has one cargo feature, `mobile = []`. With it, `crate::mobile` is
  compiled and `components/app.rs` renders `MobileShell` (bottom tabs) in the
  main phase instead of the desktop `MainLayout`. The phases before it
  (sign-in, verification, policies, unlock, setup) use the phone screens in
  `mobile/screens/auth` and `mobile/screens/setup`. Without the feature none of
  this is compiled, so the desktop build is unchanged.
- Phone entry point: `leptos_ui/index.mobile.html` (turns the feature on with
  `data-cargo-features="mobile"`, sets `data-platform` on `<html>` early, and
  loads `output-mobile.css`).
- Phone stylesheet: `leptos_ui/input-mobile.css` imports `input.css` and
  `shared_ui/mobile.css`, built with `tailwind.mobile.config.js` into
  `output-mobile.css`. The desktop Tailwind config excludes
  `./src/mobile/**`, and `shared_ui/mobile.css` is only imported by the phone
  stylesheet, so phone styles never reach the desktop `output.css`.
  - Gotcha: the desktop Tailwind content still scans `shared_ui/src/**/*.rs`,
    comments included. A word in a doc comment there that is also a Tailwind
    class (for example `shrink`) adds a rule to the desktop CSS. After
    changing `shared_ui`, rebuild `output.css` and compare it.
- Phone classes are semantic `mob-*` classes, styled in the two phone
  stylesheets. The test `every_shell_class_is_styled` (`mobile/mod.rs`) and
  `every_component_class_is_styled` (`shared_ui/src/mobile.rs`) fail when a
  class is used but not styled.
- Build: `sh leptos_ui/build-mobile.sh [--release]` builds the phone CSS, then
  `trunk build index.mobile.html --dist dist-mobile`. `dist-mobile/` is
  git-ignored, like `dist/`.

## 2. Tauri configuration per platform

Tauri merges the platform file into `tauri/tauri.conf.json` (JSON merge
patch, RFC 7396):

| File | Used for | What it changes |
|------|----------|-----------------|
| `tauri.conf.json` | desktop | `frontendDist: ../leptos_ui/dist` |
| `tauri.android.conf.json` | Android builds | `beforeBuildCommand: sh leptos_ui/build-mobile.sh --release`, `frontendDist: ../leptos_ui/dist-mobile` |
| `tauri.ios.conf.json` | iOS builds | same as Android |
| `tauri.mobile-preview.conf.json` | desktop phone preview | debug phone build, `dist-mobile`, a 390 x 844 window (min 320 x 568) |

`launch-android.sh` and `launch-ios.sh` build and run on an emulator or a
device (`--device`).

### 390 px desktop preview

```sh
cd rust && ./launch-desktop.sh --mobile-preview
```

This passes `tauri.mobile-preview.conf.json` through `TAURI_CONFIG`, so the
phone shell runs in a phone-sized desktop window. It runs against the normal
desktop app data and account. The platform reported to the UI is the
desktop OS, so platform-specific rows (Android folder access, iOS wording)
behave as on desktop; native phone features (share, keep-awake, privacy
screen) are not available there.

## 3. Navigation and back

Model: `mobile/nav.rs` (`NavState`, pure and unit tested).

- Four tabs: Home, Files, Backups, Settings. Each tab has its own stack of
  routes; open sheets are a separate stack on top.
- `NavState::back()` order: close the top sheet, else pop the current tab's
  stack, else go to Home, else `BackAction::Exit` (the OS handles it).
- Re-tapping the active tab clears its stack.

System back (Android button and gesture):

- The browser history is used as a back-press counter. `HistorySync` keeps one
  history entry per step the app can go back (`NavState::depth()`); every
  `popstate` is a back press. When the depth drops for another reason (tab
  re-tap, a sheet closed by its button) the extra entries are removed with
  `history.go(-n)`, and the `popstate` that causes is counted in
  `pending_pops` so it is not taken for a back press.
- `mobile/history.rs` performs the `HistoryOp`s through `js_sys::Reflect`
  (the `web-sys` `History` feature is not enabled). Entries are pushed with no
  URL, so a reload starts the app afresh.
- In-app back buttons in the shell call `history::back()`, so they take the
  same path as the system back.
- Screens before the tabs (`FlowScreen` in `mobile/flow.rs`) are outside the
  shell. A flow screen that shows a back button registers it in
  `mobile/flow_back.rs`; while one is registered one history entry is kept and
  a back press runs that screen's back. A screen without a back button keeps
  no entry, so back leaves the app there. The flow screens and the shell share
  one `HistorySync` (page-wide), so the entry a flow screen leaves behind at
  sign-in is not read as a back press by the shell.
- iOS has no system back button. Each screen has a visible back button, and
  a left-edge swipe runs the same action (`mobile/edge_swipe.rs`): a touch
  that starts within 20 px of the left edge and travels at least 60 px right,
  mostly sideways (|dx| > 2·|dy|), goes back once per touch. In the shell it
  calls `history.back()` like the back button, so the top sheet closes first
  and a tab root does nothing; on a sign-in or setup screen it runs that
  screen's back button, or nothing if the screen has none. WKWebView's own
  back-forward swipe (`allowsBackForwardNavigationGestures`) stays off: it
  would step the history the app uses as its back counter and can show a
  blank page. The listeners are installed on every platform but only act
  when the session platform is `ios`; Android keeps its system back.

## 4. Sheets

- `shared_ui::dialog::Sheet` is the phone bottom sheet: `role="dialog"`,
  `aria-modal`, `aria-labelledby` its required title, rendered in a `Portal`.
  It opens at half (50 %) or full (88 %) height. A drag on the handle of more
  than `SHEET_DRAG_THRESHOLD_PX` (80 px) changes the snap point or closes it
  from half height. A tap on the scrim, the close button and Escape close it.
  The handle is also a button (`aria-label` Expand/Shrink, `aria-expanded`),
  so the size can change without dragging. Focus moves into the sheet and
  returns to the element that opened it (`install_dialog_behaviour`, shared
  with `Modal`).
- `PhoneSheet` (`mobile/shell.rs`) wraps `Sheet` and registers it with the
  navigation, so system back closes it first. `PhoneConfirmSheet` is the
  phone confirmation (question, confirm and Cancel buttons stacked).
- Rule 15 below requires a `title=` on every `<Sheet`.

## 5. Safe areas, keyboard and text size

Variables (`shared_ui/mobile.css`):

| Variable | Value |
|----------|-------|
| `--mob-safe-top` / `--mob-safe-bottom` | `max(env(safe-area-inset-*), var(--sat / --sab))` |
| `--mob-safe-left` / `--mob-safe-right` | `env(safe-area-inset-*)` |
| `--mob-kb` | `var(--kb, 0px)`: the on-screen keyboard height |

- `--sat` / `--sab` are a fallback seam: if a WebView reports `env()` as 0, a
  native layer can publish the insets there.
- `--kb` is set on `<html>` by `mobile/viewport.rs` from `visualViewport`
  (`install_keyboard_tracking`). Values under 50 px are ignored (toolbar
  jitter). The flow action bar and the sheets add `--mob-kb` to their bottom
  padding, so the primary button stays above the keyboard.
- Text sizes in the phone stylesheets are in rem (1 rem = 16 px at the default
  size), so they follow the root font size. Bars, rows and buttons use
  `min-height`, so larger text grows them instead of clipping. The only fixed
  heights are shapes (progress bar, switch, check box, sheet handle, skeleton
  lines), the scrolling list panel and the virtual-list row (its height,
  `FILE_ROW_HEIGHT_PX`, drives the scroll maths; its two texts are one line
  each and ellipsized). Rules 16 and 17 below enforce this.

## 6. Native plugins and app commands

The webview never calls a plugin directly: every native call goes through an
app command in `tauri/src`, and the capability (`tauri/capabilities/
default.json`) grants no plugin permissions to the webview. `capabilities_lint`
fails if UI code starts calling `plugin:` commands or a permission is added.

`tauri-plugin-folder-picker`:

| Method | Purpose |
|--------|---------|
| `pick_folder` | System folder picker; Android returns a real filesystem path (or a readable refusal for `content://` and cloud-app folders); iOS saves a security-scoped bookmark |
| `folder_access_status` / `open_folder_access_settings` | Android "All files access" state and its settings page (always granted on iOS) |
| `restore_access` | iOS: reopen the saved bookmarks at launch |
| `media_roots` | Android: the primary storage root and the mounted removable volumes (SD cards), for the Photos & videos preset |
| `media_location_status` / `request_media_location` | Android 10+: the `ACCESS_MEDIA_LOCATION` state (`granted`, `not_asked`, `denied`, `blocked`, `not_applicable` below Android 10 and on iOS) and the one-time request; an "asked" flag in the plugin's preferences tells "not asked" from "blocked" |
| `open_app_settings` | Android: this app's App info page, where a refused permission can be turned on |

`tauri-plugin-cloudless-device` (Kotlin `CloudlessDevicePlugin.kt`, Swift
`CloudlessDevicePlugin.swift`):

| Method | Purpose |
|--------|---------|
| `open_file`, `share_file`, `share_text`, `show_folder` | Open or share a restored file (Android FileProvider, iOS Quick Look / share sheet), share text, open the restore folder (Downloads app / Files app) |
| `network_type` | `wifi`, `cellular`, `none` or `other` (Android ConnectivityManager, iOS NWPathMonitor with a 2 s timeout) |
| `device_info` | Model and OS version |
| `set_privacy_screen` | Android `FLAG_SECURE`; iOS covers the app-switcher snapshot |
| `copy_sensitive`, `clear_sensitive_clipboard` | Copy with the platform's sensitive flag and a timed clear that skips a newer copy |
| `set_keep_awake` | Keep the screen on (Android window flag, iOS `isIdleTimerDisabled`) |
| `scan_media_files` | Android: hand restored files to `MediaScannerConnection.scanFile` so Gallery and Google Photos list them; best effort, never fails, logs counts only |

App commands the phone UI uses on top of the shared ones: `get_platform`,
`get_app_info`, `get_network_type`, `pick_phone_folder`,
`folder_access_status`, `open_folder_access_settings`, `list_photo_folders`,
`media_location_status`, `request_media_location`, `open_app_settings`,
`default_restore_dir`,
`share_file`, `share_text`, `show_restore_folder`, `open_restored_file`,
`copy_sensitive_text`, `set_privacy_screen`, `set_keep_awake`,
`resolve_mobile_device`, `confirm_mobile_device`, `build_diagnostics_report`,
`take_previous_crash`. On desktop the phone-only commands report that the
feature is not available.

Behaviour worth knowing:

- Photos & videos (Android only, `mobile/screens/photos_card.rs`): a card on
  the Backups tab above Add folder. `list_photo_folders` returns the existing
  `DCIM`, `Pictures` and `Movies` folders of the primary storage and the DCIM
  folder of each SD card, each with a file count and size from a walk capped
  at 20,000 files (hidden entries skipped; a capped walk reads "More than
  20,000 items"). The folder rules are pure and host-tested in
  `tauri-plugin-folder-picker/src/media_folders.rs`; the preset rules
  (exclusion globs, labels, plan room, outcome) in `mobile/photos_preset.rs`.
  Each ticked folder becomes one normal backup config with the preset
  exclusions; the plan limit is checked first and the sheet names the
  folders that were not added. The card hides when every folder it would
  offer is already a backup folder of this phone, or when the phone has none
  of them (`photos_card_shown`): it lists the folders on each Backups visit
  while access is on, and stays while access is off. The all-files-access sheet is the shared
  `mobile/folder_access_sheet.rs`, also used by Add folder. iOS shows a
  one-line note instead of the card; desktop shows neither. Off Android
  `list_photo_folders` returns an empty list.

- Photo locations (Android 10+, `mobile/media_location.rs` and
  `mobile/media_location_watch.rs`): without `ACCESS_MEDIA_LOCATION`
  Android may hide the GPS tags of photos from the app, so the backed-up
  copy would lose them. The Photos & videos sheet asks once, after All
  files access, when "Back up these folders" is tapped, with the reason
  above the button; a refusal never blocks the backup. While it is refused
  the card and each preset folder row show "Photo locations may not be
  backed up" with Open settings (`open_app_settings`); the state is read
  again when the app comes back from Settings.
- Media scan after a restore (`tauri/src/restore_media_scan.rs`,
  `tauri-plugin-cloudless-device/src/media_scan.rs`): on Android, when a
  restore that wrote at least one file stops (any outcome), the app reads
  the job's completed files, keeps the ones under `/storage/...` that still
  exist and scans them in batches of 100. Files written by path are not
  in the MediaStore until scanned, so without it restored photos would not
  appear in the gallery apps. A failed scan is logged and never fails the
  restore. When a file went into a photo or video folder the result card
  says "Photos and videos you restored show up in Gallery and Google
  Photos within a minute."
- Original location on Android is turned off, with "This folder can't be
  reached on this phone right now.", while the backed-up folder can't be
  read (`check_folder_readable`); the conflict choice is the desktop's
  (default Keep both). Restored files get the restore time as their
  modified time: the restore engine does not set the original mtime.
- Keep-awake is held by the shell (`mobile/keep_awake.rs`), not by the Back up
  now screen: it is turned on when a run starts with the switch on, and turned
  off when the run stops (finished, failed, cancelled) or the shell unmounts
  (lock, sign out). Leaving the screen does not release it.
- The diagnostics report is built locally and shown in a preview; sending is
  off in this build (`DIAGNOSTICS_UPLOAD_ENABLED = false`).
- Functional-test builds (`e2e` feature) can report `android` or `ios` from
  `get_platform` with `CLOUDLESS_E2E_PLATFORM`, so the phone shell can be
  driven by the desktop test runner.

## 7. Lint rules

Source lints in `leptos_ui/src/ux_lint_tests.rs` (rules 1 to 11 apply to all
of `leptos_ui` and `shared_ui`). Phone rules:

| Rule | Checks |
|------|--------|
| 12 | No `upgrade_url`, `open_plan_page` or `LimitNote` under `mobile/` |
| 13 | No "computer" (any case) under `mobile/` except `mobile/copy.rs`; phone screens say device or phone |
| 14 | No desktop-only settings sections under `mobile/` (`AutoBackupSection`, the "Device ID" row, `UpdateSection`, `GcHistorySection`, `DisplayDensitySection`) |
| 15 | Every `<Sheet` has a `title=` |
| 16 | No px font sizes (or px `--mob-*-size` tokens) in `input-mobile.css` and `shared_ui/mobile.css` |
| 17 | No fixed `height` in those stylesheets outside `FIXED_HEIGHT_ALLOWED` (non-text shapes and the virtual-list row) |

Also: `leptos_ui/src/load_error_lint_tests.rs` (load sites show a failed load
with Retry), `tauri/src/capabilities_lint.rs` and
`tauri/src/command_args_lint.rs` (commands with multi-word arguments use
snake_case names).

## 8. How to test

Unit tests (all run in CI in the `ui-unit-tests` job of
`.github/workflows/unit-integration-tests.yml`):

```sh
cd rust
export SQLX_OFFLINE=true API_BASE_URL=http://localhost:9000
mkdir -p leptos_ui/dist leptos_ui/dist-mobile   # generate_context! needs them
cargo test -p shared_ui
cargo test -p leptos_ui --lib
cargo test -p leptos_ui --lib --features mobile
cargo test -p tauri-plugin-folder-picker
cargo test -p tauri-plugin-cloudless-device
cargo test -p cloudless_tauri --lib
cargo clippy -p leptos_ui --target wasm32-unknown-unknown -- -D warnings
cargo clippy -p leptos_ui --target wasm32-unknown-unknown --features mobile -- -D warnings
```

Decisions that depend on browser or native behaviour are kept in pure
functions (`NavState`, `HistorySync`, `FlowBack`, keep-awake `next`, the
sheet drag outcome, the restore and files models) so they can be tested on
the host. The native plugin code (Kotlin and Swift) is only exercised by a
real build.

Desktop unchanged check: rebuild `output.css` with the desktop command
(`npx tailwindcss -i ./input.css -o ./output.css --minify` in `leptos_ui`) and
compare it with the previous build.

## 9. Needs a real phone

None of these can be confirmed on the desktop host. Run them on an Android
phone with gesture navigation (Android 15) and on an iPhone with a notch or
Dynamic Island, unless an item names a platform.

### Build and bundling

- [ ] `cargo tauri android build` compiles the Kotlin of both plugins
      (`compileSdk 36`, `minSdk 28`) and the APK's web assets come from
      `dist-mobile` (the wasm contains `mobile-shell`).
- [ ] A full Xcode build compiles both Swift plugins; the IPA's web assets
      come from `dist-mobile`.
- [ ] The app starts on Android (a bad FileProvider `file_paths.xml` crashes at
      install or first use; check logcat for `Failed to find configured root`).

### Layout: safe areas, keyboard, text size, touch targets

- [ ] App bar, large titles and flow screens sit below the status bar and
      notch; the tab bar and bottom action bars clear the home indicator and
      gesture bar. If `--mob-safe-top` reads 0 on Android edge-to-edge, the
      `--sat` / `--sab` fallback needs a native publisher.
- [ ] Landscape: nothing under the notch side.
- [ ] With the keyboard open (sign-in, encryption password, device name, S3
      and SFTP forms, folder rename, Files search) the primary button stays
      visible and the focused field scrolls into view; `--kb` returns to 0
      when the keyboard closes. Note whether Android resizes the whole
      WebView instead (then `--kb` stays 0, which is fine).
- [ ] System text size at 130 % (Android font size, iOS Larger Text): labels
      are not clipped in the tab bar, list rows, buttons, sheets and the
      Files list rows. Note whether the WebView follows the system text size
      at all.
- [ ] Touch targets of at least 44 pt: tab bar, list rows, segmented control,
      app bar Sign out, Show/Hide, Resume, View report, Back up now, Cancel,
      Restore, Move to Bin, Open, Choose folder, Run Now, the on/off switch.
- [ ] Light and dark themes; System follows the phone's dark mode.
- [ ] System fonts (San Francisco / Roboto) in airplane mode, and no CSP font
      errors in the console.
- [ ] Small phone (iPhone SE, 320 pt wide): restore sheet, confirm summary,
      report filters and paging, diagnostics preview fit without clipping;
      long names and paths wrap.

### Back navigation

- [ ] Android back (button and gesture) on each tab: a sub-page pops, a tab
      root goes to Home, Home leaves the app. One press = one visible step,
      also after switching tabs and re-tapping a tab.
- [ ] Android back closes the top sheet first (restore, versions, confirm,
      diagnostics preview, then consent), one at a time.
- [ ] Android back on sign-in and setup: forgot password and sign-up return to
      sign-in; unlock in recovery-key mode returns to password mode; Storage
      returns to Device; Folder returns to Storage until the folder is saved.
      On the first screen (sign-in, unlock, the first setup step) back leaves
      the app. A typed password is never lost silently.
- [ ] Android back right after signing in or unlocking does not skip a step on
      Home (the hand-over from the flow screens to the tabs).
- [ ] Files: back goes up one folder level; from restore progress or the
      interrupted-restore screen it returns to the screen before.
- [ ] iOS edge swipe from the left edge goes back exactly one level, the same
      as the visible back button: closes an open sheet first, pops a pushed
      screen, does nothing on a tab root, runs a sign-in or setup screen's
      back. A swipe starting further in, or mostly vertical, does nothing.
- [ ] iOS: WKWebView's own back-forward swipe stays off (no blank page or
      history step from the system gesture).
- [ ] In-app back buttons do the same step as system back.

### Sheets and screen readers

- [ ] Drag the handle more than 80 px down from half height: closes. Up: full
      height. Smaller drags snap back. Scrim tap closes.
- [ ] VoiceOver / TalkBack read the sheet title as the dialog name, the handle
      as Expand/Shrink with its expanded state, and focus returns to the
      opener after closing.
- [ ] The tab bar is announced as a navigation landmark with the current tab;
      progress bars are announced with their name and value; radio choices
      (restore destination, "If file exists") with their state; the
      diagnostics tick as a checkbox and the About switch as a switch.

### Sign-in, setup and security-sensitive screens

- [ ] Recovery key Copy works; Android 13+ hides the clipboard preview, iOS
      uses `.localOnly` and a 60 s expiry; the timed clear works in the
      foreground (record the background case) and does not wipe a newer copy.
- [ ] Recovery key "Save to Files / share" opens the share sheet with the text
      and leaves no file behind; note whether iOS offers Save to Files for
      plain text.
- [ ] Privacy screen while the key is shown: Android blocks screenshots and
      blanks the recents preview; iOS covers the app-switcher snapshot. Off
      again after the flow ends, is cancelled, or after lock or sign out.
- [ ] Backgrounding unlock or the encryption-password screen clears the fields.
- [ ] Biometrics: unlock with Face ID, Touch ID, Android fingerprint and face;
      cancel and repeated failure fall back to the password; the offer
      appears once per account; no offer without enrolled biometrics; the
      Security label matches the hardware (check how Android fingerprint is
      reported).
- [ ] Device step: the prefilled name ("My Android phone" / the iOS name from
      the model idiom) is editable and never `mobile-device`; the keyboard
      does not autocapitalise or autocorrect it badly; a phone that was
      replaced can restore and can take its place back.
- [ ] S3 test and save over Wi-Fi and cellular; SFTP host-key confirmation.
- [ ] Airplane mode on each screen: the offline banner shows, actions fail
      with Retry, and Retry works after reconnecting.

### Folders and storage access

- [ ] Android "All files access": off → explainer sheet → Settings page (or
      the all-apps list) → back with access still off shows the denied note;
      with access on the picker opens next.
- [ ] Android picks: a Downloads subfolder is saved as its real path (note
      the document ids the phone produces); a cloud-app folder is refused
      with its message and no `content://` text; Documents root; SD card and
      USB drive paths work for backup.
- [ ] Android 9 and 10: picking and backing up shared storage works without
      `READ_EXTERNAL_STORAGE` being requested.
- [ ] iOS: pick in On My iPhone and iCloud Drive; force-quit and relaunch,
      then back up (access restored); move, rename or delete the folder and
      relaunch (stale bookmark refreshed or removed, the backup fails loudly).
- [ ] Quick folder chips (Documents, Pictures, Downloads) add the right paths.
- [ ] Photos & videos (Android): the card opens the access sheet when access
      is off and the folder sheet once it is on (also straight after
      allowing it in Settings); DCIM, Pictures and Movies are listed only
      when they exist, as "Camera", "Pictures" and "Movies"; an SD card's
      DCIM shows as "SD card camera" on Android 9-10 and 11+; counts and sizes match the Files app and the
      list appears quickly on a phone with a large camera roll; a folder
      already backed up shows "Already backed up"; with a plan at its folder
      limit the sheet names the folders not added; created rows are named
      Camera / Pictures / Movies (the same names as the sheet, no second
      label line), and folders added before keep their stored names; thumbnails, trashed and
      pending files are not backed up; once every listed folder is backed
      up (or on a phone with none of them) the card is gone, and with one
      still to add it stays; the sheet opens expanded with "Back up these
      folders" (and the location sentence) pinned at the bottom while the
      folders and storage scroll above it, at 360x640 and 390x844, light
      and dark, with 1 and 3 folders. iOS shows the one-line note.
- [ ] Photo locations (Android 10+): "Back up these folders" asks once for
      photo locations after All files access, with the reason shown above
      the button; refusing still creates the backups; the Backups folder list
      then shows ONE "Photo locations may not be backed up" notice above all
      folders (none inside the rows, Run Now stays in line), also after the
      card is gone; Open settings opens App info, and allowing it there
      removes the notice on return.
      Note whether the system shows a dialog at all, and whether it reads
      as "blocked" without `READ_MEDIA_IMAGES` (see the decisions file).

#### T-A-GPS: photo locations survive backup and restore

Run on Android 13, 14 and 15, once with photo locations allowed and once
refused (App info › Permissions).

1. Take a photo with location on in the camera app. Find it:
   `adb shell ls -t /sdcard/DCIM/Camera | head -1`.
2. `adb pull /sdcard/DCIM/Camera/<file> /tmp/gps/original.jpg`.
3. In CloudLess add the Camera folder with Photos & videos and run a backup.
4. Restore the file to `Download/CloudLess`, then
   `adb pull /sdcard/Download/CloudLess/<file> /tmp/gps/restored.jpg`.
5. `shasum -a 256 /tmp/gps/original.jpg /tmp/gps/restored.jpg`: the two
   sums must match when the permission is allowed.
6. `exiftool -gps:all /tmp/gps/original.jpg /tmp/gps/restored.jpg`: the
   restored copy has the same GPS tags. With the permission refused, write
   down whether the sums and tags differ (this answers whether All files
   access reads are redacted) and that the notice was shown.

#### T-A-PATH: restore to the original folder

1. Back up the Camera folder (T-A-GPS steps 1-3), note the sha256 of a
   photo, then delete it in the Files app (not in Google Photos' trash
   flow) so the original path is free.
2. Restore it with Original location: the file is back at
   `/sdcard/DCIM/Camera/<file>` with the same sha256 (`adb pull`, `shasum`).
3. Restore it again with Original location and Keep both: a renamed copy
   appears and the first one is untouched; repeat with Skip and Overwrite.
4. Within a minute both copies show in Gallery and Google Photos, and the
   result card shows the Gallery sentence; a restore to
   `Download/CloudLess` of a text file shows no sentence.
5. Note the modified time (`adb shell stat -c %y <path>`): expected to be
   the restore time, not the photo's.
6. Rename the Camera folder's parent away, or take the SD card out for an
   SD-card backup: Original location is off with "This folder can't be
   reached on this phone right now."

### Home, Backups and running a backup

- [ ] Running card in the background and back: progress, files line, time
      left, and the keep-open note matches what the OS does.
- [ ] Lock during a backup, unlock: cancelled headline with Resume; Resume
      skips files already backed up. Kill mid-backup and reopen: Resume, not
      "protected".
- [ ] Keep-awake: the screen stays on for the whole run with the switch on,
      also after leaving Back up now; the phone sleeps normally after finish,
      failure, cancel, lock or sign out.
- [ ] Network type: Wi-Fi starts directly; cellular shows the informational
      sheet; no network reports none with no sheet.
- [ ] Folder rows show protected counts that match desktop; the on/off switch
      asks before turning a folder off; a replaced phone shows no Run Now.
- [ ] Folder settings: rename above the keyboard, cleanup days with the
      numeric keyboard (1 to 3650), exclusion preview scrolls.
- [ ] Reports: thousands of rows scroll without blanking or jumping; the
      panel scroll doesn't fight the page; View report after a run opens it.

### Files and restore

- [ ] Android default restore folder `Download/CloudLess` is created and
      visible to other apps; a failed write stops the restore with a reason.
- [ ] iOS default restore folder appears in Files under On My iPhone.
- [ ] Original location is offered only on Android and only for this phone's
      folders, and writes back to the original path (T-A-PATH); it is off
      with its reason while the folder can't be read.
- [ ] Restored photos and videos appear in Gallery and Google Photos
      within a minute, also when the restore was cancelled part-way.
- [ ] Lost folder access: the interrupted-restore screen asks to choose the
      folder again; the same folder resumes, a different one shows the
      "can only continue in" message; iOS re-pick restores write access.
- [ ] Open a restored file (Android FileProvider viewer, iOS Quick Look); share
      it; a file outside the shareable folders shows the "outside the folders
      CloudLess can share" error.
- [ ] On restore complete, the folder button (Open in Files / Show in
      Downloads) is the primary action and Done the secondary; it opens the
      Files app at the restore folder (iOS) or the Downloads app (Android, on
      several vendors).
- [ ] Cancel restore shows the resumable result; another device's restore at
      the same time does not show in this phone's list.

### Settings and About

- [ ] Settings opens offline; each section shows its own loading or error.
- [ ] Storage: OAuth storages show "Managed on desktop"; expired OAuth storage
      is disabled with its note; add S3 and SFTP, replace S3 keys; reconnect
      from a failed backup opens Storage.
- [ ] Devices list starts with this phone; replace with this phone shows the
      consequences and asks to confirm.
- [ ] Account: lock while a backup or restore runs asks first; sign out asks
      first.
- [ ] About: version, channel, platform with OS version and model, short
      device id; Terms and Privacy open in the system browser and return.

### Diagnostics

- [ ] The log file has the level on each line and rotates.
- [ ] The report has the right version, channel, platform and model, an
      8-character device id, the failed backups, no paths, names, email,
      tokens or recovery key, no DEBUG lines, and the "older lines left out"
      marker on a long log.
- [ ] The preview text is monospace, wraps, scrolls inside the sheet and can be
      selected; the "Nothing is sent" line is visible on a small phone.
- [ ] Send shows the "isn't available in this build" toast and makes no
      network request.
- [ ] The consent sheet appears once after a failed backup (not after lock or
      cancel) and once after a crash of the previous run (not after a normal
      kill); "always send" survives a restart and still asks.
