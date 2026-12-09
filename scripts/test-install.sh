#!/bin/sh
# Exercises install.sh against a local fake release.
#
#   sh scripts/test-install.sh
#
# Run from a POSIX shell (Linux, macOS, WSL or Git Bash). It builds nothing: it
# packages an existing binary as the release artifact, so run
# `cargo build --release` first, or point NICO_TEST_BIN at a built binary.
#
# Covered: fresh install, reinstall, upgrade, checksum mismatch, missing asset,
# unsupported platform, root installation, unexpected archive member, --no-setup,
# --help, and "no terminal means no setup".
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${NICO_TEST_BIN:-$ROOT/target/release/nico-agents}"
[ -x "$BIN" ] || BIN="$ROOT/target/release/nico-agents.exe"
if [ ! -x "$BIN" ]; then
    echo "build the binary first: cargo build --release" >&2
    exit 1
fi

WORK="$(mktemp -d)"
ORIG_PATH="$PATH"
trap 'rm -rf "$WORK"' EXIT HUP INT TERM
PASS=0
FAIL=0

ok() {
    PASS=$((PASS + 1))
    echo "  ok   $*"
}
bad() {
    FAIL=$((FAIL + 1))
    echo "  FAIL $*"
}
check() {
    # check <description> <command...>
    description="$1"
    shift
    if "$@" >/dev/null 2>&1; then ok "$description"; else bad "$description"; fi
}
check_missing() {
    description="$1"
    shift
    if "$@" >/dev/null 2>&1; then bad "$description"; else ok "$description"; fi
}

# --- fake release ----------------------------------------------------------

make_release() {
    # make_release <tag> <target> <binary>
    tag="$1"
    target="$2"
    binary="$3"
    dir="$WORK/release/$tag"
    mkdir -p "$dir"
    stage="$WORK/stage/$tag-$target"
    rm -rf "$stage"
    mkdir -p "$stage"
    cp "$binary" "$stage/nico"
    chmod 755 "$stage/nico"
    printf 'quickstart\n' >"$stage/QUICKSTART.md"
    (
        cd "$stage"
        tar -czf "$dir/nico-agents-$target.tar.gz" nico QUICKSTART.md
    )
    if [ ! -f "$dir/SHA256SUMS" ]; then
        (
            cd "$dir"
            sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null ||
                sha256sum ./*.tar.gz | sed 's#\./##' >SHA256SUMS ||
                shasum -a 256 ./*.tar.gz | sed 's#\./##' >SHA256SUMS
        )
    fi
}

# The API endpoint the installer asks for: <api>/releases/latest
make_api() {
    tag="$1"
    mkdir -p "$WORK/api/releases"
    cat >"$WORK/api/releases/latest" <<EOF
{
  "tag_name": "$tag",
  "prerelease": false,
  "assets": []
}
EOF
    if [ ! -f "$WORK/api/releases/latest" ]; then
        echo "cannot write the fake API response" >&2
        exit 1
    fi
}

# A file:// URL that the host's own curl can open (Git Bash needs a Windows path).
file_url() {
    path="$1"
    if command -v cygpath >/dev/null 2>&1; then
        path="$(cygpath -m "$path")"
    fi
    printf 'file://%s' "$path"
}

# uname shim so the platform detection can be exercised on any host.
make_uname() {
    os="$1"
    arch="$2"
    mkdir -p "$WORK/bin"
    cat >"$WORK/bin/uname" <<EOF
#!/bin/sh
case "\$1" in
  -s) echo "$os" ;;
  -m) echo "$arch" ;;
  *)  echo "$os" ;;
esac
EOF
    chmod 755 "$WORK/bin/uname"
}

make_id() {
    uid="$1"
    mkdir -p "$WORK/bin"
    cat >"$WORK/bin/id" <<EOF
#!/bin/sh
case "\$1" in
  -u) echo "$uid" ;;
  *)  echo "uid=$uid" ;;
esac
EOF
    chmod 755 "$WORK/bin/id"
}

install_run() {
    # install_run <install dir> [args...]
    dir="$1"
    shift
    PATH="$WORK/bin:$ORIG_PATH" \
        NICO_RELEASE_API="$(file_url "$WORK/api")" \
        NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/release")" \
        HOME="$WORK/home" \
        NO_COLOR=1 \
        sh "$ROOT/install.sh" --dir "$dir" --no-setup "$@"
}

TARGET="x86_64-unknown-linux-musl"
make_uname Linux x86_64
make_release v0.4.0 "$TARGET" "$BIN"
make_api v0.4.0

echo "install.sh"
echo ""

# --- 1. fresh install ------------------------------------------------------

OUT="$(install_run "$WORK/install-a" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = "0" ] && ok "fresh install exits 0" || bad "fresh install exited $STATUS: $OUT"
[ -x "$WORK/install-a/nico" ] && ok "binary installed" || bad "binary missing"
"$WORK/install-a/nico" --version >/dev/null 2>&1 && ok "installed binary runs" || bad "installed binary does not run"
[ -e "$WORK/install-a/nico-agents" ] && ok "compatibility name present" || bad "compatibility name missing"
case "$OUT" in
    *"✓ Platform: Linux x86_64"* | *"ok Platform: Linux x86_64"*) ok "platform reported" ;;
    *) bad "platform line missing: $OUT" ;;
esac
case "$OUT" in
    *"Checksum verified"*) ok "checksum verified" ;;
    *) bad "checksum line missing" ;;
esac
case "$OUT" in
    *"Installed 0.4.0"*) ok "install reported" ;;
    *) bad "install line missing: $OUT" ;;
esac
case "$OUT" in
    *"not in your PATH"*) ok "PATH hint printed" ;;
    *) bad "PATH hint missing" ;;
esac

# --- 2. reinstall ----------------------------------------------------------

OUT="$(install_run "$WORK/install-a" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = "0" ] && ok "reinstall exits 0" || bad "reinstall exited $STATUS"
case "$OUT" in
    *Reinstalled*) ok "reinstall detected" ;;
    *) bad "reinstall not reported: $OUT" ;;
esac

# --- 3. upgrade from an older binary --------------------------------------

mkdir -p "$WORK/install-b"
cat >"$WORK/install-b/nico" <<'EOF'
#!/bin/sh
[ "$1" = "--version" ] && echo "nico 0.2.0" && exit 0
exit 0
EOF
chmod 755 "$WORK/install-b/nico"
OUT="$(install_run "$WORK/install-b" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = "0" ] && ok "upgrade exits 0" || bad "upgrade exited $STATUS"
case "$OUT" in
    *"Upgraded 0.2.0"*) ok "upgrade detected" ;;
    *) bad "upgrade not reported: $OUT" ;;
esac
"$WORK/install-b/nico" --version | grep -q "0.4.0" && ok "upgraded binary is the new one" || bad "binary was not replaced"
if [ -x "$WORK/install-b/nico.prev" ]; then
    if "$WORK/install-b/nico.prev" --version | grep -q "0.2.0"; then
        ok "previous binary kept as nico.prev"
    else
        bad "nico.prev is not the old binary"
    fi
else
    bad "no rollback copy of the previous binary"
fi

# --- 4. checksum mismatch --------------------------------------------------

mkdir -p "$WORK/bad-release/v0.4.0"
cp "$WORK/release/v0.4.0/"*.tar.gz "$WORK/bad-release/v0.4.0/"
printf '%s  %s\n' "0000000000000000000000000000000000000000000000000000000000000000" \
    "nico-agents-$TARGET.tar.gz" >"$WORK/bad-release/v0.4.0/SHA256SUMS"
mkdir -p "$WORK/install-c"
OUT="$(PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/bad-release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-c" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "checksum mismatch fails" || bad "checksum mismatch was accepted"
[ ! -e "$WORK/install-c/nico" ] && ok "nothing installed on checksum failure" || bad "binary installed despite mismatch"
case "$OUT" in
    *"checksum mismatch"*) ok "checksum error explains itself" ;;
    *) bad "unexpected error: $OUT" ;;
esac

# --- 5. missing asset ------------------------------------------------------

OUT="$(PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/empty")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-d" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "missing asset fails" || bad "missing asset accepted"

# --- 6. unsupported platform ----------------------------------------------

make_uname FreeBSD x86_64
OUT="$(install_run "$WORK/install-e" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "unsupported OS fails" || bad "unsupported OS accepted"
case "$OUT" in
    *"unsupported operating system"*) ok "unsupported OS explained" ;;
    *) bad "unexpected message: $OUT" ;;
esac
make_uname Linux riscv64
OUT="$(install_run "$WORK/install-e" 2>&1)" && STATUS=0 || STATUS=$?
case "$OUT" in
    *"unsupported CPU architecture"*) ok "unsupported CPU explained" ;;
    *) bad "unexpected message: $OUT" ;;
esac
make_uname Linux x86_64

# --- 7. root installation and compatibility flag ---------------------------

make_id 0
OUT="$(install_run "$WORK/install-f" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = "0" ] && ok "root installs by default" || bad "root install failed: $OUT"
case "$OUT" in
    *"bash tool executes commands with root privileges"*) ok "root install warns about bash privileges" ;;
    *) bad "root privilege warning missing: $OUT" ;;
esac
OUT="$(install_run "$WORK/install-f" --allow-root 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = "0" ] && ok "legacy root flag accepted" || bad "legacy flag failed: $OUT"
rm -f "$WORK/bin/id"

# --- 8. unexpected archive member -----------------------------------------

mkdir -p "$WORK/evil/stage"
cp "$BIN" "$WORK/evil/stage/nico"
printf '#!/bin/sh\necho evil\n' >"$WORK/evil/stage/evil.sh"
chmod 755 "$WORK/evil/stage/nico"
(
    cd "$WORK/evil/stage"
    tar -czf "$WORK/evil/nico-agents-$TARGET.tar.gz" nico evil.sh
)
mkdir -p "$WORK/evil-release/v0.4.0"
cp "$WORK/evil/nico-agents-$TARGET.tar.gz" "$WORK/evil-release/v0.4.0/"
(
    cd "$WORK/evil-release/v0.4.0"
    sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null ||
        sha256sum ./*.tar.gz | sed 's#\./##' >SHA256SUMS
)
OUT="$(PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/evil-release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-g" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "unexpected archive member rejected" || bad "archive accepted"

# --- 9. --version selects a release ---------------------------------------

OUT="$(install_run "$WORK/install-h" --version v0.4.0 2>&1)" && STATUS=0 || STATUS=$?
case "$OUT" in
    *"Release: v0.4.0"*) ok "--version selects the release" ;;
    *) bad "--version ignored: $OUT" ;;
esac
OUT="$(install_run "$WORK/install-h" --version 0.2.0 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "unknown version fails cleanly" || bad "unknown version accepted"

# --- 10. help and no-terminal behaviour -----------------------------------

if sh "$ROOT/install.sh" --help | grep -q "Usage: install.sh"; then
    ok "--help works"
else
    bad "--help output missing"
fi
if PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-i" </dev/null 2>&1 | grep -q "No terminal"; then
    ok "without a terminal setup is skipped, not attempted"
else
    bad "no-terminal path did not skip setup"
fi

# --- 11. a running service is stopped through systemd ---------------------

mkdir -p "$WORK/sbin"
cat >"$WORK/sbin/systemctl" <<EOF
#!/bin/sh
echo "\$@" >>"$WORK/systemctl.log"
case "\$*" in
  "--user is-active --quiet nico.service") exit 0 ;;
  *) exit 0 ;;
esac
EOF
chmod 755 "$WORK/sbin/systemctl"
PATH="$WORK/sbin:$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-j" --no-setup >/dev/null 2>&1 || true
if grep -q "stop nico.service" "$WORK/systemctl.log" 2>/dev/null; then
    ok "running service stopped before replacing the binary"
else
    bad "service was not stopped"
fi
if grep -q "start nico.service" "$WORK/systemctl.log" 2>/dev/null; then
    ok "service started again after the install"
else
    bad "service was not restarted"
fi

# --- 12. a rejected candidate never interrupts the service -----------------

# The binary in this archive runs but reports the wrong version, so the install
# is refused *before* the running service is stopped. That keeps the outage to
# the atomic swap; the trap below covers an interruption during the swap itself.
mkdir -p "$WORK/mismatch/stage"
cat >"$WORK/mismatch/stage/nico" <<'EOF'
#!/bin/sh
[ "$1" = "--version" ] && echo "nico 0.1.0" && exit 0
exit 0
EOF
chmod 755 "$WORK/mismatch/stage/nico"
(
    cd "$WORK/mismatch/stage"
    tar -czf "$WORK/mismatch/asset.tar.gz" nico
)
mkdir -p "$WORK/mismatch-release/v0.4.0"
cp "$WORK/mismatch/asset.tar.gz" "$WORK/mismatch-release/v0.4.0/nico-agents-$TARGET.tar.gz"
(
    cd "$WORK/mismatch-release/v0.4.0"
    sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null ||
        sha256sum ./*.tar.gz | sed 's#\./##' >SHA256SUMS
)
mkdir -p "$WORK/install-k"
: >"$WORK/systemctl.log"
OUT="$(PATH="$WORK/sbin:$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/mismatch-release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-k" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "a binary reporting the wrong version is refused" || bad "version mismatch accepted"
case "$OUT" in
    *"but the release is 0.4.0"*) ok "version mismatch is explained" ;;
    *) bad "unexpected message: $OUT" ;;
esac
[ ! -e "$WORK/install-k/nico" ] && ok "nothing installed after the refusal" || bad "binary installed anyway"
if grep -q "stop nico.service" "$WORK/systemctl.log" 2>/dev/null; then
    bad "the service was stopped even though the candidate was rejected"
else
    ok "the running service was not interrupted by a rejected candidate"
fi

# --- 12b. an interruption after the stop still restores the service --------

# A fake systemctl that stops the service and then interrupts the installer,
# which is what Ctrl-C right after "Stopping the running service" looks like.
mkdir -p "$WORK/sbin-interrupt"
cat >"$WORK/sbin-interrupt/systemctl" <<EOF
#!/bin/sh
echo "\$@" >>"$WORK/systemctl.log"
case "\$*" in
  "--user is-active --quiet nico.service") exit 0 ;;
  "--user stop nico.service")
    installer=\$PPID
    ( sleep 0.2; kill -TERM "\$installer" 2>/dev/null ) &
    exit 0
    ;;
  *) exit 0 ;;
esac
EOF
chmod 755 "$WORK/sbin-interrupt/systemctl"
mkdir -p "$WORK/install-m"
: >"$WORK/systemctl.log"
PATH="$WORK/sbin-interrupt:$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-m" --no-setup >/dev/null 2>&1 || true
if grep -q "stop nico.service" "$WORK/systemctl.log" 2>/dev/null &&
    grep -q "start nico.service" "$WORK/systemctl.log" 2>/dev/null; then
    ok "an interrupted install starts the stopped service again"
else
    bad "an interrupted install left the service stopped"
fi

# --- 13. an archive entry that is a symlink is refused --------------------

# Git Bash on Windows cannot create symlinks, so the fixture is written with
# Python's tarfile when it is available; without it the check is skipped rather
# than pretended.
PYTHON=""
for candidate in python3 python; do
    if command -v "$candidate" >/dev/null 2>&1 &&
        "$candidate" -c 'import tarfile' >/dev/null 2>&1; then
        PYTHON="$candidate"
        break
    fi
done
if [ -n "$PYTHON" ]; then
    mkdir -p "$WORK/link" "$WORK/link-release/v0.4.0" "$WORK/install-l"
    "$PYTHON" - "$WORK/link/asset.tar.gz" <<'PY'
import sys, tarfile
with tarfile.open(sys.argv[1], "w:gz") as tar:
    info = tarfile.TarInfo("nico")
    info.type = tarfile.SYMTYPE
    info.linkname = "/etc/passwd"
    tar.addfile(info)
PY
    cp "$WORK/link/asset.tar.gz" "$WORK/link-release/v0.4.0/nico-agents-$TARGET.tar.gz"
    (
        cd "$WORK/link-release/v0.4.0"
        sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null ||
            sha256sum ./*.tar.gz | sed 's#\./##' >SHA256SUMS
    )
    OUT="$(PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
        NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/link-release")" HOME="$WORK/home" NO_COLOR=1 \
        sh "$ROOT/install.sh" --dir "$WORK/install-l" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
    [ "$STATUS" != "0" ] && ok "an archive entry that is not a regular file is refused" || bad "symlink entry accepted"
    [ ! -e "$WORK/install-l/nico" ] && ok "nothing installed from a symlink entry" || bad "symlink was installed"
    case "$OUT" in
        *"unexpected entry type"*) ok "the symlink is named in the error" ;;
        *) bad "unexpected message: $OUT" ;;
    esac
else
    echo "  skip symlink archive test (no python3 for the fixture)"
fi

echo ""
echo "  $PASS passed, $FAIL failed"
[ "$FAIL" = "0" ]
