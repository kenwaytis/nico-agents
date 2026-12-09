## Nico Agents v0.5.0 — Skills & Procedural Learning

> **The model provides intelligence in the moment. Documents preserve intelligence across time.**

### Core Capabilities

1. **Standard Agent Skills — interoperable, progressively loaded skills.**
   Nico implements the open [Agent Skills specification](https://agentskills.io/specification) (`SKILL.md` with YAML 1.2 frontmatter plus optional `references/`, `scripts/`, `assets/`, and `CHANGELOG.md`) with bounded, alias-free YAML parsing, three-level progressive disclosure, whole-entry context budgeting (`context.skills_index_bytes`), context-trimming reload reminders, live reload without restarts, and explicit `/skill <name> [message]` activation in both `nico chat` and WeChat.
2. **Procedural Learning — acquire, refine, consolidate, specialize, and retire skills through Dreaming.**
   Dreaming now consolidates both declarative memory (`USER.md`, `MEMORY.md`) and procedural memory (`skills/`) from real tool outcomes, failures, and user feedback—creating new standard skills, refining existing ones, consolidating overlaps, specializing details into `references/` and `scripts/`, and recoverably archiving obsolete managed skills under `skills/.archived/`.
3. **Persistent Intelligence — learned capabilities survive restarts, upgrades, and model changes.**
   Every skill is a plain, portable directory on disk with no database, vector store, plugin daemon, or model fine-tuning. Skills learned with DeepSeek or OpenAI remain immediately usable across restarts, upgrades, provider switches, and other Agent Skills-compatible clients.

### Ownership, Safety & CLI

- **Managed vs. External Skills:** Autonomous skills live in `<workspace>/skills/` (enabled by default). External skills imported via `nico skills install <local-dir>` live in `<workspace>/imported-skills/` (disabled by default; symlinks rejected; scripts never executed on install). Optional read-only external directories (`[skills].extra_dirs`) are opt-in and never scanned by default. Enable/disable state persists outside the workspace in `<state>/skills-state.json` (`0600`), and cross-source conflicts follow deterministic precedence (`managed > imported > extra_dirs`) with clear diagnostics.
- **Explicit Security Boundary:** Runtime guardrails block `write`/`edit` on user-owned core docs, `sessions/`, `imported-skills/`, `extra_dirs`, and `<state>/`, confine Dreaming `write`/`edit` to `<workspace>`, and omit `web_search`/`web_fetch` in Dreaming. `allowed-tools` is parsed as metadata only and never grants permissions. Consistent with v0.4.0, `bash` remains available in both Awake and Dreaming for workspace operations and runs with the deploying OS account's privileges (`root` if deployed as root); external-action prohibitions for `bash` in Dreaming are guidance-enforced, not an OS sandbox.
- **CLI & 4-Language i18n:** Manage skills with `nico skills list|show|validate|install|enable|disable|remove|migrate` and inspect health with `nico doctor` in `en`, `zh-CN`, `zh-TW`, and `ja`.

### Upgrade & Migration

From v0.4.3+, run `nico update` (or `nico update --yes` for automation). Existing workspaces, user-owned `AGENTS.md`/`SOUL.md`/`DREAM.md`, credentials, and saved `[update]` release-source/mirror settings are preserved untouched. Legacy v0.2–v0.4 skills in `skills/` remain discoverable and can be upgraded safely with `nico skills migrate` (dry-run preview) and `nico skills migrate --apply` (originals backed up under `skills/.legacy-backup/`).

Each release archive contains the single `nico` binary for its platform. Check downloads against `SHA256SUMS`; both `install.sh` and `nico update` verify checksums automatically.

Documentation: [Skills Guide](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/SKILLS.md) · [English](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.md) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.zh-CN.md) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.zh-TW.md) · [日本語](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.ja.md)
