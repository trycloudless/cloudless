#!/bin/sh
#
# test-verify-recovery-cli-artifact.sh: self-test for
# scripts/verify-recovery-cli-artifact.sh.
#
# Builds a tiny fake fixture and a fake `cloudless-recover` (a shell script)
# under a temporary folder, then runs the verify script against it. It proves
# that a correct binary passes, and that a binary which accepts a wrong key,
# restores different bytes, writes an extra file or ignores a deleted chunk
# FAILS the verification, and that bad arguments exit 2. No Rust build is
# needed. Plain POSIX sh, like the script under test.
#
# Usage: scripts/test-verify-recovery-cli-artifact.sh
# Exit status: 0 if every check passed, 1 otherwise.

set -u
export LC_ALL=C

SCRIPT_DIR=$(cd -- "$(dirname -- "$0")" && pwd -P)
TOOL=$SCRIPT_DIR/verify-recovery-cli-artifact.sh
WORK=$(mktemp -d "${TMPDIR:-/tmp}/cloudless-verify-selftest.XXXXXX") || exit 1
trap 'rm -rf -- "$WORK"' EXIT
PASSED=0
FAILED=0

# Records one check result. $1 = description, $2 = 0 for pass.
check() {
    if [ "$2" -eq 0 ]; then
        PASSED=$((PASSED + 1))
        echo "ok    $1"
    else
        FAILED=$((FAILED + 1))
        echo "FAIL  $1"
        sed 's/^/    | /' "$WORK/last.out" | tail -n 30
    fi
}

if command -v sha256sum >/dev/null 2>&1; then
    hash_file() { sha256sum "$1" | cut -d ' ' -f 1; }
else
    hash_file() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
fi

# --- fake fixture -----------------------------------------------------------
# store/files holds the plaintext a restore writes, store/chunks/c1 stands for
# the chunk the verify script deletes. Names have spaces and non-ASCII bytes.
FIX=$WORK/fixture
mkdir -p "$FIX/store/files/Laptop/Documents/Résumé dir" "$FIX/store/chunks"
printf 'hello\n' >"$FIX/store/files/Laptop/Documents/Résumé dir/a b.txt"
printf 'binary\000data\n' >"$FIX/store/files/Laptop/Documents/c.bin"
printf 'chunk' >"$FIX/store/chunks/c1"
printf 'Recovery key: CLRK-GOOD-KEY\n' >"$FIX/key.txt"
printf 'CLRK-WRONG-KEY\n' >"$FIX/wrong-key.txt"
printf 'store/chunks/c1\n' >"$FIX/chunk-to-delete.txt"
{
    printf '%s  %s\n' "$(hash_file "$FIX/store/files/Laptop/Documents/Résumé dir/a b.txt")" \
        "Laptop/Documents/Résumé dir/a b.txt"
    printf '%s  %s\n' "$(hash_file "$FIX/store/files/Laptop/Documents/c.bin")" \
        "Laptop/Documents/c.bin"
} >"$FIX/expected.sha256"

# --- fake binary ------------------------------------------------------------
# Behaves like cloudless-recover on the fake fixture. FAKE_MODE breaks one
# behaviour: any-key (accepts the wrong key), corrupt (restores other bytes),
# extra (writes one more file), ignore-missing (exit 0 with a deleted chunk).
FAKE=$WORK/fake-recover
cat >"$FAKE" <<'EOF'
#!/bin/sh
mode=${FAKE_MODE:-good}
case "${1:-}" in
    --help) echo "Usage: cloudless-recover <list|verify|restore>"; exit 0 ;;
    --version) echo "cloudless-recover 0.0.0"; exit 0 ;;
esac
cmd=$1; shift
from=""; key=""; out=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        --from) from=$2; shift 2 ;;
        --key-file) key=$2; shift 2 ;;
        --out) out=$2; shift 2 ;;
        *) shift ;;
    esac
done
if [ "$cmd" = restore ] && [ -z "$out" ]; then echo "error: --out is required" >&2; exit 2; fi
if ! grep -q GOOD "$key" && [ "$mode" != any-key ]; then
    echo "error: the recovery key does not open this backup" >&2; exit 2
fi
missing=0
[ -f "$from/chunks/c1" ] || missing=1
[ "$mode" = ignore-missing ] && missing=0
case "$cmd" in
    list) echo "Device: Laptop (macos)"; echo "Device: Work PC (windows)"; exit 0 ;;
    verify) echo "$missing missing, 0 corrupt"; exit "$missing" ;;
    restore)
        mkdir -p "$out"
        cp -R "$from/files/." "$out/"
        [ "$mode" = corrupt ] && printf 'X' >>"$out/Laptop/Documents/c.bin"
        [ "$mode" = extra ] && printf 'x' >"$out/extra.txt"
        if [ "$missing" -eq 1 ]; then
            rm -f "$out/Laptop/Documents/c.bin"; echo "FAIL Laptop/Documents/c.bin: 1 chunk(s) missing"; exit 1
        fi
        echo "Restored"; exit 0 ;;
esac
exit 2
EOF
chmod +x "$FAKE"

# Runs the verify script with FAKE_MODE=$1 against the fake; sets RC.
verify_with() {
    FAKE_MODE=$1 sh "$TOOL" "$FAKE" "$FIX" >"$WORK/last.out" 2>&1
    RC=$?
}

verify_with good
[ "$RC" -eq 0 ] && grep -q '^RESULT: PASS' "$WORK/last.out" && ! grep -q '^FAIL' "$WORK/last.out"
check "a correct binary passes every check" $?

verify_with any-key
[ "$RC" -eq 1 ] && grep -q '^FAIL wrong key' "$WORK/last.out"
check "accepting the wrong key fails" $?

verify_with corrupt
[ "$RC" -eq 1 ] && grep -q '^FAIL restore (exit 0' "$WORK/last.out" &&
    grep -q 'differs: Laptop/Documents/c.bin' "$WORK/last.out"
check "restoring different bytes fails" $?

verify_with extra
[ "$RC" -eq 1 ] && grep -q '3 file(s) restored, 2 expected' "$WORK/last.out"
check "an extra restored file fails" $?

verify_with ignore-missing
[ "$RC" -eq 1 ] && grep -q '^FAIL verify with a deleted chunk' "$WORK/last.out"
check "ignoring a deleted chunk fails" $?

[ -f "$FIX/store/chunks/c1" ]
check "the fixture folder is left unchanged" $?

sh "$TOOL" "$FAKE" >"$WORK/last.out" 2>&1
[ "$?" -eq 2 ]
check "a missing argument exits 2" $?

sh "$TOOL" "$FAKE" "$WORK/no-such-fixture" >"$WORK/last.out" 2>&1
[ "$?" -eq 2 ]
check "a missing fixture exits 2" $?

sh "$TOOL" "$WORK/no-such-binary" "$FIX" >"$WORK/last.out" 2>&1
[ "$?" -eq 2 ]
check "a missing binary exits 2" $?

echo "self-test: $PASSED passed, $FAILED failed"
[ "$FAILED" -eq 0 ]
