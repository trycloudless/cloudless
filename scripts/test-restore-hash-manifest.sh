#!/usr/bin/env bash
# shellcheck disable=SC2319  # `[ test ]; check "..." $?` passes the test result on purpose.
#
# test-restore-hash-manifest.sh: self-test for scripts/restore-hash-manifest.sh.
#
# Runs every subcommand against throwaway folders under a fresh temporary directory
# and checks exit codes and output. It proves that a restore mismatch (missing,
# extra, changed or mode-changed file) is detected, that bad input fails loudly, that
# names with spaces and non-ASCII characters work, and that `manifest` never changes
# the folder it reads. Uses only stock macOS / Linux tools, like the script itself.
#
# Usage: scripts/test-restore-hash-manifest.sh
# Exit status: 0 if every check passed, 1 otherwise.

set -u
export LC_ALL=C

SCRIPT_DIR="$(cd -- "$(dirname -- "$0")" && pwd -P)"
TOOL="$SCRIPT_DIR/restore-hash-manifest.sh"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/cloudless-manifest-test.XXXXXX")" || exit 1

PASS=0
FAIL=0

# Restores permissions we removed on purpose, then deletes the work directory.
cleanup() {
    chmod -R u+rwX "$WORK" 2>/dev/null
    rm -rf -- "$WORK"
}
trap cleanup EXIT

# Records one check result. $1 = description, $2 = 0 for pass.
check() {
    if [ "$2" -eq 0 ]; then
        PASS=$((PASS + 1))
        printf 'ok    %s\n' "$1"
    else
        FAIL=$((FAIL + 1))
        printf 'FAIL  %s\n' "$1"
        if [ -s "$WORK/last.out" ]; then
            sed 's/^/      | /' "$WORK/last.out"
        fi
    fi
}

# Runs the tool with the given arguments, capturing stdout+stderr in last.out and
# the exit status in RC.
run() {
    "$TOOL" "$@" > "$WORK/last.out" 2>&1
    RC=$?
}

# Asserts the last run exited with $2. $1 = description.
expect_rc() {
    if [ "$RC" -eq "$2" ]; then check "$1 (exit $2)" 0; else check "$1 (expected exit $2, got $RC)" 1; fi
}

# Asserts the last run's output contains the fixed string $2. $1 = description.
expect_out() {
    if grep -F -q -- "$2" "$WORK/last.out"; then check "$1" 0; else check "$1 (output lacks: $2)" 1; fi
}

# Prints a listing of every entry under a folder with type, mode, size, mtime and
# hash, used to prove a folder was not modified.
snapshot() {
    (
        cd -- "$1" || exit 1
        find . -print0 | sort -z | while IFS= read -r -d '' p; do
            if stat -c '%a' / >/dev/null 2>&1; then
                meta="$(stat -c '%F %a %s %Y' -- "$p")"
            else
                meta="$(stat -f '%HT %Lp %z %m' -- "$p")"
            fi
            if [ -f "$p" ] && [ ! -L "$p" ]; then
                if command -v sha256sum >/dev/null 2>&1; then h="$(sha256sum < "$p")"; else h="$(shasum -a 256 < "$p")"; fi
            else
                h="-"
            fi
            printf '%s\t%s\t%s\n' "$p" "$meta" "${h%% *}"
        done
    )
}

# Non-ASCII names created by `generate` (NFC UTF-8 bytes).
JP_REL="$(printf '\346\227\245\346\234\254\350\252\236/\343\203\225\343\202\241\343\202\244\343\203\253.txt')"

SRC="$WORK/source"
echo "== generate"
run generate "$SRC"
expect_rc "generate into a new folder" 0
[ -f "$SRC/empty.txt" ] && [ ! -s "$SRC/empty.txt" ]; check "empty file created" $?
size="$(wc -c < "$SRC/multi-chunk-9MiB-plus.bin" | tr -d ' ')"
[ "$size" -gt 4194304 ]; check "multi-chunk file is larger than 4 MiB ($size bytes)" $?
[ -f "$SRC/nested/level1/level2/level3/deep.txt" ]; check "nested file created" $?
[ -f "$SRC/name with spaces.txt" ]; check "file name with spaces created" $?
[ -f "$SRC/$JP_REL" ]; check "non-ASCII file name created" $?

before_gen="$(snapshot "$SRC")"
run generate "$SRC"
expect_rc "generate refuses a non-empty folder" 2
expect_out "generate refusal message" "refusing to write into a non-empty directory"
[ "$before_gen" = "$(snapshot "$SRC")" ]; check "refused generate left the folder unchanged" $?

echo "== manifest"
before="$(snapshot "$SRC")"
run manifest "$SRC" "$WORK/expected.manifest"
expect_rc "manifest of generated data" 0
[ "$before" = "$(snapshot "$SRC")" ]; check "manifest did not modify the source folder" $?
head -1 "$WORK/expected.manifest" | grep -q '^# cloudless-hash-manifest v1$'; check "manifest has the v1 header" $?
grep -F -q "$JP_REL" "$WORK/expected.manifest"; check "manifest records the non-ASCII path verbatim" $?
grep -F -q "name with spaces.txt" "$WORK/expected.manifest"; check "manifest records the path with spaces" $?
grep -q "$(printf '\t')0$(printf '\t')[0-7]*$(printf '\t')empty.txt$" "$WORK/expected.manifest"; check "manifest records the empty file with size 0" $?

run manifest "$SRC" "$WORK/expected.manifest"
expect_rc "manifest refuses to overwrite an existing output file" 2

run manifest "$SRC" "$SRC/inside.manifest"
expect_rc "manifest refuses an output path inside the folder" 2
[ ! -e "$SRC/inside.manifest" ]; check "no file was written inside the folder" $?

mkdir "$WORK/empty-folder"
run manifest "$WORK/empty-folder" "$WORK/empty.manifest"
expect_rc "manifest of an empty folder fails" 2
expect_out "empty folder message" "no files found"

run manifest "$WORK/does-not-exist" "$WORK/missing.manifest"
expect_rc "manifest of a missing folder fails" 2

echo "== compare: identical copy"
COPY="$WORK/restored"
cp -Rp "$SRC" "$COPY"
run manifest "$COPY" "$WORK/copy.manifest"
expect_rc "manifest of an exact copy" 0
run compare "$WORK/expected.manifest" "$WORK/copy.manifest"
expect_rc "compare identical folders" 0
expect_out "identical result line" "RESULT: MATCH"

echo "== compare: mismatches are detected"
# Same size, one byte changed: only the hash can catch it.
M1="$WORK/m1"; cp -Rp "$SRC" "$M1"
printf 'X' | dd of="$M1/small.txt" bs=1 seek=0 conv=notrunc 2>/dev/null
run manifest "$M1" "$WORK/m1.manifest"
run compare "$WORK/expected.manifest" "$WORK/m1.manifest"
expect_rc "one changed byte (same size) is a mismatch" 1
expect_out "changed file reported as DIFFERENT" "DIFFERENT  small.txt"
expect_out "mismatch result line" "RESULT: MISMATCH"

# Truncated multi-chunk file (as if the last chunk were lost).
M2="$WORK/m2"; cp -Rp "$SRC" "$M2"
head -c 4194304 "$SRC/multi-chunk-9MiB-plus.bin" > "$M2/multi-chunk-9MiB-plus.bin"
run manifest "$M2" "$WORK/m2.manifest"
run compare "$WORK/expected.manifest" "$WORK/m2.manifest"
expect_rc "truncated multi-chunk file is a mismatch" 1
expect_out "truncated file reported with size change" "size 9449783 -> 4194304"

# Missing non-ASCII file.
M3="$WORK/m3"; cp -Rp "$SRC" "$M3"
rm -- "$M3/$JP_REL"
run manifest "$M3" "$WORK/m3.manifest"
run compare "$WORK/expected.manifest" "$WORK/m3.manifest"
expect_rc "missing file is a mismatch" 1
expect_out "missing non-ASCII file reported by name" "MISSING    $JP_REL"

# Extra file with spaces in its name.
M4="$WORK/m4"; cp -Rp "$SRC" "$M4"
printf 'extra\n' > "$M4/extra file (1).txt"
run manifest "$M4" "$WORK/m4.manifest"
run compare "$WORK/expected.manifest" "$WORK/m4.manifest"
expect_rc "extra file is a mismatch" 1
expect_out "extra file reported by name" "EXTRA      extra file (1).txt"

# Renamed file: shows up as one missing plus one extra.
M5="$WORK/m5"; cp -Rp "$SRC" "$M5"
mv "$M5/name with spaces.txt" "$M5/name with spaces (1).txt"
run manifest "$M5" "$WORK/m5.manifest"
run compare "$WORK/expected.manifest" "$WORK/m5.manifest"
expect_rc "renamed file is a mismatch" 1
expect_out "rename shows the original as missing" "MISSING    name with spaces.txt"
expect_out "rename shows the new name as extra" "EXTRA      name with spaces (1).txt"

# Permission bits only: informational by default, a failure with --strict-mode.
M6="$WORK/m6"; cp -Rp "$SRC" "$M6"
chmod 644 "$M6/permissions/executable.sh"
run manifest "$M6" "$WORK/m6.manifest"
run compare "$WORK/expected.manifest" "$WORK/m6.manifest"
expect_rc "mode-only difference passes by default" 0
expect_out "mode difference still reported" "MODE       permissions/executable.sh  (755 -> 644)"
run compare --strict-mode "$WORK/expected.manifest" "$WORK/m6.manifest"
expect_rc "mode-only difference fails with --strict-mode" 1

echo "== compare: bad input fails loudly"
: > "$WORK/blank.manifest"
run compare "$WORK/expected.manifest" "$WORK/blank.manifest"
expect_rc "empty manifest file" 2
printf 'not a manifest\n' > "$WORK/bad.manifest"
run compare "$WORK/bad.manifest" "$WORK/expected.manifest"
expect_rc "manifest with a bad header" 2
printf '# cloudless-hash-manifest v1\n' > "$WORK/header-only.manifest"
run compare "$WORK/expected.manifest" "$WORK/header-only.manifest"
expect_rc "manifest with no entries" 2
run compare "$WORK/expected.manifest" "$WORK/nope.manifest"
expect_rc "missing manifest file" 2
run compare "$WORK/expected.manifest"
expect_rc "compare with one argument" 2

echo "== manifest: unreadable and odd input"
if [ "$(id -u)" -ne 0 ]; then
    U="$WORK/unreadable"; mkdir -p "$U"; printf 'a\n' > "$U/ok.txt"; printf 'b\n' > "$U/locked.txt"
    chmod 000 "$U/locked.txt"
    run manifest "$U" "$WORK/unreadable.manifest"
    expect_rc "unreadable file fails the manifest" 2
    [ ! -e "$WORK/unreadable.manifest" ]; check "no partial manifest written for unreadable input" $?
    chmod 644 "$U/locked.txt"

    D="$WORK/unreadable-dir"; mkdir -p "$D/sub"; printf 'a\n' > "$D/ok.txt"; printf 'b\n' > "$D/sub/x.txt"
    chmod 000 "$D/sub"
    run manifest "$D" "$WORK/unreadable-dir.manifest"
    expect_rc "unreadable subdirectory fails the manifest" 2
    chmod 755 "$D/sub"
else
    printf 'skip  unreadable-input checks (running as root, which can read everything)\n'
fi

T="$WORK/tab-name"; mkdir -p "$T"
printf 'x\n' > "$T/$(printf 'a\tb').txt"
run manifest "$T" "$WORK/tab.manifest"
expect_rc "file name containing a tab is rejected" 2

L="$WORK/with-link"; mkdir -p "$L"; printf 'target\n' > "$L/target.txt"
ln -s target.txt "$L/link.txt"
run manifest "$L" "$WORK/link.manifest"
expect_rc "folder with a symlink still produces a manifest" 0
expect_out "symlink is reported as skipped" "skipping symbolic link"
if grep -q 'link.txt' "$WORK/link.manifest"; then check "symlink not recorded in the manifest" 1; else check "symlink not recorded in the manifest" 0; fi

E="$WORK/empty-subdir"; mkdir -p "$E/keep" "$E/hollow"; printf 'a\n' > "$E/keep/a.txt"
run manifest "$E" "$WORK/emptydir.manifest"
grep -q "$(printf '^d\t')"'.*hollow/$' "$WORK/emptydir.manifest"; check "empty subdirectory recorded as a d entry" $?
rmdir "$E/hollow"
run manifest "$E" "$WORK/emptydir2.manifest"
run compare "$WORK/emptydir.manifest" "$WORK/emptydir2.manifest"
expect_rc "a lost empty directory is a mismatch" 1
expect_out "lost empty directory reported" "MISSING    hollow/"

echo "== skip-name"
S="$WORK/skip"; cp -Rp "$SRC" "$S"; printf 'junk' > "$S/.DS_Store"
run manifest --skip-name .DS_Store "$S" "$WORK/skip.manifest"
run compare "$WORK/expected.manifest" "$WORK/skip.manifest"
expect_rc "--skip-name ignores the named file" 0

printf '\n%s passed, %s failed (%s, %s)\n' "$PASS" "$FAIL" "$(uname -s)" "$BASH_VERSION"
[ "$FAIL" -eq 0 ]
