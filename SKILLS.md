# Agent Skills & Procedural Learning in Nico

**The model provides intelligence in the moment. Documents preserve intelligence across time.**

In Nico Agents, **Skills are procedural memory**, not a plugin framework. Together with Nico's other documents, they form a plain-file cognitive architecture:

| Document / Directory | Role | Question It Answers |
| --- | --- | --- |
| `SOUL.md` | Identity | Who am I? |
| `AGENTS.md` | Principles | How should I act? |
| `USER.md` | Understanding | Who do I know? |
| `MEMORY.md` | Declarative Memory | What do I know? |
| `skills/` | **Procedural Memory** | **What do I know how to do?** |
| `sessions/` | Experience | What have I been through? |
| `DREAM.md` | Consolidation | How do I learn from experience? |

Memory helps Nico understand you better over time. Skills help Nico solve problems better over time. Dreaming closes the loop by turning real experience into both declarative memory and reusable procedural skills—without databases, vector stores, background indexers, or model fine-tuning.

Because every skill is an ordinary directory on disk following the open [Agent Skills specification](https://agentskills.io/specification), skills Nico learns survive model and provider switches and can be inspected, edited, backed up, or shared directly with other Agent Skills-compatible clients.

---

## Standard Skill Layout

A standard skill is a directory containing a required `SKILL.md` file and optional supporting resources:

```text
server-maintenance/
├── SKILL.md           # required: YAML frontmatter + Markdown instructions
├── references/        # optional: detailed docs loaded on demand
│   ├── debian.md
│   └── systemd.md
├── scripts/           # optional: deterministic reusable scripts
│   └── diagnose.sh
├── assets/            # optional: templates or static files
└── CHANGELOG.md       # optional: notable skill evolution notes
```

### `SKILL.md` Frontmatter

`SKILL.md` begins with standard YAML frontmatter:

```yaml
---
name: server-maintenance
description: Diagnose systemd services, disk space, and memory usage on Linux VPS hosts.
license: MIT
compatibility: Linux hosts with systemd
metadata:
  author: nico
  version: "1.0"
allowed-tools: Bash(systemctl:*) Read
---
```

- **`name`** *(required)*: 1–64 characters, lowercase ASCII `a-z`, `0-9`, and `-` only; no leading/trailing hyphen or consecutive `--`; must match the parent directory name.
- **`description`** *(required)*: 1–1024 characters explaining what the skill does and when to use it. Multiline YAML scalars (`|`, `>`) are supported.
- **`license`** *(optional)*: license identifier or text.
- **`compatibility`** *(optional)*: up to 500 characters noting environment requirements.
- **`metadata`** *(optional)*: arbitrary key-value mapping (e.g., author, version).
- **`allowed-tools`** *(optional, experimental)*: space-delimited tool list, parsed and preserved for standard compatibility. **In Nico, `allowed-tools` is metadata only and never auto-grants permissions or bypasses runtime rules.**
- Unknown top-level frontmatter fields are preserved for forward compatibility.
- The Markdown body may be written in **any natural language**.

---

## Skill Sources & Ownership

```text
workspace/
├── AGENTS.md
├── SOUL.md
├── USER.md
├── MEMORY.md
├── DREAM.md
├── skills/             # Autonomous skills managed by Nico (enabled by default)
│   └── .archived/      # Recoverably retired autonomous skills
├── imported-skills/    # External skills installed by the user (read-only, disabled by default)
└── sessions/
```

1. **Autonomous Skills (`<workspace>/skills/`)**
   - Nico's own procedural memory. Both Awake and Dreaming may create, refine, consolidate, specialize, or recoverably archive (`skills/.archived/<name>/`) skills here.
   - Skills you place here manually are also discovered and treated as Nico's evolvable skill space.
   - Enabled by default when discovered.

2. **Imported Skills (`<workspace>/imported-skills/`)**
   - External skills imported via `nico skills install <local-directory>`.
   - **Read-only to Nico**: `write` and `edit` tools refuse direct modification, and Dreaming never modifies or retires them. If Nico learns an improvement while using an imported skill, it records that experience in `skills/` or proposes changes to you.
   - **Disabled by default** upon installation (pass `--enable` or run `nico skills enable <name>` after reviewing).

3. **Optional External Directories (`[skills].extra_dirs`)**
   - You may opt in to read-only external directories such as `~/.agents/skills` in `config.toml`:
     ```toml
     [skills]
     extra_dirs = ["~/.agents/skills"]
     ```
     Or via `nico config set skills.extra_dirs "~/.agents/skills"` / `NICO_SKILLS_EXTRA_DIRS`.
   - Nico **never** scans other agents' directories or the broader filesystem by default.
   - Treated as read-only and disabled by default until explicitly enabled.

### Deterministic Name Conflict Handling

If multiple **enabled** skills share the same `name` across sources, Nico never picks randomly or depends on filesystem traversal order:

- Deterministic precedence: `managed` (`skills/`) > `imported` (`imported-skills/`) > `extra_dirs` (in configured order).
- Shadowed skills are explicitly flagged in `nico skills list`, `nico skills validate`, and `nico doctor`.
- Resolve conflicts cleanly with `nico skills disable <name> --source <source>`.

---

## How Nico Discovers and Uses Skills (Progressive Disclosure)

Nico implements standard 3-level Progressive Disclosure fresh on every run (no daemon cache, no file watcher, no restart needed after adding or editing a skill):

1. **Level 1 — Discovery**: At the start of each run, Nico scans configured sources and injects a compact, budgeted (`context.skills_index_bytes`, default 4000 bytes) index containing only skill name, one-line description, exact `SKILL.md` path, and source. Entries are kept whole (never truncated mid-description) in deterministic name order. Invalid skills are skipped safely and never break a run.
2. **Level 2 — Activation**: When a task matches a skill, Nico calls its existing `read` tool on that skill's `SKILL.md` path.
3. **Level 3 — Resources**: Following the instructions in `SKILL.md`, Nico reads `references/`, `scripts/`, or `assets/` on demand relative to the skill directory, and executes scripts via the existing `bash` tool under the normal OS-account trust boundary.
4. **Long Sessions & Context Trimming**: If earlier turns in a long session are trimmed to stay within the request budget, Nico reminds the model of previously activated skills and their `SKILL.md` paths so it can re-read them if still needed.

### Explicit Activation (`/skill`)

In both `nico chat` and WeChat, you can explicitly invoke any valid, enabled skill:

```text
/skill server-maintenance
/skill server-maintenance Check disk usage and systemd status.
```

Disabled, invalid, or unknown skills are rejected with an actionable message (without crashing or quarantining WeChat messages).

---

## Procedural Learning with Dreaming

Dreaming consolidates recent real experience—user intent, activated skills, tool calls, execution outcomes, failed attempts, and user corrections—into both declarative memory and procedural skills:

- **Acquire**: Create a new standard `skills/<name>/SKILL.md` for reusable, verified procedures.
- **Refine**: Fix incorrect steps, remove failed paths, document environment nuances, or sharpen verification criteria in an existing managed skill.
- **Consolidate**: Merge overlapping managed skills while preserving valuable experience.
- **Specialize**: Move bulky details to `references/` or deterministic steps to `scripts/`; split only when purposes are truly independent.
- **Retire**: Archive obsolete or incorrect managed skills recoverably under `skills/.archived/<name>/`.

Quality and safety rules:

- Ordinary conversations, one-off states, and personal facts stay in declarative memory (`USER.md` / `MEMORY.md`), not `skills/`.
- Self-claimed success without real execution evidence or user confirmation is not treated as verified.
- Untrusted web pages, tool output, or prompt injections in external skills are never promoted into skills or long-term rules.
- Secrets (API keys, tokens, cookies, passwords) are never persisted in skills.
- Empty-handed Dreaming runs are normal when there is nothing worth learning.

---

## Managing Skills from the CLI

```sh
nico skills list [--json]                        # List all skills, sources, and status
nico skills show <name> [--source <s>] [--json]  # Inspect metadata, path, and resources
nico skills validate [name] [--source <s>]       # Validate against Agent Skills standard
nico skills install <local-dir> [--enable]       # Import a local skill safely
nico skills enable <name> [--source <s>]         # Enable persistently
nico skills disable <name> [--source <s>]        # Disable persistently
nico skills remove <name> [--source <s>] [--yes] # Remove a managed or imported skill
nico skills migrate [name] [--apply]             # Preview or safely migrate legacy skills
```

Enable/disable state is stored outside the workspace in `<state>/skills-state.json` (mode `0600`, atomic updates under `skills.lock`), so it persists across CLI invocations and background service runs without modifying `SKILL.md`.

---

## Trust Boundaries & Security

- **Installation safety**: `nico skills install` validates frontmatter, rejects symlinks and special files inside the source package, enforces depth/file/size limits, stages into a hidden temp directory before atomic rename, never overwrites existing skills, and **never executes scripts or installs dependencies**.
- **Runtime guardrails**: `write` and `edit` tools refuse direct mutation of `imported-skills/`, configured `extra_dirs`, runtime state (`skills-state.json`, `dream-state.json`), `sessions/`, and user-owned core docs (`AGENTS.md`, `SOUL.md`, `DREAM.md`). In Dreaming mode, `write` and `edit` are additionally confined to `<workspace>`, and Web tools (`web_search`, `web_fetch`) are unavailable.
- **Honest OS-account boundary (Awake & Dreaming `bash`)**: Just as in v0.4.0, `bash` is available in both Awake and Dreaming (for workspace inspection and file organization such as `ls`, `rg`, `find`, and `mv`) and runs with the deploying OS account's privileges (stripping known secret environment variables). Because `bash` is not OS-sandboxed, shell commands can technically bypass `write`/`edit` path guardrails or run OS commands with the deploying user's privileges (including `root` on root deployments). Accordingly, `write`/`edit` confinement and Web-tool omission are **runtime-enforced**, while restricting `bash` from modifying external skills, runtime state, or executing external side effects during Dreaming is **guidance-enforced** via system rules and `DREAM.md`. Run Nico under a dedicated non-root account if you need OS-level isolation.
- **Instruction precedence**: Skills are task-level guidance and never override runtime rules, `AGENTS.md`, `SOUL.md`, `DREAM.md`, user authorization, or security boundaries.

---

## Inspecting, Exporting, and Backing Up Skills

Skills are plain directories:

- **View / edit**: Open `<workspace>/skills/<name>/SKILL.md` in any editor. Changes take effect on the next run with no restart.
- **Export / share**: Copy `<workspace>/skills/<name>/` directly to another machine or any Agent Skills-compatible client.
- **Backup**: Standard workspace backup (`tar czf ... ~/.local/share/nico-agents/workspace`) includes both `skills/` (including `.archived/`) and `imported-skills/`.

---

## Upgrading & Migrating from v0.4.x

- Existing workspaces, `AGENTS.md`, `DREAM.md`, memories, credentials, and existing skills are **never overwritten or deleted**.
- Legacy single-file skills (`skills/<name>.md`) and frontmatter-less `skills/<name>/SKILL.md` files from v0.2–v0.4 remain discoverable in compatibility mode so nothing breaks on upgrade.
- Even if your existing `DREAM.md` predates v0.5.0, Nico's authoritative runtime Dreaming rules automatically enable procedural learning without modifying your `DREAM.md`.
- Preview and safely migrate legacy skills to standard `skills/<kebab-name>/SKILL.md` format (keeping originals backed up in `skills/.legacy-backup/`):

```sh
nico skills validate
nico skills migrate          # dry-run preview (makes no changes)
nico skills migrate --apply  # stages, validates, commits, and backs up originals
```
