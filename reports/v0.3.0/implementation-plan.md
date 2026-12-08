# v0.3.0 — Implementation Plan (Distribution & Onboarding)

Phase 3 turns a working engineering project into deliverable software: one
command on a clean Linux server, an interactive setup, a real lifecycle around a
systemd user service, and a product identity. This file records what was
planned, what the repository actually allowed, and where the plan changed.

## Starting point (audit, before any change)

- v0.2.0, single crate, 12 modules, 149 tests, release binary 6.8 MB (Linux).
- CLI: one hand-rolled `match` in `main.rs` with `chat`, `serve`, `auth`,
  `quarantine`, `dream`, `workspace`. No version flag, no help.
- Distribution: `cargo build --release` plus a hand-edited unit in
  `deploy/nico-agents.service`. No CI, no release, no installer.
- Dependencies: no `clap`, no `serde_derive`, no terminal or TUI crate. Async
  HTTP through `reqwest` + `rustls` (`ring`), `toml` for configuration,
  `serde_json` for documents, `cap-std` for capability-based paths.
- Configuration: `Config::load()` read `~/.config/nico-agents/config.toml` and
  returned defaults (`home = .nico`, `workspace = docs`) when values were absent.
- Credentials: `~/.local/share/nico-agents/credentials/` (0700/0600), i.e. the
  iLink login already binds an owner (`ilink_user_id`) at QR time.
- Runtime state: `~/.local/state/nico/` with the Dreaming checkpoint and locks.

Three consequences shaped the plan:

1. **Owner binding does not need the receiver.** It happens during
   `auth ilink`, so setup can complete the WeChat step without starting `serve`.
2. **Dreaming already exposes cross-process truth.** The run lock can be probed,
   so `status` can say "dreaming now" without any IPC.
3. **The old default paths are relative.** A product installation must write
   absolute paths; the old defaults stay for compatibility.

## Plan by issue

| Issue | Work | Notes |
| --- | --- | --- |
| 01 Release & distribution | `.github/workflows/ci.yml`, `release.yml`, `scripts/check-version.sh`, `scripts/check-elf.py`, version `0.3.0`, archives with `nico` + `QUICKSTART.md`, `SHA256SUMS`, static musl targets, QEMU smoke test for ARM64 | CI verifies format/clippy/tests/version; release only from a `v*.*.*` tag |
| 02 Installer | `install.sh` (POSIX sh), `scripts/test-install.sh` harness with a fake release | Installer only installs; every configuration question stays in Rust |
| 03 Setup & CLI | `cli.rs` (hand-rolled parser, help, exit codes), `setup.rs` (six steps), `configure.rs` (surgical TOML editing + validation), `prompt.rs` (line-based menus), `ux.rs` (colour/symbols/width/spinner) | Kept the existing commands as aliases; no `clap`, no `inquire`, no TUI |
| 04 Service | `service.rs`: unit generation, install/remove, enable/disable, start/stop/restart, status parsing, linger, journald logs | systemd user unit only; no PID files, no log rotation, no supervisor |
| 05 Status & doctor | `status.rs`, `doctor.rs`, `state.rs` (runtime status document written by `serve`) | Words are defined: Configured / Authenticated / Connected / Running / Last known / Not available |
| 06 Identity | `scripts/brand/gen_art.py` (original dot-path portrait → Unicode Braille), `assets/brand/*` (full, six compact moods, ASCII fallback), `art.rs`, brand colours in `ux.rs` | Static text compiled in; no image crate, no animation thread |
| 07 Update, uninstall, docs | `update.rs` (release lookup, archive verification, staged swap, service restart, rollback), `install.rs` (installation detection, atomic swap, compatibility link), `uninstall.rs` (`--purge` boundaries), README/CHANGELOG/ARCHITECTURE | `flate2` added for gzip; tar is read by ~90 lines of bounded parsing |

## Dependencies added

| Crate | Why | Why not something else |
| --- | --- | --- |
| `flate2` (rust backend: `miniz_oxide`) | `nico update` must decompress the published `.tar.gz` | A second raw-binary artifact would duplicate 6 MB per release; a system `tar` call would add a runtime dependency on the host |

Nothing else was added. In particular: no `clap` (60 lines of parser is smaller
than the dependency), no `inquire`/`console` (numbered menus work over SSH, in a
pipe and in tests without raw mode), no `indicatif` (a 60-line spinner that is a
no-op off a TTY), no tar crate (the reader here accepts only regular files and
rejects traversal, symlinks and extra members, which is stricter than a general
implementation).

## Order of work and dependencies

```text
ux/art (06) ─┬─> cli + prompt (03) ─> setup (03) ─> needs service (04), status (05)
             │                                     └─> needs configure (03)
             └─> status/doctor (05) ─> needs state (05) and dream lock (existing)
service (04) ─> install.sh (02) handoff, update (07) restart path
release workflow (01) ─> installer URLs, update URLs
```

Implemented in that order, with `cargo fmt/clippy/test` after each group and the
whole suite (plus the installer harness) after every issue.

## Deviations from the brief, and why

| Brief | Implemented | Reason |
| --- | --- | --- |
| `nico setup` menu style: `❯` arrow-key menus | `❯` numbered menus answered with a number, a word or Enter | Arrow keys need raw mode (`termios`/`crossterm`). Numbered input is testable, works over SSH/tmux/pipes, and cannot leave the terminal in a broken state |
| Default workspace `~/.local/share/nico-agents/` | `~/.local/share/nico-agents/workspace/`, with credentials as a sibling | The credential directory already lived at `.../nico-agents/credentials`; a workspace containing it is rejected by the existing separation check |
| `nico update` may need an artifact download | Uses the same `.tar.gz` and `SHA256SUMS` as the installer | One artifact, one checksum manifest, one code path for verification |
| Static art sizes 32–40 × 16–22 | 33 × 19 (full), 20 × 11 (compact), 16 × 5 (ASCII) | Fits a 40-column terminal via the width-aware selector; the compact form is small enough for `status` |
| Character moods for six states | Six compact variants; the full portrait is the awake state | Keeps the binary small and the states honest (each is selected by a real runtime condition) |
| `nico status` shows RAM/uptime "preferably from systemd" | systemd first, runtime record as fallback for a foreground process; RSS from `/proc`, cgroup memory from systemd | Both numbers are labelled, never mixed |
| Windows | Not supported for service/update; the binary still builds (development) | The brief excludes Windows |

## Acceptance approach

Three tiers, kept apart in `reports/v0.3.0/acceptance.md`:

1. **Executed here** — tests, installer harness, CLI behaviour, static Linux
   cross-builds, mocked release updates.
2. **Executed on this host but platform-limited** — memory/CPU/time measurements,
   taken on the development machine (Windows) with the same method for v0.2.0
   and v0.3.0 so the *relative* change is meaningful.
3. **Requires the user's hardware** — real model requests, real WeChat login and
   message, systemd start/stop/linger, ARM64 execution, GitHub Actions run.
