## Nico Agents v0.4.2 — Internationalization & Localization

Full lifecycle localization in **English (`en`)**, **简体中文 (`zh-CN`)**, **繁體中文 (`zh-TW`)**, and **日本語 (`ja`)** across the installer, setup wizard, CLI, diagnostics, service management, and runtime user messages.

### Highlights

- **First-step installer language selector (`install.sh`)**: on fresh interactive installs (`curl | bash`), chooses language from `/dev/tty` first without consuming piped script bytes, skips cleanly without a controlling TTY or `--no-setup`, supports `--lang`, `--lang=`, and `NICO_LANG`, reuses existing `config.toml` language on upgrade, and stays compatible with legacy binaries lacking `--lang`.
- **Single-source embedded catalogs (`locales/*.toml`, `src/i18n.rs`)**: zero external translation directories and zero heavy i18n dependencies; `[installer]` strings sync into `install.sh` via `scripts/sync-installer-i18n.py` and are checked in CI.
- **Language configuration & priority**: `--lang <code>` > `NICO_LANG` > `config.toml` `language` > `en` (OS locale is never auto-selected). Transient overrides never mutate `config.toml`; `nico config set language <code>` persists and responds immediately in the new language.
- **CJK terminal alignment**: status cards, setup summaries, and `doctor` diagnostics align columns by display width (`ux::display_width`) while preserving `--no-color`, `NO_COLOR`, `--ascii`, narrow terminals, and `LC_ALL=C`.
- **Strict boundaries**: workspace documents (`AGENTS.md`, `SOUL.md`, `USER.md`, `MEMORY.md`, `DREAM.md`), sessions, agent replies, `status --json`, `doctor --json`, paths, exit codes, and systemd units remain invariant across languages.
- **Multilingual READMEs**: [README.md](https://github.com/kenwaytis/nico-agents/blob/main/README.md) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/main/README.zh-CN.md) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/main/README.zh-TW.md) · [日本語](https://github.com/kenwaytis/nico-agents/blob/main/README.ja.md).
