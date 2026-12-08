#!/bin/sh
# Checks that every place that carries the version agrees.
#
#   sh scripts/check-version.sh                     # Cargo.toml only
#   sh scripts/check-version.sh v0.3.0              # and a release tag
#   sh scripts/check-version.sh v0.3.0 target/release/nico
#
# Used by CI and by the release workflow before anything is uploaded, so a
# mislabelled release cannot happen.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MANIFEST="$ROOT/Cargo.toml"
[ -f "$MANIFEST" ] || {
    echo "Cargo.toml not found" >&2
    exit 1
}

VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$MANIFEST" | head -n 1)"
[ -n "$VERSION" ] || {
    echo "no version in Cargo.toml" >&2
    exit 1
}

TAG="${1:-}"
BINARY="${2:-}"
STATUS=0

if [ -n "$TAG" ]; then
    case "$TAG" in
        "v$VERSION") ;;
        *)
            echo "tag $TAG does not match Cargo.toml version $VERSION" >&2
            STATUS=1
            ;;
    esac
fi

if [ -n "$BINARY" ]; then
    [ -x "$BINARY" ] || {
        echo "$BINARY is not executable" >&2
        exit 1
    }
    REPORTED="$("$BINARY" --version | awk '{print $2}')"
    if [ "$REPORTED" != "$VERSION" ]; then
        echo "$BINARY reports $REPORTED but Cargo.toml says $VERSION" >&2
        STATUS=1
    fi
fi

if [ "$STATUS" = "0" ]; then
    echo "version $VERSION is consistent"
fi
exit "$STATUS"
