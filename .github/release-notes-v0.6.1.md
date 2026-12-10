# Nico Agents v0.6.1 — Dynamic Model Discovery

> **The provider is the source of truth for model capabilities.**

Nico Agents **v0.6.1** replaces static model-table guesswork with dynamic provider model discovery, local rebuildable JSON caching, per-model overrides, and independent capability resolution across Awake, Dreaming, and Compaction — resolving the v0.6.0 production issue where `deepseek-flash` fell back to a 32,768-token window and enabling new DeepSeek and OpenAI ChatGPT/Codex models to be recognized automatically without waiting for a Nico release.

Zero new external dependencies and zero databases.

## Highlights

### 1. Dynamic Provider Model Discovery (`src/models.rs`, `src/openai.rs`)
- **DeepSeek API (`GET {deepseek_base}/models`)**: reuses existing Bearer credentials and HTTP client to discover `id`, display `name` (e.g. `DeepSeek-V4.1-Flash`, `DeepSeek-V4-Pro`), `context_window` (`1,048,576`), `max_output_tokens` (`393,216`), `input_modalities` (vision support on `deepseek-flash`, text-only on `deepseek-v4-pro`), `output_modalities`, and `effort.{supported_levels,default_level}`.
- **OpenAI ChatGPT / Codex Subscription (`GET {openai_base}/codex/models?client_version=1.0.0`)**: reuses Nico's OAuth token refresh (single 401 retry), `chatgpt-account-id`, `ETag`/`304 Not Modified`, and upstream Codex catalog metadata (`slug`, `display_name`, `context_window` / `max_context_window`, `effective_context_window_percent`, `auto_compact_token_limit`, `input_modalities`, `supported_reasoning_levels`, `default_reasoning_level`, `supports_parallel_tool_calls`, `visibility`, `supported_in_api`, `priority`).
- Fields omitted by a provider stay explicitly unknown (never fabricated); unknown upstream fields are ignored cleanly.

### 2. Local File Cache & Automatic Refresh (`<state>/models/<provider>.json`)
- Inspectable, rebuildable JSON documents written atomically (`0600`) under `<state>/models/` with cross-process `flock` serialization, format versioning (`version: 1`), and endpoint + secret-free salted SHA-256 auth-scope isolation (credentials are never stored in cache files).
- Default 24-hour TTL (`[models] cache_ttl_secs`, 300..604800), exponential failure backoff (5 min..60 min), valid-cache preservation across network/401/429/5xx failures, and automatic rebuild on cache corruption.
- Refreshes automatically on setup/auth, `nico config set` provider/model changes, encountering an unrecognized model, `nico models --refresh`, and via a lightweight non-blocking background refresher in `nico serve`.

### 3. Unified Field-Level Resolution & Compaction Fixes (`src/context.rs`, `src/compaction.rs`)
- Five explicit provenance states: `configured` > `provider` > `cached` > `builtin` > `fallback`, merged field-by-field so partial provider metadata never drops an entire model record.
- Awake, Dreaming, and Compaction resolve their own `(provider, model)` capabilities independently; legacy `[context] window_tokens = <N>` now scopes strictly to the primary Awake model instead of leaking onto distinct Dreaming or Compaction models.
- New per-model overrides `[models.<provider>."<model>"]` (`context_window`, `effective_context_window`, `max_output_tokens`, `input_modalities`).
- Compaction uses effective context window (and provider `auto_compact_token_limit` when provided) with bounded practical output headroom (never deducting full `max_output_tokens` like 393,216 tokens per turn), and chunks strictly by token estimate (ASCII + CJK safe) when a smaller Compaction model summarizes a larger Awake session.

### 4. CLI, Dynamic Onboarding & Diagnostics
- New `nico models [--provider deepseek|openai] [--refresh] [--all] [--json]` command across all 4 languages (`en`, `zh-CN`, `zh-TW`, `ja`).
- `nico setup` dynamically displays live/cached provider models with context window, vision, and supported reasoning efforts (with manual model ID entry always available).
- `nico status` reports precise context usage and explicit source (e.g. `34400 / 1048576 tokens (3.3%, provider)`) offline without network blocking.
- Offline `nico doctor` diagnoses missing/stale/corrupted/scope-mismatched caches, model availability, unsupported reasoning efforts, secondary role fallbacks, and manual `context.window_tokens` overrides.

## Upgrade & Restoring Automatic Discovery

From v0.4.3+, run `nico update` (or `nico update --yes` for unattended updates). Existing configurations, sessions, task recovery state, long-term memory, skills, credentials, release-source settings, and WeChat login state are preserved untouched.

If you manually set `[context] window_tokens = 1048576` in v0.6.0 as a workaround for `deepseek-flash`, Nico will **never** silently delete your setting. Run:

```sh
nico models --refresh
nico config set context.window_tokens auto
nico status
```

`nico doctor` will also remind you when a manual `context.window_tokens` override is pinning a model that dynamic discovery already recognizes.
