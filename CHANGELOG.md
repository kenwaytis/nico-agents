# Changelog

Notable changes to Nico Agents, in the spirit of Keep a Changelog. Nico is a
personal agent rather than a library, so the version line records phases: a minor
version may change behaviour, and such changes are listed explicitly.

## [0.6.2] — 2026-12-11 · Model Selection & Reasoning Control

Turns model choice and reasoning effort into a **Runtime Control Plane**: the model
and thinking strength an operator picks are written atomically, resolved against
the provider's own catalog for each role, sent correctly on the wire, and
switchable while Nico is running — from the CLI, a terminal chat or WeChat —
without a model call, a restart, or a new session. Zero new dependencies, zero
databases, no new providers.

### Added

- **`nico model` and `nico effort` (`src/modelctl.rs`, `src/cli.rs`)**:
  - `nico model` / `nico model --role dream|compaction` choose interactively
    (provider with credential status, the live catalog with display name, context
    size, vision and native effort levels, the current selection, manual model ID,
    automatic catalog refresh, and restoring inheritance for Dreaming/Compaction).
    `--json` prints the resolved state of every role.
  - `nico model set <provider>/<model> [--effort <level>] [--role ...]` writes
    provider, model and effort as **one validated atomic change**;
    `nico model inherit --role dream|compaction` removes the overrides.
  - `nico effort [<level>|auto] [--role ...] [--json]` inspects or changes the
    reasoning effort, with an interactive picker when a terminal is present.
  - `nico models` keeps its full behavior (catalog query and refresh); the old
    `model` alias now belongs to the selection command.
- **Runtime slash commands (`src/modelctl.rs`, `src/ilink.rs`, `src/cli.rs`)**:
  `/model`, `/model <number>`, `/model <provider>/<model>`, `/effort`,
  `/effort <level>` and `/effort auto` are parsed by the runtime itself in both
  WeChat and interactive terminal chat. They never call a model, never write a
  session document (so they cannot pollute conversation history or Dreaming
  experience), still work when the current model is unavailable or out of quota,
  and only the authorized WeChat owner can use them. Numbered choices are bound to
  the list snapshot the operator actually saw. Changes persist in `config.toml`.
- **Unified effort resolution (`src/effort.rs`)** separating the configured value
  (default `auto`), what the provider advertises (levels / not adjustable /
  unknown), the resulting status, and the value actually sent. Levels are never
  hard-coded: any level a catalog lists is accepted, including ones released after
  this binary. `auto` omits the protocol field so the provider applies its own
  policy; an inherited effort that does not apply to the target model is never
  forwarded (with a diagnosis and fix instead).
- **Provider reasoning requests**:
  - DeepSeek Chat Completions: `none` maps to `thinking: {type: "disabled"}`;
    explicit levels send `thinking: {type: "enabled"}` plus `reasoning_effort`
    (documented `low`/`high`/`max`, and any future level the catalog lists);
    `auto` sends neither, preserving the provider default. Reasoning history is
    passed back when thinking with tools requires it and dropped when thinking is
    switched off; an unfinished tool call is closed with an explicit placeholder
    for that request only.
  - OpenAI ChatGPT/Codex: `reasoning.effort` is sent only for a level the Codex
    model catalog lists for that model; `auto` omits it. OAuth, streaming,
    encrypted reasoning, tool calls and retries are unchanged.
  - Awake, Dreaming, Compaction, `setup` credential verification and
    `nico doctor --network` all go through the same request path.
- **Display and diagnostics**: `nico status` shows the configured effort, the
  effective value when known, and independent Dreaming/Compaction models and
  efforts; `nico config` shows role efforts and names environment overrides;
  offline `nico doctor` reports every role's effort compatibility with the exact
  repair command; the `setup` summary includes the chosen effort.
- **Model consistency across recovery**: `<state>/tasks/<session>.json` records
  the effort a task started with, and a resumed task keeps its original provider,
  model and effort even if the configuration changed in between, so recovered tool
  results are never attributed to a provider that did not produce them.
- **Safe runtime reload**: the WeChat receiver, terminal chat and the Dreaming
  scheduler re-read the selection fields of `config.toml` at turn/pass
  boundaries. A running turn keeps the configuration it started with; no new
  process, IPC or daemon was introduced.
- **Background catalog refresher follows the live configuration**: every cycle
  (including startup) now re-reads the configuration, resolves the providers
  actually used by Awake, Dreaming and Compaction with their inheritance rules,
  and refreshes each provider once. A provider switched at runtime therefore
  participates in later scheduled refreshes without a restart; environment
  overrides still win. The existing interval, TTL, failure cooldown and fallback
  behavior are unchanged.
- **Live provider smoke tests** (`tests/live_provider_smoke.rs`, ignored by
  default): real DeepSeek/OpenAI catalog and inference checks against isolated
  temporary workspaces, documented for release verification.

### Changed

- `reasoning_effort` now defaults to `auto` instead of the global `medium`. An
  existing explicit value in `config.toml` is preserved and diagnosed if the
  selected model does not support it; `auto` is written explicitly by the model
  commands.
- Legacy DeepSeek IDs (`deepseek-chat`, `deepseek-reasoner`, `deepseek-v3*`) are
  known not to take a per-request effort; a configured level is no longer sent to
  them.
- `nico model` no longer aliases `nico models` (use `nico models` for the catalog).
- README (all four languages), QUICKSTART and ARCHITECTURE document the new
  commands, version and design decision D23.

### Fixed

- DeepSeek requests ignored the configured reasoning effort in v0.6.1; they now
  carry the documented thinking-mode fields.
- OpenAI requests no longer send a fixed `reasoning.effort` to models that do not
  list it.
- Cross-provider session history no longer risks an API rejection after a model
  switch (provider reasoning state stays isolated; missing tool results are closed
  for the request only, without rewriting stored history).
- Configuration changes are serialized by a small `config.toml.lock` guard around
  each read-edit-validate-write cycle, so the CLI, the setup wizard and a running
  receiver answering `/model` can no longer silently drop each other's update (or
  collide on the atomic-replacement temp file). The guard is never read as
  configuration and is released when the process exits.
- OpenAI Codex errors now report the provider error `type` when no `code` is
  present (for example `usage_limit_reached`), so a quota limit is distinguishable
  from an authentication or protocol failure without exposing the response body.

## [0.6.1] — 2026-12-10 · Dynamic Model Discovery

Establishes **the provider as the source of truth for model capabilities**, replacing
static model-table guesswork with live provider model catalog discovery, local
rebuildable caching, per-model overrides, and independent capability resolution across
Awake, Dreaming, and Compaction — fixing the production `deepseek-flash` 32,768-token
fallback bug and enabling automatic recognition of current and future DeepSeek and
OpenAI ChatGPT/Codex subscription models. Zero new external dependencies and zero databases.

### Added

- **Dynamic Provider Model Discovery (`src/models.rs`, `src/openai.rs`)**:
  - **DeepSeek API**: queries `GET {deepseek_base}/models` using existing Bearer credentials
    to discover model ID, display name (`DeepSeek-V4.1-Flash`, `DeepSeek-V4-Pro`, etc.),
    `context_window`, `max_output_tokens`, `input_modalities` (including image input for
    `deepseek-flash` vs text-only `deepseek-v4-pro`), `output_modalities`, and
    `effort.{supported_levels,default_level}`.
  - **OpenAI ChatGPT / Codex Subscription**: queries `GET {openai_base}/codex/models?client_version=1.0.0`
    reusing Nico's OAuth token refresh (single 401 retry), `chatgpt-account-id`, `ETag`/`304 Not Modified`,
    and upstream Codex schema (`slug`, `display_name`, `context_window` / `max_context_window`,
    `effective_context_window_percent`, `auto_compact_token_limit`, `input_modalities`,
    `supported_reasoning_levels`, `default_reasoning_level`, `supports_parallel_tool_calls`,
    `visibility`, `supported_in_api`, `priority`).
  - Omitted provider fields remain explicitly unknown rather than fabricated; unknown upstream
    fields are ignored cleanly for forward compatibility.
- **Local File Cache & Automatic Refresh (`<state>/models/<provider>.json`)**:
  - Atomic `0600` JSON documents outside the workspace with format versioning, per-provider
    cross-process `flock`, endpoint + secret-free salted SHA-256 auth-scope isolation,
    24-hour default TTL (`[models] cache_ttl_secs`, 300..604800), exponential failure backoff
    (5 min..60 min), valid-cache preservation across network/401/429/5xx errors, and
    automatic corruption recovery.
  - Refreshes automatically on setup/auth, `nico config set` provider/model changes, unknown
    configured models, explicit `nico models --refresh`, and via a lightweight non-blocking
    background refresher in `nico serve`.
- **Unified Field-Level Capability Resolution & Per-Model Overrides (`src/context.rs`, `src/config.rs`)**:
  - Five explicit provenance states: `configured`, `provider`, `cached`, `builtin`, `fallback`.
  - New `[models.<provider>."<model>"]` per-model overrides (`context_window`,
    `effective_context_window`, `max_output_tokens`, `input_modalities`) taking precedence
    over legacy `[context] window_tokens`, which now scopes strictly to the primary Awake model.
  - Dynamic `input_modalities` flows directly into runtime vision handling (`src/model.rs`,
    `src/openai.rs`, `src/agent.rs`).
- **CLI, Dynamic Onboarding & Diagnostics (`src/cli.rs`, `src/setup.rs`, `src/status.rs`, `src/doctor.rs`)**:
  - Added `nico models [--provider deepseek|openai] [--refresh] [--all] [--json]` across
    all 4 languages (`en`, `zh-CN`, `zh-TW`, `ja`).
  - Integrated live/cached model discovery, context window, vision, and reasoning-effort
    selection into `nico setup` (both primary and Dreaming models), with manual model ID fallback.
  - `nico status` displays precise context usage percentage (e.g. `3.3%，provider`) and
    explicit capability source offline without blocking on network requests.
  - Offline `nico doctor` checks model catalog cache freshness/corruption/scope mismatch,
    model availability, reasoning effort compatibility, distinct Dreaming/Compaction model
    windows, override conflicts, and advises users who manually pinned `context.window_tokens`
    in v0.6.0 on how to restore `auto` (never deleting user config).

### Fixed

- Fixed `deepseek-flash` falling back to 32,768 tokens in production and prematurely
  approaching/triggering Context Compaction.
- Fixed Dreaming and Compaction independently resolving their own `(provider, model)`
  capabilities instead of inheriting the primary model's legacy `context.window_tokens`.
- Fixed Compaction threshold calculation to use effective context window (and provider
  `auto_compact_token_limit` when provided) with bounded practical output headroom
  (never deducting full `max_output_tokens` such as 393,216 tokens as a fixed per-turn reserve).
- Fixed Compaction transcript chunking to split accurately by estimated token budget for
  both ASCII and CJK text and dynamically account for rolling summary tokens when a
  smaller compaction model summarizes a larger Awake session.

## [0.6.0] — 2026-12-10 · Continuous Agent Runtime

Rebuilds Nico around two core principles — **Bound the context, not the agent**
and **Continuous Agent, Ephemeral Context** — removing all artificial execution
budgets while adding model-aware automatic Context Compaction, append-only
Compaction Records with rebuildable indexes, incremental crash-recoverable task
state, and calendar-driven Daily Session Rotation. Zero new external
dependencies and zero databases.

### Removed Artificial Execution Limits

- Removed all per-turn and per-Dreaming execution caps: model call limits, tool
  call limits, cumulative tool argument/output byte limits, cumulative image
  count limits, fixed 12k/36k/44k context caps, fixed 20-turn / 1 MiB session
  load caps, Dreaming wall-clock timeout, and Dreaming total experience cap.
- Retained single-operation resource protection (HTTP timeouts, streaming `read`
  pagination, single-result output cap with private temp-file spill for both
  `bash` and `web_fetch`, image decode bounds, single-call argument guard).

### Added

- **Model Context Window Awareness (`src/context.rs`)**:
  - Unified model capability registry covering DeepSeek and OpenAI models,
    explicit `context.window_tokens` override (`"auto"` default), conservative
    32,768-token fallback with diagnostics for unrecognized models, provider
    `usage` parsing, calibrated lightweight token estimation, and provider
    `ContextOverflowError` detection across HTTP and SSE error paths.
- **Unified Automatic & Manual Context Compaction (`src/compaction.rs`)**:
  - Shared identically by Awake and Dreaming (`[context.compaction]`:
    `enabled = true`, `threshold = 0.75`, `target_ratio = 0.30`, plus optional
    independent `provider`, `model`, `reasoning_effort` override).
  - Triggers inside active Agent Loops without terminating the task, accounts
    for output token reserve, preserves atomic `assistant(tool_calls) + tool`
    protocol pairing, preserves activated skill references across compactions,
    supports chunked splitting/retries on oversized inputs, and never corrupts
    the session on failure.
  - Added `nico compact [session] [--status] [--json]` and in-chat `/compact`.
- **Append-Only Compaction Records & Disposable Index (`src/session.rs`)**:
  - Raw session history is never deleted or overwritten; each compaction appends
    a structured `CompactionRecord` to `<session>.jsonl`.
  - Disposable, rebuildable `<session>.index.json` enables O(active_window)
    context loads regardless of historical file size.
- **Incremental Long-Task Persistence, Side-Effect-Safe Recovery & Cancellation (`src/task.rs`, `src/agent.rs`)**:
  - Persists every message, tool start/finish, and task phase incrementally to
    `<state>/tasks/<session>.json` and `<session>.tools.jsonl`.
  - Recovery replays finished tools from `.tools.jsonl` without re-execution,
    runs unstarted/read-only calls, and blocks in-flight side-effectful calls
    with unknown outcome (`needs_confirmation = true`) instead of blindly
    re-running them.
  - Added cross-process file-based cancellation (`nico task status`,
    `nico task cancel [session]`) and a non-budget `StuckLoopGuard` for
    repeated identical failing tool calls.
- **Calendar-Driven Daily Session Rotation & Continuous Dreaming (`src/lifecycle.rs`, `src/tz.rs`, `src/dream.rs`)**:
  - Zero-dependency pure-Rust TZif / `/etc/localtime` / POSIX TZ / DST calendar
    scheduler defaulting to `[dream].schedule = "04:00"`, `timezone = "local"`,
    `idle_secs = 300`, and paginated `experience_page_bytes = 65536`.
  - Defers rotation cleanly when a user task is running, yields Dreaming
    immediately on foreground messages while keeping committed pages and
    pending rotation, merges multi-day outages into a single consolidation pass,
    handles DST gaps/overlaps and backward clock jumps idempotently, and still
    rotates/archives sessions when `dream.enabled = false` without advancing
    `dream-state.json` checkpoints.
- **CLI, Observability & 4-Language i18n**:
  - Enriched `nico status` (text + `--json`) and `nico doctor` with active
    session, model context window/source, active token usage, compaction count,
    next daily rotation time, pending rotation flag, active/blocked task status,
    and legacy config key notices across `en`, `zh-CN`, `zh-TW`, and `ja`.

### Compatibility & Migration

- Existing v0.5.0 `config.toml` files load cleanly without error: removed cap
  fields (`dream.interval_secs`, `dream.max_model_calls`, `dream.max_tool_calls`,
  `dream.run_timeout_secs`, `dream.timeout_secs`, `dream.experience_bytes`) are
  ignored at runtime (`experience_bytes` migrates automatically as fallback for
  `experience_page_bytes`), surfaced by `nico doctor`, and removable with
  `nico config unset`.
- Legacy JSON-array `<session>.jsonl` files, existing active sessions (adopted
  seamlessly on first day), memories, skills, credentials, WeChat iLink
  recovery, and root/non-root systemd services continue working untouched.

## [0.5.0] — 2026-12-09 · Skills & Procedural Learning

Standard Agent Skills support deeply integrated with Dreaming so Nico can
acquire, refine, consolidate, specialize, and recoverably retire procedural
memory as plain documents—no database, no vector store, no plugin daemon.

### Added

- **Standard Agent Skills runtime (`src/skills.rs`, `yaml-rust2`)**:
  - Full YAML 1.2 frontmatter parsing and specification validation (`name`,
    `description`, `license`, `compatibility`, `metadata`, experimental
    `allowed-tools`, multiline descriptions, directory-name matching, forward-compatible
    preservation of unknown fields, and event/alias bounds against YAML bombs).
  - Three-level Progressive Disclosure rebuilt fresh on every run: whole-entry
    budgeted Level 1 index (`context.skills_index_bytes`), on-demand Level 2
    `SKILL.md` reading via `read`, and Level 3 `references/`, `scripts/`, and
    `assets/` access via existing tools. Context-trimming recovery reminds the
    model of previously activated skills and their paths in long sessions.
  - Explicit skill activation via `/skill <name> [message]` in both `nico chat`
    and WeChat (`ilink`), returning clean channel feedback on disabled/invalid/missing
    skills without quarantining messages.
- **Skill ownership, conflicts & persistence**:
  - Autonomous skills in `<workspace>/skills/` (enabled by default; recoverable
    archiving under `skills/.archived/`), imported external skills in
    `<workspace>/imported-skills/` (read-only, disabled by default), and opt-in
    read-only `[skills].extra_dirs` / `NICO_SKILLS_EXTRA_DIRS`.
  - Deterministic precedence (`managed` > `imported` > `extra_dirs`) with
    explicit conflict diagnostics in `nico skills` and `nico doctor`.
  - Persistent enable/disable state stored outside the workspace in
    `<state>/skills-state.json` (`0600`, atomic updates under `skills.lock`).
- **Dreaming procedural learning**:
  - Updated `DREAM.md` and `AGENTS.md` templates plus authoritative runtime
    procedural-learning rules (so upgraded v0.4.x workspaces gain procedural
    learning without overwriting user-owned docs).
  - Enhanced session experience rendering (`src/session.rs`) to surface
    activated skills alongside tool calls, failures, and user feedback.
  - Runtime `write`/`edit` guardrails protecting `imported-skills/`, `extra_dirs`,
    and `<state>/`, and confining Dreaming `write`/`edit` strictly inside
    `<workspace>`.
- **CLI, diagnostics & 4-language i18n**:
  - Added `nico skills` (`list`, `show`, `validate`, `install`, `enable`,
    `disable`, `remove`, `migrate`), `nico config set/get/unset skills.extra_dirs`,
    and `nico doctor` skills health/conflict/legacy checks in `en`, `zh-CN`,
    `zh-TW`, and `ja`.
  - Added comprehensive user documentation in [SKILLS.md](SKILLS.md).

### Compatibility & Migration

- Existing v0.4.x workspaces, user-owned `AGENTS.md`/`SOUL.md`/`DREAM.md`,
  memories, and credentials are never overwritten.
- Legacy single-file (`skills/<name>.md`) and frontmatter-less skills remain
  discoverable in compatibility mode and can be previewed and upgraded safely
  with `nico skills migrate` / `nico skills migrate --apply` (backing up
  originals under `skills/.legacy-backup/`).

## [0.4.4] — 2026-12-09 · Web Search & Web Fetch

- Add native `web_search` and `web_fetch` through the official standalone
  DeepSeek APIs, independent of the model provider. Awake only; no local fetch,
  search database, webpage cache, or model-side built-in web tool.
- Reuse `DEEPSEEK_API_KEY` or the private credential store. Add the optional
  `[web]` settings and a guided setup choice, plus offline availability checks
  in `nico status` and `nico doctor` in all four interface languages.
- Bound response bodies and tool output, retry transient failures at most once,
  and preserve cancellation, tool call IDs, and session traces. No Web request
  runs under the workspace write lock, and no core documents are overwritten.
- Document [per-success billing and privacy boundaries](README.md#web-tools).
  Existing release-source settings and mirror update behavior are unchanged.

## [0.4.3] — 2026-12-09 · Release Source Management

- `nico update` downloads both the manifest and the archive from the selected
  download base. Query and download sources resolve independently: CLI flags,
  environment, `[update]` in `config.toml`, then the official defaults.
- Add `--mirror`, `--api-url`, and `--download-url`, persistent
  `update.api_url` / `update.download_url`, plus effective-source inspection and
  `config unset` for restoring defaults.
- `install.sh --save-release-source` saves explicitly supplied sources through
  the new binary, including in `--no-setup` deployments. Interactive installs
  ask before saving. Migration from v0.4.1/v0.4.2 preserves existing data.
- Bound HTTP requests and retries; report connection, DNS, HTTP and checksum
  failures without replacing a working binary. Preserve verified, atomic updates
  and service rollback. The new UI is localized in en, zh-CN, zh-TW and ja.

## [0.4.2] — 2026-12-09 · Internationalization & Localization

Full lifecycle localization across the installer, CLI, setup wizard, diagnostics,
configuration, background service management, and runtime user messages in four
languages: `en` (English, default and fallback), `zh-CN` (简体中文),
`zh-TW` (繁體中文), and `ja` (日本語).

### Added

- **Compile-time TOML translation engine (`src/i18n.rs`, `locales/*.toml`)**: embeds all four catalogs at build time (`en`, `zh-CN`, `zh-TW`, `ja`) using the existing `toml` dependency with named interpolation, plural forms, English fallback, and automated CI checks verifying key parity, placeholder/plural consistency, and source usage.
- **Persistent and transient language selection**:
  - `language` key in `config.toml` (`nico config get language`, `nico config set language <code>`), defaulting to `en` without reading OS locale (`LANG`/`LC_*`).
  - Global `--lang <code>` flag and `NICO_LANG` environment variable with strict precedence: `--lang` > `NICO_LANG` > `config.toml` > `en`. Invalid stored config values are reported even when `NICO_LANG` is set, and `--help` / `config path` / `config set language` remain usable on incomplete or broken configs.
- **Interactive installer & setup localization (`install.sh`, `scripts/sync-installer-i18n.py`)**:
  - Prompts for language first on fresh interactive `curl | bash` installs using `/dev/tty` only (never consuming piped stdin, skipping when no controlling TTY or with `--no-setup`, honoring `--lang` / `--lang=` / `NICO_LANG` and preserving existing `config.toml` language on upgrade).
  - Probes `--lang` support before forwarding flags so the updated installer stays compatible with legacy binaries (such as `v0.4.1`).
  - Single-source sync (`scripts/sync-installer-i18n.py --check`) embeds `[installer]` messages from `locales/*.toml` directly into standalone `install.sh`.
- **CJK terminal alignment (`src/ux.rs`, `src/status.rs`, `src/doctor.rs`, `src/setup.rs`)**: column padding and layouts compute Unicode/CJK double-width cell widths (`display_width`) while keeping `--no-color`, `NO_COLOR`, `--ascii`, narrow terminals, and non-UTF-8 locales clean.
- **Multilingual documentation**: added [README.zh-CN.md](README.zh-CN.md), [README.zh-TW.md](README.zh-TW.md), and [README.ja.md](README.ja.md) linked from [README.md](README.md), and recorded contributor i18n requirements in [AGENTS.md](AGENTS.md) and Decision D17 in [ARCHITECTURE.md](ARCHITECTURE.md).

### Guarantees & Compatibility

- **Agent conversation boundary**: UI language never alters or translates workspace documents (`AGENTS.md`, `SOUL.md`, `USER.md`, `MEMORY.md`, `DREAM.md`), skills, sessions, user inputs, system prompts, or LLM responses.
- **Machine interface stability**: CLI commands/flags, `status --json`, `doctor --json`, config keys, model/provider IDs, `state.json`, paths, exit codes, and systemd unit names/markers remain invariant across all four languages.
- **Release footprint (same Linux host via `scripts/measure.py`, median of three interleaved runs)**: unstripped release binary `9,028,192 B` -> `9,713,808 B` (`+685,616 B` / `+7.6%`), mocked `serve` idle RSS `7,260 KiB` -> `8,428 KiB` (`+1,168 KiB`), RSS while answering `7,464 KiB` -> `8,480 KiB`, Dreaming run `7,332 KiB` -> `8,588 KiB`; idle CPU stays `0.0 s` and median `--help` wall time rises `1.8 ms` -> `2.9 ms` (only the selected and fallback catalogs are parsed).

## [0.4.1] — 2026-12-09 · Installation UX

Installer-only fix: `nico: command not found` after a root SSH login, because
the installer put the binary in `~/.local/bin`, which a root login shell does
not have on `PATH`. No change to the runtime, tools, memory or Dreaming.

### Changed

- **Default install directory**: `/usr/local/bin` for root (effective UID), `~/.local/bin` for other users. Priority: `--dir` > existing installation > default.
- **Existing installs are found without relying on `PATH`**: the service unit's `ExecStart`, `command -v`, `~/.local/bin` and `/usr/local/bin` are inspected, symlinks are followed to the real file, and only files that report `nico <version>` are adopted. Upgrades happen in place; no second copy appears.
- **Root with a legacy `/root/.local/bin/nico`**: the installer adds a `/usr/local/bin/nico` symlink (and `nico-agents`) when `nico` does not already resolve; nothing is moved, `ExecStart` and the service account are untouched, and an existing different file is never overwritten.
- **PATH feedback**: the summary shows the real binary path and only advertises a bare `nico` when it resolves to the installed binary; otherwise it prints the absolute-path commands, an `export PATH=...` line and a profile suggestion (never written automatically).
- A same-named, non-Nico `nico-agents` file is left alone instead of replaced.
- If the freshly installed binary does not run, the previous one is restored automatically.
- `nico update`/`uninstall` treat `/usr/local/bin` as installer-managed (previously refused as a package-manager path); `nico doctor` recognises a PATH symlink and prints a concrete fix.

## [0.4.0] — 2026-12-09 · General-purpose Tools

Phase 4 overhauls Nico's tool architecture following the Pi (`pi-mono`) and
Microsoft FreeHand philosophy: keep the harness minimal with four composable,
general-purpose tools while preserving **Everything is Doc** as Nico's memory
and persistence philosophy.

### Breaking Changes

- **Removed legacy document tools (`list`, `search`, `move`, `delete`)** with no
  compatibility aliases. Use `bash` with standard OS tools (`ls`, `find`, `rg`,
  `grep`, `mv`, `rm`) instead.
- **`write` is now create-only**: creating a file uses atomic `O_CREAT | O_EXCL`
  and refuses to overwrite an existing file. Use `edit` for existing files or
  `bash` when a full rewrite is genuinely required.
- **`edit` schema changed** from `{ path, old, new }` to
  `{ path, edits: [{ oldText, newText }] }` supporting multiple non-overlapping
  exact replacements in one call, matched against the original file snapshot.
- **New execution & trust model**: removed `cap-std` workspace confinement in
  favor of an explicit OS-account trust boundary. The workspace is the default
  working directory and persistent memory space, not a filesystem sandbox.
  Running Nico as `root` means `bash` executes commands with `root` privileges.
- **Legacy `allow_write = false` fails closed**: deployments configured with
  `allow_write = false` (or `NICO_ALLOW_WRITE=false`) refuse to start in v0.4.0
  rather than silently granting arbitrary `bash` execution. Confirm the new
  OS-account model with `nico config set allow_write true` (or remove
  `allow_write`), or stay on v0.3.1 if a read-only document agent is required.

### Added

- **`bash` tool**: fresh non-interactive Bash process per call (no persistent
  shell session), workspace cwd, combined stdout/stderr, default 120 s / explicit
  timeout (max 600 s), Unix process-group isolation (`process_group(0)`) with
  `kill(-pgid, SIGKILL)` cleanup on timeout, Dreaming cancellation, and runtime
  shutdown while the shell is active (on normal shell exit, the guard disarms
  immediately after reaping to avoid PID/PGID reuse races and inherited pipe
  readers close after the idle grace window or timeout; background processes
  spawned with `&` that outlive a normally-exited shell or detach via
  `setsid()`/`setpgid()` are not forcefully killed by Nico, while systemd stops
  clean up the cgroup), bounded post-exit pipe draining, streaming UTF-8 tail truncation (2000 lines / 32 KiB) with
  private (`0o600`) temp-file spill (10 MiB cap, bounded ring + stale/shutdown
  cleanup), and environment variable auditing (stripping `DEEPSEEK_API_KEY`,
  `OPENAI_API_KEY`, `OPENAI_ACCESS_TOKEN`, `OPENAI_REFRESH_TOKEN`,
  `NICO_*TOKEN*`, `ILINK_*TOKEN*`, etc.).
- **Multimodal `read` tool**: fixed-chunk streaming UTF-8 text pagination
  (`offset`/`limit`) with bounded scan/memory (never loads huge single lines or
  multi-GB files into memory), non-blocking rejection of directories/FIFOs/device
  files and binary files, and native image reading (PNG, JPEG, GIF, WebP,
  BMP→PNG) with pre-decode dimension & memory limits (16384 px edge, 32 MP,
  128 MiB decode alloc) plus pure-Rust auto-resizing (max 2000×2000 / 2 MiB
  base64) and coordinate-mapping hints.
- **Provider multimodal pipeline**:
  - OpenAI Codex Responses delivers images natively via `function_call_output`
    arrays (`input_text` + `input_image`).
  - Known text-only models (`deepseek-chat`, `deepseek-reasoner`, `o1-mini`,
    `o3-mini`, etc.) fail fast locally on image `read`; unknown or future models
    attempt multimodal delivery and automatically degrade to text-only fallback
    if the provider rejects the image payload (HTTP 400/422).
  - Base64 image payloads are stripped before writing `<session>.jsonl` and
    `<session>.tools.jsonl` so history stays compact, with explicit replay notes
    on subsequent turns.
- **Multi-edit `edit` tool**: exact-only matching (no speculative fuzzy
  matching), UTF-8 BOM and CRLF preservation, overlap & ambiguity rejection,
  atomic failure on partial errors, stale-read & concurrent-modification
  detection, Unix permission preservation, and concise windowed diffs.
- **Root privilege warnings** in `install.sh`, `nico setup`, and `nico doctor`.

### Changed

- Moved **Everything is Doc** guidance into runtime-injected system prompts and
  default `AGENTS.md`/`DREAM.md` templates (keeping `SOUL.md` pure personality).
- Removed `cap-std` dependency; added pure-Rust `image` (PNG/JPEG/GIF/WebP/BMP)
  and Unix `libc` process-group signalling.

### Compatibility

- Existing workspaces, long-term memory documents, credentials, Dreaming
  checkpoints, and systemd deployments are preserved untouched. User-owned
  `AGENTS.md` and `DREAM.md` are never overwritten; the authoritative runtime
  system prompt overrides any legacy v0.3 tool references, and `nico doctor`
  surfaces a non-destructive notice when old tool guidance is detected.
- Existing v0.1–v0.3 plain-text session logs (including historical `list`,
  `search`, `move`, `delete`, and old `edit` tool calls) continue to load and
  replay cleanly without re-registering or re-executing removed tools.
- Hardened WeChat iLink owner binding: empty owner IDs are rejected on login and
  startup, and recovered pending messages whose sender does not match the
  currently bound owner are quarantined rather than executed.

## [0.3.1] — 2026-12-09 · Root Deployment, First Class

### Added

- Root is a first-class deployment target: the same one-line installer, no
  `--allow-root`, and a system-level systemd unit (`/etc/systemd/system`,
  `multi-user.target`) that runs as root, starts at boot and needs no user
  manager, D-Bus session or lingering.
- Historical root user units are migrated with failure recovery: unit content,
  enabled state and running state are recorded first, the new unit is written
  and reloaded before the old one is stopped and removed, and a failed
  enable/start performs best-effort rollback to restore the previous deployment
  (without starting a service that was not running, and with manual recovery
  instructions if rollback is incomplete).
- `scripts/acceptance-systemd.sh`: a disposable-VM acceptance harness for root,
  ordinary users, migration, interrupted migration and failure injection.

### Changed

- Service units pin `HOME`, `NICO_CONFIG`, XDG directories and non-secret
  instance overrides from the installing shell; relative service paths are
  refused with an explanation. `DEEPSEEK_API_KEY` is never written to a unit.
- Unit uninstall/update now address the correct systemd scope and leave
  hand-written units alone.

### Fixed

- A failed migration or dual-unit rollback no longer leaves the legacy service
  stopped, a system unit behind, two Nico instances running, or both units
  enabled at boot.

## [0.3.0] — 2026-12-08 · Distribution & Onboarding

Phase 3 turns the project into installable software: one command on a clean
Linux server, an interactive setup, a real service lifecycle, and a name and face
of its own. The runtime did not get bigger where it matters — the new code lives
in the CLI, not in the receive loop.

Acceptance record: [reports/v0.3.0/acceptance.md](reports/v0.3.0/acceptance.md).
Plan and deviations: [reports/v0.3.0/implementation-plan.md](reports/v0.3.0/implementation-plan.md).
Performance: [reports/v0.3.0/performance.md](reports/v0.3.0/performance.md).

### Added

- **Release pipeline.** GitHub Actions CI (format, clippy, tests, release build,
  version consistency, installer harness, static-musl job with an ELF dependency
  check) and a tag-driven release workflow that builds x86_64/aarch64 Linux
  (static musl) and both macOS targets, verifies the binaries start, packages
  `nico-agents-<target>.tar.gz`, generates `SHA256SUMS` and publishes with the
  `gh` CLI. `scripts/check-version.sh`, `scripts/check-elf.py` and
  `scripts/package.sh` are shared by CI and local runs.
- **One-line installer** (`install.sh`): platform detection, latest-or-pinned
  release, SHA-256 verification, strict archive member validation, atomic install
  into `~/.local/bin` with a `nico-agents` compatibility symlink, PATH hint,
  running-service detection through systemd, root refusal, and a hand-off to
  `nico setup` that never lets the piped script become setup's input.
- **`nico` as the product command** with a hand-written parser, per-command help,
  documented exit codes (`0/1/2/3`) and global `--no-color`/`--ascii`/`--json`.
  Legacy commands (`chat`, `serve`, `auth`, `dream`, `workspace`, `quarantine`)
  keep working, including `chat <session> <message>` and `chat` reading stdin.
- **`nico setup`**: workspace, model and credentials (with a real minimal request
  as the only accepted proof), WeChat or terminal, Dreaming, background service,
  and a review screen built from what actually happened. Resumable, idempotent,
  safe to interrupt, and non-blocking without a TTY.
- **`nico config`** (`show`, `path`, `edit`, `get`, `set`) with surgical TOML
  editing: only the affected line changes, comments and unknown keys survive, and
  every value is validated through the runtime's own parser before it is written.
- **`nico status`** with a fixed vocabulary (Configured / Authenticated /
  Connected / Running / Last known / Not available), systemd as the source for
  service state, process RSS next to cgroup memory, and Dreaming state from the
  run lock. `--json` for scripts.
- **`nico doctor`** with checks for host, binary, PATH, configuration,
  directories and permissions, workspace, credentials, Dreaming, the service unit
  and lingering, plus actionable advice and `--network` for one real request.
- **Background service lifecycle** on a systemd user unit generated by the
  program (`nico service install|enable|disable|uninstall|status|logs`,
  `nico start|stop|restart`, `nico logs --follow`), with linger guidance and no
  sudo, PID files or log rotation.
- **`nico update`**: identifies the installation (and refuses to replace a cargo
  or package-manager copy), checks the latest stable release, verifies
  `SHA256SUMS`, extracts the new binary with a bounded reader that rejects
  traversal, symlinks and unexpected members, runs `--version` before installing,
  keeps `nico.prev`, swaps atomically, restarts the service and rolls back a
  failed start.
- **`nico uninstall`**, keeping configuration, credentials, workspace and
  memories by default; `--purge` shows the real paths, refuses anything that is
  not recognisably Nico's, and requires a typed confirmation.
- **Character art**: an original portrait authored as Braille dot paths in
  `scripts/brand/gen_art.py`, shipping a 33×19 full form, six 20×11 mood variants
  (awake, thinking, dreaming, sleeping, ready, oops) and a plain ASCII fallback,
  with per-cell accent colouring for the eyes and the hair clip.
- **Terminal presentation layer** (`ux.rs`): brand palette resolved to truecolor,
  256 or 16 colours, `NO_COLOR` and non-TTY handling, width detection, ASCII
  symbol fallback, and a spinner that only animates on a decorated TTY.
- **Runtime status document** (`~/.local/state/nico/runtime.json`): what the
  receive loop is doing, written at start, on phase changes and on a 20-second
  heartbeat. No IPC, no API.
- `QUICKSTART.md`, shipped inside every release archive.

### Changed

- The binary is now installed as `nico`; `nico-agents` remains as a compatibility
  name for the same file, and every v0.1/v0.2 command line still works.
- The systemd unit is generated with the real binary and configuration paths
  instead of living in `deploy/`; the static unit was removed to avoid two
  sources of truth.
- `serve` still creates a missing workspace skeleton on start (as v0.2 did), so an
  upgraded deployment does not need a manual `workspace init`.
- Configuration paths accept a leading `~`; runtime state, workspace and
  credentials defaults now come from one module (`paths.rs`).
- Version is single-sourced from `Cargo.toml`; `nico --version` prints
  `nico <version>` and CI compares it with the tag before publishing.

### Fixed

Pre-release review (see `reports/v0.3.0/release-readiness.md`):

- **Update could report success for a binary that dies immediately.** `systemctl
  start` returns as soon as systemd accepts the job, and `Type=simple` marks the
  unit active at spawn; a crash-loop was invisible. The restart now requires the
  same PID and an unchanged `NRestarts` across a window, rolls back on a failure,
  and verifies that the previous binary came up again.
- **A duplicate receiver could become a restart loop.** A second `serve` now exits
  with the dedicated code `17` and the unit lists it in
  `RestartPreventExitStatus=`. `nico start` refuses up front when a foreground
  receiver is live, and `nico stop`/`restart` mention one that systemd does not
  own.
- **Runtime status could claim a dead or unrelated process was running.** The
  record now carries the kernel boot id and the process start time; `status`
  accepts it only when both still match, so a reboot, a crash or a reused PID can
  never look like a live receiver (freshness alone is used only on platforms
  without `/proc`).
- **`status` reported "Authenticated" for a credential file that merely existed.**
  Credentials are now `Missing` / `Stored · unverified` / `Authenticated · access
  valid …` / `refreshes on next use` / `Reauthorization required`, derived from the
  file and the token expiry. `Owner` is `Authorized` only with a live authorized
  connection, otherwise `Bound · unverified` or `Authorization expired`.
- **The runtime document was written on every successful poll** (the throttle only
  applied to heartbeats), each write with two `fsync`s. Routine progress is now
  written at most once per 20 s, phase changes immediately, and the file is
  replaced atomically without `fsync` because a lost heartbeat is not lost state.
- **`nico update` decompressed archives without a bound** (a gzip bomb could
  exhaust memory). Decompression is now capped at 192 MiB and the member is still
  limited separately.
- **The installer accepted a symlink or device node named `nico`.** Archive entry
  types are validated now, and the extracted file must be a regular file.
- **The installer could leave a stopped service behind** when an upgrade failed
  after stopping it (wrong version, failed copy, Ctrl-C). An exit trap restarts it,
  and the candidate binary is now run and version-checked *before* the installed
  one is replaced; the previous binary is kept as `nico.prev`.
- **`setup` could report "Service: installed and running" while the process still
  used the previous configuration** (`systemctl start` on an active unit is a
  no-op). It now restarts an already-running service and says so, and if you
  choose to keep it running it reports `restart required` instead.
- **Re-binding the owner during setup was silent.** If a different WeChat account
  scans, setup now states that it is the only account that can talk to Nico.
- **`--purge` could follow a symlinked directory.** Purge targets must now be real
  directories (checked with `symlink_metadata`), in addition to the existing
  location checks.
- `SHA256SUMS` entries with a `*` or `./` prefix are parsed by the updater too,
  matching the installer.

Earlier fixes:

- `auth::write_private` fsynced a directory, which Windows rejects with
  `Access denied`; the directory sync is now Unix-only (this is what made a v0.2.0
  binary crash on the development host and is why the v0.3.0 comparisons are
  labelled by platform).
- `HOME` is no longer required for the defaults: `USERPROFILE` is used as a
  fallback where `HOME` is absent.
- Documented v0.2.0 behaviour that relied on relative default paths is unchanged;
  new installations get absolute paths written by setup.

### Compatibility

- Workspace documents, session records, credentials, the Dreaming checkpoint and
  the configuration file are read exactly as v0.2.0 wrote them. There is no data
  migration in either direction, so a binary rollback is a full rollback.
- Existing `nico-agents` command lines are unchanged; new commands are additions.

## [0.2.0] — 2026-12-08 · Personal Agent

Phase 2 is complete. Nico now has a persistent workspace — identity, memory,
knowledge, experience — that grows with use, and it consolidates that workspace on
its own. The runtime stays small: the growth happens in documents.

Design records: [ARCHITECTURE.md](ARCHITECTURE.md). Phase archive:
[reports/v0.2.0/](reports/v0.2.0/).

### Added

- **Workspace** with five initialized core documents (`AGENTS.md`, `SOUL.md`,
  `USER.md`, `MEMORY.md`, `DREAM.md`), `skills/` and `sessions/`. Initialization is
  idempotent and never overwrites an existing document.
- **Seven document primitives** — `list`, `read`, `write`, `edit`, `search`,
  `move`, `delete` — with path confinement (capability-based directory handles),
  atomic replacement, unique-match edits, no-overwrite moves, non-recursive
  deletes, bounded outputs and model-readable errors.
- **Runtime-enforced document policy**: `AGENTS.md`, `SOUL.md` and `DREAM.md` are
  user-owned and read-only for the agent; `sessions/` is read-only; credentials and
  runtime state are invisible to tools; `allow_write = false` closes all writes.
- **Layered context**: core documents injected in a fixed order with source
  markers and a per-document/total token budget; on-demand knowledge through
  tools; read-only history recall with timestamps and tool traces.
- **Skills**: compact index built from `skills/`, full content loaded only when
  needed; the agent can create and improve skills itself.
- **Dreaming**: consolidation as a mode of the same agent loop. Incremental
  checkpointed processing of new experience, strategy in `DREAM.md`, manual and
  scheduled triggers, idle gating, single-run lock, run budgets, cancellation on
  user activity, independent model configuration, run transcripts and metadata.
- **CLI**: `nico-agents workspace [init|status]` and `nico-agents dream [--force]`.
- **Request bounds**: ~12k tokens of earlier messages per request (whole turns
  dropped), 32 KiB per `read`, 48 KiB tool output per turn, 48/64 KiB tool-call
  arguments, and a clean failure above ~36k/44k tokens in a single turn.
- **Stale-write detection**: a document that changed after this run read it —
  including core documents injected into the prompt — is not overwritten; the model
  must re-read and merge.
- **Interruption detection**: a Dreaming attempt is recorded as `running` before the
  workspace is touched, so a crash or kill is visible to the next run, which warns
  the model instead of silently duplicating work.

### Changed

- `allow_write` defaults to `true`; the policy layer, not a global switch, now
  decides what may be written.
- `write` replaces an existing document atomically (v0.1 could only create).
- Document tools were renamed from `list_docs` / `read_doc` / `search_docs` /
  `write_doc` to the seven primitives.
- **Sessions live inside the workspace by default** (`<workspace>/sessions`), so
  the workspace alone is a complete archive of personality, memory, knowledge and
  raw experience. Use `sessions = ...` or `NICO_SESSIONS` for another location.
- `docs` / `NICO_DOCS` remain accepted as aliases for `workspace`.
- Both providers now share one runtime-built system prompt instead of hard-coded
  per-provider prompts.
- Dreaming inherits the Awake model unless `[dream] provider/model/reasoning_effort`
  override it; the default cycle is 86400 s with a 300 s idle threshold.

### Fixed (release review)

- The read-only history mount could read non-record files from the session
  directory; reads are now limited to `.jsonl` records and tool logs.
- Stale reads could silently overwrite newer content across Awake, Dreaming and a
  separate CLI process; mutations are now refused when the document changed.
- Unbounded tool-call arguments could push the following request past the model
  window after the tool had already run; oversized calls are refused before
  execution and replayed with a small marker.
- A Dreaming prompt larger than the Awake prompt limit failed every run;
  `experience_bytes` is now bounded to what a prompt can carry.
- Run-id collisions could overwrite Dreaming run metadata.
- The receiver could panic on a malformed seen-list.
- AGENTS.md duplicated the tool schemas (~600 B per request) and DREAM.md lacked an
  explicit forgetting rule; both were corrected.

### Known limitations

See [reports/v0.2.0/known-limitations.md](reports/v0.2.0/known-limitations.md):
forgetting is model behaviour, raw history is retained, messages are at-most-once,
sessions are not rotated, Dreaming started by a separate command cannot be
cancelled by the receiver's messages, and memory quality needs real use to judge.

## [0.1.0] — 2026-12-08 · Reliable Runtime

- WeChat (iLink) receiver: single instance, owner-only, text messages, message
  phases (`received` → `processing` → `ready_to_send` → `sending_unknown` → `sent`)
  with quarantine and explicit retry, cursor/seen-id recovery.
- Model layer: DeepSeek streaming (OpenAI-compatible) and OpenAI Codex streaming
  over ChatGPT subscription auth, tool calls, reasoning fields, token refresh with
  uncertain-outcome protection.
- Documents: `list_docs`, `read_doc`, `search_docs`, `write_doc` inside one
  document root, with credential separation.
- Sessions: append-only JSONL, single-writer locks, private permissions.
- Operations: `auth` flows, `serve`, `chat`, `quarantine`, user-level systemd unit,
  file-based backup.
