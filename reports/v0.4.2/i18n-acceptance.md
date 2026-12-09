# v0.4.2 — Internationalization Acceptance Record

Scope: interface localization (`en`, `zh-CN`, `zh-TW`, `ja`) across `install.sh`,
`nico setup`, the CLI, status/doctor, service management and runtime messages.
Nothing here claims a real WeChat login, a real model credential or a root
systemd host that was not available.

Evidence classes:

- **executed** — run in this environment, output checked.
- **executed (simulated)** — run against local fakes (`file://` releases, fake
  `systemctl`, mocked iLink/DeepSeek endpoints), which is how the existing
  installer and service suites already work.
- **pending** — needs the operator's hardware, credentials or a published release.

Environment of this run: Linux x86_64, Rust 1.96.0, Python 3 for the PTY and
installer harnesses. Root/systemd deployment acceptance needs a disposable VM.

## Catalogs and engine

| Check | Result | Evidence |
| --- | --- | --- |
| Four catalogs parse; every language has exactly the English key set | executed | `cargo test --lib i18n` (`every_language_has_exactly_the_english_keys`, `catalogs_parse`) |
| Placeholders match English; no empty translations; plural `.one`/`.other` pairs complete | executed | `cargo test --lib i18n` |
| Every key referenced from `src/` and `install.sh` exists; no unused keys | executed | `source_references_and_catalog_agree` |
| `install.sh` generated `[installer]` block equals the catalogs | executed | `installer_block_in_install_sh_matches_catalogs`, `python3 scripts/sync-installer-i18n.py --check` |
| Missing key falls back to English; a key absent everywhere never shows the raw key | executed | `interpolation_and_fallback`; `tests/i18n.rs` asserts no leaked keys/placeholders |
| No runtime download, no OS-locale detection, no external locale directory | static | `src/i18n.rs` (`include_str!`), `tests/i18n.rs` runs with `LC_ALL=zh_CN.UTF-8`/`LANG=ja_JP.UTF-8` and still gets English |

## Configuration and priority

| Check | Result | Evidence |
| --- | --- | --- |
| `--lang` > `NICO_LANG` > `config.toml` > `en` | executed | `tests/i18n.rs::priority_order_cli_env_config_default_and_persistence`, `english_is_default_and_priority_is_respected` |
| `nico config get/set language` persists, and the confirmation uses the new language immediately | executed | same test |
| Invalid stored language is reported even with `NICO_LANG` set, and can be repaired | executed | `invalid_stored_language_not_masked_by_env_and_repair_works` |
| `--help`, `config path`, `config set language` work with corrupt or incomplete config | executed | same test |
| Old config without `language` defaults to `en`; comments and unknown keys survive | executed | `upgrade_preserves_comments_unknown_keys_and_never_touches_workspace_docs` |

## Interface coverage

| Surface | Result | Evidence |
| --- | --- | --- |
| `--help` and per-command help in all four languages | executed | `main_surfaces_snapshot_in_all_four_languages` |
| `status`, `doctor`, `workspace`, `config`, non-interactive `setup` in all four languages | executed | same test |
| Interactive `nico setup` language prompt first, then the chosen language for every later step, in all four languages | executed | `interactive_pty_setup_prompts_language_first_for_fresh_install` (real Python PTYs) |
| CJK width, alignment, `--ascii`, `NO_COLOR`, narrow `COLUMNS`, `LC_ALL=C` | executed | `cjk_display_width_ascii_no_color_narrow_and_c_locale`; manual `status`/`doctor` inspection at `COLUMNS=50/52` |
| `status --json` and `doctor --json` are byte-identical across languages | executed | `machine_readable_json_is_invariant_across_all_languages` |
| Language change never edits workspace documents, credentials or sessions | executed | `upgrade_preserves_comments_unknown_keys_and_never_touches_workspace_docs` |

## Installer

`sh scripts/test-install.sh` — 86 installer assertions plus 12 i18n assertions,
all passing against a local `file://` release and a fake `systemctl`.

| Scenario | Result |
| --- | --- |
| `--lang zh-CN`, `--lang=zh-TW`, `NICO_LANG=ja` translate installer output | executed (simulated) |
| `--lang` with `--no-setup` persists via the Rust CLI; `NICO_LANG` with `--no-setup` stays process-local | executed (simulated) |
| Upgrade reuses the `config.toml` language and keeps comments | executed (simulated) |
| `curl \| sh` under a real PTY: language prompt is the first output, reads `/dev/tty`, piped stdin is not consumed, choice reaches `nico setup` without a second prompt | executed (real PTY; fake release) |
| Legacy binary without `--lang` installs cleanly and the installer warns instead of failing | executed (simulated) |
| Existing installer behaviour: checksum verification, version selection, rollback, PATH detection, root/non-root, foreign binaries, service stop/start | executed (simulated; unchanged, 86 assertions) |

## Footprint

Measured with `python3 scripts/measure.py`, three interleaved runs of the
`v0.4.1` `HEAD` build and the `v0.4.2` build on the same Linux host
(unstripped release binaries, mocked iLink/DeepSeek):

| Metric | v0.4.1 | v0.4.2 | Change |
| --- | --- | --- | --- |
| Release binary | 9,028,192 B | 9,713,808 B | +685,616 B (+7.6 %) |
| Idle RSS (`serve`) | 7,260 KiB (median) | 8,428 KiB (median) | +1,168 KiB |
| RSS while answering | 7,464 KiB | 8,480 KiB | +1,016 KiB |
| RSS of one Dreaming run | 7,332 KiB | 8,588 KiB | +1,256 KiB |
| Idle CPU | 0.0 s | 0.0 s | unchanged |
| CLI `--help` wall time (median of 72/61 interleaved samples) | 1.8 ms | 2.9 ms | +1.1 ms |

The catalogs are embedded as UTF-8 text (216 KiB across four languages); only the
selected language and English fallback are parsed, on first use. That is the
incremental cost against the <50 MB idle target.

## Not executed here

| Item | Why |
| --- | --- |
| Root/service systemd acceptance (`scripts/acceptance-systemd.sh`) | needs root and a disposable systemd host; this environment runs as an ordinary user. The mocked service paths and the unit/marker invariants are covered by `scripts/test-install.sh` and the service tests. |
| Static musl build and ELF check | the musl target is installed but `x86_64-linux-musl-gcc` is not; CI installs `musl-tools` for this job. |
| Real WeChat QR login and a real model request in each language | needs the operator's credentials; mocked provider tests cover the code paths. |
| Published release download over HTTPS | needs the tag to be published; the installer is exercised against `file://` releases. |
