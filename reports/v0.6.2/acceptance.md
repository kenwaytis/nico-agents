# v0.6.2 — acceptance report

Scope: model selection, reasoning-effort control, provider request bodies, runtime
switching, recovery consistency, operational hardening (background refresher,
concurrent configuration writes), display/i18n and resource impact. No tag, push or
release was performed before this report was written.

## Commands executed

| Check | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | clean |
| Lints | `cargo clippy --all-targets -- -D warnings` | clean |
| Full tests | `cargo test --all-targets` | 402 passed, 0 failed (207 unit + 195 integration) |
| Release build | `cargo build --release` | success, `nico 0.6.2` |
| Version consistency | `sh scripts/check-version.sh "" target/release/nico-agents` | `version 0.6.2 is consistent` |
| Installer i18n sync | `python3 scripts/sync-installer-i18n.py --check` | clean (no `[installer]` changes) |
| Installer/upgrade regression | `sh scripts/test-install.sh` | 86 + 12 passed, 0 failed |
| Resource comparison | `python3 scripts/measure.py --binary <v0.6.1, v0.6.2>` | see `performance.md` |
| Real provider smoke tests | `cargo test --test live_provider_smoke -- --ignored --test-threads=1 --nocapture` | see below |

## New tests in this release

Unit (`src/...`):

- `effort::tests` — `auto` omits the field, unknown future levels accepted, listed
  levels only, DeepSeek `none` as the thinking toggle, not-adjustable models,
  unknown metadata, inherited values never cross models, syntax validation.
- `model::tests` — thinking-mode mapping, reasoning history with/without tools,
  interrupted tool calls closed for one request only.
- `modelctl::tests` — role keys/names, target parsing, level checking, configured vs
  effective state, ModelDefault, inherited-effort dropping, numbered snapshot
  binding, slash parsing, JSON view.
- `config::tests` — effort defaults to `auto`, legacy explicit values load
  normalized, future levels load, role efforts remain optional.
- `task::tests` — v0.6.1 task records (no `effort`) resume as `auto`.
- `openai::tests` — provider error `code`/`type` extraction (quota vs protocol).
- `i18n::tests` — four catalogs complete, placeholders identical, no unused keys.

Integration — real request bodies through a scripted HTTP server
(`tests/model_control_v062.rs`, 18 tests): DeepSeek `thinking`/`reasoning_effort`
for `auto`/`none`/explicit/future/unlisted levels, reasoning history with tools,
legacy IDs, orphaned tool calls, setup verification, OpenAI `reasoning.effort`,
provider isolation, runtime commands (zero model calls, no session writes, snapshot
binding, credentials, out-of-range), CLI atomic writes/roles/inheritance/JSON/env
overrides, task-recovery pinning, Auto-Compaction after a window shrink.

Integration — refresher (`tests/model_refresh_v062.rs`, 2 tests):
`effective_role_providers` resolves inheritance and de-duplicates; `refresh_cycle`
re-reads the configuration each cycle (runtime provider switch, environment
override, credentials missing, TTL, failure cooldown).

Integration — configuration concurrency (`tests/config_concurrency_v062.rs`): six
settings plus a Dreaming/Compaction selection and a plain `config set` racing in
threads; no lost update, lock file is `0600` and never read as configuration. The
test fails if the lock is removed (verified).

Integration — live providers (`tests/live_provider_smoke.rs`, 5 ignored tests):
see below.

## Real provider smoke tests (live)

Run with `cargo test --test live_provider_smoke -- --ignored --test-threads=1
--nocapture`, isolated temporary workspace/sessions/runtime directory per test, the
deployment's existing private credential store, one-sentence prompts and no web
tools.

Verified:

- **DeepSeek catalog**: live `GET /models` returns `deepseek-flash` and
  `deepseek-v4-pro`, each 1,048,576 tokens, levels `low`/`high`/`max`, default
  `high`.
- **DeepSeek inference**: real turns with `auto`, explicit `high` and `none`
  (thinking off) all answered.
- **Same-provider switch**: `deepseek-flash` → `deepseek-v4-pro` in one session kept
  the conversation (`ALPHA` recalled by the second model).
- **Tool call + reasoning history**: under thinking mode the model performed a real
  `read` tool call (`MARKER-7391` returned); the same session then switched to
  `deepseek-v4-pro` and recalled the tool result correctly.
- **OpenAI catalog**: live `GET /codex/models` returns the account models with
  per-model levels, including `xhigh`, `max` and `ultra` for `gpt-6.2-sol` /
  `gpt-6.2-astra` and `low`…`max` for `gpt-5.6-luna`.

Not verified live:

- **OpenAI inference**: the account's ChatGPT Plus weekly usage limit is exhausted
  (`429 usage_limit_reached`, `plan_type: plus`, `limit_window_minutes: 10080`,
  resetting in ~3 days). Therefore OpenAI `auto`/explicit effort, the OpenAI leg of
  cross-provider continuity, and the OpenAI leg of the tool-history switch could not
  be exercised against the real service. They remain covered by mock-HTTP tests.
  The 429 itself confirms that authentication, account id and the request shape were
  accepted before the quota check; it is not evidence of inference success.
- No real WeChat message was sent (the mock iLink regression is the acceptance
  basis, as agreed).

## Backward compatibility checked

- Old configuration without `reasoning_effort` loads (now `auto`); an explicit
  legacy value is preserved and diagnosed when the selected model does not support
  it.
- Legacy DeepSeek model IDs never receive a per-request effort.
- Task records written by v0.6.1 (no `effort` field) load and resume safely.
- Session documents, compaction records, Dreaming checkpoints, skills and workspace
  format untouched; new message metadata is additive (`_effort`).
- `nico models` keeps every parameter; `nico config`, `setup`, `status`, `doctor`
  and `config set` continue to work. `nico model` was previously an alias of
  `nico models` and is now the selection command (documented in `CHANGELOG.md`).

## Resource impact

See [performance.md](performance.md). Binary +~59 KiB (+0.48 %); `serve` idle /
answering / Dreaming RSS ranges overlap with v0.6.1; idle CPU 0 over a 4.2 s
window; CLI startup unchanged; `status` / offline `doctor` peak RSS unchanged.

## Not verified in this environment

- OpenAI inference once the subscription quota resets.
- A real WeChat message.
- Linux systemd start/stop/linger, ARM64 execution and the static musl build
  (CI covers these; no `musl-gcc` on this host).
