# Recovery without CloudLess

"Recovery without CloudLess" lets you restore your backups with only your
**recovery key** and a copy of your storage, even if the CloudLess service is
gone. It is on by default for new accounts. You can turn it off at any time.

Words used here:

- **Recovery key**: the `CLRK-...` key you created in the app. It is the only
  other way to unlock your backup if you forget your encryption password.
- **Your storage**: the Google Drive, OneDrive, Dropbox, Amazon S3, SFTP or local folder
  where CloudLess keeps your backups.
- **Index**: a list of your backed-up files and versions, and where the
  encrypted pieces of each file are in your storage.

## What is written, and where

The desktop app writes these files to your own storage, next to your backups:

| File | What it is |
|------|------------|
| `recovery-v1-...` | The encrypted index. Up to three copies are kept; each update overwrites the oldest one. |
| `recovery-key-v1` | A copy of the key that encrypts your backups, locked with your recovery key. |
| `HOW-TO-RECOVER.txt` | Plain text that explains the files and how to restore. It holds no account, device, storage or file details. |

The index is written after a backup that stored something, after clean-up
(garbage collection), after you create a new recovery key, when you turn the
setting on, when you unlock the app and a storage has no index yet, and when
you press **Update now** in Settings › Security.

## Why

If CloudLess stops working, your backups are still in your storage, but the
list of files and the key to open them were kept by the CloudLess service.
These files put both in your storage, locked with your recovery key, so the
recovery tool can restore your files without the service.

## What your storage provider can see

The index and the key copy are encrypted on your computer before they are
uploaded. Your storage provider can still see that these files exist, their
size and when they change. From that it can tell roughly how many file
versions you have and when backups run. `HOW-TO-RECOVER.txt` is not
encrypted, but it contains only general instructions.

## Status in the app

Settings › Security › **Recovery without CloudLess** shows each storage this
computer backs up to:

| Status | Meaning |
|--------|---------|
| Ready | The index and the key copy were written. The storage can be restored without CloudLess, as of the last update. |
| Out of date | The last update failed. An older index is still in your storage and may miss recent backups. |
| Failed | Nothing usable was written yet. Recovery without CloudLess does not work for this storage. |
| Needs a recovery key | The index was written, but there is no recovery key to open it. Create one. |
| Not supported | Your CloudLess server does not support this yet. |
| Off | The setting is off. |
| Not written yet | This computer has not written anything to this storage yet. |

Only **Ready** means the storage can be restored without CloudLess.

## Turning it off and removing the files

- Turn it off in Settings › Security. CloudLess then stops writing the files
  from every computer of your account. Files already written stay in your
  storage.
- To delete them, press **Remove recovery data from storage** for that
  storage. This deletes only the files listed above. Your backups are not
  touched. If the setting is still on, CloudLess writes the files again, so
  use **Turn off and remove**, or turn the setting off first.
- Google Drive, OneDrive and Dropbox can keep old versions of deleted or changed files
  for a while, as part of their own version history or bin.

## Limits

- Protection starts after the first successful export. Until a storage shows
  **Ready**, it cannot be restored without CloudLess.
- It needs your recovery key. Without it, nothing in your storage can be
  opened. Keep the key somewhere other than the storage account that holds
  your backups, for example in a password manager or on a printed copy.
- The index is only as fresh as its last export. Files backed up after that
  are not in it.
- The recovery tool restores files. It does not restore permissions, file
  times, symbolic links or empty folders.

## Restoring with the recovery tool

1. Download your whole CloudLess folder (or bucket) from your storage.
2. Get `cloudless-recover`, the CloudLess recovery tool:

   - **Download it.** Open the repository's
     [Releases](https://github.com/trycloudless/cloudless/releases) page and
     take the newest release whose tag is named `recovery-cli-vX.Y.Z` (for
     example `recovery-cli-v0.1.0`). Other releases on that page, such as
     the app or the server, are not the recovery tool. Download the archive
     for your system and `SHA256SUMS`:

     | Archive | System |
     |---------|--------|
     | `cloudless-recover-<version>-linux-x86_64.tar.gz` | Linux, 64-bit Intel/AMD |
     | `cloudless-recover-<version>-linux-aarch64.tar.gz` | Linux, 64-bit Arm |
     | `cloudless-recover-<version>-macos-universal.tar.gz` | macOS 11 or newer, Apple silicon and Intel |

   - **Check it.** Compare the checksum and verify the build attestation as
     described in
     [Download and check a release](recovery-cli.md#download-and-check-a-release).
     The macOS binary is not signed or notarised; see
     [macOS: the binary is not signed](recovery-cli.md#macos-the-binary-is-not-signed)
     for how to start it.
   - **Or build it from source.** With [Rust](https://rustup.rs/) installed:

     ```
     cargo install --git https://github.com/trycloudless/cloudless --tag recovery-cli-v<version> recovery_cli --locked
     ```

     If there is no `recovery-cli-v` release yet, leave out
     `--tag recovery-cli-v<version>` to build the current source. See
     [Build from source](recovery-cli.md#build-from-source).

3. Run:

   ```
   cloudless-recover list    --from <downloaded folder>
   cloudless-recover restore --from <downloaded folder> --out <new folder>
   ```

   The tool asks for your recovery key.

The full guide, with download steps per storage, all options and
troubleshooting, is in [recovery-cli.md](recovery-cli.md).
