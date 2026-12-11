# Nico Agents v0.6.2 — Model Selection & Reasoning Control

> **Provider is the source of truth for model capabilities.**
>
> **Model choice is a control-plane decision, not an agent tool.**

Nico Agents **v0.6.2** completes the model layer introduced in v0.6.1. The model
and thinking strength an operator picks are now written atomically, resolved
against the provider's own catalog for each role, sent with the fields each
protocol actually defines, and switchable while Nico is running — from the CLI,
a terminal chat or WeChat — without a model call, a restart or a new session.
Zero new dependencies, zero databases, no new providers.

## Highlights

### 1. Unified model & effort resolution (`src/effort.rs`, `src/models.rs`)
- Keeps the **configured** value (`auto` by default), the **advertised** support
  (levels / not adjustable / unknown), the **effective** value and the **wire**
  value strictly apart.
- The level set is open: any level a provider catalog lists — including one
  released after this binary — is accepted. Syntax is validated locally; Nico
  never hard-codes an enum.
- Awake, Dreaming and Compaction resolve independently. Unset fields inherit
  exactly as before, but an inherited effort is only forwarded when the target
  model verifiably accepts it; otherwise it is dropped with a diagnosis and the
  exact repair command. Explicit user values are never silently rewritten.

### 2. Correct provider reasoning requests (`src/model.rs`, `src/openai.rs`)
- **DeepSeek Chat Completions:** `none` → `thinking: {type:"disabled"}`; an
  explicit level → `thinking: {type:"enabled"}` + `reasoning_effort`
  (`low`/`high`/`max` and future catalog levels); `auto` → neither field, so the
  provider default (thinking on, effort `high`) applies. Reasoning history follows
  the documented tool-call contract; switching thinking off drops replayed
  `reasoning_content`; a crash-orphaned tool call is closed with an explicit
  placeholder for that request only, never by rewriting stored history.
- **OpenAI ChatGPT/Codex:** `reasoning.effort` is sent only for a level the Codex
  model catalog lists for that model; `auto` omits it. OAuth, streaming, encrypted
  reasoning, tool calls and retries are unchanged.
- Awake, Dreaming, Compaction, `setup` verification and `nico doctor --network`
  all share the same request path, and the bodies are verified by mock HTTP tests.

### 3. `nico model` and `nico effort` (`src/modelctl.rs`, `src/cli.rs`)
```sh
nico model                            # interactive: provider, catalog, effort
nico model --role dream               # Dreaming (also: compaction)
nico model set deepseek/deepseek-flash --effort high
nico model set openai/gpt-6.2-sol --effort max --role compaction
nico model inherit --role dream       # follow the Awake model again
nico effort                           # inspect or choose
nico effort max                       # explicit level
nico effort auto                      # the model's own default
nico model --json                     # machine-readable state of every role
```
`provider`, `model` and `effort` are committed as **one validated atomic write**,
so no reader ever sees a half-applied selection. A level the model does not list
is rejected with the supported values instead of being written. `nico models`
keeps its full catalog query/refresh behavior.

### 4. Runtime switching from terminal chat and WeChat
```text
/model                    current model + numbered list (bound to that snapshot)
/model 2                  switch to the model shown as 2
/model openai/gpt-6.2-sol switch across providers
/effort                   current value + supported levels
/effort high              explicit level (DeepSeek also accepts `none`)
/effort auto              the model's own default
```
Commands are parsed by the runtime, never by the model: no inference cost, they
work when the current model is unavailable or out of quota, they never enter the
conversation history or Dreaming experience, they change only Awake by default,
they apply from the next message and they persist across restarts. Only the
authorized WeChat owner can use them. A running turn keeps the model it started
with; resumed tasks keep theirs, so recovered tool results are never attributed to
a provider that did not produce them.

### 5. Status, config, doctor and setup
- `nico status` shows the configured effort, the effective value when known, and
  independent Dreaming/Compaction models and efforts.
- `nico config` shows role efforts and names environment overrides instead of
  presenting a file value that does not run.
- Offline `nico doctor` reports every role's effort compatibility with the command
  that fixes it, and lists overriding environment variables.
- The setup summary includes the chosen effort; the interactive picker is shared
  by `setup`, `nico model` and `nico effort`.
- All new user-visible text exists in **English, 简体中文, 繁體中文 and 日本語**.

### 6. Operational hardening
- **The background catalog refresher follows the live configuration.** Every cycle
  re-reads `config.toml` (environment overrides included), resolves the providers
  actually used by Awake, Dreaming and Compaction with their inheritance rules,
  and refreshes each provider once. A provider switched at runtime participates in
  later scheduled refreshes without a restart; the interval, TTL, failure cooldown
  and offline fallback behavior are unchanged.
- **Concurrent configuration edits cannot lose updates.** Every read-edit-
  validate-write cycle is serialized by a small `config.toml.lock` guard next to
  the file (created `0600`, released on exit, never read as configuration), so the
  CLI, the setup wizard and a running receiver answering `/model` stay consistent.
- **Clearer provider error diagnosis.** OpenAI Codex errors now fall back to the
  provider error `type` (for example `usage_limit_reached`) when no `code` is
  present, distinguishing a quota limit from an authentication or protocol failure
  without exposing the response body.

## Upgrade & Backward Compatibility

- Configuration, deployment, memory and session documents remain compatible. Task
  records written by v0.6.1 (without an `effort` field) resume as `auto`.
- `reasoning_effort` now defaults to `auto` instead of the former global `medium`.
  An explicit value already in `config.toml` is preserved; if the selected model
  does not offer it, `nico doctor` and the model commands report it with the exact
  repair command and it is not sent.
- Legacy DeepSeek IDs (`deepseek-chat`, `deepseek-reasoner`, `deepseek-v3*`) no
  longer receive a per-request effort.
- `nico model` no longer aliases `nico models`; use `nico models` for the catalog.
- No new provider, dependency, database, daemon or IPC channel. A running service
  re-reads only the selection fields of `config.toml` at turn/Dreaming-pass
  boundaries.

## Verification

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, the full test
  suite (402 tests, including new integration tests and a config-concurrency
  regression), release build, version consistency and installer i18n checks.
- Installer/upgrade regression (`scripts/test-install.sh`): 86 + 12 checks passed.
- Mock-HTTP verification of the actual request bodies: DeepSeek `thinking` +
  `reasoning_effort` for `auto`/`none`/explicit/unknown levels, reasoning history
  with tools, orphaned tool calls; OpenAI `reasoning.effort` presence/absence;
  cross-provider and cross-model reasoning isolation; task-recovery pinning;
  runtime commands with zero model calls and no session writes; automatic
  compaction after switching to a smaller context window; refresher provider
  selection; concurrent configuration writers.
- **Real provider smoke tests** (`tests/live_provider_smoke.rs`, ignored by
  default, isolated temporary workspaces):
  - DeepSeek: live catalog (1,048,576-token `deepseek-flash` / `deepseek-v4-pro`,
    levels `low`/`high`/`max`, default `high`); real `auto`, explicit `high` and
    `none` turns; `deepseek-flash` → `deepseek-v4-pro` switch in one session with
    memory intact; a real tool call under thinking mode, then a switch to another
    DeepSeek model with the tool result and reasoning history intact.
  - OpenAI ChatGPT/Codex: live catalog with per-model levels including `xhigh`,
    `max` and `ultra` (`gpt-6.2-sol`, `gpt-6.2-astra`, …) — verified. Inference
    was **not verified**: the account's ChatGPT Plus weekly usage limit is
    exhausted (`usage_limit_reached`, resetting in ~3 days), so `auto`/explicit
    effort, the OpenAI leg of cross-provider continuity and the OpenAI leg of the
    tool-history switch could not be exercised against the real service. Those
    paths remain covered by the mock-HTTP tests above.
- The live DeepSeek `GET /models` catalog was also read from the deployment.
- Still needs a real environment: OpenAI inference once its quota resets, a real
  WeChat message (the mock iLink regression is the acceptance basis), and a Linux
  systemd host.

See [CHANGELOG.md](../CHANGELOG.md) for the complete list.
