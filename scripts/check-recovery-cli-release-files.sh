#!/usr/bin/env bash
#
# check-recovery-cli-release-files.sh: check the files a `cloudless-recover`
# release would upload before anything is attested or uploaded.
#
# <dist-dir> must hold exactly the three archives of <version>
# (linux-x86_64, linux-aarch64, macos-universal) and SHA256SUMS, nothing else.
# SHA256SUMS must list exactly those three archives, once each, and every
# hash must match. Used by .github/workflows/release-recovery-cli.yml in the
# release job and the dry-run job.
#
# Usage: check-recovery-cli-release-files.sh <dist-dir> <version>
# Prints the files and `RESULT:`.
# Exit status: 0 all good, 1 a file is missing, extra or wrong, 2 usage.

set -u
export LC_ALL=C

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <dist-dir> <version>" >&2
    exit 2
fi
DIST=$1
VERSION=$2
if [ ! -d "$DIST" ]; then
    echo "error: $DIST is not a folder" >&2
    exit 2
fi

if command -v sha256sum >/dev/null 2>&1; then
    HASHER=(sha256sum)
else
    HASHER=(shasum -a 256)
fi

EXPECTED=(
    "cloudless-recover-$VERSION-linux-aarch64.tar.gz"
    "cloudless-recover-$VERSION-linux-x86_64.tar.gz"
    "cloudless-recover-$VERSION-macos-universal.tar.gz"
)
FAILED=0

# Records a problem.
fail() {
    echo "FAIL $1"
    FAILED=1
}

# The folder holds exactly the archives and SHA256SUMS.
want=$(printf '%s\n' "${EXPECTED[@]}" SHA256SUMS | sort)
have=$(cd "$DIST" && find . -mindepth 1 -maxdepth 1 | sed 's|^\./||' | sort)
if [ "$want" = "$have" ]; then
    echo "OK files: $(echo "$have" | tr '\n' ' ')"
else
    fail "files differ from the expected set"
    diff <(echo "$want") <(echo "$have") | sed 's/^/    | /'
fi

# SHA256SUMS lists each archive exactly once, in "<hash>  <name>" form.
if [ -f "$DIST/SHA256SUMS" ]; then
    listed=$(sed -n 's/^[0-9a-f]\{64\}  \(.*\)$/\1/p' "$DIST/SHA256SUMS" | sort)
    lines=$(grep -c '' "$DIST/SHA256SUMS")
    if [ "$listed" = "$(printf '%s\n' "${EXPECTED[@]}" | sort)" ] && [ "$lines" -eq "${#EXPECTED[@]}" ]; then
        echo "OK SHA256SUMS lists the ${#EXPECTED[@]} archives"
    else
        fail "SHA256SUMS does not list exactly the ${#EXPECTED[@]} archives"
        sed 's/^/    | /' "$DIST/SHA256SUMS"
    fi
    if (cd "$DIST" && "${HASHER[@]}" -c SHA256SUMS); then
        echo "OK every hash in SHA256SUMS matches"
    else
        fail "a hash in SHA256SUMS does not match"
    fi
fi

if [ "$FAILED" -eq 0 ]; then
    echo "RESULT: PASS"
    exit 0
fi
echo "RESULT: FAIL"
exit 1
