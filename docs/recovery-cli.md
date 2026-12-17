# Recovering files without CloudLess: `cloudless-recover`

`cloudless-recover` restores your CloudLess backups from a copy of your storage
folder with only your **recovery key**. It does not need the CloudLess service,
an account login or the desktop app, and it never uses the network.

Use it when the CloudLess service is not available, or to check that your
backups can be recovered.

The recovery data it reads is written to your storage by the desktop app when
**Recovery without CloudLess** is on (Settings › Security; on by default for
new accounts). Each storage is recoverable only once its status there is
**Ready**. What is written, what it reveals and how to turn it off are in
[recovery-without-cloudless.md](recovery-without-cloudless.md).

What you need:

1. A copy of the storage folder on your computer (see below).
2. Your recovery key (`CLRK-....`), created in the CloudLess app under
   Settings. Recovery only works if a recovery key existed when the app last
   updated the recovery data.
3. The `cloudless-recover` program for your system.

The storage folder holds a file named `HOW-TO-RECOVER.txt`, the objects
`recovery-key-v1` and `recovery-v1-...` (the encrypted index of your files) and
the encrypted chunks (files with 64-character hex names).

## 1. Get a copy of the storage folder

Download the **whole** CloudLess folder. Missing chunks mean missing files.
Leave the downloaded files encrypted and as they are; the tool reads them in
place and never changes them.

- **Google Drive (web)**: open the folder you chose for CloudLess, right-click
  the `cloudless` folder and choose *Download*. For large folders Drive makes
  several zip files. Download and unzip all of them. You can pass every
  unzipped folder to `--from`. Names that Drive changed to `name (1)` are
  handled.
- **OneDrive (web)**: open *My files › Apps*, open the CloudLess app folder,
  select the `cloudless` folder and choose *Download*. Unzip the file.
- **Dropbox (web, preview)**: open *Apps*, open the CloudLess app folder,
  select the `cloudless` folder and choose *Download*. Unzip the file. The web
  download has size and file-count limits; for a large backup, let the Dropbox
  desktop app sync the app folder and pass the synced `cloudless` folder (or
  its `<user id>` subfolder, as for the other providers) to `--from`.
- **Amazon S3**: with the AWS CLI and read access to the bucket:
  `aws s3 sync s3://<bucket>/ ./cloudless-backup/`
- **SFTP**: copy the remote folder you configured, for example
  `scp -r user@host:/path/to/folder ./cloudless-backup` or
  `sftp -r user@host:/path/to/folder`.
- **Local folder or USB disk**: use the folder as it is, or copy it.

## 2. Commands

Every command takes `--from <folder>` one or more times (or several folders
after one `--from`) and asks for the recovery key in a hidden prompt.

To read the key from a file instead, use `--key-file <path>`. The file can hold
only the key, or a note that contains it. The key is never accepted as a
command-line argument or an environment variable, because those can end up in
shell history and process lists.

### `list`: see what is in the backup

```
cloudless-recover list --from ./cloudless-backup
```

Shows each device, its backed-up folders and the files in each, with the latest
version, its size, when it was modified and its state. Add `--all-versions` to
see older versions. Add `--include-bin` to also see files you deleted that are
still in the CloudLess bin.

### `verify`: check that everything can be restored

```
cloudless-recover verify --from ./cloudless-backup
```

Reads every chunk of the selected versions the way a restore does: it
decrypts, decompresses and checks each one against its id. It reports how many
chunks are ok, missing or corrupt, and lists the files affected. It writes
nothing. It takes the same `--all-versions` and `--include-bin` options as
`list`.

### `restore`: write the files out

```
cloudless-recover restore --from ./cloudless-backup --out ./restored
```

Files are written to `<out>/<device>/<folder>/<path inside the folder>`.

- By default the latest version of each file that is not in the bin is
  restored.
- `--include-bin` also restores files that are only in the bin.
- `--all-versions` also restores older versions, named `report (v3).pdf`.
- `--match <text>` restores only files whose original path contains the text,
  ignoring case, for example `--match invoices/2025`.

Existing files are never overwritten. If a name is taken, the file gets
` (1)`, ` (2)` and so on before the extension. Nothing is written outside
`--out`. Names that would leave the folder are refused and reported, and links
inside `--out` are never followed.

If any chunk of a file is missing or damaged, that file fails and is listed.
The tool never falls back to an older version of it without telling you. Run
again with `--all-versions` to get the older versions that are still complete.

## 3. What the output tells you

- `opened storage ...: index from <time>`: when the app last wrote the index.
  Files backed up after that time are not in it.
- `skipped slot N: <reason>`: the newest copy of the index was damaged or
  incomplete, so an older copy was used. The time above tells you how old.
- `N file version(s) were left out of this index`: the app could not include
  them when it wrote the index (for example, a chunk record was unreadable).
- `note: storage ...: its index does not open with this key`: the folder also
  holds another account's backups. They are ignored.

At the end, `restore` prints how many files were restored, failed and skipped,
and the total size.

## 4. Exit codes

| Code | Meaning |
|------|---------|
| 0 | Everything that was asked for succeeded. |
| 1 | The backup opened, but something failed: a file, a chunk, or a storage of this account whose index is damaged. The failures are listed. |
| 2 | Nothing could be opened: no recovery data in the folders, `recovery-key-v1` missing, wrong recovery key, or no usable index. Usage errors also exit with 2. |

## 5. Limits

- File permissions, modification times, symbolic links and empty folders are
  **not** restored. Files get the current time and default permissions.
- Only what the index lists can be restored. Files backed up after the last
  index update are not in it, and neither are versions the index reports as
  left out.
- The recovery key opens the backup only if it is the account's current key.
  If you replaced the key, the index is rewritten with the new key at its next
  update.
- On Windows, names that are not allowed there (such as `CON` or names with
  `:`) are changed so that they can be written.
- The search follows folders down to 16 levels and never follows symbolic
  links.

## 6. Troubleshooting

| Message | What to do |
|---------|------------|
| `no CloudLess recovery data was found` | `--from` points to the wrong folder, or the zip files were not unzipped. |
| `the file recovery-key-v1 was not found` | Download the whole folder. If it was never written, the account had no recovery key: create one in the app (Settings › Security shows "Needs a recovery key"), then wait for the status to show Ready or press **Update now**. |
| `no CloudLess recovery data was found` although `--from` is right | Recovery without CloudLess was off, or its files were removed with "Remove recovery data from storage". Turn it on in Settings › Security while the app still works. |
| `the recovery key does not open this backup` | Check the key for typos (the tool checks its checksum), and that it is the newest key for this account. |
| `that is not a valid recovery key` | The text is not a `CLRK-...` key, or a group was mistyped. |
| `no usable recovery index was found` | Each skipped slot is listed with its reason. Download the folder again, keeping files that the download renamed to `name (1)`. |
| `N chunk(s) missing` for a file | Part of the download is missing. Download again, or pass the extra folders to `--from`. |
| `written by a newer version of CloudLess; update the recovery tool` | The data was written by a newer CloudLess. Get the latest `cloudless-recover`. |

The tool prints decrypted file names only in the lines you asked for (lists,
results and failures). It never prints the recovery key or the backup key, and
it writes no log files.

## 7. Release builds

The workflow `.github/workflows/recovery-cli-build.yml` builds the program
from this repository for each supported system:

| Archive | Runs on |
|---------|---------|
| `cloudless-recover-<version>-linux-x86_64.tar.gz` | Linux on 64-bit Intel/AMD. A static binary (musl), so it needs no system libraries and runs on any distribution. |
| `cloudless-recover-<version>-linux-aarch64.tar.gz` | Linux on 64-bit Arm (for example a Raspberry Pi 4 or 5 with a 64-bit system). Also static. |
| `cloudless-recover-<version>-macos-universal.tar.gz` | macOS 11 or newer, Apple silicon and Intel (one universal binary). |

Each archive holds one folder with `cloudless-recover`, `LICENSE` and a short
`README.txt`. `<version>` is the version in `rust/recovery_cli/Cargo.toml`.
`SHA256SUMS` lists the SHA-256 of every archive.

Before every archive is accepted, the workflow runs it against a test backup
made by the real app code (`scripts/verify-recovery-cli-artifact.sh`):
`list`, `verify`, `restore` compared byte for byte, a wrong key and a deleted
chunk. The Linux x86_64 binary is also run inside plain Debian and Alpine
containers to show that it does not depend on the build machine's libraries.

### Download and check a release

Releases are on the repository's
[Releases](https://github.com/trycloudless/cloudless/releases) page under tags
`recovery-cli-vX.Y.Z`. They are built by
`.github/workflows/release-recovery-cli.yml` from the tag, with the build
workflow above and without any build cache. Pushing the tag only runs a dry
run; a maintainer then starts the run that attests the files and creates the
release, and publishes it after review. Download your archive and
`SHA256SUMS`, then check:

**1. The checksum** (the file was not damaged in transfer). Put `SHA256SUMS`
next to the archive and run:

```
sha256sum -c --ignore-missing SHA256SUMS        # Linux
shasum -a 256 -c --ignore-missing SHA256SUMS    # macOS
```

The line for your archive must say `OK`.

**2. The build attestation** (where the file came from). A checksum alone does
not prove this, because whoever can change the download can also change
`SHA256SUMS`. Every archive and `SHA256SUMS` has a build provenance
attestation, signed during the release run with a short-lived certificate tied
to this repository's workflow (keyless, through Sigstore). With the
[GitHub CLI](https://cli.github.com/):

```
gh attestation verify cloudless-recover-<version>-linux-x86_64.tar.gz \
  --repo trycloudless/cloudless \
  --signer-workflow trycloudless/cloudless/.github/workflows/release-recovery-cli.yml
```

It must end with a success line; the output names the commit and the tag the
file was built from. The attestations are also listed on the repository's
*Attestations* page.

Then unpack it:

```
tar -xzf cloudless-recover-<version>-linux-x86_64.tar.gz
./cloudless-recover-<version>-linux-x86_64/cloudless-recover --help
```

### macOS: the binary is not signed

The macOS binary is **not signed or notarised by Apple**. The project does not
hold an Apple Developer ID; trust comes from the public source code, the
checksums, the build attestation and the option to build the tool yourself.

macOS marks files downloaded with a browser as quarantined and refuses to start
an unsigned program that carries the mark. Either download with `curl`, which
does not set it:

```
curl -LO https://github.com/trycloudless/cloudless/releases/download/recovery-cli-v<version>/cloudless-recover-<version>-macos-universal.tar.gz
```

or, after checking the archive as above, remove the mark from the unpacked
folder:

```
xattr -dr com.apple.quarantine cloudless-recover-<version>-macos-universal
```

### Build from source

With [Rust](https://rustup.rs/) installed, build the same tagged source
yourself:

```
cargo install --git https://github.com/trycloudless/cloudless --tag recovery-cli-v<version> recovery_cli --locked
```

This installs `cloudless-recover` into `~/.cargo/bin`. It is the way to get the
tool if no release fits your system or you prefer not to trust a prebuilt
binary.

How maintainers make a release:
[engineering/release-recovery-cli.md](engineering/release-recovery-cli.md).
