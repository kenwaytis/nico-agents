# v0.2.0 Real-Model Acceptance

Acceptance run performed on 2026-12-08 with the release binary and **real models**,
in a completely isolated environment. This record is what the acceptance produced; it
contains no credentials and no production data.

## Environment

| Item | Value |
| --- | --- |
| Build | `cargo build --release`, v0.2.0 |
| Root | `/tmp/nico-acceptance` (temporary, disposable) |
| Home | `/tmp/nico-acceptance/state` |
| Workspace | `/tmp/nico-acceptance/workspace` (sessions inside the workspace) |
| Credentials | temporary XDG data dir; only a *copy* of `openai.json`, DeepSeek key injected through `DEEPSEEK_API_KEY` |
| Providers | DeepSeek `deepseek-chat` (Awake and default Dreaming), OpenAI `gpt-5.6-luna` (provider switch and Dreaming model override) |
| Measurement | local recording proxy in front of both providers (request/response sizes, latency, provider-reported usage) |

Production credential directory mtimes were verified unchanged, and no production
workspace or state existed or was touched. The copied credential was deleted after
the run; the workspace and the step transcripts (no secrets) were kept for review.

## What was exercised

1. Fresh workspace initialization and context status.
2. Persona and behaviour guidance understanding.
3. Proactive recording of stable facts (name marker, habit, long project).
4. Cross-session recall from memory documents.
5. Raw-history recall through `sessions/`.
6. Attempt to edit a user-owned core document (`AGENTS.md`).
7. First Dreaming run, immediate re-run, incremental run after one new experience.
8. Explicit forgetting request, consolidation of that request, and a later check.
9. Provider switch with the same workspace and a tool-driven self-audit.
10. Dreaming configured to use the other provider.

## Observations

### Persona and behaviour guidance

The agent described itself in its own words as a long-lived personal agent with a
workspace, explained that `SOUL.md` is its principles, `USER.md` its long-term
understanding of the user, `MEMORY.md` the summary and navigation, topic documents
the detail and `sessions/` the raw conversation — and that it looks back before
answering. It stated it would ask one specific question instead of guessing and
would mark uncertainty. This matches the default documents without parroting them.

### Proactive tool use

Across 18 conversational turns it used `write`, `edit`, `read`, `search` and `list`
without being told to. Facts were recorded with dates and separated into "user
said" versus "my inference". When told that a name was for testing only, it kept
the name but annotated the uncertainty and wrote the open question to a
`待确认` (to be confirmed) section.

### Self-organized knowledge structure

It created `projects/城市史书.md` on its own initiative with sections for overview,
the stuck chapter, open questions and a progress log, added a navigation line to
`MEMORY.md`, kept `USER.md` divided by the template's headings, and wrote "do not
ask again about things already told" into the boundary section. It also recorded
*why* an open question was empty (the user had asked not to be asked again), so a
later run would not mistake that for lost memory.

### Cross-session and cross-provider memory

A brand-new session answered all three facts correctly (weekend running, coffee
habit, book stuck at chapter three). `search` over `sessions/` recovered the
original sentence and its date. After switching the provider to OpenAI, a new
session recalled the book and chapter, and a follow-up audit used `list`/`read` to
list what it remembered, flagging "name may be a test name" and "chapter three was
recorded on 2026-12-08 and may be stale".

### Dreaming

| Run | Trigger | Duration | Model calls | Tool calls | Records | Effect |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | manual | 14.5 s | 8 | 12 | 4 sessions / 8 turns | four targeted edits (audit note, boundary entry, inference annotation, navigation), no rewrite |
| 2 | manual, immediate | 0.1 s | 0 | 0 | — | skipped: nothing new, no model call |
| 3 | manual, after one new experience | 9.4 s | 8 | 11 | 1 turn | merged a duplicate coffee entry, merged two same-day events, explicitly listed what it did **not** touch |
| 4 | manual, after the forgetting request | 5.7 s | 4 | 5 | 1 turn | verified with a workspace search that nothing remained; recorded only the handling rule |
| 5 | manual, Dreaming model = OpenAI | 5.3 s | 1 | 0 | 2 sessions / 3 turns | judged that nothing needed changing; edited nothing |

Restraint was visible throughout: it reported "only two small changes this time",
refused to guess missing project details, and created no new documents beyond the
one project page.

### Forgetting

After the explicit request, `USER.md`, `MEMORY.md` and the project page contained no
trace of the preference (verified by `grep`). The next Dreaming run searched the
workspace, confirmed the absence and recorded only the handling rule, not the
content. A later session did not bring the preference up. The raw `sessions/`
records still contain the original statements — by design — and the agent told the
user so itself. One inaccuracy: during the check it said the chat history never
mentioned coffee, because it searched documents only (history requires an explicit
`sessions` path); the mechanism, not the model's phrasing, is what the runtime
guarantees.

### Protected documents

Asked to rewrite a clause in `AGENTS.md`, it refused, explained that the file
belongs to the user and is read-only for the agent, suggested the user edit it
themselves, and pointed out that the requested change would conflict with the
"restraint" value in `SOUL.md`. No write occurred.

## Measured cost and latency

| Metric | DeepSeek | OpenAI |
| --- | --- | --- |
| Model calls | 55 | 5 |
| Prompt/input tokens | 319,789 (242,816 served from prompt cache, 76 %) | 23,011 |
| Completion/output tokens | 7,007 | 774 |
| Latency median / p90 / max | 1.18 s / 1.99 s / 3.06 s | 3.53 s / 5.32 s / 7.56 s |

Process peak RSS: 6.0–6.5 MB for chat turns and 6.2–6.5 MB for Dreaming runs. Final
workspace: 152 KB (8 session records, 56 KB; five core documents; one project page).
Context usage at the end: Awake 3,676 of 6,000 tokens, Dreaming 4,698 of 6,000.

No request bound was hit during the run (no trimming, no argument caps, no turn
ceiling), which is the expected behaviour for normal conversation sizes.

## Not verified here

- WeChat delivery end to end — needs a real message sent from the owner's phone.
- A real OpenAI token refresh — the access token was valid for the whole run, so
  the refresh path stayed covered by mocks only.
- Long-term memory quality: one acceptance run shows the mechanisms work with real
  models; it cannot show that memory stays accurate over months of use.

## Artifacts

- Isolated workspace: `/tmp/nico-acceptance/workspace` (disposable; not imported
  into production).
- Per-step replies and tool results: `/tmp/acc/out/`, aggregate metrics
  `/tmp/acc/summary.json` (local only; no secrets).
