---
trigger: always_on
---

# threat-model.md
## Threat Model – CloudLess Backup Engine

This document defines trust boundaries, threats, and mitigations for the CloudLess backup system. All code changes must preserve these security properties.

> **Status note:** this document describes the security design as implemented. If you find code that diverges from a mitigation described here, treat it as a bug and report it via [`SECURITY.md`](../../SECURITY.md).

---

## TRUST BOUNDARIES

| Boundary | Trust Level | Notes |
|----------|------------|-------|
| **Device (client)** | Untrusted but authenticated | Runs encryption/decryption, holds DEK in memory |
| **API Server (control plane)** | Trusted, must be hardened | Stateless, never sees plaintext data |
| **PostgreSQL** | Trusted, single source of truth | Stores all metadata, encrypted DEKs, audit trail |
| **Object Storage (S3/Google Drive)** | Untrusted, eventually consistent | Stores only encrypted chunks, no metadata authority |
| **Network** | Untrusted | All communication over TLS, JWT-authenticated |

---

## ENCRYPTION TRUST MODEL

### What the server NEVER sees
- Plaintext file content
- Plaintext file paths (only encrypted paths + blind indexes)
- DEK in plaintext (stored encrypted with KEK, recovery key, or biometric key)
- Content encryption keys (derived client-side via HKDF)

### What the server stores
- Encrypted DEKs (password-encrypted, biometric-encrypted, recovery-key-encrypted)
- Encrypted file paths + blind indexes (HMAC-SHA256 for equality search)
- Chunk metadata (chunk id, index, storage location; for chunks written before format v2
  also the nonce and algorithm). The chunk id of new chunks is a keyed hash, so equal
  plaintext under two different DEKs gives two unrelated ids
- User/device/config metadata

### Key hierarchy integrity
- KEK derived via `Argon2id(password, salt)`: password never leaves client. The Argon2id
  settings are stored with the wrapped key (see "Password compromise")
- DEK is random 256-bit, encrypted under KEK
- Metadata key and index key derived from DEK via `HKDF-SHA256` with domain separation
- Chunk objects (format v2) are encrypted with `chunk_key = HKDF-SHA256(DEK, "cloudless-chunk-v2")`;
  the chunk id is keyed with `HKDF-SHA256(DEK, "cloudless-chunk-id-v1")`. Each object starts
  with a 24-byte header (magic, format, algorithm, id scheme, flags, key version, nonce) that
  is authenticated together with the chunk id as AES-GCM associated data, so an object
  cannot be moved to another chunk id or have a header field changed without decryption
  failing. Chunks written before format v2 stay encrypted with the DEK and are read as before
- All sensitive keys wrapped in `Zeroizing<T>` (zeroed on drop)

---

## THREATS & MITIGATIONS

### 1. Chunk deletion or corruption in storage
**Threat**: Attacker or storage failure removes/corrupts encrypted chunks.
**Mitigation**:
- Pre-restore integrity check (HEAD request per chunk): aborts before any writes
- Chunk id verification of plaintext after decrypt+decompress (keyed hash for format v2,
  SHA-256 for older chunks); the object header is authenticated, unknown header values are
  refused
- Fail loudly: never silently skip missing chunks
- GC re-verifies chunk orphan status before database deletion (two-phase)

### 2. OAuth token compromise
**Threat**: Stolen OAuth refresh token grants access to user's Google Drive or OneDrive storage.
**Mitigation**:
- Refresh tokens encrypted at rest in PostgreSQL
- OAuth scope limited to `drive.file` (Google Drive) or `Files.ReadWrite.AppFolder` (OneDrive) so the app can only access files it created
- Token revocation support: hard-stops storage access immediately
- Short-lived access tokens with automatic refresh on 401

### 3. Replay attacks on API
**Threat**: Attacker replays legitimate API requests to duplicate operations.
**Mitigation**:
- Idempotency keys on file version creation and chunk completion
- Same idempotency key + different payload = `409 Conflict`
- Completed requests replay stored responses (no duplicate side effects)
- Enforced at PostgreSQL level (unique constraints)

### 4. Partial uploads / interrupted backups
**Threat**: Network failure or crash leaves backup in inconsistent state.
**Mitigation**:
- Chunks not registered in DB until upload confirmed
- Backup jobs are resumable from last incomplete file
- No assumption of chunk existence: verification required
- Stale S3 chunks re-encrypted and re-registered during backup

### 5. Backend / API server compromise
**Threat**: Attacker gains access to API server or database.
**Mitigation**:
- No plaintext file data stored server-side (zero-knowledge)
- File paths stored encrypted with per-encryption random nonces
- DEK stored encrypted: attacker cannot decrypt without user's password/recovery key
- Limited OAuth scope prevents broad storage access
- Security events logged for audit trail

### 6. Device compromise
**Threat**: Attacker gains access to a user's device.
**Mitigation**:
- DEK held in memory only during active session (zeroized on drop)
- Biometric unlock backed by OS keychain (Face ID / Touch ID / fingerprint), enrolled per
  account and server; the account is bound into the encrypted key and the unlocked key is
  checked against the account's records before it is used
- SQLite local index is a rebuildable cache: no secrets stored; one file per account,
  only the signed-in account's is open (see architecture.md, "Local state on the computer")
- Device isolation: compromising one device doesn't affect others

### 7. Password compromise
**Threat**: User's password is leaked or brute-forced.
**Mitigation**:
- Argon2id key derivation (version 0x13), settings m = 19456 KiB, t = 2, p = 1, covered by
  known-answer tests (slow by design). New wraps store the settings with the salt in PHC form
  (`$argon2id$v=19$m=…,t=…,p=…$<salt>`); a bare salt is read with those same settings.
  The client refuses settings outside m 19456 KiB..1 GiB, t 1..10, p 1..4 and any form it
  cannot parse, asking the user to update the app (`core/src/domain/kdf_settings.rs`)
- Password rotation support (re-encrypts DEK under new KEK)
- Recovery key as independent unlock path
- Security events logged on password change

### 8. Cross-device data leakage
**Threat**: Files from one device appear on or are accessible from another.
**Mitigation**:
- Strict device isolation: file identity = `(backup_config_id, blind_index)`
- Same path on different devices = different files (by design)
- Ownership of every device-scoped foreign key (storage, config, file version, chunk) enforced via composite database foreign keys at the point of use
- Cross-device conflicts do not exist architecturally

### 9. Garbage collection race conditions
**Threat**: GC deletes chunks that are still referenced by active backups.
**Mitigation**:
- Three-phase GC: server collect → client delete → server confirm
- Server re-verifies chunks still orphaned before DB deletion
- Configurable retention period (7–30 days, default 30), enforced by a database CHECK constraint
- Audit trail in `gc_runs`, `gc_run_versions`, `gc_run_chunks`

### 10. Man-in-the-middle attacks
**Threat**: Attacker intercepts client-server communication.
**Mitigation**:
- All API communication over HTTPS/TLS
- JWT authentication with access + refresh token pair
- Android: `rustls_platform_verifier` with bundled Mozilla root certs
- Direct client-to-storage uploads (never proxied through API server)

### 11. JWT token theft
**Threat**: Stolen JWT grants unauthorized API access.
**Mitigation**:
- Short-lived access tokens
- Refresh token rotation
- Token revocation capability

### 12. Account limit bypass
**Threat**: A user gets past the limits set for their account (devices, backup folders, replace cooldown) by calling the API directly or racing requests.
**Mitigation**:
- Limits come from the server's `CapabilityProvider`; clients never send or set them
- Device and backup-folder caps are checked inside the same database write that would exceed them, so concurrent requests cannot go over the limit
- A refusal is HTTP 409 `limit_reached`; nothing is written
- Limits the server cannot see (scheduled backups, schedule interval) are app-side conveniences, not security boundaries: they cost the user nothing to bypass but grant no access to anyone else's data

---

## SECURITY INVARIANTS (MUST BE PRESERVED)

1. Server never sees plaintext file data or paths
2. DEK never stored in plaintext: always encrypted under KEK, biometric key, or recovery key
3. All sensitive keys `Zeroizing<T>`: zeroed on drop, no accidental leaks
4. Chunk id computed on plaintext BEFORE encryption, keyed with a DEK-derived key for format v2 (dedup per user and storage)
5. Per-chunk random nonces for IND-CPA security; chunk objects authenticate their header and chunk id
6. Device namespaces are strictly isolated: no cross-device data mixing
7. Idempotency enforced at database level for all mutating operations
8. System fails loudly on integrity issues: never silently corrupts or drops data
9. The client only caches a DEK shown to belong to the signed-in account

---

## NON-GOALS

- Preventing all data deletion (user can delete their own data)
- Guaranteeing restore after catastrophic storage loss (all chunks gone)
- Protecting against a user's own compromised password + recovery key simultaneously
- Real-time sync between devices (this is backup, not sync)

System fails loudly, not silently.
