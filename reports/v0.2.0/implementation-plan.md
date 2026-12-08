# v0.2.0 Implementation Record

Phase: **Personal Agent** (v0.1.0 solved reliable execution; v0.2.0 gives Nico
persistent identity, memory, knowledge, experience and self-organization).

Status: **complete and accepted on 2026-12-08**. Design decisions:
[ARCHITECTURE.md](../../ARCHITECTURE.md). Review and acceptance:
[release-review.md](release-review.md), [real-model-acceptance.md](real-model-acceptance.md).

## What the phase had to achieve

1. A workspace of documents that carries personality, memory, knowledge and
   experience, and that survives model or channel changes.
2. Generic document primitives instead of business tools — meaning is expressed by
   the model, not by the runtime.
3. Layered context with explicit budgets; no whole-workspace injection.
4. Memory as documents, with the agent maintaining its own structure.
5. Skills as procedural knowledge, discovered and loaded on demand.
6. Dreaming: consolidation of experience as a mode of the same agent loop.
7. Runtime-enforced protection of user-owned documents and raw history.
8. Quality defaults for `SOUL.md`, `AGENTS.md`, `DREAM.md`.
9. Resources fit a 2 vCPU / 4 GiB VPS; no database, embeddings or extra processes.

## Issue breakdown and outcome

| Issue | Delivered |
| --- | --- |
| 01 Workspace foundation | `workspace.rs`: templates, idempotent init, private permissions, credential/state separation checks; `[context]`/`[dream]` configuration |
| 02 Document primitives | `tools.rs`: seven primitives, path/symlink confinement, atomic writes, unique edits, no-overwrite moves, non-recursive deletes, size/depth/result limits, policy table |
| 03 Context and recall | `workspace.rs` prompt builder (fair budget shares, source markers, truncation notices), `session.rs` transcript view with tool traces, `sessions/` read-only mount |
| 04 Memory and skills | default documents teach recording rules and organization; `MEMORY.md` is a summary plus navigation; skills index + on-demand loading; no memory manager |
| 05 Dreaming | `dream.rs`: checkpoint, incremental selection, run lifecycle, budgets, single-run lock, scheduler with idle gating, cancellation, own model configuration, run transcripts/metadata |
| 06 Integration and acceptance | 149 tests, CLI tests, receiver-level interaction tests, soak script, real-model acceptance, docs |

## Module map (new or substantially changed)

| Module | Role |
| --- | --- |
| `src/workspace.rs` | workspace init, templates, context assembly, skills index |
| `src/tools.rs` | document primitives, policy, stale-write detection, limits |
| `src/dream.rs` | checkpoint, experience selection, run lifecycle, scheduler |
| `src/runtime.rs` | activity/cancellation signal, workspace write lock, digest, time |
| `src/agent.rs` | one agent loop for both modes, budgets, request trimming |
| `src/session.rs` | session store, incremental reads, transcript/tool views |
| `src/config.rs` | configuration with validated ranges |
| `src/main.rs` | `chat`, `serve`, `dream`, `workspace`, `auth`, `quarantine` |

## Design decisions taken in this phase

The full rationale is in [ARCHITECTURE.md](../../ARCHITECTURE.md); the short list:

1. Workspace is a plain directory; the runtime knows only five core names and
   which three are user-owned.
2. Seven primitives, no business tools.
3. Policy in the runtime, presentation in documents; identical policy for both
   modes.
4. Core documents injected with fair budget shares; everything else on demand.
5. Dreaming is a mode, not a pipeline.
6. Checkpoint by byte offset and turn count per conversation record.
7. One writer at a time; user activity wins; stale writes refused.
8. Sessions append-only, mounted read-only, now living inside the workspace by
   default.
9. Dreaming may use its own model; unset fields inherit.
10. Every configurable value has a validated range; every read is bounded.

## Verification at the time of completion

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` (149 tests), `cargo build --release`: all clean.
- Soak (`scripts/soak.py`, release binary, mock provider/iLink, 120 s): 20/20
  messages answered, 40 awake + 1 Dreaming model call, flat RSS ~6.5 MB,
  0.07 s CPU, SIGTERM exit in 0.0 s, exit code 0.
- Real-model acceptance with isolated state: see
  [real-model-acceptance.md](real-model-acceptance.md).
