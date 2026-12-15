#!/usr/bin/env bash
#
# recovery-cli-release-guard.sh: decide whether a `recovery-cli-v*` tag may be
# turned into a (draft) GitHub release of `cloudless-recover`.
#
# Used by .github/workflows/release-recovery-cli.yml. The checks fail closed:
# anything that cannot be confirmed (an API error, a missing CI run) refuses
# the release. Nothing here writes to git or to GitHub.
#
# Usage:
#   recovery-cli-release-guard.sh check <tag>
#       Every check, in order:
#         1. the tag name is recovery-cli-vMAJOR.MINOR.PATCH[-PRERELEASE]
#         2. the tag exists locally and is an ANNOTATED tag
#         3. (if EXPECT_COMMIT is set) the tag points at that commit
#         4. the tagged commit is an ancestor of $MAIN_REF
#         5. rust/recovery_cli/Cargo.toml at that commit has the tag's version
#         6. each workflow in $REQUIRED_WORKFLOWS has a successful run on the
#            commit (newest run wins; missing, running or failed = refuse)
#         7. no release (draft or published) exists for the tag
#   recovery-cli-release-guard.sh release-absent <tag>
#       Only check 7. The release job runs it again with its write token,
#       because a token with `contents: read` cannot see draft releases.
#   recovery-cli-release-guard.sh release-mode <event-name> <dry-run-input>
#       Decides whether the run may create the draft release. Only a manual
#       run (`workflow_dispatch`) with dry_run exactly `false` may; a tag push
#       and anything else is a dry run. Prints `dry_run=true|false` (also to
#       $GUARD_OUTPUT if set) and exits 0.
#
# Environment:
#   GUARD_REPO          owner/name for the API checks (default: $GITHUB_REPOSITORY,
#                       else trycloudless/cloudless)
#   MAIN_REF            git ref of main (default: origin/main)
#   EXPECT_COMMIT       if set, the full SHA the tag must point at
#   REQUIRED_WORKFLOWS  space-separated workflow file names whose runs on the
#                       commit must have succeeded (default: the two
#                       required-for-main workflows, see below)
#   GH                  the gh command (default: gh; the self-test mocks it)
#   GUARD_OUTPUT        if set, `version=`, `commit=` and `prerelease=` lines
#                       (check) or the `dry_run=` line (release-mode) are
#                       appended to this file (e.g. $GITHUB_OUTPUT)
#
# Output: one `OK <check>` / `REFUSED <check>: <why>` line per check, then a
# `DECISION:` line. Never prints tokens or other secrets.
# Exit status: 0 allowed, 1 refused, 2 usage error.

set -u
export LC_ALL=C

GUARD_REPO=${GUARD_REPO:-${GITHUB_REPOSITORY:-trycloudless/cloudless}}
MAIN_REF=${MAIN_REF:-origin/main}
EXPECT_COMMIT=${EXPECT_COMMIT:-}
# "Unit & Integration Tests" and "Functional Tests (E2E)". The "Recovery CLI
# Build" workflow runs on pull requests only, so it has no run on the merge
# commit; the release workflow runs it itself (job `build`) and the release
# job depends on it.
REQUIRED_WORKFLOWS=${REQUIRED_WORKFLOWS:-unit-integration-tests.yml functional-tests.yml}
GH=${GH:-gh}
GUARD_OUTPUT=${GUARD_OUTPUT:-}

TAG_PATTERN='^recovery-cli-v([0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?)$'

REFUSED=0

# Prints a passed check.
ok() {
    echo "OK $1"
}

# Prints a refused check and remembers the refusal. $1 = check, $2 = reason.
refuse() {
    echo "REFUSED $1: $2"
    REFUSED=1
}

# Prints the final decision and exits with its status.
finish() {
    if [ "$REFUSED" -eq 0 ]; then
        echo "DECISION: release allowed for $TAG"
        exit 0
    fi
    echo "DECISION: release REFUSED for $TAG"
    exit 1
}

# Check 7: no release of any kind exists for the tag. Lists releases (the
# by-tag endpoint hides drafts) and fails closed on an API error.
check_release_absent() {
    local found
    if ! found=$("$GH" api --paginate "repos/$GUARD_REPO/releases?per_page=100" \
        --jq ".[] | select(.tag_name == \"$TAG\") | \"\\(.id) draft=\\(.draft)\""); then
        refuse "no release exists" "could not list the releases of $GUARD_REPO"
        return
    fi
    if [ -n "$found" ]; then
        refuse "no release exists" "a release for $TAG already exists ($(echo "$found" | tr '\n' ' ')); never overwrite a release"
        return
    fi
    ok "no release exists for $TAG"
}

# Check 6: the newest run of each required workflow on $COMMIT succeeded.
check_ci() {
    local workflow state
    for workflow in $REQUIRED_WORKFLOWS; do
        if ! state=$("$GH" api "repos/$GUARD_REPO/actions/workflows/$workflow/runs?head_sha=$COMMIT&per_page=1" \
            --jq '.workflow_runs[0] // empty | "\(.status) \(.conclusion) \(.html_url)"'); then
            refuse "CI $workflow" "could not read its runs from the API"
            continue
        fi
        case "$state" in
            "") refuse "CI $workflow" "no run on $COMMIT" ;;
            "completed success "*) ok "CI $workflow succeeded on $COMMIT (${state#completed success })" ;;
            *) refuse "CI $workflow" "newest run on $COMMIT is '$state'" ;;
        esac
    done
}

# release-mode: fail safe, so anything unexpected is a dry run.
if [ "${1:-}" = "release-mode" ]; then
    if [ "$#" -ne 3 ]; then
        echo "usage: $0 release-mode <event-name> <dry-run-input>" >&2
        exit 2
    fi
    if [ "$2" = "workflow_dispatch" ] && [ "$3" = "false" ]; then
        DRY_RUN=false
        echo "manual run with dry_run=false: the draft release will be created"
    else
        DRY_RUN=true
        echo "event '$2' with dry_run='$3': dry run, nothing is attested or uploaded"
    fi
    echo "dry_run=$DRY_RUN"
    if [ -n "$GUARD_OUTPUT" ]; then
        echo "dry_run=$DRY_RUN" >>"$GUARD_OUTPUT"
    fi
    exit 0
fi

if [ "$#" -ne 2 ]; then
    echo "usage: $0 check|release-absent <tag>" >&2
    exit 2
fi
MODE=$1
TAG=$2

if [[ ! "$TAG" =~ $TAG_PATTERN ]]; then
    refuse "tag name" "'$TAG' does not match recovery-cli-vX.Y.Z[-pre]"
    finish
fi
VERSION=${BASH_REMATCH[1]}
case "$VERSION" in
    *-*) PRERELEASE=true ;;
    *) PRERELEASE=false ;;
esac

case "$MODE" in
    release-absent)
        check_release_absent
        finish
        ;;
    check) ;;
    *)
        echo "usage: $0 check|release-absent <tag>" >&2
        exit 2
        ;;
esac

ok "tag name $TAG (version $VERSION, prerelease=$PRERELEASE)"

# Check 2: annotated, not lightweight. Later checks need the commit, so stop
# here if the tag is missing.
if ! git rev-parse -q --verify "refs/tags/$TAG" >/dev/null; then
    refuse "tag exists" "refs/tags/$TAG is not in this clone"
    finish
fi
TAG_TYPE=$(git cat-file -t "refs/tags/$TAG")
if [ "$TAG_TYPE" = "tag" ]; then
    ok "annotated tag"
else
    refuse "annotated tag" "$TAG is a lightweight tag (points at a $TAG_TYPE); push an annotated tag (git tag -a)"
fi
COMMIT=$(git rev-parse "refs/tags/$TAG^{commit}")

# Check 3: the workflow builds the commit it was started for.
if [ -n "$EXPECT_COMMIT" ]; then
    if [ "$COMMIT" = "$EXPECT_COMMIT" ]; then
        ok "tag points at the workflow commit $COMMIT"
    else
        refuse "tag commit" "$TAG points at $COMMIT, the workflow runs on $EXPECT_COMMIT"
    fi
fi

# Check 4: only code that went through main is released.
if ! git rev-parse -q --verify "$MAIN_REF^{commit}" >/dev/null; then
    refuse "on main" "$MAIN_REF is not in this clone"
elif git merge-base --is-ancestor "$COMMIT" "$MAIN_REF"; then
    ok "commit $COMMIT is on $MAIN_REF"
else
    refuse "on main" "commit $COMMIT is not an ancestor of $MAIN_REF"
fi

# Check 5: the first `version = "..."` line is the [package] version.
CARGO_VERSION=$(git show "$COMMIT:rust/recovery_cli/Cargo.toml" 2>/dev/null |
    sed -n 's/^version = "\([^"]*\)"$/\1/p' | head -n 1)
if [ "$CARGO_VERSION" = "$VERSION" ]; then
    ok "rust/recovery_cli/Cargo.toml version $CARGO_VERSION"
else
    refuse "version" "rust/recovery_cli/Cargo.toml at $COMMIT says '${CARGO_VERSION:-none}', the tag says '$VERSION'"
fi

check_ci
check_release_absent

if [ -n "$GUARD_OUTPUT" ] && [ "$REFUSED" -eq 0 ]; then
    {
        echo "version=$VERSION"
        echo "commit=$COMMIT"
        echo "prerelease=$PRERELEASE"
    } >>"$GUARD_OUTPUT"
fi
finish
