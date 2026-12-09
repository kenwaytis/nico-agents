#!/bin/sh
# Real-systemd acceptance for the deployment layer.
#
# Run this on a disposable Debian 12/13 machine or container that boots systemd
# (not on a development host: it installs a system service, creates a test user
# and changes boot state).
#
#   NICO_ACCEPTANCE=1 sh scripts/acceptance-systemd.sh /path/to/artifact
#   NICO_ACCEPTANCE=1 sh scripts/acceptance-systemd.sh --after-boot
#
# The artifact directory must contain the release layout:
#   <artifact>/<tag>/nico-agents-<target>.tar.gz
#   <artifact>/<tag>/SHA256SUMS
#
# NICO_ACCEPTANCE=1 is a deliberate guard: every command here mirrors what a
# real deployment does, including `systemctl enable` and user creation.
set -eu

REPO=${NICO_REPO_DIR:-/src}
TAG=${NICO_TEST_TAG:-v0.4.3}
BINARY=/usr/local/bin/nico
KEY="acceptance-key"
PASS=0
FAIL=0

ok() { PASS=$((PASS + 1)); echo "  ok   $*"; }
bad() { FAIL=$((FAIL + 1)); echo "  FAIL $*"; }
die() { echo "  fatal: $*" >&2; exit 1; }
check() {
    description=$1
    shift
    if "$@" >/dev/null 2>&1; then ok "$description"; else bad "$description"; fi
}
expect() {
    description=$1
    shift
    if "$@" >/dev/null 2>&1; then ok "$description"; else bad "$description"; fi
}
assert_contains() {
    description=$1
    haystack=$2
    needle=$3
    case "$haystack" in
        *"$needle"*) ok "$description" ;;
        *) bad "$description" ;;
    esac
}

[ "${NICO_ACCEPTANCE:-0}" = "1" ] ||
    die "set NICO_ACCEPTANCE=1 to acknowledge this changes the real system"
[ "$(id -u)" = "0" ] || die "run as root"

if [ "${1:-}" = "--after-boot" ]; then
    echo "after boot"
    [ -d /run/systemd/system ] || die "systemd is not running"
    expect "system service started at boot" systemctl is-active --quiet nico.service
    expect "system service is enabled" systemctl is-enabled --quiet nico.service
    pid=$(systemctl show -p MainPID --value nico.service)
    [ "$pid" != "0" ] && [ -r "/proc/$pid/status" ] &&
        grep -q '^Uid:[[:space:]]*0' "/proc/$pid/status" &&
        ok "service process $pid runs as root" || bad "service process is not root"
    expect "workspace memory survived the reboot" test -f /root/.local/share/nico-agents/workspace/MEMORY.md
    if [ -e /home/nicotest/.config/systemd/user/nico.service ]; then
        expect "user service is enabled" su -s /bin/sh - nicotest -c \
            "XDG_RUNTIME_DIR=/run/user/$(id -u nicotest) systemctl --user is-enabled --quiet nico.service"
    fi
    echo "$PASS passed, $FAIL failed"
    [ "$FAIL" = "0" ]
    exit
fi

ARTIFACT=${1:?usage: acceptance-systemd.sh <artifact-dir>|--after-boot}
[ -f "$ARTIFACT/$TAG/SHA256SUMS" ] || die "no release artifact in $ARTIFACT/$TAG"
[ -d /run/systemd/system ] || die "systemd is not running"

say() { echo; echo "== $* =="; }

install_as_root() {
    HOME=/root NICO_VERSION="$TAG" NICO_NO_SETUP=1 \
        NICO_RELEASE_DOWNLOAD="file://$ARTIFACT" \
        sh -c "cat '$REPO/install.sh' | bash"
}

configure_as() {
    # configure_as <home> <binary>
    home=$1
    binary=$2
    for setting in "provider deepseek" "model test-model" "timeout_secs 5" \
        "home $home/.local/state/nico" \
        "workspace $home/.local/share/nico-agents/workspace" \
        "sessions $home/.local/share/nico-agents/workspace/sessions"; do
        set -- $setting
        HOME="$home" XDG_CONFIG_HOME="$home/.config" XDG_DATA_HOME="$home/.local/share" \
            XDG_STATE_HOME="$home/.local/state" "$binary" config set "$1" "$2"
    done
    # A local, non-routable iLink endpoint keeps `serve` alive in backoff without
    # any real WeChat account. No external service is contacted successfully.
    mkdir -p "$home/.local/share/nico-agents/credentials"
    chmod 700 "$home/.local/share/nico-agents/credentials"
    cat >"$home/.local/share/nico-agents/credentials/ilink.json" <<EOF
{"baseurl":"http://127.0.0.1:1","bot_token":"$KEY","ilink_user_id":"acceptance-owner"}
EOF
    chmod 600 "$home/.local/share/nico-agents/credentials/ilink.json"
}

write_legacy_unit() {
    config=$1
    mkdir -p /root/.config/systemd/user
    cat >/root/.config/systemd/user/nico.service <<EOF
# Managed by Nico Agents — do not edit; \`nico service install\` recreates this file.
[Unit]
Description=Nico Agents — Personal AI Companion
[Service]
Type=simple
ExecStart=/tmp/legacy-nico-bin/nico serve
WorkingDirectory=/root
Environment=NICO_CONFIG="$config"
Restart=on-failure
RestartSec=5
RestartPreventExitStatus=17
[Install]
WantedBy=default.target
EOF
}

count_receivers() { pgrep -fc '[n]ico serve' || true; }

wait_one_receiver() {
    i=0
    while [ "$i" -lt 50 ]; do
        [ "$(count_receivers)" -eq 1 ] && return 0
        i=$((i + 1))
        sleep 0.2
    done
    return 1
}

# A container has no login session, so start a user manager explicitly. A real
# VPS starts it through logind on login; the service code is identical.
wait_runtime_mount() {
    i=0
    while [ "$i" -lt 25 ] && ! mountpoint -q "$1"; do
        i=$((i + 1))
        sleep 0.2
    done
}

install_user_manager_dropin() {
    # A container has no login session, so D-Bus/systemd do not set
    # XDG_RUNTIME_DIR for user@.service. A real VPS gets it from logind.
    mkdir -p /etc/systemd/system/user@.service.d
    printf '[Service]\nEnvironment=XDG_RUNTIME_DIR=/run/user/%%i\n' \
        >/etc/systemd/system/user@.service.d/10-runtime-dir.conf
    systemctl daemon-reload
}

ensure_root_user_manager() {
    mkdir -p /run/user/0
    chmod 700 /run/user/0
    wait_runtime_mount /run/user/0
    export XDG_RUNTIME_DIR=/run/user/0
    install_user_manager_dropin
    systemctl start user@0.service >/dev/null 2>&1 || true
    i=0
    while [ "$i" -lt 50 ]; do
        systemctl --user show-environment >/dev/null 2>&1 && return 0
        i=$((i + 1))
        sleep 0.2
    done
    die "cannot start the root user manager"
}

ensure_user_manager() {
    uid=$1
    mkdir -p "/run/user/$uid"
    chown "$uid:$uid" "/run/user/$uid"
    chmod 700 "/run/user/$uid"
    wait_runtime_mount "/run/user/$uid"
    install_user_manager_dropin
    systemctl start "user@$uid.service" >/dev/null 2>&1 || true
    i=0
    while [ "$i" -lt 50 ]; do
        su -s /bin/sh - nicotest -c \
            "XDG_RUNTIME_DIR=/run/user/$uid systemctl --user show-environment" >/dev/null 2>&1 && return 0
        i=$((i + 1))
        sleep 0.2
    done
    die "cannot start a user manager for nicotest"
}

say "release artifact"
check "artifact is a gzipped tar" tar -tzf "$ARTIFACT/$TAG"/nico-agents-*.tar.gz

say "root: fresh install through a pipe"
install_as_root >/tmp/install-root.log 2>&1 ||
    { cat /tmp/install-root.log; die "root installation failed"; }
ok "installer accepted root by default"
expect "binary installed in /usr/local/bin for root" test -x "$BINARY"
if command -v ldd >/dev/null 2>&1; then
    ldd "$BINARY" 2>&1 | grep -Eq 'not a dynamic executable|statically linked' &&
        ok "binary has no dynamic-library dependency (musl)" ||
        bad "binary is dynamically linked"
fi
[ "$("$BINARY" --version)" = "nico ${TAG#v}" ] && ok "version reports ${TAG#v}" || bad "wrong version"
[ -d /etc/systemd/system ] && ok "systemd is the deployment target" || bad "no systemd"

configure_as /root "$BINARY"
expect "configuration written to root's HOME" test -f /root/.config/nico-agents/config.toml
[ "$(stat -c %a /root/.local/share/nico-agents/credentials/ilink.json)" = "600" ] &&
    ok "credential file is private (600)" || bad "credential permissions are wrong"
mkdir -p /root/.local/share/nico-agents/workspace/sessions
echo "root memory" >/root/.local/share/nico-agents/workspace/MEMORY.md

say "root: system service lifecycle"
expect "service install succeeds" "$BINARY" service install
expect "unit lives in /etc/systemd/system" test -f /etc/systemd/system/nico.service
grep -q '^WantedBy=multi-user.target' /etc/systemd/system/nico.service &&
    ok "unit targets multi-user.target" || bad "wrong boot target"
grep -q "Environment=HOME=\"/root\"" /etc/systemd/system/nico.service &&
    ok "unit pins HOME" || bad "unit does not pin HOME"
grep -q "Environment=NICO_CONFIG=\"/root/.config/nico-agents/config.toml\"" /etc/systemd/system/nico.service &&
    ok "unit pins NICO_CONFIG" || bad "unit does not pin NICO_CONFIG"
! grep -q "$KEY" /etc/systemd/system/nico.service &&
    ok "no credential is written into the unit" || bad "credential leaked into the unit"

expect "start succeeds" "$BINARY" start
expect "service is active" systemctl is-active --quiet nico.service
expect "service is enabled at boot" systemctl is-enabled --quiet nico.service
pid=$(systemctl show -p MainPID --value nico.service)
grep -q '^Uid:[[:space:]]*0' "/proc/$pid/status" && ok "service process runs as root" ||
    bad "service process is not root"
"$BINARY" status --json >/tmp/status.json 2>/dev/null &&
    grep -Eq "\"pid\": *$pid" /tmp/status.json &&
    ok "CLI status reads the service's own runtime record" ||
    bad "CLI and service do not share runtime state"
"$BINARY" logs --lines 5 >/tmp/logs.txt 2>&1 &&
    grep -q "WeChat polling failed" /tmp/logs.txt &&
    ok "logs come from the live unit" || bad "no service log available"

# A system service must not depend on a user manager, a D-Bus session or linger.
if systemctl is-active --quiet user@0.service; then
    systemctl stop user@0.service || true
fi
expect "service survives without the root user manager" systemctl is-active --quiet nico.service

old_pid=$pid
expect "restart succeeds" "$BINARY" restart
new_pid=$(systemctl show -p MainPID --value nico.service)
[ "$new_pid" != "$old_pid" ] && [ "$new_pid" != "0" ] &&
    ok "restart replaces the process" || bad "restart kept the old process"
expect "stop succeeds" "$BINARY" stop
expect "service is stopped" sh -c '! systemctl is-active --quiet nico.service'
expect "start after stop succeeds" "$BINARY" start
n=$(count_receivers)
wait_one_receiver && ok "one receiver only" || bad "one receiver only ($n: $(pgrep -af '[n]ico serve' || true))"

say "root: repeat installation and update"
old_pid=$(systemctl show -p MainPID --value nico.service)
install_as_root >/tmp/install-root-again.log 2>&1 ||
    { cat /tmp/install-root-again.log; die "repeat installation failed"; }
ok "repeat installation succeeds while the service runs"
wait_one_receiver && ok "one receiver after reinstall" || bad "one receiver after reinstall ($(count_receivers))"
expect "service is still enabled" systemctl is-enabled --quiet nico.service
expect "memory survived reinstall" grep -q "root memory" /root/.local/share/nico-agents/workspace/MEMORY.md
expect "credential survived reinstall" grep -q "$KEY" /root/.local/share/nico-agents/credentials/ilink.json

say "root: uninstall keeps data"
"$BINARY" uninstall --yes >/tmp/uninstall-root.log 2>&1 ||
    { cat /tmp/uninstall-root.log; die "uninstall failed"; }
expect "unit removed" test ! -e /etc/systemd/system/nico.service
expect "service is gone" sh -c '! systemctl is-active --quiet nico.service'
expect "workspace kept" grep -q "root memory" /root/.local/share/nico-agents/workspace/MEMORY.md
expect "credentials kept" test -f /root/.local/share/nico-agents/credentials/ilink.json
expect "binary removed" test ! -e "$BINARY"

say "root: custom HOME and XDG directories"
install_as_root >/dev/null 2>&1 || die "install before the custom-path check failed"
CUSTOM=/srv/nico-acceptance
rm -rf "$CUSTOM"
mkdir -p "$CUSTOM/config" "$CUSTOM/data" "$CUSTOM/state"
custom_run() {
    HOME=/root XDG_CONFIG_HOME="$CUSTOM/config" XDG_DATA_HOME="$CUSTOM/data" \
        XDG_STATE_HOME="$CUSTOM/state" "$@"
}
for setting in "provider deepseek" "model test-model" "timeout_secs 5" \
    "home $CUSTOM/state/nico" "workspace $CUSTOM/data/workspace" \
    "sessions $CUSTOM/data/workspace/sessions"; do
    set -- $setting
    custom_run "$BINARY" config set "$1" "$2" >/dev/null
done
mkdir -p "$CUSTOM/data/nico-agents/credentials"
cp /root/.local/share/nico-agents/credentials/ilink.json "$CUSTOM/data/nico-agents/credentials/"
chmod 700 "$CUSTOM/data/nico-agents/credentials"
chmod 600 "$CUSTOM/data/nico-agents/credentials/ilink.json"
custom_run "$BINARY" service install >/tmp/custom-service.log 2>&1 ||
    { cat /tmp/custom-service.log; die "custom-path service install failed"; }
grep -q "Environment=XDG_DATA_HOME=\"$CUSTOM/data\"" /etc/systemd/system/nico.service &&
    ok "unit carries the custom XDG_DATA_HOME" || bad "unit lost the custom data path"
grep -q "Environment=XDG_STATE_HOME=\"$CUSTOM/state\"" /etc/systemd/system/nico.service &&
    ok "unit carries the custom XDG_STATE_HOME" || bad "unit lost the custom state path"
grep -q "Environment=NICO_CONFIG=\"$CUSTOM/config/nico-agents/config.toml\"" /etc/systemd/system/nico.service &&
    ok "unit carries the custom configuration path" || bad "unit lost the configuration path"
custom_run "$BINARY" start >/dev/null 2>&1 || die "custom-path service did not start"
pid=$(systemctl show -p MainPID --value nico.service)
custom_run "$BINARY" status --json >/tmp/custom-status.json 2>/dev/null
grep -Eq "\"pid\": *$pid" /tmp/custom-status.json &&
    ok "CLI and service share the custom instance" || bad "custom data paths diverge"
custom_run "$BINARY" stop >/dev/null 2>&1 || true
custom_run "$BINARY" uninstall --yes >/dev/null 2>&1 || true

say "root: historical user service migrates"
loginctl enable-linger root >/dev/null 2>&1 || true
ensure_root_user_manager
# Rebuild the pre-migration deployment with the real historical shape: a user
# unit, running through the user manager, pointing at this release binary.
install_as_root >/tmp/install-root2.log 2>&1 || die "second root install failed"
configure_as /root "$BINARY"
mkdir -p /tmp/legacy-nico-bin /root/.config/systemd/user
cp "$BINARY" /tmp/legacy-nico-bin/nico
cat >/root/.config/systemd/user/nico.service <<EOF
# Managed by Nico Agents — do not edit; \`nico service install\` recreates this file.
[Unit]
Description=Nico Agents — Personal AI Companion
[Service]
Type=simple
ExecStart=/tmp/legacy-nico-bin/nico serve
WorkingDirectory=/root
Environment=NICO_CONFIG="/root/.config/nico-agents/config.toml"
Restart=on-failure
RestartSec=5
RestartPreventExitStatus=17
[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload && systemctl --user enable --now nico.service >/dev/null 2>&1 ||
    die "cannot start the historical user service"
expect "historical user service is active" systemctl --user is-active --quiet nico.service
before_config=$(sha256sum /root/.config/nico-agents/config.toml | awk '{print $1}')
before_memory=$(sha256sum /root/.local/share/nico-agents/workspace/MEMORY.md | awk '{print $1}')
before_cred=$(sha256sum /root/.local/share/nico-agents/credentials/ilink.json | awk '{print $1}')

HOME=/root "$BINARY" service install >/tmp/migrate.log 2>&1 ||
    { cat /tmp/migrate.log; die "migration failed"; }
expect "legacy user unit removed" test ! -e /root/.config/systemd/user/nico.service
expect "system service installed" test -f /etc/systemd/system/nico.service
expect "system service active" systemctl is-active --quiet nico.service
expect "legacy service inactive" sh -c '! systemctl --user is-active --quiet nico.service'
wait_one_receiver && ok "one receiver after migration" || bad "one receiver after migration ($(count_receivers))"
[ "$(sha256sum /root/.config/nico-agents/config.toml | awk '{print $1}')" = "$before_config" ] &&
    ok "configuration unchanged" || bad "configuration changed"
[ "$(sha256sum /root/.local/share/nico-agents/workspace/MEMORY.md | awk '{print $1}')" = "$before_memory" ] &&
    ok "memory unchanged" || bad "memory changed"
[ "$(sha256sum /root/.local/share/nico-agents/credentials/ilink.json | awk '{print $1}')" = "$before_cred" ] &&
    ok "credentials unchanged" || bad "credentials changed"

cp /etc/systemd/system/nico.service /tmp/migrated-unit.service

say "root: an interrupted migration can be re-run"
HOME=/root "$BINARY" uninstall --yes >/dev/null 2>&1 || true
install_as_root >/dev/null 2>&1 || die "install before interrupted migration failed"
configure_as /root "$BINARY"
write_legacy_unit /root/.config/nico-agents/config.toml
systemctl --user daemon-reload
systemctl --user enable --now nico.service >/dev/null 2>&1 || die "cannot start the legacy service"
cp /tmp/migrated-unit.service /etc/systemd/system/nico.service
systemctl daemon-reload
HOME=/root "$BINARY" service install >/tmp/migrate-interrupted.log 2>&1 ||
    { cat /tmp/migrate-interrupted.log; die "re-running an interrupted migration failed"; }
expect "interrupted migration completes" test ! -e /root/.config/systemd/user/nico.service
expect "the new service is active after recovery" systemctl is-active --quiet nico.service
wait_one_receiver && ok "one receiver after the interrupted migration" ||
    bad "one receiver after the interrupted migration ($(count_receivers))"

say "root: failed new service restores the running legacy deployment"
# The legacy unit keeps a valid configuration, while the configuration the new
# service will load points at an unwritable workspace: `serve` exits at startup,
# so the transaction has to restore the running legacy deployment.
HOME=/root "$BINARY" uninstall --yes >/dev/null 2>&1 || true
install_as_root >/tmp/install-root3.log 2>&1 || die "third root install failed"
configure_as /root "$BINARY"
cp /root/.config/nico-agents/config.toml /tmp/legacy-config.toml
sed -i 's|^workspace = .*|workspace = "/proc/nico-acceptance"|' /root/.config/nico-agents/config.toml
cat >/root/.config/systemd/user/nico.service <<EOF
# Managed by Nico Agents — do not edit; \`nico service install\` recreates this file.
[Unit]
Description=Nico Agents — Personal AI Companion
[Service]
Type=simple
ExecStart=/tmp/legacy-nico-bin/nico serve
WorkingDirectory=/root
Environment=NICO_CONFIG="/tmp/legacy-config.toml"
Restart=on-failure
RestartSec=5
RestartPreventExitStatus=17
[Install]
WantedBy=default.target
EOF
systemctl --user daemon-reload && systemctl --user enable --now nico.service >/dev/null 2>&1 ||
    die "cannot restart the historical user service"
systemctl --user is-active --quiet nico.service ||
    die "historical user service is not active"
HOME=/root "$BINARY" service install >/tmp/migrate-fail.log 2>&1 && bad "a failing service was reported as installed" || ok "a failing service is reported"
cp /tmp/legacy-config.toml /root/.config/nico-agents/config.toml
expect "legacy unit restored" test -f /root/.config/systemd/user/nico.service
expect "legacy service is running again" systemctl --user is-active --quiet nico.service
expect "no system unit left behind" test ! -e /etc/systemd/system/nico.service
wait_one_receiver && ok "one receiver after rollback" || bad "one receiver after rollback ($(count_receivers))"
expect "memory still intact after rollback" grep -q "root memory" /root/.local/share/nico-agents/workspace/MEMORY.md

say "root: unit write failure leaves the legacy deployment untouched"
# Put a directory where the unit file must go: the atomic rename then fails
# before the legacy service is stopped.
HOME=/root "$BINARY" uninstall --yes >/dev/null 2>&1 || true
install_as_root >/dev/null 2>&1 || die "fourth root install failed"
configure_as /root "$BINARY"
write_legacy_unit /root/.config/nico-agents/config.toml
systemctl --user daemon-reload
systemctl --user enable --now nico.service >/dev/null 2>&1 || die "cannot start the legacy service"
rm -f /etc/systemd/system/nico.service
mkdir -p /etc/systemd/system/nico.service
HOME=/root "$BINARY" service install >/tmp/migrate-write-fail.log 2>&1 && bad "a blocked unit write succeeded" || ok "a blocked unit write fails"
rmdir /etc/systemd/system/nico.service
expect "legacy unit still present" test -f /root/.config/systemd/user/nico.service
expect "legacy service never stopped" systemctl --user is-active --quiet nico.service
expect "no stray system unit" test ! -e /etc/systemd/system/nico.service

say "root: unreachable user manager changes nothing"
before=$(sha256sum /root/.config/systemd/user/nico.service | awk '{print $1}')
XDG_RUNTIME_DIR=/run/user/999 HOME=/root "$BINARY" service install >/tmp/migrate-unreachable.log 2>&1 && bad "migration ran without a user manager" || ok "migration refuses without a reachable user manager"
assert_contains "the error explains the manager" "$(cat /tmp/migrate-unreachable.log)" "not reachable"
[ "$(sha256sum /root/.config/systemd/user/nico.service | awk '{print $1}')" = "$before" ] &&
    ok "legacy unit untouched" || bad "legacy unit changed"
expect "no system unit written" test ! -e /etc/systemd/system/nico.service
loginctl enable-linger root >/dev/null 2>&1 || true

# The root legacy deployment from the failure-injection scenarios must not be
# counted (or run) while the user deployment is under test.
HOME=/root "$BINARY" uninstall --yes >/dev/null 2>&1 || true

say "user: fresh deployment with a user service"
id nicotest >/dev/null 2>&1 || useradd -m -s /bin/sh nicotest
loginctl enable-linger nicotest >/dev/null 2>&1 || true
uid=$(id -u nicotest)
ensure_user_manager "$uid"
cat >/tmp/user-install.sh <<EOF
#!/bin/sh
set -eu
export HOME=/home/nicotest
export NICO_VERSION="$TAG"
export NICO_NO_SETUP=1
export NICO_RELEASE_DOWNLOAD="file://$ARTIFACT"
cat '$REPO/install.sh' | bash
EOF
chmod 755 /tmp/user-install.sh
su -s /bin/sh - nicotest -c /tmp/user-install.sh >/tmp/install-user.log 2>&1 ||
    { cat /tmp/install-user.log; die "user installation failed"; }
ok "installer works as an ordinary user"
user_nico=/home/nicotest/.local/bin/nico
run_as_user() {
    su -s /bin/sh - nicotest -c "XDG_RUNTIME_DIR=/run/user/$uid DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/$uid/bus HOME=/home/nicotest $*"
}
configure_as /home/nicotest /home/nicotest/.local/bin/nico
chown -R nicotest:nicotest /home/nicotest
run_as_user "$user_nico service install" >/tmp/user-service.log 2>&1 &&
    ok "user service install succeeds" || { cat /tmp/user-service.log; bad "user service install failed"; }
run_as_user "$user_nico start" >/tmp/user-start.log 2>&1 &&
    ok "user service starts" || { cat /tmp/user-start.log; bad "user service start failed"; }
run_as_user "systemctl --user is-active --quiet nico.service" &&
    ok "user service is active" || bad "user service is not active"
run_as_user "systemctl --user is-enabled --quiet nico.service" &&
    ok "user service is enabled" || bad "user service is not enabled"
run_as_user "$user_nico restart" >/dev/null 2>&1 && ok "user restart works" || bad "user restart failed"
run_as_user "$user_nico logs --lines 2" >/dev/null 2>&1 && ok "user logs work" || bad "user logs failed"
# Re-running the installer is the supported way to update an existing user
# deployment; it must keep the configuration, credentials and memory.
su -s /bin/sh - nicotest -c /tmp/user-install.sh >/tmp/install-user-again.log 2>&1 ||
    { cat /tmp/install-user-again.log; die "user reinstall failed"; }
ok "the installer can update an existing user deployment"
run_as_user "systemctl --user is-active --quiet nico.service" &&
    ok "user service is active after the update" || bad "user service stopped after the update"
wait_one_receiver && ok "one user receiver after the update" || bad "duplicate user receiver after the update"
expect "user memory survived the update" test -f /home/nicotest/.local/share/nico-agents/workspace/MEMORY.md
expect "user credentials survived the update" test -f /home/nicotest/.local/share/nico-agents/credentials/ilink.json
run_as_user "$user_nico stop" >/dev/null 2>&1 && ok "user stop works" || bad "user stop failed"
run_as_user "$user_nico start" >/dev/null 2>&1 && ok "user start after stop works" || bad "user start failed"
[ "$(loginctl show-user nicotest -p Linger --value)" = "yes" ] &&
    ok "lingering was not changed by Nico" || bad "lingering state changed"
run_as_user "$user_nico uninstall --yes" >/tmp/user-uninstall.log 2>&1 &&
    ok "user uninstall succeeds" || { cat /tmp/user-uninstall.log; bad "user uninstall failed"; }
expect "user unit removed" test ! -e /home/nicotest/.config/systemd/user/nico.service
expect "user memory kept" test -f /home/nicotest/.local/share/nico-agents/workspace/MEMORY.md
expect "user credentials kept" test -f /home/nicotest/.local/share/nico-agents/credentials/ilink.json

say "root: restore a deployment for the boot check"
HOME=/root "$BINARY" uninstall --yes >/dev/null 2>&1 || true
install_as_root >/dev/null 2>&1 || die "final root install failed"
configure_as /root "$BINARY"
HOME=/root "$BINARY" service install >/dev/null 2>&1 || die "final service install failed"
HOME=/root "$BINARY" start >/dev/null 2>&1 || die "final service start failed"
systemctl is-active --quiet nico.service && ok "deployment ready for the reboot check" ||
    bad "deployment not running"

echo
echo "$PASS passed, $FAIL failed"
[ "$FAIL" = "0" ]
