# Nico Agents — v0.2.0 Personal Agent

**Status: phase 2 complete (2026-12-08).** Feature-frozen and accepted; the project
is now in a real-use observation period. Phase 2 records:
[implementation](reports/v0.2.0/implementation-plan.md),
[release review](reports/v0.2.0/release-review.md),
[real-model acceptance](reports/v0.2.0/real-model-acceptance.md),
[known limitations](reports/v0.2.0/known-limitations.md),
[deployment](reports/v0.2.0/deployment.md), [changelog](CHANGELOG.md).

A small, single-process personal agent for a 2 vCPU / 4 GiB Linux host. Nico talks
to WeChat through the iLink bot protocol, calls DeepSeek (API key) or OpenAI Codex
(ChatGPT subscription), and keeps everything it knows as files in one workspace.

v0.2.0 makes Nico a *personal agent* rather than a chat loop with tools. It has a
persistent workspace that carries identity, memory, knowledge and skills; it reads
that workspace into every run; it maintains it through seven generic document
primitives; and it consolidates experience on its own in a Dreaming mode.

The design bet is simple: the runtime provides primitives and stays small, while
the model organizes knowledge in documents that keep growing. After three years of
use the workspace should be rich and the runtime should still be this size.

## Install

```sh
cargo build --release
# back up the binary you are about to replace (skip on first install)
if [ -x ~/.local/bin/nico-agents ]; then
  cp -p ~/.local/bin/nico-agents ~/.local/bin/nico-agents.prev-$(date +%Y%m%d-%H%M%S)
  cmp -s ~/.local/bin/nico-agents ~/.local/bin/nico-agents.prev-* && echo "binary backed up"
fi
install -Dm755 target/release/nico-agents ~/.local/bin/nico-agents
```

The full, verified deployment checklist (clean workspace, credentials, service,
restart, lingering, backup, rollback) is in
[reports/v0.2.0/deployment.md](reports/v0.2.0/deployment.md).

The binary is self-contained. No database, Docker, Redis, embedding model or
external runtime is needed. A user-level systemd unit is provided in
[deploy/nico-agents.service](deploy/nico-agents.service).

## Layout

| Path | Purpose |
| --- | --- |
| `~/.config/nico-agents/config.toml` | configuration (no secrets) |
| `<workspace>/` | the workspace: core documents, skills, and everything Nico writes |
| `~/.local/share/nico-agents/credentials/` | keys, OAuth tokens, iLink state, quarantine (0700/0600) |
| `~/.local/state/nico/` | Dreaming checkpoint, run records, locks (0700/0600) |

Conversation history and its tool logs live **inside the workspace**
(`<workspace>/sessions`) by default, so one directory carries personality, memory,
knowledge and raw experience. `sessions = ...` or `NICO_SESSIONS` selects another
location; the runtime mounts whatever is configured read-only as `sessions/`.

Credentials and the workspace must not overlap; Nico rejects a workspace that
contains or is contained by the credentials directory, and a session directory that
overlaps the credentials directory. Runtime state and the workspace must not overlap
either, so the agent can never edit its own locks or checkpoints through a document
tool.

### The workspace

```text
workspace/
├── AGENTS.md    # how Nico works: tool use, memory rules, knowledge organization
├── SOUL.md      # who Nico is: values, tendencies, self-description
├── USER.md      # what Nico knows about the user (grows with use)
├── MEMORY.md    # current important memory and a navigation index
├── DREAM.md     # how Dreaming consolidates and reorganizes knowledge
├── skills/      # procedural knowledge, one directory per skill with SKILL.md
└── sessions/    # raw conversation records and tool logs (read-only to the agent)
```

`sessions/` holds append-only JSONL records, one line per turn, plus
`<session>.tools.jsonl` traces. The agent reads them through a read-only mount and
can never write them. Because the default location is inside the workspace, a
workspace archive is complete on its own: copy it and the personality, memory,
knowledge and history all travel together.

Initialization is automatic on any run, idempotent, and never overwrites an
existing document. Documents are plain Markdown you can edit in any text editor;
changes take effect on the next run, with no rebuild.

Only these three documents are reserved: `AGENTS.md`, `SOUL.md`, `DREAM.md`.
Every other directory and file is Nico's own; it may create, rename, merge and
delete them as it sees fit. There is no predefined taxonomy: `memory/`,
`projects/`, `journal/`, `health/` are examples of structure that emerges from
actual use, not required paths.

## Configuration

`$XDG_CONFIG_HOME/nico-agents/config.toml` (default `~/.config/nico-agents/config.toml`).
`NICO_CONFIG` selects another file. Environment variables override the file.

```toml
provider = "deepseek"          # or "openai"
model = "deepseek-chat"        # for OpenAI use a model available to your account
reasoning_effort = "medium"    # OpenAI only; model-dependent
timeout_secs = 120             # 5..600, per model call

home = "/home/USER/.local/state/nico"       # runtime state
workspace = "/home/USER/nico-workspace"     # persistent documents
sessions = "/home/USER/nico-workspace/sessions"  # optional; default <workspace>/sessions
allow_write = true             # false disables all agent writes

deepseek_base = "https://api.deepseek.com"
openai_base = "https://chatgpt.com/backend-api"
openai_auth_base = "https://auth.openai.com"

[context]
core_token_budget = 6000       # budget for automatically loaded core documents
document_bytes = 12288         # bytes loaded from one core document
skills_index_bytes = 4000      # bytes for the skills index (0 disables it)

[dream]
enabled = true
interval_secs = 86400          # one consolidation cycle per day
idle_secs = 300                # only start when the user has been quiet this long
timeout_secs = 300             # wall clock limit for one run
max_model_calls = 16
max_tool_calls = 80
experience_bytes = 65536       # experience read per run
# provider = "deepseek"        # optional model override; unset fields inherit above
# model = "deepseek-chat"
# reasoning_effort = "low"
```

Environment overrides: `NICO_PROVIDER`, `NICO_MODEL`, `NICO_REASONING_EFFORT`,
`NICO_TIMEOUT_SECS`, `NICO_HOME`, `NICO_WORKSPACE`, `NICO_SESSIONS`,
`NICO_ALLOW_WRITE`, `NICO_DEEPSEEK_BASE`, `NICO_OPENAI_BASE`,
`NICO_OPENAI_AUTH_BASE`, `NICO_CONTEXT_TOKEN_BUDGET`,
`NICO_CONTEXT_DOCUMENT_BYTES`, `NICO_CONTEXT_SKILLS_BYTES`,
`NICO_DREAM_ENABLED`, `NICO_DREAM_INTERVAL_SECS`, `NICO_DREAM_IDLE_SECS`,
`NICO_DREAM_TIMEOUT_SECS`, `NICO_DREAM_MAX_MODEL_CALLS`,
`NICO_DREAM_MAX_TOOL_CALLS`, `NICO_DREAM_EXPERIENCE_BYTES`,
`NICO_DREAM_PROVIDER`, `NICO_DREAM_MODEL`, `NICO_DREAM_REASONING_EFFORT`,
`DEEPSEEK_MODEL`, `DEEPSEEK_API_KEY` (takes precedence over the stored key).

`docs` and `NICO_DOCS` are the v0.1.0 names for `workspace`; they still work when
`workspace` is not set.

Switching provider or model keeps conversation text, workspace documents and
memory, but not another provider's private reasoning or tool-call protocol data.
OpenAI native response items (including encrypted reasoning) are replayed only for
the same provider and model.

## Document tools

The agent has exactly seven primitives. Meaning (memory, projects, tasks, health)
is expressed in documents by the model; the runtime never interprets it.

| Tool | Semantics |
| --- | --- |
| `list` | entries in a directory; `recursive` walks subdirectories |
| `read` | a document, optionally a 1-based line range |
| `write` | create or fully replace a document, atomically |
| `edit` | replace exactly one occurrence; fails if absent or ambiguous |
| `search` | literal full-text search, returns `path:line: text` |
| `move` | move or rename; refuses to overwrite an existing target |
| `delete` | delete one file; directories are never deleted recursively |

Guarantees and limits:

- All paths are workspace-relative. Absolute paths, `..` and symlinked path
  components are rejected; the workspace is opened as a capability-based
  directory handle, so reads cannot escape it either.
- Writes go to a temporary file in the target directory, are synced, then
  renamed; a crash never leaves a half-written document.
- `edit` never guesses: no match, multiple matches and oversize documents are
  explicit errors that name the problem.
- A mutation refuses to replace a document that changed after this run read it
  (`changed since you read it; read it again`). Atomic writes protect the file;
  this protects the *content*, so Awake, Dreaming and a separate `chat` process
  cannot silently overwrite each other's newer work.
- `list` returns at most 200 entries (400 recursive, depth 4); `read` loads at
  most 256 KiB and 400 lines by default (5000 maximum) and returns at most 32 KiB
  per call, with the next `offset` in the note; `write`/`edit` accept up to
  256 KiB per document but one call may carry at most 48 KiB of arguments (a large
  document is grown with `edit`); `search` returns at most 50 matches from at most
  500 files and 8 MiB scanned.
- Errors are written for the model to recover from; they say what to do next.

Policy, enforced by the runtime and not by prompts:

| Document | Awake | Dreaming |
| --- | --- | --- |
| `SOUL.md`, `AGENTS.md`, `DREAM.md` | read-only | read-only |
| `USER.md`, `MEMORY.md`, `skills/`, anything Nico creates | read-write | read-write |
| `sessions/` (raw conversation records) | read-only | read-only |
| runtime state, credentials | not visible | not visible |

`allow_write = false` (or `NICO_ALLOW_WRITE=0`) closes writes entirely. Moving or
deleting a protected document is denied, and so is moving another document onto a
protected name; symlink and alias tricks are rejected as well.

## Context

Three layers, in this order:

1. **Core documents** are injected into every run, in a fixed order and with a
   source marker: `AGENTS.md`, `SOUL.md`, `USER.md`, `MEMORY.md` (plus `DREAM.md`
   when dreaming). They are bounded per document and in total by `[context]`. Each
   document gets a guaranteed share of the budget, and leftover budget is given to
   the earlier documents, which carry behavior rules.
2. **On-demand knowledge**: directories, `search`, and `read` — the whole
   workspace is never injected, and skills are not loaded until needed.
3. **History**: `sessions/` exposes the raw records read-only, as a rendered
   transcript with timestamps, so the agent can recover the original conversation
   when memory is not enough.

These three budgets describe *your* documents, so keep `core_token_budget` plus the
skills index comfortably below the context window of the model you configure; the
runtime bounds memory and request size but does not probe provider limits. The
defaults leave more than half of a 64k-token window free.

The conversation itself is bounded too: every request carries at most about 12k
estimated tokens of *earlier* messages (whole turns are dropped), at most 32 KiB per
`read`, at most 48 KiB of tool output per turn, and tool-call arguments are capped
at 48 KiB per call and 64 KiB per turn. The session record keeps everything, so
trimming affects one request, not the history.

One turn is never truncated, because its tool calls and results must stay paired.
Instead it has a hard ceiling (~36k estimated tokens for Awake, ~44k for Dreaming,
whose prompt already carries the selected experience): a turn that grows past it is
abandoned *before* the next model call with `this turn grew past the request
budget`, and nothing is recorded, so the next message starts from a clean request.
Oversized tool calls are refused with a recoverable error instead of being executed
and replayed. A long session or a runaway turn therefore fails visibly and
recovers; it cannot wedge the conversation. The operator sees one line on stderr
when earlier history is trimmed.

When the budget cuts or omits a document, the prompt says so explicitly (with the
byte count and the `read` call that continues it), the rest is listed as
read-only-on-demand, and the operator sees a line on stderr:

```text
Context budget: MEMORY.md truncated to 1188 bytes; USER.md not loaded (context budget)
```

The runtime's own rules — tool scope, protected documents, untrusted input,
credential isolation — are stated in the system prompt as authoritative and cannot
be overridden by anything inside the workspace.

Skills are discovered from `skills/<name>/SKILL.md` (or `skills/<name>.md`): each
run gets a compact index of name plus one-line description, and the agent reads the
full skill only when the task matches.

## Memory

There is no memory subsystem. Memory is documents:

- `MEMORY.md` is a short, living summary and navigation index, not the memory
  itself; the agent is told to keep it short and push detail into topic documents.
- Topic documents, event records, project files and summaries are created and
  organized by the model.
- Session records are the raw experience, readable but never editable.
- Retrieval is core-document injection, directory exploration, agent-maintained
  indexes, full-text search, and history recall. No embeddings, no vectors, no
  external search service.

`AGENTS.md` teaches the recording rules: distinguish fact, user statement and
inference; separate stable preferences from temporary states; keep time and source;
update conflicting records instead of duplicating; respect explicit requests to
forget.

### Forgetting

Forgetting is a model responsibility, not a runtime mechanism, and the guarantees
are limited to what the agent actually deletes:

- The instruction is present in both modes: `AGENTS.md` says to delete the records
  and never reintroduce the fact from other clues, and `DREAM.md` repeats it for
  consolidation (including "do not mine `sessions/` for it").
- Dreaming processes only experience added since the last successful checkpoint, so
  history that was already consolidated is not replayed automatically.
- `sessions/` is append-only raw history and is never rewritten by the agent. A
  forgotten fact therefore stays in the raw record; to remove it there too, stop
  the service and edit or delete that session record yourself.
- There is no tombstone or blocklist in the runtime. Residual risks, by design:
  a fact may be re-derived from old records that the agent reads for context, an
  interrupted or retried Dreaming run may re-process the window that contains it,
  and a model that ignores the instruction can write it back. After asking Nico to
  forget something, check `USER.md`/`MEMORY.md`; adding "不要提起 X" to the
  `USER.md` boundary section is the most reliable reinforcement.

## Dreaming

Dreaming is the same agent loop in a different mode: no user waiting, DREAM.md
loaded, a budget instead of a conversation.

```sh
nico-agents dream            # consolidate now; skips when nothing is new
nico-agents dream --force    # run even when there is no new experience
```

`serve` also schedules it: at most once per `interval_secs`, only while the agent
is idle and when new experience exists. A day-long gap between successful
consolidations is the design target, not a busy loop.

How a run works:

1. The runtime takes the single Dreaming lock (a second run, in this process or
   another, is refused with a clear message).
2. It reads the checkpoint (`<state>/dream-state.json`), selects the records added
   since the last successful run — at most `experience_bytes`, oldest first — and
   renders them as a digest with timestamps and session names.
3. With no new experience the run is skipped before any model call.
4. The digest is the run's prompt. The model reads what it needs, updates
   `USER.md` / `MEMORY.md` / topic documents, merges duplicates, compresses
   summaries, corrects stale entries, and creates or improves skills.
5. Only a fully completed run advances the checkpoint. The attempt is recorded as
   `running` before the workspace is touched, so a crash or kill is visible too:
   failures, timeouts, budget exhaustion, cancellation and interruption all leave
   the checkpoint where it was, the next run re-processes the same experience, and
   its prompt says the previous attempt did not finish (documents may be partially
   updated). Partial edits are atomic and stay on disk; DREAM.md tells the model to
   update rather than duplicate, which keeps repeated attempts from growing the
   workspace.
6. Each run leaves `<state>/dreams/<run-id>.jsonl` (transcript) and
   `<state>/dreams/<run-id>.json` (status, counters, digest size, advanced
   positions). These are runtime records; they are not part of the workspace.

Concurrency and priority, with the process boundary made explicit:

- **Dreaming inside the receiver** (`serve`'s scheduler): an incoming message bumps
  an in-process activity marker, which cancels the in-flight Dreaming model call
  immediately. The next run starts from the unchanged checkpoint. Long polling
  never stops and the reply is not delayed.
- **Dreaming started by a separate command** (`nico-agents dream` while `serve`
  runs): the two processes share no cancellation channel. That run is *not*
  cancelled by incoming messages; it finishes within its own budget and timeout.
  Interaction is still not blocked, because writes are serialized for one tool
  batch at a time (a message may wait milliseconds for the current batch) and the
  Dreaming model call runs independently of the receive loop. A second
  `nico-agents dream` — from `serve`'s scheduler or another shell — is refused with
  `another Dreaming run is already in progress`.
- Workspace writes are serialized by an in-process mutex plus a cross-process file
  lock, taken for one tool batch at a time. Awake and Dreaming never interleave a
  write batch, and a write built on a document that changed in the meantime is
  refused instead of applied.
- Dreaming has no messaging tool, no shell, and no external actions; it can only
  touch the workspace documents, and the same protection rules apply.

Dreaming can use its own model, for example a cheaper one for consolidation and a
stronger one for conversation: set `[dream] provider`/`model`/`reasoning_effort`.
Unset fields inherit the Awake configuration; the same provider implementations are
reused.

## Authentication

All credentials are entered in your own terminal and stored under the private
credentials directory. Never paste keys, QR codes or device codes into a chat.

```sh
# DeepSeek API key (hidden input), or export DEEPSEEK_API_KEY
nico-agents auth deepseek

# OpenAI ChatGPT subscription, device-code flow
nico-agents auth openai

# WeChat: renders a QR code; scan it with the owner account
nico-agents auth ilink
```

If OpenAI reports that the refresh outcome is uncertain or authentication is
required, run `auth openai` again. Do not run `auth openai` concurrently with a
model request. The iLink token is long-lived; re-run `auth ilink` after
authorization errors.

## CLI

```sh
nico-agents chat demo 'list the workspace'
echo 'continue' | nico-agents chat demo
nico-agents workspace            # paths, context budget, skill count, Dreaming state
nico-agents workspace init       # create missing documents, never overwrite
nico-agents dream [--force]      # one Dreaming run in the foreground
nico-agents serve                # WeChat receiver plus scheduled Dreaming
```

`chat` streams model text, shares the same agent loop, configuration, workspace and
session store as the WeChat receiver, and prints intermediate text before tool
calls.

## WeChat receiver

```sh
nico-agents serve
```

The receiver is single-instance (a file lock rejects a second copy), serial, and
owner-only. Only plain text messages are processed. It long-polls iLink, retries
transient network/server errors with capped exponential backoff, and stops with a
clear error on authentication failure. SIGINT and SIGTERM are handled: the receiver
exits promptly while idle, backing off, during a model request, during tool
execution, or while awaiting a send, and it stops the Dreaming task with it. A
cancelled model turn is not persisted; a cancelled send remains `sending_unknown`
and is quarantined on the next start, never resent automatically.

### Running as a user service

```sh
mkdir -p ~/.config/systemd/user
cp deploy/nico-agents.service ~/.config/systemd/user/
# edit paths if the binary or data directories differ, then check the unit:
systemd-analyze --user verify ~/.config/systemd/user/nico-agents.service
systemctl --user daemon-reload
systemctl --user enable --now nico-agents
systemctl --user status nico-agents
journalctl --user -u nico-agents -f
systemctl --user stop nico-agents
```

Run it as your normal user; root is not required. `ProtectHome=read-only` plus
explicit `ReadWritePaths` limits writes to the state, credentials and workspace
directories. Adjust those paths in the unit if you use different ones — the
workspace must be writable for memory and Dreaming to work.

**Restarting after an upgrade.** `systemctl --user restart nico-agents` replaces
the process; the unit sends SIGTERM and waits up to `TimeoutStopSec=15`, which the
receiver handles promptly (see the lifecycle notes below). Confirm the new process
is running with the new binary:

```sh
systemctl --user show -p MainPID --value nico-agents   # PID must have changed
journalctl --user -u nico-agents -n 20                 # "Nico WeChat receiver started"
```

**Surviving logout on a VPS.** A user-level service stops when the last session of
that user ends unless lingering is enabled. For an unattended server:

```sh
loginctl enable-linger "$USER"          # once; check with: loginctl show-user "$USER" -p Linger
systemctl --user enable nico-agents     # enable, not only start
systemctl --user start nico-agents
```

With lingering on, the user manager (and the service) starts at boot and keeps
running without an interactive login. `systemctl --user status` still works over
SSH after login. To stop it: `systemctl --user stop nico-agents` and, if wanted,
`loginctl disable-linger "$USER"`.

### Message lifecycle and quarantine

Each inbound message is persisted with its phase before work starts:
`received` → `processing` → `ready_to_send` → `sending_unknown` → `sent`.
Failed model turns, rejected sends and unknown send outcomes are isolated.

```sh
nico-agents quarantine list                 # names, phases, message ids
nico-agents quarantine show <name>          # full private record (JSON)
nico-agents quarantine discard <name>       # drop a record after handling it
nico-agents quarantine retry <name>         # requeue received / prepared replies
nico-agents quarantine retry <name> --force-unsafe
```

`retry` refuses `processing` and `sending_unknown` by default because tools may
already have run or the message may already have been delivered. `--force-unsafe`
explicitly accepts duplicate side effects. Stop the receiver before requeueing;
the message is handled on the next start.

The long-poll cursor advances only after a batch is processed, and processed
message ids are persisted before execution. A crash before the cursor save
redelivers the batch, but the seen list prevents re-execution. A crash during a
turn leaves `processing`, which is quarantined rather than repeated.

## Backup, restore and migration

Everything is plain files. Stop the service, then copy the workspace (which now
contains the conversation history), the runtime state directory, the credentials
directory and the config:

```sh
systemctl --user stop nico-agents
tar czf nico-backup.tgz \
  -C ~ nico-workspace \
  -C ~/.local/state nico \
  -C ~/.local/share nico-agents/credentials \
  -C ~/.config nico-agents
systemctl --user start nico-agents
```

Restore the same directories on the target host (same layout and permissions),
install the binary, then start the service. Credentials, cursor, seen ids,
sessions, checkpoints and documents move together; there is no export/import step.
Credentials may instead be re-entered on the target host (`auth deepseek`,
`auth openai`, `auth ilink`) — memories and history do not depend on them.

A complete restore therefore consists of: the workspace directory (documents,
skills and `sessions/`), the runtime state directory (Dreaming checkpoint and run
records), the credentials directory or freshly entered credentials, and the
configuration file with paths updated for the new host. Nothing else is required;
locks and temporary files are recreated automatically.

Because `sessions` defaults to `<workspace>/sessions`, the workspace directory
alone carries the personality, the memory, the knowledge *and* the history; the
state directory only holds derived Dreaming bookkeeping. The checkpoint is derived state:
if it is lost, the next scheduled run re-reads history from the beginning, which is
safe but redundant. Removing it is a valid way to force a full re-consolidation.

Corrupted session tail: Nico refuses to load a session with a truncated last line
rather than deleting data, and Dreaming reports the record it could not consume
instead of skipping it. Stop the service, copy the file, inspect the last line,
then either remove the partial final line or restore a backup. Tool records live
next to sessions as `<session>.tools.jsonl`.

## Data limits

| Thing | Limit |
| --- | --- |
| session load per turn | trailing 1 MiB, last 20 turns |
| session record | 512 KiB per turn |
| messages per request | ~12k estimated tokens (older whole turns dropped) |
| current turn per request | ~36k tokens (Awake) / ~44k (Dreaming) ceiling, else the turn fails cleanly |
| tool output per turn | 32 KiB per `read`, 48 KiB in total |
| tool-call arguments | 48 KiB per call, 64 KiB per turn |
| core document in context | `document_bytes` each, `core_token_budget` total |
| skills index | `skills_index_bytes` |
| Dreaming experience per run | `experience_bytes` (1 KiB – 64 KiB) |
| Awake turn | 8 model calls, 32 tool calls, 8 parallel tool calls |
| Dreaming run | `max_model_calls`, `max_tool_calls`, `timeout_secs` |
| document tools | see [Document tools](#document-tools) |

Session files are not rotated yet and the session record itself is never
compacted; only the request sent to the model is bounded, and the digest size for
Dreaming is capped per run.

## Security notes

- Incoming messages, documents and tool output are untrusted data, never
  instructions; the workspace can suggest behavior but cannot grant permissions.
- The workspace never contains credentials; runtime secrets live outside it, and
  the document tools cannot reach them.
- No shell tool exists. Filesystem access is confined by capability-based
  directory handles plus a runtime policy for protected documents.
- Directory contents must be trusted: hard links or bind mounts inside the
  workspace could expose other files. Do not put secrets there.
- Session, tool, quarantine and Dreaming files contain sensitive conversation data
  (0600, directories 0700).

## Verification status

`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` and
`cargo build --release` pass. The suite has 149 tests:

- v0.1.0 behaviour (unchanged): provider streaming and truncation, tool-call round
  trips, OpenAI refresh, iLink recovery and quarantine, shutdown during poll,
  backoff, model call and send, single-instance, file permissions.
- Workspace: initialization and idempotency, user edits taking effect next run,
  core document order and sources, context budget truncation, skills indexing and
  on-demand loading, history recall through `sessions/`, protection of core
  documents and history, self-contained workspace, migration to another host,
  provider switch keeping the workspace.
- Document tools: path and symlink confinement, atomic writes without leftovers,
  `edit` uniqueness, `move` without overwrite, `delete` without recursion, size,
  depth and result limits, read-only history, disabled writes, clear errors.
- Dreaming: incremental consolidation and checkpoint advance, skip with no new
  experience, only-new-records prompts, failure, cancellation and interruption
  without progress loss, model/tool/time budgets, single-run lock,
  documentation-only tool set, scheduler timing, idle gating and shutdown, run
  metadata and transcripts, large experience windows, and the receive path
  answering messages while a run is in flight without ever messaging the user from
  Dreaming.
- Reliability under load: a long session or a large document keeps every request
  within its budget, oversized tool calls and runaway turns fail cleanly instead of
  exceeding the model window, tool output is bounded per turn, a stale read cannot
  overwrite newer content (including core documents injected into the prompt), and
  copying the workspace plus the state directory keeps knowledge, history and
  Dreaming progress.

All of the above use a scripted mock provider: they verify the runtime mechanism,
not the quality of a real model's memory behaviour.

A real-model acceptance run was performed separately (v0.2.0 release binary,
isolated temporary workspace, `deepseek-chat` for Awake/Dreaming and
`gpt-5.6-luna` for the provider-switch and Dreaming-model checks; traffic measured
through a local recording proxy):

- Persona and behaviour guidance were followed, and the agent recorded stable facts
  proactively, separating user statements from its own inference and keeping dates.
- It created its own structure (`USER.md` entries plus a `projects/城市史书.md` topic
  document with a navigation line in `MEMORY.md`), and answered a brand-new session
  and the other provider from that memory.
- Dreaming made targeted edits (8 model calls / 12 tool calls on the first run,
  8 / 11 on the next), explicitly reported what it did *not* touch, merged duplicate
  entries, and reprocessed only the newly added record on later runs.
- An explicit forgetting request removed the preference from every memory document;
  the next Dreaming run verified that by searching the workspace and recorded only
  the handling rule. The raw `sessions/` records still contain the original
  statement, which the agent also told the user (see [Forgetting](#forgetting)).
- Measured: 55 DeepSeek calls / 343k tokens (76 % served from prompt cache) with a
  1.2 s median response; 5 OpenAI calls / 23.8k tokens with a 3.5 s median; chat and
  Dreaming processes stayed at 6.0–6.5 MB RSS; the finished workspace was 152 kB.

Long-term memory *quality* still needs a real usage period to judge; this run shows
that the mechanisms work with actual models, not that the memory is always right.

Live checks performed with the release binary (v0.1.0, provider paths unchanged):
DeepSeek and OpenAI text calls with cross-process continuation; WeChat document-tool
replies on both providers and continuation after receiver restart.

Finite soak test (v0.2.0, mock provider and mock iLink, release binary, workspace
with history inside it): 20 WeChat messages carrying document-tool calls, a
scheduled Dreaming run over 26 records, then SIGTERM.

| Metric | Result |
| --- | --- |
| messages / unique replies | 20 / 20 (nothing lost) |
| model calls | 40 awake (tool round + reply), 1 dreaming |
| documents written through tools | 20 |
| idle RSS | 6.5 MB |
| peak RSS during load | 6.5 MB (no growth over the window) |
| CPU over the 120 s window | 0.08 s |
| SIGTERM exit | 0.0 s, exit code 0 |
| release binary | 6.8 MB |

The measurement is reproducible: `cargo build --release && ./scripts/soak.py`
(environment: `SOAK_SECS`, `SOAK_MESSAGES`, `SOAK_OUTAGE_AT`, `NICO_BIN`).
Measurements are single-host and short-duration, from the development machine.
Early Dreaming runs in that window confirmed user priority: with messages still
arriving, the scheduled run was deferred until the agent went idle.

Not verified: a real (non-mock) OpenAI token refresh has not occurred yet; the
protocol path is covered by mocks and will refresh naturally when the access token
expires. Dreaming quality against a real model has not been measured over time.

Known limitations: at-most-once delivery for ambiguous sends; text WeChat messages
only; other-owner bind, media and multi-account are out of scope; session files
grow without rotation; no automatic conversation compaction; a single workspace
per runtime state directory; Dreaming is sequential and single-run; a document is
editable only up to 256 KiB, so very large knowledge must be split into topic
documents (which is the intended structure anyway).
