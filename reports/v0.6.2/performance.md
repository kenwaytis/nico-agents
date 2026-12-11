# v0.6.2 — performance comparison with v0.6.1

## Method

- Host: the development Linux host (`x86_64`), same toolchain and profile
  (`--release`) for both versions.
- v0.6.1: clean worktree at tag `d672dc7` (`git worktree add /tmp/nico-v061 d672dc7`).
- v0.6.2: the working tree described in `CHANGELOG.md`.
- `python3 scripts/measure.py --binary <path> --label <version>` (the script mocks
  iLink and DeepSeek, then reports binary size, idle RSS, RSS while answering a
  message, Dreaming RSS, idle CPU over a 4.2 s window and CLI startup).
- Three runs per version were used to estimate measurement noise; the numbers
  below are the final run, whose JSON is saved as `measure-v061.json` and
  `measure-v062.json`. The run-to-run spread for the *same* binary was about
  ±0.5 MiB RSS and ±4 ms startup, which is larger than any difference between the
  two versions.
- One-shot CLI RSS/time was measured separately with `fork`/`wait4`
  (`ru_maxrss`) and a median of 7–15 runs.

## Results

Both versions were rebuilt from scratch in separate target directories with the
same toolchain (`rustc 1.100.1`) before measuring. Alternating runs (3 pairs, both
directions) show overlapping distributions; the table gives the measured range and
median. `measure-v061.json` / `measure-v062.json` hold one representative run of
each final binary.

| Metric | v0.6.1 | v0.6.2 | Change |
| --- | --- | --- | --- |
| Release binary (x86_64, dynamic) | 12,373,400 B | 12,199,664 B | −173,736 B (−1.40 %) |
| Release archive (tar.gz, same member name) | 4,637,308 B | 4,539,610 B | −97,698 B (−2.11 %) |
| Idle RSS (`nico serve`, mocked channel) | 8,968–9,464 KiB (median 9,180) | 9,376–9,760 KiB (median 9,392) | +~0.2 MiB (+2.3 %) on medians |
| RSS while answering a message | 9,224–9,720 KiB (median 9,372) | 9,528–9,924 KiB (median 9,544) | +~0.17 MiB (+1.8 %) |
| RSS of one Dreaming run | 9,296–9,500 KiB (median 9,324) | 9,396–9,760 KiB (median 9,680) | +~0.35 MiB (+3.8 %) |
| Idle CPU (4.2 s window) | 0.000 s | 0.000 s | unchanged |
| CLI start (`nico`, median of 15) | 3.5–7.7 ms | 7.5–7.6 ms | unchanged (bimodal page-cache effect; same range) |
| Peak RSS, `nico status` | 8,268 KiB | 8,268 KiB | unchanged |
| Peak RSS, offline `nico doctor` | 8,272 KiB | 8,096 KiB | slightly lower |
| Offline `doctor` wall time | 28.5 ms | 32.0 ms | +3.5 ms from the per-role effort checks |

The idle/answering/Dreaming medians are a few hundred KiB higher while the binary
itself is 1.4 % smaller. The likely cause is page residency rather than a leak: the
four locale catalogs grew by ~260 keys (the English catalog is parsed at startup by
`serve`), and the changed code layout touches different file-backed pages at
startup. At the 50 MB idle target this difference is immaterial, and the ranges of
the two versions overlap.

## Why the resident footprint is bounded

- No new thread, timer, process, daemon, socket or cache was added.
- The numbered model snapshot used by `/model` lives in a `Mutex` inside the
  running receiver and only holds a small list after the operator uses the
  command; before that it is `None`.
- The background catalog refresher re-reads `config.toml` once per cycle (hourly)
  instead of holding a frozen provider list; it refreshes only the providers the
  roles resolve to, and their existing TTL/failure backoff prevents extra traffic.
- Configuration writes are serialized by a tiny `.lock` file; it is opened only
  during a change and never read as data.
- `nico status`, `nico config` and offline `nico doctor` resolve capabilities
  from the local catalog cache only; they still perform no network I/O.
