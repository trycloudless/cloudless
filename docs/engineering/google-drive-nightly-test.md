# Google Drive nightly test

`rust/core/tests/e2e_gdrive_restore.rs` (test `e2e_gdrive_backup_restore_and_new_computer`)
backs up to and restores from a real Google Drive through the same
`GoogleDriveStorageAdaptor` the desktop app uses. It runs every night from
`.github/workflows/nightly-google-drive.yml`, and can be started by hand from the Actions
tab (`workflow_dispatch`). It is `#[ignore]`d, so normal `cargo test` runs skip it.

## What it covers

- A dedicated, throwaway Google account. The OAuth client and scope are the desktop
  app's (`drive.file openid email`). The test starts from a stored refresh token.
- A per-run folder `cloudless-ci-<GITHUB_RUN_ID>-<GITHUB_RUN_ATTEMPT>` (a UUID when run
  locally), created through the Drive API in the account's root, used as the storage root.
- Computer A signs up a new CloudLess account on a local API server, registers the Drive
  storage and backs up about 19 MiB: small, unicode and odd-named files, a hidden file, an
  empty file, exactly 4 MiB, 4 MiB + 1, about 10 MiB, and two identical files.
- Three files change (one only in its last chunk) and one is added. A second backup uploads
  only those four, and only the changed chunks of the big file.
- Dedup is checked twice: by the backup events (`deduplicated` per chunk) and by counting
  the objects on Drive, which must equal the distinct chunks backed up.
- Version 1 and the latest version are restored into empty folders. Every file's SHA-256
  must match, and the restore must report no missing chunks.
- Computer B, with fresh local data, signs in, unlocks with the password, finds the same
  backup on Google Drive and restores the latest version. Every SHA-256 must match.
- The run folder is deleted at the end, even when the test fails. Each run first deletes
  `cloudless-ci-*` folders older than 7 days that an earlier run could not clean up.
  Nothing without that prefix is ever deleted: the name and folder type are read back
  from Drive before each delete.

The upload stays under about 25 MiB per run.

## What it does not cover

- The desktop browser sign-in, the consent screen and reauth. These need a person; they
  have unit tests in `rust/tauri/src/google_auth.rs`. Google lets people untick the Drive
  box on its consent screen; the app then refuses the token (only `openid email` granted),
  registers nothing, and shows a "Google Drive permission is needed" notice with Try again
  instead of an error. The hint before Connect and Reconnect asks people to leave the box
  ticked.
- Revoked or expired refresh tokens, Drive quota errors and rate limits, and large files.
- Google Drive on pull requests. It runs nightly only, because it needs the account's
  secrets, which are only available to `main`.

## Where the credentials live

Three secrets in the GitHub environment `drive-test`, which only the `main` branch may use:

| Secret | Value |
|---|---|
| `GDRIVE_TEST_CLIENT_ID` | the desktop app's OAuth client id |
| `GDRIVE_TEST_CLIENT_SECRET` | the desktop app's OAuth client secret |
| `GDRIVE_TEST_REFRESH_TOKEN` | the test account's refresh token |

Only the test step receives them. The test never prints a token, the credentials'
`Debug` output is redacted, error messages hold only the HTTP status and Google's error
code, and the API server never sees Drive credentials (storage settings are encrypted on
the device). GitHub also masks secret values in logs. Do not turn on HTTP debug logging
(`RUST_LOG=reqwest=debug` or similar) in the workflow.

A copy for local runs is kept in `~/.config/cloudless-sanity/gdrive-ci.env` (mode 0600).

## Re-authorising

Needed when the refresh token stops working (the test fails with "Google token refresh failed"
with `invalid_grant`), when the test account's password changes, or to rotate the token.
`gh` must be signed in with admin rights on the repository.

```sh
python3 scripts/gdrive-ci-authorize.py \
  --expect-email <test account email> \
  --env-file ~/.config/cloudless-sanity/staging.env
```

The script:

1. Reads only `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` from the env file. It parses
   the file as text and never executes it.
2. Opens the browser for Google sign-in (loopback redirect on 127.0.0.1 with state and
   PKCE, the app's scope, offline access, consent and account chooser). Sign in as the
   test account and tick the Drive permission.
3. Checks that the signed-in, verified email is `--expect-email` and that `drive.file`
   was granted. If not, it revokes the new token and stores nothing.
4. Creates or updates the `drive-test` environment so only `main` may deploy to it.
5. Sets the three secrets with `gh secret set`, values on stdin.
6. Writes the same three values to `~/.config/cloudless-sanity/gdrive-ci.env`, mode 0600.

It never prints a secret or token. Its unit tests run with
`python3 scripts/test_gdrive_ci_authorize.py`. Signing in again issues a new refresh token;
the old one keeps working until Google expires or revokes it.

## Running it locally

Start Postgres and an API server that allows two computers per account:

```sh
LIMITS_MODE=unlimited cargo run -p api_server
```

Then run the test with the credentials exported into the test process only, so they do not
stay in your shell:

```sh
(set -a; . ~/.config/cloudless-sanity/gdrive-ci.env; set +a;
 cargo test -p cloudless_core --test e2e_gdrive_restore -- --ignored --nocapture)
```

`API_BASE_URL` selects another server (default `http://localhost:9099`). If a variable is
missing the test fails at once and names it. A local run creates its own
`cloudless-ci-<uuid>` folder in the test account's Drive and deletes it at the end.

## When it fails

- "Google token refresh failed (400 Bad Request) invalid_grant": re-authorise (above).
- An object count one higher than expected: Drive's search did not yet see a chunk
  uploaded moments before, so the same chunk was uploaded twice. Re-run; if it repeats,
  the adaptor's existence check needs a look.
- A run folder left behind after a cancelled run is removed by a later run after 7 days,
  or can be deleted by hand in the test account's Drive.
