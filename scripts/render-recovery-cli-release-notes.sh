#!/usr/bin/env bash
#
# render-recovery-cli-release-notes.sh: write the release notes of a
# `cloudless-recover` release from .github/recovery-cli-release-notes.md.tmpl.
#
# Placeholders: @TAG@, @VERSION@, @ARCHIVES@ (one list line per archive, from
# SHA256SUMS) and @CHECKSUMS@ (SHA256SUMS as it is). Used by
# .github/workflows/release-recovery-cli.yml for the draft release and the
# dry-run summary.
#
# Usage: render-recovery-cli-release-notes.sh <template> <tag> <version> <dist-dir>
#   <dist-dir> must hold SHA256SUMS whose every line is
#   "<64 hex>  cloudless-recover-<version>-<system>.tar.gz".
# Writes the notes to stdout.
# Exit status: 0 written, 1 bad SHA256SUMS or a placeholder left, 2 usage.

set -u
export LC_ALL=C

if [ "$#" -ne 4 ]; then
    echo "usage: $0 <template> <tag> <version> <dist-dir>" >&2
    exit 2
fi
TEMPLATE=$1
TAG=$2
VERSION=$3
SUMS=$4/SHA256SUMS

if [ ! -f "$TEMPLATE" ] || [ ! -f "$SUMS" ]; then
    echo "error: $TEMPLATE or $SUMS is missing" >&2
    exit 2
fi
if [ "$TAG" != "recovery-cli-v$VERSION" ]; then
    echo "error: tag $TAG does not match version $VERSION" >&2
    exit 2
fi

# Every SHA256SUMS line must name an archive of this version; the list of
# archives in the notes is built from it, so nothing is listed twice or left out.
ARCHIVES=""
while IFS= read -r line || [ -n "$line" ]; do
    if [[ ! "$line" =~ ^[0-9a-f]{64}\ \ (cloudless-recover-.+\.tar\.gz)$ ]]; then
        echo "error: unexpected SHA256SUMS line: $line" >&2
        exit 1
    fi
    name=${BASH_REMATCH[1]}
    case "$name" in
        "cloudless-recover-$VERSION-linux-x86_64.tar.gz") what="Linux, 64-bit Intel/AMD (static, any distribution)" ;;
        "cloudless-recover-$VERSION-linux-aarch64.tar.gz") what="Linux, 64-bit Arm (static, any distribution)" ;;
        "cloudless-recover-$VERSION-macos-universal.tar.gz") what="macOS 11 or newer, Apple silicon and Intel" ;;
        *)
            echo "error: $name is not a known archive of version $VERSION" >&2
            exit 1
            ;;
    esac
    ARCHIVES="$ARCHIVES- \`$name\`: $what"$'\n'
done <"$SUMS"
if [ -z "$ARCHIVES" ]; then
    echo "error: $SUMS lists no archive" >&2
    exit 1
fi
ARCHIVES=${ARCHIVES%$'\n'}
CHECKSUMS=$(cat "$SUMS")

# Replace line by line in bash: no sed escaping of the values needed.
OUT=""
while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
        "@ARCHIVES@") line=$ARCHIVES ;;
        "@CHECKSUMS@") line=$CHECKSUMS ;;
        *)
            line=${line//@TAG@/$TAG}
            line=${line//@VERSION@/$VERSION}
            ;;
    esac
    OUT="$OUT$line"$'\n'
done <"$TEMPLATE"

if [[ "$OUT" =~ @[A-Z_]+@ ]]; then
    echo "error: placeholder ${BASH_REMATCH[0]} left in the notes" >&2
    exit 1
fi
printf '%s' "$OUT"
