#!/bin/sh
#
# package-recovery-cli.sh: wrap a built `cloudless-recover` binary into the
# release archive `<name>.tar.gz`.
#
# The archive holds one folder `<name>/` with the binary, the project LICENSE
# and rust/recovery_cli/dist/README.txt (what the tool is, where the docs are,
# "restores files only"). Used by .github/workflows/recovery-cli-build.yml
# for every target, so all archives have the same layout.
#
# Usage: package-recovery-cli.sh <binary> <name> <out-dir>
#   e.g. package-recovery-cli.sh target/.../cloudless-recover \
#            cloudless-recover-0.1.0-linux-x86_64 dist
# Writes <out-dir>/<name>.tar.gz and refuses to overwrite it.
# Exit status: 0 written, 2 usage error or refused.

set -eu
# macOS tar: no AppleDouble (._*) files with extended attributes.
export COPYFILE_DISABLE=1

if [ "$#" -ne 3 ]; then
    echo "usage: $0 <binary> <name> <out-dir>" >&2
    exit 2
fi
BIN=$1
NAME=$2
OUT=$3
ROOT=$(cd -- "$(dirname -- "$0")/.." && pwd -P)

case "$NAME" in
    */* | .* | "") echo "error: name must be a plain file name" >&2; exit 2 ;;
esac
if [ ! -f "$BIN" ] || [ ! -x "$BIN" ]; then
    echo "error: $BIN is not an executable file" >&2
    exit 2
fi
mkdir -p "$OUT"
OUT=$(cd -- "$OUT" && pwd -P)
if [ -e "$OUT/$NAME.tar.gz" ]; then
    echo "error: $OUT/$NAME.tar.gz already exists" >&2
    exit 2
fi

STAGE=$(mktemp -d "${TMPDIR:-/tmp}/cloudless-package.XXXXXX")
trap 'rm -rf -- "$STAGE"' EXIT
mkdir "$STAGE/$NAME"
chmod 0755 "$STAGE/$NAME"
cp "$BIN" "$STAGE/$NAME/cloudless-recover"
chmod 0755 "$STAGE/$NAME/cloudless-recover"
cp "$ROOT/LICENSE" "$STAGE/$NAME/LICENSE"
cp "$ROOT/rust/recovery_cli/dist/README.txt" "$STAGE/$NAME/README.txt"
chmod 0644 "$STAGE/$NAME/LICENSE" "$STAGE/$NAME/README.txt"

# Owner 0:0 and no gzip timestamp, so the archive does not carry the build
# machine's user names. GNU tar and bsdtar spell the owner options differently.
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    OWNER="--owner=0 --group=0 --numeric-owner"
else
    OWNER="--uid 0 --gid 0"
fi
# shellcheck disable=SC2086  # OWNER holds several options on purpose.
(cd "$STAGE" && tar $OWNER -cf - "$NAME") | gzip -9 -n >"$OUT/$NAME.tar.gz"
echo "$OUT/$NAME.tar.gz"
