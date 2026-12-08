# Known Limitations — v0.2.0

These are accepted limitations of the current design, recorded so they are not
mistaken for defects and not "fixed" by adding subsystems. Each entry says what is
not guaranteed and what the operator can do about it.

## Memory and forgetting

- **Forgetting is model behaviour, not a runtime guarantee.** The agent is
  instructed (in `AGENTS.md`, both modes, and in `DREAM.md` for consolidation) to
  delete the records and never reintroduce the fact. There is no tombstone,
  blocklist or redaction pass, so a model that ignores the instruction, or one that
  re-derives the fact from old records it reads for context, can write it back.
- **Raw history is retained.** `sessions/` is append-only and the agent cannot
  rewrite it. A forgotten fact stays in the raw record until the operator edits or
  deletes that record while the service is stopped.
- **A retried or interrupted Dreaming run re-processes the same window** (it must,
  to avoid losing experience), so it may see the fact again. The prompt warns that
  the previous attempt did not finish; compliance is up to the model.
- **Practical reinforcement**: add "不要提起 X" to the boundary section of
  `USER.md` — the agent treats that section as binding.

## Dreaming

- **A Dreaming run started by a separate `nico-agents dream` command cannot be
  cancelled by messages the receiver gets.** Cancellation is in-process; the
  separate run finishes within its own budget and timeout. Interaction is still not
  blocked (writes are serialized per tool batch, and the model call runs
  independently). Concurrency is guarded by a cross-process lock: a second run is
  refused.
- **Consolidation is sequential and single-run.** No parallel or distributed
  Dreaming.
- **Backlog is drained over runs.** One run processes at most `experience_bytes`
  (default 64 KiB); a heavy day may leave a backlog that the next runs consume.
  This is logged, and nothing is lost.
- **Dreaming quality depends on the model.** Restraint (not rewriting documents) is
  guided by `DREAM.md`; it is not enforced.

## Conversation and delivery

- **Messages are at-most-once.** An ambiguous send is quarantined and never
  resent automatically; resolving it is a manual decision (`--force-unsafe`
  accepts duplicate side effects).
- **Only plain text WeChat messages** are handled; media, other owners and
  multi-account setups are out of scope.
- **Sessions are not rotated.** Files grow append-only. The *request* is bounded
  (earlier turns dropped, tool output and arguments capped, one-turn ceiling), and
  `read`/`search` are bounded, but on-disk history keeps growing. Archive or prune
  old session files manually if a workspace must stay small.
- **No conversation compaction** into summaries; memory consolidation is Dreaming's
  job and is model-driven.

## Context and model limits

- **Repository and context budgets are configured per model.** The runtime bounds
  memory and request size, but it does not probe a provider's context window. Keep
  `context.core_token_budget` plus the skills index comfortably below the window of
  the configured model. Defaults leave roughly half of a 64k window free.
- **One turn cannot be trimmed** (tool calls and results must stay paired), so a
  runaway turn fails cleanly at ~36k tokens (Awake) / ~44k (Dreaming) instead of
  overflowing. The failed turn is not recorded; continue in a new message.
- **A single `write` carries at most 48 KiB of arguments**; larger documents are
  grown with `edit`. Documents themselves are editable up to 256 KiB.

## Workspace and filesystem

- **Protected documents are identified by top-level name.** `AGENTS.md`, `SOUL.md`
  and `DREAM.md` are protected at the workspace root; a file with a different name
  is an ordinary document. This assumes a case-sensitive Linux filesystem.
- **Directory contents must be trusted.** Hard links or bind mounts inside the
  workspace (which require host access) can alias files; do not put secrets there.
  Credentials and runtime state live outside the workspace and are not reachable
  through the tools.
- **One workspace per runtime state directory.** Multiple agents each need their own
  `home` and `workspace`.
- **Sessions inside the workspace shadow a physical directory of the same name**:
  the name `sessions` is reserved for the read-only history mount.

## Providers

- **Provider-private state does not cross models.** Switching provider or model
  keeps conversation text, workspace and memory, but not another provider's
  reasoning or tool-call protocol data.
- **A real OpenAI refresh has not been exercised in production**; the path is
  covered by mocks and protects against duplicated refreshes and uncertain
  outcomes.

## Evaluation

- **Automated tests use a scripted provider.** They verify runtime mechanisms, not
  the quality of a model's memory. Long-term memory quality needs a real usage
  period; the acceptance run in
  [real-model-acceptance.md](real-model-acceptance.md) is one data point, not proof.
