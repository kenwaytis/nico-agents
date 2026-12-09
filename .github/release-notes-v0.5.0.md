## Nico Agents v0.5.0 — Skills & Procedural Learning

- **Standard Agent Skills as procedural memory.** Nico now supports the open
  [Agent Skills specification](https://agentskills.io/specification) (`SKILL.md`
  with YAML frontmatter plus optional `references/`, `scripts/`, `assets/`, and
  `CHANGELOG.md`) with real YAML 1.2 parsing, progressive disclosure, whole-entry
  context budgeting, live reload without restarts, and context-trimming reload
  reminders.
- **Dreaming procedural learning loop.** Dreaming now consolidates both
  declarative memory (`USER.md`, `MEMORY.md`) and procedural memory (`skills/`),
  acquiring, refining, consolidating, specializing, and recoverably archiving
  (`skills/.archived/`) skills from real tool outcomes and user feedback—without
  databases, vector stores, or fine-tuning.
- **Safe ownership, explicit activation & CLI.** Autonomous skills live in
  `skills/` (enabled by default); external skills installed via
  `nico skills install <local-dir>` live read-only in `imported-skills/`
  (disabled by default, never executing scripts on install, rejecting symlinks).
  Manage everything with `nico skills list|show|validate|install|enable|disable|remove|migrate`,
  or invoke an enabled skill directly with `/skill <name> [message]` in `nico chat`
  and WeChat. All new UI and `nico doctor` checks are localized in `en`, `zh-CN`,
  `zh-TW`, and `ja`.

### Upgrade & Migration

From v0.4.3+, run `nico update` (or `nico update --yes` for automation).
Existing workspaces, user-owned `AGENTS.md`/`SOUL.md`/`DREAM.md`, credentials,
and release-source settings are preserved untouched. Legacy v0.2–v0.4 skills in
`skills/` remain discoverable and can be upgraded safely with
`nico skills migrate` (dry-run preview) and `nico skills migrate --apply`
(backups kept in `skills/.legacy-backup/`).

Documentation: [Skills Guide](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/SKILLS.md) · [English](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.md) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.zh-CN.md) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.zh-TW.md) · [日本語](https://github.com/kenwaytis/nico-agents/blob/v0.5.0/README.ja.md)
