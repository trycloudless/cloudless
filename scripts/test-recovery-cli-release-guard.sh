#!/usr/bin/env bash
#
# test-recovery-cli-release-guard.sh: self-test of
# scripts/recovery-cli-release-guard.sh and
# scripts/render-recovery-cli-release-notes.sh and
# scripts/check-recovery-cli-release-files.sh.
#
# Builds a throw-away git repository with fixture tags (a good annotated tag,
# a lightweight tag, a tag whose Cargo.toml version differs, a tag on a commit
# that is not on main, a prerelease tag) and a fake `gh` whose answers come
# from environment variables, then checks that the guard allows only the good
# cases and names the reason when it refuses. No network, no real GitHub.
# Runs in .github/workflows/release-recovery-cli.yml on pull requests.
#
# Usage: test-recovery-cli-release-guard.sh
# Exit status: 0 all cases passed, 1 a case failed.

set -u
export LC_ALL=C

ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd -P)
GUARD="$ROOT/scripts/recovery-cli-release-guard.sh"
RENDER="$ROOT/scripts/render-recovery-cli-release-notes.sh"
CHECK_FILES="$ROOT/scripts/check-recovery-cli-release-files.sh"
TEMPLATE="$ROOT/.github/recovery-cli-release-notes.md.tmpl"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/cloudless-release-guard-test.XXXXXX") || exit 1
trap 'rm -rf -- "$WORK"' EXIT
PASSED=0
FAILED=0

# Git without the user's config, signing or hooks.
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid
export GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid

# --- fake gh -----------------------------------------------------------------
# Answers the two API calls the guard makes with what the jq filter would have
# printed:
#   releases list: $MOCK_RELEASES (empty = no release for the tag)
#   workflow runs: $MOCK_CI_<file name, non-alphanumerics as _> if set, else
#                  $MOCK_CI ("" = no run, else "<status> <conclusion> <url>")
#   MOCK_API_FAIL=1 makes every call fail like an HTTP error.
mkdir -p "$WORK/bin"
cat >"$WORK/bin/gh" <<'MOCK'
#!/bin/sh
[ "${MOCK_API_FAIL:-0}" = 1 ] && { echo "gh: HTTP 500" >&2; exit 1; }
for arg in "$@"; do
    case "$arg" in
        repos/*/releases\?*)
            [ -n "${MOCK_RELEASES:-}" ] && echo "$MOCK_RELEASES"
            exit 0 ;;
        repos/*/actions/workflows/*/runs\?*)
            wf=${arg#*/actions/workflows/}
            wf=${wf%%/*}
            var="MOCK_CI_$(printf '%s' "$wf" | tr -c 'A-Za-z0-9' '_')"
            eval "value=\${$var-\${MOCK_CI-}}"
            # shellcheck disable=SC2154  # set by eval
            [ -n "$value" ] && echo "$value"
            exit 0 ;;
    esac
done
echo "fake gh: unexpected call: $*" >&2
exit 1
MOCK
chmod +x "$WORK/bin/gh"
export GH="$WORK/bin/gh"

# --- fixture repository --------------------------------------------------------
REPO="$WORK/repo"
git init -q -b main "$REPO"
cd "$REPO" || exit 1

# Commits rust/recovery_cli/Cargo.toml with version $1; message $2.
commit_version() {
    mkdir -p rust/recovery_cli
    printf '[package]\nname = "recovery_cli"\nversion = "%s"\nedition = "2024"\n\n[dependencies]\nfoo = { version = "9.9.9" }\n' "$1" \
        >rust/recovery_cli/Cargo.toml
    git add rust/recovery_cli/Cargo.toml
    git commit -q -m "$2"
}

commit_version 1.2.3 "release 1.2.3"
git tag -a recovery-cli-v1.2.3 -m "cloudless-recover 1.2.3"
git tag -a recovery-cli-v9.9.9 -m "version in Cargo.toml is 1.2.3"
GOOD_COMMIT=$(git rev-parse HEAD)
commit_version 2.0.0-rc.1 "release candidate"
git tag -a recovery-cli-v2.0.0-rc.1 -m "cloudless-recover 2.0.0-rc.1"
# A commit on a side branch, never merged into main.
git checkout -q -b side
commit_version 3.0.0 "not on main"
git tag -a recovery-cli-v3.0.0 -m "not on main"
git checkout -q main

export MAIN_REF=main
export GUARD_REPO=example/cloudless
unset EXPECT_COMMIT GUARD_OUTPUT MOCK_RELEASES MOCK_API_FAIL
export MOCK_CI="completed success https://example.invalid/run/1"

# Runs the guard with "$@", output in $WORK/out.log, exit code in RC.
run_guard() {
    "$GUARD" "$@" >"$WORK/out.log" 2>&1
    RC=$?
}

# Records a case. $1 = description, $2 = expected exit code, $3 = text the
# output must contain (may be empty).
expect() {
    if [ "$RC" -eq "$2" ] && { [ -z "$3" ] || grep -F -q -- "$3" "$WORK/out.log"; }; then
        PASSED=$((PASSED + 1))
        echo "PASS $1"
    else
        FAILED=$((FAILED + 1))
        echo "FAIL $1 (exit $RC, wanted $2 and '$3')"
        sed 's/^/    | /' "$WORK/out.log"
    fi
}

# --- guard: allowed ------------------------------------------------------------
: >"$WORK/github_output"
GUARD_OUTPUT="$WORK/github_output" EXPECT_COMMIT=$GOOD_COMMIT run_guard check recovery-cli-v1.2.3
expect "good annotated tag on main is allowed" 0 "DECISION: release allowed"
grep -q -x "version=1.2.3" "$WORK/github_output" &&
    grep -q -x "commit=$GOOD_COMMIT" "$WORK/github_output" &&
    grep -q -x "prerelease=false" "$WORK/github_output"
RC=$?
cp "$WORK/github_output" "$WORK/out.log"
expect "allowed run writes version, commit and prerelease=false outputs" 0 ""

: >"$WORK/github_output"
GUARD_OUTPUT="$WORK/github_output" run_guard check recovery-cli-v2.0.0-rc.1
expect "prerelease tag is allowed" 0 "prerelease=true"
grep -q -x "prerelease=true" "$WORK/github_output"
RC=$?
expect "prerelease tag writes prerelease=true" 0 ""

# --- guard: refused --------------------------------------------------------------
for bad in recovery-cli-1.2.3 recovery-cli-v1.2 v1.2.3 recovery-cli-v1.2.3- recovery-cli-v01.2.3x "recovery-cli-v1.2.3 " recovery-cli-v1.2.3+build; do
    run_guard check "$bad"
    expect "bad tag name '$bad' is refused" 1 "REFUSED tag name"
done

# A lightweight tag on the good commit.
git tag recovery-cli-v1.2.4 "$GOOD_COMMIT"
run_guard check recovery-cli-v1.2.4
expect "lightweight tag is refused" 1 "lightweight tag"

run_guard check recovery-cli-v9.9.9
expect "version mismatch is refused" 1 "Cargo.toml at $GOOD_COMMIT says '1.2.3', the tag says '9.9.9'"

run_guard check recovery-cli-v3.0.0
expect "commit not on main is refused" 1 "is not an ancestor of main"

run_guard check recovery-cli-v7.7.7
expect "missing tag is refused" 1 "is not in this clone"

EXPECT_COMMIT=0000000000000000000000000000000000000000 run_guard check recovery-cli-v1.2.3
expect "tag not at the workflow commit is refused" 1 "REFUSED tag commit"

MOCK_RELEASES="12345 draft=true" run_guard check recovery-cli-v1.2.3
expect "existing draft release is refused" 1 "already exists (12345 draft=true"

MOCK_RELEASES="12345 draft=false" run_guard release-absent recovery-cli-v1.2.3
expect "release-absent: existing release is refused" 1 "never overwrite"

run_guard release-absent recovery-cli-v1.2.3
expect "release-absent: no release is allowed" 0 "OK no release exists"

MOCK_CI="" run_guard check recovery-cli-v1.2.3
expect "no CI run on the commit is refused" 1 "REFUSED CI unit-integration-tests.yml: no run"

MOCK_CI_functional_tests_yml="completed failure https://example.invalid/run/2" run_guard check recovery-cli-v1.2.3
expect "failed Functional Tests run is refused" 1 "REFUSED CI functional-tests.yml: newest run on"

MOCK_CI="in_progress  https://example.invalid/run/3" run_guard check recovery-cli-v1.2.3
expect "CI still running is refused" 1 "is 'in_progress"

MOCK_API_FAIL=1 run_guard check recovery-cli-v1.2.3
expect "API error fails closed" 1 "could not list the releases"

MOCK_API_FAIL=1 run_guard release-absent recovery-cli-v1.2.3
expect "release-absent: API error fails closed" 1 "DECISION: release REFUSED"

run_guard check
expect "missing argument is a usage error" 2 "usage:"

run_guard publish recovery-cli-v1.2.3
expect "unknown mode is a usage error" 2 "usage:"

# --- release mode: only a manual run with dry_run=false releases ----------------------
# Runs release-mode and records whether it printed dry_run=$4.
# $1 = description, $2 = event name, $3 = dry_run input, $4 = expected value.
expect_mode() {
    : >"$WORK/mode_output"
    GUARD_OUTPUT="$WORK/mode_output" run_guard release-mode "$2" "$3"
    if [ "$RC" -eq 0 ] && grep -q -x "dry_run=$4" "$WORK/mode_output"; then
        RC=0
    else
        RC=1
    fi
    expect "$1" 0 ""
}
expect_mode "release-mode: tag push is a dry run" push "" true
expect_mode "release-mode: tag push stays a dry run even with dry_run=false" push false true
expect_mode "release-mode: manual run with dry_run=true is a dry run" workflow_dispatch true true
expect_mode "release-mode: manual run with dry_run=false creates the draft" workflow_dispatch false false
expect_mode "release-mode: manual run with an empty input is a dry run" workflow_dispatch "" true
expect_mode "release-mode: manual run with 'False' is a dry run (exact match only)" workflow_dispatch False true
expect_mode "release-mode: pull_request with dry_run=false is a dry run" pull_request false true
run_guard release-mode push
expect "release-mode: missing argument is a usage error" 2 "usage:"

# --- release files -----------------------------------------------------------------
FILES="$WORK/files"
mkdir -p "$FILES"
for system in linux-aarch64 linux-x86_64 macos-universal; do
    echo "archive $system" >"$FILES/cloudless-recover-1.2.3-$system.tar.gz"
done
(cd "$FILES" && if command -v sha256sum >/dev/null; then sha256sum ./*.tar.gz; else shasum -a 256 ./*.tar.gz; fi |
    sed 's|  \./|  |' >SHA256SUMS)

# Runs the file check with "$@", output in $WORK/out.log, exit code in RC.
run_check_files() {
    "$CHECK_FILES" "$@" >"$WORK/out.log" 2>&1
    RC=$?
}

run_check_files "$FILES" 1.2.3
expect "release files: three archives and SHA256SUMS pass" 0 "RESULT: PASS"

run_check_files "$FILES" 1.2.4
expect "release files: archives of another version fail" 1 "files differ"

echo extra >"$FILES/notes.txt"
run_check_files "$FILES" 1.2.3
expect "release files: an extra file fails" 1 "files differ"
rm "$FILES/notes.txt"

echo tampered >>"$FILES/cloudless-recover-1.2.3-linux-x86_64.tar.gz"
run_check_files "$FILES" 1.2.3
expect "release files: a changed archive fails its hash" 1 "does not match"

cp "$FILES/SHA256SUMS" "$WORK/sums.bak"
head -n 2 "$WORK/sums.bak" >"$FILES/SHA256SUMS"
run_check_files "$FILES" 1.2.3
expect "release files: SHA256SUMS missing an archive fails" 1 "does not list exactly"

rm "$FILES/cloudless-recover-1.2.3-macos-universal.tar.gz"
run_check_files "$FILES" 1.2.3
expect "release files: a missing archive fails" 1 "files differ"

run_check_files "$FILES"
expect "release files: missing argument is a usage error" 2 "usage:"

# --- release notes -----------------------------------------------------------------
DIST="$WORK/dist"
mkdir -p "$DIST"
SUM_A=$(printf 'a%.0s' $(seq 64))
SUM_B=$(printf 'b%.0s' $(seq 64))
SUM_C=$(printf 'c%.0s' $(seq 64))
{
    echo "$SUM_A  cloudless-recover-1.2.3-linux-aarch64.tar.gz"
    echo "$SUM_B  cloudless-recover-1.2.3-linux-x86_64.tar.gz"
    echo "$SUM_C  cloudless-recover-1.2.3-macos-universal.tar.gz"
} >"$DIST/SHA256SUMS"

# Runs the renderer with "$@", output in $WORK/out.log, exit code in RC.
run_render() {
    "$RENDER" "$@" >"$WORK/out.log" 2>&1
    RC=$?
}

run_render "$TEMPLATE" recovery-cli-v1.2.3 1.2.3 "$DIST"
expect "notes render" 0 "$SUM_C  cloudless-recover-1.2.3-macos-universal.tar.gz"
# shellcheck disable=SC2016  # literal backticks
expect "notes list each archive" 0 '- `cloudless-recover-1.2.3-linux-aarch64.tar.gz`: Linux, 64-bit Arm'
expect "notes hold the build-from-source command for the tag" 0 "--tag recovery-cli-v1.2.3 recovery_cli --locked"
expect "notes say the macOS binary is not signed" 0 "not signed or notarised"
expect "notes name the quarantine command" 0 "xattr -dr com.apple.quarantine cloudless-recover-1.2.3-macos-universal"
expect "notes name gh attestation verify" 0 "gh attestation verify cloudless-recover-1.2.3-<system>.tar.gz --repo trycloudless/cloudless"
! grep -q '@[A-Z_]*@' "$WORK/out.log"
RC=$?
expect "notes keep no placeholder" 0 ""

run_render "$TEMPLATE" recovery-cli-v1.2.4 1.2.3 "$DIST"
expect "notes: tag and version differ is a usage error" 2 "does not match"

echo "$SUM_A  cloudless-recover-1.2.2-linux-x86_64.tar.gz" >>"$DIST/SHA256SUMS"
run_render "$TEMPLATE" recovery-cli-v1.2.3 1.2.3 "$DIST"
expect "notes: archive of another version is refused" 1 "not a known archive"

echo "not-a-hash  cloudless-recover-1.2.3-linux-x86_64.tar.gz" >"$DIST/SHA256SUMS"
run_render "$TEMPLATE" recovery-cli-v1.2.3 1.2.3 "$DIST"
expect "notes: malformed SHA256SUMS is refused" 1 "unexpected SHA256SUMS line"

printf '@TAG@ @NEW_THING@\n' >"$WORK/bad.tmpl"
echo "$SUM_A  cloudless-recover-1.2.3-linux-x86_64.tar.gz" >"$DIST/SHA256SUMS"
run_render "$WORK/bad.tmpl" recovery-cli-v1.2.3 1.2.3 "$DIST"
expect "notes: unknown placeholder is refused" 1 "placeholder @NEW_THING@ left"

TOTAL=$((PASSED + FAILED))
if [ "$FAILED" -eq 0 ]; then
    echo "RESULT: PASS ($PASSED/$TOTAL cases)"
    exit 0
fi
echo "RESULT: FAIL ($FAILED of $TOTAL cases failed)"
exit 1
