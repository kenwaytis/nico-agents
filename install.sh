#!/bin/sh
# Nico Agents installer.
#
#   curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash
#
# The script only distributes and installs the binary: it detects the platform,
# downloads the matching release archive, verifies the published checksum,
# installs it (see "Where it installs") and then hands over to `nico setup`, which owns
# every configuration question. Nothing here writes configuration, credentials
# or workspace documents, and nothing here reads standard input: safe to pipe.
#
# Options:
#   --version <tag>    install a specific release (for example v0.4.1)
#   --no-setup         install only; do not start the interactive setup
#   --dir <path>       install into <path> instead of the default directory
#   -h, --help         show this help
#
# Where it installs, in priority order:
#   1. --dir / NICO_INSTALL_DIR
#   2. the directory of an existing Nico installation (found through the
#      service unit, PATH and the historical default directories)
#   3. /usr/local/bin for root, ~/.local/bin for everyone else
#
# Environment:
#   NICO_INSTALL_DIR       same as --dir
#   NICO_VERSION           same as --version
#   NICO_NO_SETUP=1        same as --no-setup
#   NICO_RELEASE_API       GitHub API base, for a mirror
#   NICO_RELEASE_DOWNLOAD  release download base, for a mirror

set -eu

REPO="${NICO_REPO:-kenwaytis/nico-agents}"
API_BASE="${NICO_RELEASE_API:-https://api.github.com/repos/${REPO}}"
DOWNLOAD_BASE="${NICO_RELEASE_DOWNLOAD:-https://github.com/${REPO}/releases/download}"
INSTALL_DIR="${NICO_INSTALL_DIR:-}"
# Where root gets its command entry. The variables below exist so the installer
# can be tested without touching the real system directories.
SYSTEM_BIN_DIR="${NICO_SYSTEM_BIN_DIR:-/usr/local/bin}"
SYSTEM_UNIT_DIR="${NICO_SYSTEM_UNIT_DIR:-/etc/systemd/system}"
VERSION="${NICO_VERSION:-}"
DO_SETUP=1
BINARY_NAME="nico"
COMPAT_NAME="nico-agents"

if [ "${NICO_NO_SETUP:-0}" = "1" ]; then
    DO_SETUP=0
fi

# --- output ----------------------------------------------------------------

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != "dumb" ]; then
    COLOR=1
else
    COLOR=0
fi

case "${LC_ALL:-${LC_CTYPE:-${LANG:-}}}" in
    *UTF-8* | *utf8* | *UTF8* | *utf-8*) UNICODE=1 ;;
    *) UNICODE=0 ;;
esac

paint() {
    # paint <colour> <text>
    if [ "$COLOR" = "1" ]; then
        printf '\033[%sm%s\033[0m' "$1" "$2"
    else
        printf '%s' "$2"
    fi
}

purple() { paint '38;5;183' "$1"; }
green() { paint '38;5;157' "$1"; }
yellow() { paint '38;5;229' "$1"; }
red() { paint '38;5;217' "$1"; }
dim() { paint '38;5;246' "$1"; }

mark() {
    if [ "$UNICODE" = "1" ]; then
        printf '  %s' "$(green '✓')"
    else
        printf '  %s' "$(green 'ok')"
    fi
}

say() { printf '%s\n' "$*"; }
step() { say "$(mark) $*"; }
warn() {
    if [ "$UNICODE" = "1" ]; then
        say "  $(yellow '!') $*"
    else
        say "  $(yellow 'warn') $*"
    fi
}
fail() {
    if [ "$UNICODE" = "1" ]; then
        say "  $(red '✗') $*" >&2
    else
        say "  $(red 'error') $*" >&2
    fi
}
die() {
    fail "$*"
    exit 1
}

usage() {
    cat <<'EOF'
Nico Agents installer

Usage: install.sh [options]

Options:
  --version <tag>    install a specific release (for example v0.4.1)
  --no-setup         install only; do not start the interactive setup
  --dir <path>       install into <path> instead of the default directory
  -h, --help         show this help

The installer downloads a prebuilt binary, verifies the published SHA-256 and
installs it. Install directory: --dir, else the directory of an existing Nico,
else /usr/local/bin for root and ~/.local/bin for other users. It never needs
sudo, never edits your shell configuration and never overwrites configuration,
credentials or memories.
EOF
}

# --- arguments -------------------------------------------------------------

while [ $# -gt 0 ]; do
    case "$1" in
        --version)
            [ $# -ge 2 ] || die "--version needs a value"
            VERSION="$2"
            shift 2
            ;;
        --version=*)
            VERSION="${1#*=}"
            shift
            ;;
        --dir)
            [ $# -ge 2 ] || die "--dir needs a value"
            INSTALL_DIR="$2"
            shift 2
            ;;
        --dir=*)
            INSTALL_DIR="${1#*=}"
            shift
            ;;
        --no-setup)
            DO_SETUP=0
            shift
            ;;
        --allow-root)
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (try --help)"
            ;;
    esac
done

# --- preconditions ---------------------------------------------------------

say ""
say "  $(purple 'NICO AGENTS')"
say "  $(dim 'A little agent with a long memory.')"
say ""

# Match the existing service scope during binary replacement. A legacy root
# user unit is kept in that scope until the new CLI migrates it; the installer
# never changes the scope itself, so it cannot disagree with `nico service
# install` about which instance is current.
SYSTEMCTL_SCOPE="--user"
LEGACY_UNIT=""
LEGACY_IS_OURS=0
if [ "$(id -u)" = 0 ]; then
    warn "Running as root: Nico's bash tool executes commands with root privileges."
    say "    $(dim 'Use a dedicated non-root account if you want OS-level isolation.')"
    SYSTEMCTL_SCOPE=""
    LEGACY_UNIT="${XDG_CONFIG_HOME:-${HOME}/.config}/systemd/user/nico.service"
    if [ -f "$LEGACY_UNIT" ] && grep -q '^# Managed by Nico Agents' "$LEGACY_UNIT"; then
        LEGACY_IS_OURS=1
    fi
    if [ ! -e "$SYSTEM_UNIT_DIR/nico.service" ] && [ "$LEGACY_IS_OURS" = 1 ]; then
        SYSTEMCTL_SCOPE="--user"
    fi
fi
systemctl_nico() { systemctl ${SYSTEMCTL_SCOPE:+$SYSTEMCTL_SCOPE} "$@"; }

# --- install directory -----------------------------------------------------

# A file counts as Nico only when it runs and says so; a same-named program from
# somewhere else is never adopted or overwritten.
is_nico() {
    [ -f "$1" ] && [ -x "$1" ] || return 1
    probe="$("$1" --version 2>/dev/null </dev/null | head -n 1)" || return 1
    case "$probe" in
        nico\ [0-9]* | nico-agents\ [0-9]*) return 0 ;;
        *) return 1 ;;
    esac
}

# Follows symlinks to the file that really holds the program, so an update
# replaces the binary and never a link pointing at it.
real_path() {
    rp="$1"
    hops=0
    while [ -L "$rp" ] && [ "$hops" -lt 20 ]; do
        target="$(readlink "$rp")" || break
        case "$target" in
            /*) rp="$target" ;;
            *) rp="$(dirname "$rp")/$target" ;;
        esac
        hops=$((hops + 1))
    done
    rdir="$(cd "$(dirname "$rp")" 2>/dev/null && pwd -P)" || {
        printf '%s' "$rp"
        return 0
    }
    printf '%s/%s' "$rdir" "$(basename "$rp")"
}

# The ExecStart binary of a unit this program wrote.
unit_binary() {
    [ -f "$1" ] && grep -q '^# Managed by Nico Agents' "$1" || return 1
    sed -n 's/^ExecStart="\{0,1\}\([^" ]*\)"\{0,1\} .*/\1/p' "$1" | head -n 1
}

# Existing installation, most authoritative first: the service that is running,
# then what PATH finds, then the directories earlier releases installed into.
# PATH alone is not enough: a root login shell often has no ~/.local/bin in it.
EXISTING_BIN=""
OTHER_COPIES=""
find_existing() {
    candidates=""
    if [ "$(id -u)" = 0 ]; then
        candidates="$(unit_binary "$SYSTEM_UNIT_DIR/nico.service" || true)"
    fi
    candidates="$candidates
$(unit_binary "${XDG_CONFIG_HOME:-${HOME:-}/.config}/systemd/user/nico.service" || true)
$(command -v nico 2>/dev/null || true)
$(command -v nico-agents 2>/dev/null || true)
${HOME:-}/.local/bin/nico
${HOME:-}/.local/bin/nico-agents
$SYSTEM_BIN_DIR/nico
$SYSTEM_BIN_DIR/nico-agents"
    old_ifs="$IFS"
    IFS='
'
    for candidate in $candidates; do
        IFS="$old_ifs"
        [ -n "$candidate" ] || continue
        case "$candidate" in /*) ;; *) continue ;; esac
        found="$(real_path "$candidate")"
        is_nico "$found" || continue
        if [ -z "$EXISTING_BIN" ]; then
            EXISTING_BIN="$found"
        elif [ "$found" != "$EXISTING_BIN" ]; then
            case "
$OTHER_COPIES
" in
                *"
$found
"*) ;;
                *) OTHER_COPIES="$OTHER_COPIES
$found" ;;
            esac
        fi
        IFS='
'
    done
    IFS="$old_ifs"
}

if [ -n "$INSTALL_DIR" ]; then
    DIR_REASON="requested"
else
    find_existing
    if [ -n "$EXISTING_BIN" ]; then
        INSTALL_DIR="$(dirname "$EXISTING_BIN")"
        DIR_REASON="existing installation"
    elif [ "$(id -u)" = 0 ]; then
        INSTALL_DIR="$SYSTEM_BIN_DIR"
        DIR_REASON="default for root"
    else
        [ -n "${HOME:-}" ] || die "HOME is not set; use --dir to choose an install directory"
        INSTALL_DIR="$HOME/.local/bin"
        DIR_REASON="default"
    fi
fi
step "Install directory: $INSTALL_DIR $(dim "($DIR_REASON)")"

for tool in curl tar; do
    command -v "$tool" >/dev/null 2>&1 || die "$tool is required but was not found"
done
CHECKSUM_TOOL=""
if command -v sha256sum >/dev/null 2>&1; then
    CHECKSUM_TOOL="sha256sum"
elif command -v shasum >/dev/null 2>&1; then
    CHECKSUM_TOOL="shasum"
else
    die "sha256sum or shasum is required to verify the download"
fi

# --- platform --------------------------------------------------------------

OS="$(uname -s 2>/dev/null || echo unknown)"
ARCH="$(uname -m 2>/dev/null || echo unknown)"
case "$OS" in
    Linux) OS_NAME="Linux" ;;
    Darwin) OS_NAME="macOS" ;;
    *) die "unsupported operating system: $OS (Nico supports Linux and macOS)" ;;
esac
case "$ARCH" in
    x86_64 | amd64) ARCH_NAME="x86_64" ;;
    aarch64 | arm64) ARCH_NAME="aarch64" ;;
    *) die "unsupported CPU architecture: $ARCH (Nico supports x86_64 and aarch64)" ;;
esac
case "$OS_NAME/$ARCH_NAME" in
    Linux/x86_64) TARGET="x86_64-unknown-linux-musl" ;;
    Linux/aarch64) TARGET="aarch64-unknown-linux-musl" ;;
    macOS/x86_64) TARGET="x86_64-apple-darwin" ;;
    macOS/aarch64) TARGET="aarch64-apple-darwin" ;;
esac
step "Platform: $OS_NAME $ARCH_NAME"

# --- release ---------------------------------------------------------------

api_get() {
    # fetch <url>
    curl -fsSL --max-time 60 -H "user-agent: nico-installer" "$1"
}

resolve_version() {
    if [ -n "$VERSION" ]; then
        case "$VERSION" in
            v*) printf '%s' "$VERSION" ;;
            *) printf 'v%s' "$VERSION" ;;
        esac
        return 0
    fi
    body="$(api_get "${API_BASE}/releases/latest" 2>/dev/null)" || return 1
    # Only the tag name is needed; avoid depending on a JSON parser.
    tag="$(printf '%s' "$body" |
        grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' |
        head -n 1 |
        sed -e 's/.*"\([^"]*\)"$/\1/')"
    case "$tag" in
        v[0-9]*) printf '%s' "$tag" ;;
        *) return 1 ;;
    esac
}

if ! VERSION="$(resolve_version)"; then
    die "cannot determine the latest release from ${API_BASE} (network, proxy or rate limit?). Pass --version v0.4.1 to choose one."
fi
case "$VERSION" in
    *-*)
        warn "$VERSION looks like a pre-release. It is installed only because you named it."
        ;;
esac
step "Release: $VERSION"

# --- download --------------------------------------------------------------

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t nico)" || die "cannot create a temporary directory"
SERVICE_WAS_RUNNING=0
LEGACY_WAS_RUNNING=0
LEGACY_WAS_ENABLED=0
SERVICE_RESTARTED=0
INSTALL_SUCCEEDED=0

# Whatever happens after the old service was stopped, put it back. A failed
# install, a failed checksum or Ctrl-C must not leave the operator with a
# working installation that is silently not running. A running legacy unit is
# started again only when the current scope cannot be started, so two Nico
# instances never run at once.
restore_service() {
    # A failed update must leave the enabled state as it was, even when no
    # service was running at the time.
    if [ "$INSTALL_SUCCEEDED" = "0" ] && [ "$SERVICE_RESTARTED" = "0" ] &&
        [ "$LEGACY_WAS_ENABLED" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
        [ "$SERVICE_WAS_RUNNING" = "0" ] && [ "$LEGACY_WAS_RUNNING" = "0" ] &&
        ! systemctl is-enabled --quiet nico.service >/dev/null 2>&1; then
        systemctl --user enable nico.service >/dev/null 2>&1 ||
            warn "the legacy user service could not be re-enabled"
    fi
    [ "$SERVICE_RESTARTED" = "0" ] || return 0
    if [ "$SERVICE_WAS_RUNNING" = "1" ] || [ "$LEGACY_WAS_RUNNING" = "1" ]; then
        if systemctl_nico start nico.service 2>/dev/null; then
            say "$(mark) Previous service started again"
        elif [ "$LEGACY_WAS_RUNNING" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
            { [ "$LEGACY_WAS_ENABLED" = "0" ] ||
                systemctl is-enabled --quiet nico.service >/dev/null 2>&1 ||
                systemctl --user enable nico.service 2>/dev/null; } &&
            systemctl --user start nico.service 2>/dev/null; then
            warn "the system service did not start; the previous user service is running again"
        else
            warn "the service could not be restarted; run \`nico status\` and \`nico logs\`"
        fi
    fi
}

cleanup() {
    restore_service
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT HUP INT TERM

ASSET="${BINARY_NAME}-agents-${TARGET}.tar.gz"
ASSET_URL="${DOWNLOAD_BASE}/${VERSION}/${ASSET}"
SUM_URL="${DOWNLOAD_BASE}/${VERSION}/SHA256SUMS"

if ! curl -fsSL --max-time 300 -o "$TMP_DIR/$ASSET" "$ASSET_URL"; then
    die "download failed: $ASSET_URL (no release asset for $TARGET in $VERSION?)"
fi
step "Downloaded $(dim "$ASSET")"

if ! curl -fsSL --max-time 60 -o "$TMP_DIR/SHA256SUMS" "$SUM_URL"; then
    die "download failed: $SUM_URL (the release is missing its checksum file)"
fi

# --- verify ----------------------------------------------------------------

EXPECTED="$(grep -E "[[:space:]]\*?(\./)?${ASSET}\$" "$TMP_DIR/SHA256SUMS" | head -n 1 | awk '{print $1}')"
[ -n "$EXPECTED" ] || die "SHA256SUMS does not list $ASSET"
if [ "$CHECKSUM_TOOL" = "sha256sum" ]; then
    ACTUAL="$(sha256sum "$TMP_DIR/$ASSET" | awk '{print $1}')"
else
    ACTUAL="$(shasum -a 256 "$TMP_DIR/$ASSET" | awk '{print $1}')"
fi
[ "$ACTUAL" = "$EXPECTED" ] || die "checksum mismatch for $ASSET (expected $EXPECTED, got $ACTUAL); nothing was installed"
step "Checksum verified"

# --- unpack safely ---------------------------------------------------------

# Names are checked for traversal and for belonging to the expected set, and
# entry *types* are checked as well: a symlink or a device node named `nico`
# would otherwise pass a name-only filter and be followed by `cp`. The listing is
# read from a file rather than a pipe so that a failure aborts this shell and
# not just a subshell.
tar -tvzf "$TMP_DIR/$ASSET" >"$TMP_DIR/members" || die "the downloaded archive is not readable"
while IFS= read -r entry; do
    [ -n "$entry" ] || continue
    case "$entry" in
        -*) ;;
        d*) ;;
        *) die "the archive contains an unexpected entry type: $entry" ;;
    esac
    member="$(printf '%s' "$entry" | awk '{print $NF}')"
    case "$member" in
        ./*) member="${member#./}" ;;
    esac
    case "$member" in
        /* | ../* | */../* | */..) die "the archive contains an unsafe path: $member" ;;
        "$BINARY_NAME" | "$BINARY_NAME"/* | README* | QUICKSTART* | LICENSE* | SHA256SUMS) ;;
        *) die "the archive contains an unexpected entry: $member" ;;
    esac
done <"$TMP_DIR/members"

mkdir -p "$TMP_DIR/unpacked"
if ! tar -xzf "$TMP_DIR/$ASSET" -C "$TMP_DIR/unpacked"; then
    die "cannot unpack $ASSET"
fi
[ -f "$TMP_DIR/unpacked/$BINARY_NAME" ] && [ ! -L "$TMP_DIR/unpacked/$BINARY_NAME" ] ||
    die "the archive does not contain a regular file named `$BINARY_NAME`"
chmod 755 "$TMP_DIR/unpacked/$BINARY_NAME"
step "Unpacked"

# --- install ---------------------------------------------------------------

# Compare with what is installed, so the operator knows what is happening.
PREVIOUS=""
if [ -x "$INSTALL_DIR/$BINARY_NAME" ]; then
    PREVIOUS="$("$INSTALL_DIR/$BINARY_NAME" --version 2>/dev/null | awk '{print $2}' || true)"
fi

mkdir -p "$INSTALL_DIR" || die "cannot create $INSTALL_DIR"
[ -w "$INSTALL_DIR" ] || die "$INSTALL_DIR is not writable (use --dir with a directory you own)"

# Same directory, same filesystem: the rename is atomic, so an interrupted
# install leaves either the old or the new binary, never a half-written one.
TEMP_BIN="$INSTALL_DIR/.$BINARY_NAME.new.$$"
if ! cp "$TMP_DIR/unpacked/$BINARY_NAME" "$TEMP_BIN"; then
    rm -f "$TEMP_BIN"
    die "cannot write to $INSTALL_DIR"
fi
chmod 755 "$TEMP_BIN"

# Prove the candidate runs *before* replacing anything, exactly like `nico
# update` does, and require it to report the version that was asked for. Doing
# this before stopping the service keeps the outage limited to the swap itself.
NEW_VERSION="$("$TEMP_BIN" --version 2>/dev/null | awk '{print $2}' || true)"
if [ -z "$NEW_VERSION" ]; then
    rm -f "$TEMP_BIN"
    die "the downloaded binary does not run; nothing was installed"
fi
if [ "$NEW_VERSION" != "${VERSION#v}" ]; then
    rm -f "$TEMP_BIN"
    die "the downloaded binary reports $NEW_VERSION but the release is ${VERSION#v}; nothing was installed"
fi

# A running service must be stopped through systemd, not replaced underneath.
# When an interrupted migration left both units behind, both are stopped so the
# new binary is never written while any Nico process still maps it.
SERVICE_WAS_RUNNING=0
LEGACY_WAS_RUNNING=0
if command -v systemctl >/dev/null 2>&1 &&
    systemctl_nico is-active --quiet nico.service >/dev/null 2>&1; then
    SERVICE_WAS_RUNNING=1
    say "$(mark) Stopping the running service"
    if ! systemctl_nico stop nico.service; then
        SERVICE_WAS_RUNNING=0
        rm -f "$TEMP_BIN"
        die "cannot stop nico.service; stop it yourself or use \`nico update\`"
    fi
fi
if [ "$LEGACY_IS_OURS" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ]; then
    if systemctl --user is-active --quiet nico.service >/dev/null 2>&1; then
        LEGACY_WAS_RUNNING=1
        say "$(mark) Stopping the legacy user service"
        if ! systemctl --user stop nico.service; then
            LEGACY_WAS_RUNNING=0
            rm -f "$TEMP_BIN"
            die "cannot stop the legacy user service; stop it with \`systemctl --user stop nico.service\`"
        fi
    fi
    # A migration was interrupted. Keep the old unit from starting at the next
    # boot while the system unit owns the deployment; a fallback re-enables it.
    if systemctl --user is-enabled --quiet nico.service >/dev/null 2>&1; then
        LEGACY_WAS_ENABLED=1
        systemctl --user disable nico.service >/dev/null 2>&1 ||
            warn "could not disable the legacy user service; it may start at boot"
    fi
fi

# Keep the previous binary, so an upgrade can be undone with a single mv.
if [ -n "$PREVIOUS" ]; then
    cp -p "$INSTALL_DIR/$BINARY_NAME" "$INSTALL_DIR/$BINARY_NAME.prev" ||
        warn "could not keep a copy of the previous binary"
fi

mv -f "$TEMP_BIN" "$INSTALL_DIR/$BINARY_NAME" || {
    rm -f "$TEMP_BIN"
    die "cannot install the binary into $INSTALL_DIR"
}

# One binary, one compatibility link: existing `nico-agents` deployments keep
# working. A same-named file that is neither a link nor a Nico is left alone.
COMPAT_PATH="$INSTALL_DIR/$COMPAT_NAME"
if [ ! -e "$COMPAT_PATH" ] && [ ! -L "$COMPAT_PATH" ]; then
    ln -s "$BINARY_NAME" "$COMPAT_PATH" 2>/dev/null ||
        warn "could not create the $COMPAT_NAME compatibility link (existing commands keep working as $BINARY_NAME)"
elif [ -L "$COMPAT_PATH" ] || is_nico "$COMPAT_PATH"; then
    rm -f "$COMPAT_PATH"
    ln -s "$BINARY_NAME" "$COMPAT_PATH" 2>/dev/null ||
        warn "could not refresh the $COMPAT_NAME compatibility link (existing commands keep working as $BINARY_NAME)"
else
    warn "$COMPAT_PATH is not Nico; left untouched"
fi

NEW_VERSION="$("$INSTALL_DIR/$BINARY_NAME" --version 2>/dev/null | awk '{print $2}' || true)"
if [ -z "$NEW_VERSION" ]; then
    # Undo the swap: the operator must never be left with a binary that cannot run.
    if [ -n "$PREVIOUS" ] && [ -f "$INSTALL_DIR/$BINARY_NAME.prev" ] &&
        cp -p "$INSTALL_DIR/$BINARY_NAME.prev" "$INSTALL_DIR/.$BINARY_NAME.rollback.$$" &&
        mv -f "$INSTALL_DIR/.$BINARY_NAME.rollback.$$" "$INSTALL_DIR/$BINARY_NAME"; then
        die "the installed binary does not run; the previous version $PREVIOUS was restored"
    fi
    rm -f "$INSTALL_DIR/.$BINARY_NAME.rollback.$$"
    [ -n "$PREVIOUS" ] || rm -f "$INSTALL_DIR/$BINARY_NAME"
    die "the installed binary does not run; it was removed"
fi
if [ -n "$PREVIOUS" ] && [ "$PREVIOUS" != "$NEW_VERSION" ]; then
    step "Upgraded $PREVIOUS → $NEW_VERSION in $(dim "$INSTALL_DIR/$BINARY_NAME")"
elif [ -n "$PREVIOUS" ]; then
    step "Reinstalled $NEW_VERSION in $(dim "$INSTALL_DIR/$BINARY_NAME")"
else
    step "Installed $NEW_VERSION to $(dim "$INSTALL_DIR/$BINARY_NAME")"
fi

if [ "$SERVICE_WAS_RUNNING" = "1" ] || [ "$LEGACY_WAS_RUNNING" = "1" ]; then
    if systemctl_nico start nico.service 2>/dev/null; then
        SERVICE_RESTARTED=1
        step "Service restarted"
    elif [ "$LEGACY_WAS_RUNNING" = "1" ] && [ "$SYSTEMCTL_SCOPE" = "" ] &&
        { [ "$LEGACY_WAS_ENABLED" = "0" ] ||
            systemctl is-enabled --quiet nico.service >/dev/null 2>&1 ||
            systemctl --user enable nico.service 2>/dev/null; } &&
        systemctl --user start nico.service 2>/dev/null; then
        LEGACY_WAS_RUNNING=0
        SERVICE_RESTARTED=1
        warn "the system service did not start; the previous user service is running again"
    else
        warn "the service did not restart; run \`nico logs\` or \`nico status\`"
    fi
fi

INSTALL_SUCCEEDED=1

# --- PATH ------------------------------------------------------------------

INSTALLED_BIN="$INSTALL_DIR/$BINARY_NAME"
INSTALLED_REAL="$(real_path "$INSTALLED_BIN")"
LINKED_AT=""

resolves_to_installed() {
    found="$(command -v "$BINARY_NAME" 2>/dev/null || true)"
    [ -n "$found" ] && [ "$(real_path "$found")" = "$INSTALLED_REAL" ]
}

# Root login shells (Debian over SSH) may not have the install directory on PATH.
# A symlink in the system bin directory gives `nico` a place to be found without
# moving the binary, so the service's ExecStart path stays as it is. Nothing
# already there is overwritten.
link_entry() {
    # link_entry <name> -> prints nothing; returns 0 when the name now resolves to us
    entry="$SYSTEM_BIN_DIR/$1"
    if [ -L "$entry" ] && [ "$(real_path "$entry")" = "$(real_path "$INSTALL_DIR/$1")" ]; then
        return 0
    fi
    if [ -e "$entry" ] || [ -L "$entry" ]; then
        warn "$entry already exists and is not this installation; left untouched"
        return 1
    fi
    ln -s "$INSTALL_DIR/$1" "$entry" 2>/dev/null
}

if [ "$(id -u)" = 0 ] && [ "$INSTALL_DIR" != "$SYSTEM_BIN_DIR" ] && ! resolves_to_installed &&
    [ -d "$SYSTEM_BIN_DIR" ] && [ -w "$SYSTEM_BIN_DIR" ]; then
    if link_entry "$BINARY_NAME"; then
        step "Command entry: $(dim "$SYSTEM_BIN_DIR/$BINARY_NAME → $INSTALLED_BIN")"
        if [ -e "$INSTALL_DIR/$COMPAT_NAME" ] || [ -L "$INSTALL_DIR/$COMPAT_NAME" ]; then
            link_entry "$COMPAT_NAME" || true
        fi
    fi
fi

for other in $(printf '%s' "$OTHER_COPIES" | tr '\n' ' '); do
    [ "$other" = "$INSTALLED_REAL" ] || warn "another Nico copy exists at $other; it was not touched"
done

NICO_READY=0
if resolves_to_installed; then
    NICO_READY=1
else
    found="$(command -v "$BINARY_NAME" 2>/dev/null || true)"
    if [ -n "$found" ]; then
        warn "\`$BINARY_NAME\` currently runs $found, not the copy just installed"
        say "    Run the new one with: $(dim "$INSTALLED_BIN")"
    else
        warn "\`$BINARY_NAME\` is not on your PATH yet ($INSTALL_DIR is missing from it)"
    fi
    case "${SHELL:-}" in
        */zsh) PROFILE="~/.zshrc" ;;
        */bash) PROFILE="~/.bashrc" ;;
        *) PROFILE="~/.profile" ;;
    esac
    say "    This script cannot change your current shell. Run, in that shell:"
    say "      $(dim "export PATH=\"$INSTALL_DIR:\$PATH\"")"
    say "    To make it permanent (nothing was written for you):"
    say "      $(dim "echo 'export PATH=\"$INSTALL_DIR:\$PATH\"' >> $PROFILE")"
fi

# --- setup -----------------------------------------------------------------

say ""
if [ "$NICO_READY" = "1" ]; then
    RUN_CMD="$BINARY_NAME"
else
    RUN_CMD="$INSTALLED_BIN"
fi

summary() {
    say "  Nico Agents v$NEW_VERSION installed successfully."
    say ""
    say "    Binary:    $INSTALLED_BIN"
    say ""
    say "  Get started:"
    say "    $(purple "$RUN_CMD setup")"
    say "    $RUN_CMD doctor"
    say "    $RUN_CMD update"
}

if [ "$DO_SETUP" = "0" ]; then
    summary
    exit 0
fi

if [ ! -t 1 ] || [ ! -r /dev/tty ]; then
    say "  $(dim 'No terminal, so setup was skipped.')"
    summary
    exit 0
fi

say "  Let's get to know each other."
say ""
# stdin is redirected to the terminal on purpose: when this script came from a
# pipe, the remaining bytes on stdin must never become setup's answers.
exec "$INSTALLED_BIN" setup </dev/tty
