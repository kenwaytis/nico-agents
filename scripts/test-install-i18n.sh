#!/bin/sh
# Exercises installer i18n behavior: interactive /dev/tty language selection,
# curl|sh pipe safety, --lang / --lang= / NICO_LANG, --no-setup persistence,
# upgrade config preservation, and compatibility with older binaries without --lang.
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${NICO_TEST_BIN:-$ROOT/target/release/nico-agents}"
[ -x "$BIN" ] || BIN="$ROOT/target/release/nico-agents.exe"
if [ ! -x "$BIN" ]; then
    echo "build the binary first: cargo build --release" >&2
    exit 1
fi

case "$(uname -s)" in
    Linux) OS="unknown-linux-musl" ;;
    Darwin) OS="apple-darwin" ;;
    *) echo "unsupported test OS" >&2; exit 1 ;;
esac
case "$(uname -m)" in
    x86_64 | amd64) ARCH="x86_64" ;;
    aarch64 | arm64) ARCH="aarch64" ;;
    *) echo "unsupported test arch" >&2; exit 1 ;;
esac
TARGET="${ARCH}-${OS}"
RELVER="$("$BIN" --version | awk '{print $2}')"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT HUP INT TERM
PASS=0
FAIL=0

ok() { PASS=$((PASS + 1)); echo "  ok   $*"; }
bad() { FAIL=$((FAIL + 1)); echo "  FAIL $*"; }

# Build a fake local release tarball using the real compiled binary.
RELDIR="$WORK/releases"
STAGE="$WORK/stage"
mkdir -p "$RELDIR/v$RELVER" "$STAGE"
cp "$BIN" "$STAGE/nico"
chmod 755 "$STAGE/nico"
(cd "$STAGE" && tar -czf "$RELDIR/v$RELVER/nico-agents-$TARGET.tar.gz" nico)
(cd "$RELDIR/v$RELVER" && sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null || shasum -a 256 -- *.tar.gz >SHA256SUMS)
printf '{"tag_name":"v%s"}\n' "$RELVER" >"$WORK/latest.json"

file_url() { printf 'file://%s' "$1"; }

run_iso() {
    home_dir="$1"
    shift
    mkdir -p "$home_dir" "$WORK/sys-bin" "$WORK/sys-unit"
    env -i \
        PATH="$WORK/clean-path:/usr/bin:/bin" \
        HOME="$home_dir" \
        XDG_CONFIG_HOME="$home_dir/.config" \
        XDG_DATA_HOME="$home_dir/.local/share" \
        XDG_STATE_HOME="$home_dir/.local/state" \
        NICO_RELEASE_API="$(file_url "$WORK/latest.json")" \
        NICO_RELEASE_DOWNLOAD="$(file_url "$RELDIR")" \
        NICO_SYSTEM_BIN_DIR="$WORK/sys-bin" \
        NICO_SYSTEM_UNIT_DIR="$WORK/sys-unit" \
        NICO_VERSION="v$RELVER" \
        "$@"
}

mkdir -p "$WORK/clean-path"
for tool in uname mkdir rm mv cp ln chmod touch awk sed tr wc head cat tar gzip sha256sum shasum curl mktemp id ps grep python3 bash sh; do
    tpath="$(command -v "$tool" 2>/dev/null || true)"
    [ -n "$tpath" ] && [ ! -e "$WORK/clean-path/$tool" ] && ln -s "$tpath" "$WORK/clean-path/$tool"
done

echo "install.sh i18n"

# 1. --lang <code>, --lang=<code>, and NICO_LANG help & --no-setup persistence rules
OUT_CN="$(sh "$ROOT/install.sh" --lang zh-CN --help)"
case "$OUT_CN" in
    *"用法：install.sh"*) ok "--lang zh-CN translates installer help" ;;
    *) bad "--lang zh-CN help unexpected: $OUT_CN" ;;
esac

OUT_JA="$(NICO_LANG=ja sh "$ROOT/install.sh" --help)"
case "$OUT_JA" in
    *"使い方: install.sh"*) ok "NICO_LANG=ja translates installer help" ;;
    *) bad "NICO_LANG=ja help unexpected: $OUT_JA" ;;
esac

# 2. --lang=zh-TW --no-setup persists zh-TW into config.toml without running setup
H2="$WORK/h2"
OUT2="$(run_iso "$H2" sh "$ROOT/install.sh" --lang=zh-TW --no-setup --dir "$H2/bin" 2>&1)" && ST2=0 || ST2=$?
case "$OUT2" in
    *"校驗碼已驗證"*) ok "--lang=zh-TW translates installer progress" ;;
    *) bad "--lang=zh-TW progress unexpected (status=$ST2): $OUT2" ;;
esac
if [ -f "$H2/.config/nico-agents/config.toml" ] && grep -q 'language = "zh-TW"' "$H2/.config/nico-agents/config.toml"; then
    ok "--lang=zh-TW --no-setup persisted language via Rust CLI"
else
    bad "--lang=zh-TW --no-setup did not persist language"
fi

# 3. NICO_LANG=ja --no-setup translates output WITHOUT persisting language to config.toml
H3="$WORK/h3"
OUT3="$(run_iso "$H3" env NICO_LANG=ja sh "$ROOT/install.sh" --no-setup --dir "$H3/bin" 2>&1)" && ST3=0 || ST3=$?
case "$OUT3" in
    *"チェックサム"*) ok "NICO_LANG=ja translates installer progress" ;;
    *) bad "NICO_LANG=ja progress unexpected (status=$ST3): $OUT3" ;;
esac
if [ ! -e "$H3/.config/nico-agents/config.toml" ]; then
    ok "NICO_LANG with --no-setup stays process-local"
else
    bad "NICO_LANG with --no-setup unexpectedly wrote config.toml"
fi

# 4. Upgrade with existing config.toml language reuses that language automatically
H4="$WORK/h4"
mkdir -p "$H4/.config/nico-agents" "$H4/bin"
printf '# keep comment\nlanguage = "zh-CN"\n' >"$H4/.config/nico-agents/config.toml"
OUT4="$(run_iso "$H4" sh "$ROOT/install.sh" --no-setup --dir "$H4/bin" 2>&1)" && ST4=0 || ST4=$?
case "$OUT4" in
    *"校验和已验证"*) ok "upgrade detects existing config.toml language (zh-CN)" ;;
    *) bad "upgrade did not reuse config.toml language (status=$ST4): $OUT4" ;;
esac
grep -q 'language = "zh-CN"' "$H4/.config/nico-agents/config.toml" && grep -q '# keep comment' "$H4/.config/nico-agents/config.toml" &&
    ok "upgrade preserves config.toml language and comments" || bad "config.toml mutated on upgrade"

# 5. Compatibility with an older binary that rejects --lang (fake v0.4.1)
OLDBIN="$WORK/old-release"
mkdir -p "$OLDBIN/v0.4.1" "$WORK/old-stage"
cat >"$WORK/old-stage/nico" <<'EOF'
#!/bin/sh
case "$1" in
    --version) echo "nico 0.4.1"; exit 0 ;;
    --lang) echo "error: unknown option --lang" >&2; exit 2 ;;
    setup) echo "OLD_SETUP_STARTED:$*"; exit 0 ;;
    *) exit 2 ;;
esac
EOF
chmod 755 "$WORK/old-stage/nico"
(cd "$WORK/old-stage" && tar -czf "$OLDBIN/v0.4.1/nico-agents-$TARGET.tar.gz" nico)
(cd "$OLDBIN/v0.4.1" && sha256sum -- *.tar.gz >SHA256SUMS 2>/dev/null || shasum -a 256 -- *.tar.gz >SHA256SUMS)
H5="$WORK/h5"
mkdir -p "$H5" "$WORK/sys-bin" "$WORK/sys-unit"
OUT5="$(env -i \
    PATH="$WORK/clean-path:/usr/bin:/bin" \
    HOME="$H5" \
    XDG_CONFIG_HOME="$H5/.config" \
    XDG_DATA_HOME="$H5/.local/share" \
    XDG_STATE_HOME="$H5/.local/state" \
    NICO_RELEASE_DOWNLOAD="$(file_url "$OLDBIN")" \
    NICO_SYSTEM_BIN_DIR="$WORK/sys-bin" \
    NICO_SYSTEM_UNIT_DIR="$WORK/sys-unit" \
    NICO_VERSION="v0.4.1" \
    sh "$ROOT/install.sh" --lang zh-CN --no-setup --dir "$H5/bin" 2>&1)" && ST5=0 || ST5=$?
[ "$ST5" = "0" ] && ok "installing legacy v0.4.1 binary with --lang succeeds" || bad "legacy v0.4.1 failed: $OUT5"
case "$OUT5" in
    *"0.4.1"*) ok "warns cleanly when legacy binary lacks --lang" ;;
    *) bad "legacy warning missing: $OUT5" ;;
esac

# 6. Fresh interactive curl|sh under real controlling PTY:
#    - language prompt is the VERY FIRST thing before platform detection / checksum / setup
#    - reads from /dev/tty, never consumes piped script stdin
H6="$WORK/h6"
mkdir -p "$H6" "$WORK/sys-bin" "$WORK/sys-unit"
PTY_OUT="$(python3 - "$ROOT/install.sh" "$H6" "$WORK" "$RELDIR" "$RELVER" <<'PY'
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
import os, pty, select, subprocess, sys, threading, time

install_sh, home, work, reldir, relver = sys.argv[1:6]
master, slave = pty.openpty()
r_pipe, w_pipe = os.pipe()
script_bytes = open(install_sh, "rb").read()

class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_):
        pass

server = ThreadingHTTPServer(("127.0.0.1", 0), partial(QuietHandler, directory=reldir))
threading.Thread(target=server.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{server.server_port}"

env = {
    "PATH": f"{work}/clean-path:/usr/bin:/bin",
    "HOME": home,
    "XDG_CONFIG_HOME": f"{home}/.config",
    "XDG_DATA_HOME": f"{home}/.local/share",
    "XDG_STATE_HOME": f"{home}/.local/state",
    "NICO_RELEASE_API": f"file://{work}/latest.json",
    "NICO_RELEASE_DOWNLOAD": base,
    "NICO_SYSTEM_BIN_DIR": f"{work}/sys-bin",
    "NICO_SYSTEM_UNIT_DIR": f"{work}/sys-unit",
    "NICO_VERSION": f"v{relver}",
    "TERM": "xterm-256color",
    "NO_COLOR": "1",
}

def child_setup():
    os.setsid()
    # Attach controlling terminal = slave
    import fcntl, termios
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

p = subprocess.Popen(
    ["sh"],
    stdin=r_pipe,
    stdout=slave,
    stderr=slave,
    env=env,
    preexec_fn=child_setup,
    close_fds=True,
)
os.close(r_pipe)
os.close(slave)

# Feed install.sh plus sentinel echo via piped stdin (simulating curl | sh).
# The whole script is larger than a pipe buffer, and `sh` stops reading script
# stdin while it waits at the language prompt on /dev/tty, so a blocking write
# here would deadlock. A writer thread lets the PTY loop run concurrently.
def feed_stdin(fd, data):
    try:
        os.write(fd, data)
    except OSError:
        pass
    finally:
        try:
            os.close(fd)
        except OSError:
            pass

threading.Thread(
    target=feed_stdin,
    args=(w_pipe, script_bytes + b"\necho PIPED_SENTINEL_INTACT\n"),
    daemon=True,
).start()

out = bytearray()
chose_lang = False
sent_sigint = False
saved_source = False
deadline = time.time() + 15.0
while time.time() < deadline:
    r, _, _ = select.select([master], [], [], 0.1)
    if master in r:
        try:
            chunk = os.read(master, 4096)
        except OSError:
            break
        if not chunk:
            break
        out.extend(chunk)
        text = out.decode("utf-8", "replace")
        if not chose_lang and "Choose your language" in text and "Select [1]:" in text:
            # Verify platform/checksum lines have NOT appeared yet!
            if "Platform:" in text or "Checksum" in text or "运行平台" in text:
                print("ERROR: platform/download ran before language prompt", file=sys.stderr)
                p.kill()
                sys.exit(2)
            # Pick 2 = 简体中文 via controlling /dev/tty
            os.write(master, b"2\n")
            chose_lang = True
        elif chose_lang and not saved_source and "保存这些发布源供以后更新使用" in text:
            os.write(master, b"y\n")
            saved_source = True
        elif chose_lang and not sent_sigint and "希望 Nico 把家安在哪里" in text:
            # Language propagated to `nico setup` without re-asking language!
            # Interrupt setup cleanly.
            os.write(master, b"\x03")
            sent_sigint = True
    if p.poll() is not None and chose_lang:
        # Drain residual bytes briefly
        time.sleep(0.1)
        while select.select([master], [], [], 0.05)[0]:
            try:
                c = os.read(master, 4096)
                if not c:
                    break
                out.extend(c)
            except OSError:
                break
        break

os.close(master)
if p.poll() is None:
    p.kill()
    p.wait()
text = out.decode("utf-8", "replace")
sys.stdout.write(text)
if not chose_lang or not saved_source or "校验和已验证" not in text or "欢迎使用 NICO" not in text:
    sys.exit(1)
# Check what the installed updater sees with the installer-only environment gone.
env.pop("NICO_RELEASE_API")
env.pop("NICO_RELEASE_DOWNLOAD")
candidate = f"{home}/.local/bin/nico"
if not os.path.isfile(candidate):
    candidate = f"{work}/sys-bin/nico"
assert subprocess.check_output([candidate, "config", "get", "update.download_url"], env=env, text=True).strip() == base
PY
)" && PTY_ST=0 || PTY_ST=$?

if [ "$PTY_ST" = "0" ]; then
    ok "curl|sh PTY test: language selection is first, reads /dev/tty, saves the chosen mirror and propagates zh-CN to setup"
else
    bad "curl|sh PTY test failed (status=$PTY_ST): $PTY_OUT"
fi

case "$PTY_OUT" in
    *"校验和已验证"*"欢迎使用 NICO"*"希望 Nico 把家安在哪里"*)
        # Also verify setup did NOT re-ask "Choose your language" once installer picked zh-CN
        lang_count="$(printf '%s' "$PTY_OUT" | grep -c 'Choose your language' || true)"
        if [ "$lang_count" = "1" ]; then
            ok "setup reused installer language without asking twice"
        else
            bad "expected 1 language prompt total, saw $lang_count"
        fi
        ;;
    *)
        bad "expected zh-CN flow from installer through setup workspace question"
        ;;
esac

echo ""
echo "  $PASS passed, $FAIL failed"
[ "$FAIL" = "0" ]
