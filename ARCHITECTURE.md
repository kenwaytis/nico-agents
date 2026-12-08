# Architecture

How Nico is put together, and why. This file records the decisions that have
lasting consequences; [AGENTS.md](AGENTS.md) records the project's philosophy and
[README.md](README.md) the operating instructions.

## Shape of the system

```text
                ┌───────────────────────────────┐
   WeChat ─────▶│  ilink receiver (single proc)  │──▶ reply
                └───────────────┬───────────────┘
                                │ turn (session, text)
                ┌───────────────▼───────────────┐        ┌──────────────────┐
                │           agent loop          │◀──────▶│ model provider   │
                │  mode: Awake | Dreaming       │        │ DeepSeek/OpenAI  │
                └───┬───────────┬───────────┬───┘        └──────────────────┘
                    │           │           │
      system prompt │      tools│      session
                    │           │           │
        ┌───────────▼──┐  ┌─────▼──────┐  ┌─▼──────────────┐
        │  workspace   │  │ docs tools │  │ session store  │
        │  documents   │◀─│ 7 prims    │─▶│ JSONL, read-   │
        │  skills      │  │ + policy   │  │ only as        │
        └──────────────┘  └────────────┘  │ sessions/      │
                                          └┬───────────────┘
                ┌──────────────────────────▼───────────────┐
                │ Dreaming: checkpoint, digest, scheduler  │
                └──────────────────────────────────────────┘
```

Modules:

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | CLI: `chat`, `serve`, `dream`, `workspace`, `auth`, `quarantine` |
| `src/config.rs` | configuration file plus environment overrides, validated ranges |
| `src/agent.rs` | one agent loop for both modes: context, model call, tool batch, budgets, cancellation |
| `src/workspace.rs` | workspace initialization, default documents, context assembly, skills index |
| `src/tools.rs` | the seven document primitives, path resolution, policy, stale-write detection, limits |
| `src/session.rs` | append-only JSONL conversation store, incremental reads, transcript view |
| `src/dream.rs` | Dreaming checkpoint, experience selection, run lifecycle, scheduler |
| `src/runtime.rs` | activity/cancellation signal, workspace write lock, time helpers |
| `src/model.rs`, `src/openai.rs` | DeepSeek OpenAI-compatible streaming; OpenAI Codex streaming and token refresh |
| `src/ilink.rs` | WeChat iLink receiver, message phases, quarantine |
| `src/auth.rs` | private credential storage outside the workspace |

## Decisions

Each decision below records the concrete requirement, the chosen implementation,
and the alternative that was rejected. All of them are reversible except where
noted.

### D1 — The workspace is a directory of documents, and the runtime has no model of it

**Requirement:** persistent identity, memory, knowledge and experience; structure
should emerge with use; the whole thing must be copyable.

**Decision:** the workspace is an ordinary directory. Five core documents are
initialized from templates and never overwritten. Everything else is the agent's:
it creates, renames, merges and deletes documents with generic primitives. The
runtime knows only two things about the contents: the five core names and which
three of them are user-owned.

**Rejected:** fixed memory/knowledge/project schemas, a database, a memory manager.
They would make the runtime the author of the structure, which contradicts
"structure emerges over time" and "everything is doc".

### D2 — Seven generic primitives instead of business tools

**Requirement:** memory, knowledge, projects and tasks should be expressed by the
model through documents, not through runtime APIs.

**Decision:** `list`, `read`, `write`, `edit`, `search`, `move`, `delete`. There is
no `memory_save`, `task_update` or `project_create`.

**Trade-off:** some operations need two steps (`read` then `edit`), and the model
must decide when to record something. Explicit guidance lives in the default
`AGENTS.md`, which the user can edit.

### D3 — Policy in the runtime, presentation in the documents

**Requirement:** the agent must not be able to rewrite its own behavior rules or
its history, and this must not depend on prompt compliance.

**Decision:** the tool layer refuses writes to `AGENTS.md`, `SOUL.md`, `DREAM.md`
(and any move onto them), refuses every write under `sessions/`, and rejects
symlinked path components for all mutations. `allow_write = false` closes all
writes. Reads are confined with capability-based directory handles (`cap-std`), so
`..`, absolute paths and escaping symlinks fail inside the filesystem layer.

**Rejected:** tool-set differences per mode. Both modes get the same primitives;
the protection table is identical, so there is one place to reason about
permissions. External actions would need genuinely different tools, and those are
out of scope for this phase.

### D4 — Context: core documents in, everything else on demand

**Requirement:** the agent must feel continuous on the first token of every run,
without a context that grows with the workspace.

**Decision:** four documents (five when dreaming) are injected with source markers
and a fixed order. Each gets a guaranteed share of `core_token_budget`; leftover
budget flows to the earlier documents because `AGENTS.md` carries behavior rules.
Truncation is stated in the prompt with byte counts and the `read` call that
continues it, and on stderr for the operator. Skills contribute a one-line index.
History is available as a read-only `sessions/` transcript view.

The message side has hard bounds so that no request can exceed a provider context
window, however long the session or however large a document:

| Bound | Value | Why |
| --- | --- | --- |
| earlier messages per request | ~12k tokens, whole turns dropped | long sessions stay usable |
| current turn per request | ~36k tokens (Awake), ~44k (Dreaming), else the turn fails before the next call | tool calls and results must stay paired, so this one cannot be trimmed |
| one `read` result | 32 KiB | a single document cannot flood a request |
| tool output per turn | 48 KiB | a sequence of calls cannot either |
| tool-call arguments | 48 KiB per call, 64 KiB per turn | model-emitted bodies enter the *next* request, so they are bounded too |

The Dreaming ceiling is higher because its user message is the runtime-composed
experience digest; `experience_bytes` is capped at 64 KiB so that digest plus tool
output and the system prompt stay inside the same request envelope.

The session record itself is never trimmed, so these bounds cost nothing in
traceability. A turn that hits its ceiling is abandoned before a model call and
reported as an error; nothing is recorded, so the next message starts from a clean
request. An oversized tool call is refused before execution and replayed with a
small marker, so the failure is recoverable inside the same turn.

**Rejected:** injecting the whole workspace; loading all skills; per-provider
prompt templates (the system prompt is now a parameter, so the two providers share
it).

### D5 — Dreaming is a mode of the agent loop, not a pipeline

**Requirement:** consolidation should reuse the loop, tools and providers, and its
strategy should be expressed in a document the user can edit.

**Decision:** `Mode::Dreaming` runs the same `run_prompt` with `DREAM.md` loaded, a
budget instead of a conversation, and the newly selected experience as the user
message. The runtime only does what must be deterministic: checkpoint, selection,
lifecycle, budgets, locking, cancellation.

**Rejected:** a separate memory-extraction pipeline, an ETL job, a summary service.

### D6 — Checkpoint by byte offset per conversation record

**Requirement:** process only new experience; survive failure and restart without
losing or duplicating work.

**Decision:** `<state>/dream-state.json` stores, per session file, the byte offset
and turn count consumed, plus last attempt/success/status. Selection is a forward
read of complete records from that offset, bounded by `experience_bytes`; a
partially read file leaves a backlog for the next run. The checkpoint advances only
after a fully completed run. A malformed or truncated record stops consumption at
that offset and is reported, never skipped silently. The attempt is persisted as
`running` before the workspace is touched, so a crash is distinguishable from a
clean failure and the retry prompt says the previous attempt did not finish.

**Rejected:** timestamps (records had none; time is now recorded per message with
`_at`, but byte offsets are exact and cheap), "last N turns" windows (would
re-process), a cursor stored in the workspace (it is runtime state, not knowledge).

**Trade-off:** the checkpoint is derived state outside the workspace. Losing it
means re-reading history from the start, which is safe but redundant.

### D6b — Forgetting is model behaviour, not a runtime guarantee

**Requirement:** respect explicit requests to forget.

**Decision:** the runtime keeps `sessions/` append-only and does not implement a
tombstone, blocklist or redaction pass; forgetting is the agent deleting the
records in its memory documents, instructed by `AGENTS.md` (both modes) and
`DREAM.md` (consolidation). Dreaming's checkpoint means already-consolidated
history is not replayed automatically.

**Why no subsystem:** a deterministic forgetting mechanism would need to identify
the fact across documents, sessions and future runs — i.e. semantic matching, which
this phase deliberately excludes. The honest limits are documented in the README:
the raw record keeps the fact, a retried Dreaming run may re-process the window that
contains it, and a model that ignores the instruction can write it back. The
practical reinforcement is a `USER.md` boundary line ("不要提起 X") plus the user
editing the raw session if the record itself must disappear.

### D7 — One writer at a time, and the user always wins

**Requirement:** Dreaming must not block interaction, lose messages, or interleave
workspace writes with Awake.

**Decision:** writes are serialized per tool batch by an async mutex (in-process)
plus an `flock`-based file lock (cross-process). Dreaming holds a single-run lock
for the whole run. Every inbound message bumps an activity marker; the Dreaming
model call is wrapped in a `select!` on that marker, so a message cancels the
in-flight call immediately and the run ends without advancing the checkpoint. The
scheduler additionally requires an idle window and no foreground work.

Atomic writes only protect the file; they do not protect the *content*. An Awake
turn, a Dreaming run and a separate `chat` process can each hold a view of the same
document and write back a version that silently loses the other's change. The
document store therefore records the digest of every document this run saw — read
through a tool *or* injected into the system prompt — and refuses `write`, `edit`
and `delete` when the file no longer matches: the model gets "changed since you
read it; read it again" and has to merge explicitly.

What is and is not covered:

- Covered: any document the run read (including the core documents loaded into the
  context) that is modified afterwards, by the user, by another process, or by the
  other mode.
- Covered: write-write races, because the comparison happens while the workspace
  lock is held, so a competing mutation either finished before (and fails the
  comparison) or waits until after.
- Not covered, by design: a deliberate `write` to a document this run never saw
  (replacement without reading — the model is told to read first), documents larger
  than the 256 KiB read window, and hard links or bind mounts inside the workspace,
  which require host access and are outside the threat model.

**Rejected:** a background thread with a second model client, priority queues, a
job system. All of it would be more machinery for one cooperative writer.

**Trade-off:** cancellation is cooperative at model-call and batch boundaries; a
document write already in progress completes (they are atomic and quick).

**Process boundary:** the activity signal is in-process. A Dreaming run inside
`serve` (the scheduler) is cancelled by incoming messages; a run started by a
separate `nico-agents dream` command is not — the two processes share only the file
locks. That run finishes within its own budget and timeout while the receiver keeps
serving, because writes are locked per batch and the model call is independent of
the receive loop. Adding a cross-process cancel channel was rejected: it would be a
new control plane for a case where interaction latency is already unaffected.

### D8 — Sessions stay append-only, and the workspace sees them read-only

**Requirement:** raw history must stay traceable and unmodifiable by the agent,
while being reachable during recall.

**Decision:** the session store keeps its v0.1.0 format (one JSON array per line,
one line per turn) and lives at `<workspace>/sessions` by default, so the workspace
is a complete archive of personality, memory, knowledge and raw experience. The
document tools mount it read-only at `sessions/`, rendering provider-internal fields
away and keeping timestamps; the physical directory is shadowed by the mount, so
the agent still cannot write it. A configuration value can place history elsewhere
(for example the v0.1.0 `<home>/sessions` layout). Dreaming transcripts live in
`<state>/dreams/`, outside the workspace and outside the user's history, because
they are runtime records rather than experience.

**Rejected:** keeping history outside the workspace by default (a backup then needs
two directories and mixed ownership gets harder to reason about), letting the agent
edit history (destroys traceability).

**Trade-off:** runtime state and workspace must sit in different directories, so a
complete archive is the workspace plus a small state directory for Dreaming
bookkeeping. A v0.1.0 deployment that keeps history under `<home>/sessions` must
either move that directory or set `sessions` explicitly when upgrading.

### D9 — Dreaming gets its own model configuration

**Requirement:** consolidation is cheaper than conversation; providers should be
reusable.

**Decision:** `[dream] provider`, `model`, `reasoning_effort` override the Awake
values; unset fields inherit. Dreams run through the same two provider
implementations.

**Trade-off:** two providers configured at once may need two credentials; the
error message names the missing one.

### D10 — Everything configurable has a validated range

**Requirement:** the target host is 2 vCPU / 4 GiB and unattended.

**Decision:** timeouts, budgets, document sizes, search limits and skill index
sizes are bounded constants or validated configuration values. There are no
unbounded reads: every tool and every background selection has a byte or count
limit. An awake turn may make at most 8 model calls and 32 tool calls; a Dreaming
run at most 16 model calls, 80 tool calls and 300 s by default.

## Workspace after a first run

```text
<workspace>/
├── AGENTS.md       # from template, user-owned, read-only to the agent
├── SOUL.md         # from template, user-owned, read-only to the agent
├── USER.md         # from template, agent-maintained afterwards
├── MEMORY.md       # from template, agent-maintained afterwards
├── DREAM.md        # from template, user-owned, read-only to the agent
└── skills/         # empty until the agent writes a skill
```

Conversation history sits inside the workspace by default (the mount shadows it):

```text
<workspace>/sessions/
├── <session>.jsonl            # one JSON array per turn (0600)
├── <session>.tools.jsonl      # tool start/finish traces (0600)
└── <session>.lock             # single-writer lock
```

Runtime state, outside the workspace:

```text
<state>/
├── dreams/<run-id>.jsonl      # Dreaming transcripts
├── dreams/<run-id>.json       # Dreaming run metadata
├── dream-state.json           # checkpoint: positions, last attempt/success/status
├── dream.lock                 # single Dreaming run
└── workspace.lock             # workspace write serialization
```

## Testing strategy

Runtime mechanics are tested deterministically with a scripted HTTP provider:
streaming assembly, tool-call round trips, context budgeting, document policy,
Dreaming selection, checkpoints, cancellation, budgets and scheduling. Provider
protocol details are tested with fragmented and truncated streams. Behaviour that
depends on a real model — whether memory is *good* — is explicitly out of the
automated suite and needs a real usage period to judge.

## v0.2.0 measurement

Finite soak, release binary, mock provider and mock iLink, 2 vCPU development host,
120 s window: 20 messages with tool calls, one scheduled Dreaming run over 26
records, SIGTERM.

| Metric | v0.1.0 | v0.2.0 |
| --- | --- | --- |
| idle RSS | ~5.5 MB | 6.5 MB |
| peak RSS under load | ~5.65 MB | 6.5 MB (no growth) |
| CPU during the window | ~0.5 % | 0.08 s total (≈0.07 %) |
| release binary | 5.9 MB | 6.8 MB |
| SIGTERM exit | ~0.05 s | 0.0 s |
| tests | 53 | 149 |

The additional megabyte and a half buys context assembly, the seven-primitive
policy layer and the Dreaming scheduler; nothing in the design scales with
workspace size or session count, because every read is bounded.

## Growth without runtime growth

The invariant this phase tried to protect: the runtime stays about this size while
the workspace grows. Concretely, nothing in the runtime enumerates knowledge:
there is no registry of memory documents, tasks, projects or skills; the skills
index is rebuilt each run from the directory and capped; Dreaming walks session
files with a fixed budget; and the context builder only ever reads five files.
Adding a thousand documents to a workspace changes nothing in these code paths.
