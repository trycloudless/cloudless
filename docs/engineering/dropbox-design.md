# Dropbox storage backend: design check

Status: preview, v0.10.0. Code: `rust/core/src/adapters/dropbox_storage_adaptor.rs`,
`rust/tauri/src/dropbox_auth.rs`. Tests: `rust/core/src/adapters/dropbox_storage_adaptor_tests.rs`
against `rust/core/src/adapters/fake_dropbox.rs`.

## 1. Crate or plain HTTP?

| Option | Notes |
|---|---|
| `dropbox-sdk` (official, generated from Stone specs) | Covers the whole API. It brings its own HTTP client traits and error types, its own OAuth helper (`oauth2` module, PKCE supported) and a large generated surface. Using it would mean a second HTTP stack beside `reqwest`, a second retry/error mapping layer, and a new dependency to audit. |
| Plain `reqwest` (current OneDrive/Google Drive pattern) | We call five endpoints (`files/upload`, `files/download`, `files/get_metadata`, `files/delete_v2`, `files/list_folder[/continue]`) and one token endpoint. `reqwest`, `serde_json`, `sha2`, `hex`, `futures` and `url` are already dependencies. Same `OAuthAccessToken`, `transient_retry` and `transfer_deadline` building blocks as OneDrive. |

**Decision: plain `reqwest`, no new dependency.** The used surface is small and the
error mapping (AuthTokenExpired, Retry-After, report-safe messages) has to be ours anyway.

## 2. Access type and scopes

- **App folder** access. The app sees only `Apps/<app name>/` in the user's Dropbox, which
  is the least-privilege match for Google Drive `drive.file`.
  <https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide>
- Scopes (scoped app, set on the Permissions tab and asked for in `scope=`):
  - `files.content.write`: `files/upload`, `files/delete_v2`
  - `files.content.read`: `files/download`
  - `files.metadata.read`: `files/get_metadata`, `files/list_folder`
  - `account_info.read`: `users/get_current_account` (account id + email shown in Settings,
    same-account check on reconnect)

  Endpoint→scope mapping comes from each endpoint's reference page
  (<https://www.dropbox.com/developers/documentation/http/documentation>); `delete_v2` and
  `list_folder` should be re-checked on the app console when registering.
  <https://docs.dropboxapi.com/dropbox-api/docs/get-started/authorization>

## 3. OAuth: PKCE, offline refresh, unlink/reconnect

Reference: <https://docs.dropboxapi.com/dropbox-api/docs/oauth>

- Authorize: `https://www.dropbox.com/oauth2/authorize?client_id=<app key>&response_type=code
  &token_access_type=offline&code_challenge=<S256>&code_challenge_method=S256
  &redirect_uri=...&state=...&scope=<space separated>`.
- Token exchange `POST https://api.dropboxapi.com/oauth2/token` with `code`,
  `grant_type=authorization_code`, `code_verifier`, `client_id`, `redirect_uri`.
  **No app secret** is shipped or sent (public client).
- Refresh: `grant_type=refresh_token`, `refresh_token`, `client_id`. Dropbox does not rotate
  refresh tokens; access tokens last about 4 h (`expires_in` ≈ 14400). The adaptor refreshes
  60 s before expiry and once on a 401 (shared `OAuthAccessToken`).
- Redirect URI: must match a registered URI exactly; only `localhost` may be plain HTTP and
  no port wildcard is documented, so the desktop app listens on a **fixed** loopback port:
  default `http://localhost:3000/api/storage/dropbox/callback`, overridable with
  `DROPBOX_REDIRECT_URI` (must also be registered).
- Unlink / revoke: when the user removes the app (dropbox.com → Settings → Connected apps) the
  refresh token stops working. The exact error body is not documented; the adaptor treats a
  400 or 401 from the token endpoint as revoked → `AppError::AuthTokenExpired { storage_id }`,
  which drives the existing reconnect card. Reconnect = `reauth_dropbox_storage` (new consent,
  same account id required, config re-encrypted, `remote_storage_api().reauth`).
- Revoking our own token on storage removal (`POST /2/auth/token/revoke`,
  <https://docs.dropboxapi.com/dropbox-api/docs/api-reference/user-endpoints/auth/token-revoke>)
  is **not** done, matching OneDrive. Follow-up.

## 4. Rate limits and transient errors

Reference: <https://docs.dropboxapi.com/dropbox-api/docs/performance>,
<https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide>

- 429 carries `Retry-After` (seconds) and `error.retry_after` in the body (`too_many_requests`
  or `too_many_write_operations`). The adaptor waits `max(backoff, min(Retry-After, 30 s))`.
- Write contention can also arrive nested in an endpoint error: 409
  `path/too_many_write_operations/` → retried.
- 5xx and dropped connections → retried. Policy: `RetryPolicy::CLOUD_DRIVE` (6 attempts).
- 401 → refresh once, retry once; a second 401 is `PermissionDenied` (no loop).
- 409 `…/not_found/…` → `NotFound` (get, exists = false, delete = Ok, list = empty).
- Any other 4xx → not retried; the message carries status + capped `error_summary` (never
  HTML, never tokens or token-endpoint bodies).

## 5. Paths

Reference: <https://help.dropbox.com/organize/file-names>,
<https://docs.dropboxapi.com/dropbox-api/docs/api-reference/user-endpoints/files/get-metadata>

- Layout unchanged: chunks and recovery objects at `/cloudless/{user_id}/{name}`, restored
  files at `/cloudless-restored/{user_id}/...`, all inside the app folder.
- **Case-insensitive** (`path_lower`). Chunk names are lowercase hex and recovery names are
  fixed ASCII, so they cannot collide. Restored files that differ only in case overwrite each
  other (same as OneDrive and the macOS local writer); documented in `known_issues.md`.
- Forbidden: `/` inside a name and `\` always; the adaptor also rejects `.`, `..` and control
  characters before any request. Other characters (emoji, quotes, `%`, `#`) are sent as JSON in
  `Dropbox-API-Arg`, where non-ASCII must be escaped `\uXXXX`.
- Length: the API documents no limit (the 260-character note is desktop sync guidance). A
  `malformed_path` / `disallowed_name` 409 is surfaced as a non-retried error.

## 6. Uploads, overwrite and content hash

Reference: <https://docs.dropboxapi.com/dropbox-api/docs/api-reference/user-endpoints/files/upload>,
<https://docs.dropboxapi.com/dropbox-api/docs/technical-reference/content-hash>

- Chunk objects are at most 4 MiB + envelope, well under the 150 MiB single-request limit, so
  `files/upload` is used directly; no upload sessions.
- `mode=overwrite`, `autorename=false`, `mute=true`: chunks are content-addressed (a retried
  upload rewrites identical bytes) and recovery-index slots are meant to be replaced.
- Every upload sends `content_hash` (SHA-256 of each 4 MiB block, concatenated, SHA-256 again).
  A mismatch (409 `content_hash_mismatch`) means the body was damaged in transit and is retried.
- Object format and namespaces are unchanged; no migration (`remote_storages.storage_type` is
  free text, new value `Dropbox`).

## 7. App registration (Rohit)

1. <https://www.dropbox.com/developers/apps> → **Create app**.
2. API: **Scoped access**. Access type: **App folder**. Name: e.g. `CloudLess` (the folder will be
   `Apps/CloudLess`; the name is visible to users).
3. **Settings** tab:
   - OAuth 2 → Redirect URIs: add `http://localhost:3000/api/storage/dropbox/callback`
     (and any `DROPBOX_REDIRECT_URI` value used in dev).
   - Allow public clients (Implicit Grant & PKCE): **Allow**.
   - Note the **App key**. The app secret is not used; do not put it anywhere.
4. **Permissions** tab: tick `account_info.read`, `files.metadata.read`, `files.content.read`,
   `files.content.write`; Submit.
5. While in development status, up to 500 users can link; apply for production status before
   general availability.
6. Set `DROPBOX_APP_KEY` for the desktop build (build-time `option_env!` or runtime env, exactly
   like `ONEDRIVE_CLIENT_ID`). Store it with the other build config (e.g. SSM / CI secret), not in
   the repo.

## 8. Live validation still needed

Not run (no real account in this change): consent + first backup, restore, the unlink →
reconnect flow, the actual token-endpoint error for a revoked token, real 429 behaviour under
load, and the scope list on the app console.
