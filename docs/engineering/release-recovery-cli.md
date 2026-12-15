# Releasing `cloudless-recover`

How a maintainer releases the offline recovery tool (`rust/recovery_cli`).
User-facing download and verification steps are in
[../recovery-cli.md](../recovery-cli.md#7-release-builds).

The release is made by `.github/workflows/release-recovery-cli.yml` in this
(public) repository, in two runs:

1. **Pushing the tag** starts an automatic **dry run**: guard, build and a
   summary of what would be released. No attestation, no release.
2. **A manual run from the tag with `dry_run=false`** repeats the guard and
   the build, attests the files and creates a **draft** GitHub release.

Only a maintainer publishes the draft, by hand, in the GitHub UI. The
workflow:

- uses no secret other than the automatic `GITHUB_TOKEN` and no environment;
- does not sign or notarise anything (see [Later: Apple notarisation](#later-apple-notarisation));
- never publishes a release, never marks one as latest, never pushes a tag and
  never touches another repository.

Trust in a release comes from the public source, `SHA256SUMS`, a keyless build
provenance attestation for every file (`actions/attest-build-provenance`) and
the build-from-source command in the release notes.

## What the workflow checks and does

| Job | Permissions | What it does |
|---|---|---|
| `self-test` | `contents: read` | Shellcheck and `scripts/test-recovery-cli-release-guard.sh`. Also the only job on pull requests that change the release scripts. |
| `guard` | `contents: read`, `actions: read` | `scripts/recovery-cli-release-guard.sh check <tag>`: the run is on the tag itself; the tag name is `recovery-cli-vX.Y.Z[-pre]`; it is an **annotated** tag; it points at the run's commit; the commit is on `main`; `rust/recovery_cli/Cargo.toml` at that commit has the same version; the newest **Unit & Integration Tests** and **Functional Tests (E2E)** runs on the commit succeeded; no release (draft or published) exists for the tag. Any doubt (API error, CI still running) refuses. |
| `build` | `contents: read` | The reusable `.github/workflows/recovery-cli-build.yml` at the tag, without the Rust cache: three archives, `SHA256SUMS`, every archive run against the fixture on the runners and in debian and alpine containers. This is the **Recovery CLI Build** check for the tagged commit (that workflow runs on pull requests only, so the merge commit itself has no run). |
| `dry-run` | `contents: read` | On every tag push, and on a manual run with `dry_run` true (the default). Checks the files (`scripts/check-recovery-cli-release-files.sh`), renders the notes and writes what would be released to the job summary. Uploads nothing and creates no attestation (attestations are public records). |
| `release` | `contents: write`, `id-token: write`, `attestations: write` | Only on a manual run (`workflow_dispatch`) with `dry_run` false; a tag push never reaches it. The decision is `recovery-cli-release-guard.sh release-mode`, and the job's `if` checks the event again. Checks the files again, checks again that no release exists (a read-only token cannot see drafts), attests each archive and `SHA256SUMS`, runs `gh release create --draft --verify-tag` (`--prerelease` for `-rc.N` style tags), then downloads every asset of the draft, compares it with the built file and runs `gh attestation verify` on it. The job summary has the table; anything missing, extra or different fails the job. |

The release notes come from `.github/recovery-cli-release-notes.md.tmpl`,
rendered by `scripts/render-recovery-cli-release-notes.sh`.

Triggers:

- **Push of a tag `recovery-cli-v*`**: dry run only (guard, build, summary).
  It never attests or uploads anything, whatever the inputs.
- **Manual run** (`workflow_dispatch`) with inputs `tag` and `dry_run`
  (default `true`). Only `dry_run=false` creates the draft. It must be started
  **from the tag** ("Use workflow from" = the tag, or `--ref <tag>` below), so
  the workflow file, the build and the attestation all come from the tagged
  commit. The guard refuses a run started from a branch.

Runs for the same tag share a concurrency group: a manual run started while
the tag-push dry run is still going waits for it.

## Procedure

1. **Bump the version** in `rust/recovery_cli/Cargo.toml` in a pull request
   (and `rust/Cargo.lock`, via `cargo check -p recovery_cli`). Merge it once
   its checks pass.
2. **Wait for main CI**: the **Unit & Integration Tests** and **Functional
   Tests (E2E)** runs on the merge commit must have finished green. The guard
   refuses otherwise.
3. **Rohit approves the release and pushes the annotated tag** on that merge
   commit:

   ```
   git fetch origin
   git tag -a recovery-cli-vX.Y.Z -m "cloudless-recover X.Y.Z" <merge-commit>
   git push origin recovery-cli-vX.Y.Z
   ```

   A lightweight tag (`git tag` without `-a`) is refused. A prerelease uses a
   suffix, for example `recovery-cli-v0.2.0-rc.1` with version `0.2.0-rc.1`.
4. **The tag push starts the automatic dry run.** It runs the guard and the
   full build (every archive verified against the fixture) and writes what
   would be released to the job summary. Nothing is attested or uploaded.
5. **Review the dry run**: the guard decision, the files, their checksums and
   the rendered release notes in the run summary.
6. **Start the release run by hand**, from the tag, with `dry_run=false`:

   ```
   gh workflow run release-recovery-cli.yml --ref recovery-cli-vX.Y.Z \
     -f tag=recovery-cli-vX.Y.Z -f dry_run=false
   ```

   (Or Actions › Release Recovery CLI › Run workflow, choose the tag under
   "Use workflow from", enter the tag and untick "Dry run".) The guard runs
   again, the build runs again from scratch, and the `release` job attests the
   files and creates the draft.
7. **Review the draft** under Releases: three archives and `SHA256SUMS`, the
   notes, the "Draft release" table in the run summary (every asset identical
   and attestation verified). Optionally download one archive and run the
   user steps from [../recovery-cli.md](../recovery-cli.md#download-and-check-a-release).
   The checksums can differ from the dry run's: the builds are not
   byte-for-byte reproducible. What counts is the release run's own files,
   checksums and attestations.
8. **Rohit publishes the draft by hand** in the GitHub UI. Decide there whether
   it is "latest"; the workflow never sets it.

A dry run can be repeated at any time with the same command and
`-f dry_run=true`.

## When something fails

- **Guard refused**: the log names the check. Fix the cause (wait for CI,
  bump the version, use an annotated tag on a `main` commit) and run again.
  If the tag itself is wrong, delete it (step below) and tag again.
- **Dry run failed**: nothing was attested or uploaded. Fix the cause; if it
  needs a code change, delete the tag and release a new version.
- **Build or verify failed**: nothing was uploaded. Fix on `main` with a new
  version and a new tag; do not move the tag.
- **Release job failed after the draft was created**: delete the draft
  (`gh release delete recovery-cli-vX.Y.Z --repo trycloudless/cloudless`;
  for a draft this leaves the tag), then re-run the failed jobs. If the
  problem needs a code change, also delete the tag and release a new version.
- **Deleting a tag** that was never published:
  `git push origin :refs/tags/recovery-cli-vX.Y.Z` and
  `git tag -d recovery-cli-vX.Y.Z`.
- **Never re-use a published tag** and never replace the files of a published
  release. If a published release is wrong, publish a new version and mark
  the old release in its notes.
- Attestations of a failed run stay on the repository's Attestations page.
  They describe files that were really built by the workflow, so they do no
  harm, but only the files of a published release are a release.

## Recommended repository setting (Rohit)

Not required, but recommended: a **tag ruleset** for `refs/tags/recovery-cli-v*`
(Settings › Rules › Rulesets › New tag ruleset) that restricts creation,
update and deletion, with only repository admins allowed to bypass. Then only
Rohit can create or move a release tag, and nobody can rewrite a published
one. Deleting a failed, unpublished tag then needs the admin bypass.

## Later: Apple notarisation

Not done, by decision (15 Dec 2026). If added later it needs an Apple
Developer ID (paid membership), its certificate and notary credentials as
secrets in a protected `release` environment (required reviewer, limited to
`recovery-cli-v*` tags), and a separate job that only signs
(`codesign --options runtime`) and notarises (`xcrun notarytool submit`) the
built universal binary, without running cargo or any build tool next to the
secrets. A bare binary cannot be stapled, so first use needs Apple's online
check; a signed `.pkg` or `.dmg` could carry a stapled ticket. Until then the
release notes say plainly that the macOS binary is unsigned and how to start
it.
