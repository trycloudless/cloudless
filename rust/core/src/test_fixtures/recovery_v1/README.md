# Recovery index format v1 golden fixtures

A storage folder as the offline recovery tool would see it after a download:
the keyfile and one slot (slot 1) of one storage, each file named exactly as the
object in storage. The format is specified in `docs/recovery-format.md`.

| File | What it is |
|---|---|
| `recovery-key-v1` | Keyfile: the fixture DEK wrapped by the recovery key below |
| `recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-root` | Root of slot 1 |
| `recovery-v1-0193a5b0-7c00-7000-8000-0000000000a1-1-000` ... `-003` | The four parts of slot 1 |
| `body.json` | The decoded body, pretty-printed (not stored in storage) |
| `RECOVERY-KEY.txt` | The recovery key in display form (not stored in storage) |

Inputs:

- DEK: bytes `0x00..0x1f` (the legacy fixture DEK, `test_fixtures/legacy.rs`).
- Recovery secret: bytes `0x20..0x3f`; recovery key derived as usual
  (`HKDF-SHA256(secret, "cloudless-recovery-v1")`).
- Keyfile wrap nonce: `e0 e1 ... eb`.
- User `0193a5b0-7c00-7000-8000-000000000070`, storage
  `0193a5b0-7c00-7000-8000-0000000000a1`, `generated_at` `2025-12-11T05:48:20Z`.
- Body: two devices, two configs, one legacy chunk (with its DB nonce) and one
  v2 chunk, two active versions and one version in the bin (`sample_body` in
  `domain/recovery_index/tests.rs`).
- Object nonces: part 000 uses `d0 d1 ... da 00`, each following object adds one
  to the last byte (parts in order, then the root, `... da 04`).
- Part size limit: 240 bytes per part object (24-byte header + 200 bytes + 16-byte
  tag), to force several parts. Real writers use 4 MiB.
- zstd level 3 (zstd crate 0.13 as in `Cargo.lock`).

How they were produced: once, by `domain::recovery_index` itself with the
injected nonces above (a temporary test that was not committed). Checked
independently with Python's standard library: the index key
`HKDF-SHA256(DEK, "cloudless-recovery-index-v1")` (pinned as `INDEX_KEY_HEX`),
and the 24 header bytes of every object.

Tests:

- `golden_fixtures_decode` opens them like the tool would: recovery key ->
  keyfile -> DEK -> root -> parts -> body, and compares with `body.json`.
- `golden_fixtures_encode_byte_identical` re-encodes `body.json` with the same
  nonces and limit and expects these exact bytes.

Do not regenerate or edit these files to make a test pass. Once format 1 is
released, readers must open these bytes forever. A zstd library upgrade could
legitimately change the compressed bytes and so fail only the encode test; in
that case the decode test must still pass unchanged, and the change needs review.
