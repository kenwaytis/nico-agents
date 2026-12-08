# v0.2.0 Release Review

Independent review carried out after feature freeze. Scope: verification and
defect repair only — no new features, no redesign. Reviewed areas: Dreaming
checkpoint integrity, logical concurrency, document protection, context budgets,
backup/migration semantics, forgetting, v0.1 regressions, default documents,
documentation accuracy, dead code.

## Confirmed defects and fixes

| # | Finding | Evidence | Fix |
| --- | --- | --- | --- |
| P1 | A stale read could silently overwrite newer content (Awake vs Dreaming vs a separate `chat` process); atomic writes protect the file, not the content | Two document stores on one directory: A reads, B writes, A's `write` succeeded and lost B's change | The store records a digest of every document the run saw (tool reads *and* core documents injected into the prompt) and refuses `write`/`edit`/`delete` when the file changed: `changed since you read it; read it again`. Write-write races are closed by the per-batch workspace lock |
| P2 | A Dreaming run interrupted by a crash left no trace: the checkpoint still said `completed`, so a retry could duplicate work without warning | Code path: state was saved only after the run | The attempt is persisted as `running` before the workspace is touched; the next run treats `failed`/`cancelled`/`running` as unfinished and says so in its prompt |
| P3 | Requests were bounded by loading (1 MiB of history) rather than by content: a tool-heavy session loaded ~991 KB, a single `read` returned 150 KB, tool output per turn was unbounded — a request could exceed the model window and the session then failed every turn | Probe: 20 tool-heavy turns loaded 991 KB | Three content bounds: 32 KiB per `read`, 48 KiB tool output per turn, ~12k tokens of earlier messages per request (whole turns dropped). Session records stay complete |
| P4 | The read-only `sessions/` mount could read non-record files from the session directory (credentials, if misconfigured) | Probe: `read sessions/ilink-state.json` returned the token | History reads accept only `.jsonl` records and `.tool.jsonl` traces; configuration additionally rejects a session directory that overlaps the credentials directory |
| P5 | `dream.experience_bytes` accepted up to 1 MiB, which makes the consolidation prompt itself impossible to send | Arithmetic vs a 64k window | Window capped at 64 KiB and matched to the Dreaming turn ceiling |
| P6 | Run-id collisions (same second) could overwrite Dreaming run metadata | Code path: only `.jsonl` was checked | Both `.jsonl` and `.json` are checked |
| P7 | Secondary: the receiver could panic on a malformed `seen` list; AGENTS.md duplicated tool schemas; DREAM.md had no explicit forgetting rule; two test-only APIs and one over-wide constant existed | Review | Non-panicking path, de-duplicated guidance plus one recovery hint, explicit forgetting rule, dead code removed |

Second review round, three questions:

| Question | Answer |
| --- | --- |
| Can a user message cancel a Dreaming run started by a separate CLI process? | **No.** `Activity` is in-process; only the receiver's own scheduler run is cancelled. Verified: a 12 s Dreaming call started by `nico-agents dream` ran to completion while the receiver answered a message immediately; a second `dream` was refused by `dream.lock`. Interaction is not blocked (writes are serialized per batch). Documentation and acceptance steps were corrected |
| Can a huge user input, Dreaming input or tool-call sequence still exceed the request budget? | Three holes were confirmed and closed: unbounded tool-call *arguments* (now 48 KiB per call / 64 KiB per turn, refused before execution and replayed with a marker), no hard ceiling for one turn (now ~36k tokens Awake / ~44k Dreaming, failing cleanly with nothing recorded), and the Dreaming prompt limit (matched to the ceiling) |
| Is forgetting persistent across time, sessions and Dreaming runs? | **Only through model compliance.** No tombstone; the runtime keeps `sessions/` append-only. Verified in real use that documents are cleaned and Dreaming does not reintroduce the fact, and that raw history still contains it. Limits documented in README and [known-limitations.md](known-limitations.md); no subsystem added |

## Verification after the fixes

- 149 tests (up from 131), including new coverage for stale writes, history read
  filtering, request/tool-output/argument bounds, clean turn overflow, interrupted
  Dreaming recovery, multi-session incremental draining, migration durability and
  the session/credential separation guard.
- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test`, `cargo build --release`: clean.
- Soak unchanged: 20/20 unique replies, 40 awake + 1 Dreaming call, ~6.5 MB RSS,
  0.07 s CPU over 120 s, SIGTERM 0.0 s.
- New documentation: request-bound table in ARCHITECTURE, Dreaming process boundary,
  forgetting semantics, complete restore list, and a dedicated decision record for
  forgetting (D6b).

## Deliberately not changed

- No cross-process cancellation channel (interaction latency is already unaffected;
  it would be a new control plane).
- No forgetting subsystem (semantic matching is out of scope; limits documented).
- No further abstraction or refactoring: the review was scoped to confirmed defects.
