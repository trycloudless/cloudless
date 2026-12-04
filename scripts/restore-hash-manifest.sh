#!/usr/bin/env bash
#
# restore-hash-manifest.sh: hash manifests for the manual fresh-device restore
# checklist (docs/engineering/fresh-device-restore-checklist.md).
#
# Writes a SHA-256 manifest of a folder, compares two manifests, and can generate a
# folder of test data. It uses only tools present on a stock macOS and a stock Linux
# install (bash, find, sort, awk, stat, head, and sha256sum or shasum), so it can run
# on a freshly installed machine before anything else is installed.
#
# Usage:
#   restore-hash-manifest.sh manifest [--skip-name NAME]... <folder> <output-file>
#   restore-hash-manifest.sh compare [--strict-mode] <expected-manifest> <actual-manifest>
#   restore-hash-manifest.sh generate <empty-or-new-folder>
#
# Exit codes:
#   0  success (compare: manifests match)
#   1  compare found a mismatch (missing, extra or differing files)
#   2  usage error, unreadable or empty input, or refused operation
#
# Safety:
#   - `manifest` only reads the folder. It refuses to write its output inside it and
#     refuses to overwrite an existing output file.
#   - `generate` refuses to write into a folder that already contains anything.
#
# Manifest format (v1): UTF-8/bytes, one entry per line, tab-separated, sorted by path
# in byte order (LC_ALL=C):
#   f <TAB> <sha256> <TAB> <size-bytes> <TAB> <octal-mode> <TAB> <relative-path>
#   d <TAB> -        <TAB> 0            <TAB> <octal-mode> <TAB> <relative-path>/
# `d` lines are empty directories only (non-empty directories are implied by their
# files). Lines starting with '#' are comments; the first line is the format header.
# Paths containing a tab, newline or carriage return are rejected (exit 2) because
# they cannot be represented in this line format.

set -u

readonly HEADER='# cloudless-hash-manifest v1'
TAB="$(printf '\t')"; readonly TAB
readonly NL='
'
CR="$(printf '\r')"; readonly CR

# Byte-wise sorting and comparison regardless of the caller's locale, so non-ASCII
# names sort identically on macOS and Linux.
export LC_ALL=C

PROG="$(basename "$0")"
TMP_FILES=()

# Removes temporary files created by this run (manifest work files live outside the
# folder being read).
cleanup() {
    local f
    for f in ${TMP_FILES[@]+"${TMP_FILES[@]}"}; do
        rm -f -- "$f"
    done
}
trap cleanup EXIT

# Prints an error to stderr and exits with status 2 (input/usage problem).
die() {
    printf '%s: error: %s\n' "$PROG" "$*" >&2
    exit 2
}

# Prints a warning to stderr without changing the exit status.
warn() {
    printf '%s: warning: %s\n' "$PROG" "$*" >&2
}

usage() {
    sed -n '11,14p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

# Creates a temp file outside any folder we read and registers it for cleanup.
make_temp() {
    local t
    t="$(mktemp "${TMPDIR:-/tmp}/cloudless-manifest.XXXXXX")" || die "cannot create a temporary file"
    TMP_FILES+=("$t")
    printf '%s' "$t"
}

# Picks the SHA-256 tool: sha256sum (Linux coreutils/busybox) or shasum (macOS).
detect_hasher() {
    if command -v sha256sum >/dev/null 2>&1; then
        HASHER="sha256sum"
    elif command -v shasum >/dev/null 2>&1; then
        HASHER="shasum -a 256"
    else
        die "neither sha256sum nor shasum is available"
    fi
}

# Picks the stat flavour: GNU/busybox (`stat -c`) or BSD/macOS (`stat -f`).
detect_stat() {
    if stat -c '%a' / >/dev/null 2>&1; then
        STAT_FLAVOUR="gnu"
    else
        STAT_FLAVOUR="bsd"
    fi
}

# Prints "<octal-mode> <size>" for a path.
stat_mode_size() {
    if [ "$STAT_FLAVOUR" = "gnu" ]; then
        stat -c '%a %s' -- "$1"
    else
        stat -f '%Lp %z' -- "$1"
    fi
}

# Prints the SHA-256 of a file. The file is fed on stdin so that names with spaces,
# backslashes or non-ASCII bytes never reach the hasher's output escaping.
hash_file() {
    local out
    out="$($HASHER < "$1")" || return 1
    printf '%s' "${out%% *}"
}

# Resolves a directory to its physical absolute path.
abs_dir() {
    (cd -- "$1" 2>/dev/null && pwd -P)
}

# ── manifest ───────────────────────────────────────────────────────────────────

# Writes a manifest of every regular file (and every empty directory) under a folder.
# Read-only on the folder; fails loudly on unreadable entries, odd names or an empty
# folder so a broken input can never produce a manifest that "matches".
cmd_manifest() {
    local skip_names=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --skip-name)
                [ $# -ge 2 ] || die "--skip-name needs a value"
                skip_names+=("$2")
                shift 2
                ;;
            --) shift; break ;;
            -*) die "unknown option for manifest: $1" ;;
            *) break ;;
        esac
    done
    [ $# -eq 2 ] || usage

    local src="$1" out="$2"
    [ -d "$src" ] || die "not a directory: $src"
    [ -r "$src" ] && [ -x "$src" ] || die "directory is not readable: $src"
    [ -e "$out" ] && die "output file already exists (refusing to overwrite): $out"

    local src_abs out_parent out_parent_abs
    src_abs="$(abs_dir "$src")" || die "cannot resolve directory: $src"
    out_parent="$(dirname -- "$out")"
    out_parent_abs="$(abs_dir "$out_parent")" || die "output directory does not exist: $out_parent"
    case "$out_parent_abs/" in
        "$src_abs"/*) die "output file must be outside the folder being read: $out" ;;
    esac

    detect_hasher
    detect_stat

    local list body
    list="$(make_temp)"
    body="$(make_temp)"

    # NUL-separated listing so every possible byte in a name survives. find's exit
    # status is checked: a non-zero status means some directory could not be read.
    if ! (cd -- "$src_abs" && find . -mindepth 1 -print0) > "$list"; then
        die "could not list every entry under $src (permission denied or I/O error)"
    fi

    local entry rel name skip sn mode_size mode size digest
    local files=0 empty_dirs=0 skipped=0 others=0
    while IFS= read -r -d '' entry; do
        rel="${entry#./}"
        case "$rel" in
            *"$TAB"* | *"$NL"* | *"$CR"*)
                die "path contains a tab, newline or carriage return, which this manifest format cannot represent: $(printf '%q' "$rel")"
                ;;
        esac

        name="${rel##*/}"
        skip=0
        for sn in ${skip_names[@]+"${skip_names[@]}"}; do
            if [ "$name" = "$sn" ]; then skip=1; break; fi
        done
        if [ "$skip" -eq 1 ]; then
            skipped=$((skipped + 1))
            continue
        fi

        local path="$src_abs/$rel"
        if [ -L "$path" ]; then
            # CloudLess follows symlinks at backup time and restores the target's
            # content as a regular file, so a link can never compare equal. Report it.
            warn "skipping symbolic link (not comparable after restore): $rel"
            others=$((others + 1))
        elif [ -f "$path" ]; then
            [ -r "$path" ] || die "file is not readable: $rel"
            mode_size="$(stat_mode_size "$path")" || die "cannot stat: $rel"
            mode="${mode_size% *}"
            size="${mode_size##* }"
            digest="$(hash_file "$path")" || die "cannot read file: $rel"
            [ -n "$digest" ] || die "empty hash for: $rel"
            printf 'f\t%s\t%s\t%s\t%s\n' "$digest" "$size" "$mode" "$rel" >> "$body"
            files=$((files + 1))
        elif [ -d "$path" ]; then
            [ -r "$path" ] && [ -x "$path" ] || die "directory is not readable: $rel"
            if [ -z "$(ls -A -- "$path")" ]; then
                mode_size="$(stat_mode_size "$path")" || die "cannot stat: $rel"
                printf 'd\t-\t0\t%s\t%s/\n' "${mode_size% *}" "$rel" >> "$body"
                empty_dirs=$((empty_dirs + 1))
            fi
        else
            warn "skipping special file (not a regular file or directory): $rel"
            others=$((others + 1))
        fi
    done < "$list"

    if [ $((files + empty_dirs)) -eq 0 ]; then
        die "no files found under $src (an empty folder cannot prove a restore)"
    fi

    {
        printf '%s\n' "$HEADER"
        printf '# generated-utc: %s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
        printf '# os: %s\n' "$(uname -s)"
        printf '# files: %s, empty-directories: %s\n' "$files" "$empty_dirs"
        sort -t "$TAB" -k5 "$body"
    } > "$out" || die "cannot write output file: $out"

    printf 'Wrote %s: %s files, %s empty directories' "$out" "$files" "$empty_dirs"
    [ "$skipped" -gt 0 ] && printf ', %s skipped by --skip-name' "$skipped"
    [ "$others" -gt 0 ] && printf ', %s symlinks/special files skipped (see warnings)' "$others"
    printf '\n'
}

# ── compare ────────────────────────────────────────────────────────────────────

# Checks that a manifest file is readable, has the v1 header and at least one entry.
validate_manifest() {
    local m="$1"
    [ -f "$m" ] || die "manifest not found: $m"
    [ -r "$m" ] || die "manifest is not readable: $m"
    local first
    IFS= read -r first < "$m" || die "manifest is empty: $m"
    [ "$first" = "$HEADER" ] || die "not a v1 manifest (bad header): $m"
    grep -q -v '^#' "$m" || die "manifest has no entries: $m"
    # Every data line must have exactly five tab-separated fields.
    awk -F '\t' '!/^#/ && NF != 5 { bad = 1; exit } END { exit bad }' "$m" \
        || die "manifest has malformed lines: $m"
}

# Compares an expected manifest (original device) with an actual one (restored copy)
# and prints every missing, extra and differing path. Mode differences are reported
# separately and only fail the comparison with --strict-mode, because CloudLess does
# not restore permission bits (see the checklist).
cmd_compare() {
    local strict_mode=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --strict-mode) strict_mode=1; shift ;;
            --) shift; break ;;
            -*) die "unknown option for compare: $1" ;;
            *) break ;;
        esac
    done
    [ $# -eq 2 ] || usage

    local expected="$1" actual="$2"
    validate_manifest "$expected"
    validate_manifest "$actual"

    local report
    report="$(make_temp)"

    # One output line per finding: CATEGORY <TAB> path <TAB> detail.
    awk -F '\t' '
        /^#/ { next }
        FNR == NR { et[$5] = $1; eh[$5] = $2; es[$5] = $3; em[$5] = $4; next }
        { at[$5] = $1; ah[$5] = $2; as[$5] = $3; am[$5] = $4 }
        END {
            for (p in et) {
                if (!(p in at)) {
                    print "MISSING\t" p "\t" (et[p] == "d" ? "empty directory" : es[p] " bytes")
                } else if (et[p] != at[p]) {
                    print "DIFFERENT\t" p "\ttype " et[p] " -> " at[p]
                } else if (eh[p] != ah[p] || es[p] != as[p]) {
                    print "DIFFERENT\t" p "\tsize " es[p] " -> " as[p] ", sha256 " substr(eh[p], 1, 12) "... -> " substr(ah[p], 1, 12) "..."
                } else if (em[p] != am[p]) {
                    print "MODE\t" p "\t" em[p] " -> " am[p]
                }
            }
            for (p in at) {
                if (!(p in et)) {
                    print "EXTRA\t" p "\t" (at[p] == "d" ? "empty directory" : as[p] " bytes")
                }
            }
        }
    ' "$expected" "$actual" | sort -t "$TAB" -k1,1 -k2 > "$report"

    local missing extra different mode total_expected
    missing="$(grep -c '^MISSING' "$report")"
    extra="$(grep -c '^EXTRA' "$report")"
    different="$(grep -c '^DIFFERENT' "$report")"
    mode="$(grep -c '^MODE' "$report")"
    total_expected="$(grep -c -v '^#' "$expected")"

    if [ -s "$report" ]; then
        awk -F '\t' '{ printf "%-10s %s  (%s)\n", $1, $2, $3 }' "$report"
        printf '\n'
    fi
    printf 'Expected entries: %s\n' "$total_expected"
    printf 'Missing: %s  Extra: %s  Different: %s  Mode differences: %s%s\n' \
        "$missing" "$extra" "$different" "$mode" \
        "$([ "$strict_mode" -eq 1 ] && printf ' (strict)' || printf ' (informational)')"

    if [ $((missing + extra + different)) -gt 0 ] || { [ "$strict_mode" -eq 1 ] && [ "$mode" -gt 0 ]; }; then
        printf 'RESULT: MISMATCH\n'
        return 1
    fi
    printf 'RESULT: MATCH\n'
    return 0
}

# ── generate ───────────────────────────────────────────────────────────────────

# Writes `count` random bytes to a file.
random_file() {
    head -c "$2" /dev/urandom > "$1" || die "cannot write $1"
}

# Creates a test-data folder covering the cases the restore must preserve: empty,
# small text, binary, exactly one chunk, multi-chunk (> 4 MiB), nested, spaces,
# non-ASCII names, a hidden file, a leading-dash name and non-default permissions.
# Refuses to touch a folder that already has anything in it.
cmd_generate() {
    [ $# -eq 1 ] || usage
    local dest="$1"
    if [ -e "$dest" ] && [ ! -d "$dest" ]; then
        die "exists and is not a directory: $dest"
    fi
    if [ -d "$dest" ] && [ -n "$(ls -A -- "$dest")" ]; then
        die "refusing to write into a non-empty directory: $dest"
    fi
    mkdir -p -- "$dest" || die "cannot create $dest"

    # Names spelled as explicit UTF-8 bytes (NFC) so they are identical on every OS.
    local resume naive jp_dir jp_file cyr_dir cyr_file emoji
    resume="$(printf 'r\303\251sum\303\251')"                         # résumé
    naive="$(printf 'na\303\257ve')"                                  # naïve
    jp_dir="$(printf '\346\227\245\346\234\254\350\252\236')"         # 日本語
    jp_file="$(printf '\343\203\225\343\202\241\343\202\244\343\203\253')"  # ファイル
    cyr_dir="$(printf '\320\277\320\260\320\277\320\272\320\260')"    # папка
    cyr_file="$(printf '\321\204\320\260\320\271\320\273')"           # файл
    emoji="$(printf '\360\237\223\246')"                              # 📦

    (
        cd -- "$dest" || exit 2
        : > empty.txt
        printf 'CloudLess restore test: small text file.\nLine two.\n' > small.txt
        random_file binary-64KiB.bin 65536
        random_file exactly-4MiB.bin 4194304
        random_file multi-chunk-9MiB-plus.bin 9449783
        mkdir -p nested/level1/level2/level3
        printf 'deeply nested file\n' > nested/level1/level2/level3/deep.txt
        printf 'sibling\n' > nested/level1/sibling.txt
        printf 'spaces in the name\n' > 'name with spaces.txt'
        mkdir -p 'folder with spaces'
        printf 'double  spaces\n' > 'folder with spaces/file  with  double  spaces.txt'
        printf 'accents\n' > "$resume-$naive.txt"
        mkdir -p "$jp_dir"
        printf 'japanese\n' > "$jp_dir/$jp_file.txt"
        mkdir -p "$cyr_dir"
        printf 'cyrillic\n' > "$cyr_dir/$cyr_file.txt"
        printf 'emoji\n' > "box-$emoji.txt"
        printf 'hidden\n' > .hidden-file
        printf 'leading dash\n' > ./-leading-dash.txt
        # Explicit modes so the expected manifest does not depend on the umask.
        find . -type d -exec chmod 755 {} + && find . -type f -exec chmod 644 {} +
        mkdir -p permissions
        printf '#!/bin/sh\necho ok\n' > permissions/executable.sh
        chmod 755 permissions/executable.sh
        printf 'owner-only\n' > permissions/private.txt
        chmod 600 permissions/private.txt
    ) || die "failed while generating test data in $dest"

    printf 'Generated test data in %s\n' "$dest"
    printf 'Next: %s manifest "%s" <manifest-file-outside-the-folder>\n' "$PROG" "$dest"
}

# ── main ───────────────────────────────────────────────────────────────────────

[ $# -ge 1 ] || usage
command="$1"
shift
case "$command" in
    manifest) cmd_manifest "$@" ;;
    compare) cmd_compare "$@" ;;
    generate) cmd_generate "$@" ;;
    -h | --help | help) usage ;;
    *) die "unknown command: $command (expected manifest, compare or generate)" ;;
esac
