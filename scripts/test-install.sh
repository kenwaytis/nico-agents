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
# --help, "no terminal means no setup", and the install-directory policy (root
# vs user defaults, --dir, existing installs outside PATH, symlink entry,
# foreign same-named programs, systemd unit paths, rollback, user data).
#
# Nothing here touches the real /usr/local/bin or any real systemd unit: the
# installer is pointed at sandbox directories through NICO_SYSTEM_BIN_DIR and
# NICO_SYSTEM_UNIT_DIR, and systemctl is replaced by a logging fake.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${NICO_TEST_BIN:-$ROOT/target/release/nico-agents}"
[ -x "$BIN" ] || BIN="$ROOT/target/release/nico-agents.exe"
if [ ! -x "$BIN" ]; then
    echo "build the binary first: cargo build --release" >&2
    exit 1
fi
VER="$("$BIN" --version | awk '{print $2}')"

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

# Sandbox stand-ins for the real system directories.
NICO_SYSTEM_BIN_DIR="$WORK/system-bin"
NICO_SYSTEM_UNIT_DIR="$WORK/units"
export NICO_SYSTEM_BIN_DIR NICO_SYSTEM_UNIT_DIR
mkdir -p "$NICO_SYSTEM_BIN_DIR" "$NICO_SYSTEM_UNIT_DIR" "$WORK/bin"
# The default fake systemctl reports "inactive" and logs nothing real.
cat >"$WORK/bin/systemctl" <<'EOF2'
#!/bin/sh
exit 1
EOF2
chmod 755 "$WORK/bin/systemctl"

TARGET="x86_64-unknown-linux-musl"
make_uname Linux x86_64
make_release "v$VER" "$TARGET" "$BIN"
make_api "v$VER"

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
    *"Installed $VER"*) ok "install reported" ;;
    *) bad "install line missing: $OUT" ;;
esac
case "$OUT" in
    *"not on your PATH"*) ok "PATH hint printed" ;;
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
"$WORK/install-b/nico" --version | grep -q "$VER" && ok "upgraded binary is the new one" || bad "binary was not replaced"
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

mkdir -p "$WORK/bad-release/v$VER"
cp "$WORK/release/v$VER/"*.tar.gz "$WORK/bad-release/v$VER/"
printf '%s  %s\n' "0000000000000000000000000000000000000000000000000000000000000000" \
    "nico-agents-$TARGET.tar.gz" >"$WORK/bad-release/v$VER/SHA256SUMS"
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
mkdir -p "$WORK/evil-release/v$VER"
cp "$WORK/evil/nico-agents-$TARGET.tar.gz" "$WORK/evil-release/v$VER/"
(
    cd "$WORK/evil-release/v$VER"
    sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null ||
        sha256sum ./*.tar.gz | sed 's#\./##' >SHA256SUMS
)
OUT="$(PATH="$WORK/bin:$ORIG_PATH" NICO_RELEASE_API="$(file_url "$WORK/api")" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/evil-release")" HOME="$WORK/home" NO_COLOR=1 \
    sh "$ROOT/install.sh" --dir "$WORK/install-g" --no-setup 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != "0" ] && ok "unexpected archive member rejected" || bad "archive accepted"

# --- 9. --version selects a release ---------------------------------------

OUT="$(install_run "$WORK/install-h" --version "v$VER" 2>&1)" && STATUS=0 || STATUS=$?
case "$OUT" in
    *"Release: v$VER"*) ok "--version selects the release" ;;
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
mkdir -p "$WORK/mismatch-release/v$VER"
cp "$WORK/mismatch/asset.tar.gz" "$WORK/mismatch-release/v$VER/nico-agents-$TARGET.tar.gz"
(
    cd "$WORK/mismatch-release/v$VER"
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
    *"but the release is $VER"*) ok "version mismatch is explained" ;;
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
    mkdir -p "$WORK/link" "$WORK/link-release/v$VER" "$WORK/install-l"
    "$PYTHON" - "$WORK/link/asset.tar.gz" <<'PY'
import sys, tarfile
with tarfile.open(sys.argv[1], "w:gz") as tar:
    info = tarfile.TarInfo("nico")
    info.type = tarfile.SYMTYPE
    info.linkname = "/etc/passwd"
    tar.addfile(info)
PY
    cp "$WORK/link/asset.tar.gz" "$WORK/link-release/v$VER/nico-agents-$TARGET.tar.gz"
    (
        cd "$WORK/link-release/v$VER"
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


# --- 14. install-directory policy ------------------------------------------

# A PATH like a Debian root SSH login: system directories only, never
# ~/.local/bin. $WORK/system-bin stands for /usr/local/bin; $WORK/tools holds
# just the commands the installer needs, so nothing from the host leaks in.
TOOLS="$WORK/tools"
mkdir -p "$TOOLS"
for tool in sh curl tar sha256sum shasum awk sed grep head tr mktemp cp mv ln rm chmod mkdir \
    cat dirname basename readlink id env date cut sort wc rmdir touch ls gzip gunzip xargs find sleep; do
    path="$(command -v "$tool" 2>/dev/null || true)"
    case "$path" in /*) ln -sf "$path" "$TOOLS/$tool" ;; esac
done
DEBIAN_PATH="$WORK/bin:$NICO_SYSTEM_BIN_DIR:$TOOLS"

# iso <home> [env assignments...] -- <installer args...>
iso() {
    iso_home="$1"
    shift
    iso_env=""
    while [ "$#" -gt 0 ] && [ "$1" != "--" ]; do
        iso_env="$iso_env $1"
        shift
    done
    [ "${1:-}" = "--" ] && shift
    # shellcheck disable=SC2086
    env -i PATH="${ISO_PATH:-$DEBIAN_PATH}" HOME="$iso_home" NO_COLOR=1 \
        NICO_RELEASE_API="$(file_url "$WORK/api")" \
        NICO_RELEASE_DOWNLOAD="$(file_url "$WORK/release")" \
        NICO_SYSTEM_BIN_DIR="$NICO_SYSTEM_BIN_DIR" NICO_SYSTEM_UNIT_DIR="$NICO_SYSTEM_UNIT_DIR" \
        $iso_env sh "$ROOT/install.sh" --no-setup "$@"
}

make_old() {
    # make_old <path> <version>: a stand-in for an installed older release
    mkdir -p "$(dirname "$1")"
    cat >"$1" <<EOF2
#!/bin/sh
[ "\$1" = "--version" ] && echo "nico $2" && exit 0
exit 0
EOF2
    chmod 755 "$1"
}

version_of() { "$1" --version 2>/dev/null | awk '{print $2}'; }
count_files() { find "$@" -type f -name nico 2>/dev/null | wc -l | tr -d ' '; }
fingerprint() { (cd "$1" && find . -type f | sort | xargs cat | sha256sum | awk '{print $1}'); }

# Earlier sections installed as a pretend root and left command entries behind.
rm -rf "$NICO_SYSTEM_BIN_DIR"/* "$NICO_SYSTEM_UNIT_DIR"/*

# 14a. root, fresh: /usr/local/bin by default.
make_id 0
RH="$WORK/root-a"
mkdir -p "$RH"
OUT="$(iso "$RH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && ok "root fresh install succeeds" || bad "root fresh install failed: $OUT"
[ -x "$NICO_SYSTEM_BIN_DIR/nico" ] && [ ! -L "$NICO_SYSTEM_BIN_DIR/nico" ] &&
    ok "root fresh install uses /usr/local/bin" || bad "root fresh install not in the system bin dir"
[ ! -e "$RH/.local/bin/nico" ] && ok "root fresh install leaves ~/.local/bin alone" || bad "root also installed into ~/.local/bin"
[ -L "$NICO_SYSTEM_BIN_DIR/nico-agents" ] && ok "root fresh install keeps the nico-agents link" || bad "nico-agents link missing"
case "$OUT" in
    *"not on your PATH"*) bad "root fresh install claims nico is off PATH: $OUT" ;;
    *) ok "no PATH warning when the install dir is on PATH" ;;
esac
case "$OUT" in
    *"installed successfully"*"$NICO_SYSTEM_BIN_DIR/nico"*"nico setup"*) ok "summary shows the real binary path" ;;
    *) bad "summary missing: $OUT" ;;
esac
PATH="$DEBIAN_PATH" nico --version >/dev/null 2>&1 && ok "nico resolves on a Debian-root PATH" || bad "nico not found on the minimal PATH"
rm -rf "$NICO_SYSTEM_BIN_DIR"/* "$RH"

# 14b. normal user, fresh: ~/.local/bin, no root-only side effects.
make_id 1000
UH="$WORK/user-a"
mkdir -p "$UH"
OUT="$(iso "$UH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && ok "user fresh install succeeds" || bad "user fresh install failed: $OUT"
[ -x "$UH/.local/bin/nico" ] && ok "user fresh install uses ~/.local/bin" || bad "user install not in ~/.local/bin"
[ -z "$(ls "$NICO_SYSTEM_BIN_DIR")" ] && ok "user install never touches the system bin dir" || bad "user install wrote into the system bin dir"
case "$OUT" in
    *"not on your PATH"*"export PATH=\"$UH/.local/bin:\$PATH\""*">> ~/."*) ok "PATH repair: export and profile hints shown" ;;
    *) bad "PATH hints missing: $OUT" ;;
esac
case "$OUT" in
    *"$UH/.local/bin/nico setup"*) ok "next steps use the absolute path while nico is off PATH" ;;
    *) bad "absolute-path next step missing: $OUT" ;;
esac
case "$OUT" in
    *"  nico setup"*) bad "claims plain nico works while it does not: $OUT" ;;
    *) ok "does not promise a bare nico command that would fail" ;;
esac
[ ! -e "$UH/.bashrc" ] && [ ! -e "$UH/.profile" ] && ok "shell profiles are never modified" || bad "a shell profile was written"
# On PATH: plain command is advertised.
OUT="$(ISO_PATH="$UH/.local/bin:$DEBIAN_PATH" iso "$UH" -- 2>&1)" || true
case "$OUT" in
    *"  nico setup"*) ok "bare nico advertised when it really resolves" ;;
    *) bad "bare nico not advertised on PATH: $OUT" ;;
esac
rm -rf "$UH"

# 14c. --dir beats an existing install and the default.
make_id 0
RH="$WORK/root-c"
make_old "$RH/.local/bin/nico" 0.3.1
OUT="$(iso "$RH" -- --dir "$WORK/custom-c" 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && [ "$(version_of "$WORK/custom-c/nico")" = "$VER" ] && ok "--dir wins over an existing install" || bad "--dir not honoured: $OUT"
[ "$(version_of "$RH/.local/bin/nico")" = "0.3.1" ] && ok "the existing copy is untouched by an explicit --dir" || bad "existing copy was modified"
OUT="$(iso "$RH" NICO_INSTALL_DIR="$WORK/custom-c2" -- 2>&1)" || true
[ -x "$WORK/custom-c2/nico" ] && ok "NICO_INSTALL_DIR behaves like --dir" || bad "NICO_INSTALL_DIR ignored"
rm -rf "$RH" "$WORK/custom-c" "$WORK/custom-c2" "$NICO_SYSTEM_BIN_DIR"/*

# 14d. legacy root install in /root/.local/bin, not on PATH.
RH="$WORK/root-d"
make_old "$RH/.local/bin/nico" 0.3.1
ln -s nico "$RH/.local/bin/nico-agents"
mkdir -p "$RH/.local/share/nico-agents/workspace" "$RH/.local/share/nico-agents/credentials" "$RH/.config/nico-agents" "$RH/.local/state/nico"
printf 'memory\n' >"$RH/.local/share/nico-agents/workspace/MEMORY.md"
printf 'secret\n' >"$RH/.local/share/nico-agents/credentials/openai.json"
printf 'model = "x"\n' >"$RH/.config/nico-agents/config.toml"
printf '{"s":1}\n' >"$RH/.local/state/nico/session.jsonl"
BEFORE="$(fingerprint "$RH/.local/share"; fingerprint "$RH/.config"; fingerprint "$RH/.local/state")"
OUT="$(iso "$RH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && ok "legacy root install upgrades without flags" || bad "legacy upgrade failed: $OUT"
[ "$(version_of "$RH/.local/bin/nico")" = "$VER" ] && ok "the existing /root/.local/bin binary was upgraded in place" || bad "existing binary not upgraded"
[ ! -e "$NICO_SYSTEM_BIN_DIR/nico" ] || [ -L "$NICO_SYSTEM_BIN_DIR/nico" ] && ok "no second copy in the system bin dir" || bad "duplicate regular file in system bin dir"
[ "$(count_files "$RH" "$NICO_SYSTEM_BIN_DIR")" = "1" ] && ok "exactly one nico binary exists" || bad "more than one nico binary"
[ -L "$NICO_SYSTEM_BIN_DIR/nico" ] && [ "$(readlink "$NICO_SYSTEM_BIN_DIR/nico")" = "$RH/.local/bin/nico" ] &&
    ok "root gets a /usr/local/bin symlink to the existing binary" || bad "symlink entry missing"
[ -L "$NICO_SYSTEM_BIN_DIR/nico-agents" ] && ok "nico-agents entry symlinked too" || bad "nico-agents entry missing"
[ "$(PATH="$DEBIAN_PATH" version_of nico)" = "$VER" ] && ok "bare nico works on the minimal root PATH after the install" || bad "nico still not found"
case "$OUT" in
    *"Command entry"*) ok "the new command entry is reported" ;;
    *) bad "command entry not reported: $OUT" ;;
esac
[ "$(version_of "$RH/.local/bin/nico.prev")" = "0.3.1" ] && ok "previous binary kept as nico.prev" || bad "no backup of the previous binary"
AFTER="$(fingerprint "$RH/.local/share"; fingerprint "$RH/.config"; fingerprint "$RH/.local/state")"
[ "$BEFORE" = "$AFTER" ] && ok "workspace, credentials, config and sessions are byte-identical" || bad "user data changed"

# 14e. reinstall through the symlink: still one binary, same link.
OUT="$(iso "$RH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && ok "repeat install succeeds" || bad "repeat install failed: $OUT"
case "$OUT" in
    *Reinstalled*) ok "repeat install is recognised as a reinstall" ;;
    *) bad "reinstall not recognised: $OUT" ;;
esac
[ "$(count_files "$RH" "$NICO_SYSTEM_BIN_DIR")" = "1" ] && [ -L "$NICO_SYSTEM_BIN_DIR/nico" ] &&
    ok "repeat install leaves one binary and the same symlink" || bad "repeat install duplicated the binary"
case "$OUT" in
    *"Install directory: $RH/.local/bin"*"existing installation"*) ok "the existing directory is reused" ;;
    *) bad "existing dir not reused: $OUT" ;;
esac

# 14f. rollback through the symlink: the backup sits next to the real file.
# (the reinstall above made nico.prev a copy of 0.4.1, so stage a 0.3.1 backup)
make_old "$RH/.local/bin/nico.prev" 0.3.1
cp -p "$RH/.local/bin/nico.prev" "$RH/.local/bin/.nico.rollback" && mv -f "$RH/.local/bin/.nico.rollback" "$RH/.local/bin/nico"
[ "$(PATH="$DEBIAN_PATH" version_of nico)" = "0.3.1" ] &&
    ok "restoring nico.prev works through the unchanged symlink" || bad "rollback via symlink broke the entry"
# Upgrade again from the rolled-back state; the link keeps resolving.
OUT="$(iso "$RH" -- 2>&1)" || true
[ "$(PATH="$DEBIAN_PATH" version_of nico)" = "$VER" ] && ok "upgrade after a rollback works through the symlink" || bad "upgrade after rollback failed"
rm -rf "$RH" "$NICO_SYSTEM_BIN_DIR"/*

# 14g. custom directory found through the service unit; unit and account preserved.
RH="$WORK/root-g"
make_old "$WORK/opt/nico-g/nico" 0.4.0
mkdir -p "$RH"
cat >"$NICO_SYSTEM_UNIT_DIR/nico.service" <<EOF2
# Managed by Nico Agents
[Service]
User=root
ExecStart="$WORK/opt/nico-g/nico" serve
EOF2
UNIT_BEFORE="$(sha256sum "$NICO_SYSTEM_UNIT_DIR/nico.service" | awk '{print $1}')"
mkdir -p "$WORK/sbin-g"
cat >"$WORK/sbin-g/systemctl" <<EOF2
#!/bin/sh
echo "\$@" >>"$WORK/systemctl-g.log"
case "\$*" in "is-active --quiet nico.service") exit 0 ;; esac
exit 0
EOF2
chmod 755 "$WORK/sbin-g/systemctl"
: >"$WORK/systemctl-g.log"
OUT="$(ISO_PATH="$WORK/sbin-g:$DEBIAN_PATH" iso "$RH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && [ "$(version_of "$WORK/opt/nico-g/nico")" = "$VER" ] && ok "a custom install dir is found through the service unit" || bad "custom dir upgrade failed: $OUT"
[ "$(sha256sum "$NICO_SYSTEM_UNIT_DIR/nico.service" | awk '{print $1}')" = "$UNIT_BEFORE" ] && ok "the systemd unit (ExecStart, account) is byte-identical" || bad "the unit file changed"
grep -q "stop nico.service" "$WORK/systemctl-g.log" && grep -q "start nico.service" "$WORK/systemctl-g.log" &&
    ok "the system service was stopped and started again" || bad "service not cycled"
[ "$(count_files "$RH" "$NICO_SYSTEM_BIN_DIR" "$WORK/opt")" = "1" ] && ok "custom-path upgrade leaves one binary" || bad "custom-path upgrade duplicated the binary"
[ -L "$NICO_SYSTEM_BIN_DIR/nico" ] && [ "$(readlink "$NICO_SYSTEM_BIN_DIR/nico")" = "$WORK/opt/nico-g/nico" ] && ok "a root entry points at the custom binary" || bad "no entry for the custom install"
rm -rf "$RH" "$WORK/opt" "$NICO_SYSTEM_BIN_DIR"/* "$NICO_SYSTEM_UNIT_DIR"/*

# 14h. foreign same-named programs are never overwritten or adopted.
RH="$WORK/root-h"
make_old "$RH/.local/bin/nico" 0.3.1
printf '#!/bin/sh\necho "other tool 1.0"\n' >"$NICO_SYSTEM_BIN_DIR/nico"
chmod 755 "$NICO_SYSTEM_BIN_DIR/nico"
printf '#!/bin/sh\necho "foreign"\n' >"$RH/.local/bin/nico-agents"
chmod 755 "$RH/.local/bin/nico-agents"
FOREIGN="$(sha256sum "$NICO_SYSTEM_BIN_DIR/nico" | awk '{print $1}')"
OUT="$(iso "$RH" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" = 0 ] && [ "$(version_of "$RH/.local/bin/nico")" = "$VER" ] && ok "install proceeds next to a foreign nico on PATH" || bad "install failed: $OUT"
[ "$(sha256sum "$NICO_SYSTEM_BIN_DIR/nico" | awk '{print $1}')" = "$FOREIGN" ] && [ ! -L "$NICO_SYSTEM_BIN_DIR/nico" ] && ok "the foreign program was not overwritten" || bad "foreign program overwritten"
case "$OUT" in
    *"currently runs"*"$NICO_SYSTEM_BIN_DIR/nico"*"$RH/.local/bin/nico"*) ok "the shadowing program is reported with the absolute path to the new one" ;;
    *) bad "shadowing not reported: $OUT" ;;
esac
[ "$("$RH/.local/bin/nico-agents")" = "foreign" ] && ok "a foreign nico-agents is left untouched" || bad "foreign nico-agents replaced"
rm -rf "$RH" "$NICO_SYSTEM_BIN_DIR"/*

# 14i. failure after the swap restores the previous binary.
FAILDIR="$WORK/fail-release"
mkdir -p "$WORK/fail-stage" "$FAILDIR/v$VER"
cat >"$WORK/fail-stage/nico" <<EOF2
#!/bin/sh
# Runs under its temporary name, but refuses to run once installed as \`nico\`.
case "\$0" in */nico) exit 1 ;; esac
[ "\$1" = "--version" ] && echo "nico $VER"
exit 0
EOF2
chmod 755 "$WORK/fail-stage/nico"
(cd "$WORK/fail-stage" && tar -czf "$FAILDIR/v$VER/nico-agents-$TARGET.tar.gz" nico)
(cd "$FAILDIR/v$VER" && sha256sum -- *.tar.gz >SHA256SUMS)
RH="$WORK/root-i"
make_old "$RH/.local/bin/nico" 0.3.1
OUT="$(iso "$RH" NICO_RELEASE_DOWNLOAD="$(file_url "$FAILDIR")" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != 0 ] && ok "a binary that dies after install fails the install" || bad "broken install reported success"
[ "$(version_of "$RH/.local/bin/nico")" = "0.3.1" ] && ok "the previous binary is restored automatically" || bad "previous binary not restored"
case "$OUT" in *"was restored"*) ok "the restore is reported" ;; *) bad "restore not reported: $OUT" ;; esac
rm -rf "$RH"
OUT="$(iso "$WORK/root-i2" NICO_RELEASE_DOWNLOAD="$(file_url "$FAILDIR")" -- 2>&1)" && STATUS=0 || STATUS=$?
[ "$STATUS" != 0 ] && [ ! -e "$NICO_SYSTEM_BIN_DIR/nico" ] && ok "a failed fresh install leaves no binary behind" || bad "failed fresh install left a binary"
rm -rf "$WORK/root-i2" "$NICO_SYSTEM_BIN_DIR"/*
rm -f "$WORK/bin/id"

echo ""
echo "  $PASS passed, $FAIL failed"
[ "$FAIL" = "0" ] || exit 1
sh "$ROOT/scripts/test-install-i18n.sh"
# Loopback HTTP covers the handoff of real release URL settings (file://
# fixtures are intentionally never saved as self-update sources).
if command -v python3 >/dev/null 2>&1; then
    PATH="$WORK/bin:$ORIG_PATH" python3 "$ROOT/scripts/test-release-source-install.py" \
        "$ROOT/install.sh" "$WORK" "$WORK" "$VER"
fi
