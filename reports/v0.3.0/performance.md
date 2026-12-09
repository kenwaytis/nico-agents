# v0.3.0 — Performance and resource use

The question this phase had to answer: does the product surface (CLI, art,
setup, service, status, updater) cost anything while Nico is running? The short
answer is no — the growth is in the binary, not in the resident process — but the
measurements below are split by platform because this development host is not the
target host, and mixing the two would be dishonest.

## What was measured, and how

| Measurement | Method | Platform |
| --- | --- | --- |
| Static Linux binary | `cargo zigbuild --release --target {x86_64,aarch64}-unknown-linux-musl`, then `scripts/check-elf.py` (no `PT_INTERP` or `DT_NEEDED`; static PIE may have `PT_DYNAMIC`) | cross-built on the development host |
| Release archive | `scripts/package.sh <target> <binary> dist` (`tar -czf`, member list `nico`, `QUICKSTART.md`) | same |
| Windows binary | `cargo build --release` with the same toolchain for v0.2.0 and v0.3.0 | development host |
| RSS / CPU / startup | `scripts/measure.py` (mock iLink + mock model; `tasklist` for RSS, `Get-Process.CPU` for CPU), one run per version | development host (Windows) |

`scripts/measure.py` is committed, so the numbers can be reproduced:

```sh
cargo build --release
python scripts/measure.py --binary target/release/nico-agents.exe --json out.json
```

## Binary and archive size (same toolchain, both versions)

| Artifact | v0.2.0 | v0.3.0 | Change |
| --- | --- | --- | --- |
| Linux x86_64, static musl | 5,099,648 B (4.86 MiB) | 5,665,576 B (5.40 MiB) | +565,928 B (+11.1 %) |
| Linux aarch64, static musl | not built | 5,089,592 B (4.85 MiB) | — |
| `nico-agents-x86_64-unknown-linux-musl.tar.gz` | 2,357,142 B (2.25 MiB) | 2,628,195 B (2.51 MiB) | +271,053 B (+11.5 %) |
| `nico-agents-aarch64-unknown-linux-musl.tar.gz` | — | 2,468,090 B (2.35 MiB) | — |
| Windows x86_64 (development build) | 10,404,864 B (9.92 MiB) | 11,135,488 B (10.62 MiB) | +730,624 B (+7.0 %) |

Where the ~564 KB went (measured by removing pieces, not guessed):

| Piece | Approximate cost |
| --- | --- |
| `flate2` + `miniz_oxide` (for `nico update`) | ~120 KB |
| New modules: setup, doctor, status, service, update, uninstall, install, configure, prompt, ux, cli | ~250 KB |
| Compiled character art (19 + 6 × 11 lines) and help text | ~30 KB |
| Everything else: code moved, not added | remainder |

The measured static binary had no interpreter or dynamic section; static PIE can have a dynamic section without shared-library dependencies. Neither form needs libc,
libssl or libgcc dependency at run time — the property that makes the one-line
install work on a bare server.

## Resident footprint

v0.2.0 cannot be measured on this host: its `auth::write_private` fsyncs a
directory, which Windows rejects with `Access denied (os error 5)`, so `serve`
exits immediately (see `reports/v0.3.0/known-limitations.md`; the same call is
now `#[cfg(unix)]`, which is why v0.3.0 runs here). Any v0.2.0 comparison of
resident memory would therefore have to come from the v0.2.0 Linux soak, which
used a different host and kernel.

| Metric | v0.2.0 | v0.3.0 (this host, Windows) | Comparable? |
| --- | --- | --- | --- |
| Idle RSS (`serve`, no traffic) | 6.5 MB (Linux, v0.2 soak) | 7.86 MiB (8,048 KB) | no — different OS |
| Peak RSS while answering a message | 6.5 MB (Linux, v0.2 soak) | 8.26 MiB (8,460 KB) | no — different OS |
| RSS of one `dream --force` run | 6.2–6.5 MB (Linux, v0.2 acceptance) | 7.91 MiB (8,096 KB) | no — different OS |
| Idle CPU | 0.07 % over 120 s (Linux soak) | 0.031 s over 4.3 s (≈0.7 %, includes startup) | no — different window |
| CLI start (`nico` with no arguments), median of 15 | 9.5 ms | 8.7 ms | **yes** — same host, same method |

Interpretation, stated plainly:

- The only same-host comparison is CLI startup, and it did **not** regress
  (9.5 → 8.7 ms); the larger binary is not slower to start.
- The RSS numbers are from different operating systems and kernels, so they
  cannot prove the resident footprint stayed flat on Linux. What can be said from
  the code: `serve` does not initialise the CLI layers (no prompt, no art, no
  spinner, no configuration editing), the art is static text rather than a
  runtime render, the only new work in the receive loop is a small JSON write
  throttled to one per 20 s, and the Dreaming path is unchanged. A Linux
  measurement is the next acceptance step (`scripts/soak.py` on the target host,
  which reports RSS the same way the v0.2.0 numbers were produced).
- If the Linux idle number turns out to grow by more than ~1 MB, the first place
  to look is the runtime status document and the larger text/string tables, both
  of which are bounded and small.

## Setup and CLI cost

`nico setup` is interactive and one-shot; it starts no background work. It makes
at most one real model request (only with explicit consent), one QR login if
WeChat is chosen, and one systemd start. The spinner runs on a thread that exits
with the operation and is a no-op when stdout is not a terminal.

`nico status` reads systemd properties, the runtime document, the credential
directory and the Dreaming checkpoint, then exits: no network, no daemon, no IPC.
`nico doctor` adds directory probes; `--network` adds exactly one model request.

## Verdict

- Distribution cost: +546 KB static binary, +259 KB archive. Accepted: it buys
  the installer, the updater, the service lifecycle and the diagnostic commands.
- Runtime cost: no measurable CLI startup regression; no new background tasks,
  threads or polls in `serve`; a Linux RSS measurement is still outstanding.

Per the project's own rule, no number in the README is used unless it was
measured; the README labels the cross-platform numbers as such.

## Native Linux continuation (2026-12-09)

Same x86_64 Arch host, Rust 1.96.0, musl target and local C compiler; v0.2.0
commit `8f288d6`, v0.3.0 based on `f35b9f1` with ASCII fallback fix. Both are
static-PIE, locally built with locked dependencies. `scripts/measure.py` uses
mock iLink and mock model responses, one short run per version; numbers are
indicative, not a soak or production workload. Archive sizes are local packages,
not published artifacts.

| Metric | v0.2.0 | v0.3.0 |
| --- | ---: | ---: |
| Binary bytes | 6,680,744 | 7,387,592 |
| Archive bytes | 2,763,127 | 3,076,575 |
| Bare CLI median (15 samples) | 1.4 ms | 3.6 ms |
| Idle RSS | 4,012 KiB | 4,544 KiB |
| Message RSS | 4,028 KiB | 4,628 KiB |
| Dream RSS | 4,116 KiB | 4,716 KiB |
| CPU time in short mixed window | 0.00 s | 0.00 s |
| State write frequency | not measured | not measured |
| Thread count | not measured | not measured |

The CPU window is too short and includes message handling, so it is **not** a
valid idle CPU percentage. CLI bare invocation is not functionally identical:
v0.2 prints an error while v0.3 prints help. The mock server emitted BrokenPipe
on receiver shutdown after successful response measurements. Raw records:
[0.2](evidence/linux/measure-v020-musl.json),
[0.3](evidence/linux/measure-v030-musl.json). Static PIE may contain `PT_DYNAMIC` without external dependencies.
