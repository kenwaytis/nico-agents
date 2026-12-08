# Changelog

Notable changes to Nico Agents, in the spirit of Keep a Changelog. Nico is a
personal agent rather than a library, so the version line records phases: a minor
version may change behaviour, and such changes are listed explicitly.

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
