#!/bin/sh
# Packages one built binary as a release archive.
#
#   sh scripts/package.sh <target-triple> <path-to-binary> <output-dir>
#
# The archive contains exactly `nico` and `QUICKSTART.md`, with no directory
# level above them, so `install.sh` and `nico update` can validate the member
# list strictly. Used by the release workflow and by local dry runs, so the
# artifact layout has a single implementation.
set -eu

if [ $# -ne 3 ]; then
    echo "usage: package.sh <target-triple> <binary> <output-dir>" >&2
    exit 2
fi

TARGET="$1"
BINARY="$2"
OUT="$3"

[ -f "$BINARY" ] || {
    echo "no such binary: $BINARY" >&2
    exit 1
}
[ -f QUICKSTART.md ] || {
    echo "QUICKSTART.md is missing (run from the repository root)" >&2
    exit 1
}

mkdir -p "$OUT"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT HUP INT TERM
cp "$BINARY" "$STAGE/nico"
chmod 755 "$STAGE/nico"
cp QUICKSTART.md "$STAGE/QUICKSTART.md"

ASSET="nico-agents-$TARGET.tar.gz"
( cd "$STAGE" && tar -czf "$OLDPWD/$OUT/$ASSET" nico QUICKSTART.md )

# Printing the member list here means a broken archive is visible immediately.
tar -tzf "$OUT/$ASSET"
ls -l "$OUT/$ASSET" | awk '{print $5, $9}'
