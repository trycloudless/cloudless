#!/bin/sh
#
# verify-recovery-cli-artifact.sh: run a built `cloudless-recover` binary
# against the release fixture and check what it does, byte for byte.
#
# The fixture is written by the ignored test
# rust/recovery_cli/tests/artifact_fixture.rs (see its header for the layout:
# store/, key.txt, wrong-key.txt, expected.sha256, expected-all.sha256,
# chunk-to-delete.txt). The release workflow runs this script for every
# artifact, on the build runners and inside plain debian and alpine
# containers, so it is plain POSIX sh and uses only tools found in a minimal
# image (find, grep, cp, rm, mktemp, wc, and sha256sum or shasum). It never
# uses the network and never changes the fixture folder.
#
# Usage: verify-recovery-cli-artifact.sh <binary> <fixture-dir>
#
# Prints one `PASS <check>` or `FAIL <check>` line per check, then a
# `RESULT:` line.
# Exit status: 0 every check passed, 1 at least one check failed,
#              2 usage error (missing binary or fixture).

# shellcheck disable=SC2319  # `[ test ]; check "..." $?` passes the test result on purpose.
set -u
export LC_ALL=C

if [ "$#" -ne 2 ]; then
    echo "usage: $0 <binary> <fixture-dir>" >&2
    exit 2
fi
BIN=$1
FIXTURE=$2
if [ ! -f "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "error: $BIN is not an executable file" >&2
    exit 2
fi
for needed in store key.txt wrong-key.txt expected.sha256 chunk-to-delete.txt; do
    if [ ! -e "$FIXTURE/$needed" ]; then
        echo "error: $FIXTURE/$needed is missing (not a release fixture?)" >&2
        exit 2
    fi
done

if command -v sha256sum >/dev/null 2>&1; then
    HASHER="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    HASHER="shasum -a 256"
else
    echo "error: neither sha256sum nor shasum is available" >&2
    exit 2
fi

WORK=$(mktemp -d "${TMPDIR:-/tmp}/cloudless-artifact-verify.XXXXXX") || exit 2
trap 'rm -rf -- "$WORK"' EXIT
PASSED=0
FAILED=0

# Prints the SHA-256 of file $1 (hex only).
hash_file() {
    # shellcheck disable=SC2086  # HASHER is "cmd [args]" on purpose.
    $HASHER "$1" | cut -d ' ' -f 1
}

# Runs "$@" with no stdin, output in $WORK/last.log, exit code in RC.
run() {
    "$@" </dev/null >"$WORK/last.log" 2>&1
    RC=$?
}

# Records a check. $1 = name, $2 = 0 for pass; on failure shows the last
# command's output (the tool never prints the key, so this is safe to log).
check() {
    if [ "$2" -eq 0 ]; then
        PASSED=$((PASSED + 1))
        echo "PASS $1"
    else
        FAILED=$((FAILED + 1))
        echo "FAIL $1"
        if [ -s "$WORK/last.log" ]; then
            sed 's/^/    | /' "$WORK/last.log" | tail -n 40
        fi
    fi
}

# Returns 0 if the last command's output contains the fixed string $1.
output_has() {
    grep -F -q -- "$1" "$WORK/last.log"
}

# Compares the files below folder $2 with the sha256sum list $1: every listed
# file exists with that hash, and no other file was written.
# Mismatches are appended to $WORK/last.log.
matches_list() {
    status=0
    while IFS= read -r line || [ -n "$line" ]; do
        [ -n "$line" ] || continue
        want=${line%%  *}
        path=${line#*  }
        if [ ! -f "$2/$path" ]; then
            echo "missing: $path" >>"$WORK/last.log"
            status=1
        elif [ "$(hash_file "$2/$path")" != "$want" ]; then
            echo "differs: $path" >>"$WORK/last.log"
            status=1
        fi
    done <"$1"
    found=$(find "$2" -type f | wc -l | tr -d ' ')
    listed=$(grep -c . "$1")
    if [ "$found" != "$listed" ]; then
        echo "$found file(s) restored, $listed expected" >>"$WORK/last.log"
        status=1
    fi
    return "$status"
}

STORE=$FIXTURE/store
KEY=$FIXTURE/key.txt

# --help and --version work without a backup.
run "$BIN" --help
[ "$RC" -eq 0 ] && output_has "restore" && output_has "verify"
check "--help (exit 0, names the commands)" $?

run "$BIN" --version
[ "$RC" -eq 0 ] && output_has "cloudless-recover"
check "--version (exit 0)" $?

# A usage error exits 2.
run "$BIN" restore --from "$STORE"
[ "$RC" -eq 2 ]
check "usage error (missing --out) exits 2" $?

# list shows both devices.
run "$BIN" list --from "$STORE" --key-file "$KEY"
[ "$RC" -eq 0 ] && output_has "Device: Laptop" && output_has "Device: Work PC"
check "list (exit 0, both devices)" $?

# verify finds every chunk intact and writes nothing.
run "$BIN" verify --from "$STORE" --key-file "$KEY"
[ "$RC" -eq 0 ] && output_has "0 missing, 0 corrupt"
check "verify (exit 0, nothing missing or corrupt)" $?

# restore writes the latest versions, byte-identical.
run "$BIN" restore --from "$STORE" --key-file "$KEY" --out "$WORK/out"
[ "$RC" -eq 0 ] && matches_list "$FIXTURE/expected.sha256" "$WORK/out"
check "restore (exit 0, hashes equal expected.sha256)" $?

# restore with every version and the bin.
if [ -f "$FIXTURE/expected-all.sha256" ]; then
    run "$BIN" restore --from "$STORE" --key-file "$KEY" --out "$WORK/out-all" \
        --all-versions --include-bin
    [ "$RC" -eq 0 ] && matches_list "$FIXTURE/expected-all.sha256" "$WORK/out-all"
    check "restore --all-versions --include-bin (hashes equal expected-all.sha256)" $?
fi

# A wrong key opens nothing: exit 2, and the key is never echoed.
WRONG=$(grep -o 'CLRK-[A-Z0-9-]*' "$FIXTURE/wrong-key.txt" | head -n 1)
run "$BIN" list --from "$STORE" --key-file "$FIXTURE/wrong-key.txt"
[ "$RC" -eq 2 ] && output_has "does not open this backup" && [ -n "$WRONG" ] &&
    ! output_has "$WRONG"
check "wrong key (exit 2, key not printed)" $?

# A deleted chunk fails its file: verify and restore exit 1.
cp -R "$STORE" "$WORK/damaged"
CHUNK=$(head -n 1 "$FIXTURE/chunk-to-delete.txt")
CHUNK=${CHUNK#store/}
if [ -f "$WORK/damaged/$CHUNK" ]; then
    rm -f -- "$WORK/damaged/$CHUNK"
    run "$BIN" verify --from "$WORK/damaged" --key-file "$KEY"
    [ "$RC" -eq 1 ] && output_has "1 missing"
    check "verify with a deleted chunk (exit 1, 1 missing)" $?
    run "$BIN" restore --from "$WORK/damaged" --key-file "$KEY" --out "$WORK/out-damaged"
    [ "$RC" -eq 1 ] && output_has "FAIL"
    check "restore with a deleted chunk (exit 1, failure listed)" $?
else
    echo "chunk $CHUNK is not in the fixture" >"$WORK/last.log"
    check "deleted chunk setup" 1
fi

TOTAL=$((PASSED + FAILED))
if [ "$FAILED" -eq 0 ]; then
    echo "RESULT: PASS ($PASSED/$TOTAL checks) for $BIN"
    exit 0
fi
echo "RESULT: FAIL ($FAILED of $TOTAL checks failed) for $BIN"
exit 1
