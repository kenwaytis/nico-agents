# v0.3.0 — Known Limitations

What v0.3.0 deliberately does not do, and what it does not guarantee. These are
properties of the design, not a bug list.

## Platform

- **Windows is not supported.** The binary builds and runs for development (the
  test suite passes there), but there is no service, no release artifact and no
  `nico update` target. `nico service …` and `nico update` say so.
- **macOS is secondary.** The release workflow builds both Darwin targets and
  runs them, but only the foreground path is claimed: no launchd unit is
  installed, and the background lifecycle commands refuse.
- **Linux is the verified target**, x86_64 and aarch64, static musl. "Verified"
  here means: built, inspected as static, and exercised by the test suite on a
  development host — the runtime checks on a real Linux host are listed in
  `acceptance.md`.

## Service management

- systemd user units only. No OpenRC, runit, s6, launchd, or a built-in daemon.
  Where systemd is missing, the answer is `nico serve` under the operator's own
  supervisor.
- Lingering is detected and suggested, never enabled silently, and never disabled
  on uninstall (other user services may depend on it).
- The unit is not hardened beyond `NoNewPrivileges` and `PrivateTmp`. Aggressive
  `ProtectHome`/`ProtectSystem` settings break workspace writes, which is where
  everything Nico knows lives.

## Update and distribution

- `nico update` installs the latest **stable** release of this repository only.
  It does not support channels, pinned mirrors, or downgrades.
- It refuses to touch `cargo install` or package-manager installations.
- Rollback restores the previous **binary**. There is no data rollback, because
  v0.3.0 introduced no data-format migration; a future release that changes a
  document format must say so explicitly and provide a backup strategy.
- SHA-256 is an integrity check against the published manifest, not a signature.
  Repository and release-token compromise is out of scope.
- No automatic, background or silent self-update, ever.

## Setup and configuration

- Setup is line-based: the operator types a number, a word or Enter. Arrow-key
  menus would need raw terminal mode, which this project does not take on.
- `nico config set` rewrites the affected line only; a value that is written by
  hand into a commented-out or unusual layout may be duplicated. `config edit`
  exists for that case.
- Comments are preserved for untouched lines but not reflowed or regenerated.
- Re-running setup never replaces a working credential, an owner binding, a
  workspace or a running service without asking first.

## Channels and models

- WeChat only, text only, single owner, iLink protocol. Other owners are ignored;
  media, groups and multi-account are out of scope.
- DeepSeek (API key) and OpenAI (ChatGPT subscription). No other providers, no
  model catalogue: the model name is whatever you configure, and setup verifies it
  with a real request instead of guessing.
- Delivery is at-most-once with quarantine for ambiguous outcomes; a message is
  never blindly re-sent.
- No cross-process cancellation for Dreaming: a run started by a separate
  `nico dream` command is not interrupted by incoming messages (documented since
  v0.2.0).

## Memory and Dreaming

- Forgetting is model behaviour, not a runtime guarantee: `sessions/` stays
  append-only, so the raw record keeps the fact until you edit or delete it.
- Memory *quality* is not measured by automated tests; the suite uses a scripted
  model.
- Dreaming is sequential and single-run per state directory; a second workspace
  needs a second `home`.
- Session files are not rotated. Only the request sent to the model is bounded.

## Diagnostics

- `status` reports what systemd, the runtime document, the credential store and
  the Dreaming checkpoint say. If those disagree (for example after a hard kill
  followed by a manual `systemctl start`), the board shows systemd's view first
  and marks anything stale as `Last known`.
- `doctor` never repairs. It prints the command to run.
- No metrics endpoint, no HTTP API, no Prometheus exporter. A "management API"
  was explicitly out of scope.

## Character art

- The portrait is original but simple: 33 × 19 characters for the full form and
  20 × 11 for the compact moods. It is a line portrait, not a high-detail piece;
  `scripts/brand/gen_art.py` is checked in so it can be refined without touching
  Rust.
- Braille art needs a font with U+2800–U+28FF. Without UTF-8 (`NICO_ASCII=1`,
  non-UTF-8 locale, a narrow terminal) Nico falls back to ASCII or to no art.
- Colour is 24-bit, 256-colour or 16-colour depending on the terminal; `NO_COLOR`
  and `--no-color` disable it. The design does not assume a dark background, but
  on a background with the same mid-tone as the ink the art will look faint.

## Development-environment limits of this release record

- The measurements, the static Linux builds and the installer tests were produced
  on a Windows development host; the acceptance record marks each result as
  executed, executed elsewhere, static, or pending for exactly this reason.
- The v0.2.0 binary crashes on Windows (`Access denied` while fsyncing a
  directory in the credential store). v0.3.0 fixed that with `#[cfg(unix)]`, which
  is why a same-host memory comparison with v0.2.0 was not possible.

## Runtime status and health checks

- The runtime record is attributed to a process by boot id plus `/proc` start time.
  On a platform without `/proc` (macOS, Windows) neither is available, so
  freshness alone stands in for identity: a killed receiver could still read as
  `Running` for up to 90 seconds there. Linux, the supported service platform,
  always has both.
- The updater's health window is 8 seconds. A crash loop slower than that window
  would be reported as healthy; a service that survives 8 seconds and dies later
  is caught by systemd's `Restart=on-failure` and by the next `nico status`.
- The installer cannot verify that the *receiver* is healthy, only that the new
  binary runs and that systemd accepted the service start. For a component-level
  health check use `nico update` (which does more) or `nico status` afterwards.
- `nico status`/`doctor` never contact a provider; "Authenticated" appears only for
  an access token whose expiry has not passed. A DeepSeek key therefore stays
  `Stored · unverified` until `nico doctor --network` (or a real conversation)
  proves it.
