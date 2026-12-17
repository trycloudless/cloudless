# Fresh-Device Restore Checklist (manual)

> Last updated: 2026-12-05 (updated for the recovery-key UX work (UX-2) and "Replace a
> computer" (DEV-1) on branch `agent/DEP-1-dependabot` at 03ef604 plus the DEV-1 UI commit;
> first written against `main` at b4975c5, desktop app 0.6.0)

This checklist proves that a user who loses their computer can install CloudLess on a
new machine, sign in, unlock, and get back **byte-identical** files, using either the
encryption password or the recovery key. Follow it top to bottom on:

- **(a)** a clean macOS machine or VM, and
- **(b)** a clean Linux VM.

Each step has an expected result and a pass/fail box. Fill in the
[results table](#8-results-table) at the end. The hash checks use
[`scripts/restore-hash-manifest.sh`](../../scripts/restore-hash-manifest.sh).

Every UI label quoted here was checked against the source code on the date above.
Steps that can only be confirmed on a real machine are tagged.

## Tags used in this document

| Tag | Meaning |
|-----|---------|
| **[RISK]** | This step can damage existing backups, keys or files. Read the warning first. |
| **[GAP]** | The app cannot do what this step needs, or does something unexpected. Code references are given. Record what you see. |
| **[REAL-MACHINE]** | Cannot be verified from code; only a real run shows the answer. Write what you observe in the Notes column. |

---

## 0. Safety rules (read first)

1. **Use a dedicated test account** (a new email address used for nothing else) and
   **dedicated test storage**: an empty S3 bucket and/or a Google account whose Drive
   holds nothing you care about. Never run this against your real account. Several steps
   change keys and passwords for the whole account (section 6), and step 4.3 retires a
   device on the account.
2. **Use generated test data only** (section 2.1). Never point a test backup or restore at
   a folder holding real files.
3. **Restore only into a new, empty folder** via "Custom path". Do not pick "Original
   location" or "Downloads folder" (see step 5.4).
4. **The original device must be idle** during the restore. Quit CloudLess there from the
   tray menu ("Quit") once the backup is done. Two devices touching the same chunk on the
   same storage at the same moment can leave it unrestorable
   (`docs/engineering/known_issues.md:71-76`).
5. **Do not enable biometric unlock** on either machine during the test. It adds a
   keychain item that the checks in section 7 expect to be absent.
6. Treat the recovery key and the encryption passwords as real secrets even for the test
   account. Do not paste them into tickets, chat or screenshots. Delete
   `cloudless-recovery-key.txt` from Downloads at the end (section 9).

---

## 1. Prerequisites

### 1.1 Which build to use

There is **no installable desktop build in the repository today**: `.github/workflows/`
only holds test workflows, and nothing builds, signs or publishes a `.dmg`, `.deb` or
`.AppImage`. The tester must **build from source**, on each machine, from the **same commit**
with the **same build variables** (README, "Building from Source › Tauri desktop app"):

| Variable | When | Notes |
|----------|------|-------|
| `API_BASE_URL` | compile time, required | Read with `env!` (`rust/tauri/src/lib.rs:18-19`); can also be overridden at runtime. Must be reachable from both machines. |
| `GOOGLE_CLIENT_ID` | compile or run time | Needed only for the Google Drive run. Use your own OAuth "Desktop app" client (README explains how). |
| `GOOGLE_CLIENT_SECRET` | compile time | README is inconsistent: one place says "no client secret needed", the build block says "required by Google for Desktop app clients". Set it if your Google client has one. |
| `ONEDRIVE_CLIENT_ID` | compile time | Not used by this checklist. |
| `DROPBOX_APP_KEY` | compile or run time | Not used by this checklist (Dropbox is a preview). |

Do not commit these values. Put them in your shell or in `rust/tauri/.env` (git-ignored).

Toolchain (README "Prerequisites"): Rust ≥ 1.80, `trunk` 0.21.14, Node.js ≥ 18,
`rustup target add wasm32-unknown-unknown`, plus the Tauri CLI (`cargo tauri …`; not listed
in the README). Linux also needs the WebKitGTK and appindicator development packages; CI
installs `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev`
(`.github/workflows/functional-tests.yml:48-52`).

Build with `cargo tauri build` (output in `rust/tauri/target/release/bundle/`) or run with
`cargo tauri dev`. **[REAL-MACHINE]** `tauri.conf.json` sets
`"createUpdaterArtifacts": true`, which may make `cargo tauri build` fail without an
updater signing key. If it does, note it and use `cargo tauri dev` for this test. The
build is unsigned and not notarized, so expect a macOS Gatekeeper prompt for a bundled app.

> Building on the "fresh" machine means it is not perfectly fresh (Rust, Node, the repo
> checkout). That is fine for this test: no CloudLess app data exists until the app first
> runs. Section 3.1 checks that.

### 1.2 Which server and account

After unlock on a machine the account does not know yet, the desktop app shows a device
step (step 4.3). **An account limited to one computer** must replace the original
computer with the fresh one: the old computer stops backing up, its folders are paused,
and its backups stay restorable from the new one. The account's `replace_cooldown_days`
capability limits how often a computer can be replaced
(`rust/api_server/src/core/local_device/application.rs`, `POST /api/local_device/replace`).

**Main path: a test account on a server with `LIMITS_MODE=fixed`, `LIMIT_MAX_DEVICES=1`
and `LIMIT_REPLACE_COOLDOWN_DAYS=30`** (as `run-functional-test.sh` and CI start it). This
is the real situation of a user who lost their only computer. Alternatives, which skip the
"must replace" case:

- a self-hosted or local API server with `LIMITS_MODE=unlimited` (the default; README "API
  server" and "Self-Hosting"; unlimited devices; the device step then offers "Set up as a
  new computer" as well), **or**
- a test account whose capabilities allow more than one computer.

With a 30-day cooldown a test account can replace a computer only once a month. Use a
new test account per run.

On a VM, `localhost` is the VM itself: point `API_BASE_URL` at an address both machines can
reach, and have the server listen on it.

### 1.3 Machines

| Role | Requirement |
|------|-------------|
| Original device | Any macOS or Linux machine you can install the build on. |
| Fresh device (a) | A clean macOS machine or VM. Take a VM snapshot before step 3.1. |
| Fresh device (b) | A clean Linux VM (desktop session, e.g. GNOME). Take a snapshot before step 3.1. |

**Must be a different machine, not a new user account on the same machine.** The device is
identified by `machine_uid` (`rust/tauri/src/commands.rs:321-355`), so a second user
account on the same computer, or a cloned Linux VM with the same `/etc/machine-id`, is
treated as the *same* device and the test proves nothing. On a cloned Linux VM, regenerate
`/etc/machine-id` before first launch.

### 1.4 Prerequisite checks

**1.4.1** Run the helper's self-test on each machine: `scripts/test-restore-hash-manifest.sh`
- Expected: last line `N passed, 0 failed (…)`, exit status 0.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**1.4.2** App builds and opens on the original device.
- Expected: the CloudLess window opens on the login screen ("Welcome Back").
- [ ] Pass [ ] Fail

**1.4.3** API server reachable from every machine (e.g. `curl -sS "$API_BASE_URL"` returns
any HTTP response rather than a connection error).
- [ ] Pass [ ] Fail

---

## 2. Original device: prepare data and back up

Run this section once per storage provider (S3, then Google Drive), each time with a
**new test account**, because the first-run wizard connects exactly one storage.

**2.1 Generate test data.**
```bash
mkdir -p ~/cloudless-restore-test
scripts/restore-hash-manifest.sh generate ~/cloudless-restore-test/source
```
- Expected: `Generated test data in …`. The folder holds 17 files: an empty file, a small
  text file, a 64 KiB binary, an exactly-4 MiB file, a 9 MiB+ multi-chunk file (chunks are
  4 MiB, `BACKUP_CHUNK_SIZE` in `rust/core/src/adapters/fixed_size_chunker.rs`), nested folders, names with
  spaces, accented / Japanese / Cyrillic / emoji names, a hidden file, a leading-dash name,
  a 755 script and a 600 file. The command refuses a non-empty folder.
- [ ] Pass [ ] Fail

**2.2 Record the expected manifest** (outside the source folder).
```bash
scripts/restore-hash-manifest.sh manifest ~/cloudless-restore-test/source ~/cloudless-restore-test/expected.manifest
```
- Expected: `Wrote …: 17 files, 0 empty directories`. Copy `expected.manifest` to the fresh
  machines (USB, `scp`, etc.).
- [ ] Pass [ ] Fail

**2.3 Sign up.** Click "Sign Up", fill "Name", "Email", "Password", click "Sign Up".
Enter the code at "We sent a 6-digit code to …" in "Verification Code" and click "Verify
Email". If shown, accept "Before you continue" with "I Accept".
- Expected: the setup wizard opens with the step indicator "Encryption, Recovery key,
  Device, Storage, Backup" on "Set Encryption Password".
- [ ] Pass [ ] Fail

**2.4 Set the encryption password and save the recovery key.** **[RISK]** Enter a
password (at least 12 characters, `api_types::encryption::validate_new_encryption_password`),
re-enter it ("Re-enter your password") and click "Continue". Write the password down for
the test.
- Expected: the button shows "Securing..." and the wizard moves to "Save Your Recovery
  Key". Click "Copy to Clipboard" or "Download .txt", tick both "I understand that
  CloudLess cannot recover this key." and "I understand that CloudLess cannot reset my
  encryption password.", click "I've saved it, continue", paste the key at "Type your
  recovery key to confirm you saved it correctly." and click "Confirm and save". Expect
  "Recovery key saved", then "Done".
- Then the wizard moves to the Device step ("Register Device"): keep the default "Device
  Name" or type one, then continue.
- Keep the `CLRK-…` key for section 6. Nothing is stored on the server until "Confirm and
  save" (`components/recovery_key_flow.rs`), so cancelling leaves the account as it was.
- [ ] Pass [ ] Fail

**2.5 Connect storage.** On "Choose backup storage":
- **S3 run:** pick "Amazon S3", fill "Storage Name", "Access Key", "Secret Key", "Region",
  "Bucket" (the empty test bucket), click "Test Connection", then "Continue".
- **Google Drive run:** pick "Google Drive", click "Connect Google Drive", approve the
  consent page in the browser with the test Google account (scope `drive.file`), return to
  the app.
- Then on the backup step click "Choose Folder", select `~/cloudless-restore-test/source`
  and click "Complete Setup". (Default config name "Default Backup".)
- Expected: the Dashboard opens. Settings › Storage lists the storage.
- [ ] Pass [ ] Fail

**2.6 Recovery key in Settings (check only).** A new account already saved its key in
step 2.4, so do **not** create another one. Open Settings › Security and look at the
"Recovery Key" row.
- Expected: the row shows a saved key and offers "Replace Recovery Key". Do not click it:
  replacing invalidates the key from step 2.4 once the new one is confirmed. (Old G4 is
  fixed: opening the dialog no longer replaces the key; only "Confirm and save" does.)
- [ ] Pass [ ] Fail

**2.7 Run the backup.** Dashboard › "Quick Actions" › "Backup" next to the config.
- Expected: the button shows "Running..." then returns; "Backup History" shows a
  completed run. Files › config card › file list shows 17 files (use "Load More" if
  present).
- [ ] Pass [ ] Fail

**2.8 Stop the original device.** Tray menu › "Quit".
- Expected: the app process exits (closing the window only hides it,
  `rust/tauri/src/lib.rs:38-42`).
- [ ] Pass [ ] Fail

---

## 3. Fresh device: install and sign in

**3.1 No leftover app data.** Before first launch:
```bash
# macOS
ls -la ~/Library/Application\ Support/cloudless ~/Library/Application\ Support/com.cloudless.app 2>&1
security find-generic-password -s com.cloudless.app.biometric 2>&1 | head -1
security find-generic-password -s app.cloudless.biometric 2>&1 | head -1   # older builds
# Linux
ls -la ~/.local/share/cloudless ~/.local/share/com.cloudless.app 2>&1
```
- Expected: "No such file or directory" for each folder; on macOS the `security` command
  says the item could not be found. (Data dir from `dirs::data_local_dir()`, overridable
  with `CLOUDLESS_DATA_DIR`, `rust/tauri/src/account_state.rs`.)
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**3.2 Install / launch** the build from section 1.1.
- Expected: the window opens on "Welcome Back" / "Log in to manage your private backups".
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**3.3 Sign in** with the test account: "Email", "Password", "Log In".
- Expected: "Logging in..." then the **"Unlock Encryption"** screen ("Enter your
  encryption password to access your data"). No setup wizard (the account already has
  encryption set up, `auth/login_form.rs:99-111`).
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

---

## 4. Fresh device: unlock, device, storage

**4.1 Unlock with the encryption password.** Type it in "Encryption Password", click
"Unlock".
- Expected: "Unlocking..." then the device step of step 4.3 (the fresh machine is unknown
  to the account). No "Unlock with Biometrics" button (only shown when biometrics are
  available *and* enabled on this machine; never on Linux).
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**4.2 Wrong password is refused** (optional, do it before 4.1 if you want): a wrong
password keeps you on "Unlock Encryption" with an error.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**4.3 Replace a computer.** **[RISK]** (retires the original device on the account; test
account only). After unlock the device step appears
(`components/setup/device_registration.rs`, `ReplaceComputerStep`):
- One-computer limit (main path): heading **"Replace a computer"**, intro "Your plan covers the
  computers you already have. To back up this one, choose the computer it replaces. …".
  There is no "Set up as a new computer" button.
- Room for another computer (`LIMITS_MODE=unlimited` or a higher `LIMIT_MAX_DEVICES`): heading **"New computer?"**
  with a "Set up as a new computer" button as well. For this test, still replace.
- "Name for this computer" is prefilled with the hostname; keep it or type a name.
- The original computer is listed as a card (its name, platform, a masked id, "Added …",
  "Last backup …"). Click **"This computer replaces it"** on it.
- The dialog **"Replace {old name} with this computer?"** says the old computer will stop
  backing up, its folders will be paused, its backups are kept, and the plan may limit how
  often a computer can be replaced. Click **"Replace computer"**.
- Expected: the Dashboard opens. Settings › Storage › Devices lists the fresh machine with
  "This device" and the original with "Replaced on {date}".
- Optional: "Sign out" on the step returns to the login screen without changing anything.
- **[REAL-MACHINE]** On an account that already replaced a computer inside the cooldown,
  "Replace computer" shows the server's `limit_reached` message inside the dialog (it must
  not name a plan or price); record the text.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**4.4 Folders of the replaced computer.** Go to Files.
- Expected: the original folder's card ("Default Backup", with the abbreviated source path)
  is listed **without** the "This device" badge and with the line **"{old name}
  (replaced)"**, which shows which computer it came from. Settings › Backups shows the
  same folder with "Device: {old name}", a "Replaced on …" badge and "Computer replaced —
  restore only" instead of a run button. (Old G2 and G10 are fixed.)
- Adding a new folder on the fresh machine works (Settings › Backups › "Add Folder to Protect",
  then "Run Now"); remove it again afterwards so section 5 still sees 17 files in "Default
  Backup".
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**4.5 Storage reconnect.** Settings › Storage.
- Expected: the storage from step 2.5 is listed, with no "Auth Expired" badge. Credentials
  are stored encrypted on the server and decrypted after unlock, so **no reconnect is
  needed** on a fresh device.
- If Google Drive shows "Auth Expired" ("Your Google Drive authorization has expired.
  Please reconnect using the same account to prevent restore failures."): click
  "Reconnect Google Drive" and sign in with the **same** test Google account.
- **[GAP]** There is no reconnect or edit-credentials action for S3; the reconnect button
  is only offered for expired OAuth storage (`settings_view.rs:2807`).
- **[REAL-MACHINE]** Google Drive token refresh with a build made from a different OAuth
  client than the original device is untested. Use the same client ID on both machines.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

---

## 5. Fresh device: restore and compare

**5.1 Prepare an empty destination.**
```bash
mkdir -p ~/cloudless-restore-test/restored
```
- [ ] Pass [ ] Fail

**5.2 Open the files.** Files › "Default Backup" card. Use "List" view.
- Expected: 17 files. Hidden system files (e.g. `.DS_Store`, `.git`, `node_modules`) are
  hidden by default ("System files" toggle, `files_view.rs:1164`); the generated data has
  none, so the count is 17 either way.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**5.3 Select everything.** Tick the select-all checkbox.
- Expected: "17 selected". Note: select-all only covers loaded rows (50 per page,
  `rust/api_types/src/remote_file_version.rs:73`); for larger folders click "Load More"
  until all are loaded, or use the folder "Restore" button in "Folder" view.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**5.4 Choose the destination.** **[RISK]** Click "Restore". In "Restore Files":
- pick **"Custom path"**, click "Browse" and choose `~/cloudless-restore-test/restored`;
- for "If file exists" pick **"Skip existing"** (the folder is empty, so nothing is skipped);
- click "Review & Restore", check "Files" = 17 and "Destination", then "Confirm & Restore".
- Why not the others: "Original location" is only offered on the device that made the
  backup (`main_layout/restore_modal.rs:316-327`); the default on a fresh device,
  "Downloads folder", writes the files **loose into Downloads** with no subfolder
  (`rust/core/src/applications/restore/restore_job.rs:1012-1022,1036-1087`), mixing them
  with your downloads. "Overwrite" (the default) replaces existing files without undo
  ("Existing files at the destination will be overwritten. This cannot be undone.").
- Expected: progress banner "Restore: … — x / y files", then "Restore completed — 17 files".
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**5.5 Compare hashes.**
```bash
scripts/restore-hash-manifest.sh manifest ~/cloudless-restore-test/restored ~/cloudless-restore-test/restored.manifest
scripts/restore-hash-manifest.sh compare ~/cloudless-restore-test/expected.manifest ~/cloudless-restore-test/restored.manifest
echo "exit=$?"
```
- Expected: `Missing: 0  Extra: 0  Different: 0`, `RESULT: MATCH`, `exit=0`. Expect two
  informational `MODE` lines (`permissions/executable.sh 755 -> 644`,
  `permissions/private.txt 600 -> 644` with a 022 umask). Any MISSING, EXTRA or
  DIFFERENT line is a **fail**: paste the output into Notes.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**5.6 File permissions and ownership of restored files.**
```bash
ls -la ~/cloudless-restore-test/restored ~/cloudless-restore-test/restored/permissions
```
- Expected: every file is owned by you; modes are your umask defaults (e.g. 644).
  **[GAP]** CloudLess does not restore permission bits, modification times, owners, extended
  attributes, symlinks or empty folders: there is no `set_permissions` / mtime call in
  the restore path, and only regular files are backed up
  (`rust/core/src/applications/backup/filesystem_scan.rs:297-299`). A file that was 600
  on the original comes back 644 (readable by other local users), and executables lose
  their execute bit. Record it; it is a known limitation, not a test failure.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**5.7 The replaced computer comes back** (on the original device; only after step 4.3
replaced it). Quit CloudLess on the fresh machine first (section 0, rule 4). Launch
CloudLess on the original device, sign in and unlock.
- Expected: the device step shows **"This computer was replaced by {fresh name} on
  {date}."** and "This computer was replaced by another computer, so it can't back up any
  more. Its backups are kept and can still be restored.", with **"Browse and restore
  files"**, **"Make this my computer again"** (only while the fresh machine is the active
  replacement) and **"Sign out"** (`RetiredComputerStep`).
- Click "Browse and restore files": the app opens in restore-only mode with a banner
  carrying the same message and a hint to Settings › Storage › Devices. Dashboard "Quick
  Actions", Settings › Backups ("Computer replaced — restore only") and the auto-backup
  switch do not start a backup; backups started from the tray menu and the scheduler are
  refused as well (`AppState::restore_only`, `rust/tauri/src/commands.rs`).
- Restore one file into a new empty folder ("Custom path", as in 5.4): it completes.
- Do **not** click "Make this my computer again" unless you mean to continue the test from
  the original device: it replaces the fresh machine in turn (and counts against the
  replace cooldown). If you do: its folders stay paused until you turn them back on in
  Settings › Backups.
- **[REAL-MACHINE]** Whole step: the retired-device screen, restore-only mode and the tray
  refusal have unit tests only.
- [ ] Pass [ ] Fail

---

## 6. Recovery key path (from a clean state)

This repeats the restore using the recovery key instead of the password.

> **[RISK]** Recovering **forces a new encryption password** for the whole account. After
> step 6.4 the old password stops working **on every device**, including the original one
> (`rust/core/src/applications/user/application.rs:131-146`). The recovery key itself stays
> valid. Only do this on the test account.

**6.1 Return to a clean state.** Preferred: revert the fresh VM to the snapshot taken in
1.3, then rebuild/install as in 3.2. Otherwise: tray › "Quit", then delete the app data
and the previous restore:
```bash
# macOS
rm -rf ~/Library/Application\ Support/cloudless ~/Library/Application\ Support/com.cloudless.app ~/cloudless-restore-test/restored ~/cloudless-restore-test/restored.manifest
# Linux
rm -rf ~/.local/share/cloudless ~/.local/share/com.cloudless.app ~/cloudless-restore-test/restored ~/cloudless-restore-test/restored.manifest
```
"Sign out" in the sidebar now forgets the unlocked key, the login tokens and the device
cache (`sign_out`, `rust/tauri/src/commands.rs`), but it leaves the app data folder, so it
is still not a clean state. Quit the app.
- Expected: re-running the commands in 3.1 shows no CloudLess folders.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.2 Sign in** as in 3.3.
- Expected: "Unlock Encryption".
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.3 Recover.** Click "Forgot password? Use Recovery Key". On "Recovery
Key" ("Enter your recovery key to unlock your encryption") paste the key from step 2.4
(`CLRK-…`) and click "Recover".
- Expected: "Recovering..." then **"Set New Password"** ("Recovery successful. Please set
  a new encryption password."). There is no way to skip this screen.
- A wrong key keeps you on "Recovery Key" with an error (optional check).
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.4 Set the new password.** **[RISK]** Fill "New Password" and "Confirm Password",
click "Set Password & Continue".
- Expected: the Dashboard opens. This machine is already this account's computer after
  step 4.3, so no device step appears. If you reverted the VM, the machine has the same
  `machine_uid` and is recognised the same way.
- The same 12-character rule as first-time setup applies
  (`validate_new_encryption_password`, `auth/unlock_form.rs`); a shorter password is
  refused. Write down the new password. (Old G5 is fixed.)
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.5 Restore** exactly as in 5.1-5.4 into a new empty `~/cloudless-restore-test/restored`.
- Expected: "Restore completed — 17 files".
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.6 Compare hashes** exactly as in 5.5.
- Expected: `RESULT: MATCH`, `exit=0`.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**6.7 Old password is dead, new one works** (on the original device, after this run).
Launch, sign in, try the **old** encryption password, then the **new** one.
- Expected: old password refused; new password unlocks. **[REAL-MACHINE]** if the original
  device was still running and unlocked, it keeps working until it is quit, because the key
  is held in memory.
- [ ] Pass [ ] Fail

---

## 7. Keychain and local-file checks (both fresh devices)

CloudLess keeps the login tokens and the unlocked key **in memory only**. Storage
credentials are encrypted with your key and kept on the server. The only keychain use is
the optional biometric unlock (`tauri-plugin-biometry`, one item per signed-in account
named "biometric_key.<account hash>" under "com.cloudless.app.biometric", see
`rust/tauri/src/biometric.rs`; older builds used "biometric_key" under
"app.cloudless.biometric", which is removed on upgrade); there is no Linux keychain
backend for it.

**7.1 macOS keychain** (after 5.x, biometrics not enabled). Open Keychain Access, search
"cloudless"; and run `security find-generic-password -s com.cloudless.app.biometric`
and `security find-generic-password -s app.cloudless.biometric`.
- Expected: no CloudLess item; the command reports it could not be found.
  **[REAL-MACHINE]** confirm the exact service name the biometry plugin uses if an item
  does appear after enabling biometrics.
- [ ] Pass [ ] Fail

**7.2 Linux keychain.** Settings › Security has no "Biometric Unlock" row (shown only when
hardware is available, `settings_view.rs:3028`) and the unlock
screen had no "Unlock with Biometrics" button. Optionally check Seahorse (Passwords and
Keys) for CloudLess entries.
- Expected: none.
- [ ] Pass [ ] Fail

**7.3 Local app files and permissions.**
```bash
# macOS
ls -laR ~/Library/Application\ Support/cloudless ~/Library/Application\ Support/com.cloudless.app
# Linux
ls -laR ~/.local/share/cloudless ~/.local/share/com.cloudless.app
```
- Expected: `accounts/<user id>/local_index.db` (plus `-wal`/`-shm`, and `local_index.lock`)
  for each account that has backed up, and small plugin `.json` files, all owned
  by you and **not writable by group or others**. No file contains keys or passwords.
  **[GAP]** The app sets no restrictive modes itself (no `chmod`/0600 anywhere), so modes
  follow your umask (often 755/644). `local_index.db` holds **plaintext absolute paths** of
  backed-up files, readable by other local users if your home folder allows it. Record
  the modes you see.
- macOS: [ ] Pass [ ] Fail   Linux: [ ] Pass [ ] Fail

**7.4 Recovery key file.** If you used "Download .txt", check
`ls -la ~/Downloads/cloudless-recovery-key.txt`.
- Expected: owned by you. It is a plaintext secret: move it to your password manager and
  delete it (section 9).
- [ ] Pass [ ] Fail

---

## 8. Results table

Use one row per run. "Original → Fresh" is the OS pair (e.g. macOS → Linux).

| Run | Original → Fresh | Storage | App commit | 1.4 | 2.x backup | 3.x sign in | 4.1 unlock | 4.3-4.4 replace | 4.5 storage | 5.4 restore | 5.5 hashes | 5.6 perms | 5.7 old computer | 6.3-6.4 recovery | 6.6 hashes | 6.7 old pw | 7.x keychain/files | Notes |
|-----|------------------|---------|------------|-----|-----------|-------------|-----------|-----------------|-------------|-------------|-----------|-----------|------------------|------------------|-----------|-----------|-------------------|-------|
| 1 | → macOS | S3 | | | | | | | | | | | | | | | | |
| 2 | → Linux | S3 | | | | | | | | | | | | | | | | |
| 3 | → macOS | Google Drive | | | | | | | | | | | | | | | | |
| 4 | → Linux | Google Drive | | | | | | | | | | | | | | | | |

Tester: ______ Date: ______ Server (self-hosted/hosted, LIMITS_MODE): ______

---

## 9. Clean-up

1. Delete `~/Downloads/cloudless-recovery-key.txt` and the `~/cloudless-restore-test`
   folders on every machine.
2. Quit CloudLess and delete the app data folders (6.1 commands) on the fresh machines, or
   discard the VMs.
3. **[RISK]** Empty the test bucket / test Drive folder **only** if it is the dedicated test
   storage from section 0.

---

## 10. Known gaps found while writing this checklist

Status as of 2026-12-05: G2, G3, G4, G5, G6 and G10 are **fixed** (UX-2 and DEV-1);
G12 is partly covered.

| # | Gap | Where |
|---|-----|-------|
| G1 | No installable desktop build or release workflow; testers must build from source. | `.github/workflows/` (test workflows only) |
| G2 | **Fixed (DEV-1).** No device-selection step on desktop; unlock silently creates a device for the machine. Now an unknown machine gets the "New computer?" / "Replace a computer" step. The step relies on the server answering 404 for a machine id with no device (`POST /api/local_device/get`); that lookup answered 500 until REL-9. | `leptos_ui/src/components/auth/unlock_form.rs:157-240`, `tauri/src/commands.rs:321-355` |
| G3 | **Fixed (DEV-1).** One-computer limit: a replacement machine is refused at unlock, so the user cannot restore; no API to remove a device. Now the new machine replaces the old one (`POST /api/local_device/replace`, how often is limited by the account's `replace_cooldown_days`). | `api_server/src/core/local_device/application.rs:43-75`, `api_server/src/web/routes/local_device_route.rs:14-21` |
| G4 | **Fixed (UX-2).** Opening "Show Recovery Key" generates and stores a new key, invalidating the saved one, even on cancel. Now nothing is stored until "Confirm and save". | `leptos_ui/src/components/main_layout/settings_view.rs:3268-3270`, `tauri/src/commands.rs:2239-2257`, `core/src/applications/user/application.rs:84-100` |
| G5 | **Fixed (UX-2).** Password set after recovery needs only 8 characters (setup needs 12 + complexity). Both now use `validate_new_encryption_password`. | `leptos_ui/src/components/auth/unlock_form.rs:330-338`, `leptos_ui/src/components/setup/encryption_setup.rs:7` |
| G6 | **Fixed (UX-2).** "Sign Out" does not clear the unlocked key, tokens or device cache; only quitting does. Now `sign_out` forgets them (app data folder stays). | `leptos_ui/src/components/main_layout/sidebar.rs:62-66`, `tauri/src/lib.rs:38-42` |
| G7 | Restore does not keep permission bits, mtimes, symlinks or empty folders; 600 files come back 644. | `core/src/applications/backup/filesystem_scan.rs:297-299`; no permission/mtime call in `core/src/applications/restore/` |
| G8 | "Downloads folder" restore writes files loose into Downloads (no subfolder). | `core/src/applications/restore/restore_job.rs:1012-1022,1036-1087` |
| G9 | No reconnect / edit-credentials action for S3 storage. | `leptos_ui/src/components/main_layout/settings_view.rs:2807` |
| G10 | **Fixed (DEV-1).** Config cards from other devices do not say which device they came from. Now replaced computers' folders show "{name} (replaced)" in Files and "Device: {name}" in Settings › Backups. | `leptos_ui/src/components/main_layout/files_view.rs:731-790` |
| G11 | App data files get umask-default modes; `local_index.db` stores plaintext paths. | `tauri/src/account_state.rs`, `core/src/adapters/account_local_index.rs` (no chmod anywhere) |
| G12 | **Partly covered.** Cross-device restore and Google Drive have no automated E2E coverage. The integration test `e2e_replace_device_with_limits_restore` (`core/tests/e2e_backup_restore.rs`) covers replace + cross-device restore on local storage; Google Drive and the desktop UI still have none. | `docs/engineering/functional-tests-list.md` |

## Appendix: the hash helper

`scripts/restore-hash-manifest.sh` uses only stock macOS / Linux tools (bash 3.2+, `find`,
`sort`, `awk`, `stat`, `sha256sum` or `shasum`).

| Command | What it does | Exit |
|---------|--------------|------|
| `manifest [--skip-name NAME]… <folder> <out>` | SHA-256, size and mode of every regular file (and each empty folder), sorted. Read-only; refuses an output path inside the folder or an existing output file. | 0 ok, 2 empty folder, unreadable entry, or a name containing tab/newline |
| `compare [--strict-mode] <expected> <actual>` | Lists MISSING, EXTRA and DIFFERENT (hash/size) paths. Mode changes are informational unless `--strict-mode`. | 0 match, 1 mismatch, 2 bad/empty manifest |
| `generate <folder>` | Writes the 17-file test set used above. Refuses a non-empty folder. | 0 ok, 2 refused |

Symlinks are skipped with a warning (the app follows them at backup time, so a link can
never compare equal). File names are compared byte for byte: a name stored in a different
Unicode normalization (NFC vs NFD) shows up as one MISSING plus one EXTRA. The generated
data uses NFC names so this does not happen. `scripts/test-restore-hash-manifest.sh` is
the helper's self-test, including checks that a changed byte, a truncated multi-chunk file,
a missing file, an extra file, a rename and a lost empty folder are all detected.
