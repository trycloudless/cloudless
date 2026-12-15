# Releasing `cloudless-recover`

How a maintainer releases the offline recovery tool (`rust/recovery_cli`).
User-facing download and verification steps are in
[../recovery-cli.md](../recovery-cli.md#7-release-builds).

The release is made by `.github/workflows/release-recovery-cli.yml` in this
(public) repository. It creates a **draft** GitHub release; only a maintainer
publishes it, by hand, in the GitHub UI. The workflow:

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
| `dry-run` | `contents: read` | Only when `dry_run` is true. Checks the files (`scripts/check-recovery-cli-release-files.sh`), renders the notes and writes what would be released to the job summary. Uploads nothing and creates no attestation (attestations are public records). |
| `release` | `contents: write`, `id-token: write`, `attestations: write` | Only when `dry_run` is false. Checks the files again, checks again that no release exists (a read-only token cannot see drafts), attests each archive and `SHA256SUMS`, runs `gh release create --draft --verify-tag` (`--prerelease` for `-rc.N` style tags), then downloads every asset of the draft, compares it with the built file and runs `gh attestation verify` on it. The job summary has the table; anything missing, extra or different fails the job. |

The release notes come from `.github/recovery-cli-release-notes.md.tmpl`,
rendered by `scripts/render-recovery-cli-release-notes.sh`.

Triggers:

- **Push of a tag `recovery-cli-v*`**: full run; ends with a draft release.
- **Manual run** (`workflow_dispatch`) with inputs `tag` and `dry_run`
  (default `true`). It must be started **from the tag** ("Use workflow from" =
  the tag, or `--ref <tag>` below), so the workflow file, the build and the
  attestation all come from the tagged commit. The guard refuses a run started
  from a branch.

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
4. **The tag push starts the full run**, which ends with a draft. A draft is
   not visible to the public. For a run without any side effect (the first
   time the workflow is used, after the workflow changed, or to re-check a
   tag), cancel the push-triggered run and start a dry run from the tag:

   ```
   gh workflow run release-recovery-cli.yml --ref recovery-cli-vX.Y.Z \
     -f tag=recovery-cli-vX.Y.Z -f dry_run=true
   ```

   Read the job summary (guard decision, files, checksums, notes). Then start
   the real run the same way with `-f dry_run=false`.
5. **Review the draft** under Releases: three archives and `SHA256SUMS`, the
   notes, the "Draft release" table in the run summary (every asset identical
   and attestation verified). Optionally download one archive and run the
   user steps from [../recovery-cli.md](../recovery-cli.md#download-and-check-a-release).
6. **Rohit publishes the draft by hand** in the GitHub UI. Decide there whether
   it is "latest"; the workflow never sets it.

## When something fails

- **Guard refused**: the log names the check. Fix the cause (wait for CI,
  bump the version, use an annotated tag on a `main` commit) and run again.
  If the tag itself is wrong, delete it (step below) and tag again.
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
