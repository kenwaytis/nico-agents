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
        │  workspace   │  │ tools      │  │ session store  │
        │  documents   │◀─│ bash, read │─▶│ JSONL append-  │
        │  skills      │  │ write,edit │  │ only history   │
        └──────────────┘  └────────────┘  └┬───────────────┘
                ┌──────────────────────────▼───────────────┐
                │ Dreaming: checkpoint, digest, scheduler  │
                └──────────────────────────────────────────┘
```

Modules:

| Module | Responsibility |
| --- | --- |
| `src/main.rs` | Process entry: build the runtime, call `cli::main`, set the exit code |
| `src/cli.rs` | Command line surface: parser, help, exit codes, dispatch, compatibility commands |
| `src/i18n.rs` | Supported languages (`en`, `zh-CN`, `zh-TW`, `ja`), compile-time `locales/*.toml` catalogs, priority & fallback resolution |
| `src/setup.rs` | The wizard: language first on a fresh configuration, then six steps orchestrating workspace, model/Web auth, service and status |
| `src/configure.rs` | Surgical TOML editing with validation through the runtime parser |
| `src/prompt.rs` | Line-based menus, confirmations, hidden input, non-TTY refusal |
| `src/ux.rs` | The only place with ANSI sequences: palette, symbols, width, spinner |
| `src/art.rs` | Character art selection, accent colouring, ASCII/width fallbacks |
| `src/service.rs` | systemd user unit: generation, install/remove, lifecycle, status parsing, linger, logs |
| `src/status.rs` | The status board and its vocabulary, from systemd, runtime record, credentials, Dreaming |
| `src/doctor.rs` | Non-destructive checks with actionable advice and JSON output |
| `src/update.rs` | Release lookup, version comparison, checksum, archive extraction, staged swap |
| `src/install.rs` | Installation identity, atomic binary swap, backup/restore, compatibility link |
| `src/uninstall.rs` | Removal with data-preserving defaults and strict `--purge` boundaries |
| `src/state.rs` | The runtime status document written by `serve` |
| `src/paths.rs` | XDG paths, `~` expansion, atomic file replacement, removal boundaries |
| `src/config.rs` | Configuration file plus environment overrides, validated ranges |
| `src/agent.rs` | One agent loop for both modes: context, model call, tool batch, budgets, cancellation |
| `src/workspace.rs` | Workspace initialization, default documents, layered context assembly |
| `src/skills.rs` | Standard Agent Skills: safe YAML parsing, validation, multi-source discovery, conflicts, persistent state, install, legacy migration, `/skill` |
| `src/tools/` | Four general-purpose tools, truncation, image processing, env auditing, process-group cleanup |
| `src/tools/web.rs` | Optional Awake-only standalone DeepSeek Search and Fetch; URL validation, bounded async HTTP, retry and output formatting |
| `src/session.rs` | Append-only JSONL conversation store, incremental reads, transcript view |
| `src/dream.rs` | Dreaming checkpoint, experience selection, run lifecycle, scheduler, run lock |
| `src/runtime.rs` | Activity/cancellation signal, workspace write lock, time helpers |
| `src/model.rs`, `src/openai.rs` | DeepSeek OpenAI-compatible streaming; OpenAI Codex streaming and token refresh |
| `src/ilink.rs` | WeChat iLink receiver, message phases, quarantine, progress observer |
| `src/auth.rs` | Private credential storage outside the workspace |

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

### D2 — Four general-purpose tools (`bash`, `read`, `write`, `edit`) (revised in v0.4.0)

**Requirement:** as model capabilities improve, the harness should get simpler
rather than accumulate specialized business or filesystem wrapper tools.
Everything is Doc remains Nico's data and memory philosophy, expressed through
the workspace and system prompt rather than tool-API constraints.

**Decision:** expose four general-purpose native tools modelled after Pi (`pi-mono`):
`bash` (fresh non-interactive shell, workspace cwd, process-group cleanup,
timeout/cancellation, tail truncation + private temp-file spill), `read`
(streaming UTF-8 text pagination + native image reading/resizing), `write`
(atomic `O_CREAT | O_EXCL` create-only — intentionally refusing overwrite unlike
Pi), and `edit` (exact, unique, non-overlapping multi-replacement with BOM/CRLF
preservation, concurrency checks, permission preservation, and windowed diff —
intentionally without Pi's fuzzy matching). The v0.2/v0.3 tools (`list`,
`search`, `move`, `delete`) were removed with no aliases; OS tools (`ls`, `find`,
`rg`, `grep`, `mv`, `rm`) replace them via `bash`.

**Trade-off:** existing sessions referencing legacy tool names still load and
replay cleanly, but models no longer receive the removed tools. The optional Web
tools are described separately in D19.

### D3 — OS account as the trust boundary, semantic guardrails for core docs (revised in v0.4.0)

**Requirement:** introducing `bash` turns Nico into a general-purpose computer
agent; tool-layer path confinement (`cap-std`) is no longer a complete security
boundary because `bash` can reach anything the OS account can.

**Decision:** drop `cap-std` pseudo-sandboxing and adopt an explicit, honest
trust model: the workspace is the default working directory and memory space,
not a sandbox, and the deploying OS account provides the real isolation
boundary. `bash` strips known API keys and Nico/iLink secret environment
variables (`DEEPSEEK_API_KEY`, `OPENAI_API_KEY`, `OPENAI_ACCESS_TOKEN`,
`OPENAI_REFRESH_TOKEN`, `NICO_*TOKEN*`, `ILINK_*TOKEN*`, etc.) from child
environments. `write` and `edit` retain lightweight semantic guardrails refusing
direct mutation of `<workspace>/{AGENTS,SOUL,DREAM}.md` and `<sessions>/`, and
system prompts instruct Nico on boundaries and prompt-injection defense. Legacy
deployments with `allow_write = false` fail closed at startup rather than
silently enabling `bash`, requiring explicit operator confirmation of the v0.4.0
OS-account permission model. Running as `root` emits clear warnings during
install, setup, and `doctor` because `bash` runs with root privileges.

**Rejected:** command blocklists/allowlists, shell AST inspection, pseudo-chroot
wrappers, or per-mode filesystem policy. Both Awake and Dreaming receive the
same four local tools. While a shell is running, timeout, Dreaming cancellation, and
runtime shutdown send `SIGKILL` to its Unix process group (`kill(-pgid, SIGKILL)`).
On normal shell exit, Nico immediately disarms the guard after reaping the shell
(avoiding PID/PGID reuse races) and closes inherited pipe read ends after the
idle grace window or timeout; background processes intentionally spawned with
`&` that outlive a normally-exited shell, as well as descendants detached via
`setsid()`/`setpgid()`, are not forcefully killed by Nico (under systemd,
stopping the service unit cleans up the cgroup).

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
| one `read` / `bash` / Web result | 2000 lines or 32 KiB | a single file or command cannot flood a request; `read` streams fixed-size chunks with bounded scan/memory; `bash` spills full output to a private `0600` temp file (10 MiB cap, bounded ring + stale cleanup) |
| image decoding in `read` | 20 MiB raw, 16384 px edge, 32 MP, 128 MiB decode alloc; resized to ≤2000×2000 / 2 MiB base64 | prevents decompression bombs from OOM-killing a small VPS |
| tool output per turn | 48 KiB text; at most 4 images / 8 MiB base64 | a sequence of calls or images cannot exhaust context or VPS RAM |
| persisted image history | base64 stripped before writing `<session>.jsonl` | keeps session logs compact; models can re-`read` an image if needed later |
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
tool store therefore records the SHA-256 digest of every file this run saw — read
through `read`, created/updated through `write`/`edit`, *or* injected into the
system prompt — and refuses `edit` when the file no longer matches: the model gets
"changed since you read it; read it again" and has to merge explicitly. `edit`
also re-checks the file's revision metadata immediately before atomic rename.

What is and is not covered:

- Covered: any file the run read (up to 2 MiB, including core documents loaded
  into the context) that is modified afterwards by the user, another process, or
  the other mode before `edit`.
- Covered: `write`/`edit` races, because the workspace lock serializes `write`/`edit`
  tool batches, and `write` uses atomic `O_CREAT | O_EXCL` so it never overwrites
  an existing file.
- Not covered, by design: arbitrary shell mutations executed through `bash`, files
  larger than the 2 MiB digest window, or hard links / bind mounts.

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

### D8 — Sessions stay append-only, and `write`/`edit` refuse direct mutation (revised in v0.4.0)

**Requirement:** raw history must stay traceable and protected from accidental
agent edits, while being reachable during recall.

**Decision:** the session store keeps its v0.1.0 format (one JSON array per line,
one line per turn) and lives at `<workspace>/sessions` by default, so the workspace
is a complete archive of personality, memory, knowledge and raw experience. In
v0.4.0 there is no virtual read-only mount shadowing `sessions/`: `read` and
`bash` inspect raw session records on demand, while `write` and `edit` refuse
any path inside `<sessions>/` as a lightweight semantic guardrail (not a sandbox
against `bash`). A configuration value (`sessions` / `NICO_SESSIONS`) can place
history elsewhere (for example the v0.1.0 `<home>/sessions` layout). Dreaming
transcripts live in `<state>/dreams/`, outside the workspace and outside the
user's history, because they are runtime records rather than experience.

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

### D11 — The CLI is the product surface, and setup is only an orchestrator

**Requirement:** a single command that installs, configures and runs Nico, without
introducing a second configuration system or a second auth path.

**Decision:** `cli.rs` parses arguments by hand and dispatches; `setup.rs` asks
questions and then calls the parts that already exist (`workspace`, `auth`,
`openai::login`, `ilink::login`, `configure`, `service`, `status`). Setup owns no
state of its own and writes nothing except the configuration file, atomically,
step by step.

**Rejected:** `clap` (the command set is small and stable; a dependency for 60
lines of parsing is not worth it), a wizard library (`inquire`/`console`) or a TUI
(`ratatui`), because line-based menus need no raw mode, work over SSH and pipes,
and stay testable. `nico-agents` keeps working as a name and as a command line.

**Consequence:** the CLI is allowed to be verbose; `serve` is not. Nothing in the
receive path constructs a prompt, art, spinner or configuration editor.

### D12 — The service is a systemd unit, generated by the program

**Requirement:** start at boot, survive logout, stop cleanly on SIGTERM, no sudo.

**Decision:** `service.rs` renders a system unit in `/etc/systemd/system` for root, or an XDG user unit for other users, from the real binary, HOME, XDG and configuration paths, plus a whitelist of non-secret instance overrides. It installs atomically and delegates lifecycle operations to the corresponding systemd scope. Logs are journald entries. Linger is relevant only to user units and is never changed silently. A managed legacy root user unit is migrated transactionally: its bytes, enabled state and running state are captured first; the new unit is written and reloaded before the old one is stopped; a failed enable/start restores the old unit and does not start a service that was not running before. An unreachable user manager aborts before any change, and an incomplete rollback reports the exact recovery commands. User data and credentials are never part of the transaction.
The unit carries a marker line so `nico service uninstall` only removes a unit the
program wrote.

**Rejected:** PID files, a log rotator, a supervisor loop, an `init.d` script, and
strong `ProtectHome`/`ProtectSystem` sandboxing that would break workspace writes.

**Trade-off:** no systemd means no background service; the commands then say so
and point at `nico serve`, which is the same program in the foreground.

### D13 — One small status document instead of IPC

**Requirement:** `status` must distinguish "configured" from "connected" and
"running" without inventing a management API.

**Decision:** the receiver keeps `<state>/runtime.json` up to date: PID, start
time, phase (`starting`, `receiving`, `backoff`, `stopped`), the last successful
poll and the last message. It is written on start, on phase changes and on a
20-second heartbeat, always atomically. Everything else comes from sources that
already exist: systemd for the service, the credential files for authentication,
the Dreaming checkpoint and run lock for Dreaming.

**Rejected:** a Unix socket, a control HTTP server, a message queue. All three
would be new infrastructure for one screen of text.

**Staleness is explicit:** a heartbeat older than 90 s is never reported as
connected; the board says `Last known`.

### D14 — Update is a staged swap with a proven candidate

**Requirement:** update without ever leaving the user with a broken installation.

**Decision:** `update.rs` downloads the published archive for the platform,
verifies it against `SHA256SUMS`, extracts exactly one member with a bounded
reader that rejects absolute paths, `..`, symlinks and unknown entry types, runs
`--version` on the candidate, and only then swaps it in with an atomic rename in
the target directory, keeping the previous binary as `nico.prev`. If the service
was running it is stopped first and restarted afterwards; a failed restart
restores the old binary and starts it again. `install.rs` owns all file movement,
and refuses to touch a `cargo` or package-manager installation.

**Rejected:** a second raw-binary artifact (doubles the release size), shelling
out to `tar` (new runtime dependency), and in-place writes (no rollback).

**Trade-off:** `flate2` is a new dependency, because a gzip decoder is not
something to hand-roll; the archive reader on top of it is ~90 lines of bounded
parsing with tests for traversal, symlinks and oversize members.

### D15 — The character is static text generated offline

**Requirement:** an original character with a recognisable terminal presence, no
runtime image processing, no external assets.

**Decision:** the portrait is authored as Braille dot paths in
`scripts/brand/gen_art.py` (shapes, fills, dithering), rendered to `.txt` plus an
`.accent` file that marks which cells get the brand colour, and compiled into the
binary with `include_str!`. `art.rs` only chooses a form (full, compact, ASCII,
none) by terminal width, Unicode support and `NICO_ART`, and paints it.

**Rejected:** an image crate, ANSI art generated per run, a state machine for
animations, six full-size portraits (the moods exist as compact variants to keep
the binary small).

### D16 — The installer distributes, the program configures

**Requirement:** `curl … | bash` must work without the script re-implementing
configuration.

**Decision:** `install.sh` detects the platform, fetches the release, verifies the
checksum, validates the archive member list, installs atomically, stops a running
service through systemd, and then `exec`s `nico setup` with stdin redirected to
`/dev/tty`. It reads nothing from standard input, so a piped script can never be
mistaken for an answer, and it writes no configuration, no credentials and no
workspace of its own.

**Rejected:** a bash setup wizard, editing shell profiles, using `sudo`, or a
second copy of the binary under the old name.

### D17 — Compile-time TOML catalogs and strict UI/agent language boundary (v0.4.2)

**Requirement:** support `en`, `zh-CN`, `zh-TW`, and `ja` across the installer and the binary without external locale directories, heavy i18n crates, runtime translation APIs, or altering agent conversation behavior or JSON schemas.

**Decision:** embed `locales/{en,zh-CN,zh-TW,ja}.toml` directly into the binary via `include_str!` in `src/i18n.rs` using the existing `toml` dependency, resolve process language cleanly as `--lang` > `NICO_LANG` > `config.toml` (`language`) > `en` (never OS locale), calculate terminal columns by Unicode/CJK display width (`src/ux.rs`), and sync the installer's `[installer]` keys from the same TOML source into `install.sh` via `scripts/sync-installer-i18n.py`. Leave workspace documents, system prompts, model replies, `state.json`, and `--json` schemas invariant in English.

**Rejected:** Fluent/GNU gettext runtime frameworks, external locale asset directories (would violate single-binary portability), reading `LANG`/`LC_*` automatically, and prompting the LLM to reply in the UI language.

## Workspace after a first run

```text
<workspace>/
├── AGENTS.md       # from template, user-owned (write/edit guardrail)
├── SOUL.md         # from template, user-owned (write/edit guardrail)
├── USER.md         # from template, agent-maintained afterwards
├── MEMORY.md       # from template, agent-maintained afterwards
├── DREAM.md        # from template, user-owned (write/edit guardrail)
├── skills/         # autonomous procedural memory (standard SKILL.md; .archived/ for retired)
└── imported-skills/# external skills installed via `nico skills install` (read-only, disabled by default)
```

Conversation history sits inside the workspace by default (`write`/`edit` refuse direct mutation):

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
├── skills-state.json          # persistent enable/disable state per source and skill name (0600)
├── skills.lock                # cross-process lock for skill state, install and migration
├── runtime.json               # what the receiver is doing (status reads this)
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

## v0.3.0 measurement

Phase 3 added the product surface: CLI, setup, service lifecycle, status, doctor,
updater, character art. Measurement method and caveats are in
[reports/v0.3.0/performance.md](reports/v0.3.0/performance.md); the numbers that
matter for architecture:

| Metric | v0.2.0 | v0.3.0 |
| --- | --- | --- |
| static Linux x86_64 binary | 4.86 MiB | 5.40 MiB (+11.1 %) |
| release archive (tar.gz) | 2.25 MiB | 2.51 MiB (+11.4 %) |
| static Linux aarch64 binary | — | 4.85 MiB |
| CLI start (median, same host) | 9.5 ms | 8.7 ms |
| threads added to `serve` | — | none |
| new periodic work in `serve` | — | one small status write per 20 s |

The growth is text and code paths that only the CLI reaches. `serve` still builds
its system prompt, calls a provider and executes tool batches exactly as before;
the only new instruction it executes is a throttled `runtime.json` write.

## Growth without runtime growth

The invariant this phase tried to protect: the runtime stays about this size while
the workspace grows. Concretely, nothing in the runtime enumerates knowledge:
there is no registry of memory documents, tasks, projects or skills; the skills
index is rebuilt each run from the directory and capped; Dreaming walks session
files with a fixed budget; and the context builder only ever reads five files.
Adding a thousand documents to a workspace changes nothing in these code paths.

### D18 — Independent release API and download sources (v0.4.3)

Release metadata and artifacts are separate HTTP(S) endpoints. Each resolves
independently from CLI, environment, `[update]` in the existing configuration
file, then the official default. Without a download override, preserve the
API's artifact URLs. With an override, the metadata provides only the version
and asset names; both artifacts are obtained from the selected download source.
Release resolution is independent of model configuration and is not inherited
by the service unit. The installer delegates optional persistence to the
newly installed binary so shell code never edits TOML. This preserves the
existing deployment account and configuration path, without a separate store.

A selected release source supplies executable code. HTTPS protects transport;
SHA-256 verifies integrity against the supplied manifest, not publisher identity.
No automatic third-party fallback and no release signing are implemented.

### D19 — Standalone DeepSeek Web tools, only in Awake (v0.4.4)

**Requirement:** search for current facts or read a URL with either model provider
without depending on model-native web tools, a browser, or a new storage layer.

**Decision:** use reqwest and Tokio to POST only the search query/count or the URL
(with its existing Bearer credential) to the official DeepSeek `/v1/tools/search`
and `/v1/tools/fetch` endpoints. The Web endpoint is fixed and never inherited from
a custom model base URL. At the start of an Awake turn, register both tools and
append runtime-only guidance if `[web].enabled` (default true) and a locally usable
DeepSeek key are available. Dreaming never registers or executes them. Setup uses
the existing credential file; Status and Doctor report configuration without
probing the Web endpoints. No existing workspace document is changed.

Each call has a 2 MiB streaming response cap and a single `timeout_secs` deadline
covering the request, body and any backoff. Retry at most once for transient
transport/status errors before a successful response; honor numeric `Retry-After`
when it fits the deadline, and otherwise return the error. Never follow a redirect
from the Web API itself. Release the workspace write lock around Web calls, even
in a mixed tool batch. Tool IDs, bounded results and normal session traces use the
existing pipeline. Fetch preserves Markdown up to the existing 32 KiB/2000-line
and turn budgets; Search preserves ranked citations and signals omissions.

**Trade-off:** a query or URL leaves the machine for DeepSeek, and the results can
enter the normal model context and session history. URLs are screened for obvious
local targets and embedded credentials; Nico does not resolve target DNS or make
its own requests to target sites. DeepSeek's service enforces target network
policy and bills per successful request with results, not per token or result.

### D20 — Standard Agent Skills & Dreaming Procedural Learning (v0.5.0)

**Requirement:** give Nico durable procedural memory that accumulates and
improves across real experience, stays portable across model providers and
other Agent Skills-compatible clients, and requires no database, vector store,
file watcher, or plugin daemon.

**Decision:** implement the open Agent Skills standard (`agentskills.io/specification`)
in `src/skills.rs` using `yaml-rust2` (pure Rust, YAML 1.2, event-bounded and
alias-free pre-scan to block YAML bombs). Separate skill ownership cleanly on
the filesystem:

- `<workspace>/skills/` — autonomous procedural memory managed by Nico (enabled
  by default; retirements archive recoverably to `skills/.archived/<name>/`).
- `<workspace>/imported-skills/` — user-installed external skills (read-only to
  Nico; disabled by default until explicitly enabled).
- `[skills].extra_dirs` — opt-in read-only external directories (empty by
  default; Nico never scans other agents' directories automatically).

Discovery runs fresh on every agent run under strict file, frontmatter, and
count caps; active skills enter the system prompt as a compact, whole-entry
budgeted (`context.skills_index_bytes`) Level 1 index carrying name,
description, exact `SKILL.md` path, and source. Activation (Level 2) and
supporting resources (`references/`, `scripts/`, `assets/`, Level 3) reuse the
existing `read` and `bash` tools with no extra model-side skill tools. Explicit
activation uses `/skill <name> [message]` in both `nico chat` and WeChat
(channel errors reply cleanly without quarantining). When long-session context
trimming drops earlier turns, previously activated skills are surfaced with
their paths for re-reading.

Conflict resolution is deterministic (`managed` > `imported` > `extra_dirs` in
order) and explicitly surfaced in `nico skills list/validate` and `nico doctor`.
Enable/disable state lives outside the workspace in `<state>/skills-state.json`
(`0600`, atomic writes under `skills.lock`) so external skills cannot modify
their own trust state and `SKILL.md` files stay unmodified. `nico skills install`
validates strictly, rejects symlinks and special files, enforces depth/file/size
limits, stages into a hidden temp directory before atomic rename, never
overwrites, and never executes scripts.

Dreaming integrates procedural learning (Acquire, Refine, Consolidate,
Specialize, Retire) through `DREAM.md`, authoritative runtime rules (so
upgraded v0.4.x workspaces gain procedural learning without overwriting user
`DREAM.md`), and turn-level skill/tool evidence in `session::render_turn`.
Runtime guardrails block `write`/`edit` on `imported-skills/`, `extra_dirs`,
and `<state>/`, confine Dreaming `write`/`edit` strictly inside `<workspace>`,
and keep `web_search`/`web_fetch` unavailable in Dreaming. Consistent with D3,
`bash` remains in Dreaming's 4-tool set for workspace inspection and
organization (`ls`/`find`/`rg`/`mv`) and runs with the deploying OS account's
privileges (including `root` under root deployment); therefore `bash` can
technically bypass `write`/`edit` path guardrails, and prohibiting external
side effects or read-only mutations via `bash` in Dreaming is guidance-enforced
rather than an OS-level sandbox.
Legacy v0.2–v0.4 single-file and frontmatter-less skills in `skills/` stay
discoverable in compatibility mode and migrate safely via `nico skills migrate`
with originals backed up under `skills/.legacy-backup/`.

**Rejected:** a plugin runtime, separate skill-loader LLM tools, a skill
database/scoring/vector engine, background file watchers, remote marketplace or
auto-updating third-party skills, and claiming OS-level sandboxing for `bash`.

**Cross-file boundary note:** single-file edits and state writes are atomic via
rename; multi-file installation and legacy migration use hidden staging
directories validated before rename (and backups on migration) so incomplete
skills are never exposed to discovery, while acknowledging POSIX filesystems do
not provide multi-file cross-directory transactions.
