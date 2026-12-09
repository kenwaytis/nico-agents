# v0.3.0 — Acceptance Record

Every line below says what kind of evidence it is. Nothing here claims a real
credential, a real WeChat message or a real systemd host that was not available.

Evidence classes:

- **executed** — done in this environment, output checked.
- **executed (different OS)** — done here, but not on the target platform.
- **static** — verified by reading code or artifacts, not by running it.
- **pending** — needs the user's hardware, credentials or a GitHub Actions run.

Environment of this acceptance run: development host, Windows, Rust 1.100.1
(`x86_64-pc-windows-gnu`), Linux binaries cross-built with `cargo zigbuild`
(zig 0.15.2, static musl), Python 3.15 for the harnesses.

## Issue 01 — Release and distribution

| Check | Result | Evidence |
| --- | --- | --- |
| CI workflow defines fmt, clippy, tests, release build, version consistency | yes | static: `.github/workflows/ci.yml` |
| CI covers Linux and macOS, plus a static-musl job with an ELF dependency check | yes | static: same file + `scripts/check-elf.py` |
| Release workflow triggers only on `v*.*.*` tags, verifies tag == Cargo version, builds 4 targets, generates `SHA256SUMS`, publishes with `gh` | yes | static: `.github/workflows/release.yml` |
| Version is single-sourced | yes | executed: `scripts/check-version.sh` passes for tag + binary |
| `x86_64-unknown-linux-musl` static binary builds | yes | executed: 5,665,576 B, `machine x86_64`, `interpreter none`, `no PT_DYNAMIC` |
| `aarch64-unknown-linux-musl` static binary builds | yes | executed: 5,089,592 B, `machine aarch64`, static |
| ARM64 artifact **runs** | pending: needs qemu or an ARM host; CI does it with `qemu-aarch64-static` |
| Binary runs on a clean Linux host without Rust | pending: needs a Linux host |
| `SHA256SUMS` generation and verification | executed (different OS): `sha256sum` round-trip in `scripts/test-install.sh` and in the release workflow step |
| Archive layout is exactly `nico` + `QUICKSTART.md` | executed (different OS): `scripts/package.sh` output lists both members |
| Release created on GitHub | pending: requires pushing a tag (explicitly out of scope here) |

## Issue 02 — One-line installer

`sh scripts/test-install.sh` — 29 assertions, all passing, against a local fake
release (`file://` URLs, a fake `uname`, a fake `systemctl`).

| Scenario | Result |
| --- | --- |
| Fresh install into a user directory | executed: binary installed, runs, `nico-agents` compatibility name present |
| Reinstall of the same version | executed: reported as "Reinstalled" |
| Upgrade over an older binary | executed: reported as "Upgraded 0.2.0 → …" |
| Checksum mismatch | executed: refuses, nothing installed, message names the mismatch |
| Missing asset for the platform | executed: refuses with the URL |
| Unsupported OS / CPU | executed: refuses with a named reason |
| Root without `--allow-root` | executed: refuses and explains the risk |
| Archive with an unexpected member | executed: refuses |
| `--version v0.3.0` / unknown version | executed: selects / refuses |
| `--help` | executed |
| No terminal: setup skipped, next step printed | executed |
| Running service: stopped through systemd before replacing | executed (fake `systemctl`: `stop` then `start` observed) |
| PATH hint when the directory is not on PATH | executed |
| Install over a running binary without a service | static: atomic rename in the target directory, previous file stays until the rename |

Not verified here: a real download over HTTPS from GitHub, a real `curl | bash`
session, and a real sudo-less install on a Linux host — pending.

## Issue 03 — Interactive setup and CLI

| Check | Result |
| --- | --- |
| `--help`, `--version`, per-command help | executed (`tests/product.rs`) |
| Unknown command exits 2 with a message | executed |
| Legacy commands still parse and run (`workspace init`, `workspace`, `dream`, `chat <session> <text>`, `chat <session>` with stdin, `auth …`, `quarantine …`, `serve`) | executed (existing suites + `tests/product.rs`) |
| `setup` without a TTY prints the checklist and exits 3, creates nothing | executed |
| Setup writes the configuration step by step (Ctrl-C safe) | static + executed for the writer (`configure::apply`), interruption itself is not scripted |
| Setup never re-authenticates an existing credential without asking | static: every credential step offers "keep" first |
| Setup never claims success without verification | static: `authenticated`, `owner_bound`, `service_running` are set only from real results |
| Secrets are not echoed, logged or summarised | static: hidden input, no secret in status/setup output, credentials never in the unit |
| `config set/get/path/edit` validate and preserve the file | executed: comments kept, out-of-range and unknown values rejected, invalid edits never written |
| Interactive wizard on a real TTY, real HTTP model check, real QR login | **pending** — needs a TTY and credentials (see "What you should run") |

## Issue 04 — Background service

| Check | Result |
| --- | --- |
| Unit content: `ExecStart` quotes the real binary, `NICO_CONFIG`, `Restart=on-failure`, `KillSignal=SIGTERM`, no credentials, no sudo | executed (`service` unit tests) |
| Unit path is `$XDG_CONFIG_HOME/systemd/user/nico.service` | executed (`tests/product.rs`) |
| Install writes the unit; remove deletes only Nico's own unit | executed |
| A hand-written unit is never removed | executed |
| systemd absent → clear message plus the foreground alternative | executed (this host has no systemd) |
| Start/stop/restart/enable/disable/status map to `systemctl --user` | static: one implementation in `service.rs`, no second path |
| Linger detection and `loginctl enable-linger` guidance | static; `linger_enabled()` parses `loginctl show-user` |
| Journald logs contain no art, colour or spinner | static: `serve` prints plain `eprintln!` lines; the spinner is TTY-only |
| Survives logout, starts at boot, restart after `SIGTERM` | **pending** — needs a real systemd user session |

## Issue 05 — Status and doctor

| Check | Result |
| --- | --- |
| `status` separates Configured / Authenticated / Connected / Running / Last known / Not available | executed (`status` unit tests) + static |
| A credential alone never reads as `Connected` | executed |
| A stale heartbeat reads as `Last known` | executed |
| Service/uptime/PID/cgroup come from systemd when available | static (no systemd here); parsing is unit-tested against real `systemctl show` output |
| RSS is measured per process and labelled separately from cgroup memory | executed (process RSS) |
| Dreaming "running" comes from the run lock, not from configuration | executed (`dream::running`) |
| `status --json` / `doctor --json` are parseable and escape-free | executed |
| `doctor` checks host, binary, PATH, config, directories, workspace, credentials, Dreaming, service, linger | executed (`doctor --json` lists them) |
| `doctor` changes nothing and only uses the network with `--network` | executed (the live check is `info`/skipped by default) |
| Exit codes 0/1/2 | executed |

## Issue 06 — Visual identity

| Check | Result |
| --- | --- |
| Original art, no external asset | executed: generated by `scripts/brand/gen_art.py` from原创 dot paths; assets are static text |
| Full portrait, compact portrait with six moods, ASCII fallback | executed: `assets/brand/` (33×19, 20×11, 16×5) |
| Width-aware selection and ASCII/NO_COLOR/non-TTY fallbacks | executed: `art` unit tests over widths 100/36/30/22/18/17/12 |
| Brand colours centralised, truecolor → 256 → 16 → none | executed: `ux` unit tests |
| Art renders sensibly at 80 and 40 columns | executed (different OS): previews in `reports/v0.3.0/assets/` |
| No character art in logs or machine-readable output | executed: no art when stdout is not a TTY |
| Moods follow real state | static: `Ready` after setup, `Dreaming`/`Sleeping` from Dreaming state, `Oops` on errors |

Honest note on quality: the portrait is recognisable (cat ears, bob, purple
eyes, hair clip) and clean at 33 columns, but it is a simple line portrait. A
more detailed design can be dropped in without touching Rust: regenerate
`assets/brand/*.txt` and the `.accent` files with the script.

## Issue 07 — Update, uninstall, documentation

| Check | Result |
| --- | --- |
| Latest **stable** release lookup; pre-releases are not installed automatically | executed (mock API) + unit test for the parse/pre-release flag |
| Version comparison (semver-ish, pre-release ordering) | executed: unit tests |
| "Already up to date" does nothing | executed: unit test of `describe`/compare, and the command path returns before downloading |
| No silent downgrade | executed: unit test |
| Refuses to replace a cargo or package-manager installation | executed: unit tests on `install::method` |
| Download → SHA-256 verify → member extraction → `--version` smoke test → staged atomic swap → backup → service restart | executed (mock release, full success path) |
| Tampered archive: refuses and leaves the installed binary byte-identical | executed |
| Rollback when the new binary does not start | static (the code path restores `nico.prev` and restarts); not scripted end-to-end |
| Uninstall keeps configuration, credentials, workspace, state | executed: refuses without confirmation and deletes nothing |
| `--purge` prints paths, refuses non-Nico directories, needs `delete` | executed: `purge_allowed` unit tests + command behaviour |
| Never disables linger | static |
| README rewritten for users; CHANGELOG and ARCHITECTURE updated | executed (this repository) |

## Final acceptance matrix (section 8 of the brief)

| Area | Status |
| --- | --- |
| A. Fresh install path | installer, configuration, workspace, credentials, channel, Dreaming, service, status are each executed in isolation; the end-to-end path on a clean Linux host is **pending** |
| B. Existing-user upgrade | executed: v0.2.0 workspace/config/credentials/sessions are accepted by v0.3.0 (same paths, same formats, `workspace` compatibility command, `serve` still initialises a missing skeleton); binary size and CLI startup compared against a real v0.2.0 build |
| C. Exception scenarios | executed: network failure (mock 404/refused), API failure (non-200), missing asset, checksum mismatch, permission denied (unwritable install dir), interrupted setup (non-TTY path + atomic config writes), authentication failure (no key → clear error), QR expiry (code path), service start failure (no systemd), no TTY, repeated install, repeated setup, update failure, illegal archive path, uninstall boundaries |
| D. Performance | executed (see `performance.md`) with the platform caveat |
| E. Regression | executed: the whole v0.1/v0.2 suite passes (215 tests, see below) |

## Test suite

`cargo test --all-targets` on the development host: **226 passed, 0 failed**
(lib 127, integration 99). Two suites are Unix-only and are skipped here:
`binary_lifecycle` (SIGTERM/SIGINT) and `isolation` (file modes). The v0.2.0
suite had 149 tests; the difference is 77 new tests for the CLI surface,
configuration editing, the unit file, update/verify/extract, uninstall
boundaries, runtime state identity, art selection and colour handling.

`cargo fmt --all -- --check` and `cargo clippy --all-targets -- -D warnings`:
clean. `sh scripts/test-install.sh`: 38/38.

## Pre-release review round

The review recorded in [release-readiness.md](release-readiness.md) found and fixed
17 defects (R1–R17), all with regression coverage: bounded archive decompression,
installer entry-type/version checks and service recovery (including the
interruption path), update health check with verified rollback, duplicate-receiver
exit code, runtime-record ownership (boot id + process start time), honest
credential and owner states, event-driven runtime writes, setup
restart-on-config-change, owner-change notice, symlink-safe purge, and corrected
release ordering in the documentation.

## What you should run (needs your environment)

1. **Order matters:** first cut the release (push tag `v0.3.0`, let the workflow
   publish the assets), because the installer and `nico update` both resolve
   `releases/latest`. Only then:
2. On the target Linux server with no Nico installed:
   `curl -fsSL https://raw.githubusercontent.com/kenwaytis/nico-agents/main/install.sh | bash`
3. Complete the wizard with your real DeepSeek key or ChatGPT login, and scan the
   WeChat QR code with the account that should own Nico.
4. Send a WeChat message; check `nico status` shows `WeChat: Connected`,
   `Owner: Authorized` and the reply arrives.
5. `systemctl --user status nico`, then `loginctl enable-linger "$USER"`, then log
   out and back in: `nico status` must still say `Running`.
6. On the existing **v0.2.0** host (it has no updater):
   `curl -fsSL …/install.sh | bash -s -- --no-setup`, then `nico setup`; the old
   binary is kept as `nico.prev`. From v0.3.0 onwards use `nico update`.
7. `python scripts/soak.py` for the Linux RSS/CPU numbers, and `python
   scripts/measure.py --binary ~/.local/bin/nico` for the same-host comparison;
   add both to `reports/v0.3.0/performance.md`.
8. Verify a release-to-release `nico update` (for example v0.3.0 → v0.3.1).
9. ARM64: run the `aarch64-unknown-linux-musl` archive on an ARM host (or rely on
   the QEMU step in the release workflow).

## Native Arch Linux continuation (2026-12-09)

This section supersedes the historical pending statements above, not the original
Windows evidence. Host: x86_64 Arch, Rust 1.96.0, isolated temporary HOME/XDG
fixtures and mock iLink/model servers; no real credentials or user data.

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`:
  passed (235 tests, including 2 `binary_lifecycle` and 3 `isolation`). Installer:
  38/38 after building the current release binary. The first attempt accidentally
  used an ignored, stale v0.2 binary and failed; rebuilding resolved it.
- Current x86_64 musl binary runs (`nico 0.3.0`), has no ELF interpreter or
  `DT_NEEDED`, and is `static-pie`. It does have `PT_DYNAMIC` for relocations;
  the former `scripts/check-elf.py` incorrectly rejected that valid static-PIE form; it has now been fixed and tested. The
  prior workflow x86_64 artifact was downloaded and has the same properties.
- PTY evidence: [wide](evidence/linux/wide-color.txt),
  [narrow](evidence/linux/narrow.txt), [NO_COLOR](evidence/linux/no-color.txt),
  [ASCII after fix](evidence/linux/ascii-fixed.txt),
  [first interruption](evidence/linux/recovery-first.txt) and
  [resumed setup](evidence/linux/recovery-second.txt). The latter used only a
  synthetic key. Numeric selection, SIGINT, retained config and key reuse were
  exercised. Non-TTY setup returned 3. These PTY sessions were interrupted at
  model configuration and did not verify real model or WeChat integrations.
- The real systemd user manager ran an isolated uniquely named transient Nico
  service with mock endpoints. Start, restart, stop, journal, duplicate exit 17,
  and SIGKILL followed by restart succeeded; [transcript](evidence/linux/systemd-transient.txt).
  A separate transient unit exiting 17 had `NRestarts=0` with
  `RestartPreventExitStatus=17`. This is not an end-to-end test of Nico's
  installed `nico.service`: enable/disable, uninstall, state freshness, update
  health and rollback remain **pending**. No linger changes were made.
- GitHub CI run 48091316148 passed at f35b9f1. Release run 48092409345 failed
  to acquire the macOS ARM runner; other three builds succeeded. No public
  v0.3.0 release existed at time of checking; anonymous install.sh returned 200.
  Release and anonymous asset download are therefore **not verified**.

## Final systemd continuation

An independent user manager and private D-Bus, temporary HOME/XDG directories,
synthetic credentials and local mock endpoints were used; no existing user unit
or linger was touched. Nico's own CLI installed its generated unit, enabled,
disabled, started, restarted, stopped, queried status and logs, and uninstalled
it with fixture config, workspace and credentials retained. See
[systemd-final.txt](evidence/linux/systemd-final.txt). The isolated manager's
journal returned no entries; actual journal output was separately observed in
[systemd-transient.txt](evidence/linux/systemd-transient.txt).

A mock v0.3.1 archive passed version and checksum checks but exited immediately
on `serve`. The real updater detected failure, restored byte-identical v0.3.0,
and waited for the restored service to stay active for its health window. This
is a real manager/update/rollback test, but not a real GitHub release. Runtime
state after abnormal exit remains covered by identity/freshness unit tests and
previous SIGKILL transient test, not an isolated post-kill status observation.

The initial installed-unit test exposed invalid quoted `WorkingDirectory=`;
fixed in `src/service.rs`, with path and escaping regression assertions.
