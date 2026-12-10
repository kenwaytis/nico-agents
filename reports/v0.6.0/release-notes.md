# Nico Agents v0.6.0 — Continuous Agent Runtime

> **Bound the context, not the agent.**
>
> **Continuous Agent, Ephemeral Context.**

Nico Agents **v0.6.0** transforms Nico into a continuous, always-available personal agent runtime capable of sustaining long-running tasks across minutes, hours, or days without artificial model-call, tool-call, or fixed-context ceilings — while preserving Nico's core philosophy: single binary, zero databases, zero new external crates, local-first Markdown/JSONL documents, and low VPS memory footprint.

## Highlights

### 1. All Artificial Execution Limits Removed
- Removed per-turn and per-Dreaming caps on model calls, tool calls, cumulative tool argument/output bytes, cumulative image counts, fixed 12k/36k/44k context windows, fixed 20-turn / 1 MiB session history truncation, Dreaming wall-clock timeout, and Dreaming total experience caps.
- Retained single-operation resource protection: per-request HTTP timeouts, streaming `read` pagination, single-result output bounds with private `0600` temp-file spilling for both `bash` and `web_fetch`, image decode limits, and single-call argument guards.

### 2. Model Context Window Awareness (`src/context.rs`)
- Recognizes real context windows and max-output reserves across DeepSeek and OpenAI models, supports explicit `context.window_tokens` overrides (`"auto"` by default), and provides an explicit conservative fallback (32,768 tokens with diagnostics in `status`/`doctor`) for unknown models.
- Parses actual provider `usage` tokens from SSE streams, calibrates lightweight local token estimation without adding heavy tokenizer crates, and detects provider `ContextOverflowError` across HTTP 400/413/422 and SSE error payloads.

### 3. Unified Automatic & Manual Context Compaction (`src/compaction.rs`)
- Shared identically by Awake and Dreaming (`[context.compaction]`: `enabled = true`, `threshold = 0.75`, `target_ratio = 0.30`).
- Runs inside active Agent Loops without terminating the task, accounts for output token headroom, preserves atomic `assistant(tool_calls) + tool` pairing across compaction boundaries, preserves activated skill references for reload, supports optional independent compaction models (`context.compaction.{provider,model,reasoning_effort}`), supports chunked splitting on oversized transcripts, and never corrupts the session if compaction fails.
- Manually trigger or inspect compaction with `nico compact [session] [--status] [--json]` or `/compact` in `nico chat`.

### 4. Append-Only Sessions with Compaction Records & Rebuildable Index (`src/session.rs`)
- **Compacting context never deletes history.** Raw records remain intact and append-only in `<session>.jsonl`; each compaction appends a structured `CompactionRecord`.
- A disposable, rebuildable `<session>.index.json` sidecar enables O(active_window) context loading without rescanning old history or growing resident memory with session age.

### 5. Incremental Long-Task Persistence, Side-Effect-Safe Recovery & Cancellation (`src/task.rs`)
- Incrementally persists user prompts, assistant responses, tool start/finish logs (`<session>.tools.jsonl`), and task phases (`<state>/tasks/<session>.json`).
- Crash recovery replays completed tools from `.tools.jsonl` without re-execution, runs pending/read-only tools, and blocks in-flight side-effectful tools (`bash`, `write`, `edit`, `web_*`) with unknown outcome (`needs_confirmation = true`) instead of blindly re-executing them.
- Cross-process task inspection and cancellation via `nico task status` and `nico task cancel [session]`, plus a non-budget `StuckLoopGuard` for repeated identical failing tool calls.

### 6. Calendar-Driven Daily Session Rotation & Continuous Dreaming (`src/lifecycle.rs`, `src/tz.rs`, `src/dream.rs`)
- Pure-Rust, zero-dependency TZif / `/etc/localtime` / POSIX TZ / DST calendar scheduler defaulting to `[dream].schedule = "04:00"`, `timezone = "local"`, `idle_secs = 300`, and paginated `experience_page_bytes = 65536`.
- Defers rotation cleanly when a foreground task is active (marking rotation `pending`), yields Dreaming immediately on incoming user messages while preserving committed pages and pending rotation, merges multi-day outages into a single consolidation pass, handles DST transitions and backward clock jumps idempotently, and still rotates/archives sessions under `sessions/archive/<YYYY-MM-DD>/` when `dream.enabled = false` without prematurely advancing `dream-state.json` checkpoints.

## Upgrade & Backward Compatibility

From v0.4.3+, run `nico update` (or `nico update --yes` for automation). Existing v0.5.0 installations upgrade seamlessly with zero manual migration:
- Legacy config keys (`dream.interval_secs`, `dream.max_model_calls`, `dream.max_tool_calls`, `dream.run_timeout_secs`, `dream.timeout_secs`, `dream.experience_bytes`) load cleanly without failing startup and no longer impose execution limits (`experience_bytes` automatically falls back to `experience_page_bytes`). Run `nico doctor` to see any deprecated keys and `nico config unset <key>` to tidy them up.
- Existing JSON-array session files, active sessions, memories, skills, credentials, saved `[update]` release-source/mirror settings, WeChat iLink recovery state, and root/non-root systemd services continue working untouched.
- Full 4-language UI localization (`en`, `zh-CN`, `zh-TW`, `ja`) is maintained across all new commands, configuration keys, status panels, and diagnostics.

## Known Boundaries & Verification Scope

- **Side-effect-safe crash recovery:** When a crash occurs mid-flight inside a potentially side-effectful tool (`bash`, `write`, `edit`, `web_search`, `web_fetch`) with no completion record in `<session>.tools.jsonl`, Nico intentionally refuses to blindly re-execute the tool and marks the task `blocked` (`needs_confirmation = true`) for operator inspection.
- **Single-writer session lock:** Each session file holds an exclusive `flock` while an active turn is running; running `nico compact` against a session currently busy in `nico serve` reports that the session is in use rather than racing or corrupting state.
- **OS-account trust model:** Consistent with v0.4.0–v0.5.0, `bash` runs with the deploying OS account's privileges (`root` if deployed as root); external-action prohibitions during Dreaming remain prompt/guidance-enforced rather than an OS sandbox.
- **Pre-release testing boundary:** Automated pre-release tests verify runtime mechanics, multi-pass compaction, provider overflow recovery, daily rotation/DST transitions, crash recovery, and installer/update flows against deterministic mocked providers and clocks; long-duration real-provider behavior (DeepSeek, OpenAI ChatGPT subscription, live WeChat iLink) will continue to be validated and refined in v0.6.x production use.

Each release archive contains the single `nico` binary for its platform. Check downloads against `SHA256SUMS`; both `install.sh` and `nico update` verify checksums automatically.

Documentation: [English](https://github.com/kenwaytis/nico-agents/blob/v0.6.0/README.md) · [简体中文](https://github.com/kenwaytis/nico-agents/blob/v0.6.0/README.zh-CN.md) · [繁體中文](https://github.com/kenwaytis/nico-agents/blob/v0.6.0/README.zh-TW.md) · [日本語](https://github.com/kenwaytis/nico-agents/blob/v0.6.0/README.ja.md) · [Changelog](https://github.com/kenwaytis/nico-agents/blob/v0.6.0/CHANGELOG.md)
