# Recovery index format, version 1

Status: **draft**. The format can still change until the end-to-end test that deletes
the server database passes. After the first public release that writes it, readers must
accept version 1 forever.

This document describes everything a program needs to restore files from a CloudLess
backup folder using only:

1. a copy of the backup folder from the user's storage (Google Drive, OneDrive, Dropbox,
   S3, SFTP or a local folder), and
2. the user's recovery key (`CLRK-...`).

No CloudLess server, account, app or OAuth client is needed. The reference
implementation is `rust/core/src/domain/recovery_index/` (pure code, no I/O). Golden
fixtures that every reader must decode are in
`rust/core/src/test_fixtures/recovery_v1/`.

## 1. Overview

The app writes three kinds of object into the same flat folder as the chunks,
`{user_id}/`:

| Object name | Content | Protection |
|---|---|---|
| `recovery-key-v1` | JSON keyfile: the DEK wrapped by the recovery key | the wrap itself |
| `recovery-v1-{storage_id}-{slot}-root` | encrypted root: part list and SHA-256 hashes | AES-256-GCM, index key |
| `recovery-v1-{storage_id}-{slot}-{nnn}` | encrypted parts of the index body | AES-256-GCM, index key |
| `HOW-TO-RECOVER.txt` | plain instructions, no personal data | none |

- `user_id` and `storage_id` are lowercase, hyphenated UUIDs (36 characters).
- `slot` is `0`, `1` or `2`.
- `nnn` is the part number, three decimal digits from `000` to `999`.

Names use only ASCII letters, digits, `-` and `.`, so they are valid keys for every
storage backend. The storage key of an object is `{user_id}/{name}`.

The index is a derived copy of what the server database holds for one storage. The app
and server never read it as a source of truth. It exists only for the offline recovery
tool.

## 2. Keys

All keys are 256 bits.

| Key | Derivation |
|---|---|
| recovery secret `RS` | 32 random bytes, shown to the user as the recovery key (section 2.1) |
| recovery key `RK` | `HKDF-SHA256(ikm = RS, salt = none, info = "cloudless-recovery-v1")` |
| DEK | unwrapped from the keyfile with `RK` (section 3) |
| index key | `HKDF-SHA256(ikm = DEK, salt = none, info = "cloudless-recovery-index-v1")` |
| metadata key | `HKDF-SHA256(ikm = DEK, salt = none, info = "cloudless-metadata-v1")` |
| v2 chunk key | `HKDF-SHA256(ikm = DEK, salt = none, info = "cloudless-chunk-v2")` |
| v2 chunk id key | `HKDF-SHA256(ikm = DEK, salt = none, info = "cloudless-chunk-id-v1")` |
| legacy chunk key | the DEK itself |

"salt = none" means the HKDF default (a block of zero bytes). Every expand outputs 32
bytes.

### 2.1 Recovery key display form

```
CLRK-XXXX-XXXX-...-XXXX
```

- Remove every `-` and all whitespace, convert to upper case, and remove the `CLRK`
  prefix.
- Decode the rest as RFC 4648 Base32 without padding. The result is 34 bytes: `RS` (32
  bytes) followed by a checksum (2 bytes).
- The checksum is the first 2 bytes of `SHA-256(RS)`. Reject the key if it does not
  match.

## 3. Keyfile `recovery-key-v1`

UTF-8 JSON:

```json
{
  "format": 1,
  "user_id": "0193a5b0-7c00-7000-8000-000000000070",
  "algorithm": "Aes256Gcm",
  "nonce": "<base64, 12 bytes>",
  "wrapped_dek": "<base64, 48 bytes>"
}
```

- `DEK = AES-256-GCM-Decrypt(key = RK, nonce, ciphertext||tag = wrapped_dek, aad = empty)`.
  The wrapped DEK is the 32-byte DEK followed by the 16-byte tag.
- A tag failure means the recovery key is wrong for this account.
- Readers refuse any `format` other than `1` and any `algorithm` other than
  `"Aes256Gcm"`, with an error that asks the user to update the recovery tool.
- Unknown fields are ignored.
- The keyfile is a copy of the account's recovery-key row on the server. It never holds a
  password-wrapped DEK, so the account password cannot be attacked from storage.
- `user_id` is not authenticated by the wrap. Readers must check that it equals the
  `user_id` inside the decrypted index body before they trust it.

All base64 in this format is the standard alphabet (RFC 4648 section 4) with padding.

## 4. Encrypted objects (root and parts)

Each root and part object is a 24-byte header, then the AES-256-GCM ciphertext, then the
16-byte tag.

```
offset size field
     0    4 magic        "CLRX" (0x43 0x4C 0x52 0x58)
     4    1 format       1
     5    1 alg          1 = AES-256-GCM
     6    1 kind         1 = root, 2 = part
     7    1 compression  1 = zstd
     8    4 key_version  u32 big-endian; 1 = the account's current DEK
    12   12 nonce        AES-GCM nonce, random per object
    24    n ciphertext   followed by the 16-byte tag
```

- Key: the index key.
- AAD: the 24 header bytes followed by the object name as UTF-8 bytes, for example
  `recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-002`. An object therefore cannot
  be moved to another storage, slot or part position, and its header cannot be changed,
  without decryption failing.
- The smallest valid object is 40 bytes (header and tag). A shorter object is truncated.
- Every object, root included, is at most 4 MiB (4,194,304 bytes), header and tag
  included.
- `compression = 1` means the decrypted root plaintext, and the joined part plaintexts,
  are zstd streams. Readers must stop decompressing at 1 GiB and reject anything
  larger.

Readers check the header in this order and refuse the object at the first failure:

1. The magic is wrong: not a recovery index object.
2. The object is shorter than 40 bytes: truncated.
3. `format`, `alg`, `kind`, `compression` or `key_version` has an unknown value: refuse
   with "update the recovery tool". Never guess.
4. The kind does not match the object name (a `-root` name holding a part, or the
   reverse): refuse.
5. Decryption fails: the object was changed, renamed or written with another key.

## 5. Root

The root plaintext is zstd-compressed UTF-8 JSON:

```json
{
  "generated_at": "2025-12-11T05:48:20Z",
  "storage_id": "0193a5b0-7c00-7000-8000-0000000000a1",
  "part_count": 4,
  "part_sha256": ["<64 lowercase hex characters>", "..."]
}
```

- `generated_at` is the server's time when the export started (RFC 3339, UTC). It orders
  slots and is the "as of" time of the snapshot.
- `storage_id` must equal the `storage_id` in the root's object name.
- `part_count` must equal the length of `part_sha256`, and must be between 1 and 1000.
- `part_sha256[i]` is the SHA-256 of the **complete encrypted object** of part `i`
  (header, ciphertext and tag), as stored.

## 6. Parts and the body

### 6.1 Writing

1. Serialise the body (section 6.3) to UTF-8 JSON.
2. Compress it with zstd as one stream.
3. Cut the compressed stream into pieces of at most `4 MiB − 40` bytes. Every piece
   except the last is exactly that size. There is always at least one part.
4. Encrypt piece `i` as object `recovery-v1-{storage_id}-{slot}-{i:03}` with kind 2.
5. Build the root from the SHA-256 of each encrypted part and encrypt it as
   `recovery-v1-{storage_id}-{slot}-root` with kind 1.
6. Upload the parts first and the root last.

### 6.2 Reading one slot

1. Decrypt the root (section 4) and parse it (section 5).
2. Load parts `000` to `part_count − 1`. Check that the SHA-256 of each one equals
   `part_sha256[i]`. A mismatch means the slot is stale or torn (for example the writer
   stopped between parts and root): the slot is invalid.
3. Decrypt each part under its expected name, join the plaintexts in order, and
   decompress the result (at most 1 GiB).
4. Parse the body. Its `storage_id` and `generated_at` must equal the root's.
5. Check the body's references (section 6.4).

### 6.3 Body JSON

```json
{
  "user_id": "<uuid>",
  "storage_id": "<uuid>",
  "generated_at": "<RFC 3339>",
  "skipped_versions": 0,
  "devices": [
    { "id": "<uuid>", "display_name": "Work laptop", "platform": "macos" }
  ],
  "configs": [
    {
      "id": "<uuid>",
      "device_id": "<uuid>",
      "display_name": "Documents",
      "encrypted_source_dir": "<base64>",
      "source_dir_nonce": "<base64, 12 bytes>"
    }
  ],
  "chunks": [
    {
      "hash": "<base64, 32 bytes>",
      "size": 4194304,
      "storage_meta": {
        "ObjectStore": {
          "key": "<user_id>/<object name>",
          "hash": "<hex>",
          "encryption": { "nonce": [160, 161, "..."], "algorithm": "Aes256Gcm" }
        }
      }
    }
  ],
  "versions": [
    {
      "id": "<uuid>",
      "config_id": "<uuid>",
      "device_id": "<uuid>",
      "encrypted_name": "<base64>",
      "name_nonce": "<base64, 12 bytes>",
      "version": 3,
      "size": 10485760,
      "modified_at": "<RFC 3339>",
      "state": "active",
      "chunk_refs": [0, 1, 0]
    }
  ]
}
```

| Field | Meaning |
|---|---|
| `skipped_versions` | file versions the server could not export (for example unreadable chunk metadata). If it is not 0, the index is incomplete; the tool should say so |
| `devices[].display_name` | may be `null` |
| `devices[].platform` | free text such as `macos`, `windows`, `linux`, `ios`, `android` |
| `configs[].encrypted_source_dir` | the backup folder path, AES-256-GCM with the metadata key and `source_dir_nonce`, no AAD |
| `chunks[].hash` | the chunk id: SHA-256 of the plaintext (legacy chunks) or HMAC-SHA256 with the v2 chunk id key (v2 chunks) |
| `chunks[].size` | plaintext size in bytes |
| `chunks[].storage_meta` | copied verbatim from the server. `ObjectStore.key` is the storage key of the chunk object. `encryption` holds the legacy nonce (12 bytes, as a JSON array of numbers) and is absent for v2 chunks |
| `versions[].encrypted_name` | the file's full original path, AES-256-GCM with the metadata key and `name_nonce`, no AAD |
| `versions[].version` | the per-file version number, 1, 2, 3, ... |
| `versions[].state` | `active` or `bin` (moved to the bin, still restorable) |
| `versions[].chunk_refs` | the file's chunks in order, as indexes into `chunks`. A chunk can appear more than once |

The server field `storage_meta` also accepts the older tag `"S3"` instead of
`"ObjectStore"`; readers should accept both.

### 6.4 Body checks

- Every `chunk_refs` entry is a valid index into `chunks`.
- Every version's `config_id` is in `configs` and its `device_id` is in `devices`.
- Every config's `device_id` is in `devices`.
- `user_id` equals the keyfile's `user_id`.

## 7. Versioning rules

- Readers refuse any unknown header value (`format`, `alg`, `kind`, `compression`,
  `key_version`) and any unknown keyfile `format` or `algorithm`, with a message that
  tells the user to update the recovery tool.
- Readers ignore unknown JSON fields in the keyfile, root and body. New optional fields
  can therefore be added without a new format number.
- A change that old readers would misread needs a new format number.
- `key_version` is 1 for every account today. The DEK does not rotate.

## 8. Slots

There are three slots per storage, written round-robin, so a torn or failed write still
leaves two older good copies.

**Choosing the slot to write.** The writer reads the three roots. It overwrites the
first slot (lowest index) whose root is missing or invalid. If all three are valid, it
overwrites the one with the oldest `generated_at`, taking the lowest index on a tie.

**Choosing the slot to read.** Readers try the valid slots from the newest
`generated_at` to the oldest, and use the first slot whose parts all pass section 6.2.
They should show the user the `generated_at` of the slot they used.

Two devices can export the same storage at the same time and damage one slot. The other
two slots remain.

## 9. Restoring a file

For each version to restore:

1. Find its config and device. Decrypt `encrypted_source_dir` and `encrypted_name` with
   the metadata key.
2. Make the path relative: remove the source folder prefix if the name starts with it,
   then remove leading `/` and `\`, and replace `\` with `/`. Reject any path that is
   absolute, contains `..`, or would leave the output folder. Write it under
   `<out>/<device>/<config>/<relative path>`.
3. For each entry in `chunk_refs`, read the chunk object at `storage_meta.ObjectStore.key`
   and decrypt it:
   - If `encryption` is absent, the object must be a v2 object (it starts with `CLv2`;
     see `rust/core/src/domain/chunk_format_v2.rs`). Decrypt it with the v2 chunk key;
     the AAD is the 24-byte v2 header followed by the 32-byte chunk id. Decompress with
     zstd.
   - If `encryption` is present and the object starts with `CLv2`, try v2 first and fall
     back to legacy if v2 fails.
   - Otherwise it is a legacy object: the whole object is AES-256-GCM ciphertext and tag
     under the DEK itself, with the nonce from `encryption.nonce` and no AAD. Decompress
     with zstd.
4. Check the plaintext against `chunks[].hash`: SHA-256 for legacy chunks, or the scheme
   named in the v2 header (SHA-256 or HMAC-SHA256 with the v2 chunk id key). Never write
   an unchecked chunk.
5. Concatenate the chunks in `chunk_refs` order. The result must be `size` bytes.

A missing or damaged chunk fails that one file; the tool should continue with the
others and report every failure.

## 10. Security properties

- The index, the keyfile and the chunks are all encrypted. Storage sees only their
  sizes, names and write times.
- Anyone with both the storage folder and the recovery key can decrypt everything.
  Keep the recovery key somewhere other than the same storage account.
- A storage attacker can delete the index or replace it with an older valid copy. They
  cannot forge or change one. Show `generated_at` so a rollback is visible.
- See `docs/threat-model.md` for the full list.

## 11. Fixtures

`rust/core/src/test_fixtures/recovery_v1/` holds a keyfile, a root and four parts made
from a fixed DEK, recovery secret and nonces, plus the recovery key in display form and
the decoded body. The fixtures use a 240-byte part limit to force several parts. Its
`README.md` lists the inputs; the expected index key is `INDEX_KEY_HEX` in
`rust/core/src/test_fixtures/recovery_v1.rs`. A reader in any language should:

- derive the same index key,
- open the keyfile with the fixture recovery key,
- decode the root and the parts to the same body.

## 12. Size and time

Measured on 2026-12-14 on an Apple M4 Pro (24 GB, macOS 26.5.2), release build, with
`rust/recovery_cli/tests/recovery_scale.rs` (one process per N) and
`measure_export_paging_at_scale` in `rust/recovery_cli/tests/recover_without_server.rs`.
These are measurements, not gates.

The synthetic index has two devices, one folder each, and N versions. Each version has
3 distinct chunks. Names are full paths of about 70 characters, encrypted with the real
metadata key.

| N versions | JSON body | Encoded (root + parts) | Encode | Decode root + parts | Assemble | Peak memory, test process | `cloudless-recover list` | Peak memory, CLI |
|---|---|---|---|---|---|---|---|---|
| 1,000 | 1.2 MiB | 0.36 MiB (1 + 1) | 9 ms | 3 ms | 7 ms | 16 MiB | 0.27–0.56 s | 14 MiB |
| 10,000 | 12.5 MiB | 3.61 MiB (1 + 1) | 93 ms | 29 ms | 73 ms | 76–88 MiB | 0.43 s | 55 MiB |
| 100,000 | ~125 MiB* | 36.1 MiB (1 + 10) | 950 ms | 293 ms | 746 ms | 478 MiB | 1.7 s | 415 MiB |

\* The 100k run was made once, before the JSON size was added to the output. The JSON
body is linear in N (about 1.28 KB per version with 3 chunks), so this value is
extrapolated from 1k and 10k.

- **Size.** The encoded index is about 370 bytes per version. Chunk ids and keys are
  random, so they do not compress well.
- **Time.** For small N, the CLI `list` time is mostly fixed cost: process start, key
  derivation and the folder scan.

**Server paging.** The test seeded 100,000 versions × 3 chunks with SQL in a database
that held only this account. It then paged `POST /api/recovery_export/page` with the
production limit of 500 versions per page:

- 200 pages, 3.5 s in total.
- Per page: median 14 ms, p95 25 ms, maximum 126 ms (the first page).
- About 121 MiB of JSON over the wire.

The version scan uses the primary key (`id`) and filters on `user_id` and `storage_id`.
There is no `(user_id, storage_id, id)` index. That is cheap here, but with many
accounts each page also walks past other accounts' rows that sort between this
account's ids. An index on `(user_id, storage_id, id)` would bound a page to its own
rows. This is not changed here.

**Is a full snapshot OK at 100k versions?** Yes:

- Each changed export writes about 36 MiB, which takes about 1 s of CPU.
- The process that encodes and decodes the index peaks at about 0.5 GB of memory, and so does the CLI.
- An unchanged export is skipped.

The limits come later:

- **Readers refuse a JSON body over 1 GiB.** At 3 chunks per version that is about
  840k versions, or about 2.5M chunk entries in total.
- **The writer does not check the 1 GiB limit today.** Only the 1000-part limit is
  checked, which allows about 4 GiB compressed. A larger account would get an index
  that readers refuse. A writer-side check is needed; the format does not change.
- **Memory grows by about 4 KiB per version.** One million versions would need about
  4 GB in both the encoding process and the CLI.

Going well past 100k versions would need either a body that streams (parsed part by
part) or an index split per device or per folder. Both are format changes.
