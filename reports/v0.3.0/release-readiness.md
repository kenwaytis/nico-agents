# v0.3.0 — Release Readiness Review

Scope: a pre-release review of the v0.3.0 implementation against eleven specific
questions, based on the source in this working tree. Nothing was committed,
tagged, pushed or published, and no production environment was touched.

Evidence classes used below: **executed** (ran here), **executed elsewhere**
(ran, but not on the target OS), **static** (read from source/artifacts),
**pending** (needs the target host, a real credential or a GitHub Actions run).

## 1. Installer vs. updater consistency

| Aspect | Installer (`install.sh`) | Updater (`nico update`) | Verdict |
| --- | --- | --- | --- |
| Artifact name | `nico-agents-<target>.tar.gz` | same constant | consistent (static) |
| Release resolution | `api/releases/latest`, or `--version` | same endpoint, or `--version` | consistent (static) |
| Checksum | `SHA256SUMS` line for the asset, `sha256sum`/`shasum` | same manifest, tolerant of `*`/`./` prefixes | consistent after fix (executed) |
| Archive entry validation | names allow-listed, **entry types** allow-listed, extracted file must be a regular file | member parser rejects symlinks, devices, absolute paths, `..`, >64 entries, >192 MiB decompressed | consistent in intent; the updater validates only the member it extracts because it extracts nothing else (documented) |
| Candidate check | runs `--version` on the staged file **before** replacing, and requires the requested version | runs `--version` on the staged file before replacing, and requires the release version | consistent after fix (executed) |
| Replace | temp file in the target directory + `mv -f` | temp file in the target directory + `rename`, previous kept as `.prev` | consistent after fix (both keep `.prev`) |
| Failure after stopping the service | the candidate is validated *before* the stop, so a rejected release never interrupts the service; anything that fails after the stop is undone by the exit trap | restores the previous binary, starts it and verifies it | both covered (executed: 38 installer assertions, including an interruption injected right after `systemctl stop`) |
| Downgrade | allowed only when you name the version (that is the manual rollback path) | refused unless you name it | deliberate difference (documented) |

**Defects found and fixed:** unbounded decompression (gzip bomb), installer
accepting symlink/device entries, installer smoke-testing *after* the swap,
installer leaving the service stopped on failure, no `.prev` on installer
upgrades, `SHA256SUMS` prefix tolerance only in the shell.

## 2. Update rollback when the new process dies immediately

Original code waited for `ActiveState=active`. With `Type=simple` that is true at
spawn, so a crash or a restart loop could be reported as "Service restarted".

Now (`service::wait_healthy` + `update::run`): after stopping, swapping and
`systemctl start`, the code samples the unit for 8 s and requires (a) no increase
of `NRestarts` over the pre-start baseline, (b) not `failed`, (c) `ActiveState=active`
with `MainPID != 0`, and (d) the *same* PID for the whole window. On any failure it
restores `nico.prev`, starts it, and applies the same health check to the old
binary; the operator is told either "v0.2.0 is running again" or "the old binary
did not come back either", plus the backup path. Exit code is `1` in both cases.

Regression coverage: `NRestarts` parsing (unit test), the unit's
`RestartPreventExitStatus=17` (unit test), update success + tampered archive
(integration, mocked release). A real crash-loop needs a broken binary or a real
systemd host — **pending**.

## 3. Installer failure/interruption after stopping the service

Two changes. First, ordering: the candidate binary is staged and smoke-tested
**before** the running service is stopped, so a wrong or broken release never
interrupts a working service at all, and the outage window is reduced to the
backup copy plus the atomic rename. Second, a single `EXIT HUP INT TERM` trap is
installed before anything can fail: if the service was stopped and not restarted
yet, it is started again — whether the script died on a copy error, a rename error
or Ctrl-C. The previous binary is kept as `nico.prev`.

Executed: `scripts/test-install.sh` scenario 12 asserts that a release whose binary
reports the wrong version is refused, nothing is installed, and the fake
`systemctl` log shows **no stop at all**; scenario 12b injects `SIGTERM` right
after `systemctl stop` and asserts that the log then shows `stop` followed by
`start`, i.e. the trap restored the service.

## 4. Freshness and ownership of the runtime document

The record now carries `boot_id` (`/proc/sys/kernel/random/boot_id`) and
`proc_start` (`/proc/<pid>/stat` field 22) alongside PID and timestamps.
`RuntimeState::is_live` requires all of: phase `!= stopped`, heartbeat younger than
90 s, same boot id, same process start time. Consequences:

- **SIGKILL**: no `finish()`; the record keeps phase `receiving` but its heartbeat
  ages out in ≤90 s and is then reported as `Last known`. Immediately after the
  kill, the PID check fails (process gone), so `Running` is not claimed either.
- **Abnormal exit**: same as above; a stale record cannot pass `owns_process`.
- **Machine reboot**: the boot id differs, so even a fresh-looking record from
  before the reboot is not live. `/proc` start times also cannot match across
  boots.
- **PID reuse**: the start time differs, so the record is not attributed to the
  new process.
- **Platforms without `/proc`** (macOS, Windows): neither check is possible;
  freshness alone stands in. This is stated in the code and in
  `known-limitations.md`; the supported service platform is Linux.

Regression coverage: stale heartbeat, other boot, reused PID, and a
"fresh timestamp but wrong identity" case in both `state` and `status` tests.

## 5. Configured / Authenticated / Connected / Authorized

`auth::model_credential` derives a state instead of a boolean:

| State | Meaning | Displayed as |
| --- | --- | --- |
| `Missing` | nothing stored, or reauthorization required | `Missing` (red) |
| `Stored` | a key/token exists; validity unproven | `Stored · unverified` (yellow) |
| `AccessToken {..}` | JWT/`expires_at` still in the future | `Authenticated · access valid 41m` (green) |
| `RefreshOnUse` | access token expired, refresh token present | `Access token expired · refreshes on next use` |
| `Reauthorize` | `reauth_required`, or no refresh path | `Reauthorization required` (red) |

`Owner` is `Authorized` only when a bound owner *and* a live authorized connection
exist (`ChannelView::Connected`); otherwise `Bound · unverified` or
`Authorization expired` (from the receiver's recorded failure). The status verdict
now says "needs setup" only when the workspace is missing or the credential
genuinely needs a login, so `Stored` no longer blocks the "all systems purring"
line. `doctor` uses the same vocabulary instead of "present".

Executed: `status` with a stored DeepSeek key prints `Stored · unverified` and
never `Authenticated`; an OpenAI file with an empty access token and a refresh
token reports `refresh-on-use` (both in `tests/product.rs`).

## 6. The 20-second runtime write

What the code actually did: `flush()` wrote whenever `dirty` was set, and
`polled()` set `dirty` — i.e. **one write plus two `fsync`s per successful poll**
(about once a second), not one per 20 s. That is a real defect, now fixed:

- phase changes (`starting`, `receiving`, `backoff`, `stopped`) are written
  immediately — they are rare and are what an operator watches for;
- poll progress and message timestamps are written at most once per 20 s;
- the file is replaced atomically (temp file + rename) but **without** `fsync`:
  the next start recreates it, so syncing twice a minute would be write
  amplification with no correctness gain;
- there is no timer thread and no periodic task: writes only happen when the
  receive loop has something to record.

Freshness budget: heartbeat ≤20 s, staleness threshold 90 s (4.5×), so a slow
long poll never makes a live receiver look dead. Executed: a test performs 50
consecutive polls and asserts the file was not rewritten, then changes the phase
and asserts it was.

## 7. Manual `serve`, service, duplicates, multi-instance

- One receiver per credential store: `ilink.lock` (flock) is taken before the
  endpoint is built. A second start exits with code **17** and a message naming
  the situation; the unit sets `RestartPreventExitStatus=17`, so systemd does not
  loop.
- `nico start` refuses when a *live foreground* receiver holds the lock (liveness
  from §4, so a stale record cannot block a legitimate start).
- `nico stop`/`restart` warn when a foreground receiver exists that systemd does
  not manage.
- Two workspaces sharing one state directory are rejected by the existing overlap
  check; two state directories are independent by construction.
- The workspace write lock (in-process mutex + `flock`) is unchanged and still
  serialises Awake/Dreaming write batches.

Executed: `tests/product.rs` spawns a receiver against a mock iLink, starts a
second one, and asserts exit code 17 and the message; `tests/binary_lifecycle.rs`
does the same with real signals (Unix-only).

## 8. Setup interruption, reconfiguration, owner rebinding, live config changes

- **Interruption**: the configuration is written atomically after each successful
  step; Ctrl-C leaves a consistent, resumable state and never touches an existing
  workspace, credential or owner binding without asking.
- **Reconfiguration**: every credential step offers "keep" first; the workspace
  step shows the current directory and defaults to keeping it.
- **Owner rebinding**: scanning a new QR replaces the owner, which is now stated
  explicitly ("This is a different WeChat account: it is now the only one…") and
  repeated in the summary (`Owner: Changed to the account that just scanned`). The
  owner id itself is never printed.
- **Live configuration changes**: `systemctl start` on an active unit is a no-op,
  so setup used to leave the old configuration running and still report the
  service as started. It now restarts an already-running service and verifies it,
  and if you choose "configure only" while a service is active it reports
  `Service: Running · restart required` instead of implying the change is live.
  `nico config set` already warned about a restart; that stays.

## 9. GitHub Actions, four targets, version consistency, artifacts, ordering

| Check | Result |
| --- | --- |
| CI: fmt, clippy, tests, release build, version consistency, installer harness, static-musl job with ELF dependency check | static: `.github/workflows/ci.yml` |
| Release triggers only on `v*.*.*` (or manual dispatch with a tag), verifies the tag against `Cargo.toml`, needs CI-equivalent checks | static |
| Four targets: x86_64/aarch64 linux-musl, x86_64/aarch64 darwin; each binary is executed (native or QEMU) before packaging | static |
| Packaging via `scripts/package.sh` (single implementation, member list printed) | executed (same script produced the local archives) |
| `SHA256SUMS` generated and verified with `sha256sum -c` before upload | static (workflow) / executed (`dist/SHA256SUMS` round-trip locally) |
| Permissions: `contents: read` by default, `contents: write` only in the publish job | static |
| Version single-sourced; `check-version.sh` rejects a mismatched tag | executed |
| Actual workflow run and release creation | **pending** (needs a push) |

Ordering defect found in the documentation (not in the workflow): the delivery
report listed the one-line install before creating the release, which cannot work
because the installer resolves `releases/latest`. Corrected in README
("Releasing"), in this record (§10) and in the handover steps.

## 10. Correct first-release and deployment order

1. `Cargo.toml` = `0.3.0`; CI green on `main`.
2. Push tag `v0.3.0`.
3. Release workflow: verify → build ×4 → smoke-run each binary → package →
   `SHA256SUMS` → GitHub Release. Nothing is installable before this completes.
4. New host: `curl … | bash` (installer resolves the new release), then the
   wizard.
5. Existing **v0.2.0** host: `curl … | bash -s -- --no-setup` (v0.2.0 has no
   `nico update`), then `nico setup` — it reuses the workspace, credentials and
   owner; the old binary is kept as `nico.prev`.
6. From v0.3.0 onwards: `nico update` (it also refuses to downgrade unless a
   version is named).

## 11. Credential leakage, uninstall boundaries, user data

- No secret is printed by `status`, `doctor`, `logs`, the installer or the
  updater; `status`/`doctor` print paths and states only. `quarantine show` prints
  a stored message body by design (local, private, opt-in).
- Credential directory stays `0700` with `0600` files; the unit contains no
  credentials; the workspace can never contain or be contained by it.
- Uninstall removes only a unit carrying Nico's marker, the binary it manages and
  a compatibility link that points at that binary. Data is kept by default.
- `--purge` now additionally refuses symlinked directories (checked with
  `symlink_metadata`), keeps all previous location rules (absolute, below home,
  not home/ancestor, not `.config`/`.local`/shared names, must look like a Nico
  workspace), prints the real paths and requires typing `delete`.
- Nothing in this review changed the on-disk format of workspaces, sessions,
  credentials or the Dreaming checkpoint.

## Defects fixed in this review

| # | Defect | Fix | Regression test |
| --- | --- | --- | --- |
| R1 | Unbounded gzip decompression in `extract_member` | 192 MiB cap | `a_gzip_bomb_is_refused_before_it_fills_memory` |
| R2 | Installer accepted symlink/device archive entries | entry-type check + regular-file check | harness scenario 13 |
| R3 | Installer left the service stopped on a failed upgrade | exit trap restarts it | harness scenario 12b |
| R4 | Installer smoke-tested after replacing; no `.prev` | candidate checked first, old binary kept | harness scenarios 3, 12 |
| R5 | Installer accepted a binary with the wrong version | version equality check | harness scenario 12 |
| R6 | `nico update` reported success for a crash-looping service | stable PID + unchanged `NRestarts` window, verified rollback | unit tests + integration update test |
| R7 | Duplicate receiver → systemd restart loop | exit code 17 + `RestartPreventExitStatus=17` | unit + two integration tests |
| R8 | Runtime record trusted any PID | boot id + process start time required | `state`/`status` unit tests |
| R9 | `status` called a stored key "Authenticated" | `ModelCredential` states | two integration tests |
| R10 | Owner said "Authorized" without a live authorization | `OwnerView` | `status` unit test |
| R11 | Runtime document written on every poll, twice fsynced | event-driven + 20 s throttle, no fsync | `routine_writes_are_throttled…` |
| R12 | Setup did not restart a running service after config changes | restart + verify, or `restart required` | static (needs systemd) |
| R13 | Owner rebinding during setup was silent | explicit notice + summary row | static |
| R14 | `--purge` could follow a symlinked directory | `symlink_metadata` check | `a_symlinked_directory_is_never_purged` |
| R15 | Documentation had install-before-release ordering | corrected in README/this record | — |
| R16 | A stale temp file from a crashed process could make a heartbeat write fail | the volatile writer replaces its own temp file | static (name is PID-scoped) |
| R17 | The installer stopped the service before validating the candidate | validation moved before the stop | harness scenarios 12/12b |

## Test and build results

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test`: **226 passed, 0 failed** (127 unit, 99 integration; two Unix-only
  suites skipped on this host). Before this review: 215.
- `sh scripts/test-install.sh`: **38 passed, 0 failed** (was 29).
- Static Linux builds re-verified after the fixes: x86_64 5,665,576 B and aarch64
  5,089,592 B, both `interpreter none`, `no PT_DYNAMIC`.
- Version consistency: `check-version.sh v0.3.0 <binary>` passes; a wrong tag is
  rejected.

## Real Linux acceptance

Performed on this host: static cross-builds for both Linux targets and their ELF
inspection; the full test suite and the installer harness; the update flow against
a mocked release including checksum failure.

Still **pending** on a real Linux host: systemd unit installation, start/stop/
restart/enable/linger, surviving logout, the crash-loop rollback path with a
genuinely broken binary, `journalctl` output, and the Linux RSS measurement.

## What still needs real credentials or the target VPS

1. DeepSeek/OpenAI requests with real keys (and a real ChatGPT device login).
2. A real WeChat QR login, owner binding, and one message in each direction.
3. `loginctl enable-linger` + logout/login, `nico status` afterwards.
4. One GitHub Actions run and one tagged release; then `install.sh` against the
   real release URL on a clean server.
5. v0.2.0 → v0.3.0 migration on the production host using the installer.

## Recommendation

The defects found were real but contained: none changed the agent loop, the
document format, the credential model or the Dreaming machinery, and each fix has
a regression test. The remaining risk is concentrated in the two places that
cannot be exercised here — a real systemd host and a real release — and both now
have deterministic health checks that fail closed (rollback, exit code 17, no
destructive fallback).

**Recommended: release v0.3.0 after one run of the release workflow and one
install on a real Linux host.** If either of those two steps fails, the failing
path is instrumented and a fix does not require design changes.

## Native continuation note

The later native Linux run found and fixed ASCII fallback suppression. Actual
GitHub Linux artifacts use static PIE: no interpreter or shared-library
`DT_NEEDED`, but `PT_DYNAMIC` is present. The former `check-elf.py` rejected
this legitimate format; it has now been corrected and tested and its strict verdict must not be confused with a
runtime shared-library dependency. See [acceptance.md](acceptance.md).

The final isolated real-manager test found and fixed a quoted `WorkingDirectory=`
that systemd rejected. Installation, lifecycle and a mock-release crash rollback
then passed; see the final continuation in [acceptance.md](acceptance.md).
